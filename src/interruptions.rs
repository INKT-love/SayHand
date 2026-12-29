//! Local speech fences execution before ASR returns. Unfinished tasks are held as progress,
//! never as executable queues: every return replans from a fresh screenshot.
use super::*;
use crate::voice_intent::{self, Decision, Failure, Intent};

const SAVED_TASKS: usize = 8;
const VOICE_SETTLE: Duration = Duration::from_millis(650);

#[derive(Default)]
pub(super) struct State {
    speech: Option<Speech>,
    saved: Vec<Saved>,
    resume: bool,
    pub(super) floor: u64,
    last_utterance: Option<(String, Instant)>,
    failure: Option<Failure>,
    retry_words: Option<String>,
}

struct Speech {
    words: Vec<String>,
    complete: bool,
    failed: bool,
    settled: Option<Instant>,
    route: Option<u64>,
    decision: Option<Result<Decision, String>>,
}

impl Speech {
    fn new() -> Self {
        Self { words: vec![], complete: false, failed: false, settled: None, route: None, decision: None }
    }
}

pub struct RoutedVoice {
    pub id: u64,
    pub task: u64,
    pub decision: Result<Decision, String>,
}

struct Saved {
    task: Task,
    name: Option<String>,
    automatic: bool,
    paused: bool,
}

impl Agent {
    pub(super) fn speech_held(&self) -> bool {
        self.interruptions.speech.is_some() || self.interruptions.resume || self.live_blocked()
    }

    pub(super) fn voice_routing(&self) -> bool {
        self.interruptions.speech.as_ref().is_some_and(|s| s.route.is_some() && s.decision.is_none())
    }

    pub(super) fn voice_failure(&self) -> Option<String> {
        self.interruptions.failure.map(|failure| failure.message(&self.cfg.provider.model))
    }

    pub(super) fn voice_failure_label(&self) -> Option<String> {
        self.interruptions.failure.map(|failure| failure.status().map_or_else(|| "API 连接异常，已暂停".into(), |status| format!("API {status}，已暂停")))
    }

    pub(super) fn voice_retry_available(&self) -> bool {
        self.interruptions.failure.is_some() && self.interruptions.retry_words.is_some()
    }

    pub(super) fn request_voice_retry(&mut self) {
        if !self.voice_retry_available() || !self.open_mic() {
            return;
        }
        let words = self.interruptions.retry_words.take().expect("checked above");
        self.interruptions.failure = None;
        let mut speech = Speech::new();
        speech.words.push(words);
        speech.complete = true;
        speech.settled = Some(Instant::now() - VOICE_SETTLE);
        self.interruptions.speech = Some(speech);
    }

    pub(super) fn suspended_tasks(&self) -> usize {
        self.interruptions.saved.len()
    }

    pub(super) fn temporary_task(&self) -> bool {
        self.interruptions.saved.last().is_some_and(|s| s.automatic)
    }

    pub(super) fn resume_task_name(&self) -> Option<String> {
        self.interruptions
            .saved
            .last()
            .map(|s| s.name.clone().or_else(|| s.task.called.clone()).unwrap_or_else(|| clip(s.task.heard.trim(), 30)))
            .or_else(|| (self.speech_held() && self.task.engaged && self.task.finished.is_none()).then(|| self.name.clone().unwrap_or_else(|| clip(self.task.heard.trim(), 30))))
    }

    pub(super) fn voice_started(&mut self, began: Instant) {
        if !self.cfg.handsfree() || !self.open_mic() || began + DEAF < self.deaf_until {
            return;
        }
        self.coming = true;
        if let Some(s) = self.interruptions.speech.as_mut() {
            if s.failed {
                s.words.clear();
                s.failed = false;
                s.route = None;
                s.decision = None;
            }
            s.complete = false;
            s.settled = None;
            return;
        }
        self.interruptions.speech = Some(Speech::new());
        self.log.ev("speech_interrupt", json!({"task": self.task.id, "saved": self.suspended_tasks()}));
        self.next.set(None, false);
        self.interrupt();
        self.show_bar();
    }

    pub(super) fn hold_voice_words(&mut self, text: &str, began: Instant, ended: Instant, more: bool) -> bool {
        let Some(s) = self.interruptions.speech.as_mut() else { return false };
        if s.words.last().is_none_or(|last| voice_intent::normalized(last) != voice_intent::normalized(text)) {
            s.words.push(text.into());
            s.route = None;
            s.decision = None;
        }
        s.settled = None;
        self.coming = more;
        self.last_voice = ended;
        self.log_line(text, began, ended);
        self.monitor.heard(text, Instant::now());
        self.log.ev("interruption_words", json!({"text": self.log.private(text), "more": more}));
        true
    }

