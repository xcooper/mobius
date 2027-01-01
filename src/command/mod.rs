use crate::args_parser::{Commands, DaemonAction, ParsedArgs};
use crate::config::{default_config, save_config};
use crate::model::{HotKey, Shell, OS};
use crate::proto::{ChatRequest, ClientContext, Purpose};
use crate::utils::local_env::{get_cwd, get_os, get_os_release, get_shell, is_root};
use crate::{client, echo, server, CommandExecutionError};
use std::env;
use std::io::{stdin, Read};

/// The session used when the caller names none.
const DEFAULT_SESSION: &str = "default";

pub async fn do_init(args: &ParsedArgs) -> Result<(), CommandExecutionError> {
    let cmd = &args.command;
    if let Commands::Init {
        api_key,
        llm_url,
        model,
        provider,
    } = cmd
    {
        let mut new_config = default_config();
        new_config.llm.provider = provider.clone();
        new_config.llm.model = model.clone();
        if let Some(u) = llm_url {
            new_config.llm.url = Some(u.clone());
        }
        if let Some(key) = api_key {
            new_config.llm.api_key = Some(key.clone());
        }
        if save_config(&new_config).is_err() {
            return Err(CommandExecutionError::new("Failed to save config"));
        }
    }
    Ok(())
}

pub async fn do_chat(args: &ParsedArgs) -> Result<(), CommandExecutionError> {
    if let Commands::Chat {
        prompt,
        shell,
        session,
        new_session,
    } = &args.command
    {
        let request = ChatRequest {
            prompt: read_prompt(prompt)?,
            context: Some(caller_context(Purpose::Chat, shell.as_ref())),
            session: Some(session_name(session.as_deref())),
            reset_session: *new_session,
        };
        return send(request).await;
    }
    Err(CommandExecutionError::new("invalid command"))
}

/// The command line a prompt describes, for the `ai:` completion. It is not a
/// conversation: nothing of it is kept.
pub async fn do_complete(args: &ParsedArgs) -> Result<(), CommandExecutionError> {
    if let Commands::Complete { prompt, shell } = &args.command {
        let request = ChatRequest {
            prompt: read_prompt(prompt)?,
            context: Some(caller_context(Purpose::Complete, shell.as_ref())),
            session: None,
            reset_session: false,
        };
        return send(request).await;
    }
    Err(CommandExecutionError::new("invalid command"))
}

async fn send(request: ChatRequest) -> Result<(), CommandExecutionError> {
    client::send_request(request)
        .await
        .map(|reply| echo!(reply))
        .map_err(|e| CommandExecutionError::new(format!("{:#}", e)))
}

/// The prompt the caller wrote, or its stdin when the prompt is `-`.
fn read_prompt(prompt: &str) -> Result<String, CommandExecutionError> {
    if prompt != "-" {
        return Ok(prompt.to_string());
    }
    let mut user_prompt = String::new();
    stdin()
        .lock()
        .read_to_string(&mut user_prompt)
        .map_err(|_| CommandExecutionError::new("can not read stdin"))?;
    Ok(user_prompt)
}

pub async fn do_daemon(args: &ParsedArgs) -> Result<(), CommandExecutionError> {
    let Commands::Daemon { action } = &args.command else {
        return Err(CommandExecutionError::new("invalid command"));
    };
    let result = match action {
        DaemonAction::Run => server::run().await,
        DaemonAction::Status => client::status().await.map(|status| match status {
            Some(s) => echo!(format!(
                "running (pid {}, version {}, port {})",
                s.pid, s.version, s.port
            )),
            None => echo!("not running"),
        }),
        DaemonAction::Stop => client::stop().await.map(|stopped| {
            echo!(if stopped { "stopped" } else { "not running" });
        }),
    };
    result.map_err(|e| CommandExecutionError::new(format!("{:#}", e)))
}

/// The session a chat continues: the one named, else `MOBIUS_SESSION`, else the
/// current terminal's.
fn session_name(named: Option<&str>) -> String {
    named
        .map(str::to_string)
        .or_else(|| env::var("MOBIUS_SESSION").ok().filter(|s| !s.is_empty()))
        .or_else(terminal_session)
        .unwrap_or_else(|| DEFAULT_SESSION.to_string())
}

/// The terminal's device name, such as `dev_ttys003`. `None` if no standard
/// stream is a terminal, or on platforms without device names.
#[cfg(unix)]
fn terminal_session() -> Option<String> {
    use std::ffi::CStr;
    // Any standard stream may be the terminal: stdout is a pipe inside `$(...)`.
    let device = [0, 1, 2].into_iter().find_map(|fd| {
        let mut buf = [0 as libc::c_char; 256];
        // SAFETY: `buf` is valid for the length passed. On success the call writes
        // a NUL-terminated name into it.
        let status = unsafe { libc::ttyname_r(fd, buf.as_mut_ptr(), buf.len()) };
        if status != 0 {
            return None;
        }
        // SAFETY: the call above succeeded, so `buf` holds a NUL-terminated string.
        let name = unsafe { CStr::from_ptr(buf.as_ptr()) };
        Some(name.to_string_lossy().into_owned())
    })?;
    session_from_device(&device)
}

