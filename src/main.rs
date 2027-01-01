use clap::Parser;
use log::error;
use mobius::args_parser::{Commands, ParsedArgs};
use mobius::command::{do_autocomplete, do_chat, do_complete, do_daemon, do_init};
use std::env;
use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    let args = ParsedArgs::parse();
    let mut log_lv = log::Level::Info;
    if env::var("DEBUG").is_ok() || args.verbose > 0 {
        log_lv = log::Level::Debug;
    }
    simple_logger::init_with_level(log_lv).unwrap();
    let result = match args.command {
        Commands::Init { .. } => do_init(&args).await,
        Commands::Chat { .. } => do_chat(&args).await,
        Commands::Complete { .. } => do_complete(&args).await,
        Commands::AutoComplete { .. } => do_autocomplete(&args).await,
        Commands::Daemon { .. } => do_daemon(&args).await,
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            error!("{}", e);
            ExitCode::FAILURE
        }
    }
}
