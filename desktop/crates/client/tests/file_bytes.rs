use std::future::{Future, Ready, ready};
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use minicode_app_client::rules::file_bytes::read_file_bytes;
use minicode_protocol::workspace::{FileBytes, ReadBytesParams, ReadPurpose};

type Answer = Ready<Result<FileBytes, String>>;

fn now<T>(future: impl Future<Output = T>) -> T {
    match pin!(future)
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("the read waited on a chunk that was already there"),
    }
}

fn chunk(data: &str, offset: u64, eof: bool) -> FileBytes {
    FileBytes {
        data: data.into(),
        offset,
        size: 5,
        eof,
    }
}

#[test]
fn chunks_are_read_from_where_the_last_ended_and_joined_into_the_files_bytes() {
    let mut asked: Vec<ReadBytesParams> = Vec::new();
    let chunks = [chunk("TWFu", 3, false), chunk("TWE=", 5, true)];
    let bytes = now(read_file_bytes(
        "/p/logo.png",
        ReadPurpose::Preview,
        Some("/p"),
        |params| -> Option<Answer> {
            asked.push(params);
            Some(ready(Ok(chunks[asked.len() - 1].clone())))
        },
    ));
    assert_eq!(bytes, Some(Ok(b"ManMa".to_vec())));
    let offsets: Vec<_> = asked.iter().map(|params| params.offset).collect();
    assert_eq!(offsets, [Some(0), Some(3)]);
    assert!(
        asked
            .iter()
            .all(|params| params.purpose == ReadPurpose::Preview
                && params.within.as_deref() == Some("/p")
                && params.path == "/p/logo.png")
    );
}

#[test]
fn a_chunk_that_does_not_advance_fails_instead_of_asking_forever() {
    let mut asked = 0;
    let stuck = now(read_file_bytes(
        "/p/a.bin",
        ReadPurpose::Attach,
        None,
        |_| -> Option<Answer> {
            asked += 1;
            Some(ready(Ok(chunk("TWFu", 3, false))))
        },
    ));
    assert_eq!(stuck, Some(Err("File byte read did not advance".into())));
    assert_eq!(asked, 2);
}

#[test]
fn an_empty_file_is_one_empty_chunk_and_bad_base64_is_refused() {
    let empty = now(read_file_bytes(
        "/e",
        ReadPurpose::Preview,
        None,
        |_| -> Option<Answer> { Some(ready(Ok(chunk("", 0, true)))) },
    ));
    assert_eq!(empty, Some(Ok(Vec::new())));
    let broken = now(read_file_bytes(
        "/b",
        ReadPurpose::Preview,
        None,
        |_| -> Option<Answer> { Some(ready(Ok(chunk("TW$u", 3, true)))) },
    ));
    assert_eq!(
        broken,
        Some(Err("File /b has an invalid chunk at offset 0".into()))
    );
}

#[test]
fn a_read_whose_owner_is_gone_stops_and_a_failed_chunk_says_why() {
    let mut asked = 0;
    let gone = now(read_file_bytes(
        "/g",
        ReadPurpose::Preview,
        None,
        |_| -> Option<Answer> {
            asked += 1;
            (asked == 1).then(|| ready(Ok(chunk("TWFu", 3, false))))
        },
    ));
    assert_eq!((gone, asked), (None, 2));
    let failed = now(read_file_bytes(
        "/f",
        ReadPurpose::Preview,
        None,
        |_| -> Option<Answer> { Some(ready(Err("outside_folder".into()))) },
    ));
    assert_eq!(failed, Some(Err("outside_folder".into())));
}
