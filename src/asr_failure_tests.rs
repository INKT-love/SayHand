//! Synthetic audio and loopback HTTP only; no microphone, desktop input or paid inference.
use super::*;
use crate::config::{Api, Budget};
use crate::key::Key;
use crate::transcriber::tests as service;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

type Answer = tokio::sync::oneshot::Sender<(u16, &'static str)>;

async fn controlled() -> (String, mpsc::UnboundedReceiver<(usize, Answer)>) {
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/", tcp.local_addr().unwrap());
    let (sent, received) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = tcp.accept().await {
            let sent = sent.clone();
            tokio::spawn(async move {
                let mut bytes = vec![];
                let end = loop {
                    if socket.read_buf(&mut bytes).await.unwrap_or(0) == 0 {
                        return;
                    }
                    if let Some(end) = bytes.windows(4).position(|s| s == b"\r\n\r\n") {
                        break end + 4;
                    }
                };
                let head = String::from_utf8_lossy(&bytes[..end]).to_lowercase();
                let length = head.lines().find_map(|l| l.strip_prefix("content-length: ")).unwrap().trim().parse::<usize>().unwrap();
                while bytes.len() < end + length {
                    if socket.read_buf(&mut bytes).await.unwrap_or(0) == 0 {
                        return;
                    }
                }
                let wav = bytes.windows(4).position(|s| s == b"RIFF").unwrap();
                let samples = u32::from_le_bytes(bytes[wav + 40..wav + 44].try_into().unwrap()) as usize / 2;
                let (answer, wait) = tokio::sync::oneshot::channel();
                if sent.send((samples, answer)).is_err() {
                    return;
                }
                let Ok((status, text)) = wait.await else {
                    return;
                };
                let text = json!({"text":text}).to_string();
                let _ = socket.write_all(format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len()).as_bytes()).await;
            });
        }
    });
    (address, received)
}

fn fixture(name: &str, url: &str) -> (Arc<Transcriber>, Ledger, Log, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("sayhand-asr-v03-{name}-{}", std::process::id()));
    let log = Log::open(&dir, false).unwrap();
    let ledger = Ledger::open(&dir.join("costs.jsonl"), Budget::default(), Default::default()).unwrap();
    let by = Arc::new(Transcriber::new(service::to(Api::OpenAi, url), Key::fake("unit-test")).unwrap());
    (by, ledger, log, dir)
}

fn feed(tx: &mpsc::UnboundedSender<Vec<i16>>, sound: &[i16]) {
    for chunk in sound.chunks_exact(audio::CHUNK) {
        if tx.send(chunk.to_vec()).is_err() {
            break;
        }
    }
}

fn phrase(seconds: f64, quiet: f64) -> Vec<i16> {
    [service::speech(seconds), vec![0; (audio::RATE as f64 * quiet) as usize]].concat()
}

