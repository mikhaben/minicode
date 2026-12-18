use minicode_protocol::auth::PairingQr;

pub const QR_QUIET_ZONE: u32 = 4;
pub const PAIRING_CODE_LIFETIME_MS: i64 = 300_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModuleRect {
    pub x: u32,
    pub y: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrModules {
    pub side: u32,
    pub dark: Vec<ModuleRect>,
}

pub fn qr_path(qr: &PairingQr) -> Option<QrModules> {
    let size = u32::from(qr.size);
    if size == 0 || qr.modules.len() != (size * size) as usize {
        return None;
    }
    let dark = qr
        .modules
        .bytes()
        .enumerate()
        .filter(|(_, module)| *module == b'1')
        .map(|(index, _)| ModuleRect {
            x: index as u32 % size + QR_QUIET_ZONE,
            y: index as u32 / size + QR_QUIET_ZONE,
        })
        .collect();
    Some(QrModules {
        side: size + 2 * QR_QUIET_ZONE,
        dark,
    })
}

pub fn minted_at(expires_at: i64) -> i64 {
    expires_at - PAIRING_CODE_LIFETIME_MS
}
