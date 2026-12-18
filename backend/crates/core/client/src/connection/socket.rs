use super::*;

pub(super) type Socket = WebSocketStream<tokio_tungstenite::MaybeTlsStream<Box<dyn Io>>>;

pub(super) struct Redial {
    pub(super) path: PathBuf,
    pub(super) hello: Hello,
}

pub(super) async fn drive(
    inner: Arc<Inner>,
    socket: Socket,
    outbound: Outbound,
    stopped: oneshot::Receiver<()>,
    redial: Option<Redial>,
) {
    drive_connections(&inner, socket, outbound, stopped, redial).await;
    inner.ended.cancel();
}

async fn drive_connections(
    inner: &Inner,
    mut socket: Socket,
    mut outbound: Outbound,
    mut stopped: oneshot::Receiver<()>,
    redial: Option<Redial>,
) {
    loop {
        match serve(inner, &mut socket, &mut outbound, &mut stopped).await {
            Ended::Stopped => {
                inner.shut_down(None);
                return;
            }
            Ended::Closed => {
                inner.shut_down(Some(closed_state()));
                return;
            }
            Ended::Fatal(error) => {
                tracing::warn!(
                    event = "client.refused",
                    error_kind = %error.cause(),
                    "the daemon refused this client; not reconnecting"
                );
                inner.shut_down(Some(ConnectionState::Failed { error }));
                return;
            }
            Ended::Dropped(reason) => {
                let Some(redial) = &redial else {
                    inner.shut_down(Some(ConnectionState::Closed { reason }));
                    return;
                };
                tracing::info!(
                    event = "client.reconnecting",
                    "connection to the daemon dropped ({reason}); reconnecting"
                );
                inner.disconnected();
                let Some((next, next_outbound)) = reconnect(inner, redial, &mut stopped).await
                else {
                    return;
                };
                socket = next;
                outbound = next_outbound;
            }
        }
    }
}

type SendHalf<'a> = SplitSink<&'a mut Socket, Message>;

struct Writing<'a> {
    send: BoxFuture<'a, (SendHalf<'a>, Result<(), WsError>)>,
    done: Done,
}

struct Done {
    ack: Option<oneshot::Sender<bool>>,
    input: usize,
}

impl Done {
    fn finish(mut self, outbound: &Outbound, sent: bool) {
        if let Some(ack) = self.ack.take() {
            let _ = ack.send(sent);
        }
        outbound.written(self.input);
    }
}

impl Drop for Done {
    fn drop(&mut self) {
        if let Some(ack) = self.ack.take() {
            let _ = ack.send(false);
        }
    }
}

fn write<'a>(mut sink: SendHalf<'a>, message: Message, done: Done) -> Writing<'a> {
    Writing {
        send: async move {
            let sent = sink.send(message).await;
            (sink, sent)
        }
        .boxed(),
        done,
    }
}

