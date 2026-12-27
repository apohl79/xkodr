//! Session web UI frames, sent as history deltas on each connection.
//!
//! A frame is one JSON object. Its `history` cells carry `html` only when the
//! receiving end of that connection does not already hold it. Senders decide
//! this when they write to the connection, so a frame that was replaced before
//! it was sent never leaves the receiver without HTML it was assumed to have.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Deserialize;
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebUiHistoryCell {
    pub id: String,
    /// Always set in memory; omitted on the wire when the receiver holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<Arc<str>>,
    pub row_start: u16,
    pub row_end: u16,
    pub row_total: u16,
    pub hidden: bool,
    pub timestamp_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WebUiFrame {
    /// The frame's JSON object without its `history` member.
    pub head: String,
    pub history: Vec<WebUiHistoryCell>,
}

/// History HTML that both ends of one connection hold, keyed by cell ID.
#[derive(Default)]
pub struct ConnectionHistory(HashMap<String, Arc<str>>);

impl WebUiFrame {
    /// Serializes the frame for one connection, omitting HTML its receiver holds.
    pub fn encode(&self, connection: &mut ConnectionHistory) -> String {
        let mut held = HashMap::with_capacity(self.history.len());
        let cells: Vec<_> = self
            .history
            .iter()
            .cloned()
            .map(|mut cell| {
                if let Some(html) = cell.html.take() {
                    if connection.0.get(&cell.id) != Some(&html) {
                        cell.html = Some(Arc::clone(&html));
                    }
                    held.insert(cell.id.clone(), html);
                }
                cell
            })
            .collect();
        connection.0 = held;
        let history = serde_json::to_string(&cells).unwrap_or_else(|_| "[]".to_string());
        let head = self.head.strip_prefix('{').unwrap_or("}");
        format!("{{\"history\":{history},{head}")
    }

    /// Rebuilds a received frame, restoring HTML the sender omitted.
    pub(crate) fn decode(
        mut frame: serde_json::Value,
        connection: &mut ConnectionHistory,
    ) -> Option<Self> {
        let history = frame.as_object_mut()?.remove("history")?;
        let mut history: Vec<WebUiHistoryCell> = serde_json::from_value(history).ok()?;
        let mut held = HashMap::with_capacity(history.len());
        for cell in &mut history {
            let html = match cell.html.take() {
                Some(html) => html,
                None => Arc::clone(connection.0.get(&cell.id)?),
            };
            held.insert(cell.id.clone(), Arc::clone(&html));
            cell.html = Some(html);
        }
        connection.0 = held;
        Some(Self {
            head: frame.to_string(),
            history,
        })
    }
}
