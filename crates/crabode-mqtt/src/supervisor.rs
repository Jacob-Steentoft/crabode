//! The broker the Supervisor gives an app (add-on): [`MqttService`].

use std::fmt;
use std::io;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::Options;
use crate::transport::{Connect, Tcp};

/// Where the Supervisor answers an app.
const SUPERVISOR: &str = "supervisor:80";
/// The environment variable that holds an app's token.
const TOKEN_VARIABLE: &str = "SUPERVISOR_TOKEN";
/// The environment variable that holds the path of an app's Unix socket to the Supervisor.
#[cfg(unix)]
const SOCKET_VARIABLE: &str = "SUPERVISOR_SOCKET";
const PATH: &str = "/services/mqtt";
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_ANSWER: usize = 64 * 1024;

/// The MQTT broker that the Supervisor's Services API gives an app (add-on).
///
/// The app's `config.yaml` has `services: ["mqtt:need"]` (or `"mqtt:want"`). The request is
/// `GET http://supervisor/services/mqtt`, over the app's socket in `SUPERVISOR_SOCKET` or with the
/// token in `SUPERVISOR_TOKEN`. On a usual installation the broker is the Mosquitto broker app, with a
/// user of its own for apps.
///
/// ```no_run
/// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
/// use crabode_mqtt::{Client, supervisor::MqttService};
///
/// let service = MqttService::fetch().await?;
/// let client = Client::start(service.connector()?, service.options("porch-automations"))?;
/// # Ok(()) }
/// ```
///
/// It is read once: the client keeps these settings across reconnects, so a program that
/// should follow a changed password fetches again and starts a new client.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MqttService {
    /// The broker's host name or IP address (`core-mosquitto` for the Mosquitto app).
    pub host: String,
    /// Its port.
    pub port: u16,
    /// Whether it wants TLS.
    pub ssl: bool,
    /// The MQTT version it names: `3.1.1`, or `3.1` (this client speaks 3.1.1 either way).
    pub protocol: String,
    /// The user name, if it wants one.
    pub username: Option<String>,
    /// The password, if it wants one. Hidden in the `Debug` form.
    pub password: Option<String>,
    /// The slug of the app that provides the broker (`core_mosquitto`), if the Supervisor says.
    pub app: Option<String>,
}

/// The old name of [`SupervisorError`].
#[deprecated(since = "0.1.1", note = "renamed to `SupervisorError`")]
pub type ServiceError = SupervisorError;

