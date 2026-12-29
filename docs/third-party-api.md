# Third-party API setup

[中文](third-party-api.zh-CN.md)

The desktop model must support **image input and tool calls**. Connect a custom API in Settings or define it in settings.toml. Never put keys in settings.toml or URLs.

## Connect in Settings

1. Choose **Custom API** on the first-run account page. Existing users can choose the Custom API model or open Account in Settings.
2. Enter a profile name, format, API URL, model and key. Save multiple profiles and switch between them with Saved profiles. Responses, Chat Completions, Anthropic Messages and Gemini generateContent have explicit format choices.
3. Advanced options include reasoning effort, output token limit and a custom authentication header. Service default omits the reasoning parameter; the model must support any explicit effort selected. Native Anthropic/Gemini thinking budgets are not mapped.
4. Speech transcription offers typing only, hold-to-talk, and hands-free after a pause. Speech can use its own URL and key. The current transcription configuration is shared between custom profiles.
5. Click **Save and use**. Keys are encrypted with Windows DPAPI in the current user's `.sayhand` folder. Leave a stored key blank to retain it; changing the service URL requires re-entry. File-based setup can still use environment variables or an adjacent `.env`; `key_env` names the variable.

API and speech checks only read their model lists. Reachability does not certify inference or transcription, and saving does not submit a generation request.

Settings shows running, paused, listening and connection status. **Show status island** restores the island at the top of the screen; connecting a custom account and completing onboarding also restores it.

## Supported formats

Voice routing distinguishes low confidence from API failures. HTTP failures show the selected model and status (for example HTTP 503); connection, timeout and incomplete-response errors have separate messages and sanitized log fields. Ordinary speech does not automatically repeat a failed API request. After checking the model/API, click Retry API in Settings or explicitly say “retry”; this resubmits the last voice-routing request.

Check the service's actual model IDs before switching models. Loading a configuration or reaching its model-list endpoint does not certify arbitrary model names. Confirm unlisted models with the provider; HTTP errors must not be presented as misunderstood speech.

| endpoint | POST path relative to url | Default authentication |
|---|---|---|
| responses | responses | Authorization: Bearer |
| chat_completions (alias: chat/completions) | chat/completions | Authorization: Bearer |
| messages (alias: anthropic) | messages | x-api-key and anthropic-version |
| generate_content (alias: gemini) | models/MODEL:generateContent, or streamGenerateContent?alt=sse | x-goog-api-key |

All four formats support screenshots, tool definitions/results, locally replayed conversation history, JSON, and SSE. Parallel chat tool calls and fragmented arguments are handled. Anthropic thinking signatures and Gemini thought signatures are retained in history. Reported usage is mapped to SayHand's cost ledger; omitted usage cannot be measured accurately.

The existing GET models, POST audio/transcriptions, and optional Realtime speech paths use the same URL joining rules. Realtime/WebRTC still requires the OpenAI speech protocol used by SayHand. Chat compatibility alone does not imply speech compatibility.

## OpenAI-compatible gateway

Replace the URL, model, and environment variable name:

    [model]
    provider = "gateway"

    [provider.gateway]
    api = "openai"
    endpoint = "chat_completions"
    url = "https://example.com/v1"
    model = "your-vision-model"
    key_env = "GATEWAY_API_KEY"
    max_output_tokens = 8192
    live = ""

api chooses the existing prompt/default family (openai or deepseek). endpoint independently chooses the HTTP format. For a Responses-compatible gateway, set endpoint to responses.

url accepts a base URL or a complete endpoint such as https://example.com/v1/chat/completions. Recognized complete endpoints infer the format unless endpoint is explicit. Gateway prefixes, version paths, and query parameters are preserved. No version prefix is invented; include the version required by your service.

Third parties default to HTTP with local history replay, so [model] session = true works without WebSockets. Set websocket = true only for a service implementing Responses WebSockets. Official OpenAI defaults remain unchanged. Third parties do not request the fast service tier by default.

