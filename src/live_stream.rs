//! Bounded, versioned Live input. Wire events are data; only a matching decision may release work.
use crate::voice_intent::{Decision as Route, Intent};
use serde_json::Value;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const HISTORY: usize = 128;
pub const MAX_TEXT: usize = 16_384;

#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    pub revision: u64,
    pub turn: u64,
    pub text: String,
    pub complete: bool,
    pub end_ms: u64,
}

#[derive(Clone, Debug)]
pub struct Decision {
    pub text: Text,
    pub addressed: f64,
    pub actionable: f64,
    pub think: bool,
    pub route: Option<Route>,
    pub app: Option<(String, f64)>,
}

#[derive(Default)]
pub struct Stream {
    revision: u64,
    turn: u64,
    last: Option<(Text, Instant, String)>,
    seen: VecDeque<String>,
    history: VecDeque<(String, Text)>,
    overflow: bool,
}

impl Stream {
    pub fn overflowed(&self) -> bool { self.overflow }
    fn unique(&mut self, e: &Value) -> bool {
        let Some(id) = e["event_id"].as_str().filter(|s| !s.is_empty()) else { return true };
        if id.len() > 256 { return false }
        if self.seen.iter().any(|s| s == id) { return false }
        self.seen.push_back(id.into());
        if self.seen.len() > HISTORY { self.seen.pop_front(); }
        true
    }

    /// Supports native deltas and explicit complete/replacement snapshots from adapters.
    pub fn text(&mut self, e: &Value, now: Instant) -> Option<Text> {
        if !self.unique(e) { return None }
        let complete = matches!(e["type"].as_str(), Some("session.input_transcript.done" | "session.input_transcript.completed"));
        let replacing = complete || e["type"] == "session.input_transcript.updated";
        let value = if replacing { e["transcript"].as_str().or(e["text"].as_str()) } else { e["delta"].as_str() };
        let value = value.unwrap_or("");
        if value.is_empty() && !complete { return None }
        let id = e["utterance_id"].as_str().or(e["item_id"].as_str()).unwrap_or("");
        if id.len() > 256 { return None }
        let end = e["end_ms"].as_u64().unwrap_or(0);
        if self.last.as_ref().is_some_and(|(last, _, _)| end > 0 && last.end_ms > end) { return None }
        let new_turn = self.last.as_ref().is_none_or(|(last, at, previous)|
            !id.is_empty() && id != previous || last.complete && !replacing
                || id.is_empty() && !replacing && now.saturating_duration_since(*at) > Duration::from_millis(900));
        if new_turn { self.turn += 1; self.overflow = false; }
        let mut text = if new_turn { String::new() } else { self.last.as_ref().map_or_else(String::new, |(s, _, _)| s.text.clone()) };
        if replacing && !value.is_empty() { text = value.into(); } else { text += value; }
        if text.len() > MAX_TEXT { self.overflow = true; return None }
        if self.last.as_ref().is_some_and(|(old, _, _)| old.turn == self.turn && old.text == text && old.complete == complete) { return None }
        self.revision += 1;
        let end_ms = if end == 0 { self.last.as_ref().map_or(0, |(t, _, _)| t.end_ms) } else { end };
        let text = Text { revision: self.revision, turn: self.turn, text, complete, end_ms };
        let event_id = e["event_id"].as_str().unwrap_or("").to_string();
        self.history.push_back((event_id, text.clone()));
        if self.history.len() > HISTORY { self.history.pop_front(); }
        self.last = Some((text.clone(), now, id.into()));
        Some(text)
    }

    pub fn decision(&mut self, e: &Value) -> Option<Decision> {
        if self.overflow { return None }
        if !self.unique(e) { return None }
        // Some adapters attach the triggering event. An unknown reference must never bind to newer speech.
        let source = e["source_event_id"].as_str().or(e["event"]["source_event_id"].as_str());
        let text = match source {
            Some(id) => self.history.iter().find(|(key, _)| key == id)?.1.clone(),
            None => self.last.as_ref()?.0.clone(),
        };
        let answers = e["event"]["decision"]["answers"].as_array()?;
        let answer = |name: &str| answers.iter().find(|a| a["name"] == name);
        let probability = |name: &str| {
            let p = answer(name)?["probability"].as_f64()?;
            (p.is_finite() && (0.0..=1.0).contains(&p)).then_some(p)
        };
        let route = answer("route").and_then(|a| {
            let choice = a["choice"].as_str()?;
            let intent = match choice {
                "ignore" => Intent::Ignore, "update" => Intent::Update, "temporary" => Intent::Temporary,
                "resume" => Intent::Resume, "stop" => Intent::Stop,
                "wait" => return Some(Route { intent: Intent::Update, confidence: 0.0 }), _ => return None,
            };
            let confidence = a["probabilities"].as_array()?.iter().find(|p| p["value"] == choice)?["probability"].as_f64()?;
            (confidence.is_finite() && (0.0..=1.0).contains(&confidence)).then_some(Route { intent, confidence })
        });
        if answer("route").is_some() && route.is_none() { return None }
        let app = answer("open_app").and_then(|a| {
            let name = a["choice"].as_str().filter(|n| *n != "none" && !n.is_empty())?;
            let p = a["probabilities"].as_array()?.iter().find(|p| p["value"] == name)?["probability"].as_f64()?;
            (p.is_finite() && (0.0..=1.0).contains(&p)).then(|| (name.into(), p))
        });
        Some(Decision { text, addressed: probability("addressed")?, actionable: probability("actionable")?,
            think: answer("how").is_some_and(|a| a["choice"] == "think"), route, app })
    }
}

