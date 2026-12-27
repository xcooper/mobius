//! The daemon: answers requests from clients and calls the LLM.

mod service;
#[cfg(test)]
mod test;

use crate::daemon::{DaemonDir, DaemonState, VERSION};
use crate::llm::get_llm;
use crate::proto::mobius_server::MobiusServer;
use crate::proto::{MAX_MESSAGE_SIZE, TOKEN_HEADER};
use crate::session::{get_sessions_dir, SessionStore};
use anyhow::Result;
use log::{info, warn};
use service::MobiusService;
use std::fs::File;
use std::net::Ipv4Addr;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::time::sleep;
use tonic::service::interceptor::InterceptedService;
use tonic::transport::server::TcpIncoming;
use tonic::transport::Server;
use tonic::{Request, Status};

/// How long requests in progress may take to finish after a shutdown request.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

/// Runs the daemon until it is told to stop. Returns at once if one is running.
pub async fn run() -> Result<()> {
    let dir = DaemonDir::open()?;
    let Some(_lock) = acquire_lock(&dir).await? else {
        info!("the daemon is already running");
        return Ok(());
    };
    dir.remove_state()?;
    dir.clear_log()?;

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let port = listener.local_addr()?.port();
    let token = new_token();
    let (shutdown, _) = watch::channel(false);
    stop_on_signals(shutdown.clone())?;
    let sessions_dir = get_sessions_dir()?;
    let sessions = SessionStore::open(sessions_dir)?;
    let service = MobiusService::new(Box::new(get_llm), shutdown.clone(), sessions);

    dir.write_state(&DaemonState {
        pid: std::process::id(),
        port,
        token: token.clone(),
        version: VERSION.to_string(),
    })?;
    info!("mobius daemon {} listening on port {}", VERSION, port);
    let result = serve(listener, service, token, shutdown.subscribe()).await;
    // Before the lock goes, or this could remove the next daemon's state.
    dir.remove_state()?;
    info!("mobius daemon stopped");
    result
}

/// `None` if another daemon is running.
///
/// Clients share the lock for a moment while checking it, which is worth waiting
/// out. Waiting for a daemon is not: if it were stopped meanwhile, this one would
/// take its place right after the user asked for it to stop.
async fn acquire_lock(dir: &DaemonDir) -> Result<Option<File>> {
    loop {
        if let Some(lock) = dir.try_lock()? {
            return Ok(Some(lock));
        }
        if dir.is_daemon_alive()? {
            return Ok(None);
        }
        sleep(Duration::from_millis(5)).await;
    }
}

async fn serve(
    listener: TcpListener,
    service: MobiusService,
    token: String,
    shutdown: watch::Receiver<bool>,
) -> Result<()> {
    let service = MobiusServer::new(service).max_decoding_message_size(MAX_MESSAGE_SIZE);
    let service = InterceptedService::new(service, move |request: Request<()>| {
        check_token(request, &token)
    });
    let drain_expired = {
        let shutdown = shutdown.clone();
        async move {
            wait_for_shutdown(shutdown).await;
            sleep(DRAIN_TIMEOUT).await;
        }
    };
    tokio::select! {
        result = Server::builder()
            .add_service(service)
            .serve_with_incoming_shutdown(
                TcpIncoming::from(listener).with_nodelay(Some(true)),
                wait_for_shutdown(shutdown),
            ) => result?,
        _ = drain_expired => warn!("stopping with requests still in progress"),
    }
    Ok(())
}

async fn wait_for_shutdown(mut shutdown: watch::Receiver<bool>) {
    // An error means the sender is gone, which also means it is time to stop.
    let _ = shutdown.wait_for(|stop| *stop).await;
}

fn check_token(request: Request<()>, token: &str) -> Result<Request<()>, Status> {
    let given = request.metadata().get(TOKEN_HEADER);
    if given.is_some_and(|given| given.as_bytes() == token.as_bytes()) {
        Ok(request)
    } else {
        Err(Status::unauthenticated("missing or wrong daemon token"))
    }
}

fn new_token() -> String {
    format!(
        "{:032x}{:032x}",
        rand::random::<u128>(),
        rand::random::<u128>()
    )
}

#[cfg(unix)]
fn stop_on_signals(shutdown: watch::Sender<bool>) -> Result<()> {
    use tokio::signal::unix::{signal, SignalKind};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    // Handled only to ignore it: closing the terminal must not stop the daemon.
    let mut hangup = signal(SignalKind::hangup())?;
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = interrupt.recv() => break,
                _ = terminate.recv() => break,
                _ = hangup.recv() => {}
            }
        }
        shutdown.send_replace(true);
    });
    Ok(())
}

#[cfg(not(unix))]
fn stop_on_signals(shutdown: watch::Sender<bool>) -> Result<()> {
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            shutdown.send_replace(true);
        }
    });
    Ok(())
}
