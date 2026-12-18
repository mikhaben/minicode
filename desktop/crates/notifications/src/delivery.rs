use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use futures::future::LocalBoxFuture;
use minicode_protocol::Namespace;
use minicode_protocol::notifications::Notification;

use crate::rules::view_intent;

#[derive(Clone, Debug, PartialEq)]
pub struct Claimed {
    pub intent: Notification,
    pub identifier: String,
}

pub trait NotificationSource {
    fn env(&self) -> Option<&str>;
    fn namespace(&self) -> Option<Namespace>;
    fn claim(&self, ids: Vec<String>)
    -> LocalBoxFuture<'static, Result<Vec<Notification>, String>>;
    fn consume_open(
        &self,
        ids: Vec<String>,
    ) -> LocalBoxFuture<'static, Result<Vec<Notification>, String>>;
    fn open(&self, id: String) -> LocalBoxFuture<'static, Result<(), String>>;
}

pub trait NotificationShell {
    fn take_open(
        &self,
        namespace: Namespace,
    ) -> LocalBoxFuture<'static, Result<Vec<String>, String>>;
    fn show(
        &self,
        batch: Vec<Claimed>,
        env: Option<String>,
    ) -> LocalBoxFuture<'static, Result<(), String>>;
    fn open(
        &self,
        intent: Notification,
        env: Option<String>,
    ) -> LocalBoxFuture<'static, Result<(), String>>;
    fn on_error(&self, error: String);
}

