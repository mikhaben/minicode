use tokio::sync::{broadcast, watch};

const CAPACITY: usize = 1024;

#[derive(Debug, Clone)]
pub struct Events<E> {
    tx: broadcast::Sender<E>,
    tick: watch::Sender<()>,
}

impl<E: Clone + Send + 'static> Events<E> {
    pub fn new() -> Events<E> {
        Events {
            tx: broadcast::channel(CAPACITY).0,
            tick: watch::Sender::new(()),
        }
    }

    pub fn publish(&self, event: E) {
        let _ = self.tx.send(event);
        self.tick.send_replace(());
    }

    pub fn subscribe(&self) -> broadcast::Receiver<E> {
        self.tx.subscribe()
    }

    pub fn ticks(&self) -> watch::Receiver<()> {
        self.tick.subscribe()
    }
}

impl<E: Clone + Send + 'static> Default for Events<E> {
    fn default() -> Events<E> {
        Events::new()
    }
}
