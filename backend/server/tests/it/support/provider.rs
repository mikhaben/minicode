use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

type Script = Arc<Mutex<HashMap<String, VecDeque<(u16, String)>>>>;

pub struct FakeProvider {
    addr: SocketAddr,
    answers: Script,
    requests: Arc<Mutex<Vec<(String, String)>>>,
    held: Arc<Mutex<Option<Arc<Semaphore>>>>,
}

impl FakeProvider {
    pub async fn start() -> FakeProvider {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let answers: Script = Arc::default();
        let requests: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
        let held: Arc<Mutex<Option<Arc<Semaphore>>>> = Arc::default();
        let (scripted, seen, holding) = (
            Arc::clone(&answers),
            Arc::clone(&requests),
            Arc::clone(&held),
        );
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let (scripted, seen) = (Arc::clone(&scripted), Arc::clone(&seen));
                let holding = Arc::clone(&holding);
                tokio::spawn(answer(stream, scripted, seen, holding));
            }
        });
        FakeProvider {
            addr,
            answers,
            requests,
            held,
        }
    }

    pub fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn script(&self, path: &str, status: u16, body: Value) {
        self.answers
            .lock()
            .unwrap()
            .entry(path.to_owned())
            .or_default()
            .push_back((status, body.to_string()));
    }

    pub fn hold(&self) {
        *self.held.lock().unwrap() = Some(Arc::new(Semaphore::new(0)));
    }

    pub fn release(&self) {
        if let Some(gate) = self.held.lock().unwrap().take() {
            gate.close();
        }
    }

    pub fn bodies(&self, path: &str) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(seen, _)| seen == path)
            .map(|(_, body)| body.clone())
            .collect()
    }
}

async fn answer(
    mut stream: TcpStream,
    scripted: Script,
    seen: Arc<Mutex<Vec<(String, String)>>>,
    holding: Arc<Mutex<Option<Arc<Semaphore>>>>,
) {
    let mut bytes = Vec::new();
    let mut buffer = [0; 8192];
    let (head_end, length) = loop {
        let read = stream.read(&mut buffer).await.unwrap_or(0);
        if read == 0 {
            return;
        }
        bytes.extend_from_slice(&buffer[..read]);
        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&bytes[..end]).to_lowercase();
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            break (end + 4, length);
        }
    };
    while bytes.len() < head_end + length {
        let read = stream.read(&mut buffer).await.unwrap_or(0);
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..read]);
    }
    let head = String::from_utf8_lossy(&bytes[..head_end]).into_owned();
    let target = head.split(' ').nth(1).unwrap_or_default();
    let path = target.split('?').next().unwrap_or_default().to_owned();
    let body = String::from_utf8_lossy(&bytes[head_end..]).into_owned();
    seen.lock().unwrap().push((path.clone(), body));
    let gate = holding.lock().unwrap().clone();
    if let Some(gate) = gate {
        let _ = gate.acquire().await;
    }
    let (status, body) = scripted
        .lock()
        .unwrap()
        .get_mut(&path)
        .and_then(VecDeque::pop_front)
        .unwrap_or((404, json!({ "error": "not scripted" }).to_string()));
    let response = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
}
