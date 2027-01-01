use crate::config::{load_config, Config};
use crate::model::Provider;
use anyhow::{anyhow, Context, Result};
use rig::operation::Completion;
use rig::providers::{gemini, openai};
use rig::DynModel;

pub async fn get_llm() -> Result<DynModel<Completion>> {
    let config: Config = load_config().await.context("can not load config")?;
    let llm = config.llm;
    let api_key = llm
        .api_key
        .ok_or_else(|| anyhow!("no API key configured, run `mobius init` with --api-key"))?;
    let model: DynModel<Completion> = match llm.provider {
        Provider::OpenAI => openai::OpenAI::new(api_key).completion(&llm.model).into(),
        Provider::Gemini => gemini::Gemini::new(api_key).completion(&llm.model).into(),
    };
    Ok(model)
}
