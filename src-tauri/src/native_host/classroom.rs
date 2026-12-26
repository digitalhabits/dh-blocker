//! The Classroom host: tells the Focus extension what a class hides, and notes
//! for the app that Focus confirmed it. Website blocking never goes this way
//! (see `classroom_focus`).

use super::*;
use crate::classroom_focus::{self, ClassHiding};

/// Classroom's key for the browser that launched us. `None` for one that is
/// not supported: nothing is confirmed then, so the site stays closed there.
fn browser_key(launcher: &str) -> Option<&'static str> {
    ["chrome", "edge", "brave", "firefox"]
        .into_iter()
        .find(|key| launcher.contains(key))
}

/// The parts Focus says it hides, or `None` for any other message.
fn hiding_in(message: &str) -> Option<Vec<String>> {
    let message: Value = serde_json::from_str(message).ok()?;
    let items = message.get("hiding")?.as_array()?;
    Some(
        items
            .iter()
            .filter_map(|item| item.as_str().map(String::from))
            .collect(),
    )
}

fn send(hiding: &ClassHiding) {
    let Ok(body) = serde_json::to_vec(hiding) else {
        return;
    };
    let mut out = std::io::stdout().lock();
    let sent = out
        .write_all(&(body.len() as u32).to_le_bytes())
        .and_then(|()| out.write_all(&body))
        .and_then(|()| out.flush());
    if sent.is_err() {
        // The browser closed the pipe.
        std::process::exit(0);
    }
}

/// Entry point. Blocks until the browser closes the connection.
pub fn run_for_class() -> ! {
    let launcher = launching_browser();
    log_to_file(&format!("classroom host for {launcher}"));
    let (Some(data_path), Some(browser)) = (resolve_data_path(), browser_key(&launcher)) else {
        std::process::exit(1);
    };
    let (tx, rx) = mpsc::channel::<HostEvent>();
    spawn_stdin_reader(tx);

    let mut sent = None;
    let mut confirmed: Vec<String> = Vec::new();
    let mut written = None;
    loop {
        // Reading a parsed, mtime-keyed file, so asking every half second is
        // cheap. It also notices by itself when the class's time is up.
        let now = classroom_focus::current(&data_path).unwrap_or_default();
        if sent.as_ref() != Some(&now) {
            send(&now);
            confirmed.clear();
            sent = Some(now);
        }
        let due = written.map_or(true, |at: std::time::Instant| {
            at.elapsed() >= classroom_focus::CONFIRM_EVERY
        });
        if due && !confirmed.is_empty() {
            if let Err(error) = classroom_focus::confirm(&data_path, browser, &confirmed) {
                log_to_file(&format!("classroom confirmation: {error}"));
            }
            written = Some(std::time::Instant::now());
        }
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(HostEvent::Recv(message)) => {
                if let Some(items) = hiding_in(&message) {
                    confirmed = items;
                    written = None;
                }
            }
            Ok(HostEvent::StdinClosed) => std::process::exit(0),
            Ok(HostEvent::StdinError(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                std::process::exit(1)
            }
            Ok(HostEvent::Refresh | HostEvent::OpenSettings)
            | Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classroom_focus::HiddenPart;

    #[test]
    fn only_supported_browsers_can_confirm() {
        assert_eq!(browser_key("google chrome"), Some("chrome"));
        assert_eq!(browser_key("msedge.exe 140.0"), Some("edge"));
        assert_eq!(browser_key("microsoft edge"), Some("edge"));
        assert_eq!(browser_key("brave browser"), Some("brave"));
        assert_eq!(browser_key("firefox"), Some("firefox"));
        assert_eq!(browser_key("unknown"), None);
    }

    #[test]
    fn reads_only_a_list_of_hidden_parts() {
        assert_eq!(
            hiding_in(r#"{"hiding":["youtubeRelated",3]}"#),
            Some(vec!["youtubeRelated".to_string()])
        );
        assert_eq!(hiding_in(r#"{"hello":1}"#), None);
        assert_eq!(hiding_in("nonsense"), None);
    }

    #[test]
    fn sends_the_names_focus_reads() {
        let hiding = ClassHiding {
            parts: vec![HiddenPart {
                site: "youtube.com".into(),
                item: Some("youtubeShorts".into()),
                selector: None,
                name: "Shorts".into(),
            }],
            name: "7B".into(),
            ends_at: 5,
        };
        assert_eq!(
            serde_json::to_value(&hiding).unwrap(),
            serde_json::json!({
                "parts": [{ "site": "youtube.com", "item": "youtubeShorts", "name": "Shorts" }],
                "name": "7B",
                "endsAt": 5
            })
        );
    }
}
