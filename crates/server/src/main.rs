//! Binary entrypoint for the CS2 Demo Analyzer HTTP server (`cs2-server`).

use std::time::Duration;

use tokio::net::TcpListener;
use tokio::sync::watch;
use tracing::info;
use tracing_subscriber::EnvFilter;

use cs2_server::{
    build_router_with_store, spawn_server_watcher, warm_sample_cache, MatchStore, ServerConfig,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("cs2_server=info,tower_http=info")),
        )
        .with_target(false)
        .init();

    let config = match ServerConfig::from_env_and_args(std::env::args().skip(1)) {
        Ok(Some(cfg)) => cfg,
        Ok(None) => {
            println!("{}", ServerConfig::cli_usage());
            return Ok(());
        }
        Err(err) => {
            eprintln!("error: {err}\n\n{}", ServerConfig::cli_usage());
            std::process::exit(2);
        }
    };
    warm_sample_cache();

    let store = match &config.data_dir {
        Some(dir) => MatchStore::open(dir)?,
        None => MatchStore::in_memory(),
    };

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let watcher_handle = if !config.watch_dirs.is_empty() {
        Some(spawn_server_watcher(
            config.watch_dirs.clone(),
            store.clone(),
            config.max_upload_bytes,
            Duration::from_secs(config.watch_interval_secs),
            shutdown_rx,
        ))
    } else {
        None
    };

    let app = build_router_with_store(&config, store.clone());
    let bind_addr = config.bind_addr();
    let listener = TcpListener::bind(&bind_addr).await?;
    let local_addr = listener.local_addr()?;

    let display_host = if local_addr.ip().is_unspecified() {
        "127.0.0.1".to_string()
    } else {
        local_addr.ip().to_string()
    };

    let web_label = config
        .web_dir
        .as_ref()
        .map(|d| d.display().to_string())
        .unwrap_or_else(|| "embedded".to_string());
    let data_label = config
        .data_dir
        .as_ref()
        .map(|d| d.display().to_string())
        .unwrap_or_else(|| "in-memory".to_string());

    info!(
        web_dir = %web_label,
        data_dir = %data_label,
        stored_matches = store.len(),
        watch_dirs = ?config.watch_dirs,
        bound = %local_addr,
        "Desert (CS2 Demo Analyzer) listening on http://{}:{}",
        display_host,
        local_addr.port()
    );

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal(shutdown_tx))
        .await?;

    if let Some(handle) = watcher_handle {
        let _ = handle.await;
    }

    Ok(())
}

async fn shutdown_signal(shutdown_tx: watch::Sender<bool>) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sigterm) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sigterm.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    info!("shutdown signal received, stopping server");
    let _ = shutdown_tx.send(true);
}
