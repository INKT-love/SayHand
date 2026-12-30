//! A caption and ASR failure are independent of the optional task-switching policy.
//! A microphone onset is NOT authority to cancel a running command.
use super::*;
use crate::ui::t;

#[derive(Default)]
pub(super) struct Flow {
    pub(super) error: Option<String>,
    pub(super) floor: u64,
    pub(super) saved: Vec<Saved>,
    onset: Option<Instant>,
    last_insert: Option<(Instant, String)>,
    inserted: Option<(u64, String)>,
    live: Option<LiveCandidate>,
    asr: Option<AsrCandidate>,
    live_session: Option<u64>,
    live_identified: bool,
    transcript: Option<TranscriptBinding>,
    rewrite_wait: Option<RewriteWait>,
    pub(super) rewrite_error: Option<String>,
    rewrite_error_task: Option<u64>,
    pub(super) programs: Vec<String>,
    pub(super) local_open: Option<(u64, usize)>,
    switching: Option<Switch>,
    auto: Option<Instant>,
}

pub(super) struct Saved {
    pub(super) label: String,
    task: Task,
    name: Option<String>,
    inserted: Option<String>,
    rewrite_error: Option<String>,
}

enum Switch {
    Insert(String),
    Resume,
}

/// Only a candidate addressed to this assistant can suspend the current task.
/// An ignored or undecided candidate never places a fence around the prior work.
struct LiveCandidate {
    words: String,
    source: Option<String>,
    task: u64,
    last: Instant,
    actionable: bool,
}

struct AsrCandidate {
    words: Vec<String>,
    task: u64,
    began: Instant,
    ended: Instant,
    last: Instant,
}

#[derive(Clone, Copy, PartialEq)]
enum TranscriptTarget {
    Task,
    Candidate,
    Discarded,
}

struct TranscriptBinding {
    turn: u64,
    version: u64,
    task: u64,
    raw: String,
    written: String,
    start: usize,
    stripped: bool,
    target: TranscriptTarget,
    fence: u64,
}

struct RewriteWait {
    task: u64,
    turn: u64,
    version: u64,
    until: Instant,
}

const INSERT_PREFIXES: &[&str] = &["先帮我", "插个任务", "插一件事", "临时帮我", "临时任务", "先去", "先打开", "插个队", "before that, ", "first open "];
const RESUME: &[&str] = &["继续刚才的任务", "继续之前的任务", "回到原任务", "继续原任务", "resume previous task"];
const CLEAR: &[&str] = &["清空暂停任务", "清空已暂停的任务", "清空所有任务"];
const ACTIONS: &[&str] = &[
    "打开",
    "切换到",
    "查看",
    "检查",
    "查询",
    "查找",
    "查一下",
    "查",
    "搜索",
    "计算",
    "整理",
    "处理",
    "创建",
    "新建",
    "写",
    "记录",
    "记下",
    "播放",
    "关闭",
    "发送",
    "告诉我",
    "open ",
    "check ",
    "show ",
    "find ",
    "calculate ",
    "create ",
    "write ",
    "play ",
];

fn insertion_tail(words: &str) -> Option<(&str, &str)> {
    INSERT_PREFIXES.iter().find_map(|p| words.strip_prefix(p).map(|tail| (*p, tail.trim_start_matches([' ', '，', '：', ':', ',']))))
}

fn incomplete_intervention(words: &str) -> bool {
    INSERT_PREFIXES.iter().any(|p| p.starts_with(words))
        || RESUME.iter().chain(CLEAR).any(|p| p.starts_with(words) && command(p) != words)
        || insertion_tail(words).is_some_and(|(_, tail)| tail.is_empty() || ACTIONS.iter().any(|action| action.trim_end().starts_with(tail)))
}

fn command(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || "，,。！.!".contains(c))
}

fn intervention_prefix(s: &str) -> bool {
    let words = command(s);
    !words.is_empty()
        && (INSERT_PREFIXES.iter().any(|p| p.starts_with(words) || words.starts_with(p)) || RESUME.iter().chain(CLEAR).any(|p| p.starts_with(words)))
}

impl Agent {
    fn sync_transcript_session(&mut self) {
        let session = self.session.as_ref().map(|s| s.id);
        if self.speech.live_session != session {
            self.speech.live_session = session;
            self.speech.live_identified = false;
            self.speech.live = None;
            self.speech.transcript = None;
            self.speech.rewrite_wait = None;
        }
    }

