use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::signal::unix::{SignalKind, signal};
use tracing_subscriber::EnvFilter;

use poll_loggy_visualizer::config::{self, AuthMode, Config};
use poll_loggy_visualizer::dashboard::Dashboard;
use poll_loggy_visualizer::mongo::MongoReadingStore;
use poll_loggy_visualizer::web::auth::{AccessPolicy, AllowEveryone};
use poll_loggy_visualizer::web::router;

const HEALTHCHECK_TIMEOUT: Duration = Duration::from_secs(3);

#[tokio::main]
async fn main() -> ExitCode {
    let outcome = match std::env::args().nth(1).as_deref() {
        None => serve().await,
        Some("healthcheck") => healthcheck().await,
        Some(other) => Err(anyhow::anyhow!("unknown command {other:?}; expected \"healthcheck\"")),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

async fn serve() -> Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let config = Config::from_env()?;
    let original_sensor = config.sensors.original.clone();
    let store =
        MongoReadingStore::connect(&config.mongodb_uri, &config.collections, original_sensor)
            .await
            .context("MONGODB_URI is not usable")?;
    let dashboard = Arc::new(Dashboard::new(Arc::new(store), config.sensors, config.analysis));
    let app = router(dashboard, access_policy(config.auth_mode));

    let listener = TcpListener::bind(config.bind_address)
        .await
        .with_context(|| format!("cannot listen on {}", config.bind_address))?;
    tracing::info!(address = %config.bind_address, "listening");
    let shutdown = shutdown_signal()?;
    axum::serve(listener, app).with_graceful_shutdown(shutdown).await?;
    Ok(())
}

fn access_policy(mode: AuthMode) -> Arc<dyn AccessPolicy> {
    match mode {
        AuthMode::None => Arc::new(AllowEveryone),
    }
}

fn shutdown_signal() -> Result<impl Future<Output = ()> + Send + 'static> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
        tracing::info!("shutting down");
    })
}

/// Lets the container check itself: the runtime image has no shell or curl.
async fn healthcheck() -> Result<()> {
    let port = config::local_port_from_env()?;
    let response = tokio::time::timeout(HEALTHCHECK_TIMEOUT, request_health(port))
        .await
        .context("health check timed out")??;
    ensure!(response.starts_with("HTTP/1.1 200"), "unhealthy: {response}");
    Ok(())
}

async fn request_health(port: u16) -> Result<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    stream
        .write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await?;
    let mut response = String::new();
    stream.read_to_string(&mut response).await?;
    Ok(response)
}
