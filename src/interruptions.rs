//! Local speech fences execution before ASR returns. Unfinished tasks are held as progress,
//! never as executable queues: every return replans from a fresh screenshot.
use super::*;

const SAVED_TASKS: usize = 8;

#[derive(Default)]
pub(super) struct State {
    speech: Option<Speech>,
    saved: Vec<Saved>,
    resume: bool,
    pub(super) floor: u64,
}

struct Speech {
    words: Vec<String>,
    complete: bool,
    failed: bool,
}

struct Saved {
    task: Task,
    name: Option<String>,
    automatic: bool,
    paused: bool,
}

impl Agent {
    pub(super) fn speech_held(&self) -> bool {
        self.interruptions.speech.is_some() || self.interruptions.resume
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
            }
            s.complete = false;
            return;
        }
        self.interruptions.speech = Some(Speech { words: vec![], complete: false, failed: false });
        self.log.ev("speech_interrupt", json!({"task": self.task.id, "saved": self.suspended_tasks()}));
        self.next.set(None, false);
        self.interrupt();
        self.show_bar();
    }

    pub(super) fn hold_voice_words(&mut self, text: &str, began: Instant, ended: Instant, more: bool) -> bool {
        let Some(s) = self.interruptions.speech.as_mut() else { return false };
        s.words.push(text.into());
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
            self.coming = false;
        }
    }

    pub(super) fn voice_failed(&mut self) {
        if let Some(s) = self.interruptions.speech.as_mut() {
            s.failed = true;
        }
    }

    pub(super) fn stop_interruptions(&mut self) {
        self.interruptions.speech = None;
        self.interruptions.resume = false;
        for saved in &mut self.interruptions.saved {
            saved.automatic = false;
        }
        self.coming = false;
    }

    pub(super) fn request_task_resume(&mut self) {
        if !self.cfg.handsfree() || self.resume_task_name().is_none() {
            return;
        }
        self.interruptions.resume = true;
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
        if !self.cfg.handsfree() {
            return false;
        }
        if self.speech_held() && self.reopen.is_some_and(|at| Instant::now() >= at) {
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
            let Some(s) = self.interruptions.speech.as_ref() else { return false };
            if !s.complete || s.failed {
                return true;
            }
            let s = self.interruptions.speech.take().expect("checked above");
            let words = crate::transcriber::join(&s.words);
            self.route_interruption(&words);
            return self.speech_held();
        }
        let finished = self.task.finished.is_some_and(|at| at.elapsed() >= Duration::from_millis(300));
        let free = self.acting.is_none() && self.marking.is_none() && self.flights.is_empty() && self.confirm.is_none();
        if finished && free && self.temporary_task() && !self.stopped && !self.quiet && self.paused.is_none() && self.session.as_ref().is_some_and(|s| s.up) {
            self.resume_saved_task(false);
        }
        false
    }

    fn route_interruption(&mut self, words: &str) {
        let clean: String = words.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
        if words.trim().is_empty() {
            self.continue_interrupted_task(false);
            return;
        }
        if phrases::is_stop(words) {
            self.stop_task(SAID_STOP);
            return;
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
            return;
        }
        if matches!(clean.as_str(), "继续" | "继续吧" | "接着做" | "继续当前任务" | "continue" | "resume" | "carryon") {
            if !self.task.engaged && !self.interruptions.saved.is_empty() {
                self.resume_saved_task(true);
            } else {
                self.continue_interrupted_task(true);
            }
            return;
        }
        if matches!(clean.as_str(), "取消原来的任务" | "取消之前的任务" | "取消上一个任务" | "不用继续原来的任务" | "忘掉之前的任务" | "cancelprevioustask")
        {
            if let Some(saved) = self.interruptions.saved.pop() {
                self.remember(saved.task, true);
                ui::front(ui::Front::Note(ui::t("已取消暂存任务", "Saved task cancelled").into()));
            }
            self.continue_interrupted_task(false);
            return;
        }
        let confirmation = self.confirm.is_some()
            && (phrases::is_confirm(words) || matches!(clean.as_str(), "不要" | "不用" | "不确认" | "取消" | "算了" | "不发" | "不删" | "no" | "nope" | "cancel"));
        let english = words.trim().to_ascii_lowercase();
        let correction = phrases::turned_around(words, words.len())
            || clean.starts_with("改成")
            || clean.starts_with("改为")
            || ["actually ", "no, ", "i meant ", "change it to ", "instead "].iter().any(|prefix| english.starts_with(prefix));
        if confirmation || correction {
            self.reset_interrupted_context();
            self.paused = None;
            self.task.open = false;
            let now = Instant::now();
            self.on_words(words, now, now, false);
            return;
        }
        let unfinished = self.task.engaged && self.task.finished.is_none();
        if unfinished && self.interruptions.saved.len() >= SAVED_TASKS {
            self.interruptions.speech = Some(Speech { words: vec![], complete: true, failed: true });
            ui::front(ui::Front::Note(ui::t("已暂存 8 个任务，请先继续或取消一个任务", "Eight tasks are saved. Resume or cancel one first.").into()));
            return;
        }
        if unfinished {
            let saved = self.save_current_task(true);
            self.interruptions.saved.push(saved);
            self.log.ev("task_suspended", json!({"saved": self.suspended_tasks()}));
        } else {
            self.stop_task("new voice task");
            self.reset_interrupted_context();
        }
        let now = Instant::now();
        self.on_words(words, now, now, false);
    }

    /// Mark unapproved operations explicitly; a return never inherits an old confirmation.
    fn invalidate_interrupted_confirmation(&mut self) {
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
