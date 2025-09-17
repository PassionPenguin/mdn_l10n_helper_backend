mod server;

use crate::server::app;
use std::net::SocketAddr;
use std::process::Stdio;
use tokio::process::Command;
use tokio::signal;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Load .env (ignore errors if file missing)
    let _ = dotenvy::dotenv();
    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with(tracing_subscriber::fmt::layer())
        .init();

    let port: u16 = std::env::var("SERVER_PORT").ok().and_then(|s| s.parse().ok()).unwrap_or(3030);
    let addr: SocketAddr = ([0, 0, 0, 0], port).into();

    // Get frontend path from env or default to sibling directory
    let frontend_path = std::env::var("FRONTEND_PATH").unwrap_or_else(|_| "../mdn_l10n_helper".to_string());

    // Spawn frontend server
    tracing::info!("Starting frontend server from: {}", frontend_path);
    let mut frontend = Command::new("npm")
        .arg("run")
        .arg("dev")
        .current_dir(&frontend_path)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| anyhow::anyhow!("Failed to start frontend server: {}", e))?;

    let app = app().await?;

    tracing::info!(%addr, "Starting mdn_l10n_helper backend server");
    let listener = tokio::net::TcpListener::bind(addr).await?;

    // Create shutdown signal handler
    let shutdown_signal = async {
        let ctrl_c = async {
            signal::ctrl_c()
                .await
                .expect("failed to listen for ctrl-c event");
        };

        #[cfg(unix)]
        let terminate = async {
            signal::unix::signal(signal::unix::SignalKind::terminate())
                .expect("failed to listen for SIGTERM")
                .recv()
                .await;
        };

        #[cfg(not(unix))]
        let terminate = std::future::pending::<()>();

        tokio::select! {
            _ = ctrl_c => {},
            _ = terminate => {},
        }

        tracing::info!("Shutdown signal received");
    };

    // Run server with graceful shutdown
    let server = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal);

    if let Err(e) = server.await {
        tracing::error!("Server error: {}", e);
    }

    // Clean up frontend process
    tracing::info!("Terminating frontend server...");
    if let Err(e) = frontend.kill().await {
        tracing::warn!("Failed to kill frontend process: {}", e);
    }

    // Wait for frontend to finish
    if let Err(e) = frontend.wait().await {
        tracing::warn!("Error waiting for frontend to finish: {}", e);
    }

    tracing::info!("Shutdown complete");
    Ok(())
}
