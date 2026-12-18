use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use axum::extract::ws::Message;
use futures::Sink;
use minicode_host::internals::outbound::{
    MULTIPLEXED_PART_BYTES, Outbound, Resume, SubFrame, SubState, next_local,
};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::{EndReason, Outcome, ServerFrame, TopicKind, parts};
use minicode_runtime::{TopicItem, TopicStep, watch_stream};
use serde_json::json;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

struct HeldSink {
    permits: mpsc::UnboundedReceiver<()>,
    messages: mpsc::UnboundedSender<Message>,
}

impl Sink<Message> for HeldSink {
    type Error = std::io::Error;
    fn poll_ready(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.permits.poll_recv(cx).map(|_| Ok(()))
    }
    fn start_send(self: Pin<&mut Self>, message: Message) -> Result<(), Self::Error> {
        self.messages.send(message).unwrap();
        Ok(())
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }
    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }
}

struct Writer {
    out: Outbound,
    permit: mpsc::UnboundedSender<()>,
    messages: mpsc::UnboundedReceiver<Message>,
    closed: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Writer {
    fn new(multiplexed: bool) -> Self {
        Self::with_deflate(multiplexed, false)
    }
    fn with_deflate(multiplexed: bool, deflate: bool) -> Self {
        let (permit, permits) = mpsc::unbounded_channel();
        let (messages, rx) = mpsc::unbounded_channel();
        let closed = CancellationToken::new();
        let (out, task) = Outbound::start(
            HeldSink { permits, messages },
            closed.clone(),
            multiplexed,
            deflate,
        );
        Self {
            out,
            permit,
            messages: rx,
            closed,
            task,
        }
    }
    async fn next(&mut self) -> Message {
        self.permit.send(()).unwrap();
        self.messages.recv().await.unwrap()
    }
    async fn frame(&mut self) -> ServerFrame {
        let Message::Text(text) = self.next().await else {
            panic!("expected text");
        };
        serde_json::from_str(text.as_str()).unwrap()
    }
    async fn stop(self) {
        self.closed.cancel();
        self.task.await.unwrap();
    }
}

fn large(id: u64) -> ServerFrame {
    ServerFrame::res(id, Outcome::Ok(json!("x".repeat(4 * 1024 * 1024))))
}
fn small(id: u64) -> ServerFrame {
    ServerFrame::res(id, Outcome::Ok(json!("x".repeat(1024))))
}
fn end(id: u64) -> SubFrame {
    SubFrame::End {
        id,
        reason: EndReason::Unsubscribed,
        resume: Resume::LastWritten,
        error: None,
    }
}

#[tokio::test]
async fn deflate_non_multiplexed_parts_respect_declared_limit() {
    let mut lengths = Vec::new();
    for text in ["x".repeat(4 * 1024 * 1024), "\\\"".repeat(2 * 1024 * 1024)] {
        let mut writer = Writer::with_deflate(false, true);
        writer
            .out
            .frame(&ServerFrame::res(1, Outcome::Ok(json!(text))));
        let Message::Binary(bytes) = writer.next().await else {
            panic!("expected compressed part")
        };
        lengths.push(u32::from_be_bytes(bytes[1..5].try_into().unwrap()) as usize);
        writer.stop().await;
    }
    println!("CH22 bounded non-multiplexed declared lengths: {lengths:?}");
    assert!(
        lengths
            .iter()
            .all(|length| *length <= minicode_protocol::MAX_FRAME_BYTES),
        "MAX_FRAME_BYTES={}, declared lengths={lengths:?}",
        minicode_protocol::MAX_FRAME_BYTES
    );
}

#[tokio::test]
async fn deflate_covers_relayed_text_and_split_parts_in_order() {
    use std::io::Read as _;
    let mut writer = Writer::with_deflate(true, true);
    let relayed = serde_json::to_string(&small(9)).unwrap();
    writer.out.piece(9, relayed.clone());
    let Message::Binary(bytes) = writer.next().await else {
        panic!("relay stayed text")
    };
    let mut text = String::new();
    flate2::read::DeflateDecoder::new(&bytes[5..])
        .read_to_string(&mut text)
        .unwrap();
    assert_eq!(text, relayed);

    let original = large(10);
    writer.out.frame(&original);
    let mut parts = parts::Reassembler::new();
    loop {
        text.clear();
        match writer.next().await {
            Message::Binary(bytes) => {
                flate2::read::DeflateDecoder::new(&bytes[5..])
                    .read_to_string(&mut text)
                    .unwrap();
                assert_eq!(
                    u32::from_be_bytes(bytes[1..5].try_into().unwrap()) as usize,
                    text.len()
                );
                assert!(text.len() >= 1024);
            }
            Message::Text(tail) => {
                assert!(tail.len() < 1024, "only a small tail may stay text");
                text.push_str(&tail);
            }
            other => panic!("unexpected part {other:?}"),
        }
        assert!(text.len() <= minicode_protocol::MAX_FRAME_BYTES);
        let ServerFrame::Part(part) = serde_json::from_str(&text).unwrap() else {
            panic!("expected part")
        };
        assert_eq!(part.id, Some(10));
        if let Some(joined) = parts.push(part).unwrap() {
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&joined).unwrap(),
                serde_json::to_value(original).unwrap()
            );
            break;
        }
    }
    writer.stop().await;
}

