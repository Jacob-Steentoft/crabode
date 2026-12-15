//! `fetch` against a scripted Home Assistant: a real WebSocket server inside the test, over an
//! in-memory pipe for the library and on a local TCP port for the program. It answers from the
//! fictional fixture home (`tests/fixtures/raw`). No test connects anywhere else, and the access
//! token is invented.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use ha_client::Client;
use ha_codegen::fetch::{FetchError, fetch_raw};
use ha_codegen::{Error, RawDump, Snapshot, Warning, WarningKind};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

/// Invented. The tests check that it is never printed.
const TOKEN: &str = "invented-token-5f1c9a7e-not-a-real-one";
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
}

/// A fictional Home Assistant: it answers the nine commands of a fetch from the fixture, unless the
/// test says otherwise for a command.
#[derive(Debug, Clone)]
struct Script {
    accept_token: bool,
    overrides: Vec<(&'static str, Reply)>,
}

impl Script {
    fn fixture() -> Self {
        Self {
            accept_token: true,
            overrides: Vec::new(),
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

/// The next message of the client, or `None` when it has hung up.
async fn receive<S: AsyncRead + AsyncWrite + Unpin>(ws: &mut WebSocketStream<S>) -> Option<Value> {
    loop {
        match ws.next().await? {
            Ok(Message::Text(text)) => {
                return Some(serde_json::from_str(text.as_str()).expect("JSON from the client"));
            }
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => {}
        }
    }
}

/// Serves one connection until the client hangs up or the script does. Returns the commands the
/// client sent after authenticating, as it sent them.
async fn serve<S: AsyncRead + AsyncWrite + Unpin>(stream: S, script: Script) -> Vec<Value> {
    let raw = fixture_raw();
    let version = raw.config["version"].clone();
    let mut ws = tokio_tungstenite::accept_async(stream)
        .await
        .expect("the WebSocket handshake");

    send(
        &mut ws,
        json!({"type": "auth_required", "ha_version": version}),
    )
    .await;
    let auth = receive(&mut ws).await.expect("the auth message");
    assert_eq!(auth, json!({"type": "auth", "access_token": TOKEN}));
    if !script.accept_token {
        send(
            &mut ws,
            json!({"type": "auth_invalid", "message": SERVER_TEXT}),
        )
        .await;
        return Vec::new();
    }
    send(&mut ws, json!({"type": "auth_ok", "ha_version": version})).await;

    let mut commands = Vec::new();
    while let Some(command) = receive(&mut ws).await {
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
            Reply::HangUp => break,
        };
        send(&mut ws, answer).await;
    }
    commands
}

/// Runs `fetch_raw` against the script over an in-memory pipe. Also returns what the server saw.
async fn fetch(script: Script) -> (Result<(RawDump, Vec<Warning>), FetchError>, Vec<Value>) {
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
    let (fetched, commands) = fetch(Script::fixture()).await;
    let (raw, warnings) = fetched.expect("the fetch works");

    assert_eq!(warnings, []);
    assert_eq!(raw, fixture_raw());
    assert_eq!(
        Snapshot::from_raw(&raw).expect("the fetched dump converts"),
        Snapshot::from_raw(&fixture_raw()).expect("the fixture converts")
    );

    // Nine commands, each once, all of them read-only, and nothing else.
    let mut sent: Vec<Value> = commands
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
    async fn listen(script: Script) -> (String, JoinHandle<Vec<Value>>) {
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

    /// One run of `ha-codegen fetch`.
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
            let mut command = Command::new(env!("CARGO_BIN_EXE_ha-codegen"));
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
        assert_eq!(within(server).await.expect("the server").len(), 9);

        assert_eq!(fs::read_to_string(&out).unwrap(), fixture_snapshot_text());
        assert_eq!(file_names(&dir), ["raw", "snapshot.json", "token.txt"]);

        // The same summary as `snapshot` prints.
        for line in [
            "Home Assistant 2026.1.0\n",
            "43 entities in 29 domains\n",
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
        within(server).await.expect("the server");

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
        within(server).await.expect("the server");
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
                Script {
                    accept_token: false,
                    ..Script::fixture()
                },
                "rejected the access token. Check the token (--token-file or HA_TOKEN)",
            ),
        ];
        for (script, expected) in cases {
            let (url, server) = listen(script).await;
            let run = Fetch::default()
                .arg("--url", &url)
                .arg("--out", &out)
                .arg("--save-raw", dir.join("raw"))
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

        // The file that is there is not a snapshot, so it cannot be merged with: also untouched.
        let (url, server) = listen(Script::fixture()).await;
        let run = Fetch::default()
            .arg("--url", &url)
            .arg("--out", &out)
            .env("HA_TOKEN", TOKEN)
            .run()
            .await;
        within(server).await.expect("the server");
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
        let output = Command::new(env!("CARGO_BIN_EXE_ha-codegen"))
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
        let output = Command::new(env!("CARGO_BIN_EXE_ha-codegen"))
            .args(["fetch", "--help"])
            .output()
            .unwrap();
        let help = String::from_utf8(output.stdout).unwrap();
        assert!(
            help.contains("There is deliberately no --token argument"),
            "{help}"
        );
    }
}
