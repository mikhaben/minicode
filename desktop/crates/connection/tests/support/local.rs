use std::path::Path;
use std::process::Output;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use minicode_connection::fake_service::FakeService;
use minicode_desktop_service::service::HelperIdentity;
use minicode_desktop_service::{HostConfig, HostError, ServiceTools};

pub struct Hold {
    release: mpsc::Receiver<()>,
}

impl Hold {
    pub fn new() -> (Self, mpsc::Sender<()>) {
        let (release, receiver) = mpsc::channel();
        (Self { release: receiver }, release)
    }

    fn wait(self) {
        self.release
            .recv_timeout(Duration::from_secs(15))
            .expect("release the fake service call");
    }
}

pub struct Tools {
    pub fake: FakeService,
    pub fault: AtomicBool,
    pub reads: AtomicUsize,
    pub identities: AtomicUsize,
    pub action: Mutex<Option<Hold>>,
    pub status: Mutex<Option<Hold>>,
    pub held: AtomicBool,
    pub unreadable: AtomicBool,
    pub url: String,
    pub ticket: String,
}

impl Tools {
    pub fn new(fake: FakeService, url: String, ticket: String) -> Arc<Self> {
        Arc::new(Self {
            fake,
            fault: AtomicBool::new(false),
            reads: AtomicUsize::new(0),
            identities: AtomicUsize::new(0),
            action: Mutex::new(None),
            status: Mutex::new(None),
            held: AtomicBool::new(false),
            unreadable: AtomicBool::new(false),
            url,
            ticket,
        })
    }

    fn hold(&self, slot: &Mutex<Option<Hold>>) {
        let hold = slot.lock().expect("hold slot").take();
        if let Some(hold) = hold {
            self.held.store(true, Ordering::SeqCst);
            hold.wait();
        }
    }
}

fn failed(stdout: &[u8]) -> Vec<u8> {
    let mut status: serde_json::Value = serde_json::from_slice(stdout).expect("a status object");
    let fields = status.as_object_mut().expect("an object");
    fields.insert("state".into(), "failed".into());
    fields.remove("runningBuild");
    fields.remove("runningWork");
    fields.remove("pid");
    fields.remove("phase");
    fields.insert(
        "fault".into(),
        serde_json::json!({ "reason": "synthetic", "message": "synthetic fault" }),
    );
    status.to_string().into_bytes()
}

impl ServiceTools for Tools {
    fn process(&self, config: &HostConfig, args: &[&str]) -> Result<Output, HostError> {
        let mutating = args.first() == Some(&"service")
            && matches!(
                args.get(1),
                Some(&("install" | "start" | "stop" | "restart"))
            );
        if mutating {
            self.hold(&self.action);
        }
        if args.starts_with(&["service", "status"]) && self.unreadable.load(Ordering::SeqCst) {
            return Err(HostError::new("timeout", "service status timed out"));
        }
        let mut output = self.fake.process(config, args)?;
        if args.starts_with(&["service", "status"]) {
            if self.fault.load(Ordering::SeqCst) {
                output.stdout = failed(&output.stdout);
            }
            self.reads.fetch_add(1, Ordering::SeqCst);
            self.hold(&self.status);
        }
        if args == ["api", "call", "auth.ticket"] && output.status.success() && !self.url.is_empty()
        {
            let port = self
                .url
                .strip_prefix("ws://127.0.0.1:")
                .expect("isolated loopback")
                .split('/')
                .next()
                .expect("a port")
                .parse::<u16>()
                .expect("a port number");
            std::fs::write(
                config.data_dir.join("server/endpoint.json"),
                serde_json::json!({
                    "port": port, "namespace": config.namespace.as_str(), "build": "newer-build"
                })
                .to_string(),
            )
            .expect("the isolated endpoint");
            output.stdout = serde_json::json!({"ticket": self.ticket, "expiresAt": 1})
                .to_string()
                .into_bytes();
        }
        Ok(output)
    }

    fn helper_identity(&self, path: &Path) -> Result<HelperIdentity, HostError> {
        self.identities.fetch_add(1, Ordering::SeqCst);
        self.fake.helper_identity(path)
    }
}
