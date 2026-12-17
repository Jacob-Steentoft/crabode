//! The MQTT side of the kit: what a test can say about the broker, what `finish` is strict
//! about, and a broker that restarts.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use crabode_mqtt::{Client, Options, Publish};
use crabode_runtime::Ha;
use crabode_runtime::runtime::BoxError;
use crabode_testkit::{Retained, Scenario};

use common::*;

const SET: &str = "hall-automations/hall_mode/set";
const STATE: &str = "hall-automations/hall_mode/state";

/// A select that shows the last mode it was told.
fn with_select() -> Scenario {
    Scenario::new()
        .with_mqtt("hall-automations")
        .automation("hall_mode", |ha: Ha| async move {
            let select = ha
                .mqtt()?
                .select("hall_mode", ["Auto", "On", "Off"])
                .declare()
                .await?;
            select.set("Auto").await?;
            let commands = select.commands();
            loop {
                let chosen = commands.next().await.ok_or("MQTT closed")??;
                select.set(&chosen).await?;
            }
            #[allow(unreachable_code)]
            Ok::<(), BoxError>(())
        })
}

/// Another client of the broker that publishes an event (a message that is not retained), as
/// a program that announces something does.
async fn announce(run: &crabode_testkit::Run, topic: &str, payload: &str) {
    let client = Client::start(
        run.mqtt().fake_broker().connector(),
        Options::new("the-event-sender"),
    )
    .expect("valid options");
    client.wait_connected().await.expect("connected");
    client
        .publish(Publish::text(topic, payload))
        .await
        .expect("published");
    run.settle().await;
}

#[test]
fn what_the_program_published_can_be_checked_and_state_needs_no_mention() {
    passes(async {
        let run = with_select().start().await;
        // Discovery and state are retained: nothing has to be said about them.
        assert_eq!(run.mqtt().retained(STATE).as_deref(), Some("Auto"));
        assert!(
            run.mqtt()
                .retained_json("homeassistant/select/hall_mode/config")
                .is_some()
        );
        run.mqtt().expect_no_publish();

        run.mqtt().discard_published();
        run.mqtt().publish(SET, "On").await;
        run.mqtt().expect_published(STATE, "On");
        run.mqtt().expect_no_publish_under("hall-automations");
        run.finish().await;
    });
}

#[test]
fn a_message_with_another_payload_says_what_was_published_instead() {
    let message = failure_of(async {
        let run = with_select().start().await;
        run.mqtt().discard_published();
        run.mqtt().publish(SET, "On").await;
        run.mqtt().expect_published(STATE, "Off");
        run.finish().await;
    });
    assert!(
        message.contains("a message was not published (+"),
        "{message}"
    );
    assert!(
        message.contains(
            "expected: a message on `hall-automations/hall_mode/state` with the payload `Off`"
        ),
        "{message}"
    );
    assert!(
        message.contains("happened: other messages on that topic, not yet checked:"),
        "{message}"
    );
    assert!(
        message.contains("hall-automations/hall_mode/state = On  [retained]   (at +"),
        "{message}"
    );
    assert!(
        message.contains("mqtt publish hall-automations/hall_mode/set = On"),
        "{message}"
    );
}

#[test]
fn a_topic_without_any_message_says_so() {
    let message = failure_of(async {
        let run = with_select().start().await;
        run.mqtt()
            .expect_published("hall-automations/nothing/state", "1");
        run.finish().await;
    });
    assert!(
        message.contains("happened: no message on that topic that was not checked"),
        "{message}"
    );
}

