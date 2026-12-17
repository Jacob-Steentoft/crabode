#![no_main]

use crabode_client::fuzzing::websocket_url;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|url: &str| {
    let Ok(normalised) = websocket_url(url) else {
        return;
    };
    assert!(normalised.starts_with("ws://") || normalised.starts_with("wss://"));
    assert!(normalised.ends_with("/api/websocket"));
    assert!(matches!(websocket_url(&normalised), Ok(again) if again == normalised));
});
