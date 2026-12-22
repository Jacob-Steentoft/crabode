//! MQTT over TLS: [`Tls`].

use std::fmt;
use std::sync::Arc;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::transport::{Connect, ConnectFuture, Stream};

/// A TLS connection to `host:port`, through rustls with the `aws-lc-rs` crypto provider.
///
/// The broker's certificate must be valid for the host of the address (a name or an IP
/// address), unless [`server_name`](Self::server_name) names another, and must come from a
/// certificate authority the connector trusts:
///
/// - [`Tls::new`]: those of the operating system, for a broker with a public certificate;
/// - [`Tls::with_ca_pem`]: only the ones given, for a broker with a certificate of its own
///   authority (Mosquitto's usual setup);
/// - [`Tls::with_config`]: a rustls [`ClientConfig`] of your own, for anything else (a client
///   certificate, ALPN, other authorities).
///
/// ```no_run
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use crabode_mqtt::{Client, Options, Tls};
///
/// let ca = std::fs::read("ca.crt")?;
/// let connector = Tls::with_ca_pem("broker.example:8883", &ca)?;
/// let client = Client::start(connector, Options::new("porch-automations"))?;
/// # Ok(()) }
/// ```
///
/// Mistakes are refused when the connector is made, not at the first connection:
///
/// ```
/// use crabode_mqtt::{Tls, TlsError};
///
/// assert!(matches!(Tls::with_ca_pem("broker.example:8883", b""), Err(TlsError::NoCertificate)));
/// ```
///
/// A refused certificate fails the connection attempt with an I/O error that says why, and the
/// client tries again later like after any failed attempt.
#[derive(Clone)]
pub struct Tls {
    address: String,
    server_name: ServerName<'static>,
    connector: TlsConnector,
}

/// Why a [`Tls`] connector could not be made.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TlsError {
    /// The address is not `host:port`.
    #[error("`{address}` is not an address of the form host:port")]
    InvalidAddress {
        /// The address as given.
        address: String,
    },
    /// The host is neither a DNS name nor an IP address, so no certificate can name it.
    #[error("`{name}` is not a DNS name or an IP address")]
    InvalidServerName {
        /// The name as given.
        name: String,
    },
    /// The operating system has no certificate authority that rustls can read.
    #[error("no certificate authorities found in the operating system ({errors} {})", if *errors == 1 { "error" } else { "errors" })]
    NoSystemAuthorities {
        /// How many errors came up while they were read.
        errors: usize,
    },
    /// The PEM text holds no certificate.
    #[error("the PEM text holds no certificate")]
    NoCertificate,
    /// A certificate in the PEM text could not be read or used as an authority.
    #[error("a certificate authority could not be read: {0}")]
    InvalidAuthority(String),
    /// rustls refused the settings.
    #[error(transparent)]
    Rustls(#[from] rustls::Error),
}

impl Tls {
    /// Trusts the certificate authorities of the operating system, read once here.
    ///
    /// # Errors
    ///
    /// [`TlsError::InvalidAddress`] or [`TlsError::InvalidServerName`] for the address, and
    /// [`TlsError::NoSystemAuthorities`] when the operating system has none.
    pub fn new(address: impl Into<String>) -> Result<Self, TlsError> {
        let native = rustls_native_certs::load_native_certs();
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(native.certs);
        if roots.is_empty() {
            return Err(TlsError::NoSystemAuthorities {
                errors: native.errors.len(),
            });
        }
        Self::with_roots(address.into(), roots)
    }

    /// Trusts only the certificate authorities in `pem` (one or more `CERTIFICATE` blocks; other
    /// blocks are skipped).
    ///
    /// # Errors
    ///
    /// As for [`new`](Self::new) for the address; [`TlsError::NoCertificate`] or
    /// [`TlsError::InvalidAuthority`] for the PEM text.
    pub fn with_ca_pem(address: impl Into<String>, pem: &[u8]) -> Result<Self, TlsError> {
        let mut roots = RootCertStore::empty();
        for certificate in CertificateDer::pem_slice_iter(pem) {
            let certificate =
                certificate.map_err(|error| TlsError::InvalidAuthority(error.to_string()))?;
            roots
                .add(certificate)
                .map_err(|error| TlsError::InvalidAuthority(error.to_string()))?;
        }
        if roots.is_empty() {
            return Err(TlsError::NoCertificate);
        }
        Self::with_roots(address.into(), roots)
    }

    /// Uses `config` as it is.
    ///
    /// # Errors
    ///
    /// As for [`new`](Self::new) for the address.
    pub fn with_config(
        address: impl Into<String>,
        config: Arc<ClientConfig>,
    ) -> Result<Self, TlsError> {
        let address = address.into();
        let server_name = server_name(host(&address)?)?;
        Ok(Self {
            address,
            server_name,
            connector: TlsConnector::from(config),
        })
    }

