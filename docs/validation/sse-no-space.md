# PR #17 validation on native Windows

Base: upstream `7e628357a21cf06a6713ba03131ba428dfce9b7b`. PR #17 was already merged; production SSE code is unchanged here. There is no competing fix or duplicate upstream PR.

The native Windows run of `cargo test --bin sayhand -- vision:: conversation:: transcriber:: --test-threads=1` passes 30 tests, with one explicit manual-only real-ASR test ignored. The manual real-model test was separately invoked and passed all 11 checks described in `third-party-transcription.md`.

Three added tests cover:

1. The existing shared `sse_json` accepts both `data:{...}` and `data: {...}`, LF/CRLF and JSON whitespace, and skips heartbeat/comment, event, id, retry, empty, malformed and `[DONE]` lines.
2. `Pieces::Http` reads a mixed stream fragmented at 1, 2, 5, 13 and 1024 bytes, including UTF-8 Chinese and CRLF split across chunk boundaries.
3. `conversation::Line::telling_all` consumes actual loopback HTTP SSE without spaces for two turns. The second request retains the first user input, function call and result, and resolves the prior response ID locally; it does not lose the conversation.

As a negative control, temporarily restoring only the old `data: ` requirement makes all three added tests fail. Restoring PR #17's parser makes the full 30-test subset pass again. No production changes from the negative control are retained.

This validates the framing fix and local stateless history replay. It does not constitute a live Alibaba Cloud account test, nor does it claim support for arbitrary multiline SSE payloads, different API schemas, or every service's tool behavior.
