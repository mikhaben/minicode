use minicode_kernel::LogCause;
use std::sync::Arc;

use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::clients::Clients;
use super::context::{ClientInfo, ModuleContext};
use super::registry::Job;
use super::{ModuleId, Running};
use minicode_kernel::error::BackendError;
use minicode_protocol::Namespace;

#[derive(Debug, Clone)]
pub struct DesktopPresence {
    count: watch::Receiver<usize>,
}

impl DesktopPresence {
    pub fn watch(clients: &Clients) -> DesktopPresence {
        let mut membership = clients.membership();
        let clients = clients.clone();
        let desktops = move || {
            clients
                .attached(None)
                .iter()
                .filter(|client| client.kind.is_interactive())
                .count()
        };
        let (count_tx, count) = watch::channel(desktops());
        tokio::spawn(async move {
            loop {
                let closed = tokio::select! {
                    () = count_tx.closed() => true,
                    changed = membership.changed() => changed.is_err(),
                };
                if closed {
                    return;
                }
                let now = desktops();
                count_tx.send_if_modified(|count| std::mem::replace(count, now) != now);
            }
        });
        DesktopPresence { count }
    }

    pub fn subscribe(&self) -> watch::Receiver<usize> {
        self.count.clone()
    }
}

pub struct ModuleWorkers {
    modules: Vec<Arc<dyn Running>>,
    jobs: Vec<RunningJob>,
    reruns: Option<(CancellationToken, JoinHandle<()>)>,
}

struct RunningJob {
    module: ModuleId,
    name: &'static str,
    stop: CancellationToken,
    task: JoinHandle<()>,
}

pub async fn start_modules(
    modules: Vec<Arc<dyn Running>>,
    mut jobs: Vec<Job>,
    ctx: ModuleContext,
    attached: broadcast::Receiver<ClientInfo>,
) -> Result<ModuleWorkers, BackendError> {
    let mut workers = ModuleWorkers {
        modules,
        jobs: Vec::new(),
        reruns: None,
    };
    for index in 0..workers.modules.len() {
        let module = Arc::clone(&workers.modules[index]);
        let id = module.id();
        if let Err(error) = module.start(ctx.clone()).await {
            workers.stop().await;
            return Err(error);
        }
        for job in jobs.extract_if(.., |job| job.module == id) {
            let stop = CancellationToken::new();
            workers.jobs.push(RunningJob {
                module: job.module,
                name: job.name,
                task: tokio::spawn((job.run)(ctx.clone(), stop.clone())),
                stop,
            });
        }
    }
    if ctx.namespace == Namespace::Dev {
        let closed = CancellationToken::new();
        let task = tokio::spawn(rerun_on_desktop_attach(
            workers.modules.clone(),
            ctx,
            attached,
            closed.clone(),
        ));
        workers.reruns = Some((closed, task));
    }
    Ok(workers)
}

impl ModuleWorkers {
    pub async fn stop(mut self) {
        if let Some((closed, task)) = self.reruns {
            closed.cancel();
            let _ = task.await;
        }
        for module in self.modules.iter().rev() {
            let id = module.id();
            let jobs: Vec<RunningJob> = self.jobs.extract_if(.., |job| job.module == id).collect();
            for job in &jobs {
                job.stop.cancel();
            }
            module.stop().await;
            for job in jobs {
                if let Err(error) = job.task.await
                    && error.is_panic()
                {
                    tracing::error!(
                        event = "modules.job",
                        subsystem = "module",
                        outcome = "panic",
                        module = job.module,
                        job = job.name,
                        "a module's job panicked"
                    );
                }
            }
        }
    }
}

async fn start_all(modules: &[Arc<dyn Running>], ctx: &ModuleContext) -> Result<(), BackendError> {
    for module in modules {
        Arc::clone(module).start(ctx.clone()).await?;
    }
    Ok(())
}

