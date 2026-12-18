use std::path::PathBuf;
use std::sync::Arc;

use futures::FutureExt;

use super::matching::{GrepParser, glob_match, match_column};
use super::scan::lines;
use super::*;
use minicode_kernel::GuardConfig;
use minicode_platform::process::LoginEnvironment;

fn options() -> SearchOptions {
    SearchOptions::default()
}

#[test]
fn glob_match_follows_mc() {
    assert!(glob_match("big.txt", "big.txt"));
    assert!(!glob_match("big.txt", "a.txt"));
    assert!(!glob_match("big.txt", "big.txt.bak"));
    assert!(glob_match("src", "src/a.ts"));
    assert!(!glob_match("src", "srcs/a.ts"));
    assert!(glob_match("./src/*", "src/a/b.ts"));
    assert!(glob_match("src/*", "src"));
    assert!(!glob_match("src/*", "lib/src/a.ts"));
    assert!(glob_match("*.ts", "lib/a.ts"));
    assert!(glob_match("*/test/", "src/test/a.ts"));
    assert!(glob_match("a?c", "xa?cx"));
    assert!(!glob_match("*", "a.ts"));
}

#[test]
fn match_column_is_a_utf8_byte_column_of_a_whole_word() {
    let whole = SearchOptions {
        whole_word: true,
        ..options()
    };
    assert_eq!(match_column("é needle needles NEEDLE", "needle", &whole), 4);
    assert_eq!(match_column("a needle here", "needle", &options()), 3);
    assert_eq!(match_column("é needle", "needle", &options()), 4);
    assert_eq!(match_column("needle", "needle", &options()), 1);
    assert_eq!(match_column("needles needle", "needle", &whole), 9);
    assert_eq!(
        match_column("éneedle", "needle", &whole),
        0,
        "é is a letter"
    );
    assert_eq!(match_column("_needle", "needle", &whole), 0);
    assert_eq!(match_column("2needle", "needle", &whole), 0);
    assert_eq!(match_column("-needle-", "needle", &whole), 2);
    assert_eq!(match_column("NEEDLE", "needle", &options()), 1);
    let sensitive = SearchOptions {
        case_sensitive: true,
        ..options()
    };
    assert_eq!(match_column("NEEDLE needle", "needle", &sensitive), 8);
    assert_eq!(match_column("Needle", "needle", &sensitive), 0);
    let regex = SearchOptions {
        regex: true,
        ..options()
    };
    assert_eq!(match_column("x needl.", "needl.", &regex), 1);
}

#[test]
fn only_letters_numbers_and_underscore_join_a_whole_word() {
    let whole = SearchOptions {
        whole_word: true,
        ..options()
    };
    assert_eq!(match_column("\u{093E}needle", "needle", &whole), 4);
    assert_eq!(match_column("needle\u{0903}", "needle", &whole), 1);
    assert_eq!(match_column("\u{24B6}needle", "needle", &whole), 4);
    assert_eq!(match_column("\u{24B6}needle needle", "needle", &whole), 4);
    assert_eq!(match_column("éneedle", "needle", &whole), 0, "Ll");
    assert_eq!(match_column("\u{0661}needle", "needle", &whole), 0, "Nd");
    assert_eq!(match_column("\u{216B}needle", "needle", &whole), 0, "Nl");
    assert_eq!(match_column("needle_", "needle", &whole), 0);
    assert_eq!(
        match_column("\u{216B}needle \u{093E}needle", "needle", &whole),
        14,
        "the first match is inside a word; the second follows a mark"
    );
}

#[test]
fn the_query_and_pathspecs_never_read_as_options() {
    let query = "--open-files-in-pager=sh";
    let all = SearchOptions {
        case_sensitive: true,
        whole_word: true,
        regex: true,
        include: Some(" -l , src/*,".to_owned()),
        exclude: Some("big.txt, ,dist".to_owned()),
    };
    for options in [options(), all] {
        let args = grep_args(query, &options);
        let separator = args
            .iter()
            .position(|arg| arg == "--")
            .expect("a -- separator");
        let at = args.iter().position(|arg| arg == query).expect("the query");
        assert_eq!(args[at - 1], "-e", "{args:?}");
        assert!(at < separator, "{args:?}");
        let expected_paths: &[&str] = if options.include.is_some() {
            &["-l", "src/*", ":(exclude)big.txt", ":(exclude)dist"]
        } else {
            &[]
        };
        assert_eq!(&args[separator + 1..], expected_paths, "{args:?}");
    }
}

