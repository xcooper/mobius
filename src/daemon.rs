//! Files through which clients find the daemon, shared by both sides.

use crate::config::get_config_path;
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// How to reach the running daemon. Holds a secret, so it has no `Debug`.
#[derive(Serialize, Deserialize)]
pub struct DaemonState {
    pub pid: u32,
    pub port: u16,
    pub token: String,
    pub version: String,
}

pub struct DaemonDir {
    dir: PathBuf,
}

impl DaemonDir {
    /// Opens the daemon directory next to the config file, creating it if needed.
    pub fn open() -> Result<Self> {
        let config_path = get_config_path()?;
        let parent = config_path
            .parent()
            .ok_or_else(|| anyhow!("the config path has no parent directory"))?;
        let dir = parent.join("daemon");
        Self::open_at(dir.clone()).with_context(|| format!("can not prepare {}", dir.display()))
    }

    fn open_at(dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        Ok(DaemonDir { dir })
    }

    pub fn path(&self) -> &Path {
        &self.dir
    }

    pub fn log_path(&self) -> PathBuf {
        self.dir.join("daemon.log")
    }

    fn state_path(&self) -> PathBuf {
        self.dir.join("daemon.json")
    }

    /// Takes the lock a daemon holds for its whole life. `None` if it is taken.
    pub fn try_lock(&self) -> Result<Option<File>> {
        let file = self.lock_file()?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e.into()),
        }
    }

    /// Whether a daemon is alive. The OS drops the lock of a dead process, so
    /// unlike the state file this can not be stale.
    pub fn is_daemon_alive(&self) -> Result<bool> {
        // Shared, so that clients checking at the same time do not see each other.
        match self.lock_file()?.try_lock_shared() {
            Ok(()) => Ok(false),
            Err(TryLockError::WouldBlock) => Ok(true),
            Err(TryLockError::Error(e)) => Err(e.into()),
        }
    }

    fn lock_file(&self) -> Result<File> {
        Ok(private_options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.dir.join("daemon.lock"))?)
    }

    /// Opens the log for a new daemon process to append to.
    pub fn open_log(&self) -> Result<File> {
        Ok(private_options()
            .create(true)
            .append(true)
            .open(self.log_path())?)
    }

    /// Empties the log. Only the lock holder may do this, or a process that
    /// lost the race to start would wipe the winner's log.
    pub fn clear_log(&self) -> Result<()> {
        private_options()
            .write(true)
            .create(true)
            .truncate(true)
            .open(self.log_path())?;
        Ok(())
    }

    /// `None` if the daemon has not written its state yet.
    pub fn read_state(&self) -> Result<Option<DaemonState>> {
        match fs::read(self.state_path()) {
            Ok(raw) => Ok(Some(
                serde_json::from_slice(&raw).context("daemon.json is not valid")?,
            )),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn write_state(&self, state: &DaemonState) -> Result<()> {
        // Renamed into place so that a client never reads half a file.
        let tmp = self.dir.join("daemon.json.tmp");
        let mut file = private_options()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        file.write_all(&serde_json::to_vec(state)?)?;
        drop(file);
        fs::rename(&tmp, self.state_path())?;
        Ok(())
    }

    pub fn remove_state(&self) -> Result<()> {
        match fs::remove_file(self.state_path()) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

/// Options that create files only the current user can read.
fn private_options() -> OpenOptions {
    #[allow(unused_mut)]
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

#[cfg(test)]
mod test {
    use super::*;

    fn temp_dir() -> DaemonDir {
        let name = format!("mobius-daemon-{}", rand::random::<u64>());
        DaemonDir::open_at(std::env::temp_dir().join(name)).unwrap()
    }

    #[test]
    fn lock_tells_whether_a_daemon_is_alive() {
        let dir = temp_dir();
        assert!(!dir.is_daemon_alive().unwrap());
        let lock = dir.try_lock().unwrap().expect("the lock is free");
        assert!(dir.is_daemon_alive().unwrap());
        assert!(dir.try_lock().unwrap().is_none());
        drop(lock);
        assert!(!dir.is_daemon_alive().unwrap());
        fs::remove_dir_all(dir.path()).ok();
    }

    #[test]
    fn state_round_trip() {
        let dir = temp_dir();
        assert!(dir.read_state().unwrap().is_none());
        dir.write_state(&DaemonState {
            pid: 1,
            port: 2,
            token: "t".to_string(),
            version: "v".to_string(),
        })
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.state_path()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_eq!(dir.read_state().unwrap().unwrap().port, 2);
        dir.remove_state().unwrap();
        dir.remove_state().unwrap();
        assert!(dir.read_state().unwrap().is_none());
        fs::remove_dir_all(dir.path()).ok();
    }
}