#[tokio::test]
async fn control_frame_overtakes_bulk() {
    let mut writer = Writer::new(true);
    writer.out.frame(&large(1));
    assert!(matches!(writer.frame().await, ServerFrame::Part(_)));
    let sub = Arc::new(SubState::default());
    writer.out.frame(&small(2));
    writer.out.sub(
        &sub,
        SubFrame::Binary {
            frame: vec![3],
            cursor: Some("t1".into()),
            credit: None,
        },
    );
    let mut bulk_finished = false;
    let mut control = false;
    let mut terminal = false;
    while !control || !terminal {
        match writer.next().await {
            Message::Binary(_) => {
                assert!(!bulk_finished);
                terminal = true;
            }
            Message::Text(text) => match serde_json::from_str::<ServerFrame>(&text).unwrap() {
                ServerFrame::Res { id: 2, .. } => {
                    assert!(!bulk_finished);
                    control = true;
                }
                ServerFrame::Part(part) => {
                    assert!(part.chunk.len() <= MULTIPLEXED_PART_BYTES);
                    bulk_finished |= part.index + 1 == part.count;
                }
                other => panic!("unexpected frame {other:?}"),
            },
            other => panic!("unexpected message {other:?}"),
        }
    }
    writer.stop().await;
}

#[tokio::test]
async fn end_stays_last_per_subscription() {
    let mut writer = Writer::new(true);
    let sub = Arc::new(SubState::default());
    let snap = ServerFrame::snap(3, json!("x".repeat(1024 * 1024)), "d1".into());
    writer.out.sub(
        &sub,
        SubFrame::Text {
            text: serde_json::to_string(&snap).unwrap(),
            cursor: "d1".into(),
        },
    );
    writer.out.sub(
        &sub,
        SubFrame::Text {
            text: serde_json::to_string(&ServerFrame::evt(3, json!({}), "d2".into())).unwrap(),
            cursor: "d2".into(),
        },
    );
    writer.out.sub(&sub, end(3));
    let mut reassembled = parts::Reassembler::new();
    let mut cursors = Vec::new();
    loop {
        let frame = match writer.frame().await {
            ServerFrame::Part(part) => match reassembled.push(part).unwrap() {
                Some(text) => serde_json::from_str(&text).unwrap(),
                None => continue,
            },
            frame => frame,
        };
        match frame {
            ServerFrame::Snap { cursor, .. } | ServerFrame::Evt { cursor, .. } => {
                cursors.push(cursor)
            }
            ServerFrame::End { resume_cursor, .. } => {
                assert_eq!(cursors, ["d1", "d2"]);
                assert_eq!(resume_cursor.as_deref(), Some("d2"));
                break;
            }
            other => panic!("unexpected frame {other:?}"),
        }
    }
    writer.stop().await;
}

#[tokio::test]
async fn refusal_keeps_subscription_order() {
    let mut writer = Writer::new(true);
    let sub = Arc::new(SubState::default());
    writer.out.sub(
        &sub,
        SubFrame::Binary {
            frame: vec![3],
            cursor: Some("t1".into()),
            credit: None,
        },
    );
    writer.out.sub(
        &sub,
        SubFrame::Text {
            text: serde_json::to_string(&ServerFrame::evt(
                4,
                json!({"inputRefused":true}),
                "t1".into(),
            ))
            .unwrap(),
            cursor: "t1".into(),
        },
    );
    writer.out.sub(&sub, end(4));
    assert!(matches!(writer.next().await, Message::Binary(_)));
    assert!(matches!(
        writer.frame().await,
        ServerFrame::Evt { id: 4, .. }
    ));
    assert!(matches!(
        writer.frame().await,
        ServerFrame::End { id: 4, .. }
    ));
    writer.stop().await;
}

#[tokio::test]
async fn cancel_follows_queued_parts() {
    let mut writer = Writer::new(true);
    let text = serde_json::to_string(&large(5)).unwrap();
    let pieces = parts::split_for(&text, MULTIPLEXED_PART_BYTES, Some(5)).unwrap();
    let count = pieces.len();
    for piece in pieces {
        writer.out.piece(5, serde_json::to_string(&piece).unwrap());
    }
    writer.out.frame(&ServerFrame::res(
        5,
        Outcome::Err(BackendError::new(ErrorCode::Cancelled, "cancelled")),
    ));
    for index in 0..count {
        let ServerFrame::Part(part) = writer.frame().await else {
            panic!("cancel overtook part {index}");
        };
        assert_eq!(part.index as usize, index);
    }
    assert!(matches!(
        writer.frame().await,
        ServerFrame::Res {
            id: 5,
            outcome: Outcome::Err(_),
            ..
        }
    ));
    writer.stop().await;
}

