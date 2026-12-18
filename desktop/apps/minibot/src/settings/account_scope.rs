use super::*;

pub(super) struct AccountScope {
    pub(super) machine: MachineId,
    _subscriptions: Vec<Subscription>,
}

impl AccountScope {
    pub(super) fn new(
        machine: MachineId,
        accounts: &Entity<Accounts>,
        cx: &mut Context<SettingsSession>,
    ) -> Self {
        Self {
            machine,
            _subscriptions: vec![
                cx.subscribe(accounts, |this, _, event: &AccountEvent, cx| {
                    this.account_event(event.clone(), cx)
                }),
                cx.observe(accounts, |_, _, cx| cx.notify()),
            ],
        }
    }
}

impl SettingsSession {
    pub(super) fn open_accounts(&mut self, machine: MachineId, cx: &mut Context<Self>) {
        if machine == self.account_scope.machine {
            return;
        }
        let listed = self.accounts.read(cx).machines.clone();
        let name = listed
            .iter()
            .find(|(id, _)| *id == machine)
            .map_or_else(|| machine.0.clone(), |(_, name)| name.clone());
        let local = machine == MachineId::local();
        let machines = self.machines.clone();
        let picked = machine.clone();
        let accounts = cx.new(|cx| {
            let mut accounts = Accounts::new(machines, picked, cx);
            accounts.local = local;
            accounts.machines = listed;
            accounts.machine_name = name;
            accounts
        });
        self.settings.update(cx, |settings, cx| {
            settings
                .pages
                .insert(Page::Accounts, accounts.clone().into());
            cx.notify();
        });
        self.account_scope = AccountScope::new(machine, &accounts, cx);
        self.accounts = accounts;
        cx.notify();
    }
}
