#![no_main]

use crabode_client::fuzzing::websocket_url;
use libfuzzer_sys::fuzz_target;

const SUPERVISOR_PROXY_PATHS: [&str; 2] = ["/core/websocket", "/homeassistant/websocket"];

fuzz_target!(|url: &str| {
    let Ok(normalised) = websocket_url(url) else {
        return;
    };
    let (scheme, rest) = normalised.split_once("://").expect("a scheme");
    assert!(scheme == "ws" || scheme == "wss");
    let path = rest.find('/').map_or("", |slash| &rest[slash..]);
    assert!(path.ends_with("/api/websocket") || SUPERVISOR_PROXY_PATHS.contains(&path));
    assert!(matches!(websocket_url(&normalised), Ok(again) if again == normalised));
});
