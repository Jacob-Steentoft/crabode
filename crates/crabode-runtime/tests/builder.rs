//! What the builder is told: modes by name, the connection from the environment, optional
//! pieces. On the paused clock, against `FakeHa`. Every name is made up.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::assert_matches;
use std::time::Duration;

use crabode_client::ConnectError;
use crabode_runtime::env::HomeAssistant;
use crabode_runtime::runtime::{AutomationResult, BoxError, BuildError, RunError};
use crabode_runtime::testing::{FakeHa, within};
use crabode_runtime::{Ha, Runtime, Store};
use tokio::sync::oneshot;

const LIMIT: Duration = Duration::from_hours(24);

async fn turn_on(ha: Ha) -> AutomationResult {
    ha.call(&crabode_runtime::service::ServiceCall::new(
        "light", "turn_on",
    ))
    .await?;
    Ok(())
}

async fn turn_off(ha: Ha) -> AutomationResult {
    ha.call(&crabode_runtime::service::ServiceCall::new(
        "light", "turn_off",
    ))
    .await?;
    Ok(())
}

/// Runs two automations, `bright` (`light.turn_on`) and `dim` (`light.turn_off`), until both
/// have made their call, and returns the services that reached the fake.
async fn services_that_were_sent(
    configure: impl FnOnce(
        crabode_runtime::runtime::RuntimeBuilder,
    ) -> crabode_runtime::runtime::RuntimeBuilder,
) -> Vec<String> {
    let fake = FakeHa::new();
    let builder = Runtime::builder()
        .connector(fake.connector())
        .automation("bright", turn_on)
        .automation("dim", turn_off);
    let runtime = configure(builder).build().expect("a runtime");
    let (stop, stopped) = oneshot::channel::<()>();
    let running = tokio::spawn(runtime.run_until(stopped));
    // Whatever is going to be sent has been sent by then.
    tokio::time::sleep(Duration::from_secs(10)).await;
    fake.settle().await;
    let mut sent: Vec<String> = fake
        .calls()
        .iter()
        .map(|call| call.service.clone())
        .collect();
    sent.sort();
    drop(stop);
    running.await.unwrap().unwrap();
    sent
}

