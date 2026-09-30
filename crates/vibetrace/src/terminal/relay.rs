//! The WebSocket end of a Terminal (spec #72): what one view sends and
//! receives. Server to client, binary messages are terminal output (the
//! replay first, then live output) and a text message
//! `{"type": "exit", "exit_code": <number> | null}` says the Source is
//! gone. Client to server, binary messages are input bytes for the PTY and
//! a text message `{"type": "resize", "cols": <number>, "rows": <number>}`
//! resizes it; any other text message is ignored.

use axum::extract::ws::{Message, WebSocket};
use serde::Deserialize;
use tokio::sync::watch;

use super::{Terminals, View, ViewEvent};

/// A control message a view may send.
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Control {
    Resize { cols: u16, rows: u16 },
}

/// The size a `resize` message asks for; `None` for anything that is not
/// a well-formed `resize` with a non-zero size (unknown or malformed
/// control messages are ignored).
fn parse_resize(text: &str) -> Option<(u16, u16)> {
    match serde_json::from_str(text).ok()? {
        Control::Resize { cols, rows } if cols > 0 && rows > 0 => Some((cols, rows)),
        Control::Resize { .. } => None,
    }
}

/// Serves one view until it closes, the Terminal is gone or `serve` shuts
/// down.
pub(crate) async fn serve_view(
    mut socket: WebSocket,
    terminals: Terminals,
    terminal_id: String,
    mut view: View,
    mut shutdown: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            event = view.recv() => {
                let message = match event {
                    Some(ViewEvent::Output(bytes)) => Message::Binary(bytes.into()),
                    Some(ViewEvent::Exit(exit_code)) => Message::Text(
                        serde_json::json!({ "type": "exit", "exit_code": exit_code })
                            .to_string()
                            .into(),
                    ),
                    None => break,
                };
                if socket.send(message).await.is_err() {
                    break;
                }
            }
            message = socket.recv() => match message {
                Some(Ok(Message::Binary(bytes))) => terminals.input(&terminal_id, bytes.to_vec()),
                Some(Ok(Message::Text(text))) => {
                    if let Some((cols, rows)) = parse_resize(text.as_str()) {
                        terminals.resize(&terminal_id, cols, rows);
                    }
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
            },
            _ = shutdown.changed() => break,
        }
    }
    let _ = socket.send(Message::Close(None)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_well_formed_resize_gives_its_size() {
        assert_eq!(
            parse_resize(r#"{"type":"resize","cols":100,"rows":30}"#),
            Some((100, 30))
        );
    }

    #[test]
    fn anything_else_is_ignored() {
        for text in [
            "",
            "not json",
            r#"{"type":"unknown"}"#,
            r#"{"type":"resize"}"#,
            r#"{"type":"resize","cols":"wide","rows":30}"#,
            r#"{"type":"resize","cols":-1,"rows":30}"#,
            r#"{"type":"resize","cols":70000,"rows":30}"#,
            r#"{"type":"resize","cols":0,"rows":30}"#,
            r#"{"type":"resize","cols":100,"rows":0}"#,
            r#"{"cols":100,"rows":30}"#,
        ] {
            assert_eq!(parse_resize(text), None, "{text:?}");
        }
    }
}
