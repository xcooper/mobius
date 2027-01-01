//! The system prompts, each rendered from the caller's [`ClientContext`]: the
//! shell, the operating system, whether the caller is root, and what the answer
//! is for. The shell completion scripts send that context instead of a prompt
//! of their own, so a prompt is written once, here, and every caller gets it.

use crate::proto::{ClientContext, Purpose};

/// The system prompt for a request that names none.
pub fn system_prompt(context: &ClientContext) -> String {
    match context.purpose() {
        Purpose::Complete => completion(context),
        _ => chat(context),
    }
}

/// A conversation about the command line the caller is in.
fn chat(context: &ClientContext) -> String {
    format!(
        "You are a {} command expert on {}. The current directory is {:?}.",
        shell(context),
        platform(context),
        context.cwd
    )
}

/// One or more shell commands answering the line the caller is typing.
fn completion(context: &ClientContext) -> String {
    // A PowerShell user can be answered with its built-ins, which are commands
    // of the shell itself and so need no check.
    let builtins = if context.shell == "PowerShell" {
        " or PowerShell built-in commands"
    } else {
        ""
    };
    let user = if context.root {
        "the root user"
    } else {
        "a regular user"
    };
    format!(
        "You are a {} command assistant. \
Given a user request, generate one or more shell commands that fulfill the requirement. \
Separate multiple commands with semicolons (;) on a single line. \
You MUST use the 'check_cmd_exist' tool to verify that all commands are available and valid for {} before suggesting them. \
Only respond with valid commands{} for {}. \
Do not wrap in code blocks, format, or explain - output only the command(s) themselves. \
Let's do this step by step.",
        shell(context),
        platform(context),
        builtins,
        user,
    )
}

fn shell(context: &ClientContext) -> &str {
    if context.shell.is_empty() {
        "unknown shell"
    } else {
        &context.shell
    }
}

/// The operating system and, when the caller reported one, its release.
fn platform(context: &ClientContext) -> String {
    if context.os.is_empty() {
        return "an unknown system".to_string();
    }
    if context.os_release.is_empty() {
        return context.os.clone();
    }
    format!("{} ({})", context.os, context.os_release)
}

#[cfg(test)]
mod test {
    use super::*;

    fn context(
        purpose: Purpose,
        shell: &str,
        os: &str,
        os_release: &str,
        root: bool,
    ) -> ClientContext {
        ClientContext {
            cwd: "/caller/dir".to_string(),
            shell: shell.to_string(),
            path: String::new(),
            purpose: purpose as i32,
            os: os.to_string(),
            os_release: os_release.to_string(),
            root,
        }
    }

    #[test]
    fn a_chat_names_the_shell_the_system_and_the_directory() {
        let prompt = system_prompt(&context(
            Purpose::Chat,
            "Zsh",
            "MacOS",
            "macOS Sequoia",
            false,
        ));
        assert_eq!(
            prompt,
            "You are a Zsh command expert on MacOS (macOS Sequoia). The current directory is \"/caller/dir\"."
        );
    }

    #[test]
    fn a_chat_without_a_system_says_so() {
        let prompt = system_prompt(&context(Purpose::Chat, "", "", "", false));
        assert!(
            prompt.contains("unknown shell command expert on an unknown system"),
            "{prompt}"
        );
    }

    #[test]
    fn a_completion_asks_for_commands_for_the_caller() {
        let prompt = system_prompt(&context(Purpose::Complete, "Bash", "Linux", "", false));
        assert!(
            prompt.starts_with("You are a Bash command assistant."),
            "{prompt}"
        );
        assert!(
            prompt.contains("valid for Linux before suggesting"),
            "{prompt}"
        );
        assert!(
            prompt.contains("valid commands for a regular user"),
            "{prompt}"
        );
        assert!(prompt.contains("'check_cmd_exist' tool"), "{prompt}");
    }

    #[test]
    fn a_completion_for_root_and_for_powershell_names_them() {
        let prompt = system_prompt(&context(
            Purpose::Complete,
            "PowerShell",
            "Windows",
            "",
            true,
        ));
        assert!(
            prompt.contains("valid commands or PowerShell built-in commands for the root user"),
            "{prompt}"
        );
        assert!(
            prompt.contains("valid for Windows before suggesting"),
            "{prompt}"
        );
    }

    #[test]
    fn a_purpose_this_daemon_does_not_know_is_a_chat() {
        // A client of a later version may send one.
        let mut unknown = context(Purpose::Chat, "Zsh", "MacOS", "", false);
        unknown.purpose = 99;
        assert!(
            system_prompt(&unknown).contains("Zsh command expert"),
            "{unknown:?}"
        );
    }

    #[test]
    fn a_release_without_a_system_is_not_reported() {
        let prompt = system_prompt(&context(Purpose::Chat, "Zsh", "", "macOS Sequoia", false));
        assert!(prompt.contains("on an unknown system"), "{prompt}");
    }
}
