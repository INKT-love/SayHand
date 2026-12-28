# Third-party API setup

[中文](third-party-api.zh-CN.md)

The desktop model must support **image input and tool calls**. Define a named provider in settings.toml and select it in [model]. Store its key in the environment or the adjacent .env file. key_env is the variable name, never the key.

## Supported formats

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

## Parameters and validation

Non-Responses requests omit store, service_tier, previous_response_id, and configuration_update. Non-default reasoning effort currently maps only to Chat Completions reasoning_effort; provider-specific Anthropic/Gemini thinking budgets are not exposed.

For Chat Completions, output limits use max_completion_tokens with GPT-5 or newer and o1/o3/o4 model names; other model names use max_tokens.

Tests use local HTTP fixtures for paths/authentication, JSON/SSE, streamed tool arguments, multi-turn results, signatures, and usage conversion. They do not use real credentials or billed inference to certify individual providers. Actual desktop performance depends on the model's vision and tool capabilities.
