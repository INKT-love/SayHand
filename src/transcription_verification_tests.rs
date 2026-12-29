//! Explicitly invoked real-model check. Never records the microphone or contacts a cloud service.
use super::*;
use crate::config::{Budget, Config, Price};
use std::path::PathBuf;

#[tokio::test]
#[ignore = "manual: requires a running loopback ASR model and SAYHAND_VERIFY_MANIFEST"]
async fn actual_loopback_asr_through_original_transcriber() {
    let manifest = PathBuf::from(std::env::var_os("SAYHAND_VERIFY_MANIFEST").expect("explicit manifest required"));
    let input: Value = serde_json::from_str(&std::fs::read_to_string(&manifest).unwrap()).unwrap();
    let settings = std::path::Path::new(input["config"].as_str().unwrap());
    let cfg = Config::load(settings, None, None).unwrap().beside(settings.parent().unwrap());
    let to = cfg.transcriber().unwrap();
    let url = reqwest::Url::parse(&to.url).unwrap();
    assert_eq!(url.host_str(), Some("127.0.0.1"), "this manual test only permits loopback");
    let dir = PathBuf::from(input["output_directory"].as_str().unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    let ledger = Ledger::open(&dir.join("actual-local-costs.jsonl"), Budget::default(), Price::default()).unwrap();
    let log = Log::open(&dir.join("actual-local-logs"), false).unwrap();
    let mut results = vec![];
    let normalized = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_uppercase).collect::<String>();
    let cases = input["cases"].as_array().unwrap();
    assert!(!cases.is_empty(), "the manifest must contain at least one explicit case");
    for case in cases {
        let sound = crate::audio::read_wav(std::path::Path::new(case["file"].as_str().unwrap())).unwrap().concat();
        let mut service = to.clone();
        match case["mode"].as_str().unwrap_or("base") {
            "slash" => service.url += "/",
            "full_endpoint" => service.url += "/audio/transcriptions",
            "language_hint" => service.languages = vec!["zh".into()],
            "base" | "bad_key" => {}
            mode => panic!("unknown validation mode: {mode}"),
        }
        let bad_key = case["mode"] == "bad_key";
        let key = if bad_key { Key::from("VALIDATION_INVALID_KEY", "validation-invalid").unwrap() } else { cfg.key(&service.key_env).unwrap() };
        let by = Transcriber::new(service, key).unwrap();
        let now = Instant::now();
        let response = by.write_down(&sound, &ledger, &log).await;
        let ms = now.elapsed().as_millis() as u64;
        let expected_status = case["expected_http_error"].as_u64();
        let (passed, text, status) = match response {
            Ok(text) => (expected_status.is_none() && normalized(&text) == normalized(case["expected"].as_str().unwrap()), Some(text), Some(200)),
            Err(error) => {
                let message = format!("{error:#}");
                let status = [400, 401, 404, 422, 500].into_iter().find(|code| message.contains(&format!("HTTP {code}")));
                (expected_status == status && status.is_some(), None, status)
            }
        };
        results.push(json!({"case":case["name"],"mode":case["mode"],"passed":passed,"text":text,"http_status":status,
            "elapsed_ms":ms,"audio_seconds":sound.len() as f64 / RATE as f64,"expected":case["expected"]}));
    }
    let passed = results.iter().all(|row| row["passed"] == true);
    let report = json!({"upstream_commit":input["upstream_commit"],"service_kind":"user-supplied loopback ASR","microphone_recorded":false,"desktop_actions":false,"direct_cloud_requests":0,"results":results,"passed":passed});
    std::fs::write(dir.join("actual-local-asr-results.json"), serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    assert!(passed, "see actual-local-asr-results.json for synthetic-fixture results");
}
