//! Makes a long-lived access token from a short-lived one: reads the short-lived token on stdin,
//! connects to the Home Assistant at the URL given as the argument and prints the new token.
//! `scripts/throwaway.sh` uses it after onboarding a throwaway Home Assistant.
//!
//! ```text
//! printf '%s' "$ACCESS_TOKEN" | cargo run -q -p crabode-client --example long_lived_token -- http://127.0.0.1:28123
//! ```
#![allow(clippy::print_stdout)]

use std::io::Read;

use crabode_client::Client;
use serde_json::json;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let url = std::env::args()
        .nth(1)
        .ok_or("usage: long_lived_token <Home Assistant URL>, the short-lived token on stdin")?;
    let mut token = String::new();
    std::io::stdin().read_to_string(&mut token)?;
    let client = Client::connect(&url, token.trim()).await?;
    let made = client
        .call(
            "auth/long_lived_access_token",
            json!({"client_name": "crabode tests", "lifespan": 30}),
        )
        .await?;
    client.close();
    let made = made.as_str().ok_or("the answer is not a token")?;
    println!("{made}");
    Ok(())
}
