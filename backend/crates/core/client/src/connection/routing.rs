use super::*;

impl Inner {
    pub(super) fn receive(&self, text: &str, parts: &mut Reassembler) -> Option<Ended> {
        self.observe(Observed::Received(text));
        if let Some(head) = relay::head(text) {
            if matches!(head.kind, Kind::Res | Kind::End) {
                self.lock().multi.discard(head.id);
            }
            if self.relay_whole(head.kind, head.id, text) {
                return None;
            }
        }
        match serde_json::from_str::<ServerFrame>(text) {
            Ok(ServerFrame::Part(part)) => match part.id {
                Some(id) => self.receive_part(id, part, text.len()),
                None => match parts.push(part) {
                    Ok(None) => None,
                    Ok(Some(json)) => self.joined(&json),
                    Err(error) => {
                        self.fail_typed(
                            &reassembly_failure(&error, true, LEGACY_JOIN_FAILED),
                            &reassembly_failure(&error, false, LEGACY_JOIN_FAILED),
                        );
                        Some(Ended::Dropped(format!(
                            "cannot reassemble a large frame: {error}"
                        )))
                    }
                },
            },
            Ok(frame) => self.route(frame, text.len()),
            Err(_) => self.fail_undecodable(text),
        }
    }

    pub(super) fn joined(&self, json: &str) -> Option<Ended> {
        self.observe(Observed::Reassembled(json));
        match serde_json::from_str::<ServerFrame>(json) {
            Ok(ServerFrame::Part(_)) => {
                let why = "a frame joined on this connection that names no request or \
                    subscription was itself a part, so every request and subscription on it ends";
                self.fail_typed(
                    &unreadable(why.to_owned(), true),
                    &unreadable(why.to_owned(), false),
                );
                Some(Ended::Dropped(why.to_owned()))
            }
            Ok(frame) => self.route(frame, json.len()),
            Err(_) => self.fail_undecodable(json),
        }
    }

    fn joined_for(&self, id: u64, json: &str) -> Option<Ended> {
        self.observe(Observed::Reassembled(json));
        match serde_json::from_str::<ServerFrame>(json) {
            Ok(frame) => {
                let shared = self.lock();
                let valid = match &frame {
                    ServerFrame::Res { id: inner, .. } => {
                        *inner == id
                            && matches!(shared.calls.get(&id), Some(PendingCall::Value { .. }))
                    }
                    ServerFrame::Snap { id: inner, .. }
                    | ServerFrame::Evt { id: inner, .. }
                    | ServerFrame::End { id: inner, .. } => {
                        *inner == id && shared.subs.contains_key(&id)
                    }
                    ServerFrame::Welcome(_) | ServerFrame::Bye { .. } | ServerFrame::Part(_) => {
                        false
                    }
                };
                drop(shared);
                if valid {
                    return self.route(frame, json.len());
                }
                self.fail_id(id, |answer| {
                    unreadable(
                        "a reassembled frame's kind or id doesn't match its owner".to_owned(),
                        answer,
                    )
                });
            }
            Err(error) => self.fail_id(id, |answer| {
                unreadable(
                    format!("cannot decode a reassembled frame: {error}"),
                    answer,
                )
            }),
        }
        None
    }

    fn fail_id(&self, id: u64, cause: impl Fn(bool) -> CallError) {
        let mut shared = self.lock();
        shared.multi.discard(id);
        let call = match shared.calls.get(&id) {
            Some(PendingCall::Value { .. }) => shared.calls.remove(&id),
            Some(PendingCall::Raw { .. }) | None => None,
        };
        let sub = shared.subs.remove(&id);
        let frame = match (&call, &sub) {
            (_, Some(_)) => Some(ClientFrame::Unsub { id }),
            (Some(_), None) => Some(ClientFrame::Cancel { id }),
            (None, None) => None,
        };
        if let (Some(frame), Some(link)) = (frame, &shared.link) {
            let _ = link.send(encode(&frame));
        }
        drop(shared);
        if let Some(call) = call {
            let error = cause(true);
            tracing::warn!(event = "client.parts_broken", error_kind = %error.cause(), id, "{error}");
            call.fail(error);
        }
        if let Some(sub) = sub {
            let error = cause(false);
            tracing::warn!(event = "client.parts_broken", error_kind = %error.cause(), id, "{error}");
            sub.fail(error);
        }
    }

