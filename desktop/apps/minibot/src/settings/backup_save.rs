use super::*;

pub(super) struct PendingBackup {
    pub(super) base_epoch: u64,
    pub(super) next: Vec<FallbackModel>,
}

impl SettingsSession {
    pub(super) fn save_backups(&mut self, next: Vec<FallbackModel>, cx: &mut Context<Self>) {
        if self.engine.read(cx).backups_saving {
            self.backup_queued = Some(next.clone());
            self.engine.update(cx, |engine, cx| {
                engine.backups = next;
                cx.notify();
            });
            return;
        }
        self.backup_save = Some(PendingBackup {
            base_epoch: self.settings_epoch,
            next: next.clone(),
        });
        self.engine.update(cx, |engine, cx| {
            engine.backups = next.clone();
            engine.backups_saving = true;
            engine.backups_error = None;
            engine.dialog = None;
            cx.notify();
        });
        let request = self.machines.read(cx).request::<SettingsSet>(
            &self.machine,
            SettingsSetParams {
                key: SettingKey::ModelsFallbacks,
                value: serde_json::json!(next),
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _gone = this.update(cx, |this, cx| {
                let error = result.err().map(|error| error.to_string());
                if error.is_some() {
                    this.backup_save = None;
                }
                this.engine.update(cx, |engine, cx| {
                    engine.backups_saving = false;
                    engine.backups_error = error;
                    cx.notify();
                });
                this.apply_machine_settings(cx);
                if let Some(queued) = this.backup_queued.take() {
                    this.save_backups(queued, cx);
                }
            });
        })
        .detach();
    }
}