    /// Preserve the v0.3 scheduler. Only the representation of the newest utterance is replaced.
    pub(super) fn on_live_transcript(&mut self, patch: crate::listener::transcript::Patch) {
        self.sync_transcript_session();
        if patch.event.as_deref().is_some_and(|id| self.live_decisions.contains(id)) {
            return;
        }
        self.speech.live_identified |= patch.event.as_ref().is_some_and(|id| !id.is_empty());
        if patch.rejected {
            self.live_decisions.heard(patch.event, self.task.id, None);
            return;
        }
        let now = Instant::now();
        let prior = self.speech.transcript.take();
        let mut bound = if let Some(bound) = prior.filter(|b| b.turn == patch.turn) {
            bound
        } else {
            if self.speech.live.is_some() {
                if let Some(candidate) = self.speech.live.take() { self.keep_incomplete_live_prefix(&candidate); }
                self.discard_live_candidate();
            }
            TranscriptBinding {
                turn: patch.turn,
                version: patch.version,
                task: self.task.id,
                raw: String::new(),
                written: String::new(),
                start: self.task.heard.len(),
                stripped: false,
                target: TranscriptTarget::Task,
                fence: self.live_decisions.cut_epoch(),
            }
        };
        let tail_matches = bound.target != TranscriptTarget::Task || self.task.heard.get(bound.start..) == Some(bound.written.as_str());
        if bound.task != self.task.id
            || bound.target == TranscriptTarget::Discarded
            || !tail_matches
            || bound.fence != self.live_decisions.cut_epoch()
            || self.session.is_none()
            || now < self.deaf_until
            || !matches!(self.hearing, Hearing::Always { .. })
        {
            bound.target = TranscriptTarget::Discarded;
            self.live_decisions.consume_version(patch.version);
            self.live_decisions.heard(patch.event, self.task.id, None);
            self.speech.transcript = Some(bound);
            return;
        }
        if patch.text == bound.raw {
            let end = (bound.target == TranscriptTarget::Task).then_some(self.task.heard.len());
            self.live_decisions.versioned(patch.event.clone(), self.task.id, end, patch.version);
            if bound.target == TranscriptTarget::Candidate
                && patch.event.as_ref().is_some_and(|id| !id.is_empty())
                && let Some(candidate) = &mut self.speech.live
            {
                candidate.source = patch.event.clone();
            }
        } else if let Some(added) = patch.text.strip_prefix(&bound.raw) {
            if bound.target == TranscriptTarget::Task && !bound.raw.is_empty() && phrases::turned_around(&patch.text, added.len()) {
                self.live_decisions.forgot(self.task.id, bound.start);
                self.live_decisions.consume_version(bound.version);
            }
            if bound.target == TranscriptTarget::Candidate
                && let Some(candidate) = &mut self.speech.live
            {
                candidate.last = now;
            }
            self.accept_transcript_piece(&patch, added, &mut bound);
        } else if bound.target == TranscriptTarget::Candidate {
            self.live_decisions.consume_version(bound.version);
            self.speech.last_insert = None;
            let interrupted = matches!(self.speech.switching, Some(Switch::Insert(_)));
            if interrupted {
                self.speech.switching = None;
            }
            // Keep the previous task running while the new candidate has no matching verdict.
            self.speech.live = Some(LiveCandidate { words: String::new(), source: patch.event.clone(), task: self.task.id, last: now, actionable: false });
            self.accept_transcript_piece(&patch, &patch.text, &mut bound);
            if interrupted && self.acting.is_none() {
                self.ask("interjection revised");
            }
        } else {
            self.live_decisions.forgot(self.task.id, bound.start);
            self.live_decisions.consume_version(bound.version);
            self.interrupt();
            self.speech.floor = self.counter.saturating_add(1);
            self.speech.rewrite_wait = Some(RewriteWait { task: self.task.id, turn: patch.turn, version: patch.version, until: now + Duration::from_secs(3) });
            self.begin_anew("live transcript rewritten");
            self.take_question();
            self.next.set(None, false);
            self.tails.clear();
            let words = if bound.stripped { insertion(command(&patch.text)).unwrap_or(&patch.text) } else { &patch.text };
            self.task.heard.replace_range(bound.start.., words);
            let t = &mut self.task;
            for at in [&mut t.judged, &mut t.meant, &mut t.led, &mut t.read, &mut t.pressed, &mut t.weighed, &mut t.over.0, &mut t.recorded.0, &mut t.vain.1] {
                *at = (*at).min(bound.start);
            }
            if let Some((_, at)) = &mut t.idle {
                *at = (*at).min(bound.start);
            }
            t.utterance = words.into();
            t.phrase_checked = false;
            t.unseen = Some(now);
            t.finished = None;
            t.addressed = 0.;
            t.last_heard = now;
            t.touched = now;
            t.thinks_anew();
            self.halted = true;
            self.last_voice = now;
            self.monitor.heard(&patch.text, now);
            ui::transcript(&patch.text);
            bound.written = words.into();
            self.live_decisions.versioned(patch.event.clone(), self.task.id, Some(self.task.heard.len()), patch.version);
            self.log.ev("live_transcript_rewritten", json!({"turn":patch.turn,"version":patch.version}));
        }
        if patch.complete {
            self.coming = false;
            self.task.open = false;
        }
        bound.raw = patch.text;
        bound.version = patch.version;
        bound.fence = self.live_decisions.cut_epoch();
        self.speech.transcript = Some(bound);
    }