#[test]
fn an_event_that_is_not_retained_must_be_mentioned() {
    let message = failure_of(async {
        let run = with_select().start().await;
        announce(&run, "hall-automations/events/door", "opened").await;
        run.finish().await;
    });
    assert!(
        message.contains("the scenario ended with things nobody expected"),
        "{message}"
    );
    assert!(
        message.contains("1 MQTT message(s) (not retained) that no `expect_published` mentioned:"),
        "{message}"
    );
    assert!(
        message.contains("hall-automations/events/door = opened"),
        "{message}"
    );

    passes(async {
        let run = with_select().start().await;
        announce(&run, "hall-automations/events/door", "opened").await;
        run.mqtt()
            .expect_published("hall-automations/events/door", "opened");
        run.finish().await;
    });
}

#[test]
fn a_message_under_a_prefix_that_should_be_silent_is_named() {
    let message = failure_of(async {
        let run = with_select().start().await;
        run.mqtt()
            .expect_no_publish_under("hall-automations/hall_mode");
        run.finish().await;
    });
    assert!(
        message.contains("the program published a message (+"),
        "{message}"
    );
    assert!(
        message.contains(
            "expected: no message under `hall-automations/hall_mode` that was not checked"
        ),
        "{message}"
    );
}

#[test]
fn a_broker_that_restarts_keeps_or_forgets_retained_messages_as_chosen() {
    passes(async {
        let run = with_select().start().await;
        run.mqtt().publish(SET, "On").await;
        run.mqtt()
            .fake_broker()
            .publish(Publish::text("elsewhere/kept", "x").retain(true));
        run.mqtt().discard_published();

        run.mqtt().restart_broker(Retained::Keep).await;
        assert_eq!(run.mqtt().retained("elsewhere/kept").as_deref(), Some("x"));
        assert!(run.mqtt().retained(STATE).is_some());

        run.mqtt().restart_broker(Retained::Forget).await;
        assert_eq!(
            run.mqtt().retained("elsewhere/kept"),
            None,
            "forgotten with the broker"
        );
        // The program announces itself again, and shows what it shows.
        assert!(
            run.mqtt()
                .retained_json("homeassistant/select/hall_mode/config")
                .is_some()
        );
        assert!(run.mqtt().retained(STATE).is_some());
        assert!(
            run.timeline_text()
                .contains("the broker restarts (forgets retained messages)")
        );
        run.mqtt().discard_published();
        run.finish().await;
    });
}

/// A message another program left retained before the start is there, and one the test
/// leaves retained stays (and neither is the program's, so `finish` does not ask about it).
#[test]
fn retained_messages_of_other_programs_before_and_during_the_run() {
    passes(async {
        let scenario = with_select();
        scenario
            .fake_broker()
            .publish(Publish::text("other/status", "online").retain(true));
        let run = scenario.start().await;
        assert_eq!(
            run.mqtt().retained("other/status").as_deref(),
            Some("online")
        );
        run.mqtt().publish_retained("other/status", "offline").await;
        assert_eq!(
            run.mqtt().retained("other/status").as_deref(),
            Some("offline")
        );
        assert!(
            run.timeline_text()
                .contains("mqtt publish other/status = offline  [retained]")
        );
        run.finish().await;
    });
}

#[test]
fn home_assistant_restarts_and_the_program_publishes_its_configs_again() {
    passes(async {
        let run = with_select().start().await;
        run.mqtt().discard_published();

        run.mqtt().restart_home_assistant().await;

        let config = run
            .mqtt()
            .take_published_json("homeassistant/select/hall_mode/config");
        assert_eq!(config["options"][2], "Off");
        run.mqtt().expect_published(STATE, "Auto");
        assert!(run.timeline_text().contains("Home Assistant restarts"));
        run.finish().await;
    });
}

#[test]
fn a_config_that_was_not_published_again_is_a_failure_with_the_topic() {
    let message = failure_of(async {
        let run = with_select().start().await;
        run.mqtt().discard_published();
        run.mqtt()
            .take_published_json("homeassistant/select/hall_mode/config");
    });
    assert!(message.contains("a message was not published"), "{message}");
    assert!(
        message.contains("homeassistant/select/hall_mode/config"),
        "{message}"
    );
}
