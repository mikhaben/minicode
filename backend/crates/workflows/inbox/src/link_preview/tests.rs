use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use futures::future::BoxFuture;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::http::{HttpClient, HttpOutcome, HttpReadLimit, HttpRequest, ResolveHost};
use tokio_util::sync::CancellationToken;

use super::LinkPreviews;

struct Recorded {
    url: String,
    headers: Vec<(String, String)>,
}

struct ByUrl {
    responses: Vec<(String, Result<HttpOutcome, HttpReadLimit>)>,
    asked: Mutex<Vec<Recorded>>,
}

impl ByUrl {
    fn new(responses: Vec<(String, Result<HttpOutcome, HttpReadLimit>)>) -> Arc<Self> {
        Arc::new(Self {
            responses,
            asked: Mutex::new(Vec::new()),
        })
    }

    fn urls(&self) -> Vec<String> {
        self.asked
            .lock()
            .unwrap()
            .iter()
            .map(|item| item.url.clone())
            .collect()
    }
}

#[async_trait::async_trait]
impl HttpClient for ByUrl {
    async fn send(&self, req: HttpRequest) -> Result<HttpOutcome, HttpReadLimit> {
        self.asked.lock().unwrap().push(Recorded {
            url: req.url.clone(),
            headers: req.headers.clone(),
        });
        self.responses
            .iter()
            .find(|(url, _)| *url == req.url)
            .map(|(_, outcome)| outcome.clone())
            .unwrap_or(Ok(HttpOutcome::Response {
                status: 404,
                body: Bytes::new(),
                headers: Vec::new(),
            }))
    }
}

struct Answers(Vec<IpAddr>);

impl ResolveHost for Answers {
    fn resolve<'a>(&'a self, _host: &'a str) -> BoxFuture<'a, Result<Vec<IpAddr>, BackendError>> {
        Box::pin(async move { Ok(self.0.clone()) })
    }
}

fn public_resolver() -> Arc<dyn ResolveHost> {
    Arc::new(Answers(vec!["93.184.216.34".parse().unwrap()]))
}

fn ok_response(content_type: &str, body: &'static [u8]) -> Result<HttpOutcome, HttpReadLimit> {
    Ok(HttpOutcome::Response {
        status: 200,
        body: Bytes::from_static(body),
        headers: vec![("content-type".to_owned(), content_type.to_owned())],
    })
}

#[tokio::test]
async fn x_post_preview_uses_canonical_oembed_without_credentials_or_extra_params() {
    let oembed_url =
        "https://publish.x.com/oembed?url=https%3A%2F%2Fx.com%2Fi%2Fstatus%2F20&omit_script=true";
    let http = ByUrl::new(vec![
        (
            "https://x.com/jack/status/20".to_owned(),
            ok_response(
                "text/html",
                b"<!doctype html><html><head><title>X</title></head><body></body></html>",
            ),
        ),
        (
            oembed_url.to_owned(),
            ok_response(
                "application/json; charset=utf-8",
                br#"{"author_url":"https://x.com/jack","html":"<blockquote class=\"twitter-tweet\"><p lang=\"en\" dir=\"ltr\">just setting up my twttr</p>&mdash; jack (@jack) <a href=\"https://twitter.com/jack/status/20\">March 21, 2006</a></blockquote>"}"#,
            ),
        ),
    ]);
    let previews = LinkPreviews::new(http.clone(), public_resolver(), CancellationToken::new());

    for raw in [
        "https://x.com/jack/status/20",
        "https://mobile.twitter.com/wrong_handle/statuses/20/photo/1?s=20&t=secret",
        "https://x.com/i/web/status/20?s=46",
    ] {
        let preview = previews.preview(raw).await.unwrap();
        assert_eq!(
            preview.title.as_deref(),
            Some("@jack · just setting up my twttr"),
            "{raw}"
        );
        assert_eq!(preview.favicon_data_url, None, "{raw}");
    }

    assert_eq!(http.urls(), vec![oembed_url, oembed_url, oembed_url]);
    for recorded in http.asked.lock().unwrap().iter() {
        assert!(
            recorded.headers.iter().all(|(name, _)| {
                !name.eq_ignore_ascii_case("authorization") && !name.eq_ignore_ascii_case("cookie")
            }),
            "unexpected credential header in {:?}",
            recorded.headers
        );
    }
}