/// Why [`MqttService::fetch`] found no broker.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SupervisorError {
    /// Neither `SUPERVISOR_SOCKET` nor `SUPERVISOR_TOKEN` is set: the program does not run as
    /// an app.
    #[error("neither SUPERVISOR_SOCKET nor SUPERVISOR_TOKEN is set: run as an app (add-on)")]
    NoSupervisorToken,
    /// The Supervisor could not be reached, or the connection broke.
    #[error("the Supervisor could not be reached: {0}")]
    Io(#[from] io::Error),
    /// The Supervisor did not answer within 10 seconds.
    #[error("the Supervisor did not answer within 10 s")]
    Timeout,
    /// The Supervisor answered with an error: 403 when `config.yaml` does not ask for the
    /// `mqtt` service, 400 ("Service not enabled") when no app provides a broker.
    #[error("the Supervisor refused (HTTP {status}){}", message.as_deref().map(|text| format!(": {text}")).unwrap_or_default())]
    Refused {
        /// The HTTP status.
        status: u16,
        /// The Supervisor's message, if it sent one.
        message: Option<String>,
    },
    /// The answer is not what the Services API sends.
    #[error("the Supervisor's answer could not be read: {0}")]
    InvalidAnswer(String),
    /// The broker wants TLS and the crate was built without its `rustls` feature.
    #[error("the broker wants TLS, but crabode-mqtt was built without its `rustls` feature")]
    TlsNotEnabled,
    /// The TLS connector could not be made.
    #[cfg(feature = "rustls")]
    #[error(transparent)]
    Tls(#[from] crate::TlsError),
}

impl MqttService {
    /// Asks the Supervisor: on Unix over the app's socket in `SUPERVISOR_SOCKET` when that is
    /// set (Supervisor 2026.11 and later), otherwise over TCP with the token in
    /// `SUPERVISOR_TOKEN`, which the Supervisor still accepts and says it will stop.
    ///
    /// # Errors
    ///
    /// [`SupervisorError::NoSupervisorToken`] outside an app, and otherwise as for
    /// [`fetch_from`](Self::fetch_from) and [`fetch_from_socket`](Self::fetch_from_socket).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. It only reads from the Supervisor; nothing is changed by dropping it.
    ///
    /// # Examples
    ///
    /// See [`MqttService`] for a program's use of it, and [`fetch_from`](Self::fetch_from) for
    /// an example that runs.
    pub async fn fetch() -> Result<Self, SupervisorError> {
        let lookup = |name: &str| std::env::var(name).ok();
        #[cfg(unix)]
        if let Some(socket) = socket_from(lookup) {
            return Self::fetch_from_socket(socket).await;
        }
        let token = token_from(lookup)?;
        Self::fetch_from(SUPERVISOR, &token).await
    }

    /// Asks the Services API over the Unix socket at `path`, without a token: the Supervisor
    /// knows an app by its socket.
    ///
    /// # Errors
    ///
    /// [`SupervisorError::Io`], [`SupervisorError::Timeout`], [`SupervisorError::Refused`] or
    /// [`SupervisorError::InvalidAnswer`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. It only reads from the Supervisor; nothing is changed by dropping it.
    #[cfg(unix)]
    pub async fn fetch_from_socket(
        path: impl AsRef<std::path::Path>,
    ) -> Result<Self, SupervisorError> {
        let path = path.as_ref();
        let asked = async {
            let stream = tokio::net::UnixStream::connect(path).await?;
            exchange(stream, "supervisor", None).await
        };
        let (status, body) = tokio::time::timeout(FETCH_TIMEOUT, asked)
            .await
            .map_err(|_| SupervisorError::Timeout)??;
        read_answer(status, &body)
    }

    /// Asks the Services API at `address` (`host:port`, plain HTTP) with `token`: for a test,
    /// or a Supervisor reached another way.
    ///
    /// # Errors
    ///
    /// [`SupervisorError::Io`], [`SupervisorError::Timeout`], [`SupervisorError::Refused`] or
    /// [`SupervisorError::InvalidAnswer`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. It only reads from the Supervisor; nothing is changed by dropping it.
    ///
    /// # Examples
    ///
    /// Against a server on this machine that answers as the Supervisor does (a program uses
    /// [`fetch`](Self::fetch), which finds the Supervisor and the token itself):
    ///
    /// ```
    /// use crabode_mqtt::supervisor::MqttService;
    /// use tokio::io::{AsyncReadExt, AsyncWriteExt};
    /// use tokio::net::TcpListener;
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
    /// let listener = TcpListener::bind("127.0.0.1:0").await?;
    /// let address = listener.local_addr()?.to_string();
    /// tokio::spawn(async move {
    ///     let (mut stream, _) = listener.accept().await.unwrap();
    ///     let mut request = [0; 1024];
    ///     let _ = stream.read(&mut request).await;
    ///     let body = r#"{"result":"ok","data":{"host":"core-mosquitto","port":1883,"ssl":false,"protocol":"3.1.1","username":"apps","password":"secret"}}"#;
    ///     let answer = format!(
    ///         "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
    ///         body.len()
    ///     );
    ///     stream.write_all(answer.as_bytes()).await.unwrap();
    /// });
    ///
    /// let service = MqttService::fetch_from(&address, "token").await?;
    /// assert_eq!(service.address(), "core-mosquitto:1883");
    /// let options = service.options("porch-automations");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # }).unwrap();
    /// ```
    pub async fn fetch_from(address: &str, token: &str) -> Result<Self, SupervisorError> {
        let (status, body) = tokio::time::timeout(FETCH_TIMEOUT, get(address, token))
            .await
            .map_err(|_| SupervisorError::Timeout)??;
        read_answer(status, &body)
    }

    /// The broker's address as `host:port` (an IPv6 address in brackets).
    #[must_use]
    pub fn address(&self) -> String {
        host_port(&self.host, self.port)
    }

    /// The connector: [`Tcp`], or with `ssl` a `Tls` (cargo feature `rustls`) that trusts the certificate
    /// authorities of the operating system and checks the certificate against the host.
    ///
    /// # Errors
    ///
    /// [`SupervisorError::TlsNotEnabled`] when the broker wants TLS and the `rustls` feature is
    /// off; with it, `SupervisorError::Tls` when the connector cannot be made.
    pub fn connector(&self) -> Result<Box<dyn Connect>, SupervisorError> {
        if !self.ssl {
            return Ok(Box::new(Tcp::new(self.address())));
        }
        #[cfg(feature = "rustls")]
        {
            Ok(Box::new(crate::Tls::new(self.address())?))
        }
        #[cfg(not(feature = "rustls"))]
        {
            Err(SupervisorError::TlsNotEnabled)
        }
    }

    /// [`Options`] for `client_id` with the service's user name and password (an empty password
    /// when it gives only a user name).
    #[must_use]
    pub fn options(&self, client_id: impl Into<String>) -> Options {
        let options = Options::new(client_id);
        match &self.username {
            Some(username) => {
                options.credentials(username.clone(), self.password.clone().unwrap_or_default())
            }
            None => options,
        }
    }
}

impl fmt::Debug for MqttService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MqttService")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("ssl", &self.ssl)
            .field("protocol", &self.protocol)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .field("app", &self.app)
            .finish()
    }
}