    fn accept_transcript_piece(&mut self, patch: &crate::listener::transcript::Patch, added: &str, bound: &mut TranscriptBinding) {
        let before = self.task.heard.len();
        let candidate = self.live_fragment(&patch.event, added, patch.end_ms);
        if !candidate {
            self.on_heard(added, patch.end_ms);
            let end = (self.task.heard.len() > before).then_some(self.task.heard.len());
            self.live_decisions.heard(patch.event.clone(), self.task.id, end);
        }
        let held = self.speech.live.as_ref().is_some_and(|c| c.task == self.task.id);
        if held {
            bound.target = TranscriptTarget::Candidate;
            bound.written.clear();
            bound.start = before;
        } else {
            if bound.target == TranscriptTarget::Candidate {
                bound.start = before;
            }
            bound.target = TranscriptTarget::Task;
            bound.written = self.task.heard.get(bound.start..).unwrap_or("").into();
        }
        let end = (!held && self.task.heard.len() > before).then_some(self.task.heard.len());
        self.live_decisions.versioned(patch.event.clone(), self.task.id, end, patch.version);
    }

    pub(super) fn transcript_issue(&self) -> Option<&str> {
        self.speech.rewrite_error.as_deref().filter(|_| self.speech.rewrite_error_task == Some(self.task.id))
    }

    /// Only a new explicit text/PTT submission may use this, never a retry button or an old recording.
    pub(super) fn explicit_transcript_input(&mut self, text: &str) {
        if self.transcript_issue().is_some() && text.chars().any(char::is_alphanumeric) {
            self.speech.rewrite_error = None;
            self.speech.rewrite_error_task = None;
            self.speech.rewrite_wait = None;
            self.task.relay_wait = false;
        }
    }

    pub(super) fn transcript_verdict(&mut self, source: Option<&str>, addressed: f64, actionable: f64) -> bool {
        if let Some(wait) = &self.speech.rewrite_wait {
            if wait.task != self.task.id || self.live_decisions.version_of(source).is_none_or(|got| got < wait.version) {
                return false;
            }
            if addressed < self.cfg.live.gate {
                self.park_transcript_rewrite();
                return false;
            }
            if actionable < self.cfg.live.act_gate {
                return false;
            }
            self.speech.rewrite_wait = None;
            self.speech.rewrite_error = None;
            self.speech.rewrite_error_task = None;
        } else if self.transcript_issue().is_some() {
            if addressed < self.cfg.live.gate || actionable < self.cfg.live.act_gate {
                return false;
            }
            self.speech.rewrite_error = None;
            self.speech.rewrite_error_task = None;
        }
        true
    }

    fn park_transcript_rewrite(&mut self) {
        let Some(wait) = self.speech.rewrite_wait.take() else { return };
        if wait.task != self.task.id {
            return;
        }
        let mut version = wait.version;
        if let Some(bound) = &mut self.speech.transcript
            && bound.task == wait.task
            && bound.turn == wait.turn
        {
            bound.target = TranscriptTarget::Discarded;
            version = version.max(bound.version);
        }
        self.live_decisions.consume_version(version);
        self.task.relay_wait = true;
        self.task.resting = true;
        self.task.silence_looks = SILENCE_LOOKS;
        self.task.unseen = None;
        self.task.waiting = None;
        self.task.again = None;
        self.next.set(None, false);
        self.held = None;
        self.put_off = None;
        self.speech.auto = None;
        let text = t(
            "实时转写改写未获确认，已停止自动执行。请重说完整指令。",
            "The live transcript revision was not confirmed. Automatic work stopped; say the complete instruction again.",
        );
        self.speech.rewrite_error = Some(text.into());
        self.speech.rewrite_error_task = Some(self.task.id);
        ui::note(text);
        self.log.ev("live_rewrite_unconfirmed", json!({"task":self.task.id,"version":version,"automatic_retry":false}));
        self.show_bar();
    }

