use anyhow::{anyhow, Result};

use crate::model::{Shell, OS};
use std::env::consts;
use std::env::var;
use std::env::current_dir;
use std::path::PathBuf;
use std::process::Command;

pub fn get_os() -> Result<OS> {
    let os_str = consts::OS;
    match os_str {
        "windows" => Result::Ok(OS::Windows),
        "macos" => Result::Ok(OS::MacOS),
        "linux" => Result::Ok(OS::Linux),
        _ => Result::Err(anyhow!("OS is unsupported")),
    }
}

pub fn get_shell() -> Result<Shell> {
    let os = get_os()?;
    if os == OS::Windows {
        if let Ok(val) = var("ShellId") {
            if val.to_lowercase().contains("powershell") {
                return Ok(Shell::PowerShell);
            }
        }
    } else if let Ok(val) = var("SHELL") {
        let lower = val.to_lowercase();
        if lower.contains("zsh") {
            return Ok(Shell::Zsh);
        } else if lower.contains("bash") {
            return Ok(Shell::Bash);
        }
    }
    Err(anyhow!("Unable to detect shell"))
}

pub fn get_cwd() -> Result<PathBuf> {
    current_dir().map_err(|e| anyhow!("Unable to get current working directory: {}", e))
}

/// The name of the caller's operating system release, such as
/// `macOS Sequoia`. `None` where there is no such name to read.
pub fn get_os_release() -> Option<String> {
    match consts::OS {
        "macos" => Command::new("sw_vers")
            .arg("-productName")
            .output()
            .ok()
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
            .filter(|name| !name.is_empty()),
        "linux" => std::fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|content| release_name(&content)),
        _ => None,
    }
}

/// The `NAME` of an os-release file, without the quotes around it.
fn release_name(content: &str) -> Option<String> {
    content
        .lines()
        .find_map(|line| line.strip_prefix("NAME="))
        .map(|name| name.trim().trim_matches('"').to_string())
        .filter(|name| !name.is_empty())
}

/// Whether the caller runs as root, which changes the commands that work.
#[cfg(unix)]
pub fn is_root() -> bool {
    // SAFETY: `geteuid` reads a process attribute and has no preconditions.
    unsafe { libc::geteuid() == 0 }
}

/// Windows has no root: its administrators are ordinary users to the shell.
#[cfg(not(unix))]
pub fn is_root() -> bool {
    false
}

#[cfg(test)]
mod test {
    use super::{get_cwd, get_os, get_os_release, get_shell, release_name};
    use crate::model::{Shell, OS};

    #[test]
    fn test_get_os() {
        assert!([OS::Windows, OS::Linux, OS::MacOS].contains(&get_os().unwrap()));
    }

    #[test]
    fn test_get_shell() {
        assert!([Shell::Bash, Shell::Zsh, Shell::PowerShell].contains(&get_shell().unwrap()));
    }

    #[test]
    fn test_release_name() {
        let content = "NAME=\"Debian GNU/Linux 12 (bookworm)\"\nID=debian\n";
        assert_eq!(
            release_name(content).as_deref(),
            Some("Debian GNU/Linux 12 (bookworm)")
        );
        assert_eq!(release_name("ID=debian\n"), None);
    }

    #[test]
    fn test_get_os_release() {
        // Whether a name is found depends on the system running the test.
        let release = get_os_release();
        assert!(release.is_none_or(|name| !name.is_empty() && !name.ends_with('\n')));
    }

    #[test]
    fn test_get_cwd() {
        let cwd = get_cwd().unwrap();
        assert!(cwd.is_absolute());
    }
}
