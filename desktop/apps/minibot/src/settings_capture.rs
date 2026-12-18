use gpui::Context;
use minibot_native::machines::MachinesPage;
use minibot_native::settings::Page;

use super::SettingsHost;

impl SettingsHost {
    pub fn capture_preview(&mut self, cx: &mut Context<Self>) {
        let settings = self
            .screen
            .as_ref()
            .map(|screen| screen.read(cx).settings.clone())
            .or_else(|| self.bare.clone());
        if let Some(settings) = settings {
            settings.update(cx, |settings, cx| {
                settings.synthetic = true;
                cx.notify();
            });
        }
        if cx.has_global::<crate::app::capture_home::FixtureMachineNames>() {
            self.capture_peer_metadata(cx);
            if let Some((machines, _)) = self.live.read(cx).settings_connection() {
                self.subscriptions
                    .push(cx.observe(&machines, |this, _, cx| {
                        this.capture_peer_metadata(cx);
                    }));
            }
        }
    }

    fn capture_peer_metadata(&self, cx: &mut Context<Self>) {
        let Some(screen) = self.screen.clone() else {
            return;
        };
        let peers = crate::app::capture_home::fixture_peers();
        screen.update(cx, |screen, cx| {
            screen.set_machines(
                peers
                    .iter()
                    .map(|peer| (peer.machine(), peer.name.clone()))
                    .collect(),
                cx,
            );
            screen.accounts.update(cx, |accounts, cx| {
                if let Some(peer) = peers.iter().find(|peer| peer.machine() == accounts.machine) {
                    accounts.machine_name = peer.name.clone();
                    cx.notify();
                }
            });
        });
        let page = screen
            .read(cx)
            .settings
            .read(cx)
            .pages
            .get(&Page::Machines)
            .cloned()
            .and_then(|page| page.downcast::<MachinesPage>().ok());
        if let Some(page) = page {
            page.update(cx, |page, cx| {
                for tile in &mut page.tiles {
                    if let Some(peer) = peers.iter().find(|peer| peer.machine() == tile.id) {
                        tile.name = peer.name.clone();
                        tile.address = peer.address().into();
                        tile.own = Some(peer.device_id.clone());
                    }
                }
                cx.notify();
            });
        }
    }
}
