//! Both editions receive the same inputs; the point of comparison is the policy,
//! not microphone timing or a live service. The Rig never sends desktop input.
use super::*;

fn active(name: &str) -> Rig {
    let mut r = rig(name);
    r.a.cfg.model.quick = false;
    r.a.cfg.model.max_parallel = 1;
    r.a.deaf_until -= Duration::from_secs(10);
    r.hear("整理文档", 1., 1.);
    r
}

#[tokio::test]
async fn slow_picture_preparation_never_starts_a_second_inference() {
    let mut r = active("prepare-before-hedge");
    let id = r.flight();
    let f = r.a.flights.get_mut(&id).unwrap();
    f.t0 -= Duration::from_secs(15);
    f.heard_of = f.t0;
    assert!(!r.a.let_hang(Duration::from_secs(1)));
    r.a.on_model(id, (1920, 1080), ModelEv::Prepared(Instant::now()));
    assert!(!r.a.let_hang(Duration::from_secs(1)));
    assert_eq!(r.questions(), 1);
}

#[tokio::test]
async fn no_extra_call_for_an_unchanged_silent_observation() {
    let mut r = active("timer-not-speech");
    let id = r.flight();
    r.a.ask("silence");
    assert!(!r.a.dirty);
    r.answers(id, vec![Action::Done]);
    assert!(r.a.flights.is_empty());
    r.hear("还要按照时间排序", 1., 1.);
    assert_eq!(r.questions(), 1, "real new words still wake the assistant");
}

#[tokio::test]
async fn both_builds_keep_running_during_speech_and_ordinary_additions() {
    let mut r = active("flow-ordinary");
    let n = r.a.generation.load(Ordering::Relaxed);
    let id = r.flight();
    r.a.on_listen(ListenEv::SpeechStarted { began: Instant::now() });
    assert!(r.a.flights.contains_key(&id));
    r.reply(id, click(180, 240));
    let step = r.a.acting.as_ref().unwrap().running;
    assert!(step.is_some());
    r.a.on_heard("然后按时间排序", 0);
    assert_eq!(r.a.generation.load(Ordering::Relaxed), n);
    assert_eq!(r.a.acting.as_ref().unwrap().running, step);
    assert!(r.a.speech.saved.is_empty());
    assert_eq!(r.presses(), ["click(180, 240)"]);
}

#[tokio::test]
async fn explicit_insert_switches_only_in_b_and_keeps_partial_input() {
    let mut r = active("flow-insert");
    let previous = r.a.task.id;
    let id = r.flight();
    r.reply(id, text("ABCDE"));
    r.reply(id, key("enter"));
    let _ = r.presses();
    let now = Instant::now();
    let inserted = r.a.on_interjection("先帮我查看日历", now, now, false);
    assert_eq!(inserted, cfg!(feature = "smart-interruptions"));
    if !inserted {
        assert_eq!(previous, r.a.task.id);
        assert!(!r.a.speech.switching() && r.a.speech.saved.is_empty());
        return;
    }
    assert!(r.a.poll_interjection(now));
    assert_eq!(r.a.task.id, previous, "don't switch until the executor has reported");
    r.executor(Kind::Aborted { typed: 2 }, false);
    assert!(r.a.poll_interjection(Instant::now()));
    assert_ne!(r.a.task.id, previous);
    assert_eq!(r.a.task.heard, "查看日历");
    assert_eq!(r.a.speech.saved.len(), 1);
    assert!(r.presses().is_empty(), "never press Enter from a retired plan");
    r.reply(id, click(800, 800));
    assert!(r.presses().is_empty(), "late model events are inert");
    assert!(r.a.on_interjection("先帮我查看日历", now, now, false));
    assert!(!r.a.speech.switching(), "a duplicate cannot push another task");
    let temp = r.flight();
    r.answers(temp, vec![Action::Done]);
    assert!(r.a.task.finished.is_some());
    assert!(r.a.poll_interjection(Instant::now() + Duration::from_secs(2)));
    assert_eq!(r.a.task.heard, "整理文档");
    assert_eq!(r.asked(), Some("resumed task"));
    assert!(r.a.task.steps.iter().any(|s| s.result.contains("after 2 characters")));
    assert!(r.presses().is_empty());
    assert!(r.a.speech.saved.is_empty());
}

#[tokio::test]
async fn an_explicit_stop_never_auto_resumes_a_saved_task() {
    if !cfg!(feature = "smart-interruptions") {
        return;
    }
    let mut r = active("flow-halt");
    let now = Instant::now();
    assert!(r.a.on_interjection("插个任务，查看时钟", now, now, false));
    r.a.poll_interjection(now);
    assert_eq!(r.a.speech.saved.len(), 1);
    let temp = r.flight();
    r.answers(temp, vec![Action::Done]);
    r.a.on_guard(GuardEv::Stop);
    assert!(!r.a.poll_interjection(now + Duration::from_secs(10)));
    assert!(r.a.flights.is_empty() && r.presses().is_empty());
    r.a.clear_saved_tasks();
    assert!(r.a.speech.saved.is_empty());
}

#[tokio::test]
async fn an_ignored_live_interjection_never_blocks_or_replaces_the_task() {
    let mut r = active("flow-ignore");
    r.a.task.last_heard -= Duration::from_secs(5);
    let id = r.flight();
    for (event, text) in [("x", "先"), ("y", "帮我"), ("z", "查看日历")] {
        r.a.on_listen(ListenEv::Heard { event: Some(event.into()), text: text.into(), end_ms: 0 });
    }
    r.a.on_listen(ListenEv::Decision { source: Some("x".into()), addressed: 1., actionable: 1., think: false });
    r.a.on_listen(ListenEv::Decision { source: Some("z".into()), addressed: 0., actionable: 0., think: false });
    r.a.poll_interjection(Instant::now() + Duration::from_secs(2));
    assert!(!r.a.speech.switching() && r.a.speech.saved.is_empty());
    assert!(r.a.flights.contains_key(&id));
    if cfg!(feature = "smart-interruptions") {
        assert_eq!(r.a.task.heard, "整理文档");
    }
}

