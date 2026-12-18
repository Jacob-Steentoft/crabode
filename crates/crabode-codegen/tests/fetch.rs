//! `fetch` against a scripted Home Assistant: a real WebSocket server inside the test, over an
//! in-memory pipe for the library and on a local TCP port for the program. It answers from the
//! fictional fixture home (`tests/fixtures/raw`). No test connects anywhere else, and the access
//! token is invented.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
// Without the `cli` feature the tests of the program are not built, and parts of the scripted server
// are only used by them.
#![cfg_attr(not(feature = "cli"), allow(dead_code))]

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crabode_client::Client;
use crabode_codegen::fetch::{FetchError, fetch_raw, fetch_snapshot, snapshot_from_dump};
use crabode_codegen::{Error, RawDump, Snapshot, Warning, WarningKind};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

/// Invented. The tests check that it is never printed. It is made like an error code of Home
/// Assistant (lower case, digits, `_`), so that a server can send it back as one.
const TOKEN: &str = "invented_token_5f1c9a7e_not_a_real_one";
/// Text the scripted server puts into the messages of its refusals: it must never be passed on.
const SERVER_TEXT: &str = "SENTINEL_SERVER_TEXT";

/// The time a test gets, so that a regression fails instead of hanging.
const LIMIT: Duration = Duration::from_secs(60);

async fn within<T>(test: impl Future<Output = T>) -> T {
    tokio::time::timeout(LIMIT, test)
        .await
        .expect("the test did not finish in time")
}

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw")
}

fn fixture_raw() -> RawDump {
    RawDump::from_dir(fixture_dir()).expect("the fixture loads")
}

// ---------------------------------------------------------------------------------------------------
// The scripted server

/// What the server does with one command.
#[derive(Debug, Clone)]
enum Reply {
    /// `success: true` with this result.
    Result(Value),
    /// `success: false` with this error code.
    Refuse(&'static str),
    /// Drop the connection without an answer.
    HangUp,
    /// Never answer this command, and go on with the others.
    Stall,
}

/// What the server answers to the access token.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Auth {
    /// `auth_ok`.
    Accept,
    /// `auth_invalid`.
    Reject,
    /// A message of a type that does not exist: the token itself, with a terminal escape sequence.
    Garbage,
}

/// How a connection ended.
#[derive(Debug, Clone, Copy, PartialEq)]
enum End {
    /// The client sent a WebSocket close frame.
    CloseFrame,
    /// The connection just went away.
    Dropped,
    /// The server ended it, as the script said.
    ByTheScript,
}

/// What the server saw of one connection.
#[derive(Debug)]
struct Served {
    /// The commands the client sent after authenticating, as it sent them.
    commands: Vec<Value>,
    end: End,
}

/// A fictional Home Assistant: it answers the nine commands of a fetch from the fixture, unless the
/// test says otherwise for a command.
#[derive(Debug, Clone)]
struct Script {
    auth: Auth,
    overrides: Vec<(&'static str, Reply)>,
}

impl Script {
    fn fixture() -> Self {
        Self {
            auth: Auth::Accept,
            overrides: Vec::new(),
        }
    }

    fn answering_the_token_with(auth: Auth) -> Self {
        Self {
            auth,
            ..Self::fixture()
        }
    }

    fn with(mut self, command: &'static str, reply: Reply) -> Self {
        self.overrides.push((command, reply));
        self
    }