    /// Checks the broker's certificate against `name` instead of the host of the address: for
    /// a broker reached by an address that its certificate does not name.
    ///
    /// # Errors
    ///
    /// [`TlsError::InvalidServerName`].
    pub fn server_name(mut self, name: &str) -> Result<Self, TlsError> {
        self.server_name = server_name(name)?;
        Ok(self)
    }

    fn with_roots(address: String, roots: RootCertStore) -> Result<Self, TlsError> {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Self::with_config(address, Arc::new(config))
    }
}

impl Connect for Tls {
    fn connect(&self) -> ConnectFuture<'_> {
        Box::pin(async move {
            let tcp = TcpStream::connect(&self.address).await?;
            tcp.set_nodelay(true)?;
            let stream = self
                .connector
                .connect(self.server_name.clone(), tcp)
                .await?;
            Ok(Box::new(stream) as Box<dyn Stream>)
        })
    }
}

impl fmt::Debug for Tls {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tls")
            .field("address", &self.address)
            .field("server_name", &self.server_name)
            .finish_non_exhaustive()
    }
}

/// The host of `host:port`, without the brackets of an IPv6 address.
fn host(address: &str) -> Result<&str, TlsError> {
    let invalid = || TlsError::InvalidAddress {
        address: address.to_owned(),
    };
    let (host, port) = address.rsplit_once(':').ok_or_else(invalid)?;
    if port.parse::<u16>().is_err() {
        return Err(invalid());
    }
    let host = match host.strip_prefix('[') {
        Some(inner) => inner.strip_suffix(']').ok_or_else(invalid)?,
        None if host.contains(':') => return Err(invalid()),
        None => host,
    };
    if host.is_empty() {
        return Err(invalid());
    }
    Ok(host)
}

fn server_name(name: &str) -> Result<ServerName<'static>, TlsError> {
    ServerName::try_from(name.to_owned()).map_err(|_| TlsError::InvalidServerName {
        name: name.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use super::*;

    #[test]
    fn the_host_is_the_part_before_the_port() {
        assert_eq!(host("broker.example:8883").unwrap(), "broker.example");
        assert_eq!(host("192.0.2.7:8883").unwrap(), "192.0.2.7");
        assert_eq!(host("[2001:db8::7]:8883").unwrap(), "2001:db8::7");
        for address in [
            "broker.example",
            "broker.example:",
            "broker.example:port",
            "broker.example:70000",
            ":8883",
            "[]:8883",
            "2001:db8::7:8883",
            "[2001:db8::7:8883",
        ] {
            assert_matches!(
                host(address),
                Err(TlsError::InvalidAddress { .. }),
                "{address}"
            );
        }
    }

    #[test]
    fn a_name_or_an_ip_address_can_be_checked_and_nothing_else() {
        assert_matches!(
            server_name("broker.example").unwrap(),
            ServerName::DnsName(_)
        );
        assert_matches!(
            server_name("2001:db8::7").unwrap(),
            ServerName::IpAddress(_)
        );
        assert_matches!(
            server_name("not a name"),
            Err(TlsError::InvalidServerName { .. })
        );
    }

    #[test]
    fn pem_text_without_a_certificate_or_with_a_broken_one_is_refused() {
        assert_matches!(
            Tls::with_ca_pem("broker.example:8883", b"no pem here"),
            Err(TlsError::NoCertificate)
        );
        let broken = b"-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
        assert_matches!(
            Tls::with_ca_pem("broker.example:8883", broken),
            Err(TlsError::InvalidAuthority(_))
        );
        let not_base64 = b"-----BEGIN CERTIFICATE-----\n!!!!\n-----END CERTIFICATE-----\n";
        assert_matches!(
            Tls::with_ca_pem("broker.example:8883", not_base64),
            Err(TlsError::InvalidAuthority(_))
        );
    }

    #[test]
    fn the_debug_form_shows_where_it_connects() {
        let tls = Tls::with_config(
            "broker.example:8883",
            Arc::new(
                ClientConfig::builder_with_provider(Arc::new(
                    rustls::crypto::aws_lc_rs::default_provider(),
                ))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(RootCertStore::empty())
                .with_no_client_auth(),
            ),
        )
        .unwrap()
        .server_name("other.example")
        .unwrap();
        let shown = format!("{tls:?}");
        assert!(shown.contains("broker.example:8883"), "{shown}");
        assert!(shown.contains("other.example"), "{shown}");
    }
}
