//! Synthetic Live input and an inert executor channel; no microphone, desktop input or provider requests.
use super::*;
use crate::live_stream::{Decision, Text};
use crate::voice_intent::{Decision as Route, Intent};

fn live(name: &str) -> Rig {
    let mut r = rig(name);
    r.a.cfg.model.quick = false;
    r.a.deaf_until -= Duration::from_secs(60);
    r
}

fn text(revision: u64, turn: u64, words: &str, complete: bool) -> Text {
    Text { revision, turn, text: words.into(), complete, end_ms: revision * 100 }
}

fn heard(r: &mut Rig, revision: u64, turn: u64, words: &str, complete: bool) -> Text {
    let text = text(revision, turn, words, complete);
    r.a.on_listen(ListenEv::LiveText(text.clone()));
    text
}

fn decide(r: &mut Rig, text: Text, intent: Intent, actionable: f64) {
    r.a.on_listen(ListenEv::LiveDecision(Decision { text, addressed: 0.99, actionable, think: false,
        route: Some(Route { intent, confidence: 0.99 }), app: None }));
    pump(r, 500);
}

fn pump(r: &mut Rig, ms: u64) {
    r.a.poll_live_at(Instant::now() + Duration::from_millis(ms));
    r.a.store.push(flat(1920, 1080, 201));
    r.a.on_tick();
}

#[tokio::test]
async fn an_explicit_first_step_starts_before_the_utterance_ends() {
    let mut r = live("live-first-step");
    let incomplete = heard(&mut r, 1, 1, "帮我打开", false);
    decide(&mut r, incomplete, Intent::Update, 0.0);
    pump(&mut r, 2000);
    assert!(r.a.flights.is_empty() && r.presses().is_empty());
    let ready = heard(&mut r, 2, 1, "帮我打开QQ", false);
    decide(&mut r, ready, Intent::Update, 0.99);
    let first = r.flight();
    r.reply(first, Action::OpenApp { name: "QQ".into() });
    assert_eq!(r.presses().len(), 1);
    assert!(r.a.coming && r.a.incremental.first_action_ms.is_some());
    assert_eq!(r.a.suspended_tasks(), 0);
}

#[tokio::test]
async fn continued_details_share_one_task_and_do_not_cancel_a_running_step() {
    let mut r = live("live-details");
    let first = heard(&mut r, 1, 1, "打开QQ", false);
    decide(&mut r, first, Intent::Update, 0.99);
    let id = r.a.task.id;
    let flight = r.flight();
    r.reply(flight, Action::OpenApp { name: "QQ".into() });
    r.presses();
    let generation = r.a.generation.load(Ordering::Relaxed);
    let next = heard(&mut r, 2, 1, "打开QQ，找到张三", false);
    assert_eq!(r.a.generation.load(Ordering::Relaxed), generation);
    decide(&mut r, next, Intent::Temporary, 0.99);
    assert_eq!((r.a.task.id, r.a.suspended_tasks()), (id, 0));
    assert_eq!(r.a.task.heard, "打开QQ，找到张三");
    r.hands_done(true);
    pump(&mut r, 150);
    assert_eq!(r.a.task.id, id);
    assert!(r.a.acting.is_none());
    let next = r.flight();
    assert_eq!(r.a.flights[&next].known.voice_version, r.a.incremental.version);
}

#[tokio::test]
async fn duplicate_decisions_and_old_model_answers_cannot_repeat_work() {
    let mut r = live("live-old-answer");
    let first = heard(&mut r, 1, 1, "打开QQ", false);
    decide(&mut r, first.clone(), Intent::Update, 0.99);
    let old = r.flight();
    let newest = heard(&mut r, 2, 1, "打开QQ，找到张三", false);
    decide(&mut r, newest.clone(), Intent::Update, 0.99);
    let current = r.flight();
    r.reply(old, Action::OpenApp { name: "QQ".into() });
    decide(&mut r, first, Intent::Update, 0.99);
    decide(&mut r, newest, Intent::Update, 0.99);
    assert_eq!(r.flight(), current);
    assert!(r.presses().is_empty());
    assert_eq!((r.a.task.heard.as_str(), r.a.suspended_tasks()), ("打开QQ，找到张三", 0));
}

#[tokio::test]
async fn equal_length_asr_rewrites_invalidate_the_old_target() {
    let mut r = live("live-rewrite");
    let first = heard(&mut r, 1, 1, "打开QQ", false);
    decide(&mut r, first, Intent::Update, 0.99);
    let old = r.flight();
    let change = heard(&mut r, 2, 1, "打开微信", false);
    decide(&mut r, change, Intent::Update, 0.99);
    r.reply(old, Action::OpenApp { name: "QQ".into() });
    assert_eq!(r.a.task.heard, "打开微信");
    assert!(r.presses().is_empty());
    let current = r.flight();
    r.reply(current, Action::OpenApp { name: "微信".into() });
    assert_eq!(r.presses().len(), 1);
}

