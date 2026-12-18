use minicode_protocol::parts::{self, MAX_REASSEMBLED_BYTES, PartError, Reassembler};
use minicode_protocol::{LimitInfo, MAX_FRAME_BYTES, Outcome, Part, ServerFrame};
use serde_json::json;

fn part(of: u64, index: u32, count: u32, chunk: &str) -> Part {
    Part {
        of,
        index,
        count,
        chunk: chunk.to_owned(),
        id: None,
    }
}

#[test]
fn a_9_mib_frame_with_multibyte_characters_survives_split_and_reassembly() {
    let max = MAX_FRAME_BYTES;
    let value = crate::client::big_text();
    let frame = ServerFrame::res(5, Outcome::Ok(json!(value)));
    let text = serde_json::to_string(&frame).unwrap();
    assert!(
        !text.is_char_boundary(max),
        "the frame must put a character across the first cut"
    );

    let frames = parts::split_for(&text, max, None).unwrap();
    assert_eq!(frames.len(), 3);

    let mut reassembler = Reassembler::new();
    let mut joined = None;
    for (i, frame) in frames.iter().enumerate() {
        let wire = serde_json::to_string(frame).unwrap();
        crate::support::schema::assert_frame(&serde_json::from_str(&wire).unwrap());
        let ServerFrame::Part(part) = serde_json::from_str(&wire).unwrap() else {
            panic!("split produced a frame that is not a part: {wire:.80}");
        };
        assert!(part.chunk.len() <= max, "chunk {i} is over the budget");
        assert_eq!((part.index, part.count), (i as u32, 3));
        let done = reassembler.push(part).unwrap();
        assert_eq!(done.is_some(), i == 2, "part {i}");
        joined = done;
    }
    let joined = joined.unwrap();
    assert_eq!(joined, text);
    assert_eq!(serde_json::from_str::<ServerFrame>(&joined).unwrap(), frame);
}

#[test]
fn parts_out_of_order_are_refused() {
    let mut reassembler = Reassembler::new();
    assert_eq!(
        reassembler.push(part(1, 1, 2, "b")),
        Err(PartError::OutOfOrder)
    );

    let mut reassembler = Reassembler::new();
    assert_eq!(reassembler.push(part(1, 0, 2, "a")), Ok(None));
    assert_eq!(
        reassembler.push(part(2, 1, 2, "b")),
        Err(PartError::OutOfOrder)
    );
}

#[test]
fn parts_with_a_different_count_are_refused() {
    let mut reassembler = Reassembler::new();
    assert_eq!(reassembler.push(part(1, 0, 3, "a")), Ok(None));
    assert_eq!(
        reassembler.push(part(1, 1, 2, "b")),
        Err(PartError::CountMismatch)
    );
}

#[test]
fn reassembly_stops_past_80_mib_and_names_the_limit() {
    let chunk = "x".repeat(MAX_FRAME_BYTES);
    let mut reassembler = Reassembler::new();
    for index in 0..20 {
        assert_eq!(reassembler.push(part(9, index, 30, &chunk)), Ok(None));
    }
    let error = reassembler.push(part(9, 20, 30, &chunk)).unwrap_err();
    assert_eq!(
        error,
        PartError::TooLarge(LimitInfo {
            name: "max_reassembled_bytes".to_owned(),
            max: 83_886_080,
            actual: 88_080_384,
        })
    );
    assert_eq!(MAX_REASSEMBLED_BYTES, 83_886_080);
    assert_eq!(
        error.to_string(),
        "reassembled frame too large: max_reassembled_bytes=83886080, asked for 88080384"
    );
}

#[test]
fn escaped_multibyte_parts_fit_the_serialized_frame_limit() {
    let frame = ServerFrame::res(
        u64::MAX,
        Outcome::Ok(json!("\"\\é🙂\u{1}".repeat(MAX_FRAME_BYTES / 8))),
    );
    let text = serde_json::to_string(&frame).unwrap();
    for chunk_cap in [MAX_FRAME_BYTES, 512 * 1024] {
        let frames = parts::split_for(&text, chunk_cap, Some(u64::MAX)).unwrap();
        let mut joined = None;
        let mut reassembler = Reassembler::new();
        for frame in frames {
            assert!(serde_json::to_vec(&frame).unwrap().len() <= MAX_FRAME_BYTES);
            let ServerFrame::Part(part) = frame else {
                panic!("expected part")
            };
            assert!(part.chunk.len() <= chunk_cap);
            joined = reassembler.push(part).unwrap();
        }
        assert_eq!(joined.as_deref(), Some(text.as_str()));
    }
}

#[test]
fn parts_never_cut_inside_a_json_escape() {
    let source = r#"\u1234\"\\é🙂"#.repeat(10);
    let mut reassembler = Reassembler::new();
    let mut joined = None;
    for frame in parts::split_for(&source, 5, None).unwrap() {
        let ServerFrame::Part(part) = frame else {
            panic!("expected part")
        };
        serde_json::from_str::<String>(&format!("\"{}\"", part.chunk)).unwrap();
        joined = reassembler.push(part).unwrap();
    }
    assert_eq!(joined.as_deref(), Some(source.as_str()));
}
