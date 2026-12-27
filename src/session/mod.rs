//! Conversations that outlive a single call. Each session is a JSON file in the
//! sessions directory, read on first use and rewritten after every turn.

use crate::config::get_config_dir;
use crate::utils::fs::private_options;
use anyhow::{bail, Context, Result};
use log::warn;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

/// The session used when the caller names none.
pub const DEFAULT_SESSION: &str = "default";
const MAX_NAME_LEN: usize = 64;

/// One exchange: what the user asked and the answer that came back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Turn {
    pub user: String,
    pub assistant: String,
}

impl Turn {
    fn tokens(&self) -> u64 {
        estimate_tokens(&self.user) + estimate_tokens(&self.assistant)
    }
}

/// About four characters per token. Providers count exactly, but a tokenizer
/// would be a large dependency for an estimate.
pub fn estimate_tokens(text: &str) -> u64 {
    text.chars().count().div_ceil(4) as u64
}

/// Drops the oldest turns until the rest fit in `budget` tokens. The newest turn
/// is kept even when it is over budget on its own.
fn fit(turns: &mut Vec<Turn>, budget: u64) {
    let mut total: u64 = turns.iter().map(Turn::tokens).sum();
    let mut dropped = 0;
    while total > budget && dropped + 1 < turns.len() {
        total -= turns[dropped].tokens();
        dropped += 1;
    }
    turns.drain(..dropped);
}

/// Fails unless `name` can be a session name. It becomes a file name, so only
/// letters, digits, `-` and `_` are allowed.
pub fn validate_name(name: &str) -> Result<()> {
    let valid = !name.is_empty()
        && name.len() <= MAX_NAME_LEN
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !valid {
        bail!(
            "invalid session name {name:?}: use up to {MAX_NAME_LEN} letters, digits, '-' or '_'"
        );
    }
    Ok(())
}

pub fn get_sessions_dir() -> Result<PathBuf> {
    Ok(get_config_dir()?.join("sessions"))
}

#[derive(Serialize)]
struct FileRef<'a> {
    turns: &'a [Turn],
}

#[derive(Deserialize)]
struct FileOwned {
    turns: Vec<Turn>,
}

/// One conversation. Holding it means holding its lock, so the calls of one
/// session never interleave.
pub struct Session {
    path: PathBuf,
    turns: Vec<Turn>,
}

impl Session {
    /// The turns that fit in `budget`, oldest first. Turns that do not fit are
    /// dropped from the session.
    pub fn history(&mut self, budget: u64) -> Vec<Turn> {
        fit(&mut self.turns, budget);
        self.turns.clone()
    }

    pub fn record(&mut self, turn: Turn, budget: u64) -> Result<()> {
        self.turns.push(turn);
        fit(&mut self.turns, budget);
        self.save()
    }

    pub fn clear(&mut self) -> Result<()> {
        self.turns.clear();
        self.save()
    }

    fn save(&self) -> Result<()> {
        // Renamed into place so that a reader never sees half a file.
        let tmp = self.path.with_extension("json.tmp");
        let mut file = private_options()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        file.write_all(&serde_json::to_vec(&FileRef { turns: &self.turns })?)?;
        drop(file);
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

/// Every session of this daemon, loaded from and saved to one directory.
pub struct SessionStore {
    dir: PathBuf,
    loaded: Mutex<HashMap<String, Arc<AsyncMutex<Session>>>>,
}

impl SessionStore {
    /// Opens the directory, creating it if needed.
    pub fn open(dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&dir).with_context(|| format!("can not create {}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        Ok(SessionStore {
            dir,
            loaded: Mutex::new(HashMap::new()),
        })
    }

    /// Waits for the session's turn, loading it from disk on first use.
    pub async fn lock(&self, name: &str) -> Result<OwnedMutexGuard<Session>> {
        validate_name(name)?;
        let slot = {
            let mut loaded = self.loaded.lock().expect("session map is poisoned");
            match loaded.get(name) {
                Some(slot) => slot.clone(),
                None => {
                    let session = Arc::new(AsyncMutex::new(self.load(name)?));
                    loaded.insert(name.to_string(), session.clone());
                    session
                }
            }
        };
        Ok(slot.lock_owned().await)
    }

    fn load(&self, name: &str) -> Result<Session> {
        let path = self.dir.join(format!("{name}.json"));
        let turns = match fs::read(&path) {
            Ok(raw) => match serde_json::from_slice::<FileOwned>(&raw) {
                Ok(file) => file.turns,
                // Starts over, and the next turn overwrites the damaged file.
                Err(e) => {
                    warn!("session {name} is not valid, starting it over: {e}");
                    Vec::new()
                }
            },
            Err(e) if e.kind() == ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e).with_context(|| format!("can not read session {name}")),
        };
        Ok(Session { path, turns })
    }
}