    pub(super) fn local_app(&mut self, words: &str, explicitly_spoken: bool) -> bool {
        if !explicitly_spoken
            || self.cfg.provider.api != crate::config::Api::Custom
            || self.confirm.is_some()
            || self.paused.is_some()
            || self.acting.is_some()
            || self.session.as_ref().is_none_or(|s| !s.up)
            || self.speech.switching()
            || self.task.steps.iter().any(|s| !s.mark)
            || !self.flights.is_empty()
            || self.transcription_has_failed()
            || self.task.heard.trim() != words.trim()
        {
            return false;
        }
        let Some(name) = crate::start_menu::requested_program(words, &self.speech.programs) else { return false };
        // On the first command the regular model path has not had a chance
        // to load the user's preferences yet. Do not bypass them locally.
        self.look_up_what_is_kept();
        if self.kept.any() {
            return false;
        }
        let Some(frame) = self.picture() else { return false };
        self.task.engaged = true;
        self.spoken_to();
        self.task.named.push(name.clone());
        self.speech.local_open = Some((self.task.id, self.task.heard.len()));
        self.log.ev("local_app", json!({"task":self.task.id,"matched":true}));
        self.dispatch_app(name, frame, Instant::now());
        self.acting.is_some()
    }

    pub(super) fn needs_final_interjection(&self, text: &str) -> bool {
        cfg!(feature = "smart-interruptions") && self.confirm.is_none() && (self.task.engaged || !self.speech.saved.is_empty()) && intervention_prefix(text)
    }

    /// Live can split "先帮我" across deltas. Keep that prefix out of the
    /// previous task's prompt, but keep executing it until a decision arrives.
    pub(super) fn live_fragment(&mut self, source: &Option<String>, text: &str, end_ms: u64) -> bool {
        if !cfg!(feature = "smart-interruptions") {
            return false;
        }
        self.sync_transcript_session();
        self.speech.live_identified |= source.as_ref().is_some_and(|id| !id.is_empty());
        if self.confirm.is_some()
            || self.paused.is_some()
            || Instant::now() < self.deaf_until
            || text.is_empty()
            || !matches!(self.hearing, Hearing::Always { .. })
        {
            return false;
        }
        let now = Instant::now();
        let tail = self.speech.live.take().and_then(|l| {
            if l.task == self.task.id && now.saturating_duration_since(l.last) < open_mic::LINE_GAP { Some(l) }
            else {
                self.keep_incomplete_live_prefix(&l);
                None
            }
        });
        if tail.is_none()
            && (!self.needs_final_interjection(text)
                || self.task.finished.is_none() && now.saturating_duration_since(self.task.last_heard) < open_mic::LINE_GAP)
        {
            return false;
        }
        let mut words = tail.map_or(String::new(), |c| c.words);
        words.push_str(text);
        let command = command(&words);
        if words.len() > 4096
            || !intervention_prefix(&words)
            || !incomplete_intervention(command) && insertion(command).is_none() && !RESUME.contains(&command) && !CLEAR.contains(&command)
        {
            self.speech.switching = None;
            let before = self.task.heard.len();
            self.on_heard(&words, end_ms);
            let end = (self.task.heard.len() > before).then_some(self.task.heard.len());
            self.live_decisions.heard(source.clone(), self.task.id, end);
            return true;
        }
        ui::transcript(&words);
        self.last_voice = now;
        self.live_decisions.heard(source.clone(), self.task.id, None);
        if let Some(Switch::Insert(pending)) = &mut self.speech.switching
            && let Some(request) = insertion(command)
        {
            *pending = request.into();
        }
        self.speech.live = Some(LiveCandidate { words, source: source.clone(), task: self.task.id, last: now, actionable: false });
        true
    }

    pub(super) fn live_verdict(&mut self, event: Option<&str>, addressed: f64, actionable: f64) -> bool {
        let Some(c) = self.speech.live.as_mut() else { return false };
        if c.task != self.task.id || c.source.as_deref() != event && !self.live_decisions.same_version(c.source.as_deref(), event, self.task.id) {
            return true;
        }
        if event.is_some_and(|id| id.is_empty() || id.len() > 256) || event.is_none() && self.speech.live_identified {
            return true;
        }
        if addressed < self.cfg.live.gate {
            self.discard_live_candidate();
        } else {
            c.actionable = actionable >= self.cfg.live.act_gate;
        }
        true
    }

    fn settle_candidate(&mut self, now: Instant) {
        if self.speech.switching.is_some() {
            return;
        }
        let Some(c) = self.speech.live.as_ref() else { return };
        if c.task != self.task.id || self.confirm.is_some() || self.paused.is_some() {
            self.speech.live = None;
            return;
        }
        let elapsed = now.saturating_duration_since(c.last);
        if !c.actionable || incomplete_intervention(command(&c.words)) {
            if elapsed >= Duration::from_secs(3) {
                if let Some(c) = self.speech.live.take() { self.keep_incomplete_live_prefix(&c); }
                self.discard_live_candidate();
            }
            return;
        }
        // This delay applies only to a possible explicit task switch, never to normal words.
        if elapsed < Duration::from_millis(180) {
            return;
        }
        let c = self.speech.live.take().expect("checked above");
        if !self.on_interjection(&c.words, c.last, c.last, false) {
            let before = self.task.heard.len();
            self.on_heard(&c.words, 0);
            self.on_decision(1., 1.);
            if let Some(bound) = &mut self.speech.transcript
                && bound.task == self.task.id
                && bound.target == TranscriptTarget::Candidate
            {
                bound.target = TranscriptTarget::Task;
                bound.start = before;
                bound.written = self.task.heard.get(before..).unwrap_or("").into();
                self.live_decisions.consume_version(bound.version);
            }
        } else if matches!(self.speech.switching, Some(Switch::Insert(_))) {
            // While the old executor reports its partial outcome, further native deltas still
            // belong to this one insertion, not the task being saved.
            self.speech.live = Some(c);
        }
    }