## Anthropic Messages

    [model]
    provider = "claude"

    [provider.claude]
    api = "openai"
    endpoint = "messages"
    url = "https://api.anthropic.com/v1"
    model = "your-claude-model"
    key_env = "ANTHROPIC_API_KEY"
    max_output_tokens = 8192

Messages requires an output limit; it defaults to 8192 if omitted.

## Native Gemini

    [model]
    provider = "gemini"

    [provider.gemini]
    api = "openai"
    endpoint = "generate_content"
    url = "https://generativelanguage.googleapis.com/v1beta"
    model = "your-gemini-model"
    key_env = "GEMINI_API_KEY"

The configured model determines the model segment even when url is a complete generation endpoint. The key is sent in a header, never in the query.

## Azure and custom key headers

    [model]
    provider = "azure"

    [provider.azure]
    api = "openai"
    endpoint = "chat_completions"
    url = "https://example.openai.azure.com/openai/deployments/your-deployment?api-version=YOUR_API_VERSION"
    model = "your-deployment"
    key_env = "AZURE_OPENAI_API_KEY"
    key_header = "api-key"
    websocket = false

key_header overrides the header that carries the raw API key. Otherwise the defaults in the table apply. URLs containing credentials or fragments are rejected. ChatGPT plan authentication remains restricted to the official OpenAI Responses URL.

## Separate speech transcription

For an OpenAI-compatible audio service:

    [transcribe.openai]
    url = "https://speech.example.com/v1"
    key_env = "SPEECH_API_KEY"
    model = "whisper-1"
    streaming_model = ""
    languages = ["en"]
    keywords = ["SayHand"]

A single language uses the standard language form field; multilingual hints and keywords use prompt. Without independent speech settings, Responses/Chat Completions services can reuse their address and key. Anthropic/Gemini use the separate OpenAI speech configuration instead of reusing their text API credentials.

Third parties do not enable streaming transcription by default. If an existing settings file explicitly sets streaming_model, adjust it to the service's capabilities. Clicking the ball and typing lets you check the desktop model before configuring speech.

## Independent live voice

Settings → Independent live voice is available with DeepSeek, OpenAI, and custom execution models. A separate voice model continuously receives audio, transcribes it, and decides when to hand off; the selected vision/tool model keeps executing desktop tasks. Voice and execution can use different services, URLs, and keys. This uses the existing OpenAI Live protocol, not an ordinary chat endpoint or the Realtime transcription protocol.

Enter the voice service URL, model (for example `gpt-live-1.2`), and key, then enable and save. Enabling starts a continuous microphone session, sends audio to that service, and incurs its usage charges. Screen sharing with the voice service is off by default and must be explicitly selected; the execution model still receives the screenshots it needs.

Check model list sends only GET models. It starts no microphone or Live session and cannot certify WebSocket, Live session, or decision support. Connection failures do not switch to another paid provider. This reuses the project's existing Live session/decision flow; latency, interruption judgment, and task continuity still need validation against the chosen service. It does not guarantee all Skydive behavior.

See `examples/third-party-live.toml`. The execution provider's `live` selects the voice model; `[live] url` and `key_env` independently select its service. `[live] model` remembers the voice model when returning from push-to-talk. Keys are stored with Windows DPAPI; changing the voice URL requires re-entering the key. When editing an execution API, select Independent Live enabled to keep its separate voice settings. Disabling Live returns to push-to-talk while keeping existing transcription settings.

### Incremental Live execution

Live input is merged into versioned turns. A clearly named application can open before the sentence ends while later details update the same task. Brief transcript bursts are coalesced; semantic commits for continued details are spaced at least 350 ms apart. This excludes recognition, network, and model latency and is not an end-to-end performance guarantee.

Ordinary details let an already requested running step finish. Corrections and ASR rewrites cancel older plans and wait for actual or partial execution outcomes. Equal-length replacements also invalidate old plans; late response tails cannot replace current context. Live's explicit application-opening suggestions retain the quick path with the same semantic and version checks.

While speech continues, explicitly requested app opening, pointer movement, and scrolling can start. Clicks, typing, shortcuts, dragging, and held keys wait for speech to settle and are replanned from a fresh screenshot instead of replaying cached actions. Consequential operations still require confirmation; corrections and task switches do not inherit an earlier approval. Only an explicit, confident temporary request saves the task. New speech awaiting a decision prevents automatic returns.