#[cfg(not(unix))]
fn terminal_session() -> Option<String> {
    None
}

/// Turns a device path into a session name: `/dev/ttys003` becomes `dev_ttys003`.
fn session_from_device(device: &str) -> Option<String> {
    let name: String = device
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    Some(name).filter(|name| !name.is_empty() && name.len() <= 64)
}

/// What the daemon needs to know about the terminal this command runs in,
/// for an answer that is `purpose`. A completion is answered for the shell it
/// is typed into; the daemon reads none of this itself, as it belongs to the
/// caller and not to the daemon.
fn caller_context(purpose: Purpose, shell: Option<&Shell>) -> ClientContext {
    let shell: &str = shell
        .cloned()
        .or_else(|| get_shell().ok())
        .map(Shell::into)
        .unwrap_or("unknown");
    ClientContext {
        cwd: get_cwd()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "unknown".to_string()),
        shell: shell.to_string(),
        path: env::var("PATH").unwrap_or_default(),
        purpose: purpose as i32,
        os: get_os().map(OS::into).unwrap_or("unknown").to_string(),
        os_release: get_os_release().unwrap_or_default(),
        root: is_root(),
    }
}

pub async fn do_autocomplete(args: &ParsedArgs) -> Result<(), CommandExecutionError> {
    if let Commands::AutoComplete { shell, hot_key } = &args.command {
        let env_val = hot_key
            .as_ref()
            .map_or(HotKey::CtrlSlash.to_env(), HotKey::to_env);
        return match env::consts::OS {
            "linux" => {
                if let Some(s) = shell {
                    return if s == &Shell::Bash {
                        echo!(format!("MOBIUS_KEY_BINDING={}", env_val));
                        fix_eof(
                            include_str!("../../scripts/bash_autocomplete.bash"),
                            "linux",
                        );
                        Ok(())
                    } else if s == &Shell::Zsh {
                        echo!(format!("MOBIUS_KEY_BINDING={}", env_val));
                        fix_eof(include_str!("../../scripts/zsh_autocomplete.zsh"), "linux");
                        Ok(())
                    } else if s == &Shell::PowerShell {
                        echo!(format!("$MOBIUS_KEY_BINDING = \"{}\"", env_val));
                        fix_eof(include_str!("../../scripts/pwsh_autocomplete.ps1"), "linux");
                        Ok(())
                    } else {
                        Err(CommandExecutionError::new("Must specify shell"))
                    };
                } else {
                    Err(CommandExecutionError::new("Unsupported Platform"))
                }
            }
            "macos" => {
                echo!(format!("MOBIUS_KEY_BINDING={}", env_val));
                fix_eof(include_str!("../../scripts/zsh_autocomplete.zsh"), "macos");
                Ok(())
            }
            "windows" => {
                echo!(format!("$MOBIUS_KEY_BINDING = \"{}\"", env_val));
                fix_eof(
                    include_str!("../../scripts/pwsh_autocomplete.ps1"),
                    "windows",
                );
                Ok(())
            }
            _ => Err(CommandExecutionError::new("Unsupported Platform")),
        };
    }
    Err(CommandExecutionError::new("invalid command"))
}

fn fix_eof(file_content: &str, os: &str) {
    match os {
        "linux" | "macos" => {
            echo!(file_content.replace("\r\n", "\n"));
        }
        "windows" => {
            if !file_content.contains("\r\n") {
                echo!(file_content.replace("\n", "\r\n"));
            } else {
                echo!(file_content.to_string());
            }
        }
        _ => panic!("Unsupported platform"),
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn device_paths_become_session_names() {
        assert_eq!(
            session_from_device("/dev/ttys003").as_deref(),
            Some("_dev_ttys003")
        );
        assert_eq!(session_from_device(""), None);
    }

    #[test]
    fn an_explicit_name_wins() {
        assert_eq!(session_name(Some("work")), "work");
    }

    #[test]
    fn a_completion_context_names_its_purpose_and_shell() {
        let context = caller_context(Purpose::Complete, Some(&Shell::Bash));
        assert_eq!(context.purpose, Purpose::Complete as i32);
        assert_eq!(context.shell, "Bash");
        assert_eq!(
            caller_context(Purpose::Chat, None).purpose,
            Purpose::Chat as i32
        );
    }

    #[test]
    fn a_prompt_is_itself_unless_it_reads_stdin() {
        assert_eq!(read_prompt("hi").unwrap(), "hi");
    }
}