#[cfg(test)]
mod test {
    use super::*;

    fn turn(user: &str, assistant: &str) -> Turn {
        Turn {
            user: user.to_string(),
            assistant: assistant.to_string(),
        }
    }

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!("mobius-session-{}", rand::random::<u64>()))
    }

    #[test]
    fn tokens_are_about_four_characters() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens("abcde"), 2);
        assert_eq!(estimate_tokens("é".repeat(5).as_str()), 2);
    }

    #[test]
    fn fit_drops_the_oldest_turns() {
        // Each turn is 2 tokens: "aaaa" + "bbbb" is 1 + 1 = 2 tokens.
        let mut turns = vec![
            turn("aaaa", "bbbb"),
            turn("cccc", "dddd"),
            turn("eeee", "ffff"),
        ];
        fit(&mut turns, 4);
        assert_eq!(turns, vec![turn("cccc", "dddd"), turn("eeee", "ffff")]);
    }

    #[test]
    fn fit_keeps_the_newest_turn_even_when_too_big() {
        let mut turns = vec![turn("aaaa", "bbbb"), turn(&"c".repeat(100), "d")];
        fit(&mut turns, 1);
        assert_eq!(turns, vec![turn(&"c".repeat(100), "d")]);
    }

    #[test]
    fn names_become_file_names() {
        assert!(validate_name("work-2_b").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name("../etc").is_err());
        assert!(validate_name("a b").is_err());
        assert!(validate_name(&"x".repeat(65)).is_err());
    }

    #[tokio::test]
    async fn turns_survive_a_new_store() {
        let dir = temp_dir();
        let store = SessionStore::open(dir.clone()).unwrap();
        store
            .lock("work")
            .await
            .unwrap()
            .record(turn("hi", "hello"), 1000)
            .unwrap();

        let reopened = SessionStore::open(dir.clone()).unwrap();
        let history = reopened.lock("work").await.unwrap().history(1000);
        assert_eq!(history, vec![turn("hi", "hello")]);
        assert!(reopened
            .lock("other")
            .await
            .unwrap()
            .history(1000)
            .is_empty());
        fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn clear_forgets_the_turns() {
        let dir = temp_dir();
        let store = SessionStore::open(dir.clone()).unwrap();
        let mut session = store.lock("work").await.unwrap();
        session.record(turn("hi", "hello"), 1000).unwrap();
        session.clear().unwrap();
        drop(session);

        let reopened = SessionStore::open(dir.clone()).unwrap();
        assert!(reopened
            .lock("work")
            .await
            .unwrap()
            .history(1000)
            .is_empty());
        fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn a_damaged_file_starts_the_session_over() {
        let dir = temp_dir();
        let store = SessionStore::open(dir.clone()).unwrap();
        fs::write(dir.join("work.json"), "not json").unwrap();
        assert!(store.lock("work").await.unwrap().history(1000).is_empty());
        fs::remove_dir_all(dir).ok();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn session_files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir();
        let store = SessionStore::open(dir.clone()).unwrap();
        store
            .lock("work")
            .await
            .unwrap()
            .record(turn("secret", "reply"), 1000)
            .unwrap();
        let mode = fs::metadata(dir.join("work.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        fs::remove_dir_all(dir).ok();
    }
}