    fn discard_live_candidate(&mut self) {
        self.speech.live = None;
        if let Some(bound) = &mut self.speech.transcript
            && bound.target == TranscriptTarget::Candidate
        {
            bound.target = TranscriptTarget::Discarded;
            self.live_decisions.consume_version(bound.version);
        }
        if matches!(self.speech.switching, Some(Switch::Insert(_))) {
            self.speech.switching = None;
            if self.task.finished.is_some() {
                self.speech.completed(Instant::now());
            } else if self.task.engaged && self.acting.is_none() && self.session.is_some() && self.paused.is_none() && self.confirm.is_none() {
                self.ask("interjection ignored");
            }
        }
    }

    fn keep_incomplete_live_prefix(&mut self, candidate: &LiveCandidate) {
        if candidate.task != self.task.id || self.speech.switching.is_some()
            || !incomplete_intervention(command(&candidate.words)) || !self.can_keep_prefix()
        { return; }
        let before = self.task.heard.len();
        self.take_down_context(&candidate.words,candidate.last,candidate.last,0);
        self.monitor.heard(&candidate.words,Instant::now());
        ui::transcript(&candidate.words);
        if let Some(bound) = &mut self.speech.transcript
            && bound.task == self.task.id && bound.target == TranscriptTarget::Candidate
        {
            bound.target = TranscriptTarget::Task;
            bound.start = before;
            bound.written = self.task.heard.get(before..).unwrap_or("").into();
            self.live_decisions.consume_version(bound.version);
        }
    }

    fn can_keep_prefix(&self) -> bool {
        self.task.engaged && self.task.finished.is_none() && self.confirm.is_none()
            && self.session.is_some() && !self.transcription_has_failed()
    }

    fn keep_asr_prefix(&mut self, candidate: AsrCandidate) {
        if candidate.task == self.task.id && self.can_keep_prefix() {
            self.on_context_words(&crate::transcriber::join(&candidate.words),candidate.began,candidate.ended);
        }
    }
}

impl Flow {
    pub(super) fn switching(&self) -> bool {
        self.switching.is_some() || self.rewrite_wait.is_some() || self.rewrite_error.is_some()
    }

    pub(super) fn completed(&mut self, now: Instant) {
        if !self.saved.is_empty() {
            self.auto = Some(now + Duration::from_millis(400));
        }
    }

    pub(super) fn cancel_pending(&mut self) {
        self.onset = None;
        self.local_open = None;
        self.live = None;
        self.asr = None;
        self.last_insert = None;
        self.switching = None;
        self.rewrite_wait = None;
        self.rewrite_error = None;
        self.rewrite_error_task = None;
        self.auto = None;
    }
}

impl Agent {
    pub(super) fn transcription_has_failed(&self) -> bool {
        self.speech.error.is_some()
    }

    pub(super) fn on_transcription_failed(&mut self, error: &str) {
        if self.transcription_has_failed() {
            return;
        }
        let status = error.to_ascii_lowercase().split_once("http ").and_then(|(_, rest)| rest.get(..3)?.parse::<u16>().ok()).filter(|s| (400..600).contains(s));
        let reason = if let Some(status) = status {
            format!("HTTP {status}")
        } else if error.contains("超时") || error.to_ascii_lowercase().contains("timed out") {
            t("转写超时", "Speech request timed out").into()
        } else {
            t("转写失败", "Transcription failed").into()
        };
        self.speech.cancel_pending();
        self.speech.error = Some(
            reason
                + t(
                    "。请检查听写协议和地址，再重新聆听。未重传录音。",
                    ". Check the speech protocol and address, then restart listening. No recording was resent.",
                ),
        );
        self.reopen = None;
        self.coming = false;
        self.talks.clear();
        self.unwritten = None;
        self.next.set(None, false);
        self.interrupt();
        self.speech.floor = self.counter.saturating_add(1);
        self.take_question();
        self.task.phrase_checked = true;
        self.task.utterance.clear();
        if let Some(session) = self.session.take() {
            self.finish_session(session);
        }
        ui::transcript("");
        self.log.ev("transcription_failed", json!({"http_status":status, "automatic_retry":false}));
        self.show_bar();
    }