#[tokio::test]
async fn a_correction_records_partial_input_before_continuing_the_same_task() {
    let mut r = live("live-partial-typing");
    let first = heard(&mut r, 1, 1, "输入一二三四五六", true);
    decide(&mut r, first, Intent::Update, 0.99);
    let task = r.a.task.id;
    let flight = r.flight();
    r.reply(flight, Action::Type { text: "一二三四五六".into() });
    let step = r.a.acting.as_ref().unwrap().running.unwrap();
    r.presses();
    let generation = r.a.generation.load(Ordering::Relaxed);
    let correction = heard(&mut r, 2, 2, "不对，改成甲乙", true);
    assert!(r.a.generation.load(Ordering::Relaxed) > generation);
    decide(&mut r, correction, Intent::Update, 0.99);
    assert!(r.a.speech_held());
    r.a.on_executed(Outcome { step, kind: Kind::Aborted { typed: 3 }, hurried: false, rested: false, drifted: false, started: None, acted: Instant::now() });
    pump(&mut r, 150);
    assert_eq!(r.a.task.id, task);
    assert!(r.a.task.heard.contains("改成甲乙"));
    assert!(r.a.task.steps.iter().any(|s| s.result.contains("3 characters")));
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn explicit_temporary_tasks_resume_only_after_input_has_settled() {
    let mut r = live("live-temporary");
    let first = heard(&mut r, 1, 1, "整理文件", true);
    decide(&mut r, first, Intent::Update, 0.99);
    let next = heard(&mut r, 2, 2, "先帮我打开QQ，等会继续", true);
    decide(&mut r, next, Intent::Temporary, 0.99);
    assert_eq!(r.a.suspended_tasks(), 1);
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    r.a.task.finished = Some(Instant::now() - Duration::from_secs(1));
    let newer = heard(&mut r, 3, 3, "还要", false);
    pump(&mut r, 2000);
    assert_eq!(r.a.suspended_tasks(), 1, "unfinished new speech must not trigger a return");
    r.a.on_listen(ListenEv::LiveDecision(Decision { text: newer, addressed: 0.1, actionable: 0.0, think: false, route: None, app: None }));
    pump(&mut r, 2000);
    assert_eq!(r.a.suspended_tasks(), 0);
    assert_eq!(r.a.task.heard, "整理文件");
}

#[tokio::test]
async fn weak_or_implicit_temporary_classification_never_grows_the_stack() {
    let mut r = live("live-no-queue");
    for (i, words) in ["打开QQ", "找到张三", "把内容再短一点", "告诉我进度"].into_iter().enumerate() {
        let t = heard(&mut r, i as u64 + 1, i as u64 + 1, words, true);
        decide(&mut r, t, Intent::Temporary, 0.99);
    }
    assert_eq!(r.a.suspended_tasks(), 0);
}

#[tokio::test]
async fn an_already_requested_app_can_open_while_the_next_detail_is_still_unfinished() {
    let mut r = live("live-stable-step");
    let first = heard(&mut r, 1, 1, "打开QQ", false);
    decide(&mut r, first, Intent::Update, 0.99);
    let flight = r.flight();
    heard(&mut r, 2, 1, "打开QQ，然后找到", false);
    r.reply(flight, Action::OpenApp { name: "QQ".into() });
    assert_eq!(r.presses().len(), 1, "unfinished follow-up must not cancel the clear first step");
    assert_eq!(r.a.task.heard, "打开QQ", "uncommitted details are not guessed");
}

#[tokio::test]
async fn an_older_stable_prefix_can_start_but_a_negated_prefix_cannot() {
    let mut r = live("live-stable-prefix");
    let first = heard(&mut r, 1, 1, "打开QQ", false);
    heard(&mut r, 2, 1, "打开QQ，然后找到", false);
    decide(&mut r, first.clone(), Intent::Update, 0.99);
    assert_eq!(r.a.task.heard, "打开QQ");
    heard(&mut r, 3, 1, "打开QQ，不对，改成微信", false);
    decide(&mut r, first, Intent::Update, 0.99);
    assert!(r.a.flights.is_empty() && r.presses().is_empty());
    assert!(r.a.speech_held());
}

#[tokio::test]
async fn clicks_and_message_contents_wait_for_speech_to_settle_and_are_replanned() {
    let mut r = live("live-defer-mutation");
    let first = heard(&mut r, 1, 1, "在聊天框输入明天下午", false);
    decide(&mut r, first, Intent::Update, 0.99);
    let old = r.flight();
    r.reply(old, Action::Type { text: "明天下午".into() });
    assert!(r.presses().is_empty());
    let correction = heard(&mut r, 2, 1, "在聊天框输入明天下午，不对，是后天下午", true);
    decide(&mut r, correction, Intent::Update, 0.99);
    let newest = r.flight();
    r.reply(old, Action::Type { text: "明天下午".into() });
    assert_eq!(r.flight(), newest, "late stale typing cannot cancel a new request");
    r.reply(newest, Action::Type { text: "后天下午".into() });
    let jobs = r.presses();
    assert_eq!(jobs.len(), 1);
    assert!(jobs[0].contains("后天下午"));
}

#[tokio::test]
async fn explicit_temporary_requests_inside_one_long_utterance_save_only_the_original_goal() {
    let mut r = live("live-same-turn-temporary");
    let first = heard(&mut r, 1, 1, "整理文件", false);
    decide(&mut r, first, Intent::Update, 0.99);
    let temporary = heard(&mut r, 2, 1, "整理文件，先帮我打开QQ，等会继续", true);
    decide(&mut r, temporary, Intent::Temporary, 0.99);
    assert_eq!(r.a.suspended_tasks(), 1);
    assert_eq!(r.a.saved_task_titles(), vec!["整理文件"]);
    assert!(!r.a.task.heard.starts_with("整理文件"));
    let tail = heard(&mut r, 3, 1, "整理文件，先帮我打开QQ，等会继续，找到张三", true);
    decide(&mut r, tail, Intent::Temporary, 0.99);
    assert_eq!(r.a.suspended_tasks(), 1, "a temporary task's tail cannot create another copy");
}

#[tokio::test]
async fn nested_live_tasks_resume_in_order_and_keep_the_saved_limit() {
    let mut r = live("live-nested-limit");
    let first = heard(&mut r, 1, 1, "整理文件", true);
    decide(&mut r, first, Intent::Update, 0.99);
    for i in 2..=9 {
        let t = heard(&mut r, i, i, &format!("临时处理任务{i}"), true);
        decide(&mut r, t, Intent::Temporary, 0.99);
    }
    assert_eq!(r.a.suspended_tasks(), 8);
    let overflow = heard(&mut r, 10, 10, "临时处理超限任务", true);
    decide(&mut r, overflow, Intent::Temporary, 0.99);
    assert_eq!(r.a.suspended_tasks(), 8);
    assert!(r.a.speech_held());
    assert_eq!(r.a.task.heard, "临时处理任务9");
    r.a.on(Ev::ResumeTask);
    pump(&mut r, 1000);
    assert_eq!(r.a.task.heard, "临时处理任务8");
    assert_eq!(r.a.suspended_tasks(), 8, "explicit return preserves the unfinished outgoing task");
}

#[tokio::test]
async fn a_pending_confirmation_is_never_inherited_by_a_correction_or_return() {
    let mut r = live("live-new-confirmation");
    r.a.opts.execute = false;
    let first = heard(&mut r, 1, 1, "发送消息给张三", true);
    decide(&mut r, first, Intent::Update, 0.99);
    let old = r.flight();
    r.reply(old, Action::AskConfirm { what: "发送消息给张三".into() });
    assert!(r.a.confirm.is_some());
    let change = heard(&mut r, 2, 2, "不对，改成李四", true);
    decide(&mut r, change, Intent::Update, 0.99);
    assert!(r.a.confirm.is_none());
    assert!(r.a.task.steps.iter().any(|s| s.result.contains("not authorized")));
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn disconnect_fences_execution_and_reconnect_requires_new_speech() {
    let mut r = live("live-disconnect");
    let first = heard(&mut r, 1, 1, "打开QQ", false);
    decide(&mut r, first.clone(), Intent::Update, 0.99);
    let old = r.flight();
    r.a.live_connection(false);
    r.a.live_connection(true);
    decide(&mut r, first, Intent::Update, 0.99);
    r.reply(old, Action::OpenApp { name: "QQ".into() });
    assert!(r.presses().is_empty() && r.a.speech_held());
    let fresh = heard(&mut r, 1, 1, "改成打开微信", true);
    decide(&mut r, fresh, Intent::Update, 0.99);
    assert!(!r.a.speech_held());
}

#[tokio::test]
async fn stopping_discards_late_speech_and_clear_does_not_run_saved_work() {
    let mut r = live("live-stop-clear");
    let first = heard(&mut r, 1, 1, "整理文件", true);
    decide(&mut r, first, Intent::Update, 0.99);
    let next = heard(&mut r, 2, 2, "先帮我打开QQ", true);
    decide(&mut r, next, Intent::Temporary, 0.99);
    let old = r.flight();
    r.a.on(Ev::ClearTasks);
    let late = heard(&mut r, 3, 2, "先帮我打开QQ，找到张三", true);
    decide(&mut r, late, Intent::Temporary, 0.99);
    r.reply(old, Action::OpenApp { name: "QQ".into() });
    assert_eq!(r.a.suspended_tasks(), 0);
    assert!(r.presses().is_empty() && r.a.session.is_none());
}

#[tokio::test]
async fn live_app_suggestions_use_the_same_version_and_cannot_open_a_stale_target() {
    let mut r = live("live-app-fast");
    if let Hearing::Always { live, .. } = &mut r.a.hearing { live.apps = Arc::new(vec!["QQ".into(), "微信".into()]); }
    let first = heard(&mut r, 1, 1, "打开QQ", false);
    r.a.on_listen(ListenEv::LiveDecision(Decision { text: first, addressed: 0.99, actionable: 0.99, think: false,
        route: Some(Route { intent: Intent::Update, confidence: 0.99 }), app: Some(("QQ".into(), 0.99)) }));
    pump(&mut r, 500);
    assert_eq!(r.presses().len(), 1, "Live's explicit app suggestion retains the quick path");
    let old_generation = r.a.generation.load(Ordering::Relaxed);
    heard(&mut r, 2, 1, "打开QQ，不对，是微信", false);
    assert!(r.a.generation.load(Ordering::Relaxed) > old_generation);
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn same_length_replacements_and_request_bursts_retire_old_versions_without_flooding() {
    let mut r = live("live-burst");
    let first = heard(&mut r, 1, 1, "打开微信", false);
    decide(&mut r, first, Intent::Update, 0.99);
    let old = r.flight();
    let change = heard(&mut r, 2, 1, "打开钉钉", false);
    decide(&mut r, change, Intent::Update, 0.99);
    r.reply(old, Action::OpenApp { name: "微信".into() });
    assert_eq!(r.a.task.heard, "打开钉钉");
    let before = r.a.counter;
    for i in 3..40 {
        let t = heard(&mut r, i, 1, &format!("打开钉钉{}", "啊".repeat(i as usize)), false);
        r.a.on_listen(ListenEv::LiveDecision(Decision { text: t, addressed: 0.99, actionable: 0.99, think: false,
            route: Some(Route { intent: Intent::Update, confidence: 0.99 }), app: None }));
        r.a.poll_live_at(Instant::now());
    }
    assert_eq!(r.a.counter, before, "token bursts are coalesced before another execution request");
    r.a.poll_live_at(Instant::now() + Duration::from_millis(150));
    assert_eq!(r.a.counter, before, "the dispatch interval still applies after the debounce");
    pump(&mut r, 500);
    assert!(r.a.flights.values().filter(|f| !f.quick && !f.used).count() <= 1);
    assert_eq!(r.a.suspended_tasks(), 0);
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn negative_background_and_low_confidence_decisions_do_not_create_tasks() {
    let mut r = live("live-conservative");
    let t = heard(&mut r, 1, 1, "不要打开QQ", true);
    r.a.on_listen(ListenEv::LiveDecision(Decision { text: t, addressed: 0.99, actionable: 0.0, think: false,
        route: Some(Route { intent: Intent::Update, confidence: 0.99 }), app: None }));
    pump(&mut r, 1000);
    assert!(r.presses().is_empty() && r.a.flights.is_empty());
    let t = heard(&mut r, 2, 2, "电视剧里面说先打开门", true);
    r.a.on_listen(ListenEv::LiveDecision(Decision { text: t, addressed: 0.1, actionable: 0.99, think: false,
        route: Some(Route { intent: Intent::Ignore, confidence: 0.99 }), app: None }));
    pump(&mut r, 1000);
    let t = heard(&mut r, 3, 3, "先帮我看看那个", true);
    r.a.on_listen(ListenEv::LiveDecision(Decision { text: t, addressed: 0.99, actionable: 0.99, think: false,
        route: Some(Route { intent: Intent::Temporary, confidence: 0.5 }), app: None }));
    pump(&mut r, 1000);
    assert_eq!(r.a.suspended_tasks(), 0);
    assert!(r.presses().is_empty() && r.a.flights.is_empty());
    assert!(r.a.speech_held(), "uncertain intent stays paused for clarification");
}

#[tokio::test]
async fn typing_supersedes_pending_live_speech_and_its_late_decision() {
    let mut r = live("live-typed-override");
    let partial = heard(&mut r, 1, 1, "帮我打开", false);
    assert!(r.a.speech_held());
    r.a.on_typed(crate::console_input::Typed::Line("打开微信".into()));
    pump(&mut r, 1000);
    decide(&mut r, partial, Intent::Update, 0.99);
    assert!(!r.a.speech_held());
    assert!(r.a.task.heard.contains("打开微信"));
    assert!(!r.a.task.heard.contains("帮我打开"));
}