async fn request(rx: &mut mpsc::UnboundedReceiver<(usize, Answer)>) -> (usize, Answer) {
    tokio::time::timeout(Duration::from_secs(3), rx.recv()).await.unwrap().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failed_asr_workers_stop_background_uploads_until_explicit_restart() {
    for status in [404, 503] {
        let (url, mut requests) = controlled().await;
        let (by, ledger, log, dir) = fixture(&format!("stop-{status}"), &url);
        for _ in 0..2 {
            let (audio, sound) = mpsc::unbounded_channel();
            let (send, mut events) = mpsc::unbounded_channel();
            let worker = tokio::spawn(listen(by.clone(), sound, Gate::default(), ledger.clone(), log.clone(), move |e| {
                let _ = send.send(e);
            }));
            feed(&audio, &phrase(0.6, 0.8));
            request(&mut requests).await.1.send((status, "unavailable")).unwrap();
            loop {
                match tokio::time::timeout(Duration::from_secs(3), events.recv()).await.unwrap().unwrap() {
                    ListenEv::TranscriptionFailed(error) => {
                        assert!(error.contains(&status.to_string()));
                        break;
                    }
                    ListenEv::Words { .. } => panic!("failed audio cannot authorize words"),
                    _ => {}
                }
            }
            worker.await.unwrap();
            assert!(audio.send(vec![0; audio::CHUNK]).is_err());
            assert!(requests.try_recv().is_err(), "a failed request is not retried");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn withdrawn_in_flight_cuts_cannot_fail_or_replace_the_newer_sentence() {
    let (url, mut requests) = controlled().await;
    let (by, ledger, log, dir) = fixture("withdraw-inflight", &url);
    let (audio, sound) = mpsc::unbounded_channel();
    let (send, mut events) = mpsc::unbounded_channel();
    let worker = tokio::spawn(listen(by, sound, Gate::default(), ledger, log, move |e| {
        let _ = send.send(e);
    }));
    feed(&audio, &phrase(0.7, 0.24));
    let old = request(&mut requests).await.1;
    feed(&audio, &phrase(0.7, 0.8));
    let current = request(&mut requests).await.1;
    old.send((503, "old cut failed")).unwrap();
    current.send((200, "完整的新语句")).unwrap();
    loop {
        match tokio::time::timeout(Duration::from_secs(3), events.recv()).await.unwrap().unwrap() {
            ListenEv::Words { text, .. } => {
                assert_eq!(text, "完整的新语句");
                break;
            }
            ListenEv::TranscriptionFailed(error) => panic!("withdrawn source failed the current speech: {error}"),
            _ => {}
        }
    }
    drop(audio);
    worker.await.unwrap();
    assert!(requests.try_recv().is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pending_speculative_cuts_are_discarded_before_upload_and_results_stay_ordered() {
    let (url, mut requests) = controlled().await;
    let (by, ledger, log, dir) = fixture("withdraw-pending", &url);
    let (audio, sound) = mpsc::unbounded_channel();
    let (send, mut events) = mpsc::unbounded_channel();
    let worker = tokio::spawn(listen(by, sound, Gate::default(), ledger, log, move |e| {
        let _ = send.send(e);
    }));
    feed(&audio, &phrase(0.6, 0.8));
    let first = request(&mut requests).await.1;
    feed(&audio, &phrase(0.6, 0.8));
    let second = request(&mut requests).await.1;
    feed(&audio, &phrase(0.7, 0.24));
    feed(&audio, &phrase(0.7, 0.8));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(requests.try_recv().is_err(), "only two uploads may be in flight");
    first.send((200, "一")).unwrap();
    let (samples, third) = request(&mut requests).await;
    assert!(samples > audio::RATE as usize, "the withdrawn short cut was replaced by the complete sentence");
    third.send((200, "三")).unwrap();
    second.send((200, "二")).unwrap();
    drop(audio);
    worker.await.unwrap();
    let words = std::iter::from_fn(|| events.try_recv().ok())
        .filter_map(|e| match e {
            ListenEv::Words { text, .. } => Some(text),
            ListenEv::TranscriptionFailed(e) => panic!("{e}"),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(words, ["一", "二", "三"]);
    assert!(requests.try_recv().is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_asr_services_have_a_bounded_backlog_and_close_instead_of_growing_forever() {
    let (url, mut requests) = controlled().await;
    let (by, ledger, log, dir) = fixture("backlog", &url);
    let (audio, sound) = mpsc::unbounded_channel();
    let (send, mut events) = mpsc::unbounded_channel();
    let worker = tokio::spawn(listen(by, sound, Gate::default(), ledger, log, move |e| {
        let _ = send.send(e);
    }));
    for _ in 0..8 {
        feed(&audio, &phrase(0.6, 0.8));
    }
    loop {
        if let ListenEv::TranscriptionFailed(error) = tokio::time::timeout(Duration::from_secs(3), events.recv()).await.unwrap().unwrap() {
            assert!(error.contains("队列") || error.contains("queue"));
            break;
        }
    }
    worker.await.unwrap();
    assert!(audio.send(vec![0; audio::CHUNK]).is_err());
    for _ in 0..IN_FLIGHT {
        request(&mut requests).await.1.send((200, "迟到结果")).unwrap();
    }
    assert!(requests.try_recv().is_err(), "queued recordings were never uploaded after overflow");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn held_asr_failures_return_an_error_instead_of_partial_words_or_a_batch_fallback() {
    let (url, mut requests) = controlled().await;
    let (by, ledger, log, dir) = fixture("held-failed-tail", &url);
    let (audio, sound) = mpsc::unbounded_channel();
    let (send, mut words) = mpsc::unbounded_channel();
    let worker = tokio::spawn(along(
        by,
        sound,
        Arc::new(AtomicBool::new(false)),
        ledger,
        log,
        (
            move |s: SoFar| {
                let _ = send.send(s.words);
            },
            |_| (),
        ),
    ));
    feed(&audio, &phrase(0.8, 1.0));
    request(&mut requests).await.1.send((200, "已识别的前半句")).unwrap();
    assert_eq!(tokio::time::timeout(Duration::from_secs(3), words.recv()).await.unwrap().unwrap(), "已识别的前半句");
    feed(&audio, &phrase(0.8, 1.0));
    request(&mut requests).await.1.send((503, "failed tail")).unwrap();
    let error = tokio::time::timeout(Duration::from_secs(3), worker).await.unwrap().unwrap().unwrap_err();
    assert!(error.contains("503"));
    assert!(audio.send(vec![0; audio::CHUNK]).is_err());
    assert!(requests.try_recv().is_err());
    let _ = std::fs::remove_dir_all(dir);
}
