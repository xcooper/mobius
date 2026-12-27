use crate::config::{load_config, Config};
use crate::daemon::VERSION;
use crate::llm::{context_window, ToolEnv, LLM};
use crate::model::OS;
use crate::proto::mobius_server::Mobius;
use crate::proto::{
    ChatRequest, ChatResponse, ClientContext, PingRequest, PingResponse, ShutdownRequest,
    ShutdownResponse,
};
use crate::session::{validate_name, SessionStore, Turn, DEFAULT_SESSION};
use crate::utils::local_env::get_os;
use std::path::PathBuf;
use tokio::sync::watch;
use tonic::{Request, Response, Status};

/// Builds the LLM for one request. A parameter so that tests need no provider.
pub type LlmFactory = Box<dyn Fn(Config, ToolEnv) -> anyhow::Result<Box<dyn LLM>> + Send + Sync>;

pub struct MobiusService {
    llm_factory: LlmFactory,
    shutdown: watch::Sender<bool>,
    sessions: SessionStore,
}

impl MobiusService {
    pub fn new(
        llm_factory: LlmFactory,
        shutdown: watch::Sender<bool>,
        sessions: SessionStore,
    ) -> Self {
        MobiusService {
            llm_factory,
            shutdown,
            sessions,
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
        let ChatRequest {
            prompt,
            system_prompt,
            context,
            session,
            reset_session,
        } = request.into_inner();
        let context = context.unwrap_or_default();
        let session_name = session.unwrap_or_else(|| DEFAULT_SESSION.to_string());
        validate_name(&session_name).map_err(|e| Status::invalid_argument(format!("{e:#}")))?;
        // Read every time, so `mobius init` applies without a restart.
        let config = load_config().await.map_err(|e| {
            Status::failed_precondition(error_text(format!("can not load config: {}", e)))
        })?;
        let window = context_window(
            &config.llm.provider,
            &config.llm.model,
            config.llm.context_window,
        );
        let system_prompt = system_prompt.unwrap_or_else(|| default_sys_prompt(&context));
        let llm = (self.llm_factory)(config, tool_env(context))
            .map_err(|e| Status::failed_precondition(error_text(format!("{:#}", e))))?;

        // Held until the turn is recorded, so that calls to one session run in order.
        let mut session = self
            .sessions
            .lock(&session_name)
            .await
            .map_err(|e| Status::internal(error_text(format!("{:#}", e))))?;
        if reset_session {
            session
                .clear()
                .map_err(|e| Status::internal(error_text(format!("{:#}", e))))?;
        }
        let history = session.history(window);
        let text = llm
            .chat(&system_prompt, &history, &prompt)
            .await
            .map_err(|e| Status::internal(error_text(format!("{:#}", e))))?;
        session
            .record(
                Turn {
                    user: prompt,
                    assistant: text.clone(),
                },
                window,
            )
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