    /// Reload just the ears, never the execution service or its credentials. A mode change
    /// needs the application's hotkey setup and should happen after the active task.
    pub(super) fn repaired_speech_config(&self) -> anyhow::Result<Option<Config>> {
        if !self.transcription_has_failed() || self.cfg.settings_file.as_os_str().is_empty() {
            return Ok(None);
        }
        let file = &self.cfg.settings_file;
        let mut cfg = Config::load(file, Some(&self.cfg.provider.name), None)?;
        if let Some(id) = &self.cfg.local_speech {
            cfg.use_local_speech(id)?;
        }
        Ok(Some(cfg.beside(file.parent().unwrap_or_else(|| std::path::Path::new(".")))))
    }

    pub(super) fn reload_failed_transcription(&mut self) -> anyhow::Result<()> {
        let Some(cfg) = self.repaired_speech_config()? else { return Ok(()) };
        let next = crate::hearing(&cfg, &self.vision.http)?;
        anyhow::ensure!(
            matches!((&self.hearing, &next), (Hearing::Open(_), Hearing::Open(_)) | (Hearing::Held(_), Hearing::Held(Some(_)))),
            "Speech mode changed"
        );
        self.hearing = next;
        Ok(())
    }

    pub(super) fn repair_hearing(&mut self) -> bool {
        if self.reload_failed_transcription().is_err() {
            self.speech.error = Some(
                t("请检查听写设置。更换说话方式需先结束当前任务。", "Check your speech settings. Finish this task before changing the listening mode.").into(),
            );
            return false;
        }
        self.speech.error = None;
        self.coming = false;
        true
    }

    pub(super) fn voice_started(&mut self, began: Instant) {
        if self.open_mic() && !self.transcription_has_failed() && began + DEAF >= self.deaf_until {
            self.speech.onset = Some(began);
        }
    }

    pub(super) fn on_interjection(&mut self, text: &str, began: Instant, ended: Instant, more: bool) -> bool {
        if let Some(at) = self.speech.onset.take() {
            self.log.ev("speech_ready", json!({"from_begin_ms":at.elapsed().as_millis() as u64,"from_end_ms":ended.elapsed().as_millis() as u64}));
        }
        if self.transcription_has_failed() && !self.quiet && !self.whole() {
            return true;
        }
        if !cfg!(feature = "smart-interruptions") {
            return false;
        }
        let words = command(text);
        // A complete stop is never appended to a pending insertion or treated as its new goal.
        if phrases::ends_in_stop(words) {
            self.stop_task(SAID_STOP);
            return true;
        }
        if self.confirm.is_some() {
            return false;
        }
        let mut combined = None;
        if matches!(self.hearing, Hearing::Open(_))
            && self.paused.is_none()
            && !self.speech.switching()
            && (self.speech.asr.is_some() || self.needs_final_interjection(words))
        {
            let now = Instant::now();
            let prior = self.speech.asr.take().and_then(|c| {
                if c.task == self.task.id
                    && began.saturating_duration_since(c.ended) <= open_mic::LINE_GAP
                    && now.saturating_duration_since(c.last) < Duration::from_secs(3)
                { Some(c) } else { self.keep_asr_prefix(c); None }
            });
            let mut candidate = prior.unwrap_or(AsrCandidate { words: vec![], task: self.task.id, began, ended, last: now });
            candidate.words.push(text.into());
            candidate.ended = ended;
            candidate.last = now;
            let words = crate::transcriber::join(&candidate.words);
            if words.len() > 4096 {
                self.keep_asr_prefix(candidate);
                return true;
            }
            let control = command(&words);
            if !intervention_prefix(&words)
                || !incomplete_intervention(control) && insertion(control).is_none() && !RESUME.contains(&control) && !CLEAR.contains(&control)
            {
                self.on_regular_words(&words, candidate.began, ended, more);
                return true;
            }
            if more || incomplete_intervention(command(&words)) {
                ui::transcript(&words);
                self.last_voice = now;
                self.speech.asr = Some(candidate);
                return true;
            }
            combined = Some((words, candidate.began));
        }
        let words = command(combined.as_ref().map_or(text, |c| c.0.as_str()));
        let began = combined.as_ref().map_or(began, |c| c.1);
        if !more && !self.speech.saved.is_empty() && RESUME.contains(&words) {
            self.resume_saved_task();
            return true;
        }
        if !more && words == "清空所有任务" {
            self.clear_saved_tasks();
            self.stop_task(SAID_STOP);
            return true;
        }
        if !more && !self.speech.saved.is_empty() && CLEAR.contains(&words) {
            self.clear_saved_tasks();
            return true;
        }
        if self.paused.is_some() || !self.task.engaged && self.speech.saved.is_empty() {
            return false;
        }
        if let Some(Switch::Insert(pending)) = &mut self.speech.switching {
            if let Some(request) = insertion(words) {
                *pending = request.into();
            } else if words.starts_with(pending.as_str()) {
                *pending = words.into();
            } else if !pending.ends_with(words) {
                // Keep separators between segments so a later cumulative
                // snapshot can replace this prefix instead of duplicating it.
                let suffix = text.trim().trim_end_matches(['。', '！', '!', '.']);
                *pending = crate::transcriber::join(&[std::mem::take(pending), suffix.into()]);
            }
            return true;
        }
        let Some(request) = insertion(words) else {
            if let Some((words, began)) = combined {
                self.on_regular_words(&words, began, ended, more);
                return true;
            }
            return false;
        };
        if self.speech.last_insert.as_ref().is_some_and(|(at, prior)| began <= *at + Duration::from_millis(800) && prior == request) {
            return true;
        }
        if self.task.finished.is_none()
            && (self.task.heard.trim().eq_ignore_ascii_case(request)
                || self.speech.inserted.as_ref().is_some_and(|(task, prior)| *task == self.task.id && prior.eq_ignore_ascii_case(request)))
        {
            if let Some((words, began)) = combined {
                self.on_regular_words(&words, began, ended, more);
                return true;
            }
            return false;
        }
        if self.task.engaged && self.task.finished.is_none() && self.speech.saved.len() >= 8 {
            ui::note(t("已保留 8 个任务，请先继续或清空。", "Eight tasks saved. Resume or clear them first."));
            return true;
        }
        self.speech.last_insert = Some((ended, request.into()));
        ui::transcript(combined.as_ref().map_or(text, |c| c.0.as_str()));
        self.queue_switch(Switch::Insert(request.to_owned()));
        true
    }

