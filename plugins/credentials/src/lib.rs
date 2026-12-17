//! Requests sent for other extensions with a key put on them
//! (`docs/task-workflow-design.md`, "拡張が外へ出る経路と鍵"): another
//! extension gives a request (`horizon-ext:credentials/http`), and this
//! one puts the key of its host on it and sends it. The extension that
//! asks never holds a key, and needs no leave to reach the network.
//!
//! The keys stay in the vault their person uses. Its settings say the
//! command that gives one, run with the key's name as its last argument,
//! and the key of each host:
//!
//! ```toml
//! [extension.credentials]
//! command = ["sh", "-c", 'bw get password "$1" --session "$(bw unlock --raw)"', "sh"]
//!
//! [extension.credentials.hosts]
//! "api.liquid.ai" = "liquid"
//! ```
//!
//! The command is run for each request, and what it writes is the key,
//! its last line ending left off; opening the vault, and asking its person
//! for that, is the vault's own. Its program is permitted by its person as
//! any program an extension starts, and each host as any an extension
//! sends to.
#![cfg(target_family = "wasm")]

use std::collections::BTreeMap;
use std::time::Duration;

use horizon_ui::guest::bindings::horizon::ui::{process, settings};
use horizon_ui::guest::{fetch, within};
use serde::Deserialize;

/// How long a request may take to be answered whole, once it has its key:
/// a connection that went silent is not waited on for ever. (How long the
/// vault takes is its person's.)
const ANSWERED_WITHIN: Duration = Duration::from_secs(120);

#[horizon_ui::plugin(
    name = "credentials",
    title = "Credentials",
    access(fetch = ["*"], start = true),
    provides = ["http"]
)]
mod credentials {
    use exports::horizon_ext::credentials::http::{Guest, Request, Response};

    impl Guest for HorizonPlugin {
        async fn send(request: Request) -> Result<Response, String> {
            let Request {
                method,
                url,
                headers,
                body,
            } = request;
            let (status, headers, body) = crate::send(&method, &url, headers, body).await?;
            Ok(Response {
                status,
                headers,
                body,
            })
        }
    }
}

/// The extension's settings (`[extension.credentials]`).
#[derive(Deserialize)]
struct Settings {
    /// What gives a key: its program, then its arguments, the key's name
    /// put after them.
    #[serde(default)]
    command: Vec<String>,
    /// The name of the key of each host.
    #[serde(default)]
    hosts: BTreeMap<String, String>,
}

/// The settings as they are now.
fn settings() -> Result<Settings, String> {
    let (now, _) = settings::settings();
    serde_json::from_str(&now).map_err(|error| format!("[extension.credentials]: {error}"))
}

/// `method` to `url` with `headers` and `body`, sent with the key of the
/// URL's host: the answer's status, headers and body.
async fn send(
    method: &str,
    url: &str,
    headers: Vec<(String, String)>,
    body: String,
) -> Result<(u16, Vec<(String, String)>, String), String> {
    let parsed = url::Url::parse(url).map_err(|error| format!("{url}: {error}"))?;
    if parsed.scheme() != "https" {
        return Err(format!("{url}: only https is sent"));
    }
    let host = (parsed.host_str())
        .ok_or_else(|| format!("{url}: no host"))?
        .to_ascii_lowercase();
    if (headers.iter()).any(|(name, _)| name.eq_ignore_ascii_case("authorization")) {
        return Err("a request with an Authorization of its own is not sent".to_string());
    }
    let settings = settings()?;
    let name = (settings.hosts.get(&host))
        .ok_or_else(|| format!("{host} has no key in [extension.credentials.hosts]"))?;
    let key = key(&settings.command, name).await?;
    let mut sent: Vec<(String, Vec<u8>)> = (headers.into_iter())
        .map(|(name, value)| (name, value.into_bytes()))
        .collect();
    sent.push((
        "authorization".to_string(),
        format!("Bearer {key}").into_bytes(),
    ));
    let answered = async {
        let answer = fetch::send(method, url, &sent, body.into_bytes()).await?;
        let body = fetch::read_all(answer.body).await;
        Ok::<_, String>((answer.status, answer.headers, body))
    };
    let (status, headers, body) = (within(ANSWERED_WITHIN, answered).await)
        .ok_or_else(|| format!("{url}: no answer within {} s", ANSWERED_WITHIN.as_secs()))??;
    let headers = (headers.into_iter())
        .map(|(name, value)| (name, String::from_utf8_lossy(&value).into_owned()))
        .collect();
    let body = String::from_utf8(body).map_err(|_| format!("{url}: the answer is not text"))?;
    Ok((status, headers, body))
}

/// The key `name`, as `command` gives it with the name after its
/// arguments.
async fn key(command: &[String], name: &str) -> Result<String, String> {
    if command.is_empty() {
        return Err("no command in [extension.credentials]".to_string());
    }
    let mut run = command.to_vec();
    run.push(name.to_string());
    let process = process::start("credentials".to_string(), run, false).await?;
    process.close();
    let written = fetch::read_all(process.read()).await;
    drop(process);
    let written = String::from_utf8(written)
        .map_err(|_| format!("the command gave the key {name} as no text"))?;
    let key = written.strip_suffix('\n').unwrap_or(&written);
    let key = key.strip_suffix('\r').unwrap_or(key);
    if key.is_empty() {
        return Err(format!("the command gave no key {name}"));
    }
    Ok(key.to_string())
}
