use super::*;

pub(super) struct Worker {
    pub(super) inner: Arc<Inner>,
    pub(super) timer: Option<Interval>,
    pub(super) pulling: Option<BoxFuture<'static, ()>>,
    pub(super) again: bool,
}

impl Worker {
    pub(super) fn new(inner: Arc<Inner>) -> Worker {
        Worker {
            inner,
            timer: None,
            pulling: None,
            again: false,
        }
    }

    pub(super) async fn run(mut self) {
        let Some(ctx) = self.inner.context.get().cloned() else {
            return;
        };
        let mut settings = self.inner.deps.settings.changes();
        let mut settings_open = true;
        let mut desktops = ctx.desktops.subscribe();
        desktops.borrow_and_update();
        let mut desktops_open = true;
        let mut activity = self.inner.deps.work_items.self_activity().changes();
        activity.borrow_and_update();
        let mut activity_open = true;
        let mut listing = self.inner.deps.organization.listing_changes();
        listing.borrow_and_update();
        let mut listing_open = true;
        loop {
            let requests = std::mem::take(&mut *lock(&self.inner.requests));
            if requests.start {
                self.reconcile();
            }
            if let Some(force) = requests.pull {
                self.pull(force);
            }
            let stop = self.inner.stop.clone();
            let wake = Arc::clone(&self.inner);
            tokio::select! {
                biased;
                () = stop.cancelled() => break,
                () = wake.wake.notified() => {}
                received = settings.recv(), if settings_open => match received {
                    Ok(key) if key.as_str() == "inbox.scope" => {
                        self.inner.deps.work_items.paced().release(None);
                        self.pull(false);
                    }
                    Ok(key) if key.as_str().starts_with("inbox.") => {
                        self.inner.deps.work_items.paced().release(None);
                        self.inner.deps.work_items.clear_cache();
                        self.pull(true);
                    }
                    Ok(_) => self.inner.deps.work_items.paced().release(None),
                    Err(RecvError::Lagged(_)) => {
                        self.inner.deps.work_items.paced().release(None);
                        self.inner.deps.work_items.clear_cache();
                        self.pull(true);
                    }
                    Err(RecvError::Closed) => settings_open = false,
                },
                changed = desktops.changed(), if desktops_open => match changed {
                    Ok(()) => self.reconcile(),
                    Err(_) => desktops_open = false,
                },
                changed = listing.changed(), if listing_open => match changed {
                    Ok(()) => {
                        self.inner.deps.work_items.paced().release(None);
                        self.pull(false);
                    }
                    Err(_) => listing_open = false,
                },
                changed = activity.changed(), if activity_open => match changed {
                    Ok(()) => self.pull(true),
                    Err(_) => activity_open = false,
                },
                () = tick(&mut self.timer) => {
                    if self.inner.allowed() {
                        self.pull(true);
                    } else {
                        self.timer = None;
                        self.inner.epoch.fetch_add(1, Ordering::SeqCst);
                    }
                }
                () = finished(&mut self.pulling) => {
                    self.pulling = None;
                    if std::mem::take(&mut self.again) && self.inner.allowed() {
                        self.pull(true);
                    }
                }
            }
        }
        if let Some(pulling) = self.pulling.take() {
            pulling.await;
        }
    }

    pub(super) fn reconcile(&mut self) {
        if !self.inner.allowed() {
            self.timer = None;
            self.inner.epoch.fetch_add(1, Ordering::SeqCst);
            return;
        }
        if self.timer.is_some() {
            return;
        }
        self.pull(self.pulling.is_some());
        let mut timer = tokio::time::interval_at(Instant::now() + POLL, POLL);
        timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
        self.timer = Some(timer);
    }

    pub(super) fn pull(&mut self, force: bool) {
        if !self.inner.allowed() {
            return;
        }
        if self.pulling.is_some() {
            self.again |= force;
            return;
        }
        let epoch = self.inner.epoch.load(Ordering::SeqCst);
        let inner = Arc::clone(&self.inner);
        self.pulling = Some(
            async move {
                if let Err(error) = inner.refresh(force, epoch).await {
                    tracing::warn!(
                        error_kind = %error.cause(),
                        event = "inbox.poll",
                        subsystem = "inbox",
                        outcome = "error",
                        "the inbox poll failed: {error}"
                    );
                }
            }
            .boxed(),
        );
    }
}