    pub(super) fn voice_finished(&mut self, failed: bool) {
        if let Some(s) = self.interruptions.speech.as_mut() {
            s.complete = true;
            s.failed |= failed;
            s.settled = Some(Instant::now());
            self.coming = false;
        }
    }

    pub(super) fn voice_failed(&mut self) {
        if let Some(s) = self.interruptions.speech.as_mut() {
            s.failed = true;
        }
    }

    pub(super) fn stop_interruptions(&mut self) {
        self.cancel_live_input();
        self.interruptions.failure = None;
        self.interruptions.retry_words = None;
        self.interruptions.speech = None;
        self.interruptions.resume = false;
        for saved in &mut self.interruptions.saved {
            saved.automatic = false;
        }
        self.coming = false;
    }

    pub(super) fn request_task_resume(&mut self) {
        if self.resume_task_name().is_none() {
            return;
        }
        self.cancel_live_input();
        self.interruptions.resume = true;
        self.interruptions.failure = None;
        self.interruptions.retry_words = None;
        self.interruptions.speech = None;
        self.coming = false;
        self.deaf_until = Instant::now() + DEAF;
        self.next.set(None, false);
        self.interrupt();
        if self.session.is_none() || self.quiet {
            self.on_guard(GuardEv::Session(true));
        }
    }

    /// Do not leave a task until its in-progress input has reported its actual/partial outcome.
    /// Returns true while all ordinary model/executor scheduling must stay fenced off.
    pub(super) fn poll_interruptions(&mut self) -> bool {
        self.poll_interruptions_at(Instant::now())
    }

    pub(super) fn poll_interruptions_at(&mut self, now: Instant) -> bool {
        if !self.cfg.handsfree() && !self.speech_held() && self.interruptions.saved.is_empty() {
            return false;
        }
        if self.speech_held() && self.reopen.is_some_and(|at| now >= at) {
            self.reopen = None;
            self.open_session();
        }
        if self.speech_held() && self.ledger.exhausted() {
            self.close_session("达到费用上限");
            self.trouble(Trouble::Budget);
            return false;
        }
        if self.speech_held() {
            if self.acting.is_some() {
                return true;
            }
            if self.interruptions.resume {
                if self.session.as_ref().is_none_or(|s| !s.up) {
                    return true;
                }
                self.interruptions.resume = false;
                if !self.interruptions.saved.is_empty() {
                    self.resume_saved_task(true);
                } else {
                    self.continue_interrupted_task(true);
                }
                return false;
            }
            let Some(s) = self.interruptions.speech.as_mut() else { return false };
            if !s.complete || s.failed || s.settled.is_none_or(|at| now.saturating_duration_since(at) < VOICE_SETTLE) {
                return true;
            }
            let words = crate::transcriber::join(&s.words);
            if let Some(decision) = s.decision.take() {
                self.interruptions.speech = None;
                self.apply_voice_decision(&words, decision);
                return self.speech_held();
            }
            if s.route.is_some() {
                return true;
            }
            let speech = self.interruptions.speech.take().expect("checked above");
            if self.route_local_interruption(&words) {
                return self.speech_held();
            }
            self.interruptions.speech = Some(speech);
            self.start_voice_routing(words);
            return true;
        }
        let finished = self.task.finished.is_some_and(|at| at.elapsed() >= Duration::from_millis(300));
        let free = self.acting.is_none() && self.marking.is_none() && self.flights.is_empty() && self.confirm.is_none();
        if finished && free && !self.coming && self.temporary_task() && !self.stopped && !self.quiet && self.paused.is_none() && self.session.as_ref().is_some_and(|s| s.up) {
            self.resume_saved_task(false);
        }
        false
    }

    pub(super) fn saved_task_titles(&self) -> Vec<String> {
        self.interruptions.saved.iter().rev().map(|s| s.name.clone().or_else(|| s.task.called.clone()).unwrap_or_else(|| clip(s.task.heard.trim(), 40))).collect()
    }

