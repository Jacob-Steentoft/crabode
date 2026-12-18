//! The TLS setup for `https://` and `wss://` URLs (cargo feature `rustls`).

use std::io;
use std::sync::Arc;

use rustls::{ClientConfig, RootCertStore};
use tokio_tungstenite::Connector;
use tokio_tungstenite::tungstenite::Error as WsError;

use crate::ConnectError;

/// A rustls connector with the `aws-lc-rs` crypto provider and the certificate authorities of
/// the operating system.
///
/// The provider is named here and not left to rustls's process-wide default: that default
/// is a panic when another crate in the build has switched on a second provider.
pub(crate) fn connector() -> Result<Connector, ConnectError> {
    let native = rustls_native_certs::load_native_certs();
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(native.certs);
    if roots.is_empty() {
        let reason = format!(
            "no certificate authorities found in the operating system ({} {})",
            native.errors.len(),
            if native.errors.len() == 1 {
                "error"
            } else {
                "errors"
            }
        );
        return Err(ConnectError::from_websocket(WsError::Io(io::Error::new(
            io::ErrorKind::NotFound,
            reason,
        ))));
    }

    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| ConnectError::from_websocket(WsError::Io(io::Error::other(error))))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Connector::Rustls(Arc::new(config)))
}
