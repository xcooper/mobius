use super::*;
use crate::config::Config;
use crate::llm::{ToolEnv, LLM};
use crate::proto::mobius_client::MobiusClient;
use crate::proto::{ChatRequest, ClientContext, PingRequest, ShutdownRequest};
use std::path::PathBuf;
use tokio::task::JoinHandle;
use tonic::transport::Channel;
use tonic::Code;

const TOKEN: &str = "secret";

/// Replies with everything it was given.
struct EchoLlm(ToolEnv);

#[tonic::async_trait]
impl LLM for EchoLlm {
    async fn chat(&self, system_prompt: &str, user_prompts: Vec<&str>) -> Result<String> {
        if user_prompts == ["fail"] {
            anyhow::bail!("provider said no {}", "é".repeat(50_000));
        }
        let path = self.0.path.clone().unwrap_or_default();
        Ok(format!("{system_prompt}|{}|{path}", user_prompts.join(",")))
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

async fn start(
    config: PathBuf,
    factory: service::LlmFactory,
) -> (MobiusClient<Channel>, JoinHandle<Result<()>>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (shutdown, receiver) = watch::channel(false);
    let service = MobiusService::new(config, factory, shutdown);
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
    })
}

#[tokio::test]
async fn chat_round_trip() {
    let (mut client, _server) = start(valid_config(), Box::new(echo_llm)).await;
    let reply = client.chat(chat_request("hi", Some("sys"))).await.unwrap();
    assert_eq!(reply.into_inner().text, "sys|hi|/caller/bin");
}

#[tokio::test]
async fn default_system_prompt_describes_the_caller() {
    let (mut client, _server) = start(valid_config(), Box::new(echo_llm)).await;
    let reply = client.chat(chat_request("hi", None)).await.unwrap();
    let text = reply.into_inner().text;
    assert!(text.contains("ZSH command expert"), "{text}");
    assert!(text.contains("\"/caller/dir\""), "{text}");
}

#[tokio::test]
async fn accepts_prompts_over_the_default_grpc_limit() {
    let (client, _server) = start(valid_config(), Box::new(echo_llm)).await;
    let mut client = client.max_decoding_message_size(MAX_MESSAGE_SIZE);
    let prompt = "x".repeat(5 * 1024 * 1024);
    let reply = client.chat(chat_request(&prompt, None)).await.unwrap();
    assert!(reply.into_inner().text.len() > prompt.len());
}

#[tokio::test]
async fn rejects_calls_without_the_token() {
    let (mut client, _server) = start(valid_config(), Box::new(echo_llm)).await;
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
    let (mut client, _server) = start(missing, Box::new(echo_llm)).await;
    let status = client.chat(chat_request("hi", None)).await.unwrap_err();
    assert_eq!(status.code(), Code::FailedPrecondition);
    assert!(status.message().contains("can not load config"));

    // The real factory, with a config that has no key.
    let (mut client, _server) = start(valid_config(), Box::new(get_llm)).await;
    let status = client.chat(chat_request("hi", None)).await.unwrap_err();
    assert_eq!(status.code(), Code::FailedPrecondition);
    assert!(status.message().contains("API key"));
}

#[tokio::test]
async fn long_llm_errors_reach_the_client() {
    let (mut client, _server) = start(valid_config(), Box::new(echo_llm)).await;
    let status = client.chat(chat_request("fail", None)).await.unwrap_err();
    assert_eq!(status.code(), Code::Internal);
    assert!(status.message().starts_with("provider said no"));
}

#[tokio::test]
async fn shutdown_stops_the_server() {
    let (mut client, server) = start(valid_config(), Box::new(echo_llm)).await;
    client.shutdown(with_token(ShutdownRequest {})).await.unwrap();
    let stopped = tokio::time::timeout(Duration::from_secs(5), server).await;
    stopped.expect("server kept running").unwrap().unwrap();
}