/// `host:port`, with an IPv6 address in brackets.
pub(crate) fn host_port(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn token_from(lookup: impl FnOnce(&str) -> Option<String>) -> Result<String, SupervisorError> {
    lookup(TOKEN_VARIABLE)
        .map(|token| token.trim().to_owned())
        .filter(|token| !token.is_empty())
        .ok_or(SupervisorError::NoSupervisorToken)
}

#[cfg(unix)]
fn socket_from(lookup: impl FnOnce(&str) -> Option<String>) -> Option<std::path::PathBuf> {
    lookup(SOCKET_VARIABLE)
        .map(|path| path.trim().to_owned())
        .filter(|path| !path.is_empty())
        .map(std::path::PathBuf::from)
}

async fn get(address: &str, token: &str) -> Result<(u16, Vec<u8>), SupervisorError> {
    let stream = TcpStream::connect(address).await?;
    exchange(stream, address, Some(token)).await
}

async fn exchange<S>(
    mut stream: S,
    host: &str,
    token: Option<&str>,
) -> Result<(u16, Vec<u8>), SupervisorError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let authorization = token
        .map(|token| format!("Authorization: Bearer {token}\r\n"))
        .unwrap_or_default();
    let request = format!(
        "GET {PATH} HTTP/1.1\r\nHost: {host}\r\n{authorization}\
         Accept: application/json\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await?;
    let mut answer = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        let read = stream.read(&mut chunk).await?;
        answer.extend_from_slice(&chunk[..read]);
        if answer.len() > MAX_ANSWER {
            return Err(SupervisorError::InvalidAnswer(
                "it is larger than 64 KiB".to_owned(),
            ));
        }
        if let Some(complete) =
            parse_http(&answer, read == 0).map_err(SupervisorError::InvalidAnswer)?
        {
            return Ok(complete);
        }
    }
}

