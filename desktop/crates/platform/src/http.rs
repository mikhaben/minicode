use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures::future::BoxFuture;
use gpui::http_client::http::{HeaderValue, Request, Response};
use gpui::http_client::{AsyncBody, HttpClient, Inner, RedirectPolicy, Result, Url, anyhow};
use minicode_app_client::rules::inbox_media::MAX_MEDIA_BYTES;
use tokio::runtime::Handle;

pub const WEB_TIMEOUT: Duration = Duration::from_secs(20);
pub const WEB_MAX_BYTES: u64 = MAX_MEDIA_BYTES;
const USER_AGENT: &str = "Minicode";
const MAX_REDIRECTS: usize = 10;

pub fn refused_scheme(uri: &str) -> Option<String> {
    match uri.split_once("://") {
        Some((scheme, _)) if scheme.eq_ignore_ascii_case("https") => None,
        Some((scheme, _)) => Some(format!(
            "web_scheme=https only, asked for {scheme}: {uri}; use an https link"
        )),
        None => Some(format!(
            "web_scheme=https only, asked for a link without one: {uri}; use an https link"
        )),
    }
}

pub fn too_large(uri: &str, bytes: u64) -> String {
    format!(
        "max_web_response_bytes={WEB_MAX_BYTES}, {uri} sent at least {bytes}; open it in the browser instead"
    )
}

fn with_causes(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(next) = cause {
        text.push_str(": ");
        text.push_str(&next.to_string());
        cause = next.source();
    }
    text
}

#[derive(Clone)]
struct Clients {
    client: reqwest::Client,
    no_redirects: reqwest::Client,
}

impl Clients {
    fn build() -> std::result::Result<Self, String> {
        let build = |redirects| {
            reqwest::Client::builder()
                .https_only(true)
                .timeout(WEB_TIMEOUT)
                .user_agent(USER_AGENT)
                .redirect(redirects)
                .build()
                .map_err(|error| format!("cannot build the web client: {}", with_causes(&error)))
        };
        Ok(Self {
            client: build(reqwest::redirect::Policy::limited(MAX_REDIRECTS))?,
            no_redirects: build(reqwest::redirect::Policy::none())?,
        })
    }

    fn pick(&self, follow: bool) -> reqwest::Client {
        if follow {
            self.client.clone()
        } else {
            self.no_redirects.clone()
        }
    }
}

enum ClientSource {
    Ready(Clients),
    Warming(tokio::sync::watch::Receiver<Option<std::result::Result<Clients, String>>>),
}

impl ClientSource {
    async fn resolve(&self, follow: bool) -> Result<reqwest::Client> {
        match self {
            Self::Ready(clients) => Ok(clients.pick(follow)),
            Self::Warming(receiver) => {
                let mut receiver = receiver.clone();
                let ready = receiver
                    .wait_for(Option::is_some)
                    .await
                    .map_err(|_| anyhow!("web client initialization stopped"))?;
                match ready.as_ref().expect("watched web client state") {
                    Ok(clients) => Ok(clients.pick(follow)),
                    Err(error) => Err(anyhow!("{error}")),
                }
            }
        }
    }
}

pub struct WebClient {
    clients: ClientSource,
    runtime: Handle,
    user_agent: HeaderValue,
}

impl WebClient {
    pub fn new(runtime: Handle) -> std::result::Result<WebClient, String> {
        Ok(WebClient {
            clients: ClientSource::Ready(Clients::build()?),
            runtime,
            user_agent: HeaderValue::from_static(USER_AGENT),
        })
    }

    fn warming(
        runtime: Handle,
    ) -> (
        WebClient,
        tokio::sync::watch::Receiver<Option<std::result::Result<Clients, String>>>,
    ) {
        let (sender, receiver) = tokio::sync::watch::channel(None);
        runtime.spawn_blocking(move || {
            let _ = sender.send(Some(Clients::build()));
        });
        (
            WebClient {
                clients: ClientSource::Warming(receiver.clone()),
                runtime,
                user_agent: HeaderValue::from_static(USER_AGENT),
            },
            receiver,
        )
    }
}

