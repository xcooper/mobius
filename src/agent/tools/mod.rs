mod shell;

use std::path::PathBuf;

pub use shell::CheckCmdExist;

/// Where tools run commands: the caller's environment, not the daemon's own.
#[derive(Debug, Clone, Default)]
pub struct ToolEnv {
    /// The caller's `PATH`; the process's own is used when unset.
    pub path: Option<String>,
    /// The caller's working directory; the process's own is used when unset.
    pub cwd: Option<PathBuf>,
}
