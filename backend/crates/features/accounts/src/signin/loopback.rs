use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;

const REQUEST_BYTES: usize = 32 * 1024;

const READ_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Callback {
    Code(String),
    Error {
        code: String,
        description: Option<String>,
    },
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Landing {
    Redirect(&'static str),
    Page,
}

pub(crate) struct Listener {
    listener: TcpListener,
    path: &'static str,
    state: String,
    landing: Landing,
}

impl Listener {
    pub(crate) async fn bind(
        port: u16,
        path: &'static str,
        state: String,
        landing: Landing,
    ) -> io::Result<Listener> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).await?;
        Ok(Listener {
            listener,
            path,
            state,
            landing,
        })
    }

    pub(crate) fn port(&self) -> io::Result<u16> {
        Ok(self.listener.local_addr()?.port())
    }

    pub(crate) async fn wait(self) -> Callback {
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                accepted = self.listener.accept() => {
                    if let Ok((stream, _)) = accepted {
                        connections.spawn(answer(
                            stream,
                            self.path,
                            self.state.clone(),
                            self.landing,
                        ));
                    }
                }
                Some(joined) = connections.join_next(), if !connections.is_empty() => {
                    if let Ok(Some(callback)) = joined {
                        return callback;
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    NotFound,
    BadRequest,
    Callback(Callback),
}

fn judge(method: &str, target: &str, path: &str, state: &str) -> Verdict {
    if !super::paste::valid_encoding(target) || target.contains('#') {
        return Verdict::BadRequest;
    }
    let (given_path, query) = target.split_once('?').unwrap_or((target, ""));
    if method != "GET" || given_path != path {
        return Verdict::NotFound;
    }
    match super::paste::query(query, state) {
        Ok(callback) => Verdict::Callback(callback),
        Err(_) => Verdict::BadRequest,
    }
}

async fn answer(
    mut stream: TcpStream,
    path: &'static str,
    state: String,
    landing: Landing,
) -> Option<Callback> {
    let head = match tokio::time::timeout(READ_TIMEOUT, read_head(&mut stream)).await {
        Ok(Ok(Some(head))) => head,
        Ok(Ok(None)) => {
            respond(&mut stream, "431 Request Header Fields Too Large", None).await;
            return None;
        }
        Ok(Err(_)) | Err(_) => return None,
    };
    let mut words = head.lines().next().unwrap_or_default().split(' ');
    let (method, target) = (
        words.next().unwrap_or_default(),
        words.next().unwrap_or_default(),
    );
    match judge(method, target, path, &state) {
        Verdict::NotFound => {
            respond(&mut stream, "404 Not Found", None).await;
            None
        }
        Verdict::BadRequest => {
            respond(&mut stream, "400 Bad Request", None).await;
            None
        }
        Verdict::Callback(callback) => {
            match (&callback, landing) {
                (Callback::Code(_), Landing::Redirect(to)) => {
                    respond(&mut stream, "302 Found", Some(to)).await;
                }
                (Callback::Code(_), Landing::Page) => {
                    respond(&mut stream, "200 OK", None).await;
                }
                (Callback::Error { .. }, _) => respond(&mut stream, "200 OK", None).await,
            }
            Some(callback)
        }
    }
}

async fn read_head(stream: &mut TcpStream) -> io::Result<Option<String>> {
    let mut head = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let read = stream.read(&mut buffer).await?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        head.extend_from_slice(&buffer[..read]);
        if head.len() > REQUEST_BYTES {
            return Ok(None);
        }
        if head.windows(4).any(|window| window == b"\r\n\r\n") {
            return Ok(Some(String::from_utf8_lossy(&head).into_owned()));
        }
    }
}

async fn respond(stream: &mut TcpStream, status: &str, location: Option<&str>) {
    let text = match status {
        "200 OK" => "Sign-in finished. Return to Minicode; you can close this window.",
        "302 Found" => "",
        _ => "This isn't the sign-in callback.",
    };
    let location = location
        .map(|to| format!("Location: {to}\r\n"))
        .unwrap_or_default();
    let response = format!(
        "HTTP/1.1 {status}\r\n{location}Content-Type: text/plain; charset=utf-8\r\nContent-Length: \
         {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn send(port: u16, request: &[u8]) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        stream.write_all(request).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        response.lines().next().unwrap_or_default().to_owned()
    }

    fn get(target: &str) -> Vec<u8> {
        format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").into_bytes()
    }

    #[tokio::test]
    async fn signin_callback_rejects_forged_requests() {
        let listener = Listener::bind(0, "/callback", "s1".into(), Landing::Redirect("https://ok"))
            .await
            .unwrap();
        let port = listener.port().unwrap();
        let waiting = tokio::spawn(listener.wait());
        assert_eq!(
            send(port, &get("/other?state=s1&code=c")).await,
            "HTTP/1.1 404 Not Found"
        );
        assert_eq!(
            send(port, &get("/callback?state=s1&state=s1&code=c")).await,
            "HTTP/1.1 400 Bad Request"
        );
        assert_eq!(
            send(port, &get("/callback?state=s1")).await,
            "HTTP/1.1 400 Bad Request"
        );
        assert_eq!(
            send(port, &get("/callback?state=s2&code=c")).await,
            "HTTP/1.1 400 Bad Request"
        );
        assert_eq!(
            send(port, &get("/callback?state=s1&code=c&error=x")).await,
            "HTTP/1.1 400 Bad Request"
        );
        let oversized = format!(
            "GET /callback HTTP/1.1\r\nX-Pad: {}\r\n\r\n",
            "a".repeat(REQUEST_BYTES)
        );
        assert_eq!(
            send(port, oversized.as_bytes()).await,
            "HTTP/1.1 431 Request Header Fields Too Large"
        );
        assert!(!waiting.is_finished());
        assert_eq!(
            send(port, &get("/callback?code=the%20code&state=s1")).await,
            "HTTP/1.1 302 Found"
        );
        assert_eq!(waiting.await.unwrap(), Callback::Code("the code".into()));
    }

    #[tokio::test]
    async fn a_stray_connection_finishing_first_never_hides_the_callback_after_it() {
        let listener = Listener::bind(0, "/callback", "s1".into(), Landing::Page)
            .await
            .unwrap();
        let port = listener.port().unwrap();
        let waiting = tokio::spawn(listener.wait());
        let mut callback = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        assert_eq!(send(port, &get("/other")).await, "HTTP/1.1 404 Not Found");
        callback
            .write_all(&get("/callback?state=s1&code=late"))
            .await
            .unwrap();
        let mut response = String::new();
        callback.read_to_string(&mut response).await.unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        let answered = tokio::time::timeout(Duration::from_secs(10), waiting)
            .await
            .expect("the callback ended the wait without another connection")
            .unwrap();
        assert_eq!(answered, Callback::Code("late".into()));
    }

    #[test]
    fn signin_callback_reads_a_provider_error() {
        assert_eq!(
            judge(
                "GET",
                "/auth/callback?error=access_denied&state=s",
                "/auth/callback",
                "s"
            ),
            Verdict::Callback(Callback::Error {
                code: "access_denied".into(),
                description: None
            })
        );
        assert_eq!(
            judge(
                "POST",
                "/auth/callback?code=c&state=s",
                "/auth/callback",
                "s"
            ),
            Verdict::NotFound
        );
    }
}
