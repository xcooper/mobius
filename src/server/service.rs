use crate::agent::root::chat_agent;
use crate::daemon::VERSION;
use crate::proto::mobius_server::Mobius;
use crate::proto::{
    ChatRequest, ChatResponse, PingRequest, PingResponse, ShutdownRequest, ShutdownResponse,
};
use tokio::sync::watch;
use tonic::{Request, Response, Status};

pub struct MobiusService {
    shutdown: watch::Sender<bool>,
}

impl MobiusService {
    pub fn new(shutdown: watch::Sender<bool>) -> Self {
        MobiusService { shutdown }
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
        // Built per request, so `mobius init` applies without a restart.
        let agent = chat_agent(&context)
            .await
            .map_err(|e| Status::failed_precondition(error_text(format!("{:#}", e))))?;
        let response = agent
            .prompt(prompt)
            .await
            .map_err(|e| Status::internal(error_text(format!("{:#}", e))))?;
        Ok(Response::new(ChatResponse {
            text: response.output(),
        }))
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

#[cfg(test)]
mod test {
    use super::error_text;

    #[test]
    fn long_messages_are_cut_on_a_character_boundary() {
        // Two bytes a character: the cut at 4000 bytes must not split one.
        let text = error_text("é".repeat(3000));
        assert!(text.ends_with("..."));
        assert!(text.len() <= 4003);
        assert_eq!(error_text("short".to_string()), "short");
    }
}
