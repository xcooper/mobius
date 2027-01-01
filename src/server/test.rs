use super::*;
use crate::config::use_test_config;
use crate::proto::mobius_client::MobiusClient;
use crate::proto::{ChatRequest, ClientContext, PingRequest, Purpose, ShutdownRequest};
use std::path::PathBuf;
use tokio::task::JoinHandle;
use tonic::transport::Channel;
use tonic::Code;

const TOKEN: &str = "secret";

fn config_file(content: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("mobius-{}.toml", rand::random::<u64>()));
    std::fs::write(&path, content).unwrap();
    path
}

/// A config with a provider but no API key, so no request reaches a provider.
fn valid_config() -> PathBuf {
    config_file("[llm]\nprovider = \"OpenAI\"\nmodel = \"m\"\ndefault_temperature = 0.0\n")
}

async fn start() -> (MobiusClient<Channel>, JoinHandle<Result<()>>) {
    start_with(valid_config()).await
}

/// Starts a daemon that reads `config` instead of the user's own config file.
async fn start_with(config: PathBuf) -> (MobiusClient<Channel>, JoinHandle<Result<()>>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (shutdown, receiver) = watch::channel(false);
    let service = MobiusService::new(shutdown);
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

fn chat_request(prompt: &str) -> Request<ChatRequest> {
    with_token(ChatRequest {
        prompt: prompt.to_string(),
        context: Some(context(Purpose::Chat, "Zsh")),
        session: None,
        reset_session: false,
    })
}

fn context(purpose: Purpose, shell: &str) -> ClientContext {
    ClientContext {
        cwd: "/caller/dir".to_string(),
        shell: shell.to_string(),
        path: "/caller/bin".to_string(),
        purpose: purpose as i32,
        os: "MacOS".to_string(),
        os_release: String::new(),
        root: false,
    }
}

#[tokio::test]
async fn rejects_calls_without_the_token() {
    let (mut client, _server) = start().await;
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
    let (mut client, _server) = start_with(missing).await;
    let status = client.chat(chat_request("hi")).await.unwrap_err();
    assert_eq!(status.code(), Code::FailedPrecondition);
    assert!(status.message().contains("can not load config"));

    // A config with no key fails when the model is built.
    let (mut client, _server) = start().await;
    let status = client.chat(chat_request("hi")).await.unwrap_err();
    assert_eq!(status.code(), Code::FailedPrecondition);
    assert!(status.message().contains("API key"));
}

#[tokio::test]
async fn accepts_prompts_over_the_default_grpc_limit() {
    // A prompt the server could not decode would fail before the config is read.
    // With no key the chat stops at the model, which proves the prompt arrived.
    let (client, _server) = start().await;
    let mut client = client.max_decoding_message_size(MAX_MESSAGE_SIZE);
    let prompt = "x".repeat(5 * 1024 * 1024);
    let status = client.chat(chat_request(&prompt)).await.unwrap_err();
    assert_eq!(status.code(), Code::FailedPrecondition);
    assert!(status.message().contains("API key"));
}

#[tokio::test]
async fn shutdown_stops_the_server() {
    let (mut client, server) = start().await;
    client
        .shutdown(with_token(ShutdownRequest {}))
        .await
        .unwrap();
    let stopped = tokio::time::timeout(Duration::from_secs(5), server).await;
    stopped.expect("server kept running").unwrap().unwrap();
}
