//! A failure of a kit verb is reported at the line of the test that called it, not at a line
//! inside the kit. One test in a binary of its own, because it installs a panic hook.

mod common;

use std::sync::{Arc, Mutex};

use crabode_testkit::Scenario;
use serde_json::json;

use common::*;

#[test]
fn failures_point_at_the_line_of_the_test() {
    let places: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = Arc::clone(&places);
    std::panic::set_hook(Box::new(move |info| {
        if let Some(place) = info.location() {
            seen.lock()
                .unwrap()
                .push(format!("{}:{}", place.file(), place.line()));
        }
    }));

    let trigger_line = line!() + 3;
    failure_of(async {
        let run = Scenario::new().start().await;
        run.fire_trigger_at_all(json!({})).await;
        run.finish().await;
    });
    let warning_line = line!() + 4;
    failure_of(async {
        let run = Scenario::new().start().await;
        tracing_warning();
        run.expect_no_warnings();
        run.finish().await;
    });
    let service_line = line!() + 3;
    failure_of(async {
        let run = Scenario::new().start().await;
        run.refuse_next_service("turn_on");
        run.finish().await;
    });
    let _ = std::panic::take_hook();

    let places = places.lock().unwrap().clone();
    for line in [trigger_line, warning_line, service_line] {
        assert!(
            places
                .iter()
                .any(|place| place.ends_with(&format!("locations.rs:{line}"))),
            "no panic at locations.rs:{line}; panics were at {places:?}"
        );
    }
}

fn tracing_warning() {
    tracing::warn!("the lamp is slow");
}