    fn reply(&self, command: &str, raw: &RawDump) -> Reply {
        if let Some((_, reply)) = self.overrides.iter().find(|(name, _)| *name == command) {
            return reply.clone();
        }
        let result = match command {
            "supported_features" => Value::Null,
            "get_config" => raw.config.clone(),
            "get_states" => raw.states.clone(),
            "get_services" => raw.services.clone(),
            "config/entity_registry/list" => raw.entity_registry.clone(),
            "config/device_registry/list" => raw.device_registry.clone(),
            "config/area_registry/list" => raw.area_registry.clone(),
            "config/floor_registry/list" => raw.floor_registry.clone(),
            "config/label_registry/list" => raw.label_registry.clone(),
            "frontend/get_translations" => raw
                .service_translations
                .clone()
                .expect("the fixture has translations"),
            _ => return Reply::Refuse("unknown_command"),
        };
        Reply::Result(result)
    }
}

async fn send<S: AsyncRead + AsyncWrite + Unpin>(ws: &mut WebSocketStream<S>, message: Value) {
    // A client that has already gone is not this helper's problem: the test checks the outcome.
    let _ = ws.send(Message::text(message.to_string())).await;
}

/// The next message of the client, or how the connection ended. A close frame and a connection
/// that just goes away are told apart.
async fn receive<S: AsyncRead + AsyncWrite + Unpin>(
    ws: &mut WebSocketStream<S>,
) -> Result<Value, End> {
    loop {
        match ws.next().await {
            Some(Ok(Message::Text(text))) => {
                return Ok(serde_json::from_str(text.as_str()).expect("JSON from the client"));
            }
            Some(Ok(Message::Close(_))) => return Err(End::CloseFrame),
            Some(Err(_)) | None => return Err(End::Dropped),
            Some(Ok(_)) => {}
        }
    }
}

/// Serves one connection until the client hangs up or the script does.
async fn serve<S: AsyncRead + AsyncWrite + Unpin>(stream: S, script: Script) -> Served {
    let raw = fixture_raw();
    let version = raw.config["version"].clone();
    let mut ws = tokio_tungstenite::accept_async(stream)
        .await
        .expect("the WebSocket handshake");
    let mut commands = Vec::new();

    send(
        &mut ws,
        json!({"type": "auth_required", "ha_version": version}),
    )
    .await;
    let auth = receive(&mut ws).await.expect("the auth message");
    assert_eq!(auth, json!({"type": "auth", "access_token": TOKEN}));
    let answer = match script.auth {
        Auth::Accept => json!({"type": "auth_ok", "ha_version": version}),
        Auth::Reject => json!({"type": "auth_invalid", "message": SERVER_TEXT}),
        Auth::Garbage => json!({"type": format!("{TOKEN}\u{1b}[31m{SERVER_TEXT}")}),
    };
    send(&mut ws, answer).await;
    if script.auth != Auth::Accept {
        let end = End::ByTheScript;
        return Served { commands, end };
    }

    let end = loop {
        let command = match receive(&mut ws).await {
            Ok(command) => command,
            Err(end) => break end,
        };
        let id = command["id"].as_u64().expect("an id");
        let kind = command["type"].as_str().expect("a type").to_owned();
        if kind != "supported_features" {
            commands.push(command);
        }
        let answer = match script.reply(&kind, &raw) {
            Reply::Result(result) => {
                json!({"id": id, "type": "result", "success": true, "result": result})
            }
            Reply::Refuse(code) => json!({
                "id": id,
                "type": "result",
                "success": false,
                "error": {"code": code, "message": SERVER_TEXT},
            }),
            Reply::HangUp => break End::ByTheScript,
            Reply::Stall => continue,
        };
        send(&mut ws, answer).await;
    };
    Served { commands, end }
}

/// Runs `fetch_raw` against the script over an in-memory pipe. Also returns what the server saw.
async fn fetch(script: Script) -> (Result<(RawDump, Vec<Warning>), FetchError>, Served) {
    within(async {
        let (client_end, server_end) = tokio::io::duplex(16 * 1024);
        let client = async {
            let client = Client::connect_over(client_end, TOKEN)
                .await
                .expect("connecting");
            let fetched = fetch_raw(&client).await;
            client.close();
            fetched
        };
        tokio::join!(client, serve(server_end, script))
    })
    .await
}

// ---------------------------------------------------------------------------------------------------
// The library

#[tokio::test]
async fn a_fetch_gives_the_same_snapshot_as_the_fixture_on_disk() {
    let (fetched, served) = fetch(Script::fixture()).await;
    let (raw, warnings) = fetched.expect("the fetch works");

    assert_eq!(served.end, End::CloseFrame);
    assert_eq!(warnings, []);
    assert_eq!(raw, fixture_raw());
    assert_eq!(
        Snapshot::from_raw(&raw).expect("the fetched dump converts"),
        Snapshot::from_raw(&fixture_raw()).expect("the fixture converts")
    );

    // Nine commands, each once, all of them read-only, and nothing else.
    let mut sent: Vec<Value> = served
        .commands
        .into_iter()
        .map(|mut command| {
            command.as_object_mut().expect("an object").remove("id");
            command
        })
        .collect();
    sent.sort_by_key(|command| command["type"].as_str().map(str::to_owned));
    assert_eq!(
        sent,
        [
            json!({"type": "config/area_registry/list"}),
            json!({"type": "config/device_registry/list"}),
            json!({"type": "config/entity_registry/list"}),
            json!({"type": "config/floor_registry/list"}),
            json!({"type": "config/label_registry/list"}),
            json!({"type": "frontend/get_translations", "language": "en", "category": "services"}),
            json!({"type": "get_config"}),
            json!({"type": "get_services"}),
            json!({"type": "get_states"}),
        ]
    );
}

#[tokio::test]
async fn commands_an_older_home_assistant_does_not_know_are_empty_with_a_warning() {
    let script = Script::fixture()
        .with(
            "config/floor_registry/list",
            Reply::Refuse("unknown_command"),
        )
        .with(
            "config/label_registry/list",
            Reply::Refuse("unknown_command"),
        )
        .with(
            "frontend/get_translations",
            Reply::Refuse("unknown_command"),
        );
    let (fetched, _) = fetch(script).await;
    let (raw, warnings) = fetched.expect("the fetch works");

    assert_eq!(
        raw,
        RawDump {
            floor_registry: json!([]),
            label_registry: json!([]),
            service_translations: None,
            ..fixture_raw()
        }
    );
    assert!(
        warnings
            .iter()
            .all(|warning| warning.kind == WarningKind::CommandNotSupported)
    );
    let lines: Vec<String> = warnings.iter().map(Warning::to_string).collect();
    assert_eq!(
        lines,
        [
            "the floor registry (config/floor_registry/list): not a command this Home Assistant \
             knows (an older version), taken as empty",
            "the label registry (config/label_registry/list): not a command this Home Assistant \
             knows (an older version), taken as empty",
            "the service translations (frontend/get_translations): not a command this Home \
             Assistant knows (an older version), taken as empty",
        ]
    );

    // Such a dump still gives a snapshot: without floors and labels.
    let (snapshot, _) = Snapshot::from_raw(&raw).expect("the dump converts");
    assert!(snapshot.floors.is_empty() && snapshot.labels.is_empty());
    assert!(!snapshot.entities.is_empty());
}

#[tokio::test]
async fn only_an_unknown_command_makes_an_optional_command_empty() {
    for command in [
        "config/floor_registry/list",
        "config/label_registry/list",
        "frontend/get_translations",
    ] {
        let script = Script::fixture().with(command, Reply::Refuse("unauthorized"));
        let (fetched, _) = fetch(script).await;
        assert_eq!(
            fetched,
            Err(FetchError::Refused {
                command,
                code: Some("unauthorized".to_owned())
            })
        );
    }

    // And a command every Home Assistant has is never optional.
    let script = Script::fixture().with("get_services", Reply::Refuse("unknown_command"));
    let (fetched, _) = fetch(script).await;
    assert!(
        matches!(
            fetched,
            Err(FetchError::Refused {
                command: "get_services",
                ..
            })
        ),
        "{fetched:?}"
    );
}

#[tokio::test]
async fn a_refusal_is_an_error_that_names_the_command_and_quotes_nothing() {
    let script = Script::fixture().with("get_states", Reply::Refuse("unknown_error"));
    let (fetched, _) = fetch(script).await;
    let error = fetched.expect_err("the fetch fails");

    assert_eq!(
        error,
        FetchError::Refused {
            command: "get_states",
            code: Some("unknown_error".to_owned())
        }
    );
    assert_eq!(
        error.to_string(),
        "Home Assistant refused the command `get_states` (error code `unknown_error`)"
    );
    assert!(!format!("{error} {error:?}").contains(SERVER_TEXT));

    // A code that is not a plain word is not shown either.
    let script = Script::fixture().with("get_states", Reply::Refuse("SENTINEL code 31337"));
    let (fetched, _) = fetch(script).await;
    let error = fetched.expect_err("the fetch fails");
    assert_eq!(
        error.to_string(),
        "Home Assistant refused the command `get_states`"
    );
    assert!(!format!("{error:?}").contains("SENTINEL"));
}

#[tokio::test]
async fn a_server_that_hangs_up_during_the_fetch_is_an_error() {
    let script = Script::fixture().with("get_services", Reply::HangUp);
    let (fetched, _) = fetch(script).await;
    let error = fetched.expect_err("the fetch fails");

    assert!(
        matches!(error, FetchError::ConnectionLost { .. }),
        "{error:?}"
    );
    assert!(
        error
            .to_string()
            .starts_with("the connection to Home Assistant ended before the command `"),
        "{error}"
    );
}

#[tokio::test]
async fn a_home_assistant_that_is_still_starting_is_refused_by_the_snapshot() {
    let mut config = fixture_raw().config;
    config["state"] = json!("NOT_RUNNING");
    let script = Script::fixture().with("get_config", Reply::Result(config));
    let (fetched, _) = fetch(script).await;
    let (raw, _) = fetched.expect("the fetch itself works");

    assert!(matches!(Snapshot::from_raw(&raw), Err(Error::NotRunning)));
}

/// Runs `fetch_snapshot` against the script over an in-memory pipe, with `token` to look for.
async fn fetch_made(
    script: Script,
    token: &str,
    previous: Option<&Snapshot>,
) -> Result<(Snapshot, Vec<Warning>), FetchError> {
    within(async {
        let (client_end, server_end) = tokio::io::duplex(16 * 1024);
        let client = async {
            let client = Client::connect_over(client_end, TOKEN)
                .await
                .expect("connecting");
            let made = fetch_snapshot(&client, token, previous).await;
            client.close();
            made
        };
        tokio::join!(client, serve(server_end, script)).0
    })
    .await
}

fn fixture_snapshot() -> Snapshot {
    Snapshot::from_raw(&fixture_raw())
        .expect("the fixture converts")
        .0
}

#[tokio::test]
async fn fetch_snapshot_gives_the_snapshot_of_the_fixture() {
    let (snapshot, warnings) = fetch_made(Script::fixture(), TOKEN, None)
        .await
        .expect("the fetch works");

    assert_eq!(snapshot, fixture_snapshot());
    assert_eq!(warnings, Snapshot::from_raw(&fixture_raw()).unwrap().1);
}

#[tokio::test]
async fn fetch_snapshot_keeps_what_the_previous_snapshot_knew_and_the_warnings_of_the_fetch() {
    let mut previous = fixture_snapshot();
    previous
        .entities
        .get_mut("light.porch")
        .expect("the fixture has the porch light")
        .attributes
        .insert(
            "seen_when_it_was_on".to_owned(),
            crabode_codegen::schema::JsonType::Number,
        );
    let script = Script::fixture().with(
        "config/floor_registry/list",
        Reply::Refuse("unknown_command"),
    );
    let (snapshot, warnings) = fetch_made(script, TOKEN, Some(&previous))
        .await
        .expect("the fetch works");

    assert_eq!(
        snapshot.entities["light.porch"].attributes["seen_when_it_was_on"],
        crabode_codegen::schema::JsonType::Number
    );
    // The warning of the fetch comes before those of the conversion.
    assert_eq!(warnings[0].kind, WarningKind::CommandNotSupported);
}

#[tokio::test]
async fn fetch_snapshot_refuses_answers_that_hold_the_token_wherever_it_is() {
    let fixture = fixture_raw();
    let mut state = fixture.states.clone();
    state[0]["state"] = json!(format!("on {TOKEN}"));
    let mut name = fixture.states.clone();
    name[0]["attributes"]["friendly_name"] = json!(TOKEN);
    let mut key = fixture.config.clone();
    key[TOKEN] = json!(true);
    let mut entity_id = fixture.states.clone();
    entity_id[0]["entity_id"] = json!(format!("sensor.{TOKEN}"));
    for (command, result) in [
        ("get_states", state),
        ("get_states", name),
        ("get_config", key),
        ("get_states", entity_id),
    ] {
        let script = Script::fixture().with(command, Reply::Result(result));
        let error = fetch_made(script, TOKEN, None).await.unwrap_err();
        assert_eq!(error, FetchError::TokenInAnswers);
        assert!(!error.to_string().contains(TOKEN), "{error}");
    }
}

#[tokio::test]
async fn fetch_snapshot_refuses_a_previous_snapshot_that_holds_the_token() {
    let mut previous = fixture_snapshot();
    previous
        .entities
        .get_mut("light.porch")
        .expect("the fixture has the porch light")
        .attributes
        .insert(TOKEN.to_owned(), crabode_codegen::schema::JsonType::String);

    let error = fetch_made(Script::fixture(), TOKEN, Some(&previous))
        .await
        .unwrap_err();
    assert_eq!(error, FetchError::TokenInSnapshot);
    assert!(!error.to_string().contains(TOKEN), "{error}");

    // Without it, the same fetch works.
    assert!(fetch_made(Script::fixture(), TOKEN, None).await.is_ok());
}

#[test]
fn a_token_that_json_would_escape_is_found_in_a_previous_snapshot() {
    let odd = "to\"ken\\with\tescapes";
    let mut previous = fixture_snapshot();
    previous
        .entities
        .get_mut("light.porch")
        .expect("the fixture has the porch light")
        .attributes
        .insert(odd.to_owned(), crabode_codegen::schema::JsonType::String);

    assert_eq!(
        snapshot_from_dump(&fixture_raw(), Vec::new(), odd, Some(&previous)).unwrap_err(),
        FetchError::TokenInSnapshot
    );
}

#[test]
fn a_token_that_is_one_character_refuses_every_snapshot() {
    assert_eq!(
        snapshot_from_dump(&fixture_raw(), Vec::new(), "a", None).unwrap_err(),
        FetchError::TokenInAnswers
    );
}

#[test]
fn an_empty_token_is_not_looked_for_because_every_text_holds_it() {
    let (snapshot, _) = snapshot_from_dump(&fixture_raw(), Vec::new(), "", None)
        .expect("nothing is refused for a token that is nothing");
    assert_eq!(snapshot, fixture_snapshot());
}

#[test]
fn a_dump_that_was_taken_too_early_is_refused_with_a_typed_error() {
    let mut raw = fixture_raw();
    raw.config["state"] = json!("NOT_RUNNING");
    assert_eq!(
        snapshot_from_dump(&raw, Vec::new(), TOKEN, None).unwrap_err(),
        FetchError::NotRunning
    );

    let mut raw = fixture_raw();
    raw.states = json!({"not": "a list"});
    assert!(matches!(
        snapshot_from_dump(&raw, Vec::new(), TOKEN, None).unwrap_err(),
        FetchError::UnexpectedShape { .. }
    ));
}

// ---------------------------------------------------------------------------------------------------
// The program

#[cfg(feature = "cli")]
mod cli {
    use std::ffi::OsString;
    use std::fs;
    use std::process::{Command, ExitStatus};

    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;

