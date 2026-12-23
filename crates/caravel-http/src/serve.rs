use std::net::SocketAddr;

use axum::Router;
use tokio::net::TcpListener;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BindError {
    #[error(
        "refusing to bind to non-loopback address {0}: the admin has no TLS of its own. \
         Put it behind a TLS-terminating reverse proxy and pass --behind-tls-proxy"
    )]
    NonLoopbackWithoutProxy(SocketAddr),
    #[error("failed to bind {0}: {1}")]
    Io(SocketAddr, std::io::Error),
}

/// Local-only by default: anything other than a loopback address needs the
/// operator to assert that TLS is terminated in front of the process.
pub fn check_bind_policy(addr: SocketAddr, behind_tls_proxy: bool) -> Result<(), BindError> {
    if addr.ip().is_loopback() || behind_tls_proxy {
        Ok(())
    } else {
        Err(BindError::NonLoopbackWithoutProxy(addr))
    }
}

/// Bind and serve until Ctrl-C / SIGTERM. Provides `ConnectInfo<SocketAddr>`.
pub async fn serve(addr: SocketAddr, behind_tls_proxy: bool, app: Router) -> Result<(), BindError> {
    check_bind_policy(addr, behind_tls_proxy)?;
    let listener = TcpListener::bind(addr).await.map_err(|e| BindError::Io(addr, e))?;
    serve_listener(listener, app).await.map_err(|e| BindError::Io(addr, e))
}

pub async fn serve_listener(listener: TcpListener, app: Router) -> std::io::Result<()> {
    if let Ok(a) = listener.local_addr() {
        tracing::info!(address = %a, "listening");
    }
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(shutdown_signal())
        .await
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { () = ctrl_c => {}, () = term => {} }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_ok_public_needs_proxy_flag() {
        for a in ["127.0.0.1:8000", "[::1]:8000"] {
            assert!(check_bind_policy(a.parse().unwrap(), false).is_ok());
        }
        for a in ["0.0.0.0:8000", "192.168.1.5:80", "[::]:80"] {
            assert!(check_bind_policy(a.parse().unwrap(), false).is_err(), "{a}");
            assert!(check_bind_policy(a.parse().unwrap(), true).is_ok());
        }
    }
}