type Spawn = Rc<dyn Fn(LocalBoxFuture<'static, ()>)>;

struct Hub {
    clicked: RefCell<HashMap<Namespace, Vec<String>>>,
    attachments: RefCell<Vec<Weak<Attachment>>>,
    spawn: Spawn,
}

#[derive(Clone)]
pub struct Deliveries {
    hub: Rc<Hub>,
}

struct Attachment {
    hub: Rc<Hub>,
    source: Rc<dyn NotificationSource>,
    shell: Rc<dyn NotificationShell>,
    intents: RefCell<Vec<Notification>>,
    disposed: Cell<bool>,
    pumping: Cell<bool>,
    changed: Cell<bool>,
    taking: Cell<bool>,
}

pub struct Delivery {
    attachment: Rc<Attachment>,
}

impl Deliveries {
    pub fn new(spawn: impl Fn(LocalBoxFuture<'static, ()>) + 'static) -> Self {
        Self {
            hub: Rc::new(Hub {
                clicked: RefCell::default(),
                attachments: RefCell::default(),
                spawn: Rc::new(spawn),
            }),
        }
    }

    pub fn attach(
        &self,
        source: Rc<dyn NotificationSource>,
        shell: Rc<dyn NotificationShell>,
    ) -> Delivery {
        let attachment = Rc::new(Attachment {
            hub: self.hub.clone(),
            source,
            shell,
            intents: RefCell::default(),
            disposed: Cell::new(false),
            pumping: Cell::new(false),
            changed: Cell::new(false),
            taking: Cell::new(false),
        });
        self.hub
            .attachments
            .borrow_mut()
            .push(Rc::downgrade(&attachment));
        attachment.take_open();
        Delivery { attachment }
    }
}

impl Delivery {
    pub fn rows(&self, rows: Vec<Notification>) {
        {
            let mut intents = self.attachment.intents.borrow_mut();
            intents.clear();
            for row in rows {
                let row = view_intent(row);
                match intents.iter_mut().find(|intent| intent.id == row.id) {
                    Some(known) => *known = row,
                    None => intents.push(row),
                }
            }
        }
        self.attachment.wake();
    }

    pub fn opened(&self) {
        self.attachment.take_open();
        self.attachment.wake();
    }

    pub fn take_open(&self) {
        self.attachment.take_open();
    }

    pub fn dispose(&self) {
        if self.attachment.disposed.replace(true) {
            return;
        }
        let gone = Rc::as_ptr(&self.attachment);
        self.attachment
            .hub
            .attachments
            .borrow_mut()
            .retain(|attachment| attachment.strong_count() > 0 && attachment.as_ptr() != gone);
    }
}

impl Drop for Delivery {
    fn drop(&mut self) {
        self.dispose();
    }
}

impl Attachment {
    fn prefix(&self) -> String {
        self.source
            .env()
            .map_or_else(String::new, |env| format!("remote:{env}:"))
    }

    fn ours(&self, id: &str) -> bool {
        match self.source.env() {
            Some(_) => id.starts_with(&self.prefix()),
            None => !id.starts_with("remote:"),
        }
    }

    fn env(&self) -> Option<String> {
        self.source.env().map(str::to_owned)
    }

    fn wake(self: &Rc<Self>) {
        let this = self.clone();
        (self.hub.spawn)(Box::pin(async move { this.pump().await }));
    }

    fn take_open(self: &Rc<Self>) {
        let Some(namespace) = self.source.namespace() else {
            return;
        };
        if self.disposed.get() || self.taking.get() {
            return;
        }
        self.taking.set(true);
        let taken = self.shell.take_open(namespace);
        let this = self.clone();
        (self.hub.spawn)(Box::pin(async move {
            let outcome = async {
                let ids = taken.await?;
                {
                    let mut clicked = this.hub.clicked.borrow_mut();
                    let pending = clicked.entry(namespace).or_default();
                    for id in ids {
                        if !pending.contains(&id) {
                            pending.push(id);
                        }
                    }
                }
                this.persist_clicks(namespace).await?;
                let woken: Vec<Rc<Attachment>> = this
                    .hub
                    .attachments
                    .borrow()
                    .iter()
                    .filter_map(Weak::upgrade)
                    .collect();
                for attachment in woken {
                    attachment.wake();
                }
                Ok::<(), String>(())
            }
            .await;
            if let Err(error) = outcome {
                this.shell.on_error(error);
            }
            this.taking.set(false);
        }));
    }

    async fn persist_clicks(&self, namespace: Namespace) -> Result<(), String> {
        let prefix = self.prefix();
        let ids: Vec<String> = self
            .hub
            .clicked
            .borrow()
            .get(&namespace)
            .cloned()
            .unwrap_or_default();
        for id in ids {
            if !self.ours(&id) {
                continue;
            }
            self.forget_click(namespace, &id);
            if let Err(error) = self.source.open(id[prefix.len()..].to_owned()).await {
                let mut clicked = self.hub.clicked.borrow_mut();
                let pending = clicked.entry(namespace).or_default();
                if !pending.contains(&id) {
                    pending.push(id);
                }
                return Err(error);
            }
        }
        Ok(())
    }

    fn forget_click(&self, namespace: Namespace, id: &str) {
        if let Some(pending) = self.hub.clicked.borrow_mut().get_mut(&namespace) {
            pending.retain(|pending| pending != id);
        }
    }

    async fn pump(self: Rc<Self>) {
        if self.disposed.get() {
            return;
        }
        self.changed.set(true);
        if self.pumping.replace(true) {
            return;
        }
        if let Err(error) = self.pump_changes().await {
            self.shell.on_error(error);
        }
        self.pumping.set(false);
    }

    async fn pump_changes(&self) -> Result<(), String> {
        let prefix = self.prefix();
        while self.changed.get() && !self.disposed.get() {
            self.changed.set(false);
            let Some(namespace) = self.source.namespace() else {
                continue;
            };
            self.persist_clicks(namespace).await?;
            let opens =
                self.ids(|intent| intent.opened_at.is_some() && intent.open_consumed_at.is_none());
            if !opens.is_empty() && !self.disposed.get() {
                for intent in self.source.consume_open(opens).await? {
                    self.forget_intent(&intent.id);
                    self.shell.open(view_intent(intent), self.env()).await?;
                }
            }
            let pending =
                self.ids(|intent| intent.acknowledged_at.is_none() && intent.opened_at.is_none());
            if !pending.is_empty() && !self.disposed.get() {
                let claimed = self.source.claim(pending).await?;
                for intent in &claimed {
                    self.forget_intent(&intent.id);
                }
                if !claimed.is_empty() && !self.disposed.get() {
                    let batch = claimed
                        .into_iter()
                        .map(|intent| Claimed {
                            identifier: format!(
                                "backend-notification:{}:{prefix}{}",
                                namespace.as_str(),
                                intent.id
                            ),
                            intent: view_intent(intent),
                        })
                        .collect();
                    self.shell.show(batch, self.env()).await?;
                }
            }
        }
        Ok(())
    }

    fn ids(&self, keep: impl Fn(&Notification) -> bool) -> Vec<String> {
        self.intents
            .borrow()
            .iter()
            .filter(|intent| keep(intent))
            .map(|intent| intent.id.clone())
            .collect()
    }

    fn forget_intent(&self, id: &str) {
        self.intents.borrow_mut().retain(|intent| intent.id != id);
    }
}
