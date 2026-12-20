mod internal;
mod tools;

use crate::model::Provider;
use rig::completion::{CompletionRequest, Message};
use rig::operation::Completion;
use rig::providers::{gemini, openai};
use rig::tool::{tool_definition, Tool, ToolContext};
use rig::DynModel;

use crate::config::Config;
use crate::llm::internal::split_prompt_and_history;
use crate::llm::tools::CheckCmdExist;
use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use std::path::PathBuf;
use std::sync::Arc;

/// Upper bound on model round-trips when the model keeps calling tools.
const MAX_TOOL_ROUNDS: usize = 8;

/// Where tools run commands: the caller's environment, not the daemon's own.
#[derive(Debug, Clone, Default)]
pub struct ToolEnv {
    /// The caller's `PATH`; the process's own is used when unset.
    pub path: Option<String>,
    /// The caller's working directory; the process's own is used when unset.
    pub cwd: Option<PathBuf>,
}

#[async_trait]
pub trait LLM: Send + Sync {
    async fn chat(&self, system_prompt: &str, user_prompts: Vec<&str>) -> Result<String>;
}

struct GenericLLM {
    model: DynModel<Completion>,
    temperature: f64,
    tool_env: ToolEnv,
}

#[async_trait]
impl LLM for GenericLLM {
    async fn chat(&self, system_prompt: &str, user_prompts: Vec<&str>) -> Result<String> {
        let (last_user_prompt, _history) = split_prompt_and_history(user_prompts);
        let last_user_prompt = last_user_prompt.ok_or_else(|| anyhow!("the prompt is empty"))?;
        run_with_tools(
            &self.model,
            self.temperature,
            system_prompt,
            last_user_prompt,
            &CheckCmdExist::new(self.tool_env.clone()),
        )
        .await
    }
}

/// Sends the prompt and keeps answering tool calls until the model replies with text.
async fn run_with_tools(
    model: &DynModel<Completion>,
    temperature: f64,
    system_prompt: &str,
    prompt: Message,
    check_cmd: &CheckCmdExist,
) -> Result<String> {
    let mut request = CompletionRequest::new(prompt)
        .preamble(system_prompt)
        .tool(tool_definition(check_cmd))
        .temperature(temperature);

    for _ in 0..MAX_TOOL_ROUNDS {
        let response = model.call(request.clone()).await?;
        let calls: Vec<_> = response.tool_calls().cloned().collect();
        if calls.is_empty() {
            return Ok(response.text());
        }
        if let Some(message) = response.message() {
            request.chat_history.push(Arc::new(message));
        }
        for call in calls {
            let name = call.function.name.clone();
            let content = run_tool(check_cmd, &name, call.function.arguments).await;
            request
                .chat_history
                .push(Arc::new(Message::tool_result(call.id, name, content)));
        }
    }
    bail!("model kept calling tools past the round limit")
}

async fn run_tool(
    check_cmd: &CheckCmdExist,
    name: &str,
    arguments: serde_json::Map<String, serde_json::Value>,
) -> String {
    if name != CheckCmdExist::NAME {
        return format!("unknown tool: {name}");
    }
    let args = match serde_json::from_value(serde_json::Value::Object(arguments)) {
        Ok(args) => args,
        Err(e) => return format!("invalid arguments: {e}"),
    };
    match check_cmd.call(&mut ToolContext::default(), args).await {
        Ok(resp) => serde_json::to_string(&resp).unwrap_or_else(|e| e.to_string()),
        Err(e) => format!("error: {e}"),
    }
}

/// Builds the LLM the config describes. Fails if the config is incomplete.
pub fn get_llm(config: Config, tool_env: ToolEnv) -> Result<Box<dyn LLM>> {
    let llm = config.llm;
    let api_key = llm
        .api_key
        .ok_or_else(|| anyhow!("no API key configured, run `mobius init` with --api-key"))?;
    let model: DynModel<Completion> = match llm.provider {
        Provider::OpenAI => openai::OpenAI::new(api_key).completion(&llm.model).into(),
        Provider::Gemini => gemini::Gemini::new(api_key).completion(&llm.model).into(),
    };
    Ok(Box::new(GenericLLM {
        model,
        temperature: llm.default_temperature,
        tool_env,
    }))
}
