use super::*;
use crate::config::{use_test_config, Config};
use crate::llm::{ToolEnv, LLM};
use crate::proto::mobius_client::MobiusClient;
use crate::proto::{ChatRequest, ClientContext, PingRequest, ShutdownRequest};
use crate::session::{SessionStore, Turn};
use std::path::PathBuf;
use tokio::task::JoinHandle;
use tonic::transport::Channel;
use tonic::Code;

const TOKEN: &str = "secret";

/// Replies with what it was given, and with the user prompts of the history.
struct EchoLlm(ToolEnv);

#[tonic::async_trait]
impl LLM for EchoLlm {
    async fn chat(&self, system_prompt: &str, history: &[Turn], prompt: &str) -> Result<String> {
        if prompt == "fail" {
            anyhow::bail!("provider said no {}", "é".repeat(50_000));
        }
        let path = self.0.path.clone().unwrap_or_default();
        let earlier: Vec<&str> = history.iter().map(|turn| turn.user.as_str()).collect();
        Ok(format!(
            "{system_prompt}|{prompt}|{path}|{}",
            earlier.join(",")
        ))
    }
}

fn echo_llm(_: Config, env: ToolEnv) -> Result<Box<dyn LLM>> {
    Ok(Box::new(EchoLlm(env)))
}

fn config_file(content: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("mobius-{}.toml", rand::random::<u64>()));
    std::fs::write(&path, content).unwrap();
    path
}

fn valid_config() -> PathBuf {
    config_file("[llm]\nprovider = \"OpenAI\"\nmodel = \"m\"\ndefault_temperature = 0.0\n")
}

async fn start(factory: service::LlmFactory) -> (MobiusClient<Channel>, JoinHandle<Result<()>>) {
    start_in(temp_sessions(), factory).await
}

fn temp_sessions() -> PathBuf {
    std::env::temp_dir().join(format!("mobius-sessions-{}", rand::random::<u64>()))
}

/// Starts a daemon whose sessions are kept in `sessions`.
async fn start_in(
    sessions: PathBuf,
    factory: service::LlmFactory,
) -> (MobiusClient<Channel>, JoinHandle<Result<()>>) {
    start_with(valid_config(), sessions, factory).await
}

/// Starts a daemon that reads `config` instead of the user's own config file.
async fn start_with(
    config: PathBuf,
    sessions: PathBuf,
    factory: service::LlmFactory,
) -> (MobiusClient<Channel>, JoinHandle<Result<()>>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (shutdown, receiver) = watch::channel(false);
    let sessions = SessionStore::open(sessions).unwrap();
    let service = MobiusService::new(factory, shutdown, sessions);
    // The test runtime has one thread, so the server task sees this too.
    use_test_config(config);
    let server = tokio::spawn(serve(listener, service, TOKEN.to_string(), receiver));
    (MobiusClient::connect(url).await.unwrap(), server)
}

fn with_token<T>(message: T) -> Request<T> {
    let mut request = Request::new(message);
    let token = TOKEN.parse().unwrap();
    request.metadata_mut().insert(TOKEN_HEADER, token);
    request
}

fn chat_request(prompt: &str, system_prompt: Option<&str>) -> Request<ChatRequest> {
    with_token(ChatRequest {
        prompt: prompt.to_string(),
        system_prompt: system_prompt.map(str::to_string),
        context: Some(ClientContext {
            cwd: "/caller/dir".to_string(),
            shell: "ZSH".to_string(),
            path: "/caller/bin".to_string(),
        }),
        session: None,
        reset_session: false,
    })
}

fn session_request(prompt: &str, session: &str, reset_session: bool) -> Request<ChatRequest> {
    let mut request = chat_request(prompt, Some("sys"));
    request.get_mut().session = Some(session.to_string());
    request.get_mut().reset_session = reset_session;
    request
}

#[tokio::test]
async fn chat_round_trip() {
    let (mut client, _server) = start(Box::new(echo_llm)).await;
    let reply = client.chat(chat_request("hi", Some("sys"))).await.unwrap();
    assert_eq!(reply.into_inner().text, "sys|hi|/caller/bin|");
}

#[tokio::test]
async fn follow_up_calls_see_the_earlier_turns() {
    let (mut client, _server) = start(Box::new(echo_llm)).await;
    client
        .chat(session_request("one", "work", false))
        .await
        .unwrap();
    client
        .chat(session_request("two", "work", false))
        .await
        .unwrap();
    let reply = client
        .chat(session_request("three", "work", false))
        .await
        .unwrap();
    assert_eq!(reply.into_inner().text, "sys|three|/caller/bin|one,two");
}

#[tokio::test]
async fn sessions_are_separate() {
    let (mut client, _server) = start(Box::new(echo_llm)).await;
    client
        .chat(session_request("one", "work", false))
        .await
        .unwrap();
    let reply = client
        .chat(session_request("two", "home", false))
        .await
        .unwrap();
    assert_eq!(reply.into_inner().text, "sys|two|/caller/bin|");
}