    fn fail_typed(&self, answers: &CallError, subscriptions: &CallError) {
        let (calls, subs) = {
            let mut shared = self.lock();
            let calls: Vec<PendingCall> = shared
                .calls
                .extract_if(|_, call| matches!(call, PendingCall::Value { .. }))
                .map(|(_, call)| call)
                .collect();
            let subs: Vec<Arc<SubShared>> = shared.subs.drain().map(|(_, sub)| sub).collect();
            (calls, subs)
        };
        for call in calls {
            call.fail(answers.clone());
        }
        for sub in subs {
            sub.fail(subscriptions.clone());
        }
    }

    fn relay_whole(&self, kind: Kind, id: u64, text: &str) -> bool {
        let mut shared = self.lock();
        match kind {
            Kind::Res => {
                if !matches!(shared.calls.get(&id), Some(PendingCall::Raw { .. })) {
                    return false;
                }
                if let Some(PendingCall::Raw { pieces, .. }) = shared.calls.remove(&id) {
                    let _ = pieces.send(Ok(RawPiece::Whole(text.to_owned())));
                }
                true
            }
            Kind::Snap | Kind::Evt => {
                let Some(relay) = shared.relays.get(&id).cloned() else {
                    return false;
                };
                drop(shared);
                let step = RelayStep::Piece(RawPiece::Whole(text.to_owned()));
                let handed = relay.push(self, step, text.len());
                self.handed(&relay, handed);
                true
            }
            Kind::End => false,
        }
    }

    pub(super) fn receive_part(&self, id: u64, part: Part, size: usize) -> Option<Ended> {
        let mut shared = self.lock();
        if let Some(PendingCall::Raw {
            pieces, sequence, ..
        }) = shared.calls.get_mut(&id)
        {
            match sequence.next(&part) {
                Ok(last) => {
                    let _ = pieces.send(Ok(RawPiece::Part(part)));
                    if last {
                        shared.calls.remove(&id);
                    }
                }
                Err(why) => {
                    if let Some(call) = shared.calls.remove(&id) {
                        call.fail(unreadable(why, true));
                    }
                    if let Some(link) = &shared.link {
                        let _ = link.send(encode(&ClientFrame::Cancel { id }));
                    }
                }
            }
            return None;
        }
        if let Some(relay) = shared.relays.get(&id).cloned() {
            drop(shared);
            let handed = relay.push_part(self, part, size);
            self.handed(&relay, handed);
            return None;
        }
        let typed = matches!(shared.calls.get(&id), Some(PendingCall::Value { .. }))
            || shared.subs.contains_key(&id);
        if !typed {
            return None;
        }
        match shared.multi.push(part) {
            Ok(None) => None,
            Ok(Some((owner, json))) => {
                drop(shared);
                self.joined_for(owner, &json)
            }
            Err(error) => {
                drop(shared);
                self.fail_id(id, |answer| reassembly_failure(&error, answer, JOIN_FAILED));
                None
            }
        }
    }

    pub(super) fn route(&self, frame: ServerFrame, size: usize) -> Option<Ended> {
        match frame {
            ServerFrame::Res { id, outcome, .. } => {
                let call = self.lock().calls.remove(&id);
                match call {
                    Some(PendingCall::Value { reply, .. }) => {
                        let _ = reply.send(match outcome {
                            Outcome::Ok(value) => Ok(value),
                            Outcome::Err(error) => Err(CallError::Server(error)),
                        });
                    }
                    Some(PendingCall::Raw { pieces, .. }) => {
                        let text = encode_server(&ServerFrame::res(id, outcome));
                        let _ = pieces.send(Ok(RawPiece::Whole(text)));
                    }
                    None => {}
                }
            }
            ServerFrame::Snap {
                id, data, cursor, ..
            } => match self.relay_of(id) {
                Some(relay) => self.relay_frame(&relay, &ServerFrame::snap(id, data, cursor)),
                None => self.push(id, RawStep::Snapshot { data, cursor }, size),
            },
            ServerFrame::Evt {
                id, data, cursor, ..
            } => match self.relay_of(id) {
                Some(relay) => self.relay_frame(&relay, &ServerFrame::evt(id, data, cursor)),
                None => self.push(id, RawStep::Event { data, cursor }, size),
            },
            ServerFrame::End {
                id,
                reason,
                resume_cursor,
                error,
            } => {
                let (sub, relay) = {
                    let mut shared = self.lock();
                    (shared.subs.remove(&id), shared.relays.remove(&id))
                };
                if let Some(sub) = sub {
                    sub.end(reason, resume_cursor, error);
                } else if let Some(relay) = relay {
                    relay.end(self, reason, resume_cursor, error);
                }
            }
            ServerFrame::Bye {
                reason,
                message,
                supported,
            } => {
                return Some(match reason {
                    ByeReason::Shutdown
                    | ByeReason::DuplicateClient
                    | ByeReason::Unresponsive
                    | ByeReason::HelloTimeout
                    | ByeReason::Unknown => {
                        Ended::Dropped(format!("the daemon closed the connection: {message}"))
                    }
                    _ => Ended::Fatal(ConnectError::Refused {
                        reason,
                        message,
                        supported,
                    }),
                });
            }
            ServerFrame::Part(_) => {
                return Some(Ended::Dropped("a part inside a part".to_owned()));
            }
            ServerFrame::Welcome(_) => {
                tracing::warn!(
                    event = "client.welcome_repeated",
                    "ignoring a welcome after the handshake"
                );
            }
        }
        None
    }