    pub(super) fn clear_saved_tasks(&mut self) {
        self.park_transcript_rewrite();
        let issue = self.speech.rewrite_error.take();
        let issue_task = self.speech.rewrite_error_task;
        self.speech.cancel_pending();
        self.speech.rewrite_error = issue;
        self.speech.rewrite_error_task = issue_task;
        self.speech.saved.clear();
        self.log.ev("saved_tasks_cleared", json!({}));
        self.show_bar();
    }

    pub(super) fn resume_saved_task(&mut self) {
        if self.speech.saved.is_empty() || self.confirm.is_some() || self.transcription_has_failed() || self.session.is_none() {
            return;
        }
        self.queue_switch(Switch::Resume);
    }

    fn queue_switch(&mut self, switch: Switch) {
        self.park_transcript_rewrite();
        self.speech.auto = None;
        self.speech.rewrite_wait = None;
        self.speech.switching = Some(switch);
        self.next.set(None, false);
        self.interrupt();
        self.speech.floor = self.counter.saturating_add(1);
        // Keep identified event tombstones: a replay cannot be rebound to the next task.
        self.speech.live = None;
        self.speech.local_open = None;
    }

    pub(super) fn poll_interjection(&mut self, now: Instant) -> bool {
        if self.speech.rewrite_wait.as_ref().is_some_and(|wait| now >= wait.until) {
            self.park_transcript_rewrite();
        }
        if !cfg!(feature = "smart-interruptions") {
            return false;
        }
        // Native Live stop words use the original utterance parser. Give that parser its
        // normal settling time before a queued insertion can change the active task.
        if self.speech.switching() && self.confirm.is_none() && !self.task.phrase_checked && phrases::is_stop(&self.task.utterance) {
            if now.saturating_duration_since(self.task.last_heard) >= PHRASE_SETTLED {
                self.stop_task(SAID_STOP);
            }
            return true;
        }
        if self.speech.asr.as_ref().is_some_and(|c| c.task != self.task.id || now.saturating_duration_since(c.last) >= Duration::from_secs(3)) {
            if let Some(candidate) = self.speech.asr.take() { self.keep_asr_prefix(candidate); }
        }
        self.settle_candidate(now);
        if self.speech.switching.is_none() && !self.speech.saved.is_empty() && self.speech.auto.is_some_and(|when| now >= when)
            && self.task.finished.is_some() && self.acting.is_none() && self.confirm.is_none() && self.flights.is_empty()
            // Compare the actual speech covered by the completed task, not a
            // wall-clock race between the final transcription and the model.
            && self.speech.live.is_none() && self.speech.asr.is_none() && self.task.heard.len() == self.task.over.0
            && now.saturating_duration_since(self.last_voice) >= Duration::from_millis(self.cfg.live.pause_ms) && self.paused.is_none()
            && self.session.is_some() && !self.speaking() && !self.listening() && !self.transcription_has_failed()
            && !(matches!(self.hearing, Hearing::Always { .. }) && self.monitor.voice())
        {
            self.queue_switch(Switch::Resume);
        }
        if self.speech.switching.is_none() {
            return false;
        }
        if self.confirm.is_some() || self.paused.is_some() || self.session.is_none() {
            self.speech.cancel_pending();
            return false;
        }
        if self.acting.is_some() {
            return true;
        }
        if let Some(c) = &self.speech.live
            && !c.actionable
        {
            if now.saturating_duration_since(c.last) < Duration::from_secs(3) {
                return true;
            }
            self.discard_live_candidate();
            return false;
        }
        let change = self.speech.switching.take().expect("pending switch");
        self.speech.live = None;
        self.speech.asr = None;
        // An executor reporting partial input gets here first. Never repeat its queue.
        self.begin_anew("voice task switch");
        self.sharp = false;
        self.closer = None;
        self.filmed = None;
        self.before_click = None;
        self.halted = false;
        self.stopped = false;
        self.tails.clear();
        self.next.set(None, false);
        let id = self.next_id();
        match change {
            Switch::Insert(request) => {
                let label = self.name.clone().unwrap_or_else(|| clip(&self.task.heard, 32));
                let next = Task::new(id, self.whole());
                let mut task = std::mem::replace(&mut self.task, next);
                task.waiting = None;
                task.back.clear();
                if task.engaged && task.finished.is_none() {
                    let inserted = self.speech.inserted.take().filter(|(id, _)| *id == task.id).map(|(_, request)| request);
                    let rewrite_error = self.speech.rewrite_error.take().filter(|_| self.speech.rewrite_error_task == Some(task.id));
                    self.speech.rewrite_error_task = None;
                    self.speech.saved.push(Saved { label, task, name: self.name.take(), inserted, rewrite_error });
                    self.log.ev("task_suspended", json!({"saved":self.speech.saved.len()}));
                } else {
                    self.name = None;
                    self.speech.rewrite_error = None;
                    self.speech.rewrite_error_task = None;
                    self.remember(task, false);
                }
                self.speech.inserted = Some((self.task.id, request.clone()));
                self.take_down(&request, now, now, 0);
                if let Some(bound) = &mut self.speech.transcript
                    && bound.target == TranscriptTarget::Candidate
                    && insertion(command(&bound.raw)) == Some(request.as_str())
                {
                    // Only this explicitly committed candidate follows the switch. Its old IDs
                    // remain consumed; subsequent source versions may supplement the new task.
                    bound.task = self.task.id;
                    bound.start = 0;
                    bound.written = request.clone();
                    bound.stripped = true;
                    bound.target = TranscriptTarget::Task;
                    bound.fence = self.live_decisions.cut_epoch();
                    self.live_decisions.consume_version(bound.version);
                }
                if !self.local_app(&request, !self.speaking()) {
                    self.on_decision(1., 1.);
                }
            }
            Switch::Resume => {
                let Some(saved) = self.speech.saved.pop() else { return false };
                let prior = std::mem::replace(&mut self.task, saved.task);
                self.remember(prior, false);
                self.name = saved.name;
                self.task.id = id;
                self.speech.inserted = saved.inserted.map(|request| (id, request));
                self.speech.rewrite_error = saved.rewrite_error;
                self.speech.rewrite_error_task = self.speech.rewrite_error.as_ref().map(|_| id);
                self.task.finished = None;
                self.task.touched = now;
                self.task.utterance.clear();
                self.task.phrase_checked = true;
                self.task.engaged = true;
                self.task.resting = false;
                self.task.step = false;
                self.task.open = false;
                self.log.ev("task_resumed", json!({"task":id,"saved":self.speech.saved.len()}));
                self.ask("resumed task");
            }
        }
        self.show_bar();
        true
    }
}

