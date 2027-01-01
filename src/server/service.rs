use crate::agent::prompt;
use crate::config::{load_config, Config};
use crate::daemon::VERSION;
use crate::llm::{ToolEnv, LLM};
use crate::proto::mobius_server::Mobius;
use crate::proto::{
    ChatRequest, ChatResponse, ClientContext, PingRequest, PingResponse, ShutdownRequest,
    ShutdownResponse,
};
use std::path::PathBuf;
use tokio::sync::watch;
use tonic::{Request, Response, Status};

/// Builds the LLM for one request. A parameter so that tests need no provider.
pub type LlmFactory = Box<dyn Fn(Config, ToolEnv) -> anyhow::Result<Box<dyn LLM>> + Send + Sync>;

pub struct MobiusService {
    llm_factory: LlmFactory,
    shutdown: watch::Sender<bool>,
}

impl MobiusService {
    pub fn new(llm_factory: LlmFactory, shutdown: watch::Sender<bool>) -> Self {
        MobiusService {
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
        // The session fields are not used until memory is wired into the agent.
        let ChatRequest {
            prompt, context, ..
        } = request.into_inner();
        let context = context.unwrap_or_default();
        // Read every time, so `mobius init` applies without a restart.
        let config = load_config().await.map_err(|e| {
            Status::failed_precondition(error_text(format!("can not load config: {}", e)))
        })?;
        // Written here from the caller's context, never sent by the caller.
        let system_prompt = prompt::system_prompt(&context);
        let llm = (self.llm_factory)(config, tool_env(context))
            .map_err(|e| Status::failed_precondition(error_text(format!("{:#}", e))))?;
        let text = llm
            .chat(&system_prompt, &[], &prompt)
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
