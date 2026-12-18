use super::*;
use crate::settings::remaining::{chat::Chat, general::General};

impl SettingsView {
    pub fn configure_remaining(
        &mut self,
        context: crate::settings::remaining::context::PageContext,
        select_machine: bool,
        cx: &mut Context<Self>,
    ) {
        if select_machine
            && let Some(project) = &context.project
            && let Some(index) = self
                .targets
                .iter()
                .position(|target| target.machine.id == project.machine)
        {
            self.selected = index;
        }
        self.remaining_context = context;
        if let Some(panel) = self.panel.clone().and_then(|panel| {
            panel
                .downcast::<crate::settings::remaining::inbox::Inbox>()
                .ok()
        }) {
            panel.update(cx, |page, cx| {
                page.notification_context(
                    self.remaining_context.notification_paths.clone(),
                    self.remaining_context.notification_names.clone(),
                    self.remaining_context.notification_looks.clone(),
                    self.scroll.clone(),
                    self.reveal.clone(),
                    cx,
                )
            });
        }
        cx.notify();
    }
    pub(super) fn remaining_panel(
        &mut self,
        target: Option<Machine>,
        cx: &mut Context<Self>,
    ) -> Option<AnyView> {
        if self.page.as_ref() == "chat" {
            let page = cx.new(|cx| Chat::new(target, self.store.clone(), self.reveal.clone(), cx));
            self.appearance = Some(page.read(cx).transcript.clone());
            return Some(page.into());
        }
        let Some(machine) = target else {
            self.error = Some("Connect a machine to read its settings".into());
            return None;
        };
        match self.page.as_ref() {
            "general" => Some(
                cx.new(|cx| {
                    let mut page = General::new(
                        self.targets
                            .first()
                            .map(|target| target.machine.clone())
                            .unwrap_or(machine),
                        self.store.clone(),
                        cx,
                    );
                    page.reveal = self.reveal.clone();
                    page
                })
                .into(),
            ),
            "permissions" => Some(
                cx.new(|cx| crate::settings::remaining::permissions::Permissions::new(machine, cx))
                    .into(),
            ),
            "mcp" | "skills" => {
                let project = self.remaining_context.project_for(&machine.id);
                let cwd = project.map(|project| project.cwd.clone());
                let id = project.map(|project| project.id.clone());
                let kind = if self.page.as_ref() == "mcp" {
                    crate::settings::remaining::tools::Kind::Mcp
                } else {
                    crate::settings::remaining::tools::Kind::Skills
                };
                let view = cx.weak_entity();
                let edges: crate::settings::remaining::tools::PageSlot =
                    std::rc::Rc::new(move |edge, _, cx| {
                        view.update(cx, |view, cx| view.page_edge(edge, cx))
                            .ok()
                            .flatten()
                    });
                Some(
                    cx.new(|cx| {
                        let mut page = crate::settings::remaining::tools::Tools::new(
                            machine, kind, cwd, id, cx,
                        );
                        page.reveal = self.reveal.clone();
                        page.page = Some(edges);
                        page
                    })
                    .into(),
                )
            }
            "plugins" => {
                let name = self
                    .targets
                    .get(self.selected)
                    .map(|target| target.name.clone());
                let scroll = self.scroll.clone();
                Some(
                    cx.new(|cx| {
                        let page = crate::settings::remaining::plugins::Plugins::new(machine, cx);
                        match name {
                            Some(name) => page.shown_in(name, scroll),
                            None => page,
                        }
                    })
                    .into(),
                )
            }
            "inbox" => Some(
                cx.new(|cx| {
                    let mut page = crate::settings::remaining::inbox::Inbox::new(
                        self.targets
                            .first()
                            .map(|target| target.machine.clone())
                            .unwrap_or(machine),
                        cx,
                    );
                    page.notification_context(
                        self.remaining_context.notification_paths.clone(),
                        self.remaining_context.notification_names.clone(),
                        self.remaining_context.notification_looks.clone(),
                        self.scroll.clone(),
                        self.reveal.clone(),
                        cx,
                    );
                    page
                })
                .into(),
            ),
            "archive" => {
                let machines = self
                    .targets
                    .iter()
                    .map(|target| {
                        crate::settings::remaining::archives::ArchiveMachine::new(
                            target.machine.clone(),
                            target.name.clone(),
                        )
                    })
                    .collect();
                Some(
                    cx.new(|cx| {
                        let mut page = crate::settings::remaining::archives::Archives::new(
                            machines,
                            self.remaining_context.clone(),
                            cx,
                        );
                        page.reveal = self.reveal.clone();
                        page
                    })
                    .into(),
                )
            }
            _ => None,
        }
    }
}
