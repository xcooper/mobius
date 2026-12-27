mod tools;

use crate::model::Provider;
use rig::completion::{CompletionRequest, Message};
use rig::operation::Completion;
use rig::providers::{gemini, openai};
use rig::tool::{tool_definition, Tool, ToolContext};
use rig::DynModel;

use crate::config::Config;
use crate::llm::tools::CheckCmdExist;
use crate::session::Turn;
use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use log::warn;
use std::path::PathBuf;
use std::sync::Arc;

/// Upper bound on model round-trips when the model keeps calling tools.
const MAX_TOOL_ROUNDS: usize = 8;

/// Window assumed for a model the table does not know. Small on purpose: a
/// request over the real window fails, while one under it only costs history.
const UNKNOWN_CONTEXT_WINDOW: u64 = 8_192;

/// The tokens a model accepts in one request. The config can override it.
pub fn context_window(provider: &Provider, model: &str, configured: Option<u64>) -> u64 {
    if let Some(window) = configured {
        return window;
    }
    known_context_window(provider, model).unwrap_or_else(|| {
        warn!("unknown context window for model {model}, assuming {UNKNOWN_CONTEXT_WINDOW} tokens; set context_window in the config");
        UNKNOWN_CONTEXT_WINDOW
    })
}

fn known_context_window(provider: &Provider, model: &str) -> Option<u64> {
    let window = match (provider, model) {
        (Provider::OpenAI, "gpt-3.5-turbo") => 16_385,
        (Provider::OpenAI, "gpt-4") => 8_192,
        (Provider::OpenAI, "gpt-4-turbo" | "gpt-4o" | "gpt-4o-mini") => 128_000,
        (Provider::OpenAI, "gpt-4.1" | "gpt-4.1-mini" | "gpt-4.1-nano") => 1_047_576,
        (Provider::Gemini, "gemini-2.0-flash" | "gemini-2.5-flash" | "gemini-2.5-pro") => 1_048_576,
        _ => return None,
    };
    Some(window)
}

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
    /// `history` is the session's earlier turns, oldest first.
    async fn chat(&self, system_prompt: &str, history: &[Turn], prompt: &str) -> Result<String>;
}

struct GenericLLM {
    model: DynModel<Completion>,
    temperature: f64,
    tool_env: ToolEnv,
}

#[async_trait]
impl LLM for GenericLLM {
    async fn chat(&self, system_prompt: &str, history: &[Turn], prompt: &str) -> Result<String> {
        if prompt.is_empty() {
            return Err(anyhow!("the prompt is empty"));
        }
        let history: Vec<Message> = history
            .iter()
            .flat_map(|turn| {
                [
                    Message::user(&turn.user),
                    Message::assistant(&turn.assistant),
                ]
            })
            .collect();
        run_with_tools(
            &self.model,
            self.temperature,
            system_prompt,
            history,
            prompt,
            &CheckCmdExist::new(self.tool_env.clone()),
        )
        .await
    }
}

/// Sends the prompt after the history and keeps answering tool calls until the
/// model replies with text.
async fn run_with_tools(
    model: &DynModel<Completion>,
    temperature: f64,
    system_prompt: &str,
    history: Vec<Message>,
    prompt: &str,
    check_cmd: &CheckCmdExist,
) -> Result<String> {
    // The prompt is the last message of the new request; the history goes before it.
    let mut request = CompletionRequest::new(Message::user(prompt))
        .preamble(system_prompt)
        .tool(tool_definition(check_cmd))
        .temperature(temperature);
    request
        .chat_history
        .splice(0..0, history.into_iter().map(Arc::new));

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

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn known_models_use_their_window() {
        assert_eq!(
            context_window(&Provider::OpenAI, "gpt-3.5-turbo", None),
            16_385
        );
        assert_eq!(
            context_window(&Provider::Gemini, "gemini-2.5-pro", None),
            1_048_576
        );
    }

    #[test]
    fn the_config_overrides_the_table() {
        assert_eq!(
            context_window(&Provider::OpenAI, "gpt-4o", Some(4_000)),
            4_000
        );
    }

    #[test]
    fn unknown_models_get_the_small_default() {
        assert_eq!(
            context_window(&Provider::OpenAI, "some-new-model", None),
            UNKNOWN_CONTEXT_WINDOW
        );
    }
}
