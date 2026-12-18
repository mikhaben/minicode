use super::*;

impl SettingsView {
    pub(super) fn open_pairing(&mut self, cx: &mut Context<Self>) {
        if self.page.as_ref() != "machines" {
            self.selected = 0;
            self.select("machines".into(), cx);
        }
        let Some(machine) = self.targets.first().map(|target| target.machine.clone()) else {
            return;
        };
        let page = self
            .panel
            .clone()
            .and_then(|panel| panel.downcast::<MachinesPage>().ok());
        let pair = cx.new(|cx| {
            let mut pair = PairDevice::new(machine, cx);
            if let Some(page) = &page {
                pair.follow_hub(page, cx);
            }
            pair
        });
        self.pair_closed = Some(cx.subscribe(
            &pair,
            |view, _, _: &super::super::pair_device::Closed, cx| {
                view.pair = None;
                view.pair_closed = None;
                cx.notify();
            },
        ));
        self.pair = Some(pair);
        cx.notify();
    }
}
