//! The CLI's side: finds the daemon, starts it when needed and calls it.

mod spawn;

use crate::daemon::{DaemonDir, DaemonState, VERSION};
use crate::proto::mobius_client::MobiusClient;
use crate::proto::{
    ChatRequest, PingRequest, PingResponse, ShutdownRequest, MAX_MESSAGE_SIZE, TOKEN_HEADER,
};
use anyhow::{anyhow, bail, Context, Result};
use log::debug;
use spawn::spawn_daemon;
use std::process::Child;
use std::time::Duration;
use tokio::time::{sleep, timeout, Instant};
use tonic::metadata::{Ascii, MetadataValue};
use tonic::service::interceptor::InterceptedService;
use tonic::service::Interceptor;
use tonic::transport::{Channel, Endpoint};
use tonic::{Request, Status};

const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// Limit for calls the daemon answers immediately.
const CONTROL_TIMEOUT: Duration = Duration::from_secs(2);
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// Longer than the daemon's own limit for finishing requests.
const STOP_TIMEOUT: Duration = Duration::from_secs(15);

type Client = MobiusClient<InterceptedService<Channel, TokenInterceptor>>;

#[derive(Clone)]
pub struct TokenInterceptor(MetadataValue<Ascii>);

impl Interceptor for TokenInterceptor {
    fn call(&mut self, mut request: Request<()>) -> Result<Request<()>, Status> {
        request.metadata_mut().insert(TOKEN_HEADER, self.0.clone());
        Ok(request)
    }
}

pub struct DaemonStatus {
    pub pid: u32,
    pub version: String,
    pub port: u16,
}

/// Sends a chat request, starting the daemon first if needed.
pub async fn send_request(request: ChatRequest) -> Result<String> {
    let mut client = ensure_daemon(&DaemonDir::open()?).await?;
    // Neither retried nor given a deadline: a call can be slow, and repeating
    // one that was already sent would pay for it twice.
    let response = client
        .chat(request)
        .await
        .map_err(|status| anyhow!("{}", status.message()))?;
    Ok(response.into_inner().text)
}

/// `None` if no daemon is running.
pub async fn status() -> Result<Option<DaemonStatus>> {
    let dir = DaemonDir::open()?;
    let Some((_, state, pong)) = find_running(&dir).await? else {
        return Ok(None);
    };
    Ok(Some(DaemonStatus {
        pid: pong.pid,
        version: pong.version,
        port: state.port,
    }))
}

/// Returns whether there was a daemon to stop.
pub async fn stop() -> Result<bool> {
    let dir = DaemonDir::open()?;
    let Some((client, _, _)) = find_running(&dir).await? else {
        return Ok(false);
    };
    shut_down(&dir, client).await?;
    Ok(true)
}

/// Connects to a live daemon without starting one, waiting if it is not ready.
async fn find_running(dir: &DaemonDir) -> Result<Option<(Client, DaemonState, PingResponse)>> {
    let deadline = Instant::now() + START_TIMEOUT;
    while dir.is_daemon_alive()? {
        match try_connect(dir).await {
            Ok(found) => return Ok(Some(found)),
            Err(e) if Instant::now() >= deadline => return Err(not_responding(dir, e)),
            Err(e) => debug!("daemon is not ready: {:#}", e),
        }
        sleep(POLL_INTERVAL).await;
    }
    Ok(None)
}

/// Connects to a daemon of this version, starting or replacing one as needed.
async fn ensure_daemon(dir: &DaemonDir) -> Result<Client> {
    // A daemon that is shutting down may hold the lock for a while first.
    let mut deadline = Instant::now() + STOP_TIMEOUT;
    let mut child: Option<Child> = None;
    loop {
        if dir.is_daemon_alive()? {
            match try_connect(dir).await {
                Ok((client, state, _)) if state.version == VERSION => return Ok(client),
                Ok((client, state, _)) => {
                    debug!("replacing daemon of version {}", state.version);
                    shut_down(dir, client).await?;
                    continue;
                }
                Err(e) if Instant::now() >= deadline => return Err(not_responding(dir, e)),
                Err(e) => debug!("daemon is not ready: {:#}", e),
            }
        } else if let Some(running) = child.as_mut() {
            // Started, but it does not hold the lock: still starting, or gone.
            match running.try_wait()? {
                Some(exit) if !exit.success() => {
                    let log = dir.log_path();
                    bail!("the daemon failed to start, see {}", log.display());
                }
                // It gave way to another daemon, which has stopped since.
                Some(_) => child = None,
                None => {}
            }
            if Instant::now() >= deadline {
                return Err(not_responding(dir, anyhow!("it did not start in time")));
            }
        } else {
            debug!("starting the daemon");
            child = Some(spawn_daemon(dir).context("can not start the daemon")?);
            deadline = Instant::now() + START_TIMEOUT;
        }
        sleep(POLL_INTERVAL).await;
    }
}

async fn try_connect(dir: &DaemonDir) -> Result<(Client, DaemonState, PingResponse)> {
    let state = dir
        .read_state()?
        .ok_or_else(|| anyhow!("it has not published its address"))?;
    let channel = Endpoint::from_shared(format!("http://127.0.0.1:{}", state.port))?
        .connect_timeout(CONTROL_TIMEOUT)
        .tcp_nodelay(true)
        .connect()
        .await?;
    let token = TokenInterceptor(state.token.parse()?);
    let mut client =
        MobiusClient::with_interceptor(channel, token).max_decoding_message_size(MAX_MESSAGE_SIZE);
    let pong = timeout(CONTROL_TIMEOUT, client.ping(PingRequest {}))
        .await??
        .into_inner();
    Ok((client, state, pong))
}

/// Asks the daemon to stop and waits until it has.
async fn shut_down(dir: &DaemonDir, mut client: Client) -> Result<()> {
    timeout(CONTROL_TIMEOUT, client.shutdown(ShutdownRequest {}))
        .await
        .context("the daemon did not answer the stop request")?
        .map_err(|status| anyhow!("can not stop the daemon: {}", status.message()))?;
    // An open connection would keep the daemon waiting for more requests.
    drop(client);
    let deadline = Instant::now() + STOP_TIMEOUT;
    while dir.is_daemon_alive()? {
        if Instant::now() >= deadline {
            bail!("the daemon did not stop in time");
        }
        sleep(POLL_INTERVAL).await;
    }
    Ok(())
}

fn not_responding(dir: &DaemonDir, cause: anyhow::Error) -> anyhow::Error {
    cause.context(format!(
        "the daemon is not responding, see {}",
        dir.log_path().display()
    ))
}
