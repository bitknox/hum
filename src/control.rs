//! `hum next`, `hum pause`, `hum status` and the rest: one line to a running hum over its
//! commands endpoint (`platform::control_path`), and one line back, the playing state as JSON.

use crate::app::AppMsg;
use crate::platform::{ControlListener, ipc_connect};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc::UnboundedSender;

/// What a running hum takes, as the words typed after `hum`.
pub const COMMANDS: &[&str] = &["play", "pause", "toggle", "next", "prev", "status"];

/// Answers commands until hum quits. Each becomes an `AppMsg::Control` for the app to carry out.
pub fn serve(mut l: ControlListener, tx: UnboundedSender<AppMsg>) {
    tokio::spawn(async move {
        while let Ok((r, mut w)) = l.accept().await {
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut line = String::new();
                // One short line; anything longer isn't a command.
                let mut r = BufReader::new(tokio::io::AsyncReadExt::take(r, 64));
                if r.read_line(&mut line).await.is_err() {
                    return;
                }
                let (reply, answer) = tokio::sync::oneshot::channel();
                if tx.send(AppMsg::Control(line.trim().to_string(), reply)).is_err() {
                    return;
                }
                if let Ok(a) = answer.await {
                    let _ = w.write_all(format!("{a}\n").as_bytes()).await;
                    let _ = w.flush().await;
                }
            });
        }
    });
}

/// Sends a command to the running hum and returns what it says is playing.
pub async fn send(cmd: &str) -> Result<Value> {
    let path = crate::platform::control_path();
    let (r, mut w) = ipc_connect(&path).await.ok().context("the player isn't running")?;
    w.write_all(format!("{cmd}\n").as_bytes()).await?;
    w.flush().await?;
    let mut line = String::new();
    let mut r = BufReader::new(r);
    let read = r.read_line(&mut line);
    tokio::time::timeout(std::time::Duration::from_secs(5), read).await.context("the player didn't answer")??;
    let v: Value = serde_json::from_str(&line).context("the player answered in a way this hum doesn't read")?;
    if let Some(e) = v.get("error").and_then(Value::as_str) {
        bail!("{e}");
    }
    Ok(v)
}

/// The state for people: "Playing Glory Box by Portishead, 1:02 of 5:08".
pub fn describe(v: &Value) -> String {
    let state = v["state"].as_str().unwrap_or("stopped");
    let Some(title) = v["title"].as_str().filter(|_| state != "stopped") else {
        return "Nothing is playing".into();
    };
    let verb = match state {
        "playing" => "Playing",
        "paused" => "Paused on",
        _ => "Loading",
    };
    let mut s = format!("{verb} {title}");
    if let Some(a) = v["artist"].as_str().filter(|a| !a.is_empty()) {
        s.push_str(&format!(" by {a}"));
    }
    if let (Some(p), Some(d)) = (v["position_ms"].as_u64(), v["duration_ms"].as_u64()) {
        let (p, d) = (crate::model::fmt_duration(p), crate::model::fmt_duration(d));
        s.push_str(&format!(", {p} of {d}"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_state_reads_as_a_sentence() {
        let v = json!({ "state": "playing", "title": "Glory Box", "artist": "Portishead",
            "position_ms": 62_000, "duration_ms": 308_000 });
        assert_eq!(describe(&v), "Playing Glory Box by Portishead, 1:02 of 5:08");
        assert_eq!(describe(&json!({ "state": "stopped" })), "Nothing is playing");
    }
}
