use super::*;
use minicode_ui::type_scale::{LEADING_RELAXED, LEADING_TIGHT, PX_12_5, PX_20};

impl SettingsView {
    pub(super) fn page_trail(&self, cx: &gpui::App) -> Vec<gpui::Div> {
        let look = theme(cx);
        self.error
            .clone()
            .into_iter()
            .chain(
                cx.try_global::<crate::settings::runtime::SettingsRuntime>()
                    .and_then(|runtime| runtime.problem.clone()),
            )
            .map(|text| div().text_step(PX_12).text_color(look.failed).child(text))
            .collect()
    }

    pub(in crate::settings) fn page_edge(
        &self,
        edge: crate::settings::remaining::tools::PageEdge,
        cx: &Context<Self>,
    ) -> Option<gpui::AnyElement> {
        use crate::settings::remaining::tools::PageEdge;
        match edge {
            PageEdge::Lead => self
                .page_header(self.machine_picker(cx), cx)
                .map(IntoElement::into_any_element),
            PageEdge::Trail => Some(div().children(self.page_trail(cx)).into_any_element()),
        }
    }

    pub(super) fn machine_picker(
        &self,
        cx: &Context<Self>,
    ) -> Option<minicode_ui::controls::Select<usize>> {
        self.machine_choice(cx.weak_entity(), cx)
    }

    pub(super) fn machine_choice(
        &self,
        weak: gpui::WeakEntity<Self>,
        cx: &gpui::App,
    ) -> Option<minicode_ui::controls::Select<usize>> {
        let choices = self.picker_choices();
        if !minicode_app_client::rules::machines::has_machine_choice(&choices) {
            return None;
        }
        let mut look = minicode_ui::controls::SelectLook::minicode(theme(cx));
        look.height = Some(px(30.));
        look.text_size = PX_12_5;
        look.gap = px(6.);
        let mut picker = minicode_ui::controls::Select::new(
            "settings-machine",
            "Machine",
            choices
                .iter()
                .map(|index| (*index, self.targets[*index].name.clone().into()))
                .collect(),
            self.selected,
            look,
        );
        for index in choices {
            picker = picker.icon(
                index,
                minicode_ui::Icon::new(
                    if self.targets[index].machine.id
                        == minicode_connection::machines::MachineId::local()
                    {
                        minicode_ui::HugeIcon::Laptop
                    } else {
                        minicode_ui::HugeIcon::Server
                    },
                    px(14.),
                    theme(cx).text_secondary,
                ),
            );
        }
        Some(picker.on_change(move |index, _, cx| {
            let _ = weak.update(cx, |view, cx| {
                view.selected = *index;
                view.select(view.page.clone(), cx);
            });
        }))
    }

    pub(super) fn page_header(
        &self,
        picker: Option<impl IntoElement>,
        cx: &Context<Self>,
    ) -> Option<gpui::Div> {
        let page = self.page.as_ref();
        if !matches!(
            page,
            "general"
                | "chat"
                | "keybindings"
                | "permissions"
                | "mcp"
                | "skills"
                | "plugins"
                | "inbox"
                | "archive"
                | "worktrees"
                | "accounts"
                | "clis"
        ) {
            return None;
        }
        let look = theme(cx);
        let description = super::super::sections::description(page);
        Some(
            div()
                .pb(px(if page == "accounts" { 14. } else { 16. }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .id("settings-page-heading")
                                .debug_selector(|| "settings-page-heading".into())
                                .text_step(PX_20.with_leading(LEADING_TIGHT))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(super::super::sections::label(page)),
                        )
                        .when(
                            matches!(
                                page,
                                "clis"
                                    | "permissions"
                                    | "mcp"
                                    | "skills"
                                    | "plugins"
                                    | "accounts"
                                    | "chat"
                            ),
                            |row| row.children(picker),
                        )
                        .when(page == "accounts", |row| {
                            row.child(div().flex_1()).child(
                                minicode_ui::IconButton::new(
                                    "refresh-accounts",
                                    minicode_ui::HugeIcon::RefreshCw,
                                    px(15.),
                                    "Refresh logins and usage",
                                )
                                .on_click(cx.listener(
                                    |view, _, _, cx| {
                                        if let Some(panel) = view.panel.clone()
                                            && let Ok(accounts) =
                                                panel.downcast::<AccountsOverview>()
                                        {
                                            accounts
                                                .update(cx, |accounts, cx| accounts.refresh(cx));
                                        }
                                    },
                                )),
                            )
                        }),
                )
                .when(!description.is_empty(), |header| {
                    header.child(
                        div()
                            .mt(px(6.))
                            .max_w(px(576.))
                            .text_step(PX_13.with_leading(LEADING_RELAXED))
                            .text_color(look.text_tertiary)
                            .child(description),
                    )
                }),
        )
    }
}