const RECORDS: &[u8] = b"a.txt\x001\x00x needle\nsrc\\b.txt\x0012\x00NEEDLE y\n\x007\x00no path\n";

fn expected() -> Vec<SearchMatch> {
    vec![
        SearchMatch {
            path: "/root/a.txt".to_owned(),
            relative: "a.txt".to_owned(),
            line: 1,
            column: 3,
            preview: "x needle".to_owned(),
        },
        SearchMatch {
            path: "/root/src\\b.txt".to_owned(),
            relative: "src\\b.txt".to_owned(),
            line: 12,
            column: 1,
            preview: "NEEDLE y".to_owned(),
        },
    ]
}

fn parser() -> GrepParser {
    GrepParser::new(Path::new("/root"), "needle", &options())
}

#[test]
fn grep_records_survive_every_chunk_cut() {
    for cut in 0..=RECORDS.len() {
        let mut parser = parser();
        parser.push(&RECORDS[..cut]);
        parser.push(&RECORDS[cut..]);
        assert_eq!(parser.take().matches, expected(), "cut at {cut}");
    }
    let mut parser = parser();
    for byte in RECORDS {
        parser.push(std::slice::from_ref(byte));
    }
    assert_eq!(parser.take().matches, expected(), "one byte at a time");
}

#[test]
fn a_partial_record_is_not_a_match() {
    let mut parser = parser();
    assert!(!parser.push(b"a.txt\x000\x00needle"));
    assert!(parser.push(b"\nb.txt\x00x\x00needle\nc.txt\x009"));
    let result = parser.take();
    let lines: Vec<u64> = result.matches.iter().map(|found| found.line).collect();
    assert_eq!(lines, [1, 1]);
    assert!(!result.truncated);
}

#[test]
fn grep_keeps_at_most_max_matches_and_says_so() {
    let mut parser = parser();
    let record = b"a.txt\x001\x00needle\n";
    for _ in 0..MAX_MATCHES - 1 {
        parser.push(record);
    }
    assert!(!parser.result().truncated);
    assert!(parser.push(record));
    assert!(parser.result().truncated);
    assert!(!parser.push(record), "nothing past the limit");
    assert_eq!(parser.take().matches.len(), MAX_MATCHES);
}

#[test]
fn lines_split_on_optional_cr_lf() {
    assert_eq!(lines("a\r\nb\nc"), ["a", "b", "c"]);
    assert_eq!(lines("a\r\n"), ["a"]);
    assert_eq!(lines("a\rb\r"), ["a\rb\r"]);
    assert_eq!(lines("\n\n"), ["", ""]);
    assert!(lines("").is_empty());
}

fn service() -> SearchService {
    let git = GitRunner::with_user_umask(
        Arc::new(LoginEnvironment::new(None, true)),
        GuardConfig {
            guard_exe: PathBuf::from("minicode-host"),
            admission: None,
        },
        0o022,
    )
    .unwrap();
    let files = FilesService::new(git.clone(), PathBuf::from("/nonexistent-home"));
    SearchService::new(git, files)
}

fn changed(stream: &mut Box<dyn TopicStream>) -> Option<SearchState> {
    match stream.next().now_or_never()? {
        Some(TopicStep::Event(item)) => Some(serde_json::from_value(item.data.to_value()).unwrap()),
        other => panic!("expected an event, got {other:?}"),
    }
}

fn status(item: &TopicItem) -> SearchStatus {
    serde_json::from_value::<SearchState>(item.data.to_value())
        .unwrap()
        .status
}

fn found(lines: u64) -> SearchResult {
    SearchResult {
        matches: (1..=lines)
            .map(|line| SearchMatch {
                path: "/p/a.txt".to_owned(),
                relative: "a.txt".to_owned(),
                line,
                column: 1,
                preview: "needle".to_owned(),
            })
            .collect(),
        truncated: false,
    }
}

