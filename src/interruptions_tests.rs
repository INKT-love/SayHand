//! Synthetic events only: no real microphone, input, screenshots or provider inference.
use super::*;
use crate::config::{Api, TRANSCRIBE};
use crate::transcriber::{Transcriber, tests as service};

#[tokio::test]
async fn saved_progress_can_be_resumed_after_switching_from_transcription_to_live() {
    let mut r = handsfree("barge-change-voice");
    r.hear("整理文件", 1.0, 1.0);
    command(&mut r, "打开QQ");
    assert_eq!(r.a.suspended_tasks(), 1);
    r.a.cfg.provider.live = crate::config::GPT_LIVE.into();
    r.a.on(Ev::ResumeTask);
    r.a.on_tick();
    new_frame(&mut r);
    assert_eq!(r.a.task.heard, "整理文件");
    assert!(!r.a.speech_held());
}

#[tokio::test]
async fn the_resume_button_fences_late_transcripts_and_returns_to_the_saved_task() {
    let mut r = handsfree("barge-button");
    r.hear("整理文件", 1.0, 1.0);
    command(&mut r, "打开QQ");
    let began = Instant::now();
    onset(&mut r);
    r.a.on(Ev::ResumeTask);
    r.a.on_tick();
    new_frame(&mut r);
    assert_eq!(r.a.task.heard, "整理文件");
    r.a.on_listen(ListenEv::Words { text: "过期的临时指令".into(), began, ended: began, more: false });
    r.a.on_listen(ListenEv::SpeechFinished { failed: false });
    assert_eq!(r.a.task.heard, "整理文件", "old speech cannot switch tasks again after the button");
}

#[tokio::test]
async fn stop_during_asr_discards_its_late_words_and_session_close_releases_the_fence() {
    let mut r = handsfree("barge-late-stop");
    r.hear("整理文件", 1.0, 1.0);
    let began = Instant::now();
    onset(&mut r);
    r.a.on_guard(GuardEv::Stop);
    r.a.on_listen(ListenEv::Words { text: "打开QQ".into(), began, ended: began, more: false });
    r.a.on_listen(ListenEv::SpeechFinished { failed: false });
    r.a.on_tick();
    assert!(!r.a.speech_held() && r.a.task.heard.is_empty() && r.a.flights.is_empty());
    r.a.deaf_until -= Duration::from_secs(2);
    onset(&mut r);
    assert!(r.a.speech_held());
    r.a.on_guard(GuardEv::Session(false));
    assert!(!r.a.speech_held(), "closing the microphone must not leave an unresolvable speech fence");
}

#[tokio::test]
async fn a_failed_piece_never_executes_partial_words_and_retry_does_not_merge_them() {
    let mut r = handsfree("barge-failed-piece");
    r.hear("整理文件", 1.0, 1.0);
    onset(&mut r);
    let now = Instant::now();
    r.a.on_listen(ListenEv::Words { text: "删除".into(), began: now, ended: now, more: true });
    r.a.on_listen(ListenEv::SpeechFinished { failed: true });
    r.a.on_tick();
    assert!(r.a.speech_held() && r.a.flights.is_empty());
    assert_eq!(r.a.task.heard, "整理文件");
    command(&mut r, "继续");
    assert_eq!(r.a.task.heard, "整理文件");
    assert_eq!(r.a.suspended_tasks(), 0);
}

#[tokio::test]
async fn older_conversation_tails_cannot_adopt_the_context_after_a_voice_task_switch() {
    let mut r = handsfree("barge-old-tail");
    r.hear("整理文件", 1.0, 1.0);
    let old = r.flight();
    let known = r.a.flights[&old].known.clone();
    command(&mut r, "打开QQ");
    r.a.tails.insert(old, known);
    r.a.on_model(
        old,
        (1920, 1080),
        ModelEv::End {
            ms: 1,
            usage: json!({}),
            usd: 0.0,
            tier: "".into(),
            calls: vec![],
            tokens: 0,
            place: Some(crate::vision::Place { conn: 7, response: "old".into(), lane: "".into() }),
        },
    );
    assert!(r.a.head.is_none());
    assert_eq!(r.a.task.heard, "打开QQ");
}