fn insertion(words: &str) -> Option<&str> {
    let (prefix, tail) = insertion_tail(words)?;
    if tail.is_empty()
        || ["不要", "别", "继续", "确认", "改成", "改为", "把这个", "把那个", "这个", "那个"].iter().any(|p| tail.starts_with(p))
        || phrases::is_stop(tail)
    {
        return None;
    }
    let request = match prefix {
        "先打开" => &words["先".len()..],
        "first open " => &words["first ".len()..],
        _ => tail,
    };
    // A deliberate “insert a task” command need not use a verb on our
    // list. Ordinary “first…” is ambiguous and still needs a clear action.
    let explicit = matches!(prefix, "插个任务" | "插一件事" | "临时任务" | "插个队" | "before that, ");
    let rest = match ACTIONS.iter().find_map(|action| request.strip_prefix(action)) {
        Some(rest) => rest.trim_start(),
        None if explicit && request.chars().filter(|c| c.is_alphanumeric()).count() >= 2 => request,
        None => return None,
    };
    if !rest.chars().any(char::is_alphanumeric)
        || ["这个", "那个", "当前", "刚才", "原来", "之前", "它", "this", "it", "current", "same"].iter().any(|p| rest.starts_with(p))
    {
        return None;
    }
    Some(request)
}
