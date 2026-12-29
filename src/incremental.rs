//! Progressive Live scheduling: one task per request, versioned plans, and client-owned task returns.
use super::*;
use crate::live_stream::{self, Decision, Text};
use crate::voice_intent::{self, Intent};

const SETTLE: Duration = Duration::from_millis(100);
const COMMIT_INTERVAL: Duration = Duration::from_millis(350);

#[derive(Default)]
pub(super) struct State {
    pub(super) active: bool,
    pub(super) version: u64,
    latest: Option<Text>,
    decision: Option<Decision>,
    changed: Option<Instant>,
    binding: Option<Binding>,
    blocked: bool,
    correcting: bool,
    dismissed: u64,
    dismissed_turn: u64,
    pub(super) first_action_ms: Option<u64>,
    began: Option<Instant>,
    deferred: bool,
    last_commit: Option<Instant>,
    pending_app: Option<(u64, String, f64, f64)>,
}

struct Binding {
    turn: u64,
    task: u64,
    start: usize,
    text: String,
    source: String,
}

impl Agent {
    pub(super) fn live_blocked(&self) -> bool { self.incremental.active && self.incremental.blocked }

    pub(super) fn live_status(&self) -> Option<&'static str> {
        if !self.incremental.active || self.session.is_none() { return None }
        Some(if self.incremental.correcting { "correcting" } else if self.live_blocked() { "waiting" }
            else if self.task.engaged && self.task.finished.is_none() { "working" } else { "listening" })
    }

    pub(super) fn cancel_live_input(&mut self) {
        self.incremental.dismissed = self.incremental.latest.as_ref().map_or(0, |t| t.revision);
        self.incremental.dismissed_turn = self.incremental.latest.as_ref().map_or(0, |t| t.turn);
        self.incremental.decision = None;
        self.incremental.blocked = false;
        self.incremental.correcting = false;
        self.incremental.binding = None;
        self.incremental.deferred = false;
        self.incremental.pending_app = None;
    }

    pub(super) fn live_connection(&mut self, connected: bool) {
        if !self.incremental.active { return }
        if connected {
            // Wire revision numbers restart on reconnect. Preserve the pause until new speech is understood.
            self.incremental.latest = None;
            self.incremental.decision = None;
            self.incremental.binding = None;
            self.incremental.changed = None;
            self.incremental.dismissed = 0;
            self.incremental.dismissed_turn = 0;
            self.incremental.deferred = false;
        } else {
            self.invalidate_live_plan(true);
            self.incremental.blocked = true;
            self.incremental.decision = None;
        }
    }

    /// Ordinary new words retire queued plans but allow a running, already requested step to finish.
    fn invalidate_live_plan(&mut self, correction: bool) {
        self.incremental.version += 1;
        self.incremental.pending_app = None;
        self.next.set(None, false);
        if correction {
            self.interrupt();
        } else {
            self.drop_flights(|_| true);
            if let Some(mut a) = self.acting.take() {
                if !a.queue.is_empty() { self.leave_out(a.flight, std::mem::take(&mut a.queue), true); }
                a.closed = true;
                if a.running.is_some() { self.acting = Some(a); }
            }
            self.look = None;
            self.held = None;
            self.put_off = None;
            if let Some(id) = self.marking.take().and_then(|m| m.open) { self.ink.post(Cmd::Discard { id }); }
        }
        self.begin_anew("live revision");
        self.tails.clear();
        self.interruptions.floor = self.counter.saturating_add(1);
        self.log.ev("live_revision", json!({"version":self.incremental.version,"correction":correction}));
    }

    pub(super) fn on_live_text(&mut self, text: Text) {
        if !matches!(self.hearing, Hearing::Always { .. }) || Instant::now() < self.deaf_until { return }
        if text.turn <= self.incremental.dismissed_turn { return }
        if self.incremental.latest.as_ref().is_some_and(|old| old.revision >= text.revision) { return }
        let now = Instant::now();
        let old = self.incremental.latest.as_ref();
        let new_turn = old.is_none_or(|old| old.turn != text.turn);
        let rewritten = old.is_some_and(|old| old.turn == text.turn && !text.text.starts_with(&old.text));
        let correction = rewritten || live_stream::correction(&text.text) || phrases::is_stop(&text.text);
        // A duplicate final snapshot closes the utterance without invalidating an already running step.
        let only_final = old.is_some_and(|old| old.turn == text.turn && old.text == text.text);
        let continuing = !new_turn && !correction && self.incremental.binding.as_ref().is_some_and(|b| b.task == self.task.id && b.turn == text.turn);
        self.incremental.active = true;
        if new_turn { self.incremental.began = Some(now); self.incremental.first_action_ms = None; }
        if !only_final {
            if !continuing { self.invalidate_live_plan(correction); }
            self.incremental.decision = None;
            self.incremental.blocked = !continuing;
        }
        self.incremental.correcting |= correction;
        self.incremental.changed = Some(now);
        self.coming = !text.complete;
        self.last_voice = now;
        self.monitor.heard(&text.text, now);
        self.log.ev("live_partial", json!({"revision":text.revision,"turn":text.turn,"chars":text.text.chars().count(),"complete":text.complete}));
        self.incremental.latest = Some(text);
    }

    pub(super) fn on_live_decision(&mut self, decision: Decision) {
        let Some(latest) = self.incremental.latest.as_ref() else { return };
        if decision.text.revision <= self.incremental.dismissed || decision.text.turn != latest.turn { return }
        // A decision may release an older stable prefix, never a rewritten or subsequently negated request.
        if !latest.text.starts_with(&decision.text.text)
            || decision.text.revision != latest.revision && live_stream::correction(&latest.text[decision.text.text.len()..]) { return }
        if self.incremental.binding.as_ref().is_some_and(|b| b.turn == decision.text.turn && b.source.len() >= decision.text.text.len() && b.source.starts_with(&decision.text.text)) {
            return;
        }
        if self.incremental.decision.as_ref().is_some_and(|d| d.text.revision > decision.text.revision) { return }
        self.incremental.decision = Some(decision);
    }

    /// Coalesce bursts without another API call. A definite first step need not wait for end-of-speech.
    pub(super) fn poll_live_at(&mut self, now: Instant) -> bool {
        if !matches!(self.hearing, Hearing::Always { .. }) {
            if self.incremental.active { self.cancel_live_input(); self.incremental.active = false; }
            return false;
        }
        if !self.incremental.active { return false }
        if self.session.as_ref().is_none_or(|s| !s.up) { return self.live_blocked() }
        let Some(latest) = self.incremental.latest.clone() else { return self.live_blocked() };
        if !self.live_blocked() && self.picture().is_some()
            && let Some((version, name, sure, addressed)) = self.incremental.pending_app.take()
            && version == self.incremental.version {
            self.on_app(name, sure, addressed);
        }
        if self.incremental.changed.is_some_and(|at| now.saturating_duration_since(at) < SETTLE) { return self.live_blocked() }
        if self.incremental.correcting && self.acting.is_some() { return true }
        let closed = latest.complete || self.incremental.changed.is_some_and(|at| now.saturating_duration_since(at) >= Duration::from_millis(self.cfg.live.pause_ms));
        if closed { self.coming = false; }
        if closed && self.incremental.deferred && !self.live_blocked() {
            self.incremental.deferred = false;
            self.fresh = Some(Instant::now());
            self.put_off = Some("live speech settled");
        }
        // Local control phrases bypass remote classification, but only after their short utterance settles.
        let control = phrases::is_stop(&latest.text)
            || matches!(voice_intent::normalized(&latest.text).as_str(), "继续" | "继续刚才的任务" | "继续之前的任务" | "清空所有任务" | "取消之前的任务");
        if self.live_blocked() && control && closed && self.acting.is_none() {
            self.incremental.blocked = false;
            self.incremental.decision = None;
            self.incremental.dismissed = latest.revision;
            self.route_live_control(&latest.text);
            return self.live_blocked();
        }
        let Some(decision) = self.incremental.decision.clone() else { return self.live_blocked() };
        if decision.addressed < self.cfg.live.gate || voice_intent::noise(&decision.text.text) {
            self.incremental.decision = None;
            if closed {
                self.incremental.blocked = false;
                self.incremental.correcting = false;
                self.incremental.dismissed = latest.revision;
                if self.task.engaged && self.task.finished.is_none() { self.ask("live background ignored"); }
            }
            return self.live_blocked();
        }
        let same = self.incremental.binding.as_ref().is_some_and(|b| b.turn == decision.text.turn && b.task == self.task.id);
        let intent = match decision.route {
            Some(route) => match route.accepted() { Some(intent) => intent, None => return self.live_blocked() },
            // Older Live servers can still update a request, but cannot implicitly create a saved task.
            None => Intent::Update,
        };
        if intent == Intent::Ignore {
            self.incremental.decision = None;
            if closed {
                self.incremental.blocked = false;
                self.incremental.correcting = false;
                self.incremental.dismissed = latest.revision;
                if self.task.engaged && self.task.finished.is_none() { self.ask("live background ignored"); }
            }
            return self.live_blocked();
        }
        // A new task needs explicit evidence; further pieces of the same task never push the stack again.
        let temporary_words = if same {
            self.incremental.binding.as_ref().and_then(|b| decision.text.text.strip_prefix(&b.source)).unwrap_or("")
        } else { &decision.text.text }.to_string();
        let explicit_temporary = live_stream::explicit_temporary(&temporary_words);
        let intent = if same && intent != Intent::Temporary || intent == Intent::Temporary && (!explicit_temporary || live_stream::correction(&decision.text.text)) { Intent::Update } else { intent };
        if decision.actionable < self.cfg.live.act_gate && !matches!(intent, Intent::Resume | Intent::Stop) { return self.live_blocked() }
        if matches!(intent, Intent::Temporary | Intent::Resume | Intent::Stop) && !closed { return self.live_blocked() }
        if matches!(intent, Intent::Temporary | Intent::Resume | Intent::Stop) && self.acting.is_some() { return true }
        if self.confirm.is_some() && !closed { return self.live_blocked() }
        if same && intent == Intent::Update && !self.incremental.correcting
            && self.incremental.last_commit.is_some_and(|at| now.saturating_duration_since(at) < COMMIT_INTERVAL) { return self.live_blocked() }
        self.incremental.decision = None;
        self.incremental.blocked = false;
        self.incremental.correcting = false;
        self.incremental.last_commit = Some(Instant::now());
        let mut decision = decision;
        let source = decision.text.text.clone();
        if same && intent == Intent::Temporary {
            decision.text.text = temporary_words.to_string();
        }
        self.commit_live(decision, intent, same && intent != Intent::Temporary, source, closed);
        self.live_blocked()
    }

    fn route_live_control(&mut self, words: &str) {
        self.route_local_interruption(words);
    }

    fn commit_live(&mut self, decision: Decision, intent: Intent, same: bool, source: String, closed: bool) {
        self.invalidate_live_plan(false);
        let words = &decision.text.text;
        if same && intent == Intent::Update {
            let binding = self.incremental.binding.take().unwrap();
            self.invalidate_interrupted_confirmation();
            if let Some(suffix) = source.strip_prefix(&binding.source) {
                let now = Instant::now();
                self.take_down(suffix, now, now, decision.text.end_ms);
            } else {
                let end = binding.start + binding.text.len();
                if self.task.heard.get(binding.start..end) == Some(binding.text.as_str()) {
                    self.task.heard.replace_range(binding.start..end, words);
                    self.task.utterance = words.clone();
                    self.task.judged = binding.start;
                    self.task.meant = self.task.meant.min(binding.start);
                    self.task.led = self.task.led.min(binding.start);
                    self.task.unseen = Some(Instant::now());
                    self.task.finished = None;
                } else {
                    self.incremental.blocked = true;
                    return;
                }
            }
            let bound_text = if source.starts_with(&binding.source) {
                binding.text.clone() + source.strip_prefix(&binding.source).unwrap()
            } else { words.clone() };
            self.incremental.binding = Some(Binding { text: bound_text, source, ..binding });
            self.task.think = decision.think;
            self.on_decision(decision.addressed, decision.actionable);
        } else {
            let start = if matches!(intent, Intent::Temporary) || !self.task.engaged || self.task.finished.is_some() { 0 } else { self.task.heard.len() };
            self.apply_voice_decision(words, Ok(voice_intent::Decision { intent, confidence: 1.0 }));
            if self.speech_held() {
                self.incremental.blocked = true;
                self.incremental.binding = None;
                return;
            }
            if intent == Intent::Update || intent == Intent::Temporary {
                self.incremental.binding = Some(Binding { turn: decision.text.turn, task: self.task.id, start, text: words.clone(), source });
                self.task.think = decision.think;
                self.on_decision(decision.addressed, decision.actionable);
            } else {
                self.incremental.binding = None;
                self.incremental.dismissed = decision.text.revision;
            }
        }
        self.coming = !closed;
        self.task.open = self.coming;
        if let Some((name, sure)) = decision.app {
            self.incremental.pending_app = Some((self.incremental.version, name, sure, decision.addressed));
        }
        self.tell(&format!("current_task={} saved={} version={}", clip(&self.task.heard, 170), self.suspended_tasks(), self.incremental.version));
        self.log.ev("live_committed", json!({"revision":decision.text.revision,"version":self.incremental.version,"task":self.task.id,"intent":format!("{intent:?}"),"chars":words.chars().count(),"before_end":!decision.text.complete}));
    }

    pub(super) fn live_first_action(&mut self) {
        if self.incremental.active && self.incremental.first_action_ms.is_none() {
            let ms = self.incremental.began.map_or(0, |at| at.elapsed().as_millis() as u64);
            self.incremental.first_action_ms = Some(ms);
            self.log.ev("live_first_action", json!({"version":self.incremental.version,"ms":ms,"still_speaking":self.coming}));
        }
    }

    /// An unfinished phrase may still change a click target or message. Replan after it settles.
    pub(super) fn defer_live_action(&mut self, event: &ModelEv) -> bool {
        let partial = self.incremental.active && self.coming;
        let guarded = matches!(event, ModelEv::Call { action: Action::Click { .. } | Action::DoubleClick { .. }
            | Action::RightClick { .. } | Action::Type { .. } | Action::Hotkey { .. } | Action::Drag { .. } | Action::Hold { .. }
            | Action::Done | Action::AskConfirm { .. } | Action::Reply { finished: true, .. }, .. });
        if !partial || !guarded { return false }
        self.incremental.deferred = true;
        self.log.ev("live_action_deferred", json!({"version":self.incremental.version}));
        true
    }
}