    pub(super) fn clear_voice_tasks(&mut self) {
        let count = self.suspended_tasks();
        self.stop_task(HOTKEY_STOP);
        for saved in std::mem::take(&mut self.interruptions.saved) {
            self.remember(saved.task, true);
        }
        self.interruptions.last_utterance = None;
        self.deaf_until = Instant::now() + DEAF;
        self.close_session(HOTKEY);
        self.log.ev("voice_tasks_cleared", json!({"saved":count}));
        ui::front(ui::Front::Note(ui::t("任务已清空，聆听已暂停", "Tasks cleared; listening paused").into()));
    }

    fn start_voice_routing(&mut self, words: String) {
        let Some(hold) = self.ledger.hold(&self.cfg.provider.model, &self.cfg.provider.tier, 0) else {
            self.pause_uncertain_voice();
            return;
        };
        let id = self.next_id();
        let task = self.task.id;
        let context = json!({
            "unfinished_task": self.task.engaged && self.task.finished.is_none(),
            "current_request": clip(&self.task.heard, 1200),
            "current_name": self.name,
            "recent_progress": self.task.lines(true, |_, _| true).iter().rev().take(3).map(|l| clip(&l.text, 250)).collect::<Vec<_>>(),
            "saved_tasks": self.saved_task_titles(),
            "heard": words,
        });
        if let Some(s) = self.interruptions.speech.as_mut() {
            s.route = Some(id);
        }
        self.log.ev("voice_routing", json!({"id":id,"task":task}));
        let (vision, tx) = (self.vision.clone(), self.tx.clone());
        tokio::spawn(async move {
            let decision = vision.voice_intent(context, hold).await;
            let _ = tx.send(Ev::VoiceRouted(RoutedVoice { id, task, decision }));
        });
    }

    pub(super) fn on_voice_routed(&mut self, result: RoutedVoice) {
        if result.task != self.task.id {
            return;
        }
        let Some(speech) = self.interruptions.speech.as_mut().filter(|s| s.route == Some(result.id)) else { return };
        speech.decision = Some(result.decision);
    }

    #[cfg(test)]
    pub(super) fn pending_voice_route(&self) -> Option<u64> {
        self.interruptions.speech.as_ref().and_then(|s| s.route)
    }

    fn pause_uncertain_voice(&mut self) {
        let mut speech = Speech::new();
        speech.complete = true;
        speech.failed = true;
        self.interruptions.speech = Some(speech);
        ui::front(ui::Front::Note(ui::t("没确定新的指令，保持暂停；可重说、继续或清空任务", "Instruction unclear; paused. Repeat, resume or clear tasks.").into()));
    }

    fn pause_api_voice_failure(&mut self, failure: Failure, words: &str) {
        self.interruptions.failure = Some(failure);
        self.interruptions.retry_words = Some(words.into());
        let mut speech = Speech::new();
        speech.complete = true;
        speech.failed = true;
        self.interruptions.speech = Some(speech);
        ui::front(ui::Front::Note(failure.message(&self.cfg.provider.model)));
    }

    pub(super) fn apply_voice_decision(&mut self, words: &str, result: Result<Decision, String>) {
        let parsed = match result {
            Ok(parsed) => parsed,
            Err(error) => {
                let failure = Failure::from_error(&error);
                self.log.ev("voice_routed", json!({"intent":null,"error_kind":failure.code(),"http_status":failure.status()}));
                self.pause_api_voice_failure(failure, words);
                return;
            }
        };
        self.interruptions.failure = None;
        self.interruptions.retry_words = None;
        let decision = parsed.accepted();
        self.log.ev("voice_routed", json!({"intent": decision.map(|i| format!("{i:?}")),"raw_intent":format!("{:?}",parsed.intent),"confidence":parsed.confidence,"error_kind":if decision.is_none(){Some("low_confidence")}else{None}}));
        let Some(intent) = decision else {
            self.pause_uncertain_voice();
            return;
        };
        self.interruptions.last_utterance = Some((voice_intent::normalized(words), Instant::now()));
        match intent {
            Intent::Ignore => self.continue_interrupted_task(false),
            Intent::Stop => self.stop_task(SAID_STOP),
            Intent::Resume => {
                if self.interruptions.saved.is_empty() {
                    self.continue_interrupted_task(true);
                } else {
                    self.resume_saved_task(true);
                }
            }
            Intent::Update => self.update_voice_task(words),
            Intent::Temporary => {
                let unfinished = self.task.engaged && self.task.finished.is_none();
                if unfinished && self.interruptions.saved.len() >= SAVED_TASKS {
                    self.pause_uncertain_voice();
                    return;
                }
                if unfinished {
                    let saved = self.save_current_task(true);
                    self.interruptions.saved.push(saved);
                    self.log.ev("task_suspended", json!({"saved":self.suspended_tasks()}));
                }
                self.update_voice_task(words);
            }
        }
    }