async fn rerun_on_desktop_attach(
    modules: Vec<Arc<dyn Running>>,
    ctx: ModuleContext,
    mut attached: broadcast::Receiver<ClientInfo>,
    closed: CancellationToken,
) {
    loop {
        let rerun = tokio::select! {
            biased;
            () = closed.cancelled() => return,
            received = attached.recv() => match received {
                Ok(client) => client.kind.is_interactive(),
                Err(RecvError::Lagged(_)) => true,
                Err(RecvError::Closed) => return,
            },
        };
        if rerun && let Err(error) = start_all(&modules, &ctx).await {
            tracing::error!(
                event = "modules.restart",
                subsystem = "module",
                outcome = "error",
                error_kind = %error.cause(),
                "a module failed to start again for a desktop: {}",
                error.message
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Mutex;
    use std::time::Duration;

    use futures::FutureExt;
    use futures::future::BoxFuture;

    use super::*;
    use crate::backend::SCHEMA;
    use crate::backend::blobs::Blobs;
    use crate::{ClientRequests, Registry, Via, WorkFence};
    use minicode_kernel::{ClientId, Clock};
    use minicode_platform::store::Store;
    use minicode_protocol::{AppId, ClientKind};

    async fn context(dir: &Path, namespace: Namespace, clients: &Clients) -> ModuleContext {
        let store = Store::open(
            &dir.join("host.db"),
            &[minicode_platform::store::ModuleSchema {
                id: "backend",
                schema: SCHEMA,
                migrations: &[],
            }],
        )
        .unwrap();
        ModuleContext {
            fence: WorkFence::open(store.clone()).await.unwrap(),
            blobs: Blobs::new(store.clone(), dir, Clock::system()),
            store,
            desktops: DesktopPresence::watch(clients),
            requests: ClientRequests::new(clients.clone(), Clock::system()),
            clock: Clock::system(),
            data_dir: dir.to_owned(),
            namespace,
        }
    }

    fn client(id: &str, kind: ClientKind) -> ClientInfo {
        ClientInfo {
            id: ClientId(id.to_owned()),
            kind,
            name: id.to_owned(),
            app: kind.states_app().then_some(AppId::MINICODE),
            features: Vec::new(),
            connected_at: 1,
            focused_at: None,
            window: None,
            via: Via::Socket,
            device: None,
        }
    }

    struct Counting {
        id: &'static str,
        log: Arc<Mutex<Vec<String>>>,
    }

    impl Running for Counting {
        fn id(&self) -> ModuleId {
            self.id
        }

        fn bind(self: Arc<Self>, _registry: &mut Registry) {}

        fn start(
            self: Arc<Self>,
            _ctx: ModuleContext,
        ) -> BoxFuture<'static, Result<(), BackendError>> {
            async move {
                self.log.lock().unwrap().push(format!("begin {}", self.id));
                tokio::task::yield_now().await;
                self.log.lock().unwrap().push(format!("end {}", self.id));
                Ok(())
            }
            .boxed()
        }

        fn stop(&self) -> BoxFuture<'_, ()> {
            async move { self.log.lock().unwrap().push(format!("stop {}", self.id)) }.boxed()
        }
    }

    fn counting(log: &Arc<Mutex<Vec<String>>>) -> Vec<Arc<dyn Running>> {
        ["a", "b"]
            .into_iter()
            .map(|id| {
                Arc::new(Counting {
                    id,
                    log: Arc::clone(log),
                }) as Arc<dyn Running>
            })
            .collect()
    }

    fn runs(times: usize) -> Vec<String> {
        let one = ["begin a", "end a", "begin b", "end b"];
        one.iter()
            .cycle()
            .take(one.len() * times)
            .map(|step| (*step).to_owned())
            .collect()
    }

    #[tokio::test]
    async fn every_start_runs_again_in_order_for_each_desktop_that_attaches() {
        let dir = tempfile::tempdir().unwrap();
        let clients = Clients::new();
        let ctx = context(dir.path(), Namespace::Dev, &clients).await;
        let log = Arc::new(Mutex::new(Vec::new()));
        let (sender, attached) = broadcast::channel(2);
        for kind in [
            ClientKind::Cli,
            ClientKind::Desktop,
            ClientKind::Unknown,
            ClientKind::Desktop,
        ] {
            sender.send(client("c", kind)).unwrap();
        }
        drop(sender);
        rerun_on_desktop_attach(
            counting(&log),
            ctx.clone(),
            attached,
            CancellationToken::new(),
        )
        .await;
        assert_eq!(*log.lock().unwrap(), runs(2));

        log.lock().unwrap().clear();
        let (sender, attached) = broadcast::channel(16);
        for kind in [ClientKind::Cli, ClientKind::Desktop, ClientKind::Bridge] {
            sender.send(client("c", kind)).unwrap();
        }
        drop(sender);
        rerun_on_desktop_attach(counting(&log), ctx, attached, CancellationToken::new()).await;
        assert_eq!(*log.lock().unwrap(), runs(1));
    }

    #[tokio::test]
    async fn workers_start_in_order_and_stop_in_reverse() {
        let dir = tempfile::tempdir().unwrap();
        let clients = Clients::new();
        let ctx = context(dir.path(), Namespace::Prod, &clients).await;
        let log = Arc::new(Mutex::new(Vec::new()));
        let workers = start_modules(counting(&log), Vec::new(), ctx, clients.on_attach())
            .await
            .unwrap();
        workers.stop().await;
        let mut expected = runs(1);
        expected.extend(["stop b".to_owned(), "stop a".to_owned()]);
        assert_eq!(*log.lock().unwrap(), expected);
    }

    #[tokio::test]
    async fn presence_counts_attached_desktops() {
        let clients = Clients::new();
        let presence = DesktopPresence::watch(&clients);
        let mut count = presence.subscribe();

        let d1 = clients
            .add(client("d1", ClientKind::Desktop))
            .unwrap()
            .incarnation;
        clients.notify_added(&client("d1", ClientKind::Desktop));
        wait_for(&mut count, 1).await;
        clients.add(client("cli", ClientKind::Cli)).unwrap();
        clients.add(client("d2", ClientKind::Desktop)).unwrap();
        clients.notify_added(&client("d2", ClientKind::Desktop));
        wait_for(&mut count, 2).await;
        assert_eq!(*count.borrow(), 2);

        let gone = ClientId("d1".to_owned());
        clients.remove(&gone, d1).unwrap();
        wait_for(&mut count, 1).await;
        assert_eq!(*count.borrow(), 1);
    }

    async fn wait_for(count: &mut watch::Receiver<usize>, value: usize) {
        tokio::time::timeout(Duration::from_secs(10), count.wait_for(|now| *now == value))
            .await
            .unwrap_or_else(|_| panic!("the desktop count never reached {value}"))
            .unwrap();
    }
}