#[tokio::test(start_paused = true)]
async fn dry_run_except_leaves_only_the_named_automations_live() {
    within(LIMIT, async {
        let sent = services_that_were_sent(|builder| builder.dry_run_except(["bright"])).await;
        assert_eq!(sent, ["turn_on"]);
        let all_dry =
            services_that_were_sent(|builder| builder.dry_run_except(Vec::<String>::new())).await;
        assert_eq!(all_dry.len(), 0, "{all_dry:?}");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_last_word_on_the_default_mode_counts_and_a_named_one_beats_it() {
    within(LIMIT, async {
        // `dry_run` after `dry_run_except` takes it back.
        let sent =
            services_that_were_sent(|builder| builder.dry_run_except(["bright"]).dry_run(false))
                .await;
        assert_eq!(sent, ["turn_off", "turn_on"]);
        // And the other way round.
        let sent =
            services_that_were_sent(|builder| builder.dry_run(false).dry_run_except(["dim"])).await;
        assert_eq!(sent, ["turn_off"]);
        // A name in `dry_run_for` beats the rest.
        let sent = services_that_were_sent(|builder| {
            builder
                .dry_run_except(["bright"])
                .dry_run_for("bright", true)
                .dry_run_for("dim", false)
        })
        .await;
        assert_eq!(sent, ["turn_off"]);
    })
    .await;
}

#[test]
fn a_name_that_no_automation_has_is_refused_with_the_names_there_are() {
    let fake = FakeHa::new();
    let error = Runtime::builder()
        .connector(fake.connector())
        .automation("bright", turn_on)
        .automation("dim", turn_off)
        .dry_run_except(["bright", "bright_porch"])
        .build()
        .unwrap_err();
    assert_eq!(
        error,
        BuildError::UnknownAutomation {
            setting: "`dry_run_except`",
            name: "bright_porch".to_owned(),
            known: vec!["bright".to_owned(), "dim".to_owned()],
        }
    );
    assert_eq!(
        error.to_string(),
        "`dry_run_except` names `bright_porch`, which no automation is registered under \
         (the automations are `bright`, `dim`)"
    );
    let none = Runtime::builder()
        .connector(fake.connector())
        .call_limit_for("ghost", crabode_runtime::limit::CallLimit::unlimited())
        .build()
        .unwrap_err();
    assert!(
        none.to_string().ends_with("(the automations are none)"),
        "{none}"
    );
}

#[test]
fn connecting_as_an_app_needs_the_token_when_the_runtime_is_built() {
    if std::env::var_os("SUPERVISOR_TOKEN").is_some() {
        return;
    }
    let error = Runtime::builder()
        .connect_to_supervisor()
        .automation("bright", turn_on)
        .build()
        .unwrap_err();
    assert_eq!(error, BuildError::NoSupervisorToken);
}

#[test]
fn a_connection_from_the_environment_builds_and_does_not_show_its_token() {
    for source in [
        HomeAssistant::Supervisor {
            token: "do-not-print".to_owned(),
        },
        HomeAssistant::Url {
            url: "http://homeassistant.example:8123".to_owned(),
            token: "do-not-print".to_owned(),
        },
    ] {
        let builder = Runtime::builder()
            .connect_from(source)
            .automation("bright", turn_on);
        assert!(!format!("{builder:?}").contains("do-not-print"));
        let runtime = builder.build().expect("a runtime");
        assert!(!format!("{runtime:?}").contains("do-not-print"));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn an_app_reaches_home_assistant_over_the_supervisors_socket_without_a_token() {
    let fake = FakeHa::new();
    fake.set_token("");
    let dir = std::env::temp_dir().join(format!("crabode-runtime-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("supervisor.sock");
    let _ = std::fs::remove_file(&socket);
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let proxy = {
        let fake = fake.clone();
        tokio::spawn(async move {
            let (mut app, _) = listener.accept().await.unwrap();
            let mut ha = fake.open_stream();
            let _ = tokio::io::copy_bidirectional(&mut app, &mut ha).await;
        })
    };

    let runtime = Runtime::builder()
        .connect_from(HomeAssistant::SupervisorSocket { path: socket })
        .automation("bright", turn_on)
        .build()
        .expect("a runtime");
    let (stop, stopped) = oneshot::channel::<()>();
    let running = tokio::spawn(runtime.run_until(stopped));
    tokio::time::timeout(Duration::from_secs(20), async {
        while !fake.calls().iter().any(|call| call.service == "turn_on") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the call arrives through the socket");
    drop(stop);
    running.await.unwrap().unwrap();
    proxy.abort();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_missing_supervisor_token_ends_the_run_at_once_and_is_not_tried_again() {
    within(LIMIT, async {
        let runtime = Runtime::builder()
            .connector(|| async {
                Err::<crabode_client::Client, _>(ConnectError::NoSupervisorToken)
            })
            .build()
            .expect("a runtime");
        let ended = runtime.run_until(std::future::pending::<()>()).await;
        assert_matches!(
            ended,
            Err(RunError::Connect(ConnectError::NoSupervisorToken))
        );
    })
    .await;
}

#[test]
fn optional_pieces_go_in_as_they_are() {
    let fake = FakeHa::new();
    let file: Option<Store> = None;
    for store in [file, Some(Store::in_memory())] {
        Runtime::builder()
            .connector(fake.connector())
            .store(store)
            .build()
            .expect("a runtime");
    }
    Runtime::builder()
        .connector(fake.connector())
        .store(Store::in_memory())
        .build()
        .expect("a runtime");
    Runtime::builder()
        .connector(fake.connector())
        .store(None)
        .build()
        .expect("a runtime");
}

/// The result type that `crabode_runtime` names is the one automations return.
#[tokio::test(start_paused = true)]
async fn an_automation_may_return_the_result_type_of_the_runtime() {
    async fn named(_ha: Ha) -> AutomationResult {
        Err(BoxError::from("only to be returned"))
    }
    let fake = FakeHa::new();
    let _runtime = Runtime::builder()
        .connector(fake.connector())
        .automation("named", named)
        .build()
        .expect("a runtime");
}

#[tokio::test(start_paused = true)]
async fn caller_options_leave_the_dry_run_choice_alone() {
    within(LIMIT, async {
        let options = crabode_runtime::call::CallerOptions::default();
        // After `dry_run_except`: `bright` stays live and `dim` stays dry.
        let sent = services_that_were_sent(|builder| {
            builder
                .dry_run_except(["bright"])
                .caller_options(options.clone())
        })
        .await;
        assert_eq!(sent, ["turn_on"]);
        // Before it: the same.
        let sent = services_that_were_sent(|builder| {
            builder
                .caller_options(options.clone())
                .dry_run_except(["bright"])
        })
        .await;
        assert_eq!(sent, ["turn_on"]);
        let sent = services_that_were_sent(|builder| {
            builder.dry_run(true).caller_options(options.clone())
        })
        .await;
        // After `dry_run(true)`: nothing is sent.
        assert_eq!(sent.len(), 0, "{sent:?}");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_dry_run_mode_in_the_caller_options_acts_like_dry_run_true() {
    use crabode_runtime::call::{CallerOptions, Mode};
    within(LIMIT, async {
        let dry = CallerOptions::default().with_mode(Mode::DryRun);
        let sent = services_that_were_sent(|builder| builder.caller_options(dry.clone())).await;
        assert_eq!(sent.len(), 0, "{sent:?}");
        // The automation that is named still decides for itself, in either order.
        let sent = services_that_were_sent(|builder| {
            builder
                .caller_options(dry.clone())
                .dry_run_except(["bright"])
        })
        .await;
        assert_eq!(sent, ["turn_on"]);
        let sent = services_that_were_sent(|builder| {
            builder
                .dry_run_except(["bright"])
                .caller_options(dry.clone())
        })
        .await;
        assert_eq!(sent, ["turn_on"]);
        // `Live` in the options does not undo a choice made with the builder.
        let sent = services_that_were_sent(|builder| {
            builder
                .dry_run(true)
                .caller_options(CallerOptions::default().with_mode(Mode::Live))
        })
        .await;
        assert_eq!(sent.len(), 0, "{sent:?}");
    })
    .await;
}
