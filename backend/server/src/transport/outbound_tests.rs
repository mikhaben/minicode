use std::io::Read as _;
use std::pin::Pin;
use std::task::{Context, Poll};

use flate2::read::DeflateDecoder;
use minicode_protocol::Outcome;
use serde_json::json;

use super::*;

#[derive(Debug)]
enum SinkEvent {
    Send(Message),
    Flush,
}

struct RecordingSink {
    permits: mpsc::UnboundedReceiver<()>,
    events: mpsc::UnboundedSender<SinkEvent>,
}

impl Sink<Message> for RecordingSink {
    type Error = std::io::Error;

    fn poll_ready(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.permits.poll_recv(cx).map(|_| Ok(()))
    }

    fn start_send(self: Pin<&mut Self>, message: Message) -> Result<(), Self::Error> {
        self.events.send(SinkEvent::Send(message)).unwrap();
        Ok(())
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        let _ = self.events.send(SinkEvent::Flush);
        Poll::Ready(Ok(()))
    }

    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }
}

struct Harness {
    out: Outbound,
    permit: mpsc::UnboundedSender<()>,
    events: mpsc::UnboundedReceiver<SinkEvent>,
    closed: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Harness {
    fn start(multiplexed: bool, part_bytes: usize, deflate: bool) -> Self {
        let (permit, permits) = mpsc::unbounded_channel();
        let (events_tx, events) = mpsc::unbounded_channel();
        let closed = CancellationToken::new();
        let (out, task) = Outbound::start_with_part_bytes(
            RecordingSink {
                permits,
                events: events_tx,
            },
            closed.clone(),
            multiplexed,
            part_bytes,
            deflate,
        );
        Self {
            out,
            permit,
            events,
            closed,
            task,
        }
    }

    async fn next_message(&mut self) -> Message {
        self.permit.send(()).unwrap();
        loop {
            match self.events.recv().await.unwrap() {
                SinkEvent::Send(message) => return message,
                SinkEvent::Flush => {}
            }
        }
    }

    async fn next_frame(&mut self) -> ServerFrame {
        let Message::Text(text) = self.next_message().await else {
            panic!("expected text frame");
        };
        serde_json::from_str(text.as_str()).unwrap()
    }

    async fn stop(self) {
        self.closed.cancel();
        self.task.await.unwrap();
    }
}

fn sub_evt(id: u64, tag: &str) -> SubFrame {
    SubFrame::Text {
        text: encode(&ServerFrame::evt(id, json!({"tag": tag}), tag.to_owned())),
        cursor: tag.to_owned(),
    }
}

#[test]
fn topic_priority_maps_expected_tiers() {
    assert_eq!(topic_priority("session"), Priority::P0);
    for topic in [
        "projects",
        "sessions.list",
        "pins",
        "client.requests",
        "backend.status",
    ] {
        assert_eq!(topic_priority(topic), Priority::P1);
    }
    for topic in ["notifications", "settings", "automations", "agents.watching"] {
        assert_eq!(topic_priority(topic), Priority::P2);
    }
    for topic in ["accounts", "usage"] {
        assert_eq!(topic_priority(topic), Priority::P3);
    }
}

#[tokio::test]
async fn priority_tiers_drain_strictly_control_then_p0_p1_p2_p3_and_round_robin_within_tier() {
    let mut harness = Harness::start(true, MULTIPLEXED_PART_BYTES, false);

    let blocker = Arc::new(SubState::new(Priority::P3));
    harness.out.sub(&blocker, sub_evt(100, "blocker"));

    let p3 = Arc::new(SubState::new(Priority::P3));
    let p2_sub = Arc::new(SubState::new(Priority::P2));
    let p1_a = Arc::new(SubState::new(Priority::P1));
    let p1_b = Arc::new(SubState::new(Priority::P1));
    let p0 = Arc::new(SubState::new(Priority::P0));

    harness.out.sub(&p3, sub_evt(30, "p3"));
    harness.out.frame_at(
        &ServerFrame::res(20, Outcome::Ok(json!("read-small"))),
        FrameLane::Priority(Priority::P2),
    );
    harness.out.sub(&p2_sub, sub_evt(21, "p2-sub"));
    harness.out.sub(&p1_a, sub_evt(11, "p1-a-1"));
    harness.out.sub(&p1_a, sub_evt(11, "p1-a-2"));
    harness.out.sub(&p1_b, sub_evt(12, "p1-b-1"));
    harness.out.sub(&p0, sub_evt(1, "p0"));
    harness.out.frame_at(
        &ServerFrame::res(2, Outcome::Ok(json!("cmd-small"))),
        FrameLane::ControlOrP0,
    );

    let mut order = Vec::new();
    for _ in 0..9 {
        match harness.next_frame().await {
            ServerFrame::Evt { id, cursor, .. } => order.push(format!("evt:{id}:{cursor}")),
            ServerFrame::Res { id, .. } => order.push(format!("res:{id}")),
            other => panic!("unexpected frame {other:?}"),
        }
    }

    assert_eq!(
        order,
        [
            "evt:100:blocker",
            "res:2",
            "evt:1:p0",
            "evt:11:p1-a-1",
            "evt:12:p1-b-1",
            "evt:11:p1-a-2",
            "res:20",
            "evt:21:p2-sub",
            "evt:30:p3",
        ]
    );
    harness.stop().await;
}

#[tokio::test]
async fn large_command_response_stays_in_p0_ahead_of_p1_and_p2() {
    let mut harness = Harness::start(true, MULTIPLEXED_PART_BYTES, false);

    let p1 = Arc::new(SubState::new(Priority::P1));
    let blocker = Arc::new(SubState::new(Priority::P3));
    harness.out.sub(&blocker, sub_evt(100, "blocker"));

    harness.out.sub(&p1, sub_evt(10, "p1"));
    harness.out.frame_at(
        &ServerFrame::res(5, Outcome::Ok(json!("c".repeat(CONTROL_BYTES + 1024)))),
        FrameLane::ControlOrP0,
    );

    assert!(matches!(harness.next_frame().await, ServerFrame::Evt { id: 100, .. }));
    assert!(matches!(harness.next_frame().await, ServerFrame::Res { id: 5, .. }));
    assert!(matches!(harness.next_frame().await, ServerFrame::Evt { id: 10, .. }));
    harness.stop().await;
}

#[tokio::test]
async fn mobile_part_size_caps_parts_at_64_kib_and_allows_p0_preemption() {
    let mut harness = Harness::start(true, MOBILE_MULTIPLEXED_PART_BYTES, false);

    harness.out.frame_at(
        &ServerFrame::res(1, Outcome::Ok(json!("m".repeat(256 * 1024)))),
        FrameLane::Priority(Priority::P2),
    );
    let ServerFrame::Part(first) = harness.next_frame().await else {
        panic!("expected multiplexed part");
    };
    assert!(first.count >= 4);
    assert!(first.chunk.len() <= MOBILE_MULTIPLEXED_PART_BYTES);

    let session_sub = Arc::new(SubState::new(Priority::P0));
    harness.out.sub(&session_sub, sub_evt(9, "live-delta"));

    let mut saw_p0 = false;
    let mut parts_finished = false;
    while !saw_p0 || !parts_finished {
        match harness.next_frame().await {
            ServerFrame::Evt { id: 9, .. } => {
                assert!(!parts_finished, "P0 session event waited for P2 bulk parts");
                saw_p0 = true;
            }
            ServerFrame::Part(part) => {
                assert!(part.chunk.len() <= MOBILE_MULTIPLEXED_PART_BYTES);
                parts_finished |= part.index + 1 == part.count;
            }
            other => panic!("unexpected frame {other:?}"),
        }
    }
    harness.stop().await;
}

#[tokio::test]
async fn incremental_flush_flushes_p1_before_p3_is_fed() {
    let mut harness = Harness::start(true, MULTIPLEXED_PART_BYTES, false);

    let p1 = Arc::new(SubState::new(Priority::P1));
    let p3 = Arc::new(SubState::new(Priority::P3));
    harness.out.sub(&p1, sub_evt(1, "projects"));
    harness.out.sub(&p3, sub_evt(2, "usage"));

    harness.permit.send(()).unwrap();
    let mut saw_p1 = false;
    let mut saw_flush_after_p1 = false;
    while !saw_flush_after_p1 {
        match harness.events.recv().await.unwrap() {
            SinkEvent::Send(Message::Text(text)) => {
                let frame: ServerFrame = serde_json::from_str(text.as_str()).unwrap();
                assert!(matches!(frame, ServerFrame::Evt { id: 1, .. }));
                saw_p1 = true;
            }
            SinkEvent::Flush => {
                if saw_p1 {
                    saw_flush_after_p1 = true;
                }
            }
            other => panic!("unexpected event {other:?}"),
        }
    }
    assert!(saw_p1 && saw_flush_after_p1);

    assert!(matches!(
        harness.next_frame().await,
        ServerFrame::Evt { id: 2, .. }
    ));
    harness.stop().await;
}

#[tokio::test]
async fn producer_prepared_deflate_matches_wire_format_and_traffic_accounting() {
    let mut harness = Harness::start(true, MOBILE_MULTIPLEXED_PART_BYTES, true);

    let original = ServerFrame::res(7, Outcome::Ok(json!("z".repeat(160 * 1024))));
    let encoded = encode(&original);
    let raw_bytes = encoded.len();
    let prepared = harness.out.prepare_text(encoded).await.unwrap();
    assert!(prepared.len() >= 3);
    assert!(
        prepared
            .iter()
            .filter(|message| matches!(message, Message::Binary(_)))
            .count()
            >= 2
    );

    harness.out.frame_prepared(Some(7), FrameLane::Priority(Priority::P2), raw_bytes, prepared);

    let mut reassembler = parts::Reassembler::new();
    let mut wire_frames = 0u64;
    let mut wire_bytes = 0u64;
    loop {
        let message = harness.next_message().await;
        wire_frames += 1;
        let text = match message {
            Message::Binary(bytes) => {
                wire_bytes += bytes.len() as u64;
                assert_eq!(bytes[0], KIND_DEFLATE_TEXT);
                let declared = u32::from_be_bytes(bytes[1..5].try_into().unwrap()) as usize;
                let mut inflated = String::new();
                DeflateDecoder::new(&bytes[5..])
                    .read_to_string(&mut inflated)
                    .unwrap();
                assert_eq!(declared, inflated.len());
                inflated
            }
            Message::Text(text) => {
                wire_bytes += text.len() as u64;
                assert!(text.len() < DEFLATE_THRESHOLD);
                text.to_string()
            }
            other => panic!("unexpected message {other:?}"),
        };
        let ServerFrame::Part(part) = serde_json::from_str(&text).unwrap() else {
            panic!("expected part frame");
        };
        assert!(part.chunk.len() <= MOBILE_MULTIPLEXED_PART_BYTES);
        if let Some(joined) = reassembler.push(part).unwrap() {
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&joined).unwrap(),
                serde_json::to_value(&original).unwrap()
            );
            break;
        }
    }

    let traffic = harness.out.traffic(Traffic::default());
    assert_eq!(traffic.frames_out, wire_frames);
    assert_eq!(traffic.bytes_out, wire_bytes);
    harness.stop().await;
}
