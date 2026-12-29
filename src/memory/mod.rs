//! Conversations that outlive a single call: one JSON file per conversation in
//! the memory directory, served to an agent through rig's [`ConversationMemory`].
//!
//! ```no_run
//! # async fn example() -> anyhow::Result<()> {
//! use mobius::memory::{get_memory_dir, Memory};
//! use rig::providers::openai::{self, OpenAI};
//! use rig::AgentBuilder;
//!
//! let memory = Memory::open(get_memory_dir()?)?;
//! let agent = AgentBuilder::new(OpenAI::from_env()?.completion(openai::GPT_5_5))
//!     .preamble("You are a helpful assistant.")
//!     .memory(memory)
//!     .build();
//!
//! // Name the conversation, or every run shares the agent's default one.
//! agent.prompt("My name is Ada.").conversation("work").await?;
//! let reply = agent.prompt("What's my name?").conversation("work").await?;
//! # Ok(())
//! # }
//! ```
//!
//! The agent loads a conversation before its run and appends the turn after it.
//! To send only the newest messages instead, [load](Memory::load) the
//! conversation yourself and pass it with `.prompt(..).history(..)`, which
//! sends history without saving it; `agent.chat(prompt, &mut history)` sends it
//! and records the new turn in the vector you own.

use crate::config::get_config_dir;
use anyhow::{bail, Context, Result};
use rig::completion::Message;
use rig::id::ConversationId;
use rig::memory::{ConversationMemory, MemoryError};
use rig::wasm_compat::WasmBoxedFuture;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub fn get_memory_dir() -> Result<PathBuf> {
    Ok(get_config_dir()?.join("memory"))
}

/// Every conversation saved in one directory.
pub struct Memory {
    dir: PathBuf,
    /// [`append`](ConversationMemory::append) reads the conversation, adds the
    /// new turn and rewrites the file: one at a time, so two turns arriving
    /// together can not drop each other's messages.
    writing: Mutex<()>,
}

impl Memory {
    /// Opens the directory, creating it if needed.
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir).with_context(|| format!("can not create {}", dir.display()))?;
        // Closed to other users, which covers every conversation written in it.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        Ok(Memory {
            dir,
            writing: Mutex::new(()),
        })
    }

    /// Where the conversation `id` is kept. Ids come from the caller, so one
    /// that could name another file is refused.
    fn path(&self, id: &ConversationId) -> Result<PathBuf> {
        let name = id.as_str();
        if name.is_empty() || name == "." || name == ".." {
            bail!("conversation id {name:?} is reserved");
        }
        if name.chars().any(|c| matches!(c, '/' | '\\' | '\0')) {
            bail!("conversation id {name:?} can not be part of a file name");
        }
        Ok(self.dir.join(format!("{name}.json")))
    }

    fn load_sync(&self, id: &ConversationId) -> Result<Vec<Message>> {
        read(&self.path(id)?)
    }

    fn append_sync(&self, id: &ConversationId, messages: Vec<Message>) -> Result<()> {
        let _writing = self.writing.lock().expect("the memory lock is poisoned");
        let path = self.path(id)?;
        let mut history = read(&path)?;
        history.extend(messages);
        write(&path, &history)
    }

    fn clear_sync(&self, id: &ConversationId) -> Result<()> {
        let _writing = self.writing.lock().expect("the memory lock is poisoned");
        let path = self.path(id)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).with_context(|| format!("can not erase {}", path.display())),
        }
    }
}

/// Loads the conversation, and saves each turn the agent finished.
impl ConversationMemory for Memory {
    fn load<'a>(
        &'a self,
        conversation_id: &'a ConversationId,
    ) -> WasmBoxedFuture<'a, Result<Vec<Message>, MemoryError>> {
        Box::pin(async move {
            self.load_sync(conversation_id)
                .map_err(MemoryError::backend)
        })
    }

    fn append<'a>(
        &'a self,
        conversation_id: &'a ConversationId,
        messages: Vec<Message>,
    ) -> WasmBoxedFuture<'a, Result<(), MemoryError>> {
        Box::pin(async move {
            self.append_sync(conversation_id, messages)
                .map_err(MemoryError::backend)
        })
    }

    fn clear<'a>(
        &'a self,
        conversation_id: &'a ConversationId,
    ) -> WasmBoxedFuture<'a, Result<(), MemoryError>> {
        Box::pin(async move {
            self.clear_sync(conversation_id)
                .map_err(MemoryError::backend)
        })
    }
}

