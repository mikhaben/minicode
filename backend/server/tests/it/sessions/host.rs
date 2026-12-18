use super::*;

pub struct Host {
    pub fixture: Fixture,
    pub harness: ScriptedHarness,
    pub module: Arc<SessionsModule>,
    pub organization: Organization,
    pub(super) socket: PathBuf,
    shutdown: CancellationToken,
    _workers: ModuleWorkers,
}

impl Host {
    pub async fn start() -> Host {
        Host::with(ScriptedHarness::new(Vec::new())).await
    }

    pub async fn with(harness: ScriptedHarness) -> Host {
        Host::wired(harness, Wiring::default()).await
    }

    pub async fn wired(harness: ScriptedHarness, wiring: Wiring) -> Host {
        Host::on(Fixture::new().await, harness, wiring).await
    }

    pub async fn on(fixture: Fixture, harness: ScriptedHarness, wiring: Wiring) -> Host {
        Host::on_clock(fixture, harness, wiring, Clock::system()).await
    }

    pub async fn on_clock(
        fixture: Fixture,
        harness: ScriptedHarness,
        wiring: Wiring,
        clock: Clock,
    ) -> Host {
        let started = start_module(&fixture, &harness, clock, wiring).await;
        let transport = Transport::new(TransportConfig {
            tcp_connections: 128,
            devices: None,
            registry: Arc::new(started.registry),
            clients: started.clients,
            namespace: Namespace::Dev,
            environment_id: "env-local".to_owned(),
            boot_id: "boot-1".to_owned(),
            build: "test-build".to_owned(),
            version: None,
            stamp: None,
            clock: Clock::system(),
            gateway: None,
            grants: None,
        });
        let socket = fixture.sandbox.root().join("host.sock");
        let unix = bind_socket(&socket).unwrap();
        let tcp = bind_loopback(0).await.unwrap();
        let shutdown = CancellationToken::new();
        let stop = shutdown.clone();
        tokio::spawn(async move { transport.serve(unix, tcp, stop).await });
        Host {
            fixture,
            harness,
            module: started.module,
            organization: started.organization,
            socket,
            shutdown,
            _workers: started.workers,
        }
    }

    pub fn events(&self) -> broadcast::Receiver<SessionEvent> {
        self.module.api().events()
    }

    pub async fn client(&self, id: &str, check: &SchemaCheck) -> Client {
        self.client_of(id, check, AppId::MINICODE).await
    }

    pub async fn client_of(&self, id: &str, check: &SchemaCheck, app: AppId) -> Client {
        Client::connect(
            Endpoint::Socket(self.socket.clone()),
            ClientOptions {
                id: id.to_owned(),
                kind: ClientKind::Desktop,
                name: format!("sessions test {id}"),
                app: Some(app),
                device: None,
                version: None,
                stamp: None,
                grant: None,
                features: Vec::new(),
                observer: Some(check.observer()),
            },
        )
        .await
        .unwrap()
    }

    pub async fn publish(
        &self,
        value: &HostSession,
        previous: Option<&HostSession>,
        changed: ChangedBlocks,
    ) {
        self.fixture
            .save(value, previous, changed, SaveEvent::Changed)
            .await;
        self.module.publish_saved(value);
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}