#[tokio::test]
async fn subscribers_follow_the_replacement_and_cancel_reaches_one_generation() {
    let search = service();
    let (first, mut stream) = search.open("job").unwrap();
    assert_eq!(status(&first), SearchStatus::Pending);
    assert!(changed(&mut stream).is_none());

    let request1 = CancellationToken::new();
    let job1 = search.begin("job", &request1).unwrap();
    assert_eq!(changed(&mut stream).unwrap().status, SearchStatus::Running);
    search.progress("job", job1.generation, &found(1));
    assert_eq!(changed(&mut stream).unwrap().matches.len(), 1);

    let request2 = CancellationToken::new();
    let job2 = search.begin("job", &request2).unwrap();
    assert!(
        job1.cancel.is_cancelled(),
        "the replaced search is cancelled"
    );
    assert!(
        !request1.is_cancelled(),
        "its request is left to its client"
    );
    let replaced = changed(&mut stream).unwrap();
    assert_eq!(replaced.status, SearchStatus::Running);
    assert!(replaced.matches.is_empty());

    search.progress("job", job1.generation, &found(3));
    job1.finish(cancelled());
    assert!(
        changed(&mut stream).is_none(),
        "the replaced search published"
    );

    request1.cancel();
    assert!(
        !job2.cancel.is_cancelled(),
        "the old request reached its replacement"
    );
    search.progress("job", job2.generation, &found(2));
    assert_eq!(changed(&mut stream).unwrap().matches.len(), 2);
    request2.cancel();
    assert!(job2.cancel.is_cancelled());
    job2.finish(cancelled());
    let last = changed(&mut stream).unwrap();
    assert_eq!(
        (last.status, last.matches.len()),
        (SearchStatus::Cancelled, 0)
    );
}

#[tokio::test]
async fn a_cancelled_or_dropped_search_ends_cancelled_without_matches() {
    let search = service();
    let (_, mut stream) = search.open("job").unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let params = SearchParams {
        search_id: "job".to_owned(),
        root: "/".to_owned(),
        query: "needle".to_owned(),
        options: options(),
    };
    let last = search.run(params, &cancel).await.unwrap();
    assert_eq!(
        (last.status, last.matches.len()),
        (SearchStatus::Cancelled, 0)
    );
    assert_eq!(changed(&mut stream).unwrap(), last);

    let job = search.begin("job", &CancellationToken::new()).unwrap();
    search.progress("job", job.generation, &found(2));
    drop(job);
    let dropped = changed(&mut stream).unwrap();
    assert_eq!(
        (dropped.status, dropped.matches.len()),
        (SearchStatus::Cancelled, 0)
    );
}

#[tokio::test]
async fn refusals_end_in_an_error_state_with_their_message() {
    let search = service();
    let params = |root: &str, query: &str| SearchParams {
        search_id: "job".to_owned(),
        root: root.to_owned(),
        query: query.to_owned(),
        options: options(),
    };
    let cancel = CancellationToken::new();
    let refused = search
        .run(params("relative", "needle"), &cancel)
        .await
        .unwrap();
    assert_eq!(refused.status, SearchStatus::Error);
    assert_eq!(
        refused.error.as_deref(),
        Some("relative is not an absolute path")
    );
    let blank = search.run(params("relative", "  "), &cancel).await.unwrap();
    assert_eq!(
        (blank.status, blank.matches.len(), blank.error),
        (SearchStatus::Done, 0, None)
    );
}

#[tokio::test]
async fn a_finished_search_stays_while_subscribed() {
    let search = service();
    let (_, first) = search.open("job").unwrap();
    let job = search.begin("job", &CancellationToken::new()).unwrap();
    job.finish(state(SearchStatus::Done, found(2)));
    let (again, second) = search.open("job").unwrap();
    assert_eq!(status(&again), SearchStatus::Done);
    drop(first);
    let (still, third) = search.open("job").unwrap();
    assert_eq!(status(&still), SearchStatus::Done);
    drop((second, third));
    let (fresh, _) = search.open("job").unwrap();
    assert_eq!(status(&fresh), SearchStatus::Pending);
}

#[tokio::test]
async fn stop_cancels_and_waits_for_every_search() {
    let search = service();
    let (_, mut stream) = search.open("job").unwrap();
    let job = search.begin("job", &CancellationToken::new()).unwrap();
    let mut stopping = Box::pin(search.stop());
    assert!(futures::poll!(&mut stopping).is_pending());
    assert!(job.cancel.is_cancelled());
    assert!(search.begin("other", &CancellationToken::new()).is_err());
    assert_eq!(
        search.open("other").err().map(|error| error.code),
        Some(ErrorCode::Unavailable)
    );
    drop(job);
    stopping.await;
    assert_eq!(
        changed(&mut stream).unwrap().status,
        SearchStatus::Cancelled
    );
    assert_eq!(stream.next().await, None, "stop ends the subscription");
}