/// The messages saved at `path`, empty when the conversation is new.
fn read(path: &Path) -> Result<Vec<Message>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("{} is not a conversation", path.display())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e).with_context(|| format!("can not read {}", path.display())),
    }
}

/// Replaces `path` in one step, so a crash can not leave half a conversation.
fn write(path: &Path, messages: &[Message]) -> Result<()> {
    let bytes = serde_json::to_vec(messages).context("can not encode the conversation")?;
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    fs::write(&temp, bytes).with_context(|| format!("can not write {}", temp.display()))?;
    fs::rename(&temp, path).with_context(|| format!("can not write {}", path.display()))
}

#[cfg(test)]
mod test {
    use super::*;
    use std::sync::Arc;

    fn turn(user: &str, assistant: &str) -> Vec<Message> {
        vec![Message::user(user), Message::assistant(assistant)]
    }

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!("mobius-memory-{}", rand::random::<u64>()))
    }

    #[tokio::test]
    async fn turns_survive_reopening() {
        let dir = temp_dir();
        let memory = Memory::open(dir.clone()).unwrap();
        let work: ConversationId = "work".into();
        memory.append(&work, turn("one", "1")).await.unwrap();
        memory.append(&work, turn("two", "2")).await.unwrap();

        let reopened = Memory::open(dir.clone()).unwrap();
        assert_eq!(
            reopened.load(&work).await.unwrap(),
            [turn("one", "1"), turn("two", "2")].concat()
        );
        assert!(reopened.load(&"home".into()).await.unwrap().is_empty());
        fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn clear_erases_the_turns() {
        let dir = temp_dir();
        let memory = Memory::open(dir.clone()).unwrap();
        let work: ConversationId = "work".into();
        memory.clear(&work).await.unwrap();
        memory.append(&work, turn("secret", "reply")).await.unwrap();
        memory.clear(&work).await.unwrap();
        assert!(memory.load(&work).await.unwrap().is_empty());

        memory.append(&work, turn("again", "ok")).await.unwrap();
        let reopened = Memory::open(dir.clone()).unwrap();
        assert_eq!(reopened.load(&work).await.unwrap(), turn("again", "ok"));
        fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn turns_that_arrive_together_all_land() {
        let dir = temp_dir();
        let memory = Arc::new(Memory::open(dir.clone()).unwrap());
        let work: ConversationId = "work".into();

        let appends: Vec<_> = (0..8)
            .map(|i| {
                let memory = Arc::clone(&memory);
                let work = work.clone();
                tokio::spawn(async move {
                    memory
                        .append(&work, turn(&format!("user {i}"), "ok"))
                        .await
                        .unwrap();
                })
            })
            .collect();
        for append in appends {
            append.await.unwrap();
        }

        assert_eq!(memory.load(&work).await.unwrap().len(), 16);
        fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn an_agent_saves_its_turns() {
        use rig::completion::AssistantContent;
        use rig::test_utils::{MockCompletionModel, MockTurn};

        let dir = temp_dir();
        let memory = Arc::new(Memory::open(dir.clone()).unwrap());
        let agent =
            rig::AgentBuilder::new(MockCompletionModel::from_turns([MockTurn::text("Hi Ada!")]))
                .memory(Arc::clone(&memory))
                .build();
        let work: ConversationId = "work".into();

        agent
            .prompt("My name is Ada.")
            .conversation(work.clone())
            .await
            .unwrap();

        // The saved answer keeps the turn it came from, so only its text is
        // compared here.
        let saved = memory.load(&work).await.unwrap();
        assert_eq!(saved.len(), 2, "{saved:?}");
        assert_eq!(saved[0], Message::user("My name is Ada."));
        let answered = match &saved[1] {
            Message::Assistant(message) => message.content.iter().any(
                |block| matches!(block, AssistantContent::Text(text) if text.text == "Hi Ada!"),
            ),
            _ => false,
        };
        assert!(answered, "{saved:?}");
        fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn ids_can_not_leave_the_directory() {
        let dir = temp_dir();
        let memory = Memory::open(dir.clone()).unwrap();
        for id in ["", ".", "..", "../escape", "a/b", "a\\b"] {
            assert!(memory.load(&id.into()).await.is_err(), "{id:?}");
        }
        fs::remove_dir_all(dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn the_directory_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir();
        Memory::open(dir.clone()).unwrap();
        let mode = fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        fs::remove_dir_all(dir).ok();
    }
}
