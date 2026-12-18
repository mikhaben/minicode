use minicode_kernel::LogCause;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;

use crate::{CallContext, TopicHandler, TopicItem, TopicStep, TopicStream, topic_params};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::AppId;
use minicode_protocol::presentation::{
    PresentationIntent, PresentationIntents, PresentationIntentsSnapshot,
};

const BACKLOG: usize = 64;

#[derive(Clone)]
pub struct Presentation {
    intents: broadcast::Sender<(AppId, PresentationIntent)>,
    listeners: Arc<Mutex<HashMap<AppId, usize>>>,
}

impl Default for Presentation {
    fn default() -> Presentation {
        Presentation::new()
    }
}

impl Presentation {
    pub fn new() -> Presentation {
        Presentation {
            intents: broadcast::channel(BACKLOG).0,
            listeners: Arc::default(),
        }
    }

    pub fn publish(&self, app: AppId, intent: PresentationIntent) {
        let _ = self.intents.send((app, intent));
    }

    pub fn listened(&self, app: AppId) -> bool {
        self.listeners().get(&app).is_some_and(|count| *count > 0)
    }

    fn listeners(&self) -> std::sync::MutexGuard<'_, HashMap<AppId, usize>> {
        self.listeners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn topic(&self) -> Arc<dyn TopicHandler> {
        Arc::new(self.clone())
    }
}

#[async_trait]
impl TopicHandler for Presentation {
    async fn open(
        &self,
        ctx: CallContext,
        params: Value,
        _cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let params = topic_params::<PresentationIntents>(params)?;
        let app = ctx.owner(params.app.as_ref())?;
        let intents = self.intents.subscribe();
        let first = TopicItem {
            data: serde_json::to_value(PresentationIntentsSnapshot::default())
                .map_err(|error| {
                    BackendError::new(
                        ErrorCode::Internal,
                        format!("cannot encode the presentation snapshot: {error}"),
                    )
                })?
                .into(),
            cursor: "0".to_owned(),
        };
        *self.listeners().entry(app).or_default() += 1;
        Ok((
            first,
            Box::new(IntentStream {
                intents,
                delivered: 0,
                app,
                presentation: self.clone(),
            }),
        ))
    }
}

struct IntentStream {
    intents: broadcast::Receiver<(AppId, PresentationIntent)>,
    delivered: u64,
    app: AppId,
    presentation: Presentation,
}

impl Drop for IntentStream {
    fn drop(&mut self) {
        let mut listeners = self.presentation.listeners();
        if let Some(count) = listeners.get_mut(&self.app) {
            *count = count.saturating_sub(1);
        }
    }
}

#[async_trait]
impl TopicStream for IntentStream {
    async fn next(&mut self) -> Option<TopicStep> {
        loop {
            match self.intents.recv().await {
                Ok((app, _)) if app != self.app => {}
                Ok((_, intent)) => {
                    let data = match serde_json::to_value(intent) {
                        Ok(data) => data,
                        Err(error) => {
                            tracing::warn!(
                                error_kind = %error.cause(),
                                event = "presentation.intent",
                                subsystem = "backend",
                                outcome = "error",
                                "cannot encode a presentation intent, so it is dropped: {error}"
                            );
                            continue;
                        }
                    };
                    self.delivered += 1;
                    return Some(TopicStep::Event(TopicItem {
                        data: data.into(),
                        cursor: self.delivered.to_string(),
                    }));
                }
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::tests::call;
    use minicode_protocol::ClientKind;
    use minicode_protocol::presentation::SessionViewParams;
    use serde_json::json;

    fn focus(id: &str) -> PresentationIntent {
        PresentationIntent::FocusSession(SessionViewParams {
            session_id: id.to_owned(),
        })
    }

    #[tokio::test]
    async fn intents_reach_only_their_app() {
        let presentation = Presentation::new();
        let minibot = AppId::new("minibot");
        let ctx = call(ClientKind::Desktop, Some(minibot));
        let (_, mut stream) = presentation.open(ctx, json!({}), None).await.unwrap();
        assert!(presentation.listened(minibot));
        assert!(!presentation.listened(AppId::MINICODE));

        presentation.publish(AppId::MINICODE, focus("theirs"));
        presentation.publish(minibot, focus("mine"));
        let Some(TopicStep::Event(item)) = stream.next().await else {
            panic!("the subscription ended");
        };
        let heard: PresentationIntent = serde_json::from_value(item.data.to_value()).unwrap();
        assert_eq!(heard, focus("mine"));

        drop(stream);
        assert!(!presentation.listened(minibot));
    }
}
