# Third-party transcription validation on Windows

This report supports issue #9. It tests the existing transcription path, without changing production behavior or adding a voice UI.

## Tested scope

- Upstream source: `7e628357a21cf06a6713ba03131ba428dfce9b7b` (includes PR #17).
- Windows x64, native Rust tests; no Wine.
- Real SenseVoice int8 inference through a loopback OpenAI-compatible HTTP adapter, not a canned-response server.
- The unchanged `Config::load`, `Config::transcriber`, `audio::read_wav`, `Transcriber::new`, and `Transcriber::write_down` paths load the configuration, read/resample PCM16 WAV and submit authenticated multipart requests.
- Six synthetic spoken fixtures plus silence. No real microphone, screen capture or desktop actions. The extra test module is ignored unless explicitly invoked with a manifest; it rejects non-loopback addresses.
- The local model and adapter SHA-256, synthetic fixture hashes, and individual outcomes are in `transcription-results.json`. The adapter source and credential-free templates are in `tools/validation`; the synthetic WAV files are supplied in the separate evidence ZIP rather than added to Git.

## Results

All 11 checks passed. The two HTTP errors are expected negative tests, not successful transcriptions. Test matching ignores punctuation, spacing and letter case. Results are the adapter-returned transcripts: before that comparison, the adapter removes SenseVoice control tokens, applies NFKC normalization and converts `Q Q` and certain command forms containing `扣扣`/`抠抠` to `QQ`. These synthetic samples are a compatibility check, not a raw-model accuracy or character-error-rate benchmark.

| Case | HTTP | Result | Request ms | Check |
|---|---:|---|---:|---|
| qq.wav | 200 | 打开QQ。 | 190 | pass |
| qq-chinese.wav | 200 | 打开QQ。 | 165 | pass |
| notepad.wav | 200 | 打开记事本。 | 205 | pass |
| browser.wav | 200 | 打开浏览器。 | 194 | pass |
| cancel.wav | 200 | 不要打开QQ。 | 231 | pass |
| sample.wav | 200 | 语音识别测试成功。 | 232 | pass |
| silence | 200 |  | 7 | pass |
| slash | 200 | 打开记事本。 | 192 | pass |
| language_hint | 200 | 打开记事本。 | 190 | pass |
| full_endpoint | 404 | expected rejection | 7 | pass |
| bad_key | 401 | expected rejection | 6 | pass |

Six spoken fixture requests took 165–232 ms (median 199.5 ms). The model was loaded before requests were submitted. This local synthetic-input measurement includes HTTP and ASR; it does not measure model startup, microphone onset, desktop execution, cloud latency, or human speech accuracy.

## Configuration already supported by upstream

Use an API **base URL**, not the full `/audio/transcriptions` endpoint. A trailing slash is accepted. With the full endpoint the current join duplicates the suffix; the test receives HTTP 404. This is documented rather than changed in this validation branch.

```toml
[provider.openai]
live = ""
transcribe = "openai"

[transcribe.openai]
url = "http://127.0.0.1:YOUR_PORT/v1"
model = "YOUR_ASR_MODEL"
key_env = "YOUR_SPEECH_API_KEY"
streaming_model = ""
languages = []
```

SayHand can load the key from its existing secure store, process environment, or adjacent `.env`; never put a raw key in the URL or TOML. The copied validation adapter specifically reads the Windows DPAPI secure-store file named by `key_env`, so an environment variable alone does not initialize this adapter. See `reproduce-local-asr.md` for its local-only initialization and startup steps. A ChatGPT-plan execution provider can use the same independent `[transcribe.openai]` configuration; this test exercises transcription only and does not test a subscription or execution model.

If hints are configured, current upstream sends `languages[]` and `keywords[]`. This adapter uses a fixed server-side model with `language="auto"` and reads only the multipart `file` field; it ignores the request's `model`, `languages[]`, `keywords[]` and other text fields. The `language_hint` case proves that an added `languages[]` field does not cause rejection; it does not prove that the hint affects recognition. `keywords[]` and request-level model selection were not separately validated. Other providers may require `language`/`prompt` instead; this report does not certify those providers. `streaming_model = ""` avoids sending the separate streaming-transcription protocol to a batch-only service. This is push-to-talk/batch recognition, not Live.

## Cloud validation boundary

The user authorized only their existing gateway, at most three synthetic requests and 30 seconds of audio, with confirmed estimated cost no higher than CNY 1. Its authenticated model list returned HTTP 200 with eight general models, no identified ASR model and no ASR pricing. Accordingly **zero cloud audio/transcription requests were sent**. Absence from a model list is not proof that an endpoint is unsupported. No cloud transcription compatibility, billing or accuracy claim is made, and no substitute provider was used.

## Reproduction

Run the normal regression tests first:

```powershell
cargo test --bin sayhand -- vision:: conversation:: transcriber:: --test-threads=1
```

The complete setup and timing-sensitive startup sequence are in `reproduce-local-asr.md`. Compile the test executable **before** starting the copied adapter: it shuts down after approximately 60 seconds without its configured SayHand owner process. With that loopback service running and an edited copy of `asr-manifest.example.json`:

```powershell
$env:SAYHAND_VERIFY_MANIFEST = "C:\validation\asr-manifest.json"
cargo test --bin sayhand actual_loopback_asr_through_original_transcriber -- --ignored --nocapture --test-threads=1
```

The manual test uses upstream's normal credential lookup without printing the key. It saves synthetic-case text and timing, and has no microphone or desktop execution path. The harness verifies the HTTP/transcription path; a loopback address alone does not attest a model's implementation or prove that an unrelated adapter never forwards to a cloud service. This recorded run used the fixed local SenseVoice implementation whose source and model hashes are identified above. Request retry behavior remains upstream's; this manual runner is deliberately restricted to a local service. Real cloud and microphone tests require their own explicit scope.
