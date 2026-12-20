use log::debug;
use rig::tool::{Tool, ToolContext};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::process::Stdio;
use tokio::process::Command;

use crate::llm::ToolEnv;
use crate::model::Shell;
use crate::CommandExecutionError;

#[derive(Debug, Deserialize)]
pub struct CheckCmdExistArgs {
    cmds: Vec<String>,
    shell: Shell,
}

#[derive(Debug, Serialize)]
pub struct CheckCmdExistResp {
    result: HashMap<String, bool>,
}

pub struct CheckCmdExist {
    env: ToolEnv,
}

impl CheckCmdExist {
    pub fn new(env: ToolEnv) -> Self {
        CheckCmdExist { env }
    }

    async fn check_single_cmd(
        &self,
        cmd: &str,
        shell: &Shell,
    ) -> Result<bool, CommandExecutionError> {
        debug!("checking cmd: {}", cmd);
        let (program, flag, script) = match shell {
            Shell::Zsh => ("zsh", "-c", format!("command -v {}", cmd)),
            Shell::Bash => ("bash", "-c", format!("command -v {}", cmd)),
            Shell::PowerShell => (
                "pwsh",
                "-Command",
                format!("Get-Command -Name {} -ErrorAction SilentlyContinue", cmd),
            ),
        };
        let mut command = Command::new(program);
        command
            .args([flag, &script])
            .stdin(Stdio::null())
            .kill_on_drop(true);
        if let Some(path) = &self.env.path {
            command.env("PATH", path);
        }
        // The directory may have been removed since; the check works from anywhere.
        if let Some(cwd) = self.env.cwd.as_ref().filter(|p| p.is_dir()) {
            command.current_dir(cwd);
        }
        command
            .output()
            .await
            .map(|out| out.status.success())
            .map_err(CommandExecutionError::new)
    }
}

impl Tool for CheckCmdExist {
    const NAME: &'static str = "check_cmd_exist";

    type Error = CommandExecutionError;
    type Args = CheckCmdExistArgs;
    type Output = CheckCmdExistResp;

    fn description(&self) -> String {
        "Checks if all given commands exist in the system's PATH. Returns true if all commands are found, false otherwise.".to_string()
    }

    fn parameters(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "cmds": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "An array of command names to check for existence."
                },
                "shell": {
                    "type": "string",
                    "enum": ["Zsh", "Bash", "PowerShell"],
                    "description": "The shell the command runs in.",
                }
            },
            "required": ["cmds", "shell"]
        })
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        let cmds = &args.cmds;
        let shell = &args.shell;
        let mut all_results = HashMap::new();
        for cmd in cmds {
            let single_result = self.check_single_cmd(cmd, shell).await?;
            all_results.insert(cmd.clone(), single_result);
        }
        debug!("check command results: {:?}", all_results);
        Ok(CheckCmdExistResp {
            result: all_results,
        })
    }
}

#[cfg(all(test, unix))]
mod test {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn uses_the_callers_path() {
        let dir = std::env::temp_dir().join(format!("mobius-tool-{}", rand::random::<u64>()));
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("only-on-caller-path");
        fs::write(&exe, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();

        let with_path = CheckCmdExist::new(ToolEnv {
            path: Some(format!("{}:/usr/bin:/bin", dir.display())),
            cwd: None,
        });
        let without_path = CheckCmdExist::new(ToolEnv::default());
        let found = with_path
            .check_single_cmd("only-on-caller-path", &Shell::Bash)
            .await
            .unwrap();
        let missing = without_path
            .check_single_cmd("only-on-caller-path", &Shell::Bash)
            .await
            .unwrap();
        fs::remove_dir_all(&dir).ok();
        assert!(found);
        assert!(!missing);
    }
}
