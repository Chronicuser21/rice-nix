use std::io::{self, Write};

use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: u32 = 1;

pub struct EventWriter<W: Write> {
    inner: W,
}

impl<W: Write> EventWriter<W> {
    pub fn new(inner: W) -> Self {
        Self { inner }
    }

    pub fn emit(&mut self, event: &Event) -> io::Result<()> {
        serde_json::to_writer(&mut self.inner, event)?;
        self.inner.write_all(b"\n")?;
        self.inner.flush()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Hello { version: u32, subcommand: String },
    Step { step: Step, state: StepState },
    Success { #[serde(default, skip_serializing_if = "Option::is_none")] active: Option<String> },
    Fail {
        stage: String,
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        log_tail: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Init,
    Preflight,
    Clone,
    NixProfile,
    Symlink,
    Record,
    Launch,
    Verify,
    Replay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    Start,
    Done,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_serialize_correctly() {
        let ev = Event::Hello { version: 1, subcommand: "install".into() };
        let s = serde_json::to_string(&ev).unwrap();
        assert!(s.contains("\"type\":\"hello\""));
    }

    #[test]
    fn writer_emits_ndjson() {
        let mut buf = Vec::new();
        let mut w = EventWriter::new(&mut buf);
        w.emit(&Event::Hello { version: 1, subcommand: "list".into() }).unwrap();
        w.emit(&Event::Step { step: Step::Clone, state: StepState::Start }).unwrap();
        let out = String::from_utf8(buf).unwrap();
        assert!(out.contains('\n'));
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 2);
    }
}