Event IDs are deduplicated within a 128-event window. Decisions with source references bind to that source; negated or rewritten prefixes cannot start. Services without source references bind to the latest transcript and still depend on the model's judgment; arbitrary gateway event correlation cannot be guaranteed. A turn is limited to 16 KiB and overflow pauses execution instead of acting on truncated input. Disconnects fence stale execution; reconnects await new instructions or explicit resume.

The island and Settings distinguish listening, waiting, working while listening, and correcting. Scheduling logs record versions, turns, lengths, and dispatch timing. `live_first_action.ms` measures from the first received transcript to first action dispatch, not microphone onset. Audio-only Live also receives current-task and execution-result summaries to distinguish details from temporary tasks. The Chinese acceptance checklist is in `incremental-live-checklist.zh-CN.md`.

## Hands-free with third-party APIs

Hands-free detects speech and pauses locally, calls the configured transcription service, and sends the recognized text to the selected desktop model. It does not require OpenAI Realtime or switch to a cloud Live model. A compatible local service, such as a SenseVoice adapter, can keep raw audio on the PC.

For file-based setup, set these in the active provider:

    live = "transcribe"
    transcribe = "openai"

Configure `[transcribe.openai]` with the service URL, model and key variable. Set `streaming_model = ""` for a local batch service. SayHand does not install or launch that service.

This mode keeps the microphone open. Local voice detection pauses execution before transcription or a model response. Brief pauses are merged, and duplicate recognition and fillers are filtered. The selected model then makes one text-only intent decision: details/corrections update the current task; only a highly confident independent request saves it as a temporary task and returns when done. Background narration, non-commands and fragments do not directly create tasks; uncertain/failed decisions stay paused. Intent routing uses the selected API's text-request allowance or billing. Audio stays local only when the transcription endpoint is local; the execution model still receives text and screenshots.

| Intent | Say or use |
|---|---|
| Insert a temporary request | Make a clear independent request, such as “open QQ first, then return to sorting the files” |
| Return earlier | “resume previous task”, or the Saved task row in Settings |
| Continue the currently interrupted task | “continue” or “resume” |
| Correct the current request | “actually…”, “change it to…”, or “不对，改成…” |
| Discard the nearest saved task | “cancel previous task” |
| Stop the current task and disable automatic returns | Say “stop” or press Esc twice; saved tasks remain available for explicit resume |
| Stop and pause continuous listening | Click Stop on the status island |
| Inspect or clear incorrectly saved tasks | Expand Saved tasks in Settings; confirm Stop and clear tasks, or say “clear all tasks” |

Nested requests return in order, with up to eight saved tasks. Progress is held in the current process; exiting/restarting does not retain this list. A return uses a new screenshot and recorded outcomes rather than replaying the previous action queue. Completed, partially typed and uncertain steps are recorded. Pending confirmations do not carry permission into a resumed task.

An empty recognition resumes the interrupted task; transcription or intent-routing failures keep it paused for a repeat or explicit resume. Uncertain intent requests are not automatically retried. Clear stops the current and saved tasks and pauses listening; logs are kept and saved tasks are not executed. Interruptions cannot undo actions that already took effect. Detection/routing depends on microphone, noise, transcription and model quality; it has no speaker identity check and does not reproduce every cloud Live speech feature.

## Parameters and validation

Non-Responses requests omit store, service_tier, previous_response_id, and configuration_update. Non-default reasoning effort currently maps only to Chat Completions reasoning_effort; provider-specific Anthropic/Gemini thinking budgets are not exposed.

For Chat Completions, output limits use max_completion_tokens with GPT-5 or newer and o1/o3/o4 model names; other model names use max_tokens.

Tests use local HTTP fixtures for paths/authentication, JSON/SSE, streamed tool arguments, multi-turn results, signatures, and usage conversion. They do not use real credentials or billed inference to certify individual providers. Actual desktop performance depends on the model's vision and tool capabilities.
