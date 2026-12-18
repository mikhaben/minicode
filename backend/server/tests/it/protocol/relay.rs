use minicode_protocol::parts::{MAX_REASSEMBLED_BYTES, Reassembler};
use minicode_protocol::relay::{PartRelay, RelayError};
use minicode_protocol::{MAX_FRAME_BYTES, Part, ServerFrame};
use minicode_runtime::relay::{encode_parts, rewrite_whole};
use serde_json::json;

#[test]
fn malformed_whole_frame_returns_invalid_frame_instead_of_panicking() {
    let source = format!(
        "{{\"t\":\"res\",\"id\":1,\"ok\":\"{}\\",
        "x".repeat(MAX_FRAME_BYTES)
    );
    let error = rewrite_whole(&source, 1).expect_err("malformed frame must fail");
    assert_eq!(
        minicode_runtime::relay::relay_failure(error)
            .reason
            .as_deref(),
        Some("invalid_frame")
    );
}

#[test]
fn relayed_padding_honours_count_and_preserves_reassembly() {
    let first = Part {
        of: 1,
        index: 0,
        count: 2,
        chunk: r#"{"t":"res","id":1,"ok":"a"#.to_owned(),
        id: Some(1),
    };
    let last = Part {
        of: 1,
        index: 1,
        count: 2,
        chunk: "b\"}".to_owned(),
        id: Some(1),
    };
    let (mut relay, first_output) = PartRelay::start(&first, 1).unwrap();
    let last_output = relay.push(&last).unwrap();
    assert!(relay.complete());
    let declared = first_output[0].count;
    for (output, upstream) in [(&first_output, &first), (&last_output, &last)] {
        assert_eq!(output[0].chunk, upstream.chunk);
        assert!(output.len() <= 7);
        assert!(output[1..].iter().all(|part| part.chunk.is_empty()));
        assert!(output.iter().filter(|part| part.chunk.is_empty()).count() <= 6);
    }
    let output: Vec<_> = first_output.into_iter().chain(last_output).collect();
    assert_eq!(output.len(), declared as usize);
    assert!(
        output[..output.len() - 1]
            .iter()
            .any(|part| part.chunk.is_empty())
    );
    let mut reassembler = Reassembler::new();
    let mut joined = None;
    for (index, part) in output.into_iter().enumerate() {
        assert_eq!((part.index, part.count), (index as u32, declared));
        joined = reassembler.push(part).unwrap();
        assert_eq!(joined.is_some(), index + 1 == declared as usize);
    }
    assert_eq!(joined.unwrap(), format!("{}{}", first.chunk, last.chunk));
}

#[test]
fn rewritten_whole_frame_keeps_unknown_fields_and_bounds_escaped_parts() {
    let payload = serde_json::to_string(&"\"\\é🙂".repeat(MAX_FRAME_BYTES / 8)).unwrap();
    let source =
        format!("{{\"t\":\"res\",\"id\":1,\"future\":{{\"keep\":true}},\"ok\":{payload}}}");
    let expected = format!(
        "{{\"t\":\"res\",\"id\":{},\"future\":{{\"keep\":true}},\"ok\":{payload}}}",
        u64::MAX
    );
    let (_, messages) = rewrite_whole(&source, u64::MAX).unwrap();
    assert!(messages.len() > 1);
    let mut reassembler = Reassembler::new();
    let mut joined = None;
    for message in messages {
        assert!(message.len() <= MAX_FRAME_BYTES);
        let ServerFrame::Part(part) = serde_json::from_str(&message).unwrap() else {
            panic!("expected part")
        };
        joined = reassembler.push(part).unwrap();
    }
    assert_eq!(joined.as_deref(), Some(expected.as_str()));
}

