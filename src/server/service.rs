use crate::config::{load_config_from, Config};
use crate::daemon::VERSION;
use crate::llm::{ToolEnv, LLM};
use crate::model::OS;
use crate::proto::mobius_server::Mobius;
use crate::proto::{
    ChatRequest, ChatResponse, ClientContext, PingRequest, PingResponse, ShutdownRequest,
    ShutdownResponse,
};
use crate::utils::local_env::get_os;
use std::path::PathBuf;
use tokio::sync::watch;
use tonic::{Request, Response, Status};

/// Builds the LLM for one request. A parameter so that tests need no provider.
pub type LlmFactory = Box<dyn Fn(Config, ToolEnv) -> anyhow::Result<Box<dyn LLM>> + Send + Sync>;

pub struct MobiusService {
    config_path: PathBuf,
    llm_factory: LlmFactory,
    shutdown: watch::Sender<bool>,
}

impl MobiusService {
    pub fn new(
        config_path: PathBuf,
        llm_factory: LlmFactory,
        shutdown: watch::Sender<bool>,
    ) -> Self {
        MobiusService {
            config_path,
            llm_factory,
            shutdown,
        }
    }
}

#[tonic::async_trait]
impl Mobius for MobiusService {
    async fn ping(&self, _: Request<PingRequest>) -> Result<Response<PingResponse>, Status> {
        Ok(Response::new(PingResponse {
            version: VERSION.to_string(),
            pid: std::process::id(),
        }))
    }

    async fn shutdown(
        &self,
        _: Request<ShutdownRequest>,
    ) -> Result<Response<ShutdownResponse>, Status> {
        self.shutdown.send_replace(true);
        Ok(Response::new(ShutdownResponse {}))
    }

    async fn chat(&self, request: Request<ChatRequest>) -> Result<Response<ChatResponse>, Status> {
        let request = request.into_inner();
        let context = request.context.unwrap_or_default();
        // Read every time, so `mobius init` applies without a restart.
        let config = load_config_from(&self.config_path).await.map_err(|e| {
            Status::failed_precondition(error_text(format!("can not load config: {}", e)))
        })?;
        let system_prompt = request
            .system_prompt
            .unwrap_or_else(|| default_sys_prompt(&context));
        let llm = (self.llm_factory)(config, tool_env(context))
            .map_err(|e| Status::failed_precondition(error_text(format!("{:#}", e))))?;
        let text = llm
            .chat(&system_prompt, vec![&request.prompt])
            .await
            .map_err(|e| Status::internal(error_text(format!("{:#}", e))))?;
        Ok(Response::new(ChatResponse { text }))
    }
}

fn tool_env(context: ClientContext) -> ToolEnv {
    ToolEnv {
        path: Some(context.path).filter(|p| !p.is_empty()),
        cwd: Some(PathBuf::from(context.cwd)),
    }
}

fn default_sys_prompt(context: &ClientContext) -> String {
    let os: &str = get_os().map(OS::into).unwrap_or("unknown");
    format!(
        "You are a {} command expert on {}. The current directory is {:?}.",
        context.shell, os, context.cwd,
    )
}

/// Shortens a message to fit in the HTTP/2 headers that carry a gRPC status.
/// An oversized one would reach the client as an unrelated transport error.
fn error_text(mut message: String) -> String {
    const MAX_BYTES: usize = 4000;
    if message.len() > MAX_BYTES {
        let mut end = MAX_BYTES;
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        message.truncate(end);
        message.push_str("...");
    }
    message
}