#[tokio::test]
async fn the_saved_task_limit_keeps_existing_progress_and_an_explicit_cancel_makes_room() {
    let mut r = handsfree("barge-limit");
    r.hear("原来的任务", 1.0, 1.0);
    for n in 0..8 {
        command(&mut r, &format!("临时任务{n}"));
    }
    assert_eq!(r.a.suspended_tasks(), 8);
    command(&mut r, "超出上限的新任务");
    assert!(r.a.speech_held());
    assert_eq!(r.a.suspended_tasks(), 8);
    assert_eq!(r.a.task.heard, "临时任务7");
    command(&mut r, "取消之前的任务");
    assert!(!r.a.speech_held() && r.a.suspended_tasks() == 7);
    command(&mut r, "新的临时任务");
    assert_eq!(r.a.task.heard, "新的临时任务");
    assert_eq!(r.a.suspended_tasks(), 8);
}

fn handsfree(name: &str) -> Rig {
    let mut r = rig(name);
    r.a.cfg.provider.live = TRANSCRIBE.into();
    r.a.cfg.provider.ahead = false;
    r.a.cfg.model.quick = false;
    r.a.opts.execute = false;
    r.a.hearing = Hearing::Open(Arc::new(Transcriber::new(service::to(Api::OpenAi, "http://127.0.0.1:9/"), Key::fake("unit-test")).unwrap()));
    r.a.deaf_until -= Duration::from_secs(60);
    r
}

fn onset(r: &mut Rig) {
    r.a.on_listen(ListenEv::SpeechStarted { began: Instant::now() });
}

fn utterance(r: &mut Rig, words: &str) {
    let now = Instant::now();
    if !words.is_empty() {
        r.a.on_listen(ListenEv::Words { text: words.into(), began: now, ended: now, more: false });
    }
    r.a.on_listen(ListenEv::SpeechFinished { failed: false });
    settle_voice(r, crate::voice_intent::Intent::Temporary);
    r.a.on_tick();
}

fn settle_voice(r: &mut Rig, intent: crate::voice_intent::Intent) {
    let now = Instant::now() + Duration::from_secs(1);
    r.a.poll_interruptions_at(now);
    if let Some(id) = r.a.pending_voice_route() {
        r.a.on(Ev::VoiceRouted(RoutedVoice { id, task: r.a.task.id, decision: Ok(crate::voice_intent::Decision { intent, confidence: 0.99 }) }));
        r.a.poll_interruptions_at(now);
    }
}

fn new_frame(r: &mut Rig) {
    settle_voice(r, crate::voice_intent::Intent::Temporary);
    r.a.store.push(flat(1920, 1080, 201));
    r.a.on_tick();
}

fn command(r: &mut Rig, words: &str) {
    onset(r);
    utterance(r, words);
    new_frame(r);
}

fn complete(r: &mut Rig) {
    let flight = r.flight();
    r.answers(flight, vec![Action::Done]);
    r.a.task.finished = Some(Instant::now() - Duration::from_secs(1));
    r.a.on_tick();
    new_frame(r);
}

#[tokio::test]
async fn speech_onset_fences_old_requests_before_any_words_or_api_answer() {
    let mut r = handsfree("barge-onset");
    r.hear("整理文件", 1.0, 1.0);
    let (old, generation, heard) = (r.flight(), r.a.generation.load(Ordering::Relaxed), r.a.task.heard.clone());
    onset(&mut r);
    assert!(r.a.speech_held() && r.a.flights.is_empty());
    assert!(r.a.generation.load(Ordering::Relaxed) > generation);
    assert_eq!(r.a.task.heard, heard);
    r.reply(old, Action::Click { x: 100, y: 100 });
    r.a.ask("next step");
    r.a.on_tick();
    assert!(r.presses().is_empty() && r.a.flights.is_empty(), "no old or speculative action while ASR is pending");
    assert!(r.a.face().interrupted);
}

#[tokio::test]
async fn completed_temporary_tasks_return_in_order_and_retain_progress() {
    let mut r = handsfree("barge-stack");
    r.hear("整理文件", 1.0, 1.0);
    let first = r.flight();
    r.reply(first, Action::TakeNote { text: "已整理第一批，接下来处理第二批".into() });
    command(&mut r, "打开QQ");
    assert_eq!(r.a.task.heard, "打开QQ");
    assert_eq!(r.a.suspended_tasks(), 1);
    assert!(r.a.interruption_notes("speech").contains("temporary voice request"));
    command(&mut r, "查看天气");
    assert_eq!(r.a.suspended_tasks(), 2);
    assert_eq!(r.a.task.heard, "查看天气");
    complete(&mut r);
    assert_eq!(r.a.task.heard, "打开QQ");
    assert_eq!(r.a.suspended_tasks(), 1);
    complete(&mut r);
    assert_eq!(r.a.task.heard, "整理文件");
    assert_eq!(r.a.suspended_tasks(), 0);
    assert!(r.log().contains("已整理第一批"));
    assert_eq!(r.asked(), Some("resumed task"));
    assert!(r.a.interruption_notes("resumed task").contains("Do not repeat completed steps"));
}

