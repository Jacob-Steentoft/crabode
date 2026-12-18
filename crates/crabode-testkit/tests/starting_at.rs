//! A time zone that is not one panics where `starting_at` is called.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Mutex};

use crabode_runtime::jiff::civil::date;
use crabode_testkit::Scenario;

#[test]
fn an_unknown_time_zone_panics_at_the_call_and_names_the_zone() {
    let seen: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&seen);
    std::panic::set_hook(Box::new(move |info| {
        let place = info.location().map(|place| place.file().to_owned());
        let message = info
            .payload()
            .downcast_ref::<String>()
            .cloned()
            .unwrap_or_default();
        *sink.lock().unwrap() = Some((place.unwrap_or_default(), message));
    }));
    let caught = std::panic::catch_unwind(|| {
        let _ = Scenario::new().starting_at(date(2026, 3, 28).at(18, 0, 0, 0), "Porchland/Hall");
    });
    let _ = std::panic::take_hook();
    assert!(caught.is_err());
    let (place, message) = seen.lock().unwrap().clone().unwrap();
    assert!(place.ends_with("starting_at.rs"), "{place}");
    assert!(message.contains("Porchland/Hall"), "{message}");
}