    fn relay_of(&self, id: u64) -> Option<Arc<RelayShared>> {
        self.lock().relays.get(&id).cloned()
    }

    fn relay_frame(&self, relay: &RelayShared, frame: &ServerFrame) {
        let text = encode_server(frame);
        let size = text.len();
        let handed = relay.push(self, RelayStep::Piece(RawPiece::Whole(text)), size);
        self.handed(relay, handed);
    }

    pub(super) fn push(&self, id: u64, step: RawStep, size: usize) {
        let Some(sub) = self.lock().subs.get(&id).cloned() else {
            return;
        };
        if sub.push(step, size) == Pushed::Overflow {
            let mut shared = self.lock();
            shared.multi.discard(id);
            shared.subs.remove(&id);
            if let Some(link) = &shared.link {
                let _ = link.send(encode(&ClientFrame::Unsub { id }));
            }
        }
    }

    fn fail_undecodable(&self, text: &str) -> Option<Ended> {
        tracing::warn!(
            event = "client.frame_undecodable",
            "ignoring a server frame this client cannot decode"
        );
        let value: Value = serde_json::from_str(text).ok()?;
        let kind = value.get("t").and_then(Value::as_str)?;
        let id = value.get("id").and_then(Value::as_u64)?;
        match kind {
            "res" => {
                let call = self.lock().calls.remove(&id);
                if let Some(call) = call {
                    call.fail(unreadable(
                        "cannot decode the server's answer frame".to_owned(),
                        true,
                    ));
                }
            }
            "snap" | "evt" => {
                let sub = {
                    let mut shared = self.lock();
                    let sub = shared.subs.remove(&id);
                    if sub.is_some() {
                        shared.multi.discard(id);
                        if let Some(link) = &shared.link {
                            let _ = link.send(encode(&ClientFrame::Unsub { id }));
                        }
                    }
                    sub
                };
                if let Some(sub) = sub {
                    sub.fail(CallError::Protocol(format!(
                        "cannot decode the server's {kind} frame"
                    )));
                }
            }
            _ => {}
        }
        None
    }

    pub(super) fn receive_binary(&self, frame: &Bytes) {
        self.observe(Observed::ReceivedBinary(frame));
        let (sub, step) = match binary::decode(frame) {
            Ok(BinaryFrame::TerminalOutput { sub, offset, bytes }) => {
                let bytes = frame.slice_ref(bytes);
                (sub, RawStep::Bytes { offset, bytes })
            }
            Ok(BinaryFrame::TerminalReplay { sub, bytes }) => {
                let bytes = frame.slice_ref(bytes);
                (sub, RawStep::Replay { bytes })
            }
            Ok(other) => {
                tracing::debug!(?other, "ignoring a binary frame");
                return;
            }
            Err(error) => {
                tracing::debug!(error_kind = %error.cause(), "ignoring a binary frame");
                return;
            }
        };
        let Some(relay) = self.relay_of(sub) else {
            self.push(sub, step, frame.len());
            return;
        };
        let step = match step {
            RawStep::Bytes { offset, bytes } => RelayStep::Bytes { offset, bytes },
            RawStep::Replay { bytes } => RelayStep::Replay { bytes },
            RawStep::Snapshot { .. }
            | RawStep::Event { .. }
            | RawStep::End { .. }
            | RawStep::Error { .. } => return,
        };
        let handed = relay.push(self, step, frame.len());
        self.handed(&relay, handed);
    }
}
