use crate::daemon::DaemonDir;
use anyhow::Result;
use std::env;
use std::process::{Child, Command, Stdio};

/// Starts this executable as a background daemon.
///
/// The daemon must not keep any of our standard handles: in `$(mobius chat ...)`
/// the shell waits until every copy of stdout is closed, so it would hang for as
/// long as the daemon runs.
pub fn spawn_daemon(dir: &DaemonDir) -> Result<Child> {
    let mut command = Command::new(env::current_exe()?);
    command
        .args(["daemon", "run"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(dir.open_log()?)
        // Keeps the caller's directory free to be removed or unmounted.
        .current_dir(dir.path());
    // A relative path would mean something else from the new directory.
    if let (Some(config_home), Ok(cwd)) = (env::var_os("XDG_CONFIG_HOME"), env::current_dir()) {
        command.env("XDG_CONFIG_HOME", cwd.join(config_home));
    }
    detach(&mut command);
    Ok(command.spawn()?)
}

#[cfg(unix)]
fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // Out of the terminal's foreground group, so Ctrl-C does not reach it.
    command.process_group(0);
}

#[cfg(windows)]
fn detach(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);

    // Redirecting the child's output is not enough on Windows: a child gets every
    // inheritable handle, and ours are inheritable when the output is captured.
    for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: both calls accept any handle value and report failure by return
        // value. Failure means there is no such handle, so nothing can leak.
        unsafe {
            SetHandleInformation(GetStdHandle(id), HANDLE_FLAG_INHERIT, 0);
        }
    }
}