async fn fetch(
    client: reqwest::Client,
    method: reqwest::Method,
    uri: String,
    body: Option<Bytes>,
) -> Result<Response<AsyncBody>> {
    let mut request = client.request(method, &uri);
    if let Some(body) = body {
        request = request.body(body);
    }
    let mut response = request
        .send()
        .await
        .map_err(|error| anyhow!("web request to {uri} failed: {error}"))?;
    if let Some(length) = response.content_length()
        && length > WEB_MAX_BYTES
    {
        return Err(anyhow!(too_large(&uri, length)));
    }
    let mut builder = Response::builder().status(response.status().as_u16());
    for (name, value) in response.headers() {
        builder = builder.header(name.as_str(), value.as_bytes());
    }
    let mut collected = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| anyhow!("reading {uri} failed: {error}"))?
    {
        collected.extend_from_slice(&chunk);
        if collected.len() as u64 > WEB_MAX_BYTES {
            return Err(anyhow!(too_large(&uri, collected.len() as u64)));
        }
    }
    Ok(builder.body(AsyncBody::from_bytes(Bytes::from(collected)))?)
}

impl HttpClient for WebClient {
    fn user_agent(&self) -> Option<&HeaderValue> {
        Some(&self.user_agent)
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(&self, request: Request<AsyncBody>) -> BoxFuture<'static, Result<Response<AsyncBody>>> {
        let uri = request.uri().to_string();
        if let Some(refused) = refused_scheme(&uri) {
            return Box::pin(async move { Err(anyhow!(refused)) });
        }
        let follow = request
            .extensions()
            .get::<RedirectPolicy>()
            .is_none_or(|policy| !matches!(policy, RedirectPolicy::NoFollow));
        let method = match reqwest::Method::from_bytes(request.method().as_str().as_bytes()) {
            Ok(method) => method,
            Err(error) => return Box::pin(async move { Err(anyhow!("{error}")) }),
        };
        let body = match request.into_body().0 {
            Inner::Empty => None,
            Inner::Bytes(cursor) => Some(cursor.into_inner()),
            Inner::AsyncReader(_) => {
                return Box::pin(async move {
                    Err(anyhow!(
                        "web requests send no streamed body; {uri} asked for one"
                    ))
                });
            }
        };
        let clients = match &self.clients {
            ClientSource::Ready(clients) => ClientSource::Ready(clients.clone()),
            ClientSource::Warming(receiver) => ClientSource::Warming(receiver.clone()),
        };
        let task = self.runtime.spawn(async move {
            let client = clients.resolve(follow).await?;
            fetch(client, method, uri, body).await
        });
        Box::pin(async move { task.await? })
    }
}

pub fn install(runtime: Handle, cx: &mut gpui::App) -> std::result::Result<(), String> {
    cx.set_http_client(Arc::new(WebClient::new(runtime)?));
    Ok(())
}

pub fn install_background(
    runtime: Handle,
    cx: &mut gpui::App,
    on_error: impl FnOnce(String, &mut gpui::App) + 'static,
) {
    let (client, receiver) = WebClient::warming(runtime);
    install_warming(client, receiver, cx, on_error);
}

