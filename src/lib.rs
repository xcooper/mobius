use std::{error::Error, fmt::Display};

pub mod agent;
pub mod args_parser;
pub mod client;
pub mod command;
pub mod config;
pub mod daemon;
pub mod llm;
pub mod memory;
pub mod model;
pub mod proto;
pub mod server;
pub mod utils;

macro_rules! echo {
    ($arg:expr) => {
        println!("{}", $arg)
    };
}

pub(crate) use echo;

#[derive(Debug)]
pub struct CommandExecutionError {
    error_message: String,
}

impl CommandExecutionError {
    fn new<T>(msg: T) -> Self
    where
        T: ToString,
    {
        CommandExecutionError {
            error_message: msg.to_string(),
        }
    }
}

impl Error for CommandExecutionError {}

impl Display for CommandExecutionError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "command exec with error: {}", self.error_message)
    }
}
