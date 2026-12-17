//! Turns the URL a user has for Home Assistant into the WebSocket API URL.

use crate::ConnectError;

/// The path of the WebSocket API on a Home Assistant server.
const API_PATH: &str = "/api/websocket";

/// Normalises `http://host:8123`, `https://…`, `ws://…/api/websocket` or `wss://…` to the
/// `ws://` or `wss://` URL of the WebSocket API.
pub(crate) fn websocket_url(url: &str) -> Result<String, ConnectError> {
    let invalid = |reason| ConnectError::InvalidUrl {
        url: url.to_owned(),
        reason,
    };

    let (scheme, rest) = url
        .trim()
        .split_once("://")
        .ok_or_else(|| invalid("it must start with http://, https://, ws:// or wss://"))?;
    let scheme = match scheme.to_ascii_lowercase().as_str() {
        "http" | "ws" => "ws",
        "https" | "wss" => "wss",
        _ => return Err(invalid("the scheme must be http, https, ws or wss")),
    };
    if rest.contains(['?', '#']) {
        return Err(invalid("a query or fragment is not supported"));
    }

    let (authority, path) = match rest.find('/') {
        Some(slash) => rest.split_at(slash),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return Err(invalid("the host is missing"));
    }

    let path = path.trim_end_matches('/');
    let api_path = if path.ends_with(API_PATH) {
        ""
    } else {
        API_PATH
    };
    Ok(format!("{scheme}://{authority}{path}{api_path}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_urls_become_websocket_urls() {
        for (given, expected) in [
            (
                "http://homeassistant.local:8123",
                "ws://homeassistant.local:8123/api/websocket",
            ),
            (
                "http://homeassistant.local:8123/",
                "ws://homeassistant.local:8123/api/websocket",
            ),
            (
                "https://ha.example.org",
                "wss://ha.example.org/api/websocket",
            ),
            ("HTTP://127.0.0.1:8123", "ws://127.0.0.1:8123/api/websocket"),
            ("http://[::1]:8123", "ws://[::1]:8123/api/websocket"),
            (
                "http://proxy.example.org/ha/",
                "ws://proxy.example.org/ha/api/websocket",
            ),
        ] {
            assert_eq!(websocket_url(given).unwrap(), expected, "{given}");
        }
    }

    #[test]
    fn websocket_urls_are_kept() {
        for (given, expected) in [
            (
                "ws://127.0.0.1:8123/api/websocket",
                "ws://127.0.0.1:8123/api/websocket",
            ),
            (
                "wss://ha.example.org/api/websocket",
                "wss://ha.example.org/api/websocket",
            ),
            ("ws://127.0.0.1:8123", "ws://127.0.0.1:8123/api/websocket"),
            (
                "http://127.0.0.1:8123/api/websocket",
                "ws://127.0.0.1:8123/api/websocket",
            ),
        ] {
            assert_eq!(websocket_url(given).unwrap(), expected, "{given}");
        }
    }

    #[test]
    fn other_urls_are_rejected() {
        for given in [
            "",
            "homeassistant.local:8123",
            "ftp://homeassistant.local",
            "http://",
            "http:///api/websocket",
            "http://homeassistant.local:8123/?x=1",
        ] {
            assert!(
                matches!(websocket_url(given), Err(ConnectError::InvalidUrl { .. })),
                "{given}"
            );
        }
    }
}
