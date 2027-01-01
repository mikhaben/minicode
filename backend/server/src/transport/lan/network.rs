use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;

use async_trait::async_trait;
use serde::Deserialize;
use tokio::net::{TcpListener, TcpStream};

use minicode_platform::lan::LanInterface;

#[async_trait]
pub trait LanNetwork: Send + Sync {
    fn interfaces(&self) -> io::Result<Vec<LanInterface>>;
    fn host_name(&self) -> Option<String>;
    async fn bind(&self, interface: &LanInterface, port: u16) -> io::Result<Box<dyn LanListener>>;
}

#[async_trait]
pub trait LanListener: Send {
    fn port(&self) -> io::Result<u16>;
    async fn accept(&mut self) -> io::Result<(TcpStream, SocketAddr)>;
}

pub struct MachineLan;

#[async_trait]
impl LanNetwork for MachineLan {
    fn interfaces(&self) -> io::Result<Vec<LanInterface>> {
        minicode_platform::lan::interfaces()
    }

    fn host_name(&self) -> Option<String> {
        minicode_platform::local_host_name()
    }

    async fn bind(&self, interface: &LanInterface, port: u16) -> io::Result<Box<dyn LanListener>> {
        let listener = TcpListener::bind((interface.address, port)).await?;
        Ok(Box::new(Bound(listener)))
    }
}

struct Bound(TcpListener);

#[async_trait]
impl LanListener for Bound {
    fn port(&self) -> io::Result<u16> {
        Ok(self.0.local_addr()?.port())
    }

    async fn accept(&mut self) -> io::Result<(TcpStream, SocketAddr)> {
        self.0.accept().await
    }
}

pub const SYNTHETIC_LAN_FILE: &str = "lan.json";

pub struct SyntheticLan {
    file: PathBuf,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Synthetic {
    interfaces: Vec<SyntheticInterface>,
    host_name: Option<String>,
    peer: Option<IpAddr>,
    refuse_bind: bool,
}

#[derive(Deserialize)]
struct SyntheticInterface {
    name: String,
    address: Ipv4Addr,
    prefix: u8,
}

impl SyntheticLan {
    pub fn in_folder(folder: PathBuf) -> SyntheticLan {
        SyntheticLan {
            file: folder.join(SYNTHETIC_LAN_FILE),
        }
    }

    fn read(&self) -> io::Result<Synthetic> {
        match std::fs::read(&self.file) {
            Ok(json) => Ok(serde_json::from_slice(&json)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Synthetic::default()),
            Err(error) => Err(error),
        }
    }
}

#[async_trait]
impl LanNetwork for SyntheticLan {
    fn interfaces(&self) -> io::Result<Vec<LanInterface>> {
        let interfaces = self.read()?.interfaces.into_iter();
        Ok(interfaces
            .map(|interface| LanInterface {
                name: interface.name,
                address: interface.address,
                prefix: interface.prefix,
            })
            .collect())
    }

    fn host_name(&self) -> Option<String> {
        self.read().ok()?.host_name
    }

    async fn bind(
        &self,
        _interface: &LanInterface,
        _port: u16,
    ) -> io::Result<Box<dyn LanListener>> {
        let synthetic = self.read()?;
        if synthetic.refuse_bind {
            return Err(io::ErrorKind::AddrInUse.into());
        }
        Ok(Box::new(SyntheticListener {
            listener: TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?,
            peer: synthetic.peer,
        }))
    }
}

struct SyntheticListener {
    listener: TcpListener,
    peer: Option<IpAddr>,
}

#[async_trait]
impl LanListener for SyntheticListener {
    fn port(&self) -> io::Result<u16> {
        Ok(self.listener.local_addr()?.port())
    }

    async fn accept(&mut self) -> io::Result<(TcpStream, SocketAddr)> {
        let (stream, mut address) = self.listener.accept().await?;
        if let Some(peer) = self.peer {
            address.set_ip(peer);
        }
        Ok((stream, address))
    }
}