#[tokio::test]
async fn switching_waits_for_the_executors_partial_result_and_uses_a_fresh_screen() {
    let mut r = handsfree("barge-partial");
    r.hear("输入这段文字", 1.0, 1.0);
    let old = r.flight();
    r.reply(old, Action::Type { text: "一二三四五六".into() });
    let step = r.a.acting.as_ref().unwrap().running.unwrap();
    r.presses();
    onset(&mut r);
    utterance(&mut r, "打开QQ");
    assert_eq!(r.a.suspended_tasks(), 0, "wait for cancellation acknowledgement before moving progress");
    assert_eq!(r.a.task.heard, "输入这段文字");
    r.a.on_executed(Outcome { step, kind: Kind::Aborted { typed: 3 }, hurried: false, rested: false, drifted: false, started: None, acted: Instant::now() });
    settle_voice(&mut r, crate::voice_intent::Intent::Temporary);
    r.a.on_tick();
    assert_eq!(r.a.suspended_tasks(), 1);
    assert!(r.a.flights.is_empty(), "the previous screenshot must not be reused");
    new_frame(&mut r);
    assert_eq!(r.a.task.heard, "打开QQ");
    assert!(r.presses().is_empty(), "no queued input from the interrupted answer");
    complete(&mut r);
    assert!(r.a.task.steps.iter().any(|s| s.result == "stopped after 3 characters"));
    assert_eq!(r.a.task.heard, "输入这段文字");
}

