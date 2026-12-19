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
use async_trait::async_trait;
use std::error::Error;
use std::sync::Arc;

/// Upper bound on model round-trips when the model keeps calling tools.
const MAX_TOOL_ROUNDS: usize = 8;

#[async_trait(?Send)]
pub trait LLM {
    async fn chat(
        &self,
        system_prompt: &str,
        user_prompts: Vec<&str>,
    ) -> Result<String, Box<dyn Error>>;
}

struct GenericLLM<'a> {
    config: &'a Config,
}

#[async_trait(?Send)]
impl LLM for GenericLLM<'_> {
    async fn chat(
        &self,
        system_prompt: &str,
        user_prompts: Vec<&str>,
    ) -> Result<String, Box<dyn Error>> {
        let llm = &self.config.llm;
        let api_key = llm.api_key.clone().unwrap();
        let prompt_histories = split_prompt_and_history(user_prompts);
        let last_user_prompt = prompt_histories.0.unwrap();
        let model: DynModel<Completion> = match llm.provider {
            Provider::OpenAI => openai::OpenAI::new(api_key).completion(&llm.model).into(),
            Provider::Gemini => gemini::Gemini::new(api_key).completion(&llm.model).into(),
        };
        run_with_tools(
            model,
            llm.default_temperature,
            system_prompt,
            last_user_prompt,
        )
        .await
    }
}

/// Sends the prompt and keeps answering tool calls until the model replies with text.
async fn run_with_tools(
    model: DynModel<Completion>,
    temperature: f64,
    system_prompt: &str,
    prompt: Message,
) -> Result<String, Box<dyn Error>> {
    let mut request = CompletionRequest::new(prompt)
        .preamble(system_prompt)
        .tool(tool_definition(&CheckCmdExist))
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
            let content = run_tool(&name, call.function.arguments).await;
            request
                .chat_history
                .push(Arc::new(Message::tool_result(call.id, name, content)));
        }
    }
    Err("model kept calling tools past the round limit".into())
}

async fn run_tool(name: &str, arguments: serde_json::Map<String, serde_json::Value>) -> String {
    if name != CheckCmdExist::NAME {
        return format!("unknown tool: {name}");
    }
    let args = match serde_json::from_value(serde_json::Value::Object(arguments)) {
        Ok(args) => args,
        Err(e) => return format!("invalid arguments: {e}"),
    };
    match CheckCmdExist.call(&mut ToolContext::default(), args).await {
        Ok(resp) => serde_json::to_string(&resp).unwrap_or_else(|e| e.to_string()),
        Err(e) => format!("error: {e}"),
    }
}

pub fn get_llm(config: &Config) -> Box<dyn LLM + '_> {
    Box::new(GenericLLM { config })
}
