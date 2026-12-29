//! Normalize wire deltas and replacement snapshots without choosing when work should run.
use serde_json::Value;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const KEPT: usize = 128;
const MAX_TEXT: usize = 16_384;

#[derive(Clone, Debug)]
pub struct Patch {
    pub event: Option<String>,
    pub turn: u64,
    pub version: u64,
    pub text: String,
    pub complete: bool,
    pub end_ms: u64,
    pub rejected: bool,
}

struct Last {
    text: String,
    id: String,
    complete: bool,
    end_ms: u64,
    at: Instant,
}

#[derive(Default)]
pub(crate) struct Stream {
    seen: VecDeque<String>,
    retired: VecDeque<String>,
    turn: u64,
    version: u64,
    last: Option<Last>,
    overflow: bool,
}

impl Stream {
    pub fn overflowed(&self) -> bool {
        self.overflow
    }

    pub fn text(&mut self, e: &Value, now: Instant) -> Option<Patch> {
        let event = e["event_id"].as_str().map(str::to_string);
        let reject = |turn, version| Patch { event: event.clone(), turn, version, text: String::new(), complete: false, end_ms: 0, rejected: true };
        if let Some(id) = event.as_ref().filter(|id| !id.is_empty()) {
            if id.len() > 256 {
                return Some(reject(self.turn, self.version));
            }
            if self.seen.contains(id) {
                return None;
            }
            self.seen.push_back(id.clone());
            if self.seen.len() > KEPT {
                self.seen.pop_front();
            }
        }
        let kind = e["type"].as_str().unwrap_or("");
        let complete = matches!(kind, "session.input_transcript.done" | "session.input_transcript.completed");
        let snapshot = complete || kind == "session.input_transcript.updated";
        let value = if snapshot { e["transcript"].as_str().or(e["text"].as_str()) } else { e["delta"].as_str() }.unwrap_or("");
        if value.is_empty() && !complete {
            return Some(reject(self.turn, self.version));
        }
        let id = e["utterance_id"].as_str().or(e["item_id"].as_str()).unwrap_or("");
        let end = e["end_ms"].as_u64().unwrap_or(0);
        if id.len() > 256 || self.last.as_ref().is_some_and(|last| end > 0 && last.end_ms > end) || !id.is_empty() && self.retired.iter().any(|old| old == id) {
            return Some(reject(self.turn, self.version));
        }
        let new_turn = self.last.as_ref().is_none_or(|last| {
            !id.is_empty() && id != last.id
                || last.complete && !snapshot
                || id.is_empty() && !snapshot && now.saturating_duration_since(last.at) > Duration::from_millis(900)
        });
        if new_turn {
            if let Some(last) = &self.last
                && !last.id.is_empty()
                && last.id != id
            {
                self.retired.push_back(last.id.clone());
                if self.retired.len() > KEPT {
                    self.retired.pop_front();
                }
            }
            self.turn += 1;
            self.overflow = false;
        }
        if self.overflow {
            return Some(reject(self.turn, self.version));
        }
        let previous = if new_turn { "" } else { self.last.as_ref().map_or("", |last| last.text.as_str()) };
        let text = if snapshot && !value.is_empty() { value.into() } else { previous.to_string() + value };
        if text.len() > MAX_TEXT {
            self.overflow = true;
            return Some(reject(self.turn, self.version));
        }
        if text.is_empty() {
            return Some(reject(self.turn, self.version));
        }
        if new_turn || text != previous {
            self.version += 1;
        }
        let end_ms = if end == 0 && !new_turn { self.last.as_ref().map_or(0, |last| last.end_ms) } else { end };
        let id = if id.is_empty() && !new_turn { self.last.as_ref().map_or_else(String::new, |last| last.id.clone()) } else { id.into() };
        self.last = Some(Last { text: text.clone(), id, complete, end_ms, at: now });
        Some(Patch { event, turn: self.turn, version: self.version, text, complete, end_ms, rejected: false })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn snapshots_reuse_a_version_but_keep_every_new_source_alias() {
        let mut s = Stream::default();
        let now = Instant::now();
        let first = s.text(&json!({"type":"session.input_transcript.delta","event_id":"a","delta":"检查日历","end_ms":100}), now).unwrap();
        let same = s.text(&json!({"type":"session.input_transcript.updated","event_id":"b","text":"检查日历","end_ms":100}), now).unwrap();
        let end = s.text(&json!({"type":"session.input_transcript.completed","event_id":"c","transcript":"检查日历","end_ms":100}), now).unwrap();
        assert_eq!((first.version, same.version, end.version), (1, 1, 1));
        assert_eq!(same.event.as_deref(), Some("b"));
        assert!(end.complete);
        let next = s.text(&json!({"type":"session.input_transcript.delta","event_id":"d","delta":"查看天气","end_ms":200}), now).unwrap();
        assert_eq!((next.turn, next.text.as_str()), (first.turn + 1, "查看天气"));
    }

    #[test]
    fn append_and_rewrite_are_cumulative_without_replaying_snapshots() {
        let mut s = Stream::default();
        let now = Instant::now();
        let a = json!({"type":"session.input_transcript.delta","event_id":"a","delta":"查看日历","end_ms":100});
        assert_eq!(s.text(&a, now).unwrap().text, "查看日历");
        assert!(s.text(&a, now).is_none());
        let b = s.text(&json!({"type":"session.input_transcript.updated","event_id":"b","text":"查看日历，查询明天","end_ms":200}), now).unwrap();
        assert_eq!(b.text, "查看日历，查询明天");
        let c = s.text(&json!({"type":"session.input_transcript.updated","event_id":"c","text":"查看天气","end_ms":300}), now).unwrap();
        assert_eq!((b.version, c.version), (2, 3));
        assert_eq!(c.text, "查看天气");
        assert!(s.text(&json!({"type":"session.input_transcript.updated","event_id":"stale","text":"旧文字","end_ms":50}), now).unwrap().rejected);
    }

    #[test]
    fn histories_and_text_are_bounded_and_old_turns_cannot_reopen() {
        let mut s = Stream::default();
        let now = Instant::now();
        s.text(&json!({"type":"session.input_transcript.delta","event_id":"a","utterance_id":"one","delta":"检查日历"}), now).unwrap();
        s.text(&json!({"type":"session.input_transcript.delta","event_id":"b","utterance_id":"two","delta":"查看天气"}), now).unwrap();
        assert!(s.text(&json!({"type":"session.input_transcript.updated","event_id":"old","utterance_id":"one","text":"旧文字"}), now).unwrap().rejected);
        for i in 0..KEPT + 20 {
            s.text(&json!({"type":"session.input_transcript.updated","event_id":format!("id-{i}"),"utterance_id":"two","text":"查看天气"}), now).unwrap();
        }
        assert!(s.seen.len() <= KEPT && s.retired.len() <= KEPT);
        assert!(
            s.text(&json!({"type":"session.input_transcript.updated","event_id":"large","utterance_id":"two","text":"x".repeat(MAX_TEXT+1)}), now)
                .unwrap()
                .rejected
        );
        assert!(s.last.as_ref().unwrap().text.len() <= MAX_TEXT);
    }
}
