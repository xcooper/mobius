use crate::agent::prompt;
use crate::memory::{get_memory_dir, Memory};
use crate::proto::ClientContext;
use anyhow::Result;
use rig::providers::openai::{self, OpenAI};
use rig::{Agent, AgentBuilder};

pub fn chat_agent(context: &ClientContext) -> Result<Agent> {
    let memory = Memory::open(get_memory_dir()?)?;
    let agent = AgentBuilder::new(OpenAI::from_env()?.completion(openai::GPT_5_5))
        .preamble(prompt::system_prompt(context))
        .memory(memory)
        .build();
    Ok(agent)
}

pub fn complete_agent(context: &ClientContext) -> Result<Agent> {
    let memory = Memory::open(get_memory_dir()?)?;
    let agent = AgentBuilder::new(OpenAI::from_env()?.completion(openai::GPT_5_5))
        .preamble(prompt::system_prompt(context))
        .memory(memory)
        .build();
    Ok(agent)
}