    fn update_voice_task(&mut self, words: &str) {
        if self.confirm.is_some() && !phrases::is_confirm(words) && !phrases::is_refusal(words) {
            self.invalidate_interrupted_confirmation();
        }
        if !self.task.engaged || self.task.finished.is_some() {
            self.stop_task("new voice task");
        }
        self.reset_interrupted_context();
        self.paused = None;
        self.task.open = false;
        let now = Instant::now();
        if self.incremental.active {
            self.take_down(words, now, now, 0);
        } else {
            self.on_words(words, now, now, false);
        }
    }

    pub(super) fn route_local_interruption(&mut self, words: &str) -> bool {
        let clean = voice_intent::normalized(words);
        if matches!(clean.as_str(), "清空所有任务" | "取消所有任务" | "全部取消" | "停止并清空任务" | "clearalltasks") {
            self.clear_voice_tasks();
            return true;
        }
        if phrases::is_stop(words) {
            self.stop_task(SAID_STOP);
            return true;
        }
        if matches!(clean.as_str(), "重试" | "重试api" | "重试语音判断" | "重新判断" | "retry" | "retryapi") && self.voice_retry_available() {
            self.request_voice_retry();
            return true;
        }
        if matches!(
            clean.as_str(),
            "继续刚才的任务"
                | "继续刚才那个任务"
                | "继续之前的任务"
                | "继续上一个任务"
                | "继续原来的任务"
                | "恢复原来的任务"
                | "继续原任务"
                | "回到刚才的任务"
                | "回到原来的任务"
                | "resumeprevioustask"
                | "resumetheprevioustask"
                | "gobacktoprevioustask"
        ) {
            if self.interruptions.saved.is_empty() {
                self.continue_interrupted_task(true);
            } else {
                self.resume_saved_task(true);
            }
            return true;
        }
        if matches!(clean.as_str(), "继续" | "继续吧" | "接着做" | "继续当前任务" | "continue" | "resume" | "carryon") {
            if !self.task.engaged && !self.interruptions.saved.is_empty() {
                self.resume_saved_task(true);
            } else {
                self.continue_interrupted_task(true);
            }
            return true;
        }
        if matches!(clean.as_str(), "取消原来的任务" | "取消之前的任务" | "取消上一个任务" | "不用继续原来的任务" | "忘掉之前的任务" | "cancelprevioustask")
        {
            if let Some(saved) = self.interruptions.saved.pop() {
                self.remember(saved.task, true);
                ui::front(ui::Front::Note(ui::t("已取消暂存任务", "Saved task cancelled").into()));
            }
            self.continue_interrupted_task(false);
            return true;
        }
        if let Some(failure) = self.interruptions.failure {
            self.pause_api_voice_failure(failure, words);
            return true;
        }
        if voice_intent::noise(words) || self.interruptions.last_utterance.as_ref().is_some_and(|(previous, at)| *previous == clean && at.elapsed() < Duration::from_secs(8)) {
            self.log.ev("voice_ignored_locally", json!({"chars":words.chars().count()}));
            self.continue_interrupted_task(false);
            return true;
        }
        let confirmation =
            self.confirm.is_some() && (phrases::is_confirm(words) || matches!(clean.as_str(), "不要" | "不用" | "不确认" | "算了" | "不发" | "不删" | "no" | "nope"));
        let english = words.trim().to_ascii_lowercase();
        let correction = phrases::turned_around(words, words.len())
            || clean.starts_with("改成")
            || clean.starts_with("改为")
            || ["actually ", "no, ", "i meant ", "change it to ", "instead "].iter().any(|prefix| english.starts_with(prefix));
        if confirmation || correction {
            self.update_voice_task(words);
            return true;
        }
        false
    }

    /// Mark unapproved operations explicitly; a return never inherits an old confirmation.
    pub(super) fn invalidate_interrupted_confirmation(&mut self) {
        if let Some(c) = self.take_question()
            && let Some(step) = self.task.steps.iter_mut().find(|s| s.id == c.step)
        {
            step.result = "not authorized: interrupted while awaiting confirmation; ask for fresh confirmation after checking the screen".into();
        }
    }

