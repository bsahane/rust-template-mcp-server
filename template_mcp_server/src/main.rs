//! Entry point: load settings, connect storage, serve until asked to stop.

use std::{error::Error, net::SocketAddr, process::ExitCode, time::Duration};

use axum::Router;
use axum_server::{Handle, Server, accept::Accept, tls_rustls::RustlsConfig};
use hyper_util::rt::TokioTimer;
use template_mcp_server::{
    api::build_app,
    settings::Settings,
    storage::storage_service::StorageService,
    utils::{logger, metrics},
};
use tokio::net::lookup_host;
use tokio_util::sync::CancellationToken;

type BoxError = Box<dyn Error + Send + Sync>;

/// Shorter than the 30 seconds Kubernetes and `compose.yaml` allow before killing us.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(25);
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
const PURGE_INTERVAL: Duration = Duration::from_secs(5 * 60);

#[tokio::main]
async fn main() -> ExitCode {
    // One TLS implementation for the server, the HTTP client and PostgreSQL.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    let settings = match Settings::load() {
        Ok(settings) => settings,
        Err(error) => {
            logger::init("INFO");
            tracing::error!(%error, "cannot start");
            return ExitCode::FAILURE;
        }
    };
    let result = match std::env::args().nth(1).as_deref() {
        None => {
            logger::init(&settings.log_level);
            serve(settings).await
        }
        // For the container health check: the runtime image has no curl.
        Some("--healthcheck") => healthcheck(&settings).await,
        Some("--version") => {
            println!(env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some(other) => {
            Err(format!("unknown argument {other}; try --healthcheck or --version").into())
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "stopped with an error");
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

async fn serve(settings: Settings) -> Result<(), BoxError> {
    if !settings.enable_auth {
        tracing::warn!("ENABLE_AUTH=false: anyone who can reach this server can call its tools");
    }
    let storage = if settings.enable_auth && !settings.use_external_browser_auth {
        let storage = StorageService::connect(&settings)
            .await
            .map_err(|e| format!("cannot connect to PostgreSQL: {e}"))?;
        tokio::spawn(purge_expired(storage.clone()));
        Some(storage)
    } else {
        None
    };

    let shutdown = CancellationToken::new();
    let handle = Handle::new();
    tokio::spawn(stop_on_signal(shutdown.clone(), handle.clone()));

    if let Some(port) = settings.metrics_port {
        let addr = resolve(&settings.mcp_host, port).await?;
        let exporter = metrics::exporter()?;
        let listener = std::net::TcpListener::bind(addr)
            .map_err(|e| format!("cannot serve metrics on {addr}: {e}"))?;
        let server =
            axum_server::from_tcp(listener)?.handle(Handle::with_control(handle.control()));
        tokio::spawn(async move {
            if let Err(error) = server.serve(exporter.into_make_service()).await {
                tracing::error!(%error, "metrics server failed");
            }
        });
    }

    let addr = resolve(&settings.mcp_host, settings.mcp_port).await?;
    let tls = match (&settings.mcp_ssl_certfile, &settings.mcp_ssl_keyfile) {
        (Some(cert), Some(key)) => Some(
            RustlsConfig::from_pem_file(cert, key)
                .await
                .map_err(|e| format!("cannot load the TLS certificate or key: {e}"))?,
        ),
        _ => None,
    };
    tracing::info!(
        %addr,
        tls = tls.is_some(),
        transport = settings.mcp_transport_protocol.as_str(),
        auth = settings.enable_auth,
        "server starting"
    );
    let app = build_app(settings, storage.clone(), shutdown)?;
    match tls {
        Some(tls) => run(axum_server::bind_rustls(addr, tls).handle(handle), app).await,
        None => run(axum_server::bind(addr).handle(handle), app).await,
    }
    .map_err(|e| format!("cannot serve on {addr}: {e}"))?;

    if let Some(storage) = storage {
        storage.close().await;
    }
    tracing::info!("server stopped");
    Ok(())
}

async fn run<A>(mut server: Server<SocketAddr, A>, app: Router) -> std::io::Result<()>
where
    A: Accept<tokio::net::TcpStream, Router> + Clone + Send + Sync + 'static,
    A::Stream: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
    A::Service:
        axum_server::service::SendService<axum::http::Request<hyper::body::Incoming>> + Send,
    A::Future: Send,
{
    // Drop clients that open a connection and then trickle or never send a request.
    server
        .http_builder()
        .http1()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_TIMEOUT);
    server
        .first_request_timeout(HEADER_TIMEOUT)
        .serve(app.into_make_service())
        .await
}

async fn resolve(host: &str, port: u16) -> Result<SocketAddr, BoxError> {
    let addresses: Vec<_> = lookup_host((host, port)).await?.collect();
    // `localhost` can list ::1 first, which clients using 127.0.0.1 could not reach.
    addresses
        .iter()
        .find(|addr| addr.is_ipv4())
        .or(addresses.first())
        .copied()
        .ok_or_else(|| format!("{host} does not resolve to an address").into())
}

async fn stop_on_signal(shutdown: CancellationToken, handle: Handle<SocketAddr>) {
    let interrupt = tokio::signal::ctrl_c();
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => tokio::select! {
                _ = interrupt => {}
                _ = terminate.recv() => {}
            },
            Err(_) => drop(interrupt.await),
        }
    }
    #[cfg(not(unix))]
    drop(interrupt.await);

    tracing::info!("shutting down: finishing open requests");
    // Streams never finish by themselves, so end them first.
    shutdown.cancel();
    handle.graceful_shutdown(Some(DRAIN_TIMEOUT));
}

async fn purge_expired(storage: StorageService) {
    let mut interval = tokio::time::interval(PURGE_INTERVAL);
    loop {
        interval.tick().await;
        match storage.purge_expired().await {
            Ok(0) => {}
            Ok(rows) => tracing::info!(rows, "purged expired OAuth data"),
            Err(error) => tracing::warn!(%error, "could not purge expired OAuth data"),
        }
    }
}

async fn healthcheck(settings: &Settings) -> Result<(), BoxError> {
    let tls = settings.mcp_ssl_certfile.is_some();
    let scheme = if tls { "https" } else { "http" };
    // The server may listen on every address (0.0.0.0) or only on a specific one.
    let host = match settings.mcp_host.as_str() {
        "0.0.0.0" => "127.0.0.1",
        "::" => "[::1]",
        host => host,
    };
    reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        // Calls this same container, whose certificate names the public host, not loopback.
        .tls_danger_accept_invalid_certs(tls)
        .no_proxy()
        .build()?
        .get(format!("{scheme}://{host}:{}/health", settings.mcp_port))
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}
