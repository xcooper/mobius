use crate::agent::prompt;
use crate::llm::get_llm;
use crate::memory::{get_memory_dir, Memory};
use crate::proto::ClientContext;
use anyhow::Result;
use rig::{Agent, AgentBuilder};

pub async fn chat_agent(context: &ClientContext) -> Result<Agent> {
    let memory = Memory::open(get_memory_dir()?)?;
    let agent = AgentBuilder::new(get_llm().await?)
        .preamble(prompt::system_prompt(context))
        .memory(memory)
        .default_max_turns(4)
        .build();
    Ok(agent)
}