#[test]
fn relayed_legacy_parts_fit_wire_limit_and_reassemble_identically() {
    let payload = serde_json::to_string(&"\"\\é🙂\u{1}".repeat(MAX_FRAME_BYTES / 8)).unwrap();
    let source = format!(
        "{{\"t\":\"evt\",\"id\":1,\"future\":{{\"keep\":true}},\"data\":{payload},\"cursor\":\"é🙂\"}}"
    );
    let expected = format!(
        "{{\"t\":\"evt\",\"id\":{},\"future\":{{\"keep\":true}},\"data\":{payload},\"cursor\":\"é🙂\"}}",
        u64::MAX
    );
    let mut chunks = Vec::new();
    let mut rest = source.as_str();
    while !rest.is_empty() {
        let cut = rest.floor_char_boundary(MAX_FRAME_BYTES);
        chunks.push(&rest[..cut]);
        rest = &rest[cut..];
    }
    let count = chunks.len() as u32;
    let mut relay = None;
    let mut reassembler = Reassembler::new();
    let mut joined = None;
    for (index, chunk) in chunks.into_iter().enumerate() {
        let upstream = Part {
            of: 1,
            index: index as u32,
            count,
            chunk: chunk.to_owned(),
            id: Some(1),
        };
        let output = if let Some(relay) = &mut relay {
            PartRelay::push(relay, &upstream).unwrap()
        } else {
            let (started, output) = PartRelay::start(&upstream, u64::MAX).unwrap();
            relay = Some(started);
            output
        };
        assert!(output.len() <= 7);
        for message in encode_parts(output) {
            assert!(message.len() <= MAX_FRAME_BYTES);
            let ServerFrame::Part(part) = serde_json::from_str(&message).unwrap() else {
                panic!("expected part")
            };
            joined = reassembler.push(part).unwrap();
        }
    }
    let relay = relay.unwrap();
    assert!(relay.complete());
    assert_eq!(relay.cursor().as_deref(), Some("é🙂"));
    assert_eq!(joined.as_deref(), Some(expected.as_str()));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&joined.unwrap()).unwrap()["future"],
        json!({"keep": true})
    );
}

#[test]
fn relayed_escape_crossing_upstream_boundary_is_kept_whole() {
    let prefix = r#"{"t":"res","id":1,"ok":""#;
    let first = Part {
        of: 1,
        index: 0,
        count: 2,
        chunk: format!("{prefix}\\u12"),
        id: Some(1),
    };
    let last = Part {
        of: 1,
        index: 1,
        count: 2,
        chunk: "34é🙂\"}".to_owned(),
        id: Some(1),
    };
    let (mut relay, start) = PartRelay::start(&first, 1).unwrap();
    assert_eq!(
        start
            .iter()
            .map(|part| part.chunk.as_str())
            .collect::<String>(),
        prefix
    );
    let end = relay.push(&last).unwrap();
    assert_eq!(
        end.iter()
            .map(|part| part.chunk.as_str())
            .collect::<String>(),
        "\\u1234é🙂\"}"
    );
    let mut reassembler = Reassembler::new();
    let mut joined = None;
    for part in start.into_iter().chain(end) {
        joined = reassembler.push(part).unwrap();
    }
    assert_eq!(joined.unwrap(), format!("{prefix}\\u1234é🙂\"}}"));
}

#[test]
fn relay_reassembled_limit_and_visible_error_are_unchanged() {
    let head = r#"{"t":"res","id":1,"ok":""#;
    let first = Part {
        of: 1,
        index: 0,
        count: 30,
        chunk: format!("{head}{}", "x".repeat(MAX_FRAME_BYTES - head.len())),
        id: Some(1),
    };
    let (mut relay, _) = PartRelay::start(&first, 1).unwrap();
    let chunk = "x".repeat(MAX_FRAME_BYTES);
    for index in 1..20 {
        relay
            .push(&Part {
                of: 1,
                index,
                count: 30,
                chunk: chunk.clone(),
                id: Some(1),
            })
            .unwrap();
    }
    let error = relay
        .push(&Part {
            of: 1,
            index: 20,
            count: 30,
            chunk,
            id: Some(1),
        })
        .unwrap_err();
    assert_eq!(MAX_REASSEMBLED_BYTES, 83_886_080);
    assert!(
        matches!(&error, RelayError::Limit(limit) if limit.name == "max_reassembled_bytes"
        && limit.max == 83_886_080 && limit.actual == 88_080_384)
    );
    assert_eq!(
        error.to_string(),
        "max_reassembled_bytes=83886080, asked for 88080384"
    );
}