fn install_warming(
    client: WebClient,
    mut receiver: tokio::sync::watch::Receiver<Option<std::result::Result<Clients, String>>>,
    cx: &mut gpui::App,
    on_error: impl FnOnce(String, &mut gpui::App) + 'static,
) {
    cx.set_http_client(Arc::new(client));
    cx.spawn(async move |cx| {
        let error = receiver
            .wait_for(Option::is_some)
            .await
            .ok()
            .and_then(|ready| {
                ready
                    .as_ref()
                    .and_then(|result| result.as_ref().err().cloned())
            });
        if let Some(error) = error {
            cx.update(|cx| on_error(error, cx));
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_names_each_cause_beneath_it() {
        #[derive(Debug)]
        struct Layer(&'static str, Option<Box<Layer>>);
        impl std::fmt::Display for Layer {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.0)
            }
        }
        impl std::error::Error for Layer {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                self.1.as_deref().map(|layer| layer as _)
            }
        }
        let error = Layer(
            "builder error",
            Some(Box::new(Layer(
                "No CA certificates were loaded from the system",
                None,
            ))),
        );
        assert_eq!(
            with_causes(&error),
            "builder error: No CA certificates were loaded from the system"
        );
    }

    #[test]
    fn only_https_links_load() {
        assert_eq!(refused_scheme("https://gitlab.com/uploads/a.png"), None);
        assert_eq!(refused_scheme("HTTPS://secure.gravatar.com/avatar/1"), None);
        assert_eq!(
            refused_scheme("http://example.com/a.png").as_deref(),
            Some(
                "web_scheme=https only, asked for http: http://example.com/a.png; use an https link"
            )
        );
        assert!(refused_scheme("file:///etc/passwd").is_some());
        assert!(refused_scheme("example.com/a.png").is_some());
    }

    async fn serve_once(answer: Vec<u8>) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback port");
        let address = listener.local_addr().expect("its address");
        tokio::spawn(async move {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let mut request = [0u8; 2048];
            let _ = stream.read(&mut request).await;
            let _ = stream.write_all(&answer).await;
            let _ = stream.shutdown().await;
        });
        format!("http://{address}/a.png")
    }

    fn plain() -> reqwest::Client {
        reqwest::Client::builder()
            .timeout(WEB_TIMEOUT)
            .build()
            .expect("a loopback client")
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a test runtime")
    }

    #[test]
    fn an_answer_comes_back_with_its_status_and_bytes() {
        runtime().block_on(async {
            use futures::AsyncReadExt;
            let uri = serve_once(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 4\r\nContent-Type: text/plain\r\n\r\ngone".to_vec(),
            )
            .await;
            let mut response = fetch(plain(), reqwest::Method::GET, uri, None)
                .await
                .expect("an answer");
            assert_eq!(response.status().as_u16(), 404);
            assert_eq!(response.headers()["content-type"], "text/plain");
            let mut body = Vec::new();
            response
                .body_mut()
                .read_to_end(&mut body)
                .await
                .expect("the body");
            assert_eq!(body, b"gone");
        });
    }

    #[test]
    fn an_answer_over_the_cap_fails_naming_it_whether_announced_or_not() {
        runtime().block_on(async {
            let announced = serve_once(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                    WEB_MAX_BYTES + 1
                )
                .into_bytes(),
            )
            .await;
            let error = fetch(plain(), reqwest::Method::GET, announced.clone(), None)
                .await
                .err()
                .expect("refused before reading");
            assert_eq!(error.to_string(), too_large(&announced, WEB_MAX_BYTES + 1));
            let mut streamed = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
            streamed.resize(streamed.len() + WEB_MAX_BYTES as usize + 1, b'x');
            let unannounced = serve_once(streamed).await;
            let error = fetch(plain(), reqwest::Method::GET, unannounced, None)
                .await
                .err()
                .expect("stopped once past the cap");
            assert!(
                error
                    .to_string()
                    .starts_with("max_web_response_bytes=26214400"),
                "{error}"
            );
        });
    }

    #[test]
    fn the_client_refuses_plain_http_before_any_request() {
        let runtime = runtime();
        let client = WebClient::new(runtime.handle().clone()).expect("the client");
        let request = Request::get("http://example.com/a.png")
            .body(AsyncBody::empty())
            .expect("a request");
        let error = runtime
            .block_on(client.send(request))
            .err()
            .expect("plain http is refused");
        assert!(
            error.to_string().starts_with("web_scheme=https only"),
            "{error}"
        );
    }

    #[test]
    fn a_too_large_answer_names_the_limit_and_the_size() {
        assert_eq!(
            too_large("https://a/b.png", 30_000_000),
            "max_web_response_bytes=26214400, https://a/b.png sent at least 30000000; open it in the browser instead"
        );
    }

    #[test]
    fn warming_client_initializes_off_thread_and_resolves_ready_clients() {
        let runtime = runtime();
        let (client, mut ready) = WebClient::warming(runtime.handle().clone());
        runtime.block_on(async {
            let state = ready
                .wait_for(Option::is_some)
                .await
                .expect("background web client init finished");
            assert!(state.as_ref().expect("ready state").is_ok());
            assert!(client.clients.resolve(true).await.is_ok());
            assert!(client.clients.resolve(false).await.is_ok());
        });
    }

    #[gpui::test]
    fn install_is_synchronous_and_install_background_surfaces_init_errors(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = runtime();
        cx.update(|cx| {
            install(runtime.handle().clone(), cx).expect("synchronous install succeeds");
        });
        let (sender, receiver) = tokio::sync::watch::channel(None);
        let client = WebClient {
            clients: ClientSource::Warming(receiver.clone()),
            runtime: runtime.handle().clone(),
            user_agent: HeaderValue::from_static(USER_AGENT),
        };
        let reported = Arc::new(std::sync::Mutex::new(None));
        let seen = reported.clone();
        cx.update(|cx| {
            install_warming(client, receiver, cx, move |error, _| {
                *seen.lock().expect("reported error") = Some(error);
            });
        });
        let _ = sender.send(Some(Err("synthetic TLS store failure".into())));
        cx.run_until_parked();
        assert_eq!(
            reported.lock().expect("reported error").as_deref(),
            Some("synthetic TLS store failure")
        );
    }
}