#[tokio::test]
async fn the_local_fast_path_is_not_tied_to_any_particular_app() {
    let mut r = rig("local-explicit-app");
    r.a.hearing = Hearing::Held(None);
    r.a.cfg.provider.api = crate::config::Api::Custom;
    r.a.cfg.model.quick = false;
    r.a.set_programs(vec!["Field Lab 75".into()]);
    r.a.on(Ev::Typed(crate::console_input::Typed::Line("打开 Field Lab 75".into())));
    assert_eq!(r.presses(), [r#"open_app("Field Lab 75")"#]);
    r.hands_done(true);
    assert!(r.a.task.finished.is_some());
    assert!(r.a.flights.is_empty());
}

#[tokio::test]
async fn speaker_errors_release_capture_and_leave_old_requests_inert() {
    let mut r = active("flow-asr-error");
    let id = r.flight();
    r.a.on_listen(ListenEv::TranscriptionFailed("HTTP 503".into()));
    assert!(r.a.session.is_none() && r.a.reopen.is_none() && r.a.face().voice_error.unwrap().contains("503"));
    r.reply(id, click(12, 20));
    r.a.on(Ev::Listen(1, ListenEv::Words { text: "迟到".into(), began: Instant::now(), ended: Instant::now(), more: false }));
    assert!(r.presses().is_empty() && r.a.flights.is_empty());
    assert_eq!(r.a.task.heard, "整理文档");
}

fn with_asr(mut r: Rig) -> Rig {
    r.a.hearing = Hearing::Open(Arc::new(
        crate::transcriber::Transcriber::new(crate::transcriber::tests::to(crate::config::Api::OpenAi, "http://127.0.0.1:9/"), Key::fake("synthetic")).unwrap(),
    ));
    r
}

#[tokio::test]
async fn a_complete_spoken_stop_cancels_an_insertion_waiting_for_the_executor() {
    let mut r = with_asr(active("flow-pending-spoken-stop"));
    let id = r.flight();
    r.reply(id, text("ABCDE"));
    r.reply(id, key("enter"));
    let _ = r.presses();
    let now = Instant::now();
    let intercepted = r.a.on_interjection("先帮我查看日历", now, now, false);
    assert_eq!(intercepted, cfg!(feature = "smart-interruptions"));
    if !intercepted {
        return;
    }
    assert!(r.a.speech.switching());
    r.a.on_words("停止。", now, now, false);
    assert!(!r.a.speech.switching());
    assert!(r.a.speech.saved.is_empty());
    assert!(r.a.task.heard.is_empty() && r.a.stopped);
    assert!(!r.a.poll_interjection(now + Duration::from_secs(5)));
    r.reply(id, click(800, 800));
    assert!(r.presses().is_empty(), "a canceled insertion must never issue its queued input");
}

#[tokio::test]
async fn a_native_stop_settles_before_a_waiting_task_switch_can_run() {
    if !cfg!(feature = "smart-interruptions") {
        return;
    }
    let mut r = active("flow-native-stop-priority");
    let now = Instant::now();
    assert!(r.a.on_interjection("先帮我查看日历", now, now, false));
    r.a.task.last_heard -= Duration::from_secs(2);
    r.a.on_heard("停止", 0);
    let heard = r.a.task.last_heard;
    assert!(r.a.poll_interjection(heard + Duration::from_millis(100)));
    assert!(r.a.speech.switching() && r.a.speech.saved.is_empty());
    assert!(r.a.poll_interjection(heard + PHRASE_SETTLED));
    assert!(!r.a.speech.switching() && r.a.speech.saved.is_empty());
    assert!(r.a.task.heard.is_empty() && r.a.stopped);
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn confirmation_keeps_its_original_route_while_a_full_stop_can_cancel_it() {
    let mut r = active("flow-confirmation-priority");
    let id = r.flight();
    r.reply(id, Action::AskConfirm { what: "发送已准备的信息".into() });
    assert!(r.a.confirm.is_some());
    let now = Instant::now();
    assert!(!r.a.on_interjection("确认", now, now, false));
    assert!(r.a.confirm.is_some() && r.a.speech.saved.is_empty());
    assert!(!r.a.on_interjection("先帮我查看日历", now, now, false));
    assert!(r.a.confirm.is_some() && !r.a.speech.switching());
    assert_eq!(r.a.on_interjection("停止", now, now, false), cfg!(feature = "smart-interruptions"));
    if cfg!(feature = "smart-interruptions") {
        assert!(r.a.confirm.is_none() && r.a.stopped && r.a.speech.saved.is_empty());
    }
}

#[tokio::test]
async fn an_asr_insertion_prefix_can_cross_segments_without_stopping_ordinary_work() {
    let mut r = with_asr(active("flow-asr-prefix-pieces"));
    let previous = r.a.task.id;
    let id = r.flight();
    let generation = r.a.generation.load(Ordering::Relaxed);
    let now = Instant::now();
    r.a.on_words("先帮我", now, now, true);
    assert!(r.a.flights.contains_key(&id));
    assert_eq!(r.a.generation.load(Ordering::Relaxed), generation);
    assert!(!r.a.speech.switching() && r.a.speech.saved.is_empty());
    r.a.on_words("查看日历", now + Duration::from_millis(100), now + Duration::from_millis(300), false);
    if cfg!(feature = "smart-interruptions") {
        assert!(r.a.poll_interjection(now + Duration::from_millis(350)));
        assert_ne!(r.a.task.id, previous);
        assert_eq!(r.a.task.heard, "查看日历");
        assert_eq!(r.a.speech.saved.len(), 1);
    } else {
        assert_eq!(r.a.task.id, previous);
        assert!(r.a.task.heard.ends_with("先帮我查看日历"));
        assert!(r.a.speech.saved.is_empty());
    }
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn an_incomplete_asr_insertion_times_out_without_cancelling_the_task() {
    if !cfg!(feature = "smart-interruptions") {
        return;
    }
    let mut r = with_asr(active("flow-asr-prefix-timeout"));
    let id = r.flight();
    let heard = r.a.task.heard.clone();
    let generation = r.a.generation.load(Ordering::Relaxed);
    let now = Instant::now();
    r.a.on_words("先帮我打开", now, now, false);
    assert!(!r.a.speech.switching());
    assert!(!r.a.poll_interjection(now + Duration::from_secs(4)));
    assert!(!r.a.speech.switching());
    assert_eq!(r.a.task.heard, heard + "先帮我打开","an expired prefix stays in the current context, without becoming a command");
    assert!(r.a.flights.contains_key(&id));
    assert_eq!(r.a.generation.load(Ordering::Relaxed), generation);
    assert!(r.a.speech.saved.is_empty() && r.presses().is_empty());
}

#[tokio::test]
async fn a_prefix_that_becomes_ordinary_speech_preserves_all_of_its_segments() {
    let mut r = with_asr(active("flow-asr-prefix-fallback"));
    let previous = r.a.task.id;
    let now = Instant::now();
    r.a.on_words("先", now, now, true);
    r.a.on_words("生说得对", now + Duration::from_millis(100), now + Duration::from_millis(300), false);
    assert_eq!(r.a.task.id, previous);
    assert!(r.a.task.heard.ends_with("先生说得对"));
    assert!(!r.a.speech.switching() && r.a.speech.saved.is_empty());
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn current_goal_corrections_are_not_temporary_tasks() {
    let mut r = with_asr(active("flow-asr-current-correction"));
    let previous = r.a.task.id;
    let now = Instant::now();
    r.a.on_words("先帮我把这个改小一点", now, now, false);
    assert_eq!(r.a.task.id, previous);
    assert!(r.a.task.heard.ends_with("先帮我把这个改小一点"));
    assert!(!r.a.speech.switching() && r.a.speech.saved.is_empty());
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn an_explicit_request_after_completion_starts_fresh_without_saving_a_finished_task() {
    let mut r = active("flow-insert-after-completion");
    let previous = r.a.task.id;
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    assert!(r.a.task.finished.is_some());
    let now = Instant::now();
    let intercepted = r.a.on_interjection("先帮我查看日历", now, now, false);
    assert_eq!(intercepted, cfg!(feature = "smart-interruptions"));
    if !intercepted {
        return;
    }
    assert!(r.a.poll_interjection(now));
    assert_ne!(r.a.task.id, previous);
    assert_eq!(r.a.task.heard, "查看日历");
    assert!(r.a.speech.saved.is_empty(), "completed work is history, not a suspended task");
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn native_supplements_while_the_executor_retires_belong_to_the_new_request() {
    if !cfg!(feature = "smart-interruptions") {
        return;
    }
    let mut r = active("flow-native-pending-supplement");
    let previous = r.a.task.id;
    let id = r.flight();
    r.reply(id, text("ABCDE"));
    let _ = r.presses();
    r.a.task.last_heard -= Duration::from_secs(5);
    live_heard(&mut r, "insert-a", "先帮我查看日历");
    live_decided(&mut r, "insert-a", 1., 1.);
    assert!(r.a.poll_interjection(Instant::now() + Duration::from_millis(200)));
    assert!(r.a.speech.switching());
    assert_eq!(r.a.task.id, previous);
    live_heard(&mut r, "insert-b", "，查询明天");
    r.executor(Kind::Aborted { typed: 2 }, false);
    assert!(r.a.poll_interjection(Instant::now() + Duration::from_millis(300)));
    assert_eq!(r.a.task.id, previous, "a new suffix still needs its own verdict");
    live_decided(&mut r, "insert-a", 1., 1.);
    assert!(r.a.poll_interjection(Instant::now() + Duration::from_millis(300)));
    assert_eq!(r.a.task.id, previous, "an earlier prefix verdict cannot authorize a new suffix");
    live_decided(&mut r, "insert-b", 1., 1.);
    assert!(r.a.poll_interjection(Instant::now() + Duration::from_millis(300)));
    assert_eq!(r.a.task.heard, "查看日历，查询明天");
    assert_eq!(r.a.speech.saved.len(), 1);
    live_heard(&mut r, "insert-a", "先帮我查看日历");
    live_decided(&mut r, "insert-b", 1., 1.);
    assert_eq!(r.a.task.heard, "查看日历，查询明天");
    assert_eq!(r.a.speech.saved.len(), 1);
    assert!(r.presses().is_empty());
    let inserted = r.flight();
    r.answers(inserted, vec![Action::Done]);
    assert!(r.a.poll_interjection(Instant::now() + Duration::from_secs(2)));
    assert_eq!(r.a.task.heard, "整理文档", "pending supplements must never enter the saved original task");
}

#[tokio::test]
async fn asr_supplements_and_a_repeated_full_snapshot_do_not_duplicate_the_pending_goal() {
    if !cfg!(feature = "smart-interruptions") {
        return;
    }
    let mut r = with_asr(active("flow-asr-pending-supplement"));
    let id = r.flight();
    r.reply(id, text("ABCDE"));
    let _ = r.presses();
    let now = Instant::now();
    r.a.on_words("先帮我查看日历", now, now, false);
    assert!(r.a.speech.switching());
    r.a.on_words("，查询明天", now, now, false);
    r.a.on_words("查看日历，查询明天", now, now, false);
    r.executor(Kind::Aborted { typed: 2 }, false);
    assert!(r.a.poll_interjection(now));
    assert_eq!(r.a.task.heard, "查看日历，查询明天");
    assert_eq!(r.a.speech.saved.len(), 1);
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn a_negative_live_verdict_discards_a_pending_switch_and_restores_the_original_task() {
    if !cfg!(feature = "smart-interruptions") {
        return;
    }
    let mut r = active("flow-native-pending-ignore");
    let previous = r.a.task.id;
    let id = r.flight();
    r.reply(id, text("ABCDE"));
    let _ = r.presses();
    r.a.task.last_heard -= Duration::from_secs(5);
    live_heard(&mut r, "candidate-a", "先帮我查看日历");
    live_decided(&mut r, "candidate-a", 1., 1.);
    assert!(r.a.poll_interjection(Instant::now() + Duration::from_millis(200)));
    live_heard(&mut r, "candidate-b", "，查询明天");
    live_decided(&mut r, "candidate-b", 0., 0.);
    assert!(!r.a.speech.switching() && r.a.speech.saved.is_empty());
    r.executor(Kind::Aborted { typed: 2 }, false);
    r.a.poll_interjection(Instant::now() + Duration::from_secs(4));
    assert_eq!(r.a.task.id, previous);
    assert_eq!(r.a.task.heard, "整理文档");
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn an_unjudged_native_supplement_expires_and_releases_the_original_task() {
    if !cfg!(feature = "smart-interruptions") {
        return;
    }
    let mut r = active("flow-native-pending-timeout");
    let previous = r.a.task.id;
    let id = r.flight();
    r.reply(id, text("ABCDE"));
    let _ = r.presses();
    r.a.task.last_heard -= Duration::from_secs(5);
    live_heard(&mut r, "timed-a", "先帮我查看日历");
    live_decided(&mut r, "timed-a", 1., 1.);
    assert!(r.a.poll_interjection(Instant::now() + Duration::from_millis(200)));
    live_heard(&mut r, "timed-b", "，查询明天");
    r.executor(Kind::Aborted { typed: 2 }, false);
    assert!(!r.a.poll_interjection(Instant::now() + Duration::from_secs(4)));
    assert_eq!(r.a.task.id, previous);
    assert_eq!(r.a.task.heard, "整理文档");
    assert!(!r.a.speech.switching() && r.a.speech.saved.is_empty());
    assert_eq!(r.asked(), Some("interjection ignored"));
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn an_identified_live_session_never_authorizes_a_sourceless_candidate() {
    if !cfg!(feature = "smart-interruptions") {
        return;
    }
    let mut r = active("flow-native-missing-source");
    let id = r.flight();
    live_heard(&mut r, "known", "。补充排序");
    r.a.task.last_heard -= Duration::from_secs(5);
    let heard = r.a.task.heard.clone();
    r.a.on_listen(ListenEv::Heard { event: None, text: "先帮我查看日历".into(), end_ms: 0 });
    r.a.on_listen(ListenEv::Decision { source: None, addressed: 1., actionable: 1., think: false });
    r.a.poll_interjection(Instant::now() + Duration::from_secs(4));
    assert_eq!(r.a.task.heard, heard);
    assert!(r.a.flights.contains_key(&id));
    assert!(!r.a.speech.switching() && r.a.speech.saved.is_empty());
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn an_empty_source_id_never_authorizes_a_live_task_switch() {
    if !cfg!(feature = "smart-interruptions") {
        return;
    }
    let mut r = active("flow-native-empty-source");
    let previous = r.a.task.id;
    let id = r.flight();
    r.a.task.last_heard -= Duration::from_secs(5);
    live_heard(&mut r, "", "先帮我查看日历");
    live_decided(&mut r, "", 1., 1.);
    r.a.poll_interjection(Instant::now() + Duration::from_secs(4));
    assert_eq!(r.a.task.id, previous);
    assert_eq!(r.a.task.heard, "整理文档");
    assert!(r.a.flights.contains_key(&id));
    assert!(!r.a.speech.switching() && r.a.speech.saved.is_empty());
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn repeating_the_current_inserted_goal_after_the_short_dedup_window_does_not_stack_it() {
    if !cfg!(feature = "smart-interruptions") {
        return;
    }
    let mut r = with_asr(active("flow-insert-repeat-current"));
    let now = Instant::now();
    assert!(r.a.on_interjection("先帮我查看日历", now, now, false));
    assert!(r.a.poll_interjection(now));
    let inserted = r.a.task.id;
    r.a.on_words("先帮我查看日历", now + Duration::from_secs(2), now + Duration::from_secs(2), false);
    assert_eq!(r.a.task.id, inserted);
    assert!(!r.a.speech.switching());
    assert_eq!(r.a.speech.saved.len(), 1);
    assert!(r.a.task.heard.ends_with("先帮我查看日历"));
    assert!(r.presses().is_empty());
}

fn wire_text(r: &mut Rig, stream: &mut crate::listener::transcript::Stream, value: Value) {
    if let Some(patch) = stream.text(&value, Instant::now()) {
        r.a.on_listen(ListenEv::Transcript(patch));
    }
}

#[tokio::test]
async fn snapshot_aliases_and_completion_never_repeat_the_original_delta() {
    let mut r = active("flow-snapshot-aliases");
    let mut stream = crate::listener::transcript::Stream::default();
    let id = r.flight();
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.delta","event_id":"wire-a","delta":"，检查明天的日历","end_ms":100}));
    let heard = r.a.task.heard.clone();
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.updated","event_id":"wire-b","text":"，检查明天的日历","end_ms":100}));
    assert_eq!(r.a.task.heard, heard);
    assert_eq!(r.a.live_decisions.covered(Some("wire-b"), r.a.task.id, heard.len()), Some(heard.len()));
    live_decided(&mut r, "wire-b", 1., 1.);
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.completed","event_id":"wire-c","transcript":"，检查明天的日历","end_ms":100}));
    assert_eq!(r.a.task.heard, heard);
    assert_eq!(r.a.live_decisions.covered(Some("wire-a"), r.a.task.id, heard.len()), None);
    assert_eq!(r.a.live_decisions.covered(Some("wire-c"), r.a.task.id, heard.len()), None);
    assert!(r.a.flights.contains_key(&id));
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn a_snapshot_extension_appends_only_new_words_and_a_genuine_repeat_is_kept() {
    let mut r = active("flow-snapshot-extension");
    let mut stream = crate::listener::transcript::Stream::default();
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.delta","event_id":"append-a","delta":"，查看日历","end_ms":100}));
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.updated","event_id":"append-b","text":"，查看日历，查询明天","end_ms":200}));
    assert_eq!(r.a.task.heard, "整理文档，查看日历，查询明天");
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.delta","event_id":"append-c","delta":"，查询明天","end_ms":300}));
    assert_eq!(r.a.task.heard, "整理文档，查看日历，查询明天，查询明天");
    assert!(r.a.speech.saved.is_empty() && r.presses().is_empty());
}

#[tokio::test]
async fn an_equal_length_snapshot_rewrite_revokes_every_old_spelling_and_preserves_progress() {
    let mut r = active("flow-snapshot-rewrite");
    let mut stream = crate::listener::transcript::Stream::default();
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.delta","event_id":"rewrite-a","delta":"，查看日历","end_ms":100}));
    let id = r.flight();
    r.reply(id, text("ABCDE"));
    let _ = r.presses();
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.updated","event_id":"rewrite-b","text":"，查看天气","end_ms":200}));
    assert_eq!(r.a.task.heard, "整理文档，查看天气");
    assert!(r.a.flights.is_empty());
    live_decided(&mut r, "rewrite-a", 1., 1.);
    assert!(r.a.flights.is_empty(), "the old target must not release a rewritten task");
    r.executor(Kind::Aborted { typed: 2 }, false);
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.updated","event_id":"rewrite-c","text":"，查看日历","end_ms":300}));
    assert_eq!(r.a.task.heard, "整理文档，查看日历");
    live_decided(&mut r, "rewrite-a", 1., 1.);
    live_decided(&mut r, "rewrite-b", 1., 1.);
    assert!(r.a.flights.is_empty(), "returning to the same words never revives retired source IDs");
    live_decided(&mut r, "rewrite-c", 1., 1.);
    assert!(!r.a.flights.is_empty());
    assert!(r.a.task.steps.iter().any(|s| s.result.contains("after 2 characters")));
    r.reply(id, click(12, 15));
    assert!(r.presses().is_empty());
    assert!(r.a.speech.saved.is_empty());
}

#[tokio::test]
async fn a_snapshot_from_before_stop_cannot_attach_to_the_next_task() {
    let mut r = active("flow-snapshot-old-task");
    let mut stream = crate::listener::transcript::Stream::default();
    wire_text(
        &mut r,
        &mut stream,
        json!({"type":"session.input_transcript.delta","event_id":"old-a","utterance_id":"old-turn","delta":"，查看日历","end_ms":100}),
    );
    r.a.on_guard(GuardEv::Stop);
    r.hear("检查新文档", 1., 1.);
    let task = r.a.task.id;
    let heard = r.a.task.heard.clone();
    wire_text(
        &mut r,
        &mut stream,
        json!({"type":"session.input_transcript.completed","event_id":"old-b","utterance_id":"old-turn","text":"，查看天气","end_ms":200}),
    );
    live_decided(&mut r, "old-b", 1., 1.);
    assert_eq!((r.a.task.id, r.a.task.heard.as_str()), (task, heard.as_str()));
    assert_eq!(r.a.live_decisions.covered(Some("old-b"), task, heard.len()), None);
    assert!(r.a.speech.saved.is_empty() && r.presses().is_empty());
}

#[tokio::test]
async fn truncating_the_bound_tail_prevents_a_late_snapshot_from_reconstructing_it() {
    let mut r = active("flow-snapshot-truncated");
    let mut stream = crate::listener::transcript::Stream::default();
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.delta","event_id":"cut-a","delta":"，查看日历","end_ms":100}));
    r.a.task.heard.truncate("整理文档".len());
    r.a.live_decisions.forgot(r.a.task.id, r.a.task.heard.len());
    r.a.task.heard.push_str("，查看日历");
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.updated","event_id":"cut-b","text":"，查看天气","end_ms":200}));
    assert_eq!(r.a.task.heard, "整理文档，查看日历", "even identical replacement bytes cannot restore a discarded binding");
    assert_eq!(r.a.live_decisions.covered(Some("cut-b"), r.a.task.id, r.a.task.heard.len()), None);
    assert!(r.a.speech.saved.is_empty() && r.presses().is_empty());
}

#[tokio::test]
async fn a_noop_forget_keeps_the_current_snapshot_binding_and_stable_prefix() {
    let mut r = active("flow-snapshot-noop-forget");
    let mut stream = crate::listener::transcript::Stream::default();
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.delta","event_id":"keep-a","delta":"，查看日历","end_ms":100}));
    r.a.live_decisions.forgot(r.a.task.id, r.a.task.heard.len());
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.updated","event_id":"keep-b","text":"，查看日历，查询明天","end_ms":200}));
    assert_eq!(r.a.task.heard, "整理文档，查看日历，查询明天");
    assert!(r.a.live_decisions.covered(Some("keep-a"), r.a.task.id, r.a.task.heard.len()).is_some());
    assert!(r.a.live_decisions.covered(Some("keep-b"), r.a.task.id, r.a.task.heard.len()).is_some());
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn a_correction_word_in_a_snapshot_interrupts_only_when_it_is_new() {
    let mut r = active("flow-snapshot-correction-once");
    let mut stream = crate::listener::transcript::Stream::default();
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.delta","event_id":"cue-a","delta":"，不","end_ms":100}));
    let generation = r.a.generation.load(Ordering::Relaxed);
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.updated","event_id":"cue-b","text":"，不对，查看日历","end_ms":200}));
    let corrected = r.a.generation.load(Ordering::Relaxed);
    assert!(corrected > generation, "a correction completed across fragments is urgent");
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.updated","event_id":"cue-c","text":"，不对，查看日历，查询明天","end_ms":300}));
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.completed","event_id":"cue-d","text":"，不对，查看日历，查询明天","end_ms":300}));
    assert_eq!(r.a.generation.load(Ordering::Relaxed), corrected);
    assert_eq!(r.a.task.heard, "整理文档，不对，查看日历，查询明天");
    assert!(r.a.speech.saved.is_empty() && r.presses().is_empty());
}

#[tokio::test]
async fn a_rewritten_live_candidate_never_saves_or_appends_both_versions() {
    if !cfg!(feature = "smart-interruptions") {
        return;
    }
    let mut r = active("flow-snapshot-candidate-rewrite");
    let mut stream = crate::listener::transcript::Stream::default();
    r.a.task.last_heard -= Duration::from_secs(5);
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.delta","event_id":"candidate-one","delta":"先帮我查看日历","end_ms":100}));
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.updated","event_id":"candidate-two","text":"先帮我查看天气","end_ms":200}));
    live_decided(&mut r, "candidate-one", 1., 1.);
    r.a.poll_interjection(Instant::now() + Duration::from_millis(200));
    assert!(!r.a.speech.switching() && r.a.speech.saved.is_empty());
    assert_eq!(r.a.task.heard, "整理文档");
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.completed","event_id":"candidate-end","text":"先帮我查看天气","end_ms":200}));
    live_decided(&mut r, "candidate-two", 1., 1.);
    assert!(r.a.poll_interjection(Instant::now() + Duration::from_millis(200)));
    assert_eq!(r.a.task.heard, "查看天气");
    assert_eq!(r.a.speech.saved.len(), 1);
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.completed","event_id":"candidate-alias","text":"先帮我查看天气","end_ms":200}));
    live_decided(&mut r, "candidate-alias", 1., 1.);
    assert_eq!(r.a.task.heard, "查看天气");
    assert_eq!(r.a.speech.saved.len(), 1);
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn an_ignored_snapshot_candidate_stays_ignored_for_the_rest_of_its_turn() {
    if !cfg!(feature = "smart-interruptions") {
        return;
    }
    let mut r = active("flow-snapshot-candidate-ignore");
    let mut stream = crate::listener::transcript::Stream::default();
    let id = r.flight();
    r.a.task.last_heard -= Duration::from_secs(5);
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.delta","event_id":"ignored-a","delta":"先帮我查看日历","end_ms":100}));
    live_decided(&mut r, "ignored-a", 0., 0.);
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.completed","event_id":"ignored-b","text":"先帮我查看日历，查询明天","end_ms":200}));
    live_decided(&mut r, "ignored-b", 1., 1.);
    r.a.poll_interjection(Instant::now() + Duration::from_secs(4));
    assert_eq!(r.a.task.heard, "整理文档");
    assert!(r.a.flights.contains_key(&id));
    assert!(!r.a.speech.switching() && r.a.speech.saved.is_empty() && r.presses().is_empty());
}

fn waiting_for_rewrite(name: &str) -> (Rig, crate::listener::transcript::Stream) {
    let mut r = active(name);
    let mut stream = crate::listener::transcript::Stream::default();
    wire_text(
        &mut r,
        &mut stream,
        json!({"type":"session.input_transcript.delta","event_id":"wait-a","utterance_id":"rewrite-turn","delta":"，查看日历","end_ms":100}),
    );
    wire_text(
        &mut r,
        &mut stream,
        json!({"type":"session.input_transcript.updated","event_id":"wait-b","utterance_id":"rewrite-turn","text":"，查看天气","end_ms":200}),
    );
    assert!(r.a.flights.is_empty());
    (r, stream)
}

#[tokio::test]
async fn an_unconfirmed_rewrite_has_a_deadline_and_only_fresh_input_can_resume_it() {
    let (mut r, mut stream) = waiting_for_rewrite("flow-snapshot-verdict-timeout");
    let task = r.a.task.id;
    r.a.poll_interjection(Instant::now() + Duration::from_secs(4));
    assert!(r.a.speech.rewrite_error.is_some() && r.a.transcript_issue().is_some());
    assert_eq!(r.a.task.id, task);
    assert_eq!(r.a.task.heard, "整理文档，查看天气");
    assert!(r.a.session.is_some() && r.a.flights.is_empty());
    r.a.try_again();
    r.a.poll_interjection(Instant::now() + Duration::from_secs(10));
    assert!(r.a.flights.is_empty(), "an ordinary retry button cannot resend the unconfirmed task");
    live_decided(&mut r, "wait-b", 1., 1.);
    wire_text(
        &mut r,
        &mut stream,
        json!({"type":"session.input_transcript.completed","event_id":"wait-late","utterance_id":"rewrite-turn","text":"，查看天气","end_ms":200}),
    );
    live_decided(&mut r, "wait-late", 1., 1.);
    assert!(r.a.flights.is_empty() && r.a.speech.rewrite_error.is_some());
    wire_text(
        &mut r,
        &mut stream,
        json!({"type":"session.input_transcript.delta","event_id":"fresh-input","utterance_id":"fresh-turn","delta":"，检查明天的天气","end_ms":300}),
    );
    live_decided(&mut r, "fresh-input", 1., 1.);
    assert!(r.a.speech.rewrite_error.is_none());
    assert!(!r.a.flights.is_empty());
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn a_negative_or_invalid_rewrite_verdict_never_resubmits_the_task() {
    for (name, addressed) in [("flow-snapshot-negative", 0.), ("flow-snapshot-invalid", f64::NAN)] {
        let (mut r, _) = waiting_for_rewrite(name);
        live_decided(&mut r, "wait-b", addressed, 1.);
        r.a.poll_interjection(Instant::now() + Duration::from_secs(4));
        assert!(r.a.transcript_issue().is_some());
        r.a.try_again();
        live_decided(&mut r, "wait-b", 1., 1.);
        assert!(r.a.flights.is_empty() && r.presses().is_empty());
        r.a.on_guard(GuardEv::Stop);
        assert!(r.a.speech.rewrite_error.is_none() && r.a.task.heard.is_empty());
    }
}

#[tokio::test]
async fn a_rewrite_timeout_keeps_the_physical_outcome_without_starting_another_request() {
    let mut r = active("flow-snapshot-outcome-after-timeout");
    let mut stream = crate::listener::transcript::Stream::default();
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.delta","event_id":"physical-a","delta":"，输入字母","end_ms":100}));
    let id = r.flight();
    r.reply(id, text("ABCDE"));
    r.reply(id, key("enter"));
    let _ = r.presses();
    wire_text(&mut r, &mut stream, json!({"type":"session.input_transcript.updated","event_id":"physical-b","text":"，输入数字","end_ms":200}));
    r.a.poll_interjection(Instant::now() + Duration::from_secs(4));
    assert!(r.a.acting.as_ref().is_some_and(|a| a.running.is_some()));
    r.executor(Kind::Aborted { typed: 2 }, false);
    assert!(r.a.task.steps.iter().any(|s| s.result.contains("after 2 characters")));
    assert!(r.a.flights.is_empty() && r.presses().is_empty());
    assert!(r.a.transcript_issue().is_some());
    r.a.explicit_transcript_input("输入新的完整内容");
    assert!(r.a.speech.rewrite_error.is_none() && r.a.flights.is_empty());
    r.hear("，输入新的完整内容", 1., 1.);
    assert!(!r.a.flights.is_empty());
}

#[tokio::test]
async fn a_low_actionability_rewrite_verdict_does_not_release_the_waiting_executor() {
    let (mut r, mut stream) = waiting_for_rewrite("flow-snapshot-incomplete-verdict");
    live_decided(&mut r, "wait-b", 1., 0.);
    assert!(r.a.flights.is_empty());
    wire_text(
        &mut r,
        &mut stream,
        json!({"type":"session.input_transcript.completed","event_id":"ready","utterance_id":"rewrite-turn","text":"，查看天气并查询明天","end_ms":300}),
    );
    live_decided(&mut r, "ready", 1., 1.);
    assert!(!r.a.flights.is_empty() && r.a.speech.rewrite_error.is_none());
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn a_temporary_task_never_automatically_resubmits_a_saved_unconfirmed_rewrite() {
    if !cfg!(feature = "smart-interruptions") {
        return;
    }
    let (mut r, mut stream) = waiting_for_rewrite("flow-snapshot-parked-return");
    r.a.poll_interjection(Instant::now() + Duration::from_secs(4));
    r.a.task.last_heard -= Duration::from_secs(5);
    wire_text(
        &mut r,
        &mut stream,
        json!({"type":"session.input_transcript.delta","event_id":"temporary","utterance_id":"temporary-turn","delta":"先帮我查看日历","end_ms":300}),
    );
    live_decided(&mut r, "temporary", 1., 1.);
    assert!(r.a.poll_interjection(Instant::now() + Duration::from_millis(200)));
    assert_eq!(r.a.task.heard, "查看日历");
    assert!(r.a.speech.rewrite_error.is_none() && r.a.speech.saved.len() == 1);
    let temp = r.flight();
    r.answers(temp, vec![Action::Done]);
    assert!(r.a.poll_interjection(Instant::now() + Duration::from_secs(2)));
    assert_eq!(r.a.task.heard, "整理文档，查看天气");
    assert!(r.a.transcript_issue().is_some() && r.a.flights.is_empty());
    r.a.try_again();
    assert!(r.a.flights.is_empty());
}

#[tokio::test]
async fn both_builds_keep_spoken_fillers_and_ordinary_sentences_in_the_running_task() {
    let mut r = with_asr(active("flow-running-every-word"));
    let id = r.flight();
    r.reply(id,click(180,240));
    let _ = r.presses();
    let task = r.a.task.id;
    let generation = r.a.generation.load(Ordering::Relaxed);
    let now = Instant::now();
    let words = ["嗯","呃","唔","嗯嗯","额","接下来按日期排序"];
    for text in words { r.a.on_words(text,now,now,false); }
    assert_eq!(r.a.task.id,task);
    assert!(r.a.task.heard.ends_with(&words.concat()));
    assert!(r.log().contains(&words.concat()),"the execution model's task prompt keeps every word");
    assert_eq!(r.a.generation.load(Ordering::Relaxed),generation);
    assert!(r.a.acting.is_some() && r.a.speech.saved.is_empty());
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn both_builds_keep_denials_and_corrections_while_invalidating_the_old_plan() {
    for (n,words) in ["不对，应该向右一点","不要改标题","先别动，查看说明"].iter().enumerate() {
        let mut r = with_asr(active(&format!("flow-running-correction-{n}")));
        let id = r.flight();
        r.reply(id,click(180,240));
        let _ = r.presses();
        let task = r.a.task.id;
        let generation = r.a.generation.load(Ordering::Relaxed);
        let now = Instant::now();
        r.a.on_words(words,now,now,false);
        assert_eq!(r.a.task.id,task);
        assert!(r.a.task.heard.ends_with(words) && r.log().contains(words));
        assert!(r.a.generation.load(Ordering::Relaxed) > generation);
        assert!(r.a.speech.saved.is_empty());
        r.reply(id,click(800,800));
        assert!(r.presses().is_empty());
    }
}

#[tokio::test]
async fn an_acknowledgement_stays_in_context_without_answering_a_confirmation() {
    let mut r = with_asr(active("flow-running-acknowledgement"));
    let id = r.flight();
    r.reply(id,Action::AskConfirm { what:"提交已准备的内容".into() });
    let now = Instant::now();
    for words in ["嗯","呃","唔"] { r.a.on_words(words,now,now,false); }
    assert!(r.a.task.heard.ends_with("嗯呃唔"));
    assert!(r.a.confirm.is_some() && !r.log().contains(CONFIRMED));
    assert!(r.a.speech.saved.is_empty() && r.presses().is_empty());
}

#[tokio::test]
async fn an_asr_prefix_expiring_between_segments_keeps_the_words_it_already_held() {
    if !cfg!(feature="smart-interruptions") { return; }
    let mut r = with_asr(active("flow-asr-expired-segment"));
    let id = r.flight();
    let task = r.a.task.id;
    let generation = r.a.generation.load(Ordering::Relaxed);
    let now = Instant::now();
    r.a.on_words("先",now,now,true);
    r.a.on_words("生说得对",now+Duration::from_secs(2),now+Duration::from_secs(2),false);
    assert_eq!(r.a.task.id,task);
    assert!(r.a.task.heard.contains("先") && r.a.task.heard.ends_with("生说得对"));
    assert_eq!(r.a.task.heard.matches('先').count(),1);
    assert!(r.a.flights.contains_key(&id));
    assert_eq!(r.a.generation.load(Ordering::Relaxed),generation);
    assert!(!r.a.speech.switching() && r.a.speech.saved.is_empty() && r.presses().is_empty());
}

#[tokio::test]
async fn a_native_incomplete_prefix_is_context_after_timeout_even_with_an_early_positive_verdict() {
    for ready in [false,true] {
        let mut r = active(&format!("flow-live-incomplete-context-{ready}"));
        let mut stream = crate::listener::transcript::Stream::default();
        let id = r.flight();
        let generation = r.a.generation.load(Ordering::Relaxed);
        r.a.task.last_heard -= Duration::from_secs(5);
        wire_text(&mut r,&mut stream,json!({"type":"session.input_transcript.delta","event_id":"unfinished-prefix","delta":"先帮我打开","end_ms":100}));
        if ready { live_decided(&mut r,"unfinished-prefix",1.,1.); }
        r.a.poll_interjection(Instant::now()+Duration::from_secs(4));
        assert!(r.a.task.heard.ends_with("先帮我打开"));
        assert_eq!(r.a.task.heard.matches("先帮我打开").count(),1);
        assert!(r.a.flights.contains_key(&id));
        assert_eq!(r.a.generation.load(Ordering::Relaxed),generation);
        assert!(!r.a.speech.switching() && r.a.speech.saved.is_empty() && r.presses().is_empty());
        let heard = r.a.task.heard.clone();
        wire_text(&mut r,&mut stream,json!({"type":"session.input_transcript.completed","event_id":"prefix-final","text":"先帮我打开","end_ms":100}));
        live_decided(&mut r,"prefix-final",1.,1.);
        assert_eq!(r.a.task.heard,heard,"a late final snapshot cannot replay retained context");
        assert!(r.a.speech.saved.is_empty() && r.presses().is_empty());
    }
}

#[tokio::test]
async fn native_fillers_and_ordinary_additions_stay_in_context_without_stopping_work() {
    let mut r = active("flow-live-every-word");
    let mut stream = crate::listener::transcript::Stream::default();
    let id = r.flight();
    r.reply(id,click(180,240));
    let _ = r.presses();
    let generation = r.a.generation.load(Ordering::Relaxed);
    for (n,words) in ["嗯","呃","唔","接下来按日期排序"].iter().enumerate() {
        wire_text(&mut r,&mut stream,json!({"type":"session.input_transcript.delta","event_id":format!("ordinary-{n}"),"delta":words,"end_ms":100+n*100}));
    }
    assert!(r.a.task.heard.ends_with("嗯呃唔接下来按日期排序"));
    assert!(r.log().contains("嗯呃唔接下来按日期排序"));
    assert_eq!(r.a.generation.load(Ordering::Relaxed),generation);
    assert!(r.a.acting.is_some() && r.a.speech.saved.is_empty() && r.presses().is_empty());
}

#[tokio::test]
async fn an_expired_prefix_cannot_start_a_finished_task_or_survive_an_explicit_stop() {
    if !cfg!(feature="smart-interruptions") { return; }
    let mut r = with_asr(active("flow-prefix-finished-or-stopped"));
    let id = r.flight();
    r.answers(id,vec![Action::Done]);
    let heard = r.a.task.heard.clone();
    let now = Instant::now();
    r.a.on_words("先帮我打开",now,now,false);
    r.a.poll_interjection(now+Duration::from_secs(4));
    assert_eq!(r.a.task.heard,heard);
    assert!(r.a.task.finished.is_some() && r.a.flights.is_empty());
    r.hear("检查新文档",1.,1.);
    r.a.on_words("先帮我",now,now,false);
    r.a.on_guard(GuardEv::Stop);
    r.a.poll_interjection(now+Duration::from_secs(8));
    assert!(r.a.task.heard.is_empty() && r.a.flights.is_empty());
    assert!(r.a.speech.saved.is_empty() && r.presses().is_empty());
}

#[tokio::test]
async fn a_new_live_turn_keeps_an_unfinished_prefix_but_never_replays_rejected_control_words() {
    if !cfg!(feature="smart-interruptions") { return; }
    let mut r = active("flow-live-prefix-next-turn");
    let mut stream = crate::listener::transcript::Stream::default();
    let generation = r.a.generation.load(Ordering::Relaxed);
    r.a.task.last_heard -= Duration::from_secs(5);
    wire_text(&mut r,&mut stream,json!({"type":"session.input_transcript.delta","event_id":"first-prefix","utterance_id":"one","delta":"先","end_ms":100}));
    wire_text(&mut r,&mut stream,json!({"type":"session.input_transcript.delta","event_id":"next-sentence","utterance_id":"two","delta":"生说得对","end_ms":200}));
    assert!(r.a.task.heard.ends_with("先生说得对"));
    assert_eq!(r.a.generation.load(Ordering::Relaxed),generation);
    r.a.task.last_heard -= Duration::from_secs(5);
    wire_text(&mut r,&mut stream,json!({"type":"session.input_transcript.delta","event_id":"rejected-prefix","utterance_id":"three","delta":"先帮我","end_ms":300}));
    live_decided(&mut r,"rejected-prefix",0.,0.);
    let heard = r.a.task.heard.clone();
    r.a.poll_interjection(Instant::now()+Duration::from_secs(4));
    wire_text(&mut r,&mut stream,json!({"type":"session.input_transcript.completed","event_id":"rejected-final","utterance_id":"three","text":"先帮我","end_ms":300}));
    assert_eq!(r.a.task.heard,heard);
    assert!(!r.a.speech.switching() && r.a.speech.saved.is_empty() && r.presses().is_empty());
}

#[tokio::test]
async fn a_new_multistep_goal_is_not_an_interruption_and_explicit_inserts_accept_new_verbs() {
    let mut r = rig("flow-new-compound");
    let now = Instant::now();
    assert!(!r.a.on_interjection("先打开编辑器，再新建一份文档", now, now, false));
    assert!(r.a.speech.saved.is_empty() && !r.a.speech.switching());
    let mut r = active("flow-unseen-verb");
    let inserted = r.a.on_interjection("插个任务，把通知区域的日期念给我听", now, now, false);
    assert_eq!(inserted, cfg!(feature = "smart-interruptions"));
    if inserted {
        assert!(r.a.poll_interjection(Instant::now()));
        assert_eq!(r.a.task.heard, "把通知区域的日期念给我听");
        assert_eq!(r.a.speech.saved.len(), 1);
    }
}
