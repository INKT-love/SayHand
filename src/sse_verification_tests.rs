//! Tests for both consumers of the shared SSE helper; production parsing is unchanged.
use super::*;
use crate::auth::Auth;
use crate::config::Provider;
use crate::key::Key;
use crate::log::Log;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn sse_verification_accepts_whitespace_and_skips_non_data_fields() {
    for line in [b"data:{\"ok\":true}\n".as_slice(), b"data: {\"ok\":true}\r\n", b"data:\t{\"ok\":true}\r\n"] {
        assert_eq!(sse_json(line), Some(json!({"ok":true})));
    }
    for line in [b":heartbeat\n".as_slice(), b"event: response.completed\n", b"id:4\n", b"retry:1000\n", b"\n", b"data:\r\n", b"data:[DONE]\n", b"data:not-json\n"] {
        assert!(sse_json(line).is_none());
    }
}

#[tokio::test]
async fn sse_verification_http_pieces_survive_every_byte_boundary() {
    let input = ":heartbeat\r\nid:8\r\nevent:x\r\ndata:{\"type\":\"first\",\"text\":\"你好\"}\r\n\r\ndata: {\"type\":\"second\"}\n\ndata:[DONE]\n\n";
    for size in [1, 2, 5, 13, 1024] {
        let chunks = input.as_bytes().chunks(size).map(|b| Ok::<_, reqwest::Error>(bytes::Bytes::copy_from_slice(b))).collect::<Vec<_>>();
        let mut pieces = Pieces::Http { buf: vec![], stream: Box::pin(futures_util::stream::iter(chunks)) };
        assert_eq!(pieces.next().await.unwrap().unwrap()["text"], "你好");
        assert_eq!(pieces.next().await.unwrap().unwrap()["type"], "second");
        assert!(pieces.next().await.unwrap().is_none());
    }
}

async fn server() -> (String, tokio::sync::mpsc::UnboundedReceiver<Value>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (send, got) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut turn = 0;
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut bytes = vec![];
            let head = loop {
                assert!(socket.read_buf(&mut bytes).await.unwrap() > 0);
                if let Some(p) = bytes.windows(4).position(|w| w == b"\r\n\r\n") { break p + 4 }
            };
            let headers = String::from_utf8_lossy(&bytes[..head]).to_lowercase();
            let length = headers.lines().find_map(|s| s.strip_prefix("content-length: ")).unwrap().trim().parse::<usize>().unwrap();
            while bytes.len() < head + length { assert!(socket.read_buf(&mut bytes).await.unwrap() > 0); }
            send.send(serde_json::from_slice(&bytes[head..head + length]).unwrap()).unwrap();
            turn += 1;
            let output = if turn == 1 {
                json!([{"type":"function_call","id":"f1","call_id":"c1","name":"done","arguments":"{}"}])
            } else { json!([{"type":"message","role":"assistant","content":[{"type":"output_text","text":"收到"}]}]) };
            let event = json!({"type":"response.completed","response":{"id":format!("r{turn}"),"output":output,"usage":{}}});
            let body = format!(":heartbeat\r\nid:{turn}\r\nevent:response.completed\r\ndata:{event}\r\n\r\n");
            socket.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len()).as_bytes()).await.unwrap();
            for part in body.as_bytes().chunks(7) { socket.write_all(part).await.unwrap(); }
        }
    });
    (url, got)
}

#[tokio::test]
async fn sse_verification_stateless_conversation_keeps_history_across_no_space_turns() {
    let (url, mut got) = server().await;
    let dir = std::env::temp_dir().join(format!("sayhand-sse-real-path-{}", std::process::id()));
    let provider = Provider { url, ..Provider::default() };
    let line = crate::conversation::Line::telling_all(provider, Auth::Key(Key::fake("test")), Log::open(&dir, false).unwrap(), reqwest::Client::new());
    let number = line.number().unwrap();
    let mut first = line.ask(number, json!({"input":[{"role":"user","content":"one"}],"stream":true}), None).unwrap();
    let event = tokio::time::timeout(Duration::from_secs(5), first.events.recv()).await.unwrap().unwrap();
    assert_eq!(event["response"]["id"], "r1");
    let mut second = line.ask(number, json!({"previous_response_id":"r1","input":[{"type":"function_call_output","call_id":"c1","output":"done"},{"role":"user","content":"two"}],"stream":true}), None).unwrap();
    let event = tokio::time::timeout(Duration::from_secs(5), second.events.recv()).await.unwrap().unwrap();
    assert_eq!(event["response"]["id"], "r2");
    let a = got.recv().await.unwrap(); let b = got.recv().await.unwrap();
    assert_eq!(a["input"].as_array().unwrap().len(), 1);
    assert_eq!(b["input"].as_array().unwrap().len(), 4);
    assert_eq!(b["input"][1]["call_id"], "c1");
    assert_eq!(b["input"][2]["type"], "function_call_output");
    assert!(b.get("previous_response_id").is_none(), "history is replayed locally");
    drop((line, first, second));
    let _ = std::fs::remove_dir_all(dir);
}
