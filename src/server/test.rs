use super::*;
use crate::config::{use_test_config, Config};
use crate::llm::{ToolEnv, LLM};
use crate::proto::mobius_client::MobiusClient;
use crate::proto::{ChatRequest, ClientContext, PingRequest, Purpose, ShutdownRequest};
use rig::completion::Message;
use std::path::PathBuf;
use tokio::task::JoinHandle;
use tonic::transport::Channel;
use tonic::Code;

const TOKEN: &str = "secret";

/// Replies with what it was given.
struct EchoLlm(ToolEnv);

#[tonic::async_trait]
impl LLM for EchoLlm {
    async fn chat(&self, system_prompt: &str, _: &[Message], prompt: &str) -> Result<String> {
        if prompt == "fail" {
            anyhow::bail!("provider said no {}", "é".repeat(50_000));
        }
        let path = self.0.path.clone().unwrap_or_default();
        Ok(format!("{system_prompt}|{prompt}|{path}"))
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
    start_with(valid_config(), factory).await
}

/// Starts a daemon that reads `config` instead of the user's own config file.
async fn start_with(
    config: PathBuf,
    factory: service::LlmFactory,
) -> (MobiusClient<Channel>, JoinHandle<Result<()>>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (shutdown, receiver) = watch::channel(false);
    let service = MobiusService::new(factory, shutdown);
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
    context_request(context(Purpose::Chat, "Zsh"), prompt)
}

/// A request from a caller whose context is `context`.
fn context_request(context: ClientContext, prompt: &str) -> Request<ChatRequest> {
    with_token(ChatRequest {
        prompt: prompt.to_string(),
        context: Some(context),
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
async fn chat_round_trip() {
    // The echoed prompt is the one the daemon wrote, then the prompt and the
    // caller's PATH: nothing a caller sends reaches the model on its own.
    let (mut client, _server) = start(Box::new(echo_llm)).await;
    let reply = client.chat(chat_request("hi")).await.unwrap();
    assert_eq!(
        reply.into_inner().text,
        "You are a Zsh command expert on MacOS. The current directory is \"/caller/dir\".|hi|/caller/bin"
    );
}

#[tokio::test]
async fn a_request_without_a_context_gets_the_unknown_one() {
    let (mut client, _server) = start(Box::new(echo_llm)).await;
    let reply = client
        .chat(with_token(ChatRequest {
            prompt: "hi".to_string(),
            context: None,
            session: None,
            reset_session: false,
        }))
        .await
        .unwrap();
    let text = reply.into_inner().text;
    assert!(
        text.contains("unknown shell command expert on an unknown system"),
        "{text}"
    );
}

#[tokio::test]
async fn a_completion_is_answered_with_the_command_prompt() {
    let (mut client, _server) = start(Box::new(echo_llm)).await;
    let context = context(Purpose::Complete, "Bash");
    let reply = client
        .chat(context_request(context, "list the files here"))
        .await
        .unwrap();
    let text = reply.into_inner().text;
    assert!(text.contains("You are a Bash command assistant"), "{text}");
    assert!(text.contains("valid for MacOS before suggesting"), "{text}");
}

#[tokio::test]
async fn accepts_prompts_over_the_default_grpc_limit() {
    let (client, _server) = start(Box::new(echo_llm)).await;
    let mut client = client.max_decoding_message_size(MAX_MESSAGE_SIZE);
    let prompt = "x".repeat(5 * 1024 * 1024);
    let reply = client.chat(chat_request(&prompt)).await.unwrap();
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
    let (mut client, _server) = start_with(missing, Box::new(echo_llm)).await;
    let status = client.chat(chat_request("hi")).await.unwrap_err();
    assert_eq!(status.code(), Code::FailedPrecondition);
    assert!(status.message().contains("can not load config"));

    // The real factory, with a config that has no key.
    let (mut client, _server) = start(Box::new(get_llm)).await;
    let status = client.chat(chat_request("hi")).await.unwrap_err();
    assert_eq!(status.code(), Code::FailedPrecondition);
    assert!(status.message().contains("API key"));
}

#[tokio::test]
async fn long_llm_errors_reach_the_client() {
    let (mut client, _server) = start(Box::new(echo_llm)).await;
    let status = client.chat(chat_request("fail")).await.unwrap_err();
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
