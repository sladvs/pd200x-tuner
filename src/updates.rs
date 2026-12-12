//! "Обновления": a one-shot GitHub release check, run on its own thread with timeouts.

use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

pub const RELEASES_URL: &str = "https://github.com/sladvs/pd200x-tuner/releases/latest";
const API_URL: &str = "https://api.github.com/repos/sladvs/pd200x-tuner/releases/latest";

pub enum Check {
    Idle,
    Running(Receiver<Result<String, String>>),
    Done(Result<String, String>),
}

/// Starts the request; the result is the latest release tag (e.g. "v0.2.0").
pub fn start(ctx: eframe::egui::Context) -> Check {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(fetch().map_err(|e| e.to_string()));
        ctx.request_repaint();
    });
    Check::Running(rx)
}

fn fetch() -> Result<String, ureq::Error> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(8)))
        .user_agent("pd200x-tuner")
        .build()
        .into();
    let body = agent.get(API_URL).header("Accept", "application/vnd.github+json").call()?.body_mut().read_to_string()?;
    let v: serde_json::Value = serde_json::from_str(&body).map_err(|e| ureq::Error::Io(e.into()))?;
    match v["tag_name"].as_str() {
        Some(t) if !t.is_empty() => Ok(t.to_string()),
        _ => Err(ureq::Error::Io(std::io::Error::other("в ответе GitHub нет tag_name"))),
    }
}
