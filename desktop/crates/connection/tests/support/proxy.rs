use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

const BUFFER_BYTES: usize = 64 * 1024;

pub struct Proxy {
    pub port: u16,
    upstream: Arc<AtomicU16>,
    holding: Arc<AtomicBool>,
    connections: Arc<Mutex<Vec<JoinHandle<()>>>>,
    accept: JoinHandle<()>,
}

impl Proxy {
    pub async fn start(upstream: u16) -> Proxy {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the proxy");
        let port = listener.local_addr().expect("proxy address").port();
        let upstream = Arc::new(AtomicU16::new(upstream));
        let holding = Arc::new(AtomicBool::new(false));
        let connections: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::new(Mutex::new(Vec::new()));
        let accept = tokio::spawn({
            let (upstream, holding, connections) =
                (upstream.clone(), holding.clone(), connections.clone());
            async move {
                while let Ok((client, _)) = listener.accept().await {
                    client.set_nodelay(true).expect("proxy client TCP_NODELAY");
                    let port = upstream.load(Ordering::SeqCst);
                    let Ok(server) = TcpStream::connect(("127.0.0.1", port)).await else {
                        continue;
                    };
                    server
                        .set_nodelay(true)
                        .expect("proxy upstream TCP_NODELAY");
                    let task = tokio::spawn(pipe(client, server, holding.clone()));
                    connections.lock().await.push(task);
                }
            }
        });
        Proxy {
            port,
            upstream,
            holding,
            connections,
            accept,
        }
    }

    pub fn url(&self) -> String {
        format!("ws://127.0.0.1:{}/ws", self.port)
    }

    pub fn point_at(&self, upstream: u16) {
        self.upstream.store(upstream, Ordering::SeqCst);
    }

    pub fn hold_answers(&self, held: bool) {
        self.holding.store(held, Ordering::SeqCst);
    }

    pub async fn sever(&self) {
        for task in self.connections.lock().await.drain(..) {
            task.abort();
        }
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

async fn pipe(client: TcpStream, server: TcpStream, holding: Arc<AtomicBool>) {
    let (mut client_read, mut client_write) = client.into_split();
    let (mut server_read, mut server_write) = server.into_split();
    let upward = async {
        let mut buffer = vec![0; BUFFER_BYTES];
        while let Ok(read) = client_read.read(&mut buffer).await {
            if read == 0 || server_write.write_all(&buffer[..read]).await.is_err() {
                return;
            }
        }
    };
    let downward = async {
        let mut buffer = vec![0; BUFFER_BYTES];
        while let Ok(read) = server_read.read(&mut buffer).await {
            if read == 0 {
                return;
            }
            if holding.load(Ordering::SeqCst) {
                continue;
            }
            if client_write.write_all(&buffer[..read]).await.is_err() {
                return;
            }
        }
    };
    tokio::select! {
        () = upward => {}
        () = downward => {}
    }
}
