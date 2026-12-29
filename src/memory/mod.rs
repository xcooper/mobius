//! Conversations that outlive a single call, kept with rig's memory: each one is
//! a [`Conversation`] saved as an append-only log by [`rig_memory`].
//!
//! [`Memory`] is a rig store, so an agent can keep its conversation in it:
//!
//! ```no_run
//! # async fn example() -> anyhow::Result<()> {
//! use mobius::memory::{get_memory_dir, Memory};
//! use rig::providers::openai::{self, OpenAI};
//! use rig_agent::AgentBuilder;
//!
//! let memory = Memory::open(get_memory_dir()?)?;
//! let agent = AgentBuilder::new(OpenAI::from_env()?.completion(openai::GPT_5_5))
//!     .preamble("You are a helpful assistant.")
//!     .memory(memory)
//!     .build();
//! // Name the conversation, or every run shares the agent's default one.
//! agent.prompt("hi").conversation("work").await?;
//! # Ok(())
//! # }
//! ```
//!
//! An agent loads and saves the whole conversation on its own. To send only the
//! newest messages, or to run the calls on one conversation in order, use
//! [`Memory::lock`] instead of giving the agent the store.

use crate::config::get_config_dir;
use anyhow::{Context, Result};
use rig::completion::Message;
use rig::conversation::Conversation;
use rig_memory::recent::{view, Recent};
use rig_memory::{check_log_name, load, save, DirStore, Files, LogWriteError, Store};
use std::collections::HashMap;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

pub use rig_memory::recent::{LastMessages, TokenBudget};

pub fn get_memory_dir() -> Result<PathBuf> {
    Ok(get_config_dir()?.join("memory"))
}

/// Every conversation saved in one directory.
pub struct Memory {
    store: DirStore,
    locks: Mutex<HashMap<String, Arc<AsyncMutex<()>>>>,
}

impl Memory {
    /// Opens the directory, creating it if needed.
    pub fn open(dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&dir).with_context(|| format!("can not create {}", dir.display()))?;
        // Closed to other users, which covers every file the store writes in it.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        Ok(Memory {
            store: DirStore::open(dir)?,
            locks: Mutex::new(HashMap::new()),
        })
    }

    /// Waits for the conversation `id` and loads it, empty if it is new. Calls
    /// on one conversation run in order while the result is held.
    pub async fn lock(&self, id: &str) -> Result<ConversationGuard<'_>> {
        // The id becomes a file name.
        check_log_name(id)?;
        let lock = self
            .locks
            .lock()
            .expect("conversation map is poisoned")
            .entry(id.to_string())
            .or_default()
            .clone();
        let guard = lock.lock_owned().await;
        let conversation =
            load(&self.store, id).with_context(|| format!("can not load conversation {id}"))?;
        Ok(ConversationGuard {
            store: &self.store,
            id: id.to_string(),
            conversation,
            _guard: guard,
        })
    }
}

/// Passed through to the directory, so that rig can use [`Memory`] as a store.
impl Files for Memory {
    fn write_file(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        self.store.write_file(name, bytes)
    }

    fn append_file(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        self.store.append_file(name, bytes)
    }

    fn read_file(&self, name: &str) -> io::Result<Vec<u8>> {
        self.store.read_file(name)
    }

    fn remove_file(&self, name: &str) -> io::Result<()> {
        self.store.remove_file(name)
    }

    fn files(&self) -> io::Result<Vec<String>> {
        self.store.files()
    }
}

impl Store for Memory {
    fn logs(&self) -> io::Result<Vec<String>> {
        self.store.logs()
    }

    fn read_log(&self, name: &str) -> io::Result<Vec<u8>> {
        self.store.read_log(name)
    }

    fn append_log(&self, name: &str, len: u64, bytes: &[u8]) -> Result<(), LogWriteError> {
        self.store.append_log(name, len, bytes)
    }

    fn replace_log(&self, name: &str, len: u64, bytes: &[u8]) -> Result<(), LogWriteError> {
        self.store.replace_log(name, len, bytes)
    }

    fn destroy(&self) -> io::Result<()> {
        self.store.destroy()
    }
}

/// One conversation, locked for as long as this is held.
pub struct ConversationGuard<'a> {
    store: &'a DirStore,
    id: String,
    conversation: Conversation,
    _guard: OwnedMutexGuard<()>,
}

impl ConversationGuard<'_> {
    /// The newest messages that `rule` keeps, oldest first. The saved
    /// conversation stays whole.
    pub fn recent(&self, rule: &dyn Recent) -> Vec<Message> {
        view(self.conversation.messages(), rule)
            .iter()
            .map(|message| Message::clone(message))
            .collect()
    }

    /// Adds the messages of a successful turn and saves them.
    pub fn append(&mut self, messages: impl IntoIterator<Item = Message>) -> Result<()> {
        self.conversation.extend(messages);
        save(self.store, &self.id, &mut self.conversation)
            .with_context(|| format!("can not save conversation {}", self.id))
    }

    /// Erases the conversation, on disk too.
    pub fn clear(&mut self) -> Result<()> {
        match self.store.read_log(&self.id) {
            Ok(log) => self
                .store
                .replace_log(&self.id, log.len() as u64, &[])
                .map_err(io::Error::from)?,
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        self.conversation = Conversation::new();
        Ok(())
    }
}

#[cfg(test)]
mod test {
    use super::*;

    const ALL: LastMessages = LastMessages(usize::MAX);

    fn turn(user: &str, assistant: &str) -> [Message; 2] {
        [Message::user(user), Message::assistant(assistant)]
    }

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!("mobius-memory-{}", rand::random::<u64>()))
    }

    #[tokio::test]
    async fn turns_survive_reopening() {
        let dir = temp_dir();
        let memory = Memory::open(dir.clone()).unwrap();
        let mut work = memory.lock("work").await.unwrap();
        work.append(turn("one", "1")).unwrap();
        work.append(turn("two", "2")).unwrap();
        drop(work);

        let reopened = Memory::open(dir.clone()).unwrap();
        let history = reopened.lock("work").await.unwrap().recent(&ALL);
        assert_eq!(history, [turn("one", "1"), turn("two", "2")].concat());
        assert!(reopened.lock("home").await.unwrap().recent(&ALL).is_empty());
        fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn recent_trims_the_view_and_not_the_log() {
        let dir = temp_dir();
        let memory = Memory::open(dir.clone()).unwrap();
        let mut work = memory.lock("work").await.unwrap();
        work.append(turn("one", "1")).unwrap();
        work.append(turn("two", "2")).unwrap();

        assert_eq!(work.recent(&LastMessages(2)), turn("two", "2"));
        assert!(work.recent(&TokenBudget::new(0)).is_empty());
        assert_eq!(work.recent(&ALL).len(), 4);
        fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn clear_erases_the_turns() {
        let dir = temp_dir();
        let memory = Memory::open(dir.clone()).unwrap();
        let mut work = memory.lock("work").await.unwrap();
        work.clear().unwrap();
        work.append(turn("secret", "reply")).unwrap();
        work.clear().unwrap();
        assert!(work.recent(&ALL).is_empty());
        assert!(work.store.read_log("work").unwrap().is_empty());

        work.append(turn("again", "ok")).unwrap();
        drop(work);
        let history = memory.lock("work").await.unwrap().recent(&ALL);
        assert_eq!(history, turn("again", "ok"));
        fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn ids_can_not_leave_the_directory() {
        let dir = temp_dir();
        let memory = Memory::open(dir.clone()).unwrap();
        for id in ["", "..", "../escape", "a/b"] {
            assert!(memory.lock(id).await.is_err(), "{id:?}");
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