/// An HTTP/1.1 answer: `None` while more is needed, then the status and the body.
fn parse_http(answer: &[u8], ended: bool) -> Result<Option<(u16, Vec<u8>)>, String> {
    let more = |what: &str| {
        if ended {
            Err(format!("it ended inside {what}"))
        } else {
            Ok(None)
        }
    };
    let Some(head_end) = find(answer, b"\r\n\r\n") else {
        return more("its headers");
    };
    let head = std::str::from_utf8(&answer[..head_end])
        .map_err(|_| "its headers are not text".to_owned())?;
    let mut lines = head.split("\r\n");
    let mut status_line = lines.next().unwrap_or_default().splitn(3, ' ');
    if !status_line
        .next()
        .is_some_and(|version| version.starts_with("HTTP/1."))
    {
        return Err("it is not HTTP/1.x".to_owned());
    }
    let status = status_line
        .next()
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| "it has no status".to_owned())?;
    let mut length = None;
    let mut chunked = false;
    for line in lines {
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| format!("`{line}` is not a header"))?;
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            length = Some(
                value
                    .parse::<usize>()
                    .map_err(|_| format!("`{value}` is not a length"))?,
            );
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            chunked = value
                .split(',')
                .any(|coding| coding.trim().eq_ignore_ascii_case("chunked"));
        }
    }
    let body = &answer[head_end + 4..];
    if chunked {
        return match dechunk(body)? {
            Some(body) => Ok(Some((status, body))),
            None => more("its body"),
        };
    }
    match length {
        Some(length) if body.len() >= length => Ok(Some((status, body[..length].to_vec()))),
        Some(_) => more("its body"),
        None if ended => Ok(Some((status, body.to_vec()))),
        None => Ok(None),
    }
}

