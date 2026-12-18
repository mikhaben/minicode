use minicode_protocol::LimitInfo;
use minicode_protocol::binary::{
    BinaryError, BinaryFrame, MAX_TERMINAL_CHUNK_BYTES, MAX_TERMINAL_INPUT_BYTES, chunks, decode,
    encode,
};

fn hex(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .filter(|byte| *byte != "|")
        .map(|byte| u8::from_str_radix(byte, 16).unwrap())
        .collect()
}

fn round_trips(bytes: &[u8], frame: BinaryFrame<'_>) {
    assert_eq!(decode(bytes).unwrap(), frame);
    assert_eq!(encode(&frame), bytes);
}

#[test]
fn every_kind_matches_its_hand_written_bytes() {
    round_trips(
        &hex("01 | 07 00 00 00 00 00 00 00 | 10 00 00 00 00 00 00 00 | 68 69"),
        BinaryFrame::TerminalOutput {
            sub: 7,
            offset: 16,
            bytes: b"hi",
        },
    );
    round_trips(
        &hex("02 | 08 01 00 00 00 00 00 00 | 1b 5b 6d"),
        BinaryFrame::TerminalReplay {
            sub: 0x108,
            bytes: b"\x1b[m",
        },
    );
    round_trips(
        &hex("81 | 09 00 00 00 00 00 00 00 | 05 01 00 00 00 00 00 00 | 6c 73 0d"),
        BinaryFrame::TerminalInput {
            sub: 9,
            seq: 0x105,
            bytes: b"ls\r",
        },
    );
    round_trips(
        &hex("82 | ff ff ff ff ff ff ff 7f | 1b 5b 30 6e"),
        BinaryFrame::TerminalReply {
            sub: i64::MAX as u64,
            bytes: b"\x1b[0n",
        },
    );
    round_trips(
        &hex("01 | 01 00 00 00 00 00 00 00 | 00 00 00 00 01 00 00 00"),
        BinaryFrame::TerminalOutput {
            sub: 1,
            offset: 1 << 32,
            bytes: b"",
        },
    );
}

#[test]
fn a_frame_shorter_than_its_header_is_short() {
    let sixteen = hex("01 | 07 00 00 00 00 00 00 00 | 10 00 00 00 00 00 00");
    assert_eq!(sixteen.len(), 16);
    assert_eq!(
        decode(&sixteen),
        Err(BinaryError::Short {
            len: 16,
            header: 17
        })
    );
    assert_eq!(
        decode(&hex("82 | 09 00 00 00 00 00 00")),
        Err(BinaryError::Short { len: 8, header: 9 })
    );
    assert_eq!(
        decode(&hex("81 | 09 00 00 00 00 00 00 00 | 05 00 00 00 00 00 00")),
        Err(BinaryError::Short {
            len: 16,
            header: 17
        })
    );
    assert_eq!(decode(&[]), Err(BinaryError::Short { len: 0, header: 9 }));
}

#[test]
fn an_unknown_kind_is_named() {
    let error = decode(&hex("7f | 07 00 00 00 00 00 00 00 | 68 69")).unwrap_err();
    assert_eq!(error, BinaryError::UnknownKind(0x7f));
    assert_eq!(error.to_string(), "unknown binary frame kind 0x7f");
}

#[test]
fn an_output_chunk_over_64_kib_is_too_large() {
    let mut frame = hex("01 | 07 00 00 00 00 00 00 00 | 00 00 00 00 00 00 00 00");
    frame.resize(17 + MAX_TERMINAL_CHUNK_BYTES, b'x');
    assert!(matches!(
        decode(&frame),
        Ok(BinaryFrame::TerminalOutput { bytes, .. }) if bytes.len() == MAX_TERMINAL_CHUNK_BYTES
    ));
    frame.push(b'x');
    let error = decode(&frame).unwrap_err();
    assert_eq!(
        error,
        BinaryError::TooLarge {
            kind: 0x01,
            sub: 7,
            limit: LimitInfo {
                name: "terminal_chunk_bytes".to_owned(),
                max: 65536,
                actual: 65537,
            },
        }
    );
    assert_eq!(
        error.to_string(),
        "terminal_chunk_bytes=65536, asked for 65537"
    );
}

#[test]
fn an_oversized_input_frame_keeps_its_header() {
    let mut frame = hex("82 | 09 00 00 00 00 00 00 00");
    frame.resize(9 + MAX_TERMINAL_INPUT_BYTES + 1, b'y');
    assert_eq!(
        decode(&frame),
        Err(BinaryError::TooLarge {
            kind: 0x82,
            sub: 9,
            limit: LimitInfo {
                name: "terminal_write_bytes".to_owned(),
                max: 4_194_304,
                actual: 4_194_305,
            },
        })
    );
    frame.pop();
    assert!(matches!(
        decode(&frame),
        Ok(BinaryFrame::TerminalReply { sub: 9, bytes }) if bytes.len() == MAX_TERMINAL_INPUT_BYTES
    ));

    let mut frame = hex("81 | 09 00 00 00 00 00 00 00 | 01 00 00 00 00 00 00 00");
    frame.resize(17 + MAX_TERMINAL_INPUT_BYTES + 1, b'y');
    assert_eq!(
        decode(&frame),
        Err(BinaryError::TooLarge {
            kind: 0x81,
            sub: 9,
            limit: LimitInfo {
                name: "terminal_write_bytes".to_owned(),
                max: 4_194_304,
                actual: 4_194_305,
            },
        })
    );
    frame.pop();
    assert!(matches!(
        decode(&frame),
        Ok(BinaryFrame::TerminalInput { sub: 9, seq: 1, bytes })
            if bytes.len() == MAX_TERMINAL_INPUT_BYTES
    ));
}

#[test]
fn chunks_split_at_64_kib() {
    let bytes = vec![b'z'; 2 * MAX_TERMINAL_CHUNK_BYTES + 1];
    let sizes: Vec<usize> = chunks(&bytes).map(<[u8]>::len).collect();
    assert_eq!(sizes, [65536, 65536, 1]);
    assert_eq!(chunks(&[]).count(), 0);
}
