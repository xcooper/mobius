use crate::model::HotKey;
use crate::model::Provider;
use crate::model::Shell;
use clap::ArgAction;
use clap::Parser;
use clap::Subcommand;

#[derive(Parser, Debug)]
#[command(about="A CLI for integrating with AI.", long_about=None)]
pub struct ParsedArgs {
    #[command(subcommand)]
    pub command: Commands,
    #[arg(short, long, action = ArgAction::Count, help = "Print debug information")]
    pub verbose: u8,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    #[command(arg_required_else_help = false, about = "Initialize configurations")]
    Init {
        #[arg(short, long, help = "The AI provider to use")]
        provider: Provider,
        #[arg(short, long, help = "The AI model to use, e.g., gpt-4o")]
        model: String,
        #[arg(short, long, help = "The API key for accessing the AI provider")]
        api_key: Option<String>,
        #[arg(
            long,
            help = "The URL for accessing the AI provider, only need by in-house LLMs."
        )]
        llm_url: Option<String>,
    },
    #[command(
        arg_required_else_help = true,
        about = "Sends the prompt along with the stdin to AI"
    )]
    Chat {
        #[arg(short, long, help = "The prompt, use '-' for reading from stdin")]
        prompt: String,
        #[arg(
            long,
            help = "The shell the answer is typed into, such as bash, zsh or power-shell. Detected when unset"
        )]
        shell: Option<Shell>,
        #[arg(
            long,
            help = "The conversation to continue. Defaults to $MOBIUS_SESSION, else to the current terminal. Not used yet"
        )]
        session: Option<String>,
        #[arg(long, help = "Clear the conversation before this prompt. Not used yet")]
        new_session: bool,
    },
    #[command(
        arg_required_else_help = true,
        about = "Answers with the shell command a prompt describes, as the ai: completion asks"
    )]
    Complete {
        #[arg(short, long, help = "The prompt, use '-' for reading from stdin")]
        prompt: String,
        #[arg(
            long,
            help = "The shell the command is typed into, such as bash, zsh or power-shell. Detected when unset"
        )]
        shell: Option<Shell>,
    },
    #[command(
        arg_required_else_help = false,
        about = "Generate CLI auto-complete script based on the OS and the shell"
    )]
    AutoComplete {
        #[arg(long, help = "The shell to inject the auto-complete")]
        shell: Option<Shell>,
        #[arg(
            long,
            help = "The default hot-key is CTRL+/.  Can set to ALT+/ if the default key does not work."
        )]
        hot_key: Option<HotKey>,
    },
    #[command(about = "Manage the background daemon that talks to the AI provider")]
    Daemon {
        #[command(subcommand)]
        action: DaemonAction,
    },
}

#[derive(Debug, Subcommand)]
pub enum DaemonAction {
    #[command(about = "Run the daemon in the foreground (other commands start it when needed)")]
    Run,
    #[command(about = "Show whether the daemon is running")]
    Status,
    #[command(about = "Stop the daemon")]
    Stop,
}