#[tokio::test]
async fn non_multiplexed_parts_stay_contiguous() {
    let mut writer = Writer::new(false);
    writer.out.frame(&ServerFrame::res(
        6,
        Outcome::Ok(json!("x".repeat(8 * 1024 * 1024))),
    ));
    let ServerFrame::Part(first) = writer.frame().await else {
        panic!("expected parts");
    };
    assert_eq!(first.id, None);
    writer.out.frame(&small(7));
    for index in 1..first.count {
        let ServerFrame::Part(part) = writer.frame().await else {
            panic!("control between parts");
        };
        assert_eq!((part.of, part.index), (first.of, index));
    }
    assert!(matches!(
        writer.frame().await,
        ServerFrame::Res { id: 7, .. }
    ));
    writer.stop().await;
}

#[tokio::test]
async fn skipped_frames_do_not_advance_end_cursor() {
    let mut writer = Writer::new(true);
    let sub = Arc::new(SubState::default());
    writer.out.sub(
        &sub,
        SubFrame::Text {
            text: serde_json::to_string(&ServerFrame::evt(8, json!({}), "d1".into())).unwrap(),
            cursor: "d1".into(),
        },
    );
    sub.skip_queued();
    writer.out.sub(&sub, end(8));
    assert!(matches!(
        writer.frame().await,
        ServerFrame::End {
            id: 8,
            resume_cursor: None,
            ..
        }
    ));
    assert_eq!(sub.queued(), 0);
    writer.stop().await;
}

#[tokio::test]
async fn value_topic_keeps_latest_only() {
    for kind in [TopicKind::Value, TopicKind::Delta] {
        let mut writer = Writer::new(true);
        let state = Arc::new(SubState::default());
        writer.out.sub(
            &state,
            SubFrame::Text {
                text: "first".into(),
                cursor: "c0".into(),
            },
        );
        let (values, rx) = tokio::sync::watch::channel(TopicItem {
            data: json!(0).into(),
            cursor: "c0".into(),
        });
        let mut stream = watch_stream(rx);
        let next = next_local(&state, kind, stream.as_mut());
        tokio::pin!(next);
        for n in 1..=100 {
            values.send_replace(TopicItem {
                data: json!(n).into(),
                cursor: format!("c{n}"),
            });
            assert!(
                futures::poll!(&mut next).is_pending(),
                "pulled value {n} while a value was queued"
            );
        }
        assert_eq!(state.queued(), "first".len());
        assert!(matches!(writer.next().await, Message::Text(text) if text == "first"));
        let Some(TopicStep::Event(item)) = next.await else {
            panic!("expected latest value");
        };
        assert_eq!(item.data, json!(100));
        writer.stop().await;
    }
}

#[tokio::test]
async fn stream_window_bounds_queue() {
    let mut writer = Writer::new(true);
    let state = Arc::new(SubState::default());
    let window = 256 * 1024;
    let chunk = 64 * 1024;
    writer.out.sub(
        &state,
        SubFrame::Binary {
            frame: vec![0; window - 1],
            cursor: None,
            credit: None,
        },
    );
    let (values, rx) = tokio::sync::watch::channel(TopicItem {
        data: json!(0).into(),
        cursor: "0".into(),
    });
    let mut stream = watch_stream(rx);
    values.send_replace(TopicItem {
        data: json!(1).into(),
        cursor: "1".into(),
    });
    assert!(matches!(
        next_local(&state, TopicKind::Stream, stream.as_mut()).await,
        Some(TopicStep::Event(_))
    ));
    writer.out.sub(
        &state,
        SubFrame::Binary {
            frame: vec![0; chunk],
            cursor: None,
            credit: None,
        },
    );
    assert_eq!(state.queued(), window - 1 + chunk);
    values.send_replace(TopicItem {
        data: json!(2).into(),
        cursor: "2".into(),
    });
    let next = next_local(&state, TopicKind::Stream, stream.as_mut());
    tokio::pin!(next);
    assert!(
        futures::poll!(&mut next).is_pending(),
        "pulled another chunk after crossing the window"
    );
    assert!(matches!(writer.next().await, Message::Binary(_)));
    assert!(matches!(writer.next().await, Message::Binary(_)));
    assert!(matches!(next.await, Some(TopicStep::Event(_))));
    writer.stop().await;
}
