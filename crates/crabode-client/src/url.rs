//! Turns the URL a user has for Home Assistant into the WebSocket API URL.

use crate::ConnectError;

/// The path of the WebSocket API on a Home Assistant server.
const API_PATH: &str = "/api/websocket";

/// The paths of the Supervisor's WebSocket proxy that are not `…/api/websocket`
/// (`supervisor/api/__init__.py`, which also serves `/core/api/websocket` and
/// `/homeassistant/api/websocket`).
const PROXY_PATHS: [&str; 2] = ["/core/websocket", "/homeassistant/websocket"];

/// The URL of the WebSocket API for a program that runs as a Home Assistant app (add-on).
///
/// It goes through the Supervisor's proxy. The token is the one in the environment variable
/// `SUPERVISOR_TOKEN`; see [`Client::connect_to_supervisor`](crate::Client::connect_to_supervisor).
pub const SUPERVISOR_URL: &str = "ws://supervisor/core/websocket";

/// The environment variable that holds the token of an app (add-on) for the Supervisor's proxy.
pub const SUPERVISOR_TOKEN_VARIABLE: &str = "SUPERVISOR_TOKEN";

/// Normalises `http://host:8123`, `https://…`, `ws://…/api/websocket`, `wss://…` or a URL of the
/// Supervisor's proxy to the `ws://` or `wss://` URL of the WebSocket API.
pub fn websocket_url(url: &str) -> Result<String, ConnectError> {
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
    let api_path = if path.ends_with(API_PATH) || PROXY_PATHS.contains(&path) {
        ""
    } else if path.ends_with("/api") {
        "/websocket"
    } else {
        API_PATH
    };
    Ok(format!("{scheme}://{authority}{path}{api_path}"))
}

/// The token of an app from its environment: `lookup` reads a variable.
pub(crate) fn supervisor_token(
    lookup: impl FnOnce(&str) -> Option<String>,
) -> Result<String, ConnectError> {
    lookup(SUPERVISOR_TOKEN_VARIABLE)
        .map(|token| token.trim().to_owned())
        .filter(|token| !token.is_empty())
        .ok_or(ConnectError::NoSupervisorToken)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(cases: &[(&str, &str)]) {
        for (given, expected) in cases {
            assert_eq!(websocket_url(given).unwrap(), *expected, "{given}");
        }
    }

    #[test]
    fn http_urls_become_websocket_urls() {
        check(&[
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
            (
                "http://homeassistant.local:8123/api",
                "ws://homeassistant.local:8123/api/websocket",
            ),
            (
                "https://proxy.example.org/ha/api/",
                "wss://proxy.example.org/ha/api/websocket",
            ),
        ]);
    }

    #[test]
    fn websocket_urls_are_kept() {
        check(&[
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
            (
                "ws://127.0.0.1:8123/api/websocket/",
                "ws://127.0.0.1:8123/api/websocket",
            ),
        ]);
    }

    #[test]
    fn every_form_of_the_supervisor_proxy_reaches_a_path_it_serves() {
        let served = [
            "ws://supervisor/core/websocket",
            "ws://supervisor/core/api/websocket",
            "ws://supervisor/homeassistant/websocket",
            "ws://supervisor/homeassistant/api/websocket",
        ];
        for given in [
            "ws://supervisor/core/websocket",
            "ws://supervisor/core/websocket/",
            "http://supervisor/core/websocket",
            "ws://supervisor/core/api/websocket",
            "http://supervisor/core",
            "http://supervisor/core/",
            "http://supervisor/core/api",
            "http://supervisor/core/api/",
            "ws://supervisor/homeassistant/websocket",
            "http://supervisor/homeassistant",
            "http://supervisor/homeassistant/api/",
            SUPERVISOR_URL,
        ] {
            let url = websocket_url(given).unwrap();
            assert!(served.contains(&url.as_str()), "{given} became {url}");
        }
        assert_eq!(
            websocket_url(SUPERVISOR_URL).unwrap(),
            "ws://supervisor/core/websocket"
        );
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

    #[test]
    fn the_supervisor_token_comes_from_its_variable() {
        let token = supervisor_token(|name| {
            assert_eq!(name, "SUPERVISOR_TOKEN");
            Some(" made-up-token\n".to_owned())
        });
        assert_eq!(token.unwrap(), "made-up-token");
        for missing in [None, Some(String::new()), Some("  ".to_owned())] {
            assert!(matches!(
                supervisor_token(|_| missing.clone()),
                Err(ConnectError::NoSupervisorToken)
            ));
        }
    }
}
