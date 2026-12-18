use std::sync::{Arc, Mutex};
use std::time::Duration;

use minicode_runtime::TopicItem;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;

use crate::StatsSource;

const SAMPLE_INTERVAL: Duration = Duration::from_secs(2);

struct Sampler {
    tx: watch::Sender<TopicItem>,
    task: Option<JoinHandle<()>>,
}

pub(crate) struct SamplerState {
    source: Arc<dyn StatsSource>,
    slot: Mutex<Option<Sampler>>,
}

impl SamplerState {
    pub(crate) fn new(source: Arc<dyn StatsSource>) -> Arc<Self> {
        Arc::new(Self {
            source,
            slot: Mutex::new(None),
        })
    }

    pub(crate) fn subscribe(self: &Arc<Self>) -> watch::Receiver<TopicItem> {
        let mut slot = self.slot.lock().expect("sampler lock poisoned");
        if let Some(sampler) = slot.as_ref() {
            return sampler.tx.subscribe();
        }
        let (tx, rx) = watch::channel(TopicItem {
            data: serde_json::Value::Null.into(),
            cursor: "0".to_owned(),
        });
        let task = tokio::spawn(run_sampler(self.clone(), tx.clone()));
        *slot = Some(Sampler {
            tx,
            task: Some(task),
        });
        rx
    }

    fn stop_if_unwatched(&self, tx: &watch::Sender<TopicItem>) -> bool {
        let mut slot = self.slot.lock().expect("sampler lock poisoned");
        if tx.receiver_count() == 0
            && slot
                .as_ref()
                .is_some_and(|sampler| sampler.tx.same_channel(tx))
        {
            *slot = None;
            return true;
        }
        false
    }

    pub(crate) async fn stop(&self) {
        let sampler = self.slot.lock().expect("sampler lock poisoned").take();
        if let Some(sampler) = sampler
            && let Some(task) = sampler.task
        {
            task.abort();
            let _ = task.await;
        }
    }
}

