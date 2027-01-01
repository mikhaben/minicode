use std::io::{self, Read};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rcgen::{
    CertificateParams, DnType, ExtendedKeyUsagePurpose, KeyPair, KeyUsagePurpose,
    PKCS_ECDSA_P256_SHA256, date_time_ymd,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_rustls::rustls::{self, ServerConfig};

use minicode_platform::fs::{FsError, open_private_file, write_atomic};

const SUBJECT: &str = "minicode.local";

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

const VALID_FOR: Duration = Duration::from_secs(365 * 24 * 60 * 60);

const IDENTITY_BYTES: u64 = 64 * 1024;

#[derive(Clone)]
pub(super) struct Identity {
    pub tls: Arc<ServerConfig>,
    pub sha256: String,
    expires_at: i64,
}

impl Identity {
    pub(super) fn expired(&self, now: i64) -> bool {
        now >= self.expires_at
    }
}

#[derive(Debug, thiserror::Error)]
pub(super) enum IdentityError {
    #[error(transparent)]
    NotPrivate(#[from] FsError),
    #[error("cannot read or write the saved identity: {0}")]
    Io(#[from] io::Error),
    #[error("cannot create a certificate: {0}")]
    Create(#[from] rcgen::Error),
    #[error("the saved identity doesn't decode: {0}")]
    Decode(String),
    #[error("the certificate and its key are unusable: {0}")]
    Tls(#[from] rustls::Error),
}

impl IdentityError {
    pub(super) fn kind(&self) -> &'static str {
        match self {
            IdentityError::NotPrivate(_) => "identity_not_private",
            IdentityError::Io(_) => "identity_io",
            IdentityError::Create(_) => "identity_create",
            IdentityError::Decode(_) => "identity_decode",
            IdentityError::Tls(_) => "identity_tls",
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    certificate: String,
    private_key: String,
    expires_at: i64,
}

pub(super) fn load_or_create(path: &Path, now: i64) -> Result<Identity, IdentityError> {
    match load(path) {
        Ok(Some(identity)) if !identity.expired(now) => return Ok(identity),
        Ok(_) => {}
        Err(error @ (IdentityError::Decode(_) | IdentityError::Tls(_))) => {
            tracing::warn!(
                event = "lan.identity_replaced",
                outcome = "error",
                error_kind = error.kind()
            );
        }
        Err(error) => return Err(error),
    }
    let saved = create(now)?;
    let identity = usable(&saved)?;
    let json = serde_json::to_vec(&saved).map_err(io::Error::from)?;
    write_atomic(path, &json)?;
    Ok(identity)
}

fn load(path: &Path) -> Result<Option<Identity>, IdentityError> {
    let Some(file) = open_private_file(path)? else {
        return Ok(None);
    };
    let mut json = Vec::new();
    file.take(IDENTITY_BYTES).read_to_end(&mut json)?;
    let saved: Saved =
        serde_json::from_slice(&json).map_err(|error| IdentityError::Decode(error.to_string()))?;
    usable(&saved).map(Some)
}

fn create(now: i64) -> Result<Saved, IdentityError> {
    let now = Duration::from_millis(u64::try_from(now).unwrap_or_default());
    let starts = now.saturating_sub(DAY);
    let ends = starts + VALID_FOR;
    let epoch = date_time_ymd(1970, 1, 1);
    let mut params = CertificateParams::new(vec![SUBJECT.to_owned()])?;
    params.not_before = epoch + starts;
    params.not_after = epoch + ends;
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    params
        .distinguished_name
        .push(DnType::CommonName, SUBJECT.to_owned());
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
    let certificate = params.self_signed(&key)?;
    Ok(Saved {
        certificate: STANDARD.encode(certificate.der()),
        private_key: STANDARD.encode(key.serialize_der()),
        expires_at: i64::try_from(ends.as_millis()).unwrap_or(i64::MAX),
    })
}

fn usable(saved: &Saved) -> Result<Identity, IdentityError> {
    let decode = |text: &str| {
        STANDARD
            .decode(text)
            .map_err(|error| IdentityError::Decode(error.to_string()))
    };
    let certificate = decode(&saved.certificate)?;
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(decode(&saved.private_key)?);
    let sha256 = hex::encode(Sha256::digest(&certificate));
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![certificate.into()], key.into())?;
    tls.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
    tls.send_tls13_tickets = 0;
    Ok(Identity {
        tls: Arc::new(tls),
        sha256,
        expires_at: saved.expires_at,
    })
}
