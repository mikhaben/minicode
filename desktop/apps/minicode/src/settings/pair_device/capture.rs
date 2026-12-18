use super::*;
use minicode_connection::minicode_protocol::auth::PairingQr;

fn sample_qr() -> PairingQr {
    let size = 29usize;
    let mut cells = vec![None; size * size];
    for (left, top) in [(0, 0), (size - 7, 0), (0, size - 7)] {
        for dx in -1isize..=7 {
            for dy in -1isize..=7 {
                let (x, y) = (left as isize + dx, top as isize + dy);
                if x < 0 || y < 0 || x >= size as isize || y >= size as isize {
                    continue;
                }
                let ring = dx == 0 || dx == 6 || dy == 0 || dy == 6;
                let core = (2..=4).contains(&dx) && (2..=4).contains(&dy);
                cells[y as usize * size + x as usize] =
                    Some((0..=6).contains(&dx) && (0..=6).contains(&dy) && (ring || core));
            }
        }
    }
    for index in 8..size - 8 {
        cells[6 * size + index] = Some(index % 2 == 0);
        cells[index * size + 6] = Some(index % 2 == 0);
    }
    let mut seed = 91u64;
    PairingQr {
        size: size as u16,
        modules: cells
            .into_iter()
            .map(|cell| {
                let dark = cell.unwrap_or_else(|| {
                    seed = seed * 48271 % 2147483647;
                    seed as f64 / 2147483647. < 0.48
                });
                if dark { '1' } else { '0' }
            })
            .collect(),
    }
}

impl PairDevice {
    pub(crate) fn capture_fixture(&mut self, kind: &str, cx: &mut Context<Self>) {
        self.hub_name = "Travel Mac".into();
        self.tailnet_host = Some("travel-mac.tailnet.example.test".into());
        self.devices = None;
        self.work = None;
        self.expiry = None;
        self.error = None;
        self.code = None;
        self.paired = None;
        self.expired = false;
        match kind {
            "pair-error" => {
                self.error = Some(
                    "Tailscale isn’t running. Open Tailscale and sign in, then try again.".into(),
                )
            }
            "pair-code" | "pair-expired" => {
                self.expired = kind == "pair-expired";
                self.code = Some(PairingCreated {
                    code: "Qm3x9T".into(),
                    expires_at: jiff::Timestamp::now().as_millisecond() + if self.expired { -1000 } else { 291_000 },
                    link: "https://travel-mac.tailnet.example.test/pair#code=Qm3x9T_kVhR2pWc8LdN0aYe4sJu7FbZiG1oKtHq6XwE".into(),
                    qr: Some(sample_qr()),
                });
            }
            "paired" => {
                self.paired = Some(DeviceView {
                    device_id: "capture-iphone".into(),
                    name: "Alex’s iPhone".into(),
                    kind: minicode_connection::minicode_protocol::auth::DeviceKind::Mobile,
                    app: minicode_connection::minicode_protocol::AppId::MINICODE,
                    created_at: 0,
                    last_seen_at: 0,
                    icon: None,
                    expires_at: None,
                    history: Vec::new(),
                    online: true,
                    app_version: None,
                    app_stamp: None,
                    app_protocol: None,
                })
            }
            _ => {}
        }
        cx.notify();
    }
}