async fn run_sampler(state: Arc<SamplerState>, tx: watch::Sender<TopicItem>) {
    state.source.warm_up().await;
    tokio::time::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL).await;
    let mut tick = tokio::time::interval(SAMPLE_INTERVAL);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut version = 0u64;
    loop {
        tick.tick().await;
        if state.stop_if_unwatched(&tx) {
            return;
        }
        let sample = state.source.sample().await;
        version += 1;
        tx.send_replace(TopicItem {
            data: serde_json::to_value(Some(sample))
                .expect("machine stats are plain data and always serialize")
                .into(),
            cursor: version.to_string(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::FutureExt;
    use futures::future::BoxFuture;
    use minicode_protocol::monitor::{CpuStats, DiskStats, MachineStats, MemoryStats};
    use tokio::sync::mpsc;
    use tokio::time::{Instant, advance};

    const EXPECTED_INTERVAL: Duration = Duration::from_secs(2);

    struct ScriptedSource {
        starts: Mutex<Vec<Instant>>,
        started: mpsc::UnboundedSender<Instant>,
        warmed: mpsc::UnboundedSender<()>,
        delay: Duration,
    }

    impl StatsSource for ScriptedSource {
        fn warm_up(&self) -> BoxFuture<'_, ()> {
            async {
                self.warmed.send(()).unwrap();
            }
            .boxed()
        }
        fn sample(&self) -> BoxFuture<'_, MachineStats> {
            async {
                let now = Instant::now();
                let count = {
                    let mut starts = self.starts.lock().unwrap();
                    starts.push(now);
                    starts.len()
                };
                self.started.send(now).unwrap();
                if !self.delay.is_zero() {
                    tokio::time::sleep(self.delay).await;
                }
                MachineStats {
                    cpu: CpuStats {
                        model: "Scripted".into(),
                        cores: 8,
                        usage_percent: count as u8,
                    },
                    memory: MemoryStats {
                        used_bytes: 10,
                        total_bytes: 20,
                    },
                    disk: Some(DiskStats {
                        used_bytes: 30,
                        total_bytes: 40,
                    }),
                    gpus: vec![],
                }
            }
            .boxed()
        }
    }

    struct Fixture {
        state: Arc<SamplerState>,
        source: Arc<ScriptedSource>,
        started: mpsc::UnboundedReceiver<Instant>,
        warmed: mpsc::UnboundedReceiver<()>,
    }
    impl Fixture {
        fn new(delay: Duration) -> Self {
            let (started_tx, started) = mpsc::unbounded_channel();
            let (warmed_tx, warmed) = mpsc::unbounded_channel();
            let source = Arc::new(ScriptedSource {
                starts: Mutex::new(vec![]),
                started: started_tx,
                warmed: warmed_tx,
                delay,
            });
            Self {
                state: SamplerState::new(source.clone()),
                source,
                started,
                warmed,
            }
        }
        fn count(&self) -> usize {
            self.source.starts.lock().unwrap().len()
        }
        async fn first(&mut self) -> watch::Receiver<TopicItem> {
            let mut rx = self.state.subscribe();
            assert!(rx.borrow_and_update().data.to_value().is_null());
            self.warmed.recv().await.unwrap();
            advance(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL).await;
            self.started.recv().await.unwrap();
            rx.changed().await.unwrap();
            assert_eq!(rx.borrow_and_update().cursor, "1");
            rx
        }
        async fn stopped(&self) {
            let task = self
                .state
                .slot
                .lock()
                .unwrap()
                .as_mut()
                .unwrap()
                .task
                .take()
                .unwrap();
            advance(EXPECTED_INTERVAL).await;
            tokio::time::timeout(EXPECTED_INTERVAL * 2, task)
                .await
                .unwrap()
                .unwrap();
            assert!(self.state.slot.lock().unwrap().is_none());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn starts_on_first_subscriber_and_stops_after_last() {
        let mut f = Fixture::new(Duration::ZERO);
        advance(EXPECTED_INTERVAL).await;
        assert_eq!(f.count(), 0);
        let mut rx = f.first().await;
        assert_eq!(f.count(), 1);
        advance(EXPECTED_INTERVAL).await;
        f.started.recv().await.unwrap();
        rx.changed().await.unwrap();
        assert_eq!(f.count(), 2);
        let starts = f.source.starts.lock().unwrap().clone();
        assert_eq!(starts[1].duration_since(starts[0]), EXPECTED_INTERVAL);
        drop(rx);
        f.stopped().await;
        advance(EXPECTED_INTERVAL).await;
        assert_eq!(f.count(), 2);
        f.state.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn resubscribe_after_stop_starts_fresh() {
        let mut f = Fixture::new(Duration::ZERO);
        drop(f.first().await);
        f.stopped().await;
        let rx = f.first().await;
        assert_eq!(f.count(), 2);
        drop(rx);
        f.state.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn reopen_before_stop_tick_keeps_running() {
        let mut f = Fixture::new(Duration::ZERO);
        let rx = f.first().await;
        let cached = rx.borrow().clone();
        drop(rx);
        let mut reopened = f.state.subscribe();
        assert_eq!(*reopened.borrow_and_update(), cached);
        advance(EXPECTED_INTERVAL).await;
        f.started.recv().await.unwrap();
        reopened.changed().await.unwrap();
        assert_eq!(reopened.borrow().cursor, "2");
        assert_eq!(f.count(), 2);
        assert!(f.warmed.try_recv().is_err());
        f.state.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn slow_sample_keeps_cadence() {
        let mut f = Fixture::new(Duration::from_secs(1));
        let mut rx = f.state.subscribe();
        f.warmed.recv().await.unwrap();
        advance(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL).await;
        let first = f.started.recv().await.unwrap();
        advance(Duration::from_secs(1)).await;
        rx.changed().await.unwrap();
        advance(Duration::from_secs(1)).await;
        let second = f.started.recv().await.unwrap();
        assert_eq!(second.duration_since(first), EXPECTED_INTERVAL);
        f.state.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn two_subscribers_share_one_sampler() {
        let mut f = Fixture::new(Duration::ZERO);
        let mut first = f.state.subscribe();
        let mut second = f.state.subscribe();
        f.warmed.recv().await.unwrap();
        advance(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL).await;
        f.started.recv().await.unwrap();
        first.changed().await.unwrap();
        second.changed().await.unwrap();
        assert_eq!(*first.borrow_and_update(), *second.borrow_and_update());
        advance(EXPECTED_INTERVAL).await;
        f.started.recv().await.unwrap();
        first.changed().await.unwrap();
        second.changed().await.unwrap();
        assert_eq!(f.count(), 2);
        assert!(f.warmed.try_recv().is_err());
        f.state.stop().await;
    }
}