    use super::*;

    /// Another invented token, for the place the program must not take it from.
    const OTHER_TOKEN: &str = "invented-token-of-the-wrong-place";

    /// An empty directory of its own for one test.
    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A scripted server on a local port: its `http://` URL, and a task that ends when the one
    /// connection it serves has.
    async fn listen(script: Script) -> (String, JoinHandle<Served>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binding");
        let port = listener.local_addr().expect("an address").port();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accepting");
            serve(stream, script).await
        });
        (format!("http://127.0.0.1:{port}"), server)
    }

    struct Run {
        status: ExitStatus,
        stderr: String,
    }

    /// One run of `crabode-codegen fetch`.
    #[derive(Default)]
    struct Fetch {
        args: Vec<OsString>,
        env: Vec<(&'static str, String)>,
    }

    impl Fetch {
        fn arg(mut self, name: &str, value: impl Into<OsString>) -> Self {
            self.args.push(name.into());
            self.args.push(value.into());
            self
        }

        fn flag(mut self, name: &str) -> Self {
            self.args.push(name.into());
            self
        }

        fn env(mut self, name: &'static str, value: &str) -> Self {
            self.env.push((name, value.to_owned()));
            self
        }

        /// Runs the program. Whatever happens, it prints nothing on standard output, and no token
        /// and nothing the server said in a refusal anywhere.
        async fn run(self) -> Run {
            let mut command = Command::new(env!("CARGO_BIN_EXE_crabode-codegen"));
            command
                .arg("fetch")
                .args(self.args)
                // Nothing of the machine the tests run on gets into the program.
                .env_remove("HA_URL")
                .env_remove("HA_TOKEN")
                .envs(self.env);
            let output = within(tokio::task::spawn_blocking(move || command.output()))
                .await
                .expect("the thread of the program")
                .expect("starting the program");
            let stdout = String::from_utf8(output.stdout).expect("text on stdout");
            let stderr = String::from_utf8(output.stderr).expect("text on stderr");
            assert_eq!(stdout, "", "{stderr}");
            for token in [TOKEN, OTHER_TOKEN] {
                assert!(!stderr.contains(token), "the token is in:\n{stderr}");
            }
            assert!(!stderr.contains(SERVER_TEXT), "{stderr}");
            Run {
                status: output.status,
                stderr,
            }
        }
    }

    fn fixture_snapshot_text() -> String {
        let (snapshot, _) = Snapshot::from_raw(&fixture_raw()).expect("the fixture converts");
        snapshot.to_json_string()
    }

    fn file_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn the_token_comes_from_the_file_and_the_raw_responses_can_be_kept() {
        let dir = scratch("fetch-token-file");
        let out = dir.join("snapshot.json");
        let raw_dir = dir.join("raw");
        let token_file = dir.join("token.txt");
        fs::write(&token_file, format!("\u{feff}{TOKEN}\r\n")).unwrap();
        let (url, server) = listen(Script::fixture()).await;

        let run = Fetch::default()
            .arg("--url", &url)
            .arg("--token-file", &token_file)
            .arg("--out", &out)
            .arg("--save-raw", &raw_dir)
            // The file wins: the server only accepts `TOKEN`.
            .env("HA_TOKEN", OTHER_TOKEN)
            .run()
            .await;
        assert!(run.status.success(), "{}", run.stderr);
        // The program says goodbye: a close frame, not a connection that just goes away.
        let served = within(server).await.expect("the server");
        assert_eq!((served.commands.len(), served.end), (9, End::CloseFrame));

        assert_eq!(fs::read_to_string(&out).unwrap(), fixture_snapshot_text());
        assert_eq!(file_names(&dir), ["raw", "snapshot.json", "token.txt"]);

        // The same summary as `snapshot` prints.
        for line in [
            "Home Assistant 2026.1.0\n",
            "45 entities in 29 domains\n",
            "13 services in 9 domains\n",
            "6 warnings\n",
            "not merged with a previous snapshot\n",
            "wrote ",
        ] {
            assert!(
                run.stderr.contains(line),
                "{line:?} is not in:\n{}",
                run.stderr
            );
        }

        // The nine raw responses, as `snapshot --raw-dir` reads them, and a warning about them.
        assert_eq!(
            file_names(&raw_dir),
            [
                "area_registry.json",
                "config.json",
                "device_registry.json",
                "entity_registry.json",
                "floor_registry.json",
                "label_registry.json",
                "service_translations.json",
                "services.json",
                "states.json",
            ]
        );
        assert_eq!(RawDump::from_dir(&raw_dir).unwrap(), fixture_raw());
        // They hold live values: where the system has such a thing, only the owner can read them.
        #[cfg(unix)]
        for name in file_names(&raw_dir) {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(raw_dir.join(&name))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "{name}");
        }
        let warning = run.stderr.lines().last().unwrap();
        assert!(
            warning.starts_with("warning: ")
                && warning.contains("raw")
                && warning.contains("live values")
                && warning.ends_with("Do not commit that directory."),
            "{warning}"
        );
    }

    #[tokio::test]
    async fn the_token_and_the_address_come_from_the_environment() {
        let dir = scratch("fetch-environment");
        let out = dir.join("snapshot.json");
        let (url, server) = listen(Script::fixture()).await;

        let run = Fetch::default()
            .arg("--out", &out)
            .env("HA_URL", &url)
            .env("HA_TOKEN", &format!("  {TOKEN}\n"))
            .run()
            .await;
        assert!(run.status.success(), "{}", run.stderr);
        let served = within(server).await.expect("the server");
        assert_eq!(served.end, End::CloseFrame);

        assert_eq!(fs::read_to_string(&out).unwrap(), fixture_snapshot_text());
        // Nothing but the snapshot, and no word about raw responses.
        assert_eq!(file_names(&dir), ["snapshot.json"]);
        assert!(!run.stderr.contains("raw responses"), "{}", run.stderr);

        // A second fetch is merged with the file that is there, and gives the same bytes.
        let (url, server) = listen(Script::fixture()).await;
        let run = Fetch::default()
            .arg("--out", &out)
            .env("HA_URL", &url)
            .env("HA_TOKEN", TOKEN)
            .run()
            .await;
        assert!(run.status.success(), "{}", run.stderr);
        let served = within(server).await.expect("the server");
        assert_eq!(served.end, End::CloseFrame);
        assert!(
            run.stderr.contains("merged with the previous snapshot"),
            "{}",
            run.stderr
        );
        assert_eq!(fs::read_to_string(&out).unwrap(), fixture_snapshot_text());
    }

    #[tokio::test]
    async fn without_a_token_or_an_address_the_program_says_where_they_come_from() {
        let dir = scratch("fetch-nothing-given");
        let out = dir.join("snapshot.json");
        // Nothing is ever sent here: the program must stop before it connects.
        let url = "http://127.0.0.1:9";

        let run = Fetch::default()
            .arg("--url", url)
            .arg("--out", &out)
            .run()
            .await;
        assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
        assert!(
            run.stderr.starts_with("error: no access token: ")
                && run.stderr.contains("--token-file")
                && run.stderr.contains("HA_TOKEN")
                && run.stderr.contains("no --token argument"),
            "{}",
            run.stderr
        );

        // An empty variable is no token, and neither is an empty file or one with more in it.
        let run = Fetch::default()
            .arg("--url", url)
            .arg("--out", &out)
            .env("HA_TOKEN", " ")
            .run()
            .await;
        assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
        assert!(run.stderr.contains("no access token"), "{}", run.stderr);

        let token_file = dir.join("token.txt");
        let two_tokens = format!("{TOKEN}\n{OTHER_TOKEN}\n");
        for (content, expected) in [("\n", "is empty"), (two_tokens.as_str(), "nothing else")] {
            fs::write(&token_file, content).unwrap();
            let run = Fetch::default()
                .arg("--url", url)
                .arg("--out", &out)
                .arg("--token-file", &token_file)
                .run()
                .await;
            assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
            assert!(
                run.stderr.contains("token.txt") && run.stderr.contains(expected),
                "{}",
                run.stderr
            );
        }

        // A token file that is not there is an error, also when the environment has a token.
        let run = Fetch::default()
            .arg("--url", url)
            .arg("--out", &out)
            .arg("--token-file", dir.join("missing.txt"))
            .env("HA_TOKEN", TOKEN)
            .run()
            .await;
        assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
        assert!(
            run.stderr.contains("cannot read the token file"),
            "{}",
            run.stderr
        );

        // No address.
        let run = Fetch::default()
            .arg("--out", &out)
            .env("HA_TOKEN", TOKEN)
            .run()
            .await;
        assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
        assert!(
            run.stderr.contains("--url") && run.stderr.contains("HA_URL"),
            "{}",
            run.stderr
        );

        assert_eq!(file_names(&dir), ["token.txt"]);
    }

    #[tokio::test]
    async fn a_fetch_that_fails_leaves_the_output_file_as_it_was() {
        let dir = scratch("fetch-failures");
        let out = dir.join("snapshot.json");
        let before = "what was there before\n";
        fs::write(&out, before).unwrap();

        let cases = [
            (
                Script::fixture().with("get_states", Reply::Refuse("unknown_error")),
                "refused the command `get_states` (error code `unknown_error`)",
            ),
            (
                Script::fixture().with("config/area_registry/list", Reply::HangUp),
                "the connection to Home Assistant ended before the command `",
            ),
            (
                Script::answering_the_token_with(Auth::Reject),
                "rejected the access token. Check the token (--token-file or HA_TOKEN)",
            ),
        ];
        for (script, expected) in cases {
            let (url, server) = listen(script).await;
            let run = Fetch::default()
                .arg("--url", &url)
                .arg("--out", &out)
                .arg("--save-raw", dir.join("raw"))
                .flag("--fresh")
                .env("HA_TOKEN", TOKEN)
                .run()
                .await;
            within(server).await.expect("the server");

            assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
            assert!(run.stderr.starts_with("error: "), "{}", run.stderr);
            assert!(run.stderr.contains(expected), "{}", run.stderr);
            assert_eq!(fs::read_to_string(&out).unwrap(), before);
            // No half-written snapshot next to it, and no raw responses of a fetch that failed.
            assert_eq!(file_names(&dir), ["snapshot.json"]);
        }

        // Home Assistant is still starting: the fetch works, the snapshot is refused.
        let mut config = fixture_raw().config;
        config["state"] = json!("NOT_RUNNING");
        let (url, server) =
            listen(Script::fixture().with("get_config", Reply::Result(config))).await;
        let run = Fetch::default()
            .arg("--url", &url)
            .arg("--out", &out)
            .flag("--fresh")
            .env("HA_TOKEN", TOKEN)
            .run()
            .await;
        within(server).await.expect("the server");
        assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
        assert!(
            run.stderr.contains("had not finished starting"),
            "{}",
            run.stderr
        );
        assert_eq!(fs::read_to_string(&out).unwrap(), before);

        // The file that is there is not a snapshot, so it cannot be merged with: also untouched, and
        // found out before connecting (the server is never asked: it would hang the test).
        let (url, server) = listen(Script::fixture()).await;
        let run = Fetch::default()
            .arg("--url", &url)
            .arg("--out", &out)
            .env("HA_TOKEN", TOKEN)
            .run()
            .await;
        assert!(!server.is_finished());
        server.abort();
        assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
        assert!(
            run.stderr.contains("cannot use the previous snapshot")
                && run.stderr.contains("--fresh"),
            "{}",
            run.stderr
        );
        assert_eq!(fs::read_to_string(&out).unwrap(), before);
        assert_eq!(file_names(&dir), ["snapshot.json"]);
    }

    #[tokio::test]
    async fn a_server_that_is_not_there_or_says_nothing_is_a_clear_error() {
        let dir = scratch("fetch-unreachable");
        let out = dir.join("snapshot.json");

        // A port nothing listens on: it was free a moment ago.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binding");
        let port = listener.local_addr().expect("an address").port();
        drop(listener);
        let run = Fetch::default()
            .arg("--url", format!("http://127.0.0.1:{port}"))
            .arg("--out", &out)
            .env("HA_TOKEN", TOKEN)
            .run()
            .await;
        assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
        assert!(
            run.stderr.contains("could not connect to Home Assistant")
                && run.stderr.contains("Check the URL"),
            "{}",
            run.stderr
        );

        // A server that accepts the connection and then says nothing.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binding");
        let port = listener.local_addr().expect("an address").port();
        let silent = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accepting");
            tokio::time::sleep(LIMIT).await;
            drop(stream);
        });
        let run = Fetch::default()
            .arg("--url", format!("http://127.0.0.1:{port}"))
            .arg("--out", &out)
            .arg("--timeout", "1")
            .env("HA_TOKEN", TOKEN)
            .run()
            .await;
        silent.abort();
        assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
        assert!(
            run.stderr.contains("within 1 s") && run.stderr.contains("Check the URL"),
            "{}",
            run.stderr
        );

        // An address that is not one.
        let run = Fetch::default()
            .arg("--url", "homeassistant.invalid:8123")
            .arg("--out", &out)
            .env("HA_TOKEN", TOKEN)
            .run()
            .await;
        assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
        assert!(
            run.stderr.contains("invalid Home Assistant URL"),
            "{}",
            run.stderr
        );

        assert_eq!(file_names(&dir), [] as [&str; 0]);
    }

    #[test]
    fn there_is_no_way_to_pass_the_token_as_an_argument() {
        let output = Command::new(env!("CARGO_BIN_EXE_crabode-codegen"))
            .args(["fetch", "--url", "http://127.0.0.1:9", "--out"])
            .arg(scratch("fetch-token-argument").join("snapshot.json"))
            .args(["--token", "an-invented-token"])
            .env_remove("HA_URL")
            .env_remove("HA_TOKEN")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains("unexpected argument '--token'"), "{stderr}");

        // The help says why.
        let output = Command::new(env!("CARGO_BIN_EXE_crabode-codegen"))
            .args(["fetch", "--help"])
            .output()
            .unwrap();
        let help = String::from_utf8(output.stdout).unwrap();
        assert!(
            help.contains("There is deliberately no --token argument"),
            "{help}"
        );
    }

    #[tokio::test]
    async fn a_server_that_sends_the_token_back_gets_it_nowhere() {
        let dir = scratch("fetch-token-echo");
        let out = dir.join("snapshot.json");
        // `run` checks every time that the token is not in what the program prints.
        let fetch = |url: &str| {
            Fetch::default()
                .arg("--url", url)
                .arg("--out", &out)
                .arg("--save-raw", dir.join("raw"))
                .env("HA_TOKEN", TOKEN)
                .run()
        };

        // As an error code: the one thing of a refusal that is shown.
        let script = Script::fixture().with("get_states", Reply::Refuse(TOKEN));
        let (url, server) = listen(script).await;
        let run = fetch(&url).await;
        within(server).await.expect("the server");
        assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
        assert!(
            run.stderr
                .contains("refused the command `get_states` (error code `<the access token>`)"),
            "{}",
            run.stderr
        );
        assert_eq!(file_names(&dir), [] as [&str; 0]);

        // As the type of the answer to the login, with a terminal escape sequence behind it.
        let (url, server) = listen(Script::answering_the_token_with(Auth::Garbage)).await;
        let run = fetch(&url).await;
        within(server).await.expect("the server");
        assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
        assert!(
            run.stderr
                .contains("did not answer like Home Assistant. Check the URL"),
            "{}",
            run.stderr
        );
        assert!(!run.stderr.contains('\u{1b}'), "{:?}", run.stderr);
        assert_eq!(file_names(&dir), [] as [&str; 0]);

        // In a result: as a state, which only the raw responses would hold; as a name, which the
        // snapshot would hold; as a key; and as an entity id, which the summary could quote.
        let fixture = fixture_raw();
        let mut state = fixture.states.clone();
        state[0]["state"] = json!(format!("on {TOKEN}"));
        let mut name = fixture.states.clone();
        name[0]["attributes"]["friendly_name"] = json!(TOKEN);
        let mut key = fixture.config.clone();
        key[TOKEN] = json!(true);
        let mut entity_id = fixture.states.clone();
        entity_id[0]["entity_id"] = json!(format!("sensor.{TOKEN}"));
        for (command, result) in [
            ("get_states", state),
            ("get_states", name),
            ("get_config", key),
            ("get_states", entity_id),
        ] {
            let script = Script::fixture().with(command, Reply::Result(result));
            let (url, server) = listen(script).await;
            let run = fetch(&url).await;
            within(server).await.expect("the server");
            assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
            assert!(
                run.stderr.contains("sent the access token back")
                    && run.stderr.contains("Nothing was written"),
                "{}",
                run.stderr
            );
            // Neither the snapshot nor the raw responses.
            assert_eq!(file_names(&dir), [] as [&str; 0]);
        }

        // In the previous snapshot, as an attribute key that the merge would keep.
        let mut previous: Value = serde_json::from_str(&fixture_snapshot_text()).unwrap();
        previous["entities"]["light.porch"]["attributes"][TOKEN] = json!("string");
        let before = serde_json::to_string_pretty(&previous).unwrap();
        assert!(Snapshot::from_json_str(&before).is_ok());
        fs::write(&out, &before).unwrap();
        let (url, server) = listen(Script::fixture()).await;
        let run = fetch(&url).await;
        within(server).await.expect("the server");
        assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
        assert!(
            run.stderr
                .contains("the snapshot would contain the access token")
                && run.stderr.contains("Nothing was written"),
            "{}",
            run.stderr
        );
        assert_eq!(fs::read_to_string(&out).unwrap(), before);
        assert_eq!(file_names(&dir), ["snapshot.json"]);
    }

    #[tokio::test]
    async fn a_snapshot_that_cannot_be_put_in_place_leaves_nothing_behind() {
        let dir = scratch("fetch-write-fails");
        // What is there under the name of the output is a directory: the fetch works, the
        // temporary file is written, and putting it in place fails.
        let out = dir.join("snapshot.json");
        fs::create_dir(&out).unwrap();
        fs::write(out.join("kept.txt"), "what was there before\n").unwrap();
        let (url, server) = listen(Script::fixture()).await;

        let run = Fetch::default()
            .arg("--url", &url)
            .arg("--out", &out)
            .flag("--fresh")
            .env("HA_TOKEN", TOKEN)
            .run()
            .await;
        let served = within(server).await.expect("the server");
        assert_eq!((served.commands.len(), served.end), (9, End::CloseFrame));

        assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
        assert!(
            run.stderr.starts_with("error: cannot access ") && run.stderr.contains("snapshot.json"),
            "{}",
            run.stderr
        );
        // The error is about the file that was asked for, and the temporary file is gone.
        assert!(!run.stderr.contains(".tmp"), "{}", run.stderr);
        assert!(!run.stderr.contains("wrote "), "{}", run.stderr);
        assert_eq!(file_names(&dir), ["snapshot.json"]);
        assert_eq!(file_names(&out), ["kept.txt"]);
        assert_eq!(
            fs::read_to_string(out.join("kept.txt")).unwrap(),
            "what was there before\n"
        );
    }

    #[tokio::test]
    async fn a_server_that_stops_answering_after_the_login_runs_into_the_timeout() {
        let dir = scratch("fetch-stalled");
        let out = dir.join("snapshot.json");
        let script = Script::fixture().with("get_services", Reply::Stall);
        let (url, server) = listen(script).await;

        let run = Fetch::default()
            .arg("--url", &url)
            .arg("--out", &out)
            .arg("--timeout", "1")
            .env("HA_TOKEN", TOKEN)
            .run()
            .await;
        // The login worked and the other eight commands were answered.
        let served = within(server).await.expect("the server");
        assert_eq!(served.commands.len(), 9);

        assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
        assert!(
            run.stderr.contains("did not answer everything within 1 s")
                && run.stderr.contains("--timeout"),
            "{}",
            run.stderr
        );
        assert_eq!(file_names(&dir), [] as [&str; 0]);
    }

    #[tokio::test]
    async fn what_can_be_seen_to_be_wrong_is_refused_before_connecting() {
        let dir = scratch("fetch-checked-first");
        let out = dir.join("snapshot.json");
        // A server that must not get a connection.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binding");
        let port = listener.local_addr().expect("an address").port();
        let url = format!("http://127.0.0.1:{port}");

        // The folder of the output is not there.
        let run = Fetch::default()
            .arg("--url", &url)
            .arg("--out", dir.join("missing").join("snapshot.json"))
            .env("HA_TOKEN", TOKEN)
            .run()
            .await;
        assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
        assert!(
            run.stderr.starts_with("error: cannot access ")
                && run
                    .stderr
                    .contains("missing: the folder for --out does not exist"),
            "{}",
            run.stderr
        );

        // The folder that the raw responses go into is not there.
        let run = Fetch::default()
            .arg("--url", &url)
            .arg("--out", &out)
            .arg("--save-raw", dir.join("absent").join("raw"))
            .env("HA_TOKEN", TOKEN)
            .run()
            .await;
        assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
        assert!(
            run.stderr
                .contains("absent: the folder for --save-raw does not exist"),
            "{}",
            run.stderr
        );

        // An address with a user name and a password: refused, and not repeated.
        for address in [
            format!("http://someone:invented-password@127.0.0.1:{port}"),
            format!("someone:invented-password@127.0.0.1:{port}/"),
        ] {
            let run = Fetch::default()
                .arg("--url", &address)
                .arg("--out", &out)
                .env("HA_TOKEN", TOKEN)
                .run()
                .await;
            assert_eq!(run.status.code(), Some(1), "{}", run.stderr);
            assert!(
                run.stderr
                    .contains("must not contain a user name or a password"),
                "{}",
                run.stderr
            );
            assert!(
                !run.stderr.contains("someone") && !run.stderr.contains("invented-password"),
                "{}",
                run.stderr
            );
        }

        // Nobody connected, and nothing was written.
        let connection = tokio::time::timeout(Duration::from_millis(200), listener.accept()).await;
        assert!(connection.is_err(), "the program connected");
        assert_eq!(file_names(&dir), [] as [&str; 0]);
    }
}
