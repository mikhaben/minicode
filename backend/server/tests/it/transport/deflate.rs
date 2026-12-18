use std::io::Read as _;

use flate2::read::DeflateDecoder;
use futures::StreamExt;
use minicode_protocol::ClientFrame;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use super::{Raw, Server, hello, req};
use crate::support::test_module::WAIT;

async fn message(raw: &mut Raw) -> Message {
    loop {
        let message = tokio::time::timeout(WAIT, raw.ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if matches!(message, Message::Text(_) | Message::Binary(_)) {
            return message;
        }
    }
}

fn inflate(message: Message) -> (usize, String) {
    let Message::Binary(bytes) = message else {
        panic!("expected a deflate binary frame, got {message:?}");
    };
    assert_eq!(bytes[0], 0x03);
    let declared = u32::from_be_bytes(bytes[1..5].try_into().unwrap()) as usize;
    let mut text = String::new();
    DeflateDecoder::new(&bytes[5..])
        .read_to_string(&mut text)
        .unwrap();
    (declared, text)
}

async fn connect(server: &Server, opted_in: bool) -> Raw {
    let mut raw = server.raw().await;
    let ClientFrame::Hello(mut hello) = hello("deflate") else {
        unreachable!();
    };
    if opted_in {
        hello.features.push("deflate-v1".to_owned());
    }
    raw.send(&ClientFrame::Hello(hello)).await;
    let welcome = message(&mut raw).await;
    let text = match welcome {
        Message::Text(text) => text.to_string(),
        other => inflate(other).1,
    };
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap()["t"],
        "welcome"
    );
    raw
}

#[tokio::test]
async fn deflate_roundtrip_large_frame() {
    let server = Server::start().await;
    let mut raw = connect(&server, true).await;
    let fixture = include_str!("../../captures/t3code/subagent/codex_transcript.ndjson");
    raw.send(&req(1, "test.echo", json!({"word": fixture}), None))
        .await;
    let compressed = message(&mut raw).await;
    let compressed_len = compressed.len();
    let (declared, text) = inflate(compressed);
    assert_eq!(declared, text.len());
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        json!({
            "t": "res", "id": 1, "ok": {"word": fixture}
        })
    );
    println!(
        "CH22 session fixture: {} source bytes, {declared} JSON bytes, {compressed_len} envelope bytes, ratio {:.6}",
        fixture.len(),
        compressed_len as f64 / declared as f64
    );
}

#[tokio::test]
async fn deflate_declares_exact_length() {
    let server = Server::start().await;
    let mut raw = connect(&server, true).await;
    let word = "é🙂".repeat(512);
    raw.send(&req(1, "test.echo", json!({"word": word}), None))
        .await;
    let (declared, text) = inflate(message(&mut raw).await);
    assert_eq!(declared, text.len());
    assert!(declared > text.chars().count());
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap()["ok"]["word"],
        word
    );
}

#[tokio::test]
async fn deflate_skips_small_frames() {
    let server = Server::start().await;
    let mut raw = connect(&server, true).await;
    raw.send(&req(1, "test.echo", json!({"word": "small"}), None))
        .await;
    let Message::Text(text) = message(&mut raw).await else {
        panic!("small responses stay text");
    };
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap()["ok"]["word"],
        "small"
    );
}

#[tokio::test]
async fn deflate_requires_opt_in() {
    let server = Server::start().await;
    let mut raw = connect(&server, false).await;
    let word = "x".repeat(4096);
    raw.send(&req(1, "test.echo", json!({"word": word}), None))
        .await;
    let Message::Text(text) = message(&mut raw).await else {
        panic!("unnegotiated responses stay text");
    };
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap()["ok"]["word"],
        word
    );
}

fn pieces(text: &str, max: usize) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let mut end = rest.len().min(max);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let (piece, tail) = rest.split_at(end);
        out.push(piece);
        rest = tail;
    }
    out
}

fn deflated(text: &str, level: u32) -> usize {
    use std::io::Write as _;
    let mut encoder =
        flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::new(level));
    encoder.write_all(text.as_bytes()).unwrap();
    encoder.finish().unwrap().len()
}

#[test]
#[ignore = "a benchmark: run it in the release profile"]
fn deflate_levels() {
    let mut inputs = vec![(
        "codex capture".to_owned(),
        include_str!("../../captures/t3code/subagent/codex_transcript.ndjson").to_owned(),
    )];
    if let Some(dir) = std::env::var_os("MINICODE_PERF_FRAMES") {
        for name in ["j1-delta.json", "j2-chat.json", "j2-full.json"] {
            let path = std::path::Path::new(&dir).join(name);
            inputs.push((name.to_owned(), std::fs::read_to_string(path).unwrap()));
        }
    }
    let runs = 10;
    for (name, text) in &inputs {
        for (split, max) in [
            (
                "512 KiB parts",
                minicode_host::internals::outbound::MULTIPLEXED_PART_BYTES,
            ),
            ("4 MiB parts", minicode_protocol::MAX_FRAME_BYTES),
        ] {
            let messages = pieces(text, max);
            for level in [1, 3, 6] {
                let mut totals = Vec::new();
                let mut largest = Vec::new();
                let mut bytes = 0;
                for _ in 0..runs + 2 {
                    let mut total = std::time::Duration::ZERO;
                    let mut slowest = std::time::Duration::ZERO;
                    bytes = 0;
                    for message in &messages {
                        let started = std::time::Instant::now();
                        bytes += deflated(message, level);
                        let took = started.elapsed();
                        total += took;
                        slowest = slowest.max(took);
                    }
                    totals.push(total.as_secs_f64() * 1e3);
                    largest.push(slowest.as_secs_f64() * 1e3);
                }
                totals.drain(..2);
                largest.drain(..2);
                totals.sort_by(f64::total_cmp);
                largest.sort_by(f64::total_cmp);
                println!(
                    "CH22 {name}, {split}, level {level}: {} bytes in {} messages -> {bytes} \
                     (ratio {:.3}); compress {:.2} ms in all (runs {runs}, {:.2}..{:.2}), \
                     slowest message {:.2} ms",
                    text.len(),
                    messages.len(),
                    bytes as f64 / text.len() as f64,
                    totals[runs / 2],
                    totals[0],
                    totals[runs - 1],
                    largest[runs / 2],
                );
            }
        }
    }
}
