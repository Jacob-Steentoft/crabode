//! `MqttService` against an HTTP server on this machine that answers as the Supervisor does.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use crabode_mqtt::Client;
use crabode_mqtt::supervisor::{MqttService, SupervisorError};
use crabode_mqtt::testing::FakeBroker;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

/// Answers one request with `parts`, written one after the other with a pause between them.
/// Returns the address and the request it got.
async fn supervisor(parts: Vec<Vec<u8>>) -> (String, oneshot::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let (sender, request) = oneshot::channel();
    tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        let mut got = Vec::new();
        let mut chunk = [0; 1024];
        while !got.ends_with(b"\r\n\r\n") {
            let read = tcp.read(&mut chunk).await.unwrap();
            if read == 0 {
                break;
            }
            got.extend_from_slice(&chunk[..read]);
        }
        let _ = sender.send(String::from_utf8(got).unwrap());
        for part in parts {
            if tcp.write_all(&part).await.is_err() || tcp.flush().await.is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    (address, request)
}

fn answer(status: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

const BROKER: &str = r#"{"result":"ok","data":{"host":"127.0.0.1","port":1883,"ssl":false,"protocol":"3.1.1","username":"apps","password":"pw","app":"core_mosquitto"}}"#;

#[tokio::test]
async fn the_broker_is_asked_for_with_the_token_and_read_from_the_answer() {
    let (address, request) = supervisor(vec![answer("200 OK", BROKER)]).await;
    let service = MqttService::fetch_from(&address, "app-token")
        .await
        .unwrap();
    assert_eq!(service.address(), "127.0.0.1:1883");
    assert_eq!(service.username.as_deref(), Some("apps"));
    let request = request.await.unwrap();
    assert!(
        request.starts_with("GET /services/mqtt HTTP/1.1\r\n"),
        "{request}"
    );
    assert!(
        request.contains("\r\nAuthorization: Bearer app-token\r\n"),
        "{request}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn over_the_apps_socket_the_broker_is_asked_for_without_a_token() {
    let dir = std::env::temp_dir().join(format!("crabode-mqtt-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("supervisor.sock");
    let _ = std::fs::remove_file(&socket);
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut got = Vec::new();
        let mut chunk = [0; 1024];
        while !got.ends_with(b"\r\n\r\n") {
            let read = stream.read(&mut chunk).await.unwrap();
            if read == 0 {
                break;
            }
            got.extend_from_slice(&chunk[..read]);
        }
        stream.write_all(&answer("200 OK", BROKER)).await.unwrap();
        String::from_utf8(got).unwrap()
    });

    let service = MqttService::fetch_from_socket(&socket).await.unwrap();
    assert_eq!(service.address(), "127.0.0.1:1883");
    let request = server.await.unwrap();
    assert!(
        request.starts_with("GET /services/mqtt HTTP/1.1\r\nHost: supervisor\r\n"),
        "{request}"
    );
    assert!(!request.contains("Authorization"), "{request}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn an_answer_in_pieces_and_in_chunks_is_read_whole() {
    let head = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    let (first, second) = BROKER.split_at(40);
    let parts = vec![
        head[..10].to_vec(),
        head[10..].to_vec(),
        format!("{:x}\r\n{first}\r\n", first.len()).into_bytes(),
        format!("{:x}\r\n{second}\r\n", second.len()).into_bytes(),
        b"0\r\n\r\n".to_vec(),
    ];
    let (address, _) = supervisor(parts).await;
    let service = MqttService::fetch_from(&address, "t").await.unwrap();
    assert_eq!(service.app.as_deref(), Some("core_mosquitto"));
}

#[tokio::test]
async fn an_app_without_access_gets_the_supervisors_reason() {
    let refusal = r#"{"result":"error","message":"No access to mqtt service!","error_key":null,"extra_fields":null}"#;
    let (address, _) = supervisor(vec![answer("403 Forbidden", refusal)]).await;
    let error = MqttService::fetch_from(&address, "t").await.unwrap_err();
    assert!(
        matches!(&error, SupervisorError::Refused { status: 403, message: Some(text) } if text == "No access to mqtt service!"),
        "{error:?}"
    );
}

#[tokio::test]
async fn an_answer_cut_short_is_an_invalid_answer() {
    let full = answer("200 OK", BROKER);
    let (address, _) = supervisor(vec![full[..full.len() - 5].to_vec()]).await;
    let error = MqttService::fetch_from(&address, "t").await.unwrap_err();
    assert!(
        matches!(error, SupervisorError::InvalidAnswer(_)),
        "{error:?}"
    );
}

#[tokio::test]
async fn an_answer_larger_than_64_kib_is_refused() {
    let head = b"HTTP/1.1 200 OK\r\nContent-Length: 100000\r\n\r\n".to_vec();
    let (address, _) = supervisor(vec![head, vec![b' '; 100_000]]).await;
    let error = MqttService::fetch_from(&address, "t").await.unwrap_err();
    assert!(
        matches!(&error, SupervisorError::InvalidAnswer(text) if text.contains("64 KiB")),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_supervisor_that_cannot_be_reached_is_an_io_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    drop(listener);
    let error = MqttService::fetch_from(&address, "t").await.unwrap_err();
    assert!(matches!(error, SupervisorError::Io(_)), "{error:?}");
}

#[tokio::test(start_paused = true)]
async fn a_supervisor_that_says_nothing_is_given_up_after_ten_seconds() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        let (_tcp, _) = listener.accept().await.unwrap();
        std::future::pending::<()>().await;
    });
    let error = MqttService::fetch_from(&address, "t").await.unwrap_err();
    assert!(matches!(error, SupervisorError::Timeout), "{error:?}");
}

#[tokio::test]
async fn the_service_gives_a_client_that_logs_in_to_the_broker() {
    let broker = FakeBroker::new();
    broker.require_credentials("apps", "pw");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let front = broker.clone();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let mut inner = front.open_stream();
            tokio::spawn(async move {
                let _ = tokio::io::copy_bidirectional(&mut tcp, &mut inner).await;
            });
        }
    });
    let body = BROKER.replace("1883", &port.to_string());
    let (address, _) = supervisor(vec![answer("200 OK", &body)]).await;
    let service = MqttService::fetch_from(&address, "t").await.unwrap();

    let client = Client::start(service.connector().unwrap(), service.options("app")).unwrap();
    tokio::time::timeout(Duration::from_secs(10), client.wait_connected())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(broker.connections(), 1);
}

#[test]
#[allow(deprecated)]
fn the_old_name_of_the_error_still_names_it() {
    let error: crabode_mqtt::supervisor::ServiceError = SupervisorError::Timeout;
    assert!(matches!(error, SupervisorError::Timeout));
}
