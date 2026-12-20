use crate::args_parser::{Commands, DaemonAction, ParsedArgs};
use crate::config::{default_config, save_config};
use crate::model::{HotKey, Shell};
use crate::proto::{ChatRequest, ClientContext};
use crate::utils::local_env::{get_cwd, get_shell};
use crate::{client, echo, server, CommandExecutionError};
use std::env;
use std::io::{stdin, Read};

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
        system_prompt,
    } = &args.command
    {
        let mut user_prompt = String::from(prompt);
        if prompt == "-" {
            let mut stdin = stdin().lock();
            stdin
                .read_to_string(&mut user_prompt)
                .map_err(|_| CommandExecutionError::new("can not read stdin"))?;
        }
        let request = ChatRequest {
            prompt: user_prompt,
            system_prompt: system_prompt.clone(),
            context: Some(caller_context()),
        };
        let reply = client::chat(request)
            .await
            .map_err(|e| CommandExecutionError::new(format!("{:#}", e)))?;
        echo!(reply);
        return Ok(());
    }
    Err(CommandExecutionError::new("invalid command"))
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

/// What the daemon needs to know about the terminal this command runs in.
fn caller_context() -> ClientContext {
    let shell: &str = get_shell().map(Shell::into).unwrap_or("unknown");
    ClientContext {
        cwd: get_cwd()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "unknown".to_string()),
        shell: shell.to_string(),
        path: env::var("PATH").unwrap_or_default(),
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
