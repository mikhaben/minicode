use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::thread::{self, JoinHandle};

use rusqlite::{Connection, Transaction, TransactionBehavior};
use tokio::sync::{mpsc, oneshot};

use super::StoreError;

const THREAD_NAME: &str = "mc-store-writer";

pub type Job = Box<dyn FnOnce(&mut Connection) + Send>;

pub(crate) enum Msg {
    Job(Job),
    Close(oneshot::Sender<Result<(), StoreError>>),
}

pub(crate) type Done<T> = oneshot::Receiver<thread::Result<Result<T, StoreError>>>;

pub(crate) fn spawn(conn: Connection, queue: mpsc::Receiver<Msg>) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name(THREAD_NAME.to_owned())
        .spawn(move || run(conn, queue))
}

fn run(mut conn: Connection, mut queue: mpsc::Receiver<Msg>) {
    while let Some(msg) = queue.blocking_recv() {
        match msg {
            Msg::Job(job) => job(&mut conn),
            Msg::Close(ack) => {
                drop(queue);
                let result = conn.close().map_err(|(_, err)| StoreError::Sqlite(err));
                let _ = ack.send(result);
                return;
            }
        }
    }
}

pub(crate) fn job<T, F>(f: F) -> (Job, Done<T>)
where
    F: FnOnce(&Transaction<'_>) -> Result<T, StoreError> + Send + 'static,
    T: Send + 'static,
{
    let (done, receiver) = oneshot::channel();
    let job: Job = Box::new(move |conn| {
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| in_transaction(conn, f)));
        let _ = done.send(outcome);
    });
    (job, receiver)
}

fn in_transaction<T, F>(conn: &mut Connection, f: F) -> Result<T, StoreError>
where
    F: FnOnce(&Transaction<'_>) -> Result<T, StoreError>,
{
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let value = f(&tx)?;
    tx.commit()?;
    Ok(value)
}