/// A chunked body: `None` until its last chunk has come.
fn dechunk(mut body: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let mut out = Vec::new();
    loop {
        let Some(line_end) = find(body, b"\r\n") else {
            return Ok(None);
        };
        let size = std::str::from_utf8(&body[..line_end])
            .ok()
            .and_then(|line| line.split(';').next())
            .and_then(|size| usize::from_str_radix(size.trim(), 16).ok())
            .ok_or_else(|| "a chunk has no size".to_owned())?;
        body = &body[line_end + 2..];
        if size == 0 {
            return Ok(Some(out));
        }
        let Some(data) = body.get(..size) else {
            return Ok(None);
        };
        let Some(rest) = body.get(size..) else {
            return Ok(None);
        };
        match rest.get(..2) {
            None => return Ok(None),
            Some(b"\r\n") => {}
            Some(_) => return Err("a chunk is longer than its size".to_owned()),
        }
        out.extend_from_slice(data);
        body = &rest[2..];
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// The Services API's `{"result": "ok", "data": {...}}`, or its `{"result": "error",
/// "message": ...}`.
fn read_answer(status: u16, body: &[u8]) -> Result<MqttService, SupervisorError> {
    let json: Option<Value> = serde_json::from_slice(body).ok();
    let ok = json
        .as_ref()
        .and_then(|json| json.get("result"))
        .and_then(Value::as_str)
        == Some("ok");
    if status != 200 || !ok {
        let message = json
            .as_ref()
            .and_then(|json| json.get("message"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                let text = String::from_utf8_lossy(body).trim().to_owned();
                (!text.is_empty() && json.is_none()).then_some(text)
            });
        return Err(SupervisorError::Refused { status, message });
    }
    let data = json
        .as_ref()
        .and_then(|json| json.get("data"))
        .and_then(Value::as_object)
        .ok_or_else(|| SupervisorError::InvalidAnswer("it has no `data`".to_owned()))?;
    let text = |key: &str| -> Result<Option<String>, SupervisorError> {
        match data.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(SupervisorError::InvalidAnswer(format!(
                "`{key}` is not text"
            ))),
        }
    };
    let host = text("host")?
        .filter(|host| !host.is_empty())
        .ok_or_else(|| SupervisorError::InvalidAnswer("it has no `host`".to_owned()))?;
    let port = data
        .get("port")
        .and_then(Value::as_u64)
        .and_then(|port| u16::try_from(port).ok())
        .filter(|port| *port != 0)
        .ok_or_else(|| SupervisorError::InvalidAnswer("it has no valid `port`".to_owned()))?;
    let ssl = match data.get("ssl") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(ssl)) => *ssl,
        Some(_) => {
            return Err(SupervisorError::InvalidAnswer(
                "`ssl` is not true or false".to_owned(),
            ));
        }
    };
    Ok(MqttService {
        host,
        port,
        ssl,
        protocol: text("protocol")?.unwrap_or_else(|| "3.1.1".to_owned()),
        username: text("username")?,
        password: text("password")?,
        app: text("app")?.or(text("addon")?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn http(head: &str, body: &str) -> Vec<u8> {
        format!("{head}\r\n\r\n{body}").into_bytes()
    }

    #[test]
    #[cfg(unix)]
    fn the_socket_comes_from_the_environment_and_must_not_be_empty() {
        assert_eq!(
            socket_from(|name| (name == "SUPERVISOR_SOCKET").then(|| " /run/s.sock\n".to_owned())),
            Some(std::path::PathBuf::from("/run/s.sock"))
        );
        assert_eq!(socket_from(|_| Some("  ".to_owned())), None);
        assert_eq!(socket_from(|_| None), None);
    }

    #[test]
    fn the_token_comes_from_the_environment_and_must_not_be_empty() {
        assert_eq!(
            token_from(|name| (name == "SUPERVISOR_TOKEN").then(|| " abc \n".to_owned())).unwrap(),
            "abc"
        );
        assert!(matches!(
            token_from(|_| Some("  ".to_owned())),
            Err(SupervisorError::NoSupervisorToken)
        ));
        assert!(matches!(
            token_from(|_| None),
            Err(SupervisorError::NoSupervisorToken)
        ));
    }

    #[test]
    fn an_answer_with_a_length_is_complete_when_the_body_is() {
        let answer = http("HTTP/1.1 200 OK\r\nContent-Length: 4", "abcd");
        assert_eq!(parse_http(&answer[..answer.len() - 1], false), Ok(None));
        assert_eq!(
            parse_http(&answer, false),
            Ok(Some((200, b"abcd".to_vec())))
        );
        assert!(parse_http(&answer[..answer.len() - 1], true).is_err());
        assert_eq!(parse_http(&answer[..10], false), Ok(None));
        assert!(parse_http(&answer[..10], true).is_err());
    }

    #[test]
    fn a_chunked_answer_is_joined_and_complete_at_its_last_chunk() {
        let answer = http(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked",
            "3\r\nabc\r\nA;ext=1\r\n0123456789\r\n0\r\n\r\n",
        );
        assert_eq!(
            parse_http(&answer, false),
            Ok(Some((200, b"abc0123456789".to_vec())))
        );
        for cut in 1..20 {
            assert_eq!(
                parse_http(&answer[..answer.len() - cut - 2], false),
                Ok(None),
                "{cut}"
            );
        }
        let wrong = http(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked",
            "2\r\nabc\r\n0\r\n\r\n",
        );
        assert!(parse_http(&wrong, false).is_err());
        let huge = http(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked",
            "ffffffffffffffff\r\nabc",
        );
        assert_eq!(parse_http(&huge, false), Ok(None));
        let no_size = http("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked", "xyz\r\n");
        assert!(parse_http(&no_size, false).is_err());
    }

    #[test]
    fn without_a_length_the_body_ends_with_the_connection() {
        let answer = http("HTTP/1.0 403 Forbidden", "nope");
        assert_eq!(parse_http(&answer, false), Ok(None));
        assert_eq!(parse_http(&answer, true), Ok(Some((403, b"nope".to_vec()))));
    }

    #[test]
    fn what_is_not_http_is_refused() {
        for answer in [
            http("SSH-2.0-OpenSSH", ""),
            http("HTTP/1.1 OK", ""),
            http("HTTP/1.1 200 OK\r\nno colon", ""),
            http("HTTP/1.1 200 OK\r\nContent-Length: many", ""),
        ] {
            assert!(parse_http(&answer, true).is_err(), "{answer:?}");
        }
    }

    #[test]
    fn the_services_answer_gives_the_broker() {
        let body = br#"{"result":"ok","data":{"host":"core-mosquitto","port":1883,"ssl":false,
            "protocol":"3.1.1","username":"apps","password":"secret","app":"core_mosquitto"}}"#;
        let service = read_answer(200, body).unwrap();
        assert_eq!(service.address(), "core-mosquitto:1883");
        assert_eq!(service.username.as_deref(), Some("apps"));
        assert_eq!(service.password.as_deref(), Some("secret"));
        assert_eq!(service.app.as_deref(), Some("core_mosquitto"));
        assert!(!service.ssl);
        let shown = format!("{service:?}");
        assert!(!shown.contains("secret"), "{shown}");
        assert!(shown.contains("***"), "{shown}");
    }

    #[test]
    fn what_the_services_answer_may_leave_out_has_its_default() {
        let body = br#"{"result":"ok","data":{"host":"2001:db8::7","port":8883,"addon":"other"}}"#;
        let service = read_answer(200, body).unwrap();
        assert_eq!(service.address(), "[2001:db8::7]:8883");
        assert_eq!(service.protocol, "3.1.1");
        assert_eq!(service.username, None);
        assert_eq!(service.password, None);
        assert_eq!(service.app.as_deref(), Some("other"));
        assert!(!service.ssl);
    }

    #[test]
    fn a_services_answer_without_a_broker_is_refused() {
        for body in [
            r#"{"result":"ok"}"#,
            r#"{"result":"ok","data":{"port":1883}}"#,
            r#"{"result":"ok","data":{"host":"","port":1883}}"#,
            r#"{"result":"ok","data":{"host":"h","port":70000}}"#,
            r#"{"result":"ok","data":{"host":"h","port":"1883"}}"#,
            r#"{"result":"ok","data":{"host":"h","port":1883,"ssl":"yes"}}"#,
            r#"{"result":"ok","data":{"host":"h","port":1883,"username":7}}"#,
        ] {
            assert!(
                matches!(
                    read_answer(200, body.as_bytes()),
                    Err(SupervisorError::InvalidAnswer(_))
                ),
                "{body}"
            );
        }
    }

    #[test]
    fn an_error_of_the_supervisor_keeps_its_status_and_message() {
        let refused = read_answer(
            403,
            br#"{"result":"error","message":"No access to mqtt service!"}"#,
        );
        assert!(matches!(
            refused,
            Err(SupervisorError::Refused { status: 403, message: Some(ref text) }) if text == "No access to mqtt service!"
        ));
        let not_enabled = read_answer(
            400,
            br#"{"result":"error","message":"Service not enabled"}"#,
        )
        .unwrap_err();
        assert_eq!(
            not_enabled.to_string(),
            "the Supervisor refused (HTTP 400): Service not enabled"
        );
        assert!(matches!(
            read_answer(401, b"401: Unauthorized"),
            Err(SupervisorError::Refused { status: 401, message: Some(ref text) }) if text == "401: Unauthorized"
        ));
        assert_eq!(
            read_answer(500, b"").unwrap_err().to_string(),
            "the Supervisor refused (HTTP 500)"
        );
    }

    #[test]
    fn the_options_carry_the_login() {
        let mut service = read_answer(
            200,
            br#"{"result":"ok","data":{"host":"h","port":1883,"username":"apps","password":"pw"}}"#,
        )
        .unwrap();
        let shown = format!("{:?}", service.options("me"));
        assert!(shown.contains("apps"), "{shown}");
        service.username = None;
        let shown = format!("{:?}", service.options("me"));
        assert!(!shown.contains("apps"), "{shown}");
    }

    #[test]
    fn a_broker_that_wants_tls_gets_a_tls_connector_or_says_the_feature_is_off() {
        let mut service = read_answer(
            200,
            br#"{"result":"ok","data":{"host":"broker.example","port":8883,"ssl":true}}"#,
        )
        .unwrap();
        let connector = service.connector();
        #[cfg(not(feature = "rustls"))]
        assert!(matches!(connector, Err(SupervisorError::TlsNotEnabled)));
        #[cfg(feature = "rustls")]
        assert!(
            matches!(
                connector,
                Ok(_)
                    | Err(SupervisorError::Tls(
                        crate::TlsError::NoSystemAuthorities { .. }
                    ))
            ),
            "{:?}",
            connector.err()
        );
        service.ssl = false;
        assert!(service.connector().is_ok());
    }
}