#[tokio::test]
async fn reset_starts_the_session_over() {
    let (mut client, _server) = start(Box::new(echo_llm)).await;
    client
        .chat(session_request("one", "work", false))
        .await
        .unwrap();
    let reply = client
        .chat(session_request("two", "work", true))
        .await
        .unwrap();
    assert_eq!(reply.into_inner().text, "sys|two|/caller/bin|");
}

#[tokio::test]
async fn a_failed_call_leaves_no_turn() {
    let (mut client, _server) = start(Box::new(echo_llm)).await;
    client
        .chat(session_request("one", "work", false))
        .await
        .unwrap();
    client
        .chat(session_request("fail", "work", false))
        .await
        .unwrap_err();
    let reply = client
        .chat(session_request("two", "work", false))
        .await
        .unwrap();
    assert_eq!(reply.into_inner().text, "sys|two|/caller/bin|one");
}

#[tokio::test]
async fn sessions_survive_a_restart() {
    let sessions = temp_sessions();
    let (mut client, server) = start_in(sessions.clone(), Box::new(echo_llm)).await;
    client
        .chat(session_request("one", "work", false))
        .await
        .unwrap();
    client
        .shutdown(with_token(ShutdownRequest {}))
        .await
        .unwrap();
    server.await.unwrap().unwrap();

    let (mut client, _server) = start_in(sessions, Box::new(echo_llm)).await;
    let reply = client
        .chat(session_request("two", "work", false))
        .await
        .unwrap();
    assert_eq!(reply.into_inner().text, "sys|two|/caller/bin|one");
}

#[tokio::test]
async fn rejects_session_names_that_are_not_file_names() {
    let (mut client, _server) = start(Box::new(echo_llm)).await;
    let status = client
        .chat(session_request("hi", "../escape", false))
        .await
        .unwrap_err();
    assert_eq!(status.code(), Code::InvalidArgument);
}

#[tokio::test]
async fn default_system_prompt_describes_the_caller() {
    let (mut client, _server) = start(Box::new(echo_llm)).await;
    let reply = client.chat(chat_request("hi", None)).await.unwrap();
    let text = reply.into_inner().text;
    assert!(text.contains("ZSH command expert"), "{text}");
    assert!(text.contains("\"/caller/dir\""), "{text}");
}

#[tokio::test]
async fn accepts_prompts_over_the_default_grpc_limit() {
    let (client, _server) = start(Box::new(echo_llm)).await;
    let mut client = client.max_decoding_message_size(MAX_MESSAGE_SIZE);
    let prompt = "x".repeat(5 * 1024 * 1024);
    let reply = client.chat(chat_request(&prompt, None)).await.unwrap();
    assert!(reply.into_inner().text.len() > prompt.len());
}

#[tokio::test]
async fn rejects_calls_without_the_token() {
    let (mut client, _server) = start(Box::new(echo_llm)).await;
    let missing = client.ping(PingRequest {}).await.unwrap_err();
    assert_eq!(missing.code(), Code::Unauthenticated);

    let mut request = Request::new(ShutdownRequest {});
    let wrong = "wrong".parse().unwrap();
    request.metadata_mut().insert(TOKEN_HEADER, wrong);
    let wrong = client.shutdown(request).await.unwrap_err();
    assert_eq!(wrong.code(), Code::Unauthenticated);

    client.ping(with_token(PingRequest {})).await.unwrap();
}

#[tokio::test]
async fn reports_config_problems() {
    let missing = PathBuf::from("/does/not/exist.toml");
    let (mut client, _server) = start_with(missing, temp_sessions(), Box::new(echo_llm)).await;
    let status = client.chat(chat_request("hi", None)).await.unwrap_err();
    assert_eq!(status.code(), Code::FailedPrecondition);
    assert!(status.message().contains("can not load config"));

    // The real factory, with a config that has no key.
    let (mut client, _server) = start(Box::new(get_llm)).await;
    let status = client.chat(chat_request("hi", None)).await.unwrap_err();
    assert_eq!(status.code(), Code::FailedPrecondition);
    assert!(status.message().contains("API key"));
}

#[tokio::test]
async fn long_llm_errors_reach_the_client() {
    let (mut client, _server) = start(Box::new(echo_llm)).await;
    let status = client.chat(chat_request("fail", None)).await.unwrap_err();
    assert_eq!(status.code(), Code::Internal);
    assert!(status.message().starts_with("provider said no"));
}

#[tokio::test]
async fn shutdown_stops_the_server() {
    let (mut client, server) = start(Box::new(echo_llm)).await;
    client
        .shutdown(with_token(ShutdownRequest {}))
        .await
        .unwrap();
    let stopped = tokio::time::timeout(Duration::from_secs(5), server).await;
    stopped.expect("server kept running").unwrap().unwrap();
}
