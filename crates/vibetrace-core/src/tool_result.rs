//! A tool result's `content` as Timeline text, shared by the source
//! adapters (spec #54).

use serde_json::Value;

/// Text of a tool result's raw `content`: a plain string is taken as is; a
/// list gives each `text` block's text and a `[<type>]` placeholder for
/// any other block (`[?]` when it has no `type`), joined with a newline,
/// so no binary data is ever kept; absent or any other shape gives an
/// empty string. Takes the raw `Value` so a reshaped `content` never
/// fails the line it sits on (CLAUDE.md: parsing stays tolerant).
pub(crate) fn tool_result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks.iter().map(block_text).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

fn block_text(block: &Value) -> String {
    match block.get("type").and_then(Value::as_str) {
        Some("text") => block
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        Some(block_type) => format!("[{block_type}]"),
        None => "[?]".to_string(),
    }
}
