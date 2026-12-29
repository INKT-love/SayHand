# Reproduce the local transcription checks

This procedure exercises the original Rust transcription path against the supplied fixed-model loopback adapter. It does not start SayHand's desktop controller, record a microphone, or send audio to a cloud provider. The WAV files are synthetic speech and silence. Their adapter-returned text must not be used as a raw ASR accuracy benchmark.

## Prerequisites and files

Use Windows x64 with the Rust/C++ toolchain required by the project. Use a Python environment that has `sherpa_onnx`, `numpy` and `psutil`; the recorded Sherpa-ONNX installation was version 2.0.4. This material does not install packages or download a model automatically.

`tools/validation/local_sensevoice_adapter.py` is a byte-for-byte copy of the adapter used for the recorded run. It resolves its model files relative to its own location:

```text
tools/validation/
  local_sensevoice_adapter.py
  local-service.example.json
  local-asr.example.toml
  initialize_local_key.ps1
  model/
    model.int8.onnx
    tokens.txt
```

The recorded model distribution is [the sherpa-onnx SenseVoice repository at revision 2365baeacb507f821a0c8120fcee3d484dba7a07](https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/tree/2365baeacb507f821a0c8120fcee3d484dba7a07). Obtain `model.int8.onnx` and `tokens.txt` from that revision through its authorized distribution and check the hashes below. Neither file is bundled in Git or in the small test-evidence ZIP. The recorded files have these SHA-256 values:

| File | SHA-256 |
|---|---|
| `model.int8.onnx` | `c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51` |
| `tokens.txt` | `f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc` |

The adapter accepts PCM16 WAV through `POST /v1/audio/transcriptions`, checks a bearer key, and returns JSON containing `text`. Its model is fixed at startup and its recognizer uses `language="auto"`. It ignores the request's `model`, language, keyword and prompt text fields. It strips SenseVoice control tokens, applies NFKC, and normalizes `Q Q` and certain Chinese QQ command homophones. See the source for the exact regular expressions.

Extract the evidence ZIP's six spoken WAV fixtures and `silence.wav` to a local directory, for example `C:/validation/fixtures`. Verify their hashes against `transcription-results.json`. If you substitute your own synthetic WAV files, update the manifest's expected text and retain that fact in your new results; it is then a new experiment rather than a byte-identical replay of the recorded fixtures.

## Prepare configuration and the local key

Copy `tools/validation/local-service.example.json` to `C:/validation/local-service.json` and `tools/validation/local-asr.example.toml` to `C:/validation/local-asr.toml`, or use another local validation directory and edit the commands below. Use the same unoccupied loopback port in both; the templates use `18769`. The `owner_executable` value is deliberately a placeholder for a process that is not running. Do not start desktop automation merely to keep this validation service alive.

The copied adapter reads `%USERPROFILE%/.sayhand/<key_env>.dat` using Windows DPAPI. It does **not** load its key from a process environment variable or `.env`. Both the adapter and Rust configuration must name the same local key. The optional initializer generates a fresh random local-only key, stores it encrypted for the current Windows user, refuses to overwrite an existing file, and never prints the value:

```powershell
powershell.exe -NoProfile -File tools/validation/initialize_local_key.ps1
```

This command creates a credential file only when you run it. It does not connect an API account. If that validation key already exists, use the existing key deliberately or choose a new variable name with `-VariableName` and update both local configurations. Do not substitute an unrelated cloud account key.

Copy `docs/validation/asr-manifest.example.json` to your validation directory and edit its `config`, `output_directory` and every fixture `file` path. The full template contains the 11 recorded case types. Keep `config` as an absolute path. The `full_endpoint` and `bad_key` cases intentionally expect 404 and 401; they do not count as successful recognition. The language-hint case tests field tolerance only.

## Compile first, then start the service

From the validation branch checkout, compile and run the normal tests before starting the adapter:

```powershell
cargo test --bin sayhand -- vision:: conversation:: transcriber:: --test-threads=1
cargo test --bin sayhand actual_loopback_asr_through_original_transcriber --no-run
```

The adapter checks for its configured `sayhand.exe` owner every three seconds. If it has not seen that owner for 60 seconds, it shuts down. This validation intentionally uses an absent owner, so start it only after compilation has completed. In a separate terminal, using the Python environment containing the prerequisites:

```powershell
python tools/validation/local_sensevoice_adapter.py --config C:/validation/local-service.json
```

The adapter binds only `127.0.0.1`. Its unauthenticated `/health` endpoint reports readiness without returning the key. Wait for readiness, then immediately run the already-built manual test from the checkout terminal:

```powershell
$env:SAYHAND_VERIFY_MANIFEST = "C:/validation/asr-manifest.json"
cargo test --bin sayhand actual_loopback_asr_through_original_transcriber -- --ignored --nocapture --test-threads=1
```

The recorded 11-case manual test completed in about three seconds after the model was ready. That duration is not a guarantee for other hardware, model builds or fixtures. If compilation restarts or the absent-owner timeout expires, stop and inspect the logs before restarting the local service. No extra cloud requests are part of this procedure.

The test saves case outcomes to `output_directory`. For the recorded run, all 11 checks passed: nine HTTP 200 results and two expected HTTP rejections. A successful manual check verifies the specified local pipeline and expected fixture text only. It does not certify an arbitrary service as OpenAI-compatible, verify the effect of ignored hints, test a ChatGPT subscription, or measure real microphone/desktop latency.

The optional key-initialization script was syntax-checked only during this contribution; it was not run and no new credential was created for it. The recorded runs used a pre-existing local-only validation credential through the normal secure lookup.
