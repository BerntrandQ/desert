//! Binary entrypoint for the CS2 Demo Analyzer HTTP server.

use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::EnvFilter;

use cs2_server::{build_router, warm_sample_cache, ServerConfig};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("cs2_server=info,tower_http=info")),
        )
        .with_target(false)
        .init();

    let config = ServerConfig::from_env();
    warm_sample_cache();

    let app = build_router(&config);
    let bind_addr = config.bind_addr();
    let listener = TcpListener::bind(&bind_addr).await?;
    let local_addr = listener.local_addr()?;

    let display_host = if local_addr.ip().is_unspecified() {
        "127.0.0.1".to_string()
    } else {
        local_addr.ip().to_string()
    };

    match &config.web_dir {
        Some(dir) => info!(
            web_dir = %dir.display(),
            bound = %local_addr,
            "Desert (CS2 Demo Analyzer) listening on http://{}:{}",
            display_host,
            local_addr.port()
        ),
        None => info!(
            web_dir = "embedded",
            bound = %local_addr,
            "Desert (CS2 Demo Analyzer) listening on http://{}:{}",
            display_host,
            local_addr.port()
        ),
    }

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

async fn shutdown_signal() {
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
}