async fn serve(
    inner: &Inner,
    socket: &mut Socket,
    outbound: &mut Outbound,
    stopped: &mut oneshot::Receiver<()>,
) -> Ended {
    let mut parts = Reassembler::new();
    let mut paused = inner.paused.subscribe();
    let mut health = inner
        .health
        .then(|| Health::new(tokio::time::Instant::now()));
    let (sink, mut stream) = (&mut *socket).split();
    let mut sink = Some(sink);
    let mut writing: Option<Writing<'_>> = None;
    let mut ping: Option<u64> = None;
    loop {
        if let Some(health) = &mut health {
            health.observe(tokio::time::Instant::now());
        }
        if writing.is_none()
            && let Some(nonce) = ping.take()
            && let Some(half) = sink.take()
        {
            let payload = health::ping_payload(nonce).to_vec();
            let done = Done {
                ack: None,
                input: 0,
            };
            writing = Some(write(half, Message::Ping(payload.into()), done));
        }
        let held = *paused.borrow_and_update();
        let due = health.as_ref().filter(|_| !held).map(Health::due);
        let busy = writing.is_some();
        let free = sink.is_some();
        let in_flight =
            futures::future::OptionFuture::from(writing.as_mut().map(|writing| &mut writing.send));
        tokio::select! {
            _ = &mut *stopped => return Ended::Stopped,
            () = inner.close.cancelled() => return Ended::Closed,
            written = in_flight, if busy => {
                let (Some((half, sent)), Some(finished)) = (written, writing.take()) else {
                    continue;
                };
                sink = Some(half);
                finished.done.finish(outbound, sent.is_ok());
                if let Err(error) = sent {
                    return Ended::Dropped(error.to_string());
                }
            }
            frame = outbound.recv(), if free => {
                let Some(half) = sink.take() else {
                    continue;
                };
                writing = Some(match frame {
                    Some(Outgoing::Text { text, ack }) => {
                        inner.observe(Observed::Sent(&text));
                        write(half, Message::text(text), Done { ack, input: 0 })
                    }
                    Some(Outgoing::Binary { frame, input }) => {
                        inner.observe(Observed::SentBinary(&frame));
                        write(half, Message::binary(frame), Done { ack: None, input })
                    }
                    None => return Ended::Dropped("the outbound queue closed".to_owned()),
                });
            }
            changed = paused.changed() => {
                if changed.is_ok()
                    && !*paused.borrow()
                    && let Some(health) = &mut health
                {
                    health.resumed(tokio::time::Instant::now());
                }
            }
            () = tokio::time::sleep_until(due.unwrap_or_else(tokio::time::Instant::now)),
                if due.is_some() =>
            {
                let Some(health) = &mut health else {
                    continue;
                };
                match health.action(tokio::time::Instant::now()) {
                    None => {}
                    Some(Action::Ping(nonce)) => ping = Some(nonce),
                    Some(Action::Expired) => {
                        return Ended::Dropped(format!(
                            "the link answered no ping: link_pong_ms={}",
                            health::PONG_WITHIN.as_millis()
                        ));
                    }
                }
            }
            message = stream.next(), if !held => {
                if let Some(health) = &mut health {
                    health.received(tokio::time::Instant::now());
                }
                match message {
                    Some(Ok(Message::Text(text))) => {
                        if let Some(ended) = inner.receive(text.as_str(), &mut parts) {
                            return ended;
                        }
                    }
                    Some(Ok(Message::Binary(frame))) => inner.receive_binary(&frame),
                    Some(Ok(Message::Pong(payload))) => {
                        if let Some(health) = &mut health {
                            health.pong(&payload, tokio::time::Instant::now());
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        return Ended::Dropped("the daemon closed the connection".to_owned());
                    }
                    Some(Err(error)) => return Ended::Dropped(error.to_string()),
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}

fn closed_state() -> ConnectionState {
    ConnectionState::Closed {
        reason: "the connection was closed".to_owned(),
    }
}

async fn reconnect(
    inner: &Inner,
    redial: &Redial,
    stopped: &mut oneshot::Receiver<()>,
) -> Option<(Socket, Outbound)> {
    let mut attempt: u32 = 0;
    let mut error = None;
    loop {
        attempt = attempt.saturating_add(1);
        inner
            .state
            .send_replace(ConnectionState::Reconnecting { attempt, error });
        tokio::select! {
            () = tokio::time::sleep(retry_delay(attempt)) => {}
            _ = &mut *stopped => {
                inner.shut_down(None);
                return None;
            }
            () = inner.close.cancelled() => {
                inner.shut_down(Some(closed_state()));
                return None;
            }
        }
        let endpoint = Endpoint::Socket(redial.path.clone());
        let result = tokio::select! {
            result = establish(endpoint, &redial.hello, inner.observer.as_ref()) => result,
            _ = &mut *stopped => {
                inner.shut_down(None);
                return None;
            }
            () = inner.close.cancelled() => {
                inner.shut_down(Some(closed_state()));
                return None;
            }
        };
        match result {
            Ok((socket, welcome)) => return Some((socket, inner.connected(welcome))),
            Err(failure) if is_fatal(&failure) => {
                tracing::warn!(
                    event = "client.refused",
                    error_kind = %failure.cause(),
                    "the daemon refused this client; not reconnecting"
                );
                inner.shut_down(Some(ConnectionState::Failed { error: failure }));
                return None;
            }
            Err(failure) => {
                tracing::debug!(error_kind = %failure.cause(), attempt, "reconnect attempt failed");
                error = Some(failure);
            }
        }
    }
}

fn retry_delay(attempt: u32) -> Duration {
    let doublings = attempt.saturating_sub(1).min(5);
    RECONNECT_FIRST_DELAY
        .saturating_mul(1 << doublings)
        .min(RECONNECT_MAX_DELAY)
}

pub(super) fn is_fatal(error: &ConnectError) -> bool {
    matches!(
        error,
        ConnectError::Refused { reason, .. }
            if !matches!(
                reason,
                ByeReason::DuplicateClient
                    | ByeReason::Shutdown
                    | ByeReason::Unresponsive
                    | ByeReason::HelloTimeout
                    | ByeReason::Unknown
            )
    )
}

pub(super) async fn establish(
    endpoint: Endpoint,
    hello: &Hello,
    observer: Option<&FrameObserver>,
) -> Result<(Socket, Welcome), ConnectError> {
    tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        let (stream, request) = open(endpoint).await?;
        let connector = super::super::remote::connector(request.uri().scheme_str())?;
        let (mut socket, _) =
            tokio_tungstenite::client_async_tls_with_config(request, stream, None, Some(connector))
                .await
                .map_err(|error| ConnectError::Io(format!("websocket upgrade failed: {error}")))?;
        let welcome = handshake(&mut socket, hello, observer).await?;
        Ok((socket, welcome))
    })
    .await
    .map_err(|_| {
        ConnectError::Io(format!(
            "the daemon did not finish the handshake: handshake_timeout={} s",
            HANDSHAKE_TIMEOUT.as_secs()
        ))
    })?
}

pub(super) async fn open(endpoint: Endpoint) -> Result<(Box<dyn Io>, Request), ConnectError> {
    match endpoint {
        Endpoint::Socket(path) => match tokio::net::UnixStream::connect(&path).await {
            Ok(stream) => Ok((
                Box::new(stream),
                request(&format!("ws://localhost{WS_PATH}"))?,
            )),
            Err(error) => Err(connect_failed(&error, &path.display().to_string())),
        },
        Endpoint::Webview {
            port,
            admission,
            origin,
        } => {
            let stream = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
                .await
                .map_err(|error| connect_failed(&error, &format!("127.0.0.1:{port}")))?;
            stream
                .set_nodelay(true)
                .map_err(|error| ConnectError::Io(error.to_string()))?;
            let mut request = request(&format!("ws://127.0.0.1:{port}{WS_PATH}"))?;
            super::super::remote::admit(&mut request, &admission, &origin)?;
            Ok((Box::new(stream), request))
        }
        Endpoint::Io(stream) => Ok((stream, request(&format!("ws://localhost{WS_PATH}"))?)),
        Endpoint::Remote {
            url,
            admission,
            origin,
        } => {
            let request = super::super::remote::request(&url, &admission, &origin)?;
            let host = request
                .uri()
                .host()
                .ok_or_else(|| ConnectError::Io("peer URL has no host".into()))?;
            let port =
                request
                    .uri()
                    .port_u16()
                    .unwrap_or(if request.uri().scheme_str() == Some("wss") {
                        443
                    } else {
                        80
                    });
            let stream = tokio::net::TcpStream::connect((host.trim_matches(['[', ']']), port))
                .await
                .map_err(|error| connect_failed(&error, &format!("{host}:{port}")))?;
            stream
                .set_nodelay(true)
                .map_err(|error| ConnectError::Io(error.to_string()))?;
            Ok((Box::new(stream), request))
        }
    }
}

pub(crate) fn request(url: &str) -> Result<Request, ConnectError> {
    url.into_client_request()
        .map_err(|error| ConnectError::Io(format!("cannot build the upgrade request: {error}")))
}

pub(crate) fn header(value: &str, what: &str) -> Result<HeaderValue, ConnectError> {
    HeaderValue::from_str(value)
        .map_err(|_| ConnectError::Io(format!("the {what} is not a valid header value")))
}

fn connect_failed(error: &io::Error, target: &str) -> ConnectError {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => ConnectError::NotRunning,
        _ => ConnectError::Io(format!("cannot connect to {target}: {error}")),
    }
}

pub(super) async fn handshake(
    socket: &mut Socket,
    hello: &Hello,
    observer: Option<&FrameObserver>,
) -> Result<Welcome, ConnectError> {
    let text = encode(&ClientFrame::Hello(hello.clone()));
    if let Some(observer) = observer {
        observer(Observed::Sent(&text));
    }
    socket
        .send(Message::text(text))
        .await
        .map_err(|error| ConnectError::Io(format!("handshake failed: {error}")))?;
    let text = loop {
        match socket.next().await {
            Some(Ok(Message::Text(text))) => break text,
            Some(Ok(Message::Close(_))) | None => {
                return Err(ConnectError::Io(
                    "the daemon closed the connection during the handshake".to_owned(),
                ));
            }
            Some(Err(error)) => {
                return Err(ConnectError::Io(format!("handshake failed: {error}")));
            }
            Some(Ok(_)) => {}
        }
    };
    if let Some(observer) = observer {
        observer(Observed::Received(text.as_str()));
    }
    match serde_json::from_str::<ServerFrame>(text.as_str()) {
        Ok(ServerFrame::Welcome(welcome)) if welcome.protocol == PROTOCOL_GENERATION => Ok(welcome),
        Ok(ServerFrame::Welcome(welcome)) => Err(ConnectError::Io(format!(
            "the daemon welcomed protocol {} where {PROTOCOL_GENERATION} was asked for",
            welcome.protocol
        ))),
        Ok(ServerFrame::Bye {
            reason,
            message,
            supported,
        }) => Err(ConnectError::Refused {
            reason,
            message,
            supported,
        }),
        Ok(_) => Err(ConnectError::Io(
            "the daemon sent another frame where a welcome belongs".to_owned(),
        )),
        Err(error) => Err(ConnectError::Io(format!(
            "cannot decode a handshake frame: {error}"
        ))),
    }
}