#[tokio::test]
async fn a_return_requires_fresh_confirmation_and_does_not_inherit_old_approvals() {
    let mut r = handsfree("barge-confirm");
    r.hear("发送这条消息", 1.0, 1.0);
    let id = r.flight();
    r.reply(id, Action::AskConfirm { what: "发送这条消息".into() });
    assert!(r.a.confirm.is_some());
    command(&mut r, "打开QQ");
    assert!(r.a.confirm.is_none() && r.a.suspended_tasks() == 1);
    complete(&mut r);
    assert!(r.a.confirm.is_none(), "a saved confirmation must not authorize an action on another screen");
    assert!(r.log().contains("not authorized"));
    assert!(r.a.interruption_notes("resumed task").contains("fresh confirmation"));
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn an_explicit_confirmation_answers_the_current_question_without_creating_a_task() {
    let mut r = handsfree("barge-yes");
    r.hear("发送这条消息", 1.0, 1.0);
    let id = r.flight();
    r.reply(id, Action::AskConfirm { what: "发送这条消息".into() });
    command(&mut r, "确认");
    assert_eq!(r.a.suspended_tasks(), 0);
    r.a.task.last_heard -= PHRASE_SETTLED;
    r.a.on_tick();
    new_frame(&mut r);
    assert!(r.a.confirm.is_none());
    assert_eq!(r.asked(), Some("confirmed"));
}

#[tokio::test]
async fn a_transcription_failure_stays_paused_but_an_empty_utterance_can_resume() {
    let mut r = handsfree("barge-asr");
    r.hear("整理文件", 1.0, 1.0);
    onset(&mut r);
    r.a.on_listen(ListenEv::SpeechFinished { failed: true });
    r.a.on_tick();
    assert!(r.a.speech_held() && r.a.flights.is_empty());
    assert_eq!(r.a.task.heard, "整理文件");
    assert!(r.a.resume_task_name().is_some());
    onset(&mut r);
    utterance(&mut r, "继续");
    new_frame(&mut r);
    assert!(!r.a.speech_held() && r.a.suspended_tasks() == 0);
    assert_eq!(r.asked(), Some("resumed task"));
    onset(&mut r);
    utterance(&mut r, "");
    new_frame(&mut r);
    assert!(!r.a.speech_held() && r.a.suspended_tasks() == 0);
    assert_eq!(r.a.task.heard, "整理文件");
}

#[tokio::test]
async fn stop_disables_automatic_returns_and_a_new_resume_command_restores_the_task() {
    let mut r = handsfree("barge-stop");
    r.hear("整理文件", 1.0, 1.0);
    command(&mut r, "打开QQ");
    command(&mut r, "停止");
    r.a.on_tick();
    assert!(r.a.stopped && r.a.flights.is_empty());
    assert_eq!(r.a.suspended_tasks(), 1);
    assert!(!r.a.temporary_task(), "stop must not silently return to the old task");
    command(&mut r, "继续刚才的任务");
    assert_eq!(r.a.task.heard, "整理文件");
    assert!(!r.a.stopped && r.a.suspended_tasks() == 0);
}

#[tokio::test]
async fn an_explicit_return_preserves_an_unfinished_temporary_task_for_later() {
    let mut r = handsfree("barge-swap");
    r.hear("整理文件", 1.0, 1.0);
    command(&mut r, "打开QQ");
    command(&mut r, "继续刚才的任务");
    assert_eq!(r.a.task.heard, "整理文件");
    assert_eq!(r.a.suspended_tasks(), 1);
    assert!(!r.a.temporary_task(), "an explicit swap does not silently restart the task just left");
    command(&mut r, "继续刚才的任务");
    assert_eq!(r.a.task.heard, "打开QQ");
    assert_eq!(r.a.suspended_tasks(), 1);
}

#[tokio::test]
async fn corrections_change_the_current_task_and_a_saved_task_can_be_cancelled() {
    let mut r = handsfree("barge-correction");
    r.hear("打开QQ", 1.0, 1.0);
    command(&mut r, "不对，改成打开微信");
    assert_eq!(r.a.suspended_tasks(), 0);
    assert!(r.a.task.heard.contains("改成打开微信"));
    command(&mut r, "查看天气");
    assert_eq!(r.a.suspended_tasks(), 1);
    command(&mut r, "取消之前的任务");
    assert_eq!(r.a.suspended_tasks(), 0);
    assert_eq!(r.a.task.heard, "查看天气");
}

#[tokio::test]
async fn local_speech_events_leave_legacy_open_mic_behavior_alone() {
    let mut r = handsfree("barge-legacy");
    r.a.cfg.provider.live = crate::config::DEEPSEEK.into();
    r.hear("整理文件", 1.0, 1.0);
    let generation = r.a.generation.load(Ordering::Relaxed);
    onset(&mut r);
    assert!(!r.a.speech_held());
    assert_eq!(r.a.generation.load(Ordering::Relaxed), generation);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_listener_announces_speech_before_asr_even_after_an_empty_result() {
    let r = handsfree("barge-before-asr");
    let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = requests.clone();
    let (url, _got) = service::stand_in(move |_, _| {
        let n = counted.fetch_add(1, Ordering::Relaxed);
        (200, json!({"text": if n == 0 { "" } else { "打开QQ" }}).to_string())
    })
    .await;
    let by = Arc::new(Transcriber::new(service::to(Api::DeepSeek, &url), Key::fake("unit-test")).unwrap());
    let ((sound, heard), (events, mut next)) = (mpsc::unbounded_channel(), mpsc::unbounded_channel());
    let listen = tokio::spawn(open_mic::listen(by, heard, crate::voice::Gate::default(), r.a.ledger.clone(), r.a.log.clone(), move |e| {
        let _ = events.send(e);
    }));
    let send = |samples: Vec<i16>| {
        for chunk in samples.chunks_exact(crate::audio::CHUNK) {
            sound.send(chunk.to_vec()).unwrap();
        }
    };
    send([crate::voice::tests::noise(1.0, 60), service::speech(0.5), crate::voice::tests::noise(0.6, 60)].concat());
    loop {
        let e = tokio::time::timeout(Duration::from_secs(3), next.recv()).await.unwrap().unwrap();
        if matches!(e, ListenEv::SpeechFinished { failed: false }) {
            break;
        }
    }
    assert_eq!(requests.load(Ordering::Relaxed), 1);
    send(service::speech(0.5));
    loop {
        let e = tokio::time::timeout(Duration::from_secs(3), next.recv()).await.unwrap().unwrap();
        if matches!(e, ListenEv::SpeechStarted { .. }) {
            break;
        }
    }
    assert_eq!(requests.load(Ordering::Relaxed), 1, "the second onset was delivered before any transcription request");
    send(crate::voice::tests::noise(0.6, 60));
    loop {
        let e = tokio::time::timeout(Duration::from_secs(3), next.recv()).await.unwrap().unwrap();
        if matches!(e, ListenEv::Words { text, .. } if text == "打开QQ") {
            break;
        }
    }
    drop(sound);
    listen.await.unwrap();
}

#[tokio::test]
async fn details_and_background_speech_do_not_accumulate_saved_tasks() {
    let mut r = handsfree("queue-details");
    r.hear("整理文件", 1.0, 1.0);
    for n in 0..20 {
        onset(&mut r);
        let now = Instant::now();
        r.a.on_listen(ListenEv::Words { text: format!("补充第{n}个细节"), began: now, ended: now, more: false });
        r.a.on_listen(ListenEv::SpeechFinished { failed: false });
        settle_voice(&mut r, crate::voice_intent::Intent::Update);
        new_frame(&mut r);
        assert_eq!(r.a.suspended_tasks(), 0);
    }
    let heard = r.a.task.heard.clone();
    for n in 0..12 {
        onset(&mut r);
        let now = Instant::now();
        r.a.on_listen(ListenEv::Words { text: format!("视频里的背景解说第{n}段"), began: now, ended: now, more: false });
        r.a.on_listen(ListenEv::SpeechFinished { failed: false });
        settle_voice(&mut r, crate::voice_intent::Intent::Ignore);
        new_frame(&mut r);
        assert_eq!(r.a.suspended_tasks(), 0);
        assert_eq!(r.a.task.heard, heard);
    }
}

#[tokio::test]
async fn brief_pauses_merge_and_duplicate_recognition_does_not_route_again() {
    let mut r = handsfree("queue-merge");
    r.hear("整理文件", 1.0, 1.0);
    onset(&mut r);
    let now = Instant::now();
    r.a.on_listen(ListenEv::Words { text: "先打开".into(), began: now, ended: now, more: false });
    r.a.on_listen(ListenEv::SpeechFinished { failed: false });
    r.a.on_tick();
    assert!(r.a.pending_voice_route().is_none(), "wait through a brief pause before routing");
    onset(&mut r);
    r.a.on_listen(ListenEv::Words { text: "QQ".into(), began: now, ended: now, more: false });
    r.a.on_listen(ListenEv::SpeechFinished { failed: false });
    settle_voice(&mut r, crate::voice_intent::Intent::Temporary);
    new_frame(&mut r);
    assert_eq!(r.a.task.heard, "先打开QQ");
    assert_eq!(r.a.suspended_tasks(), 1);
    command(&mut r, "先打开 QQ。");
    assert_eq!(r.a.suspended_tasks(), 1);
    assert!(r.a.pending_voice_route().is_none(), "same command must not become another temporary task");
}

#[tokio::test]
async fn uncertain_or_failed_classification_cannot_create_or_execute_a_task() {
    let mut r = handsfree("queue-uncertain");
    r.hear("整理文件", 1.0, 1.0);
    onset(&mut r);
    let now = Instant::now();
    r.a.on_listen(ListenEv::Words { text: "含混的新一句话".into(), began: now, ended: now, more: false });
    r.a.on_listen(ListenEv::SpeechFinished { failed: false });
    r.a.poll_interruptions_at(now + Duration::from_secs(1));
    let id = r.a.pending_voice_route().unwrap();
    r.a.on(Ev::VoiceRouted(RoutedVoice { id, task: r.a.task.id, decision: Ok(crate::voice_intent::Decision { intent: crate::voice_intent::Intent::Temporary, confidence: 0.6 }) }));
    r.a.poll_interruptions_at(now + Duration::from_secs(1));
    assert!(r.a.speech_held() && r.a.suspended_tasks() == 0 && r.a.flights.is_empty());
    assert_eq!(r.a.task.heard, "整理文件");
}

#[tokio::test]
async fn clear_all_discards_pending_routing_without_replaying_any_saved_task() {
    let mut r = handsfree("queue-clear");
    r.hear("整理文件", 1.0, 1.0);
    command(&mut r, "打开QQ");
    onset(&mut r);
    let now = Instant::now();
    r.a.on_listen(ListenEv::Words { text: "另一个请求".into(), began: now, ended: now, more: false });
    r.a.on_listen(ListenEv::SpeechFinished { failed: false });
    r.a.poll_interruptions_at(now + Duration::from_secs(1));
    let (id, task) = (r.a.pending_voice_route().unwrap(), r.a.task.id);
    r.a.on(Ev::ClearTasks);
    r.a.on(Ev::VoiceRouted(RoutedVoice { id, task, decision: Ok(crate::voice_intent::Decision { intent: crate::voice_intent::Intent::Temporary, confidence: 1.0 }) }));
    r.a.on_tick();
    assert_eq!(r.a.suspended_tasks(), 0);
    assert!(r.a.task.heard.is_empty() && r.a.flights.is_empty() && !r.a.speech_held());
    assert!(r.a.session.is_none());
    assert!(r.presses().is_empty());
}

#[tokio::test]
async fn a_detail_changing_a_pending_confirmation_invalidates_it_without_saving_a_task() {
    let mut r = handsfree("queue-confirm-detail");
    r.hear("发送消息给小王", 1.0, 1.0);
    let id = r.flight();
    r.reply(id, Action::AskConfirm { what: "发送消息给小王".into() });
    onset(&mut r);
    let now = Instant::now();
    r.a.on_listen(ListenEv::Words { text: "发给小明".into(), began: now, ended: now, more: false });
    r.a.on_listen(ListenEv::SpeechFinished { failed: false });
    settle_voice(&mut r, crate::voice_intent::Intent::Update);
    new_frame(&mut r);
    assert_eq!(r.a.suspended_tasks(), 0);
    assert!(r.a.confirm.is_none() && r.log().contains("not authorized"));
}

#[tokio::test]
async fn http_errors_are_not_low_confidence_and_more_speech_does_not_retry_them() {
    let mut r = handsfree("api-http-pause");
    r.hear("整理文件", 1.0, 1.0);
    onset(&mut r);
    let now = Instant::now();
    r.a.on_listen(ListenEv::Words { text: "打开QQ".into(), began: now, ended: now, more: false });
    r.a.on_listen(ListenEv::SpeechFinished { failed: false });
    r.a.poll_interruptions_at(now + Duration::from_secs(1));
    let id = r.a.pending_voice_route().unwrap();
    r.a.on(Ev::VoiceRouted(RoutedVoice { id, task: r.a.task.id, decision: Err("HTTP 503 Service Unavailable: sk-unit-private".into()) }));
    r.a.poll_interruptions_at(now + Duration::from_secs(1));
    assert!(r.a.voice_failure().unwrap().contains("503"));
    assert!(r.a.bar().unwrap().text.contains("503"));
    assert!(r.a.voice_retry_available() && r.a.speech_held());
    assert!(!r.a.voice_failure().unwrap().contains("sk-unit-private"));
    for _ in 0..3 {
        command(&mut r, "打开微信");
    }
    assert!(r.a.pending_voice_route().is_none(), "ordinary repeated speech must not retry an unavailable API");
    assert_eq!(r.a.task.heard, "整理文件");
    assert_eq!(r.a.suspended_tasks(), 0);
    r.a.on(Ev::RetryVoice);
    r.a.poll_interruptions_at(Instant::now() + Duration::from_secs(1));
    let retry = r.a.pending_voice_route().expect("explicit retry may send one new request");
    assert_ne!(id, retry);
    r.a.on(Ev::VoiceRouted(RoutedVoice {
        id: retry,
        task: r.a.task.id,
        decision: Ok(crate::voice_intent::Decision { intent: crate::voice_intent::Intent::Update, confidence: 0.99 }),
    }));
    r.a.poll_interruptions_at(Instant::now() + Duration::from_secs(1));
    new_frame(&mut r);
    assert!(r.a.voice_failure().is_none() && !r.a.voice_retry_available());
    assert!(r.a.task.heard.contains("打开微信"));
}

#[tokio::test]
async fn low_confidence_remains_distinct_from_a_service_failure() {
    let mut r = handsfree("api-low-confidence");
    r.hear("整理文件", 1.0, 1.0);
    onset(&mut r);
    let now = Instant::now();
    r.a.on_listen(ListenEv::Words { text: "听不明确的话".into(), began: now, ended: now, more: false });
    r.a.on_listen(ListenEv::SpeechFinished { failed: false });
    r.a.poll_interruptions_at(now + Duration::from_secs(1));
    let id = r.a.pending_voice_route().unwrap();
    r.a.on(Ev::VoiceRouted(RoutedVoice { id, task: r.a.task.id, decision: Ok(crate::voice_intent::Decision { intent: crate::voice_intent::Intent::Temporary, confidence: 0.3 }) }));
    r.a.poll_interruptions_at(now + Duration::from_secs(1));
    assert!(r.a.speech_held() && r.a.voice_failure().is_none());
    assert!(!r.a.voice_retry_available() && r.a.suspended_tasks() == 0);
}
