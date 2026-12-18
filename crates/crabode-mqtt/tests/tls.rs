//! `Tls` against a TLS server on this machine that passes the decrypted stream on to
//! `FakeBroker`: the whole MQTT session runs over a real TLS connection.
#![cfg(feature = "rustls")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use crabode_mqtt::rustls;
use crabode_mqtt::rustls::ServerConfig;
use crabode_mqtt::rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use crabode_mqtt::testing::FakeBroker;
use crabode_mqtt::{Client, ConnectionState, LinkError, Options, Publish, QoS, Tls, TlsError};
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

/// A certificate authority of its own.
struct Authority {
    issuer: CertifiedIssuer<'static, KeyPair>,
}

impl Authority {
    fn new() -> Self {
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let issuer = CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap();
        Self { issuer }
    }

    fn pem(&self) -> String {
        self.issuer.pem()
    }

    /// A server certificate for `names` (DNS names or IP addresses).
    fn server_config(&self, names: &[&str]) -> Arc<ServerConfig> {
        let key = KeyPair::generate().unwrap();
        let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
        let certificate = CertificateParams::new(names)
            .unwrap()
            .signed_by(&key, &self.issuer)
            .unwrap();
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![certificate.der().clone()], key)
            .unwrap();
        Arc::new(config)
    }
}

/// Listens on a port of this machine, runs the TLS handshake and hands each connection to
/// `broker`. Returns the port.
async fn tls_front(broker: &FakeBroker, config: Arc<ServerConfig>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let acceptor = TlsAcceptor::from(config);
    let broker = broker.clone();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let acceptor = acceptor.clone();
            let broker = broker.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let mut inner = broker.open_stream();
                let _ = tokio::io::copy_bidirectional(&mut tls, &mut inner).await;
            });
        }
    });
    port
}

async fn connected(client: &Client) {
    tokio::time::timeout(Duration::from_secs(10), client.wait_connected())
        .await
        .expect("connects within 10 s")
        .expect("connects");
}

/// The cause of the first failed try.
async fn first_failure(client: &Client) -> LinkError {
    let mut state = client.watch_state();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let ConnectionState::Reconnecting { cause, .. } = &*state.borrow_and_update() {
                return cause.clone();
            }
            state.changed().await.unwrap();
        }
    })
    .await
    .expect("fails within 10 s")
}

#[tokio::test]
async fn a_session_runs_over_tls_with_an_authority_of_its_own() {
    let authority = Authority::new();
    let broker = FakeBroker::new();
    let port = tls_front(
        &broker,
        authority.server_config(&["localhost", "127.0.0.1"]),
    )
    .await;

    for address in [format!("127.0.0.1:{port}"), format!("localhost:{port}")] {
        let connector = Tls::with_ca_pem(&address, authority.pem().as_bytes()).unwrap();
        let client = Client::start(connector, Options::new("tls-client")).unwrap();
        connected(&client).await;
        let mut subscription = client.subscribe("porch/#").await.unwrap();
        let state = Publish::text("porch/light", "ON")
            .qos(QoS::AtLeastOnce)
            .retain(true);
        client.publish(state).await.unwrap();
        let message = tokio::time::timeout(Duration::from_secs(10), subscription.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(message.payload_str(), Some("ON"), "{address}");
        assert_eq!(
            broker
                .retained("porch/light")
                .map(|message| message.payload),
            Some(b"ON".to_vec())
        );
        client.shutdown(None).await.unwrap();
    }
}

#[tokio::test]
async fn a_certificate_of_another_authority_is_refused() {
    let broker = FakeBroker::new();
    let port = tls_front(&broker, Authority::new().server_config(&["127.0.0.1"])).await;
    let other = Authority::new();
    let connector = Tls::with_ca_pem(format!("127.0.0.1:{port}"), other.pem().as_bytes()).unwrap();
    let client = Client::start(connector, Options::new("tls-client")).unwrap();
    let failure = first_failure(&client).await;
    assert!(
        matches!(&failure, LinkError::Io(text) if text.contains("certificate")),
        "{failure}"
    );
    assert_eq!(broker.connections(), 0);
}

#[tokio::test]
async fn a_certificate_for_another_name_is_refused_unless_that_name_is_given() {
    let authority = Authority::new();
    let broker = FakeBroker::new();
    let port = tls_front(&broker, authority.server_config(&["broker.example"])).await;
    let address = format!("127.0.0.1:{port}");

    let connector = Tls::with_ca_pem(&address, authority.pem().as_bytes()).unwrap();
    let client = Client::start(connector.clone(), Options::new("tls-client")).unwrap();
    let failure = first_failure(&client).await;
    assert!(
        matches!(&failure, LinkError::Io(text) if text.contains("certificate")),
        "{failure}"
    );
    drop(client);

    let named = connector.server_name("broker.example").unwrap();
    let client = Client::start(named, Options::new("tls-client")).unwrap();
    connected(&client).await;
}

#[tokio::test]
async fn a_plain_broker_is_not_taken_for_a_tls_one() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let broker = FakeBroker::new();
    let plain = broker.clone();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let mut inner = plain.open_stream();
            tokio::spawn(async move {
                let _ = tokio::io::copy_bidirectional(&mut tcp, &mut inner).await;
            });
        }
    });
    let connector = Tls::with_ca_pem(
        format!("127.0.0.1:{port}"),
        Authority::new().pem().as_bytes(),
    )
    .unwrap();
    let client = Client::start(connector, Options::new("tls-client")).unwrap();
    let failure = first_failure(&client).await;
    assert!(
        matches!(failure, LinkError::Io(_) | LinkError::PeerClosed),
        "{failure}"
    );
    assert_eq!(broker.connections(), 0);
}

#[test]
fn an_address_without_a_port_is_refused_before_anything_is_tried() {
    let pem = Authority::new().pem();
    assert!(matches!(
        Tls::with_ca_pem("broker.example", pem.as_bytes()),
        Err(TlsError::InvalidAddress { .. })
    ));
}