#[tokio::test]
async fn x_youtube_and_reddit_fallbacks_handle_unavailable_oembed() {
    let http = ByUrl::new(vec![]);
    let previews = LinkPreviews::new(http, public_resolver(), CancellationToken::new());

    assert_eq!(
        previews
            .preview("https://x.com/jack/status/20")
            .await
            .unwrap()
            .title
            .as_deref(),
        Some("@jack · Post")
    );
    assert_eq!(
        previews
            .preview("https://x.com/i/web/status/20")
            .await
            .unwrap()
            .title
            .as_deref(),
        Some("Post")
    );
    assert_eq!(
        previews
            .preview("https://youtu.be/jNQXAC9IVRw?si=secret")
            .await
            .unwrap()
            .title
            .as_deref(),
        Some("Video")
    );
    assert_eq!(
        previews
            .preview("https://www.reddit.com/r/rust/comments/135shj5/my_cool_post/")
            .await
            .unwrap()
            .title
            .as_deref(),
        Some("r/rust · my cool post")
    );
    assert_eq!(
        previews
            .preview("https://www.reddit.com/r/reddit/comments/135shj5/")
            .await
            .unwrap()
            .title
            .as_deref(),
        Some("r/reddit")
    );
}

#[tokio::test]
async fn youtube_reddit_social_and_ordinary_previews_behave_as_expected() {
    let yt_oembed = "https://www.youtube.com/oembed?url=https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3DjNQXAC9IVRw&format=json";
    let reddit_oembed = "https://www.reddit.com/oembed?url=https%3A%2F%2Fwww.reddit.com%2Fr%2Freddit%2Fcomments%2F135shj5%2F";
    let http = ByUrl::new(vec![
        (
            yt_oembed.to_owned(),
            ok_response("application/json", br#"{"title":"Me at the zoo <19>"}"#),
        ),
        (
            reddit_oembed.to_owned(),
            ok_response("application/json", br#"{"title":"Welcome to Reddit"}"#),
        ),
        (
            "https://bsky.app/profile/jay.bsky.team/post/3k2a".to_owned(),
            ok_response(
                "text/html",
                br#"<html><head><meta property="og:title" content="Jay (@jay.bsky.team)"><meta property="og:description" content="hello butterflies"></head></html>"#,
            ),
        ),
        (
            "https://www.facebook.com/meta/posts/12345".to_owned(),
            ok_response(
                "text/html",
                br#"<html><head><meta property="og:title" content="Meta"><meta property="og:description" content="New release notes"></head></html>"#,
            ),
        ),
        (
            "https://www.instagram.com/reel/abc123/".to_owned(),
            Ok(HttpOutcome::Response {
                status: 302,
                body: Bytes::new(),
                headers: vec![(
                    "location".to_owned(),
                    "https://www.instagram.com/accounts/login/?next=/reel/abc123/".to_owned(),
                )],
            }),
        ),
        (
            "https://www.instagram.com/accounts/login/?next=/reel/abc123/".to_owned(),
            ok_response(
                "text/html",
                b"<html><head><title>Login &bull; Instagram</title></head></html>",
            ),
        ),
        (
            "https://www.threads.net/@zuck/post/C999".to_owned(),
            ok_response(
                "text/html",
                "<html><head><title>Threads • Log in</title></head></html>".as_bytes(),
            ),
        ),
        (
            "https://www.tiktok.com/@chef/video/7123456789".to_owned(),
            ok_response(
                "text/html",
                b"<html><head><title>TikTok - Make Your Day</title></head></html>",
            ),
        ),
        (
            "https://www.twitch.tv/videos/123456789".to_owned(),
            ok_response("text/html", b"<html><head><title>Twitch</title></head></html>"),
        ),
        (
            "https://www.instagram.com/nasa/".to_owned(),
            ok_response(
                "text/html",
                b"<html><head><title>NASA (@nasa)</title></head></html>",
            ),
        ),
        (
            "https://example.com/article".to_owned(),
            ok_response(
                "text/html",
                b"<html><head><title>Example Article</title></head></html>",
            ),
        ),
    ]);
    let previews = LinkPreviews::new(http.clone(), public_resolver(), CancellationToken::new());

    assert_eq!(
        previews
            .preview("https://www.youtube.com/watch?v=jNQXAC9IVRw&si=secret")
            .await
            .unwrap()
            .title
            .as_deref(),
        Some("Me at the zoo <19>")
    );
    assert_eq!(
        previews
            .preview("https://www.youtube.com/shorts/jNQXAC9IVRw?feature=share")
            .await
            .unwrap()
            .title
            .as_deref(),
        Some("Me at the zoo <19>")
    );
    assert_eq!(
        previews
            .preview("https://www.reddit.com/r/reddit/comments/135shj5/my_post/?utm_source=x")
            .await
            .unwrap()
            .title
            .as_deref(),
        Some("Welcome to Reddit")
    );
    assert_eq!(
        previews
            .preview("https://bsky.app/profile/jay.bsky.team/post/3k2a")
            .await
            .unwrap()
            .title
            .as_deref(),
        Some("Jay (@jay.bsky.team) · hello butterflies")
    );
    assert_eq!(
        previews
            .preview("https://www.facebook.com/meta/posts/12345")
            .await
            .unwrap()
            .title
            .as_deref(),
        Some("Meta · New release notes")
    );
    assert_eq!(
        previews
            .preview("https://www.instagram.com/reel/abc123/")
            .await
            .unwrap()
            .title
            .as_deref(),
        Some("Reel")
    );
    assert_eq!(
        previews
            .preview("https://www.threads.net/@zuck/post/C999")
            .await
            .unwrap()
            .title
            .as_deref(),
        Some("@zuck · Post")
    );
    assert_eq!(
        previews
            .preview("https://www.tiktok.com/@chef/video/7123456789")
            .await
            .unwrap()
            .title
            .as_deref(),
        Some("@chef · Video")
    );
    assert_eq!(
        previews
            .preview("https://www.twitch.tv/videos/123456789")
            .await
            .unwrap()
            .title
            .as_deref(),
        Some("Video")
    );
    assert_eq!(
        previews
            .preview("https://www.instagram.com/nasa/")
            .await
            .unwrap()
            .title
            .as_deref(),
        Some("NASA (@nasa)")
    );
    assert_eq!(
        previews
            .preview("https://example.com/article")
            .await
            .unwrap()
            .title
            .as_deref(),
        Some("Example Article")
    );
}

#[tokio::test]
async fn x_profile_with_only_the_site_title_keeps_its_path() {
    let profile = "https://x.com/jack";
    let http = ByUrl::new(vec![(
        profile.to_owned(),
        ok_response("text/html", b"<title>X</title>"),
    )]);
    let previews = LinkPreviews::new(http, public_resolver(), CancellationToken::new());
    assert_eq!(
        previews.preview(profile).await.unwrap().title.as_deref(),
        Some("x.com/jack")
    );
}

#[tokio::test]
async fn unavailable_social_pages_cannot_exceed_the_title_budget_with_a_long_handle() {
    let previews = LinkPreviews::new(
        ByUrl::new(vec![]),
        public_resolver(),
        CancellationToken::new(),
    );
    let handle = "a".repeat(super::TITLE_CHARS);
    let raw = format!("https://www.threads.net/@{handle}/post/abc");
    let title = previews.preview(&raw).await.unwrap().title.unwrap();
    assert_eq!(title.chars().count(), super::TITLE_CHARS);
    assert!(title.ends_with('…'));
}

#[tokio::test]
async fn oembed_preserves_private_ip_refusal_cancellation_and_byte_limits() {
    let http = ByUrl::new(vec![]);
    let private_previews = LinkPreviews::new(
        http.clone(),
        Arc::new(Answers(vec!["127.0.0.1".parse().unwrap()])),
        CancellationToken::new(),
    );
    let error = private_previews
        .preview("https://x.com/jack/status/20")
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::BadRequest);
    assert!(http.urls().is_empty());

    struct CancelDuringFetch(CancellationToken);

    #[async_trait::async_trait]
    impl HttpClient for CancelDuringFetch {
        async fn send(&self, req: HttpRequest) -> Result<HttpOutcome, HttpReadLimit> {
            assert!(req.url.starts_with("https://publish.x.com/oembed?"));
            self.0.cancel();
            Ok(HttpOutcome::Response {
                status: 404,
                body: Bytes::new(),
                headers: Vec::new(),
            })
        }
    }

    let stop = CancellationToken::new();
    let cancelled = LinkPreviews::new(
        Arc::new(CancelDuringFetch(stop.clone())),
        public_resolver(),
        stop,
    );
    let error = cancelled
        .preview("https://x.com/jack/status/20")
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Cancelled);

    let oversized = ByUrl::new(vec![(
        "https://publish.x.com/oembed?url=https%3A%2F%2Fx.com%2Fi%2Fstatus%2F20&omit_script=true"
            .to_owned(),
        Err(HttpReadLimit {
            max: 524_288,
            actual: 524_289,
        }),
    )]);
    let limited = LinkPreviews::new(oversized, public_resolver(), CancellationToken::new());
    let error = limited
        .preview("https://x.com/jack/status/20")
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert_eq!(
        error.message,
        "The linked page is too long: max_link_preview_bytes=524288, asked for 524289"
    );
}