    fn save_current_task(&mut self, automatic: bool) -> Saved {
        self.invalidate_interrupted_confirmation();
        let paused = self.paused.is_some();
        self.drop_work();
        let id = self.next_id();
        let whole = self.whole();
        let mut task = std::mem::replace(&mut self.task, Task::new(id, whole));
        task.open = false;
        task.waiting = None;
        task.back.clear();
        for step in task.steps.iter_mut().filter(|s| s.result == STARTED) {
            step.result = "interrupted; the effect is unknown; inspect before repeating".into();
        }
        let saved = Saved { task, name: self.name.take(), automatic, paused };
        self.reset_interrupted_context();
        saved
    }

    fn reset_interrupted_context(&mut self) {
        self.begin_anew("voice task switch");
        self.tails.clear();
        self.fates.clear();
        self.interruptions.floor = self.counter.saturating_add(1);
        self.marking = None;
        self.sharp = false;
        self.closer = None;
        self.filmed = None;
        self.halted = false;
        self.stopped = false;
        self.dirty = false;
        self.look = None;
        self.held = None;
        self.before_click = None;
        self.turned = None;
        self.coming = false;
        self.fresh = Some(Instant::now());
    }

    fn resume_saved_task(&mut self, explicit: bool) {
        if explicit {
            self.interruptions.failure = None;
            self.interruptions.retry_words = None;
        }
        let Some(saved) = self.interruptions.saved.pop() else { return };
        if explicit && self.task.engaged && self.task.finished.is_none() {
            let outgoing = self.save_current_task(false);
            self.interruptions.saved.push(outgoing);
        } else {
            self.stop_task("temporary task finished");
        }
        self.reset_interrupted_context();
        self.task = saved.task;
        self.task.id = self.next_id();
        self.name = saved.name;
        self.task.finished = None;
        self.task.open = false;
        self.task.again = None;
        self.task.waiting = None;
        self.task.unseen = None;
        self.task.more = false;
        self.task.phrase_checked = true;
        self.task.silence_looks = SILENCE_LOOKS;
        self.task.last_heard = Instant::now();
        self.task.touched = Instant::now();
        self.task.spoken_to();
        self.paused = (saved.paused && !explicit).then(|| (Instant::now(), self.task.heard.len()));
        self.log.ev("task_resumed", json!({"task": self.task.id, "explicit": explicit, "saved": self.suspended_tasks()}));
        ui::front(ui::Front::Note(ui::t("继续之前的任务", "Resuming the previous task").into()));
        self.ask("resumed task");
    }

    fn continue_interrupted_task(&mut self, explicit: bool) {
        if explicit {
            self.interruptions.failure = None;
            self.interruptions.retry_words = None;
        }
        if !self.task.engaged || self.task.finished.is_some() {
            return;
        }
        self.reset_interrupted_context();
        self.task.open = false;
        self.task.phrase_checked = true;
        self.task.last_heard = Instant::now();
        self.task.silence_looks = SILENCE_LOOKS;
        self.fresh = Some(Instant::now());
        if explicit {
            self.paused = None;
        }
        if self.confirm.is_none() {
            self.ask("resumed task");
        }
    }

    pub(super) fn interruption_notes(&self, why: &str) -> String {
        let mut note = String::new();
        if self.incremental.active {
            note += "\nThe client is merging live speech into this ONE versioned task. Work only on explicitly requested, complete steps. Do not infer unfinished names, conditions, destinations or message contents. Never repeat an already recorded operation. While the user is still speaking, open a clearly named app or inspect the screen; wait before clicks, typing, key chords or other changes whose meaning may be revised. Sending, deletion, purchases and external changes still require fresh confirmation. The client alone owns task suspension/return; do not invent a task queue.";
        }
        if self.temporary_task() {
            note += "\nThis is a temporary voice request. Other tasks are saved by the client. Work only on the current request; do not continue a saved task yourself. Call done, or finish your reply, when this request is complete; the client will return to the saved task.";
            if let Some(saved) = self.interruptions.saved.last() {
                note += &format!("\nFor resolving references only, the interrupted request was: {}", clip(&saved.task.heard, 500));
            }
        }
        if why == "resumed task" {
            note += "\nResume the user's unfinished task using its recorded progress and this NEW screenshot. A temporary task or the user may have changed windows. Honor newer user changes made during the interruption. Do not repeat completed steps. Inspect the screen before deciding whether a partial or uncertain action took effect; never blindly repeat it. Any previous pending confirmation is not permission: obtain fresh confirmation for sending, deletion, payment or other consequential actions.";
        }
        note
    }
}