/// A correction is urgent even before the remaining words have acquired a meaning.
pub fn correction(text: &str) -> bool {
    let lower = text.to_lowercase();
    ["不对", "等等", "等一下", "等下", "先别", "先停", "停一下", "改成", "改为", "不是", "不要", "取消", "wait,", "actually", "i meant", "instead", "change it to"].iter().any(|p| lower.contains(p))
}

pub fn explicit_temporary(text: &str) -> bool {
    let lower = text.to_lowercase();
    ["先帮我", "先去", "先打开", "插个", "插一", "临时", "等会继续", "一会继续", "before that", "first open", "do this first"].iter().any(|p| lower.contains(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn delta(id: &str, words: &str, end: u64) -> Value {
        json!({"type":"session.input_transcript.delta","event_id":id,"delta":words,"end_ms":end})
    }
    fn answer(source: &str) -> Value {
        json!({"type":"decision.event","source_event_id":source,"event":{"decision":{"answers":[
            {"name":"addressed","probability":0.99},{"name":"actionable","probability":0.99},
            {"name":"route","choice":"update","probabilities":[{"value":"update","probability":0.99}]}]}}})
    }

    #[test]
    fn repeated_ids_and_out_of_order_audio_cannot_duplicate_or_rewrite_words() {
        let mut s = Stream::default(); let now = Instant::now();
        let a = delta("a", "打开", 100);
        assert_eq!(s.text(&a, now).unwrap().text, "打开");
        assert!(s.text(&a, now).is_none());
        assert!(s.text(&delta("old", "不要", 50), now).is_none());
        assert_eq!(s.text(&delta("b", "QQ", 200), now).unwrap().text, "打开QQ");
        let d = s.decision(&answer("a")).unwrap();
        assert_eq!((d.text.revision, d.text.text.as_str()), (1, "打开"));
        assert!(s.decision(&answer("missing")).is_none());
    }

    #[test]
    fn a_complete_snapshot_closes_one_turn_and_the_next_turn_does_not_replay_it() {
        let mut s = Stream::default(); let now = Instant::now();
        s.text(&delta("a", "打开QQ", 100), now).unwrap();
        let done = json!({"type":"session.input_transcript.done","event_id":"done","transcript":"打开QQ","end_ms":100});
        let t = s.text(&done, now).unwrap();
        assert!(t.complete);
        assert_eq!(t.text, "打开QQ");
        let next = s.text(&delta("b", "找到张三", 200), now).unwrap();
        assert_eq!((next.turn, next.text.as_str()), (t.turn + 1, "找到张三"));
    }

    #[test]
    fn replacement_snapshots_and_buffer_limits_are_explicit() {
        let mut s = Stream::default(); let now = Instant::now();
        s.text(&delta("a", "打开QQ", 100), now).unwrap();
        let replacement = json!({"type":"session.input_transcript.updated","event_id":"b","text":"打开微信","end_ms":200});
        assert_eq!(s.text(&replacement, now).unwrap().text, "打开微信");
        assert!(s.text(&delta("large", &"x".repeat(MAX_TEXT + 1), 300), now).is_none());
        assert_eq!(s.last.as_ref().unwrap().0.text, "打开微信");
        assert!(s.overflowed() && s.decision(&answer("b")).is_none());
        for i in 0..HISTORY + 100 {
            let e = json!({"type":"session.input_transcript.updated","event_id":format!("event-{i}"),"text":format!("text-{i}"),"end_ms":300+i});
            s.text(&e, now).unwrap();
        }
        assert!(s.seen.len() <= HISTORY && s.history.len() <= HISTORY);
    }

    #[test]
    fn explicit_wait_and_invalid_probabilities_never_become_a_positive_route() {
        let mut s = Stream::default(); s.text(&delta("a", "帮我打开", 100), Instant::now()).unwrap();
        let mut e = answer("a");
        e["event"]["decision"]["answers"][2] = json!({"name":"route","choice":"wait","probabilities":[{"value":"wait","probability":0.99}]});
        assert_eq!(s.decision(&e).unwrap().route.unwrap().accepted(), None);
        e["event"]["decision"]["answers"][0]["probability"] = json!(2);
        assert!(s.decision(&e).is_none());
        e["event"]["decision"]["answers"][0]["probability"] = json!(0.99);
        e["event"]["decision"]["answers"][2]["choice"] = json!("unknown");
        assert!(s.decision(&e).is_none());
    }
}
