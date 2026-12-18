use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, Render, Role, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use minicode_app_client::rules::plugins::{ButtonAction, ButtonIcon, PluginButton, shown_and_more};
use minicode_connection::local_plugins::LocalPlugins;
use minicode_connection::machines::Machines;
use minicode_connection::minicode_protocol::plugins::PluginSlot;
use minicode_ui::a11y::Named;
use minicode_ui::icon::HugeIcon;
use minicode_ui::menu::{ActionMenu, MenuEntry, MenuItem};
use minicode_ui::popover::{Align, Anchor, AnchorSlot, DEFAULT_GAP, Side};
use minicode_ui::{IconButton, IconButtonSize};

use crate::composer::Composer;

pub const MORE: &str = "More plugin buttons";
const SIZE: IconButtonSize = IconButtonSize::Medium;
const ICON: f32 = 14.;
const GAP: f32 = 2.;

type FindComposer = Rc<dyn Fn(&App) -> Option<Entity<Composer>>>;

pub struct PluginButtons {
    plugins: Entity<LocalPlugins>,
    slot: PluginSlot,
    composer: FindComposer,
    menu_open: bool,
    anchor: AnchorSlot,
    _plugins: Subscription,
}

impl PluginButtons {
    pub fn new(
        machines: &Entity<Machines>,
        slot: PluginSlot,
        composer: impl Fn(&App) -> Option<Entity<Composer>> + 'static,
        cx: &mut App,
    ) -> Entity<Self> {
        let plugins = LocalPlugins::shared(machines, cx);
        cx.new(|cx| Self {
            slot,
            composer: Rc::new(composer),
            menu_open: false,
            anchor: AnchorSlot::default(),
            _plugins: cx.observe(&plugins, |row: &mut Self, _, cx| {
                row.menu_open = false;
                cx.notify();
            }),
            plugins,
        })
    }

    pub fn is_empty(&self, cx: &App) -> bool {
        self.buttons(cx).is_empty()
    }

    #[cfg(test)]
    pub fn drawn(&self, cx: &App) -> (Rc<[PluginButton]>, bool) {
        (self.buttons(cx), self.can_paste(cx))
    }

    pub fn refresh(&self, cx: &mut App) {
        self.plugins.update(cx, |plugins, cx| plugins.refresh(cx));
    }

    fn buttons(&self, cx: &App) -> Rc<[PluginButton]> {
        self.plugins.read(cx).buttons(self.slot)
    }

    fn prefix(&self) -> &'static str {
        match self.slot {
            PluginSlot::ComposerActions => "composer-plugin",
            PluginSlot::SessionToolbar | PluginSlot::Unknown => "toolbar-plugin",
        }
    }

    fn can_paste(&self, cx: &App) -> bool {
        (self.composer)(cx).is_some_and(|composer| composer.read(cx).can_paste(cx))
    }

    fn press(&self, shown: &PluginButton, cx: &mut App) {
        let Some(button) = self.plugins.read(cx).active_button(self.slot, shown, cx) else {
            return;
        };
        match &button.action {
            ButtonAction::OpenUrl(url) => cx.open_url(url),
            ButtonAction::Paste => {
                if let Some(composer) = (self.composer)(cx) {
                    composer.update(cx, |composer, cx| composer.paste_and_focus(cx));
                }
            }
        }
    }

    fn set_menu_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.menu_open = open;
        cx.notify();
    }

    fn icon_button(
        &self,
        button: &PluginButton,
        can_paste: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = format!("{}-{}", self.prefix(), button.key);
        let shown = button.clone();
        probed(
            id.clone(),
            IconButton::new(
                SharedString::from(id),
                glyph(button.icon),
                px(ICON),
                button_label(button),
            )
            .size(SIZE)
            .disabled(locked(&button.action, can_paste))
            .on_click(cx.listener(move |row, _, _, cx| row.press(&shown, cx))),
        )
    }

    fn more(
        &self,
        buttons: &[PluginButton],
        can_paste: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = format!("{}s-more", self.prefix());
        let menu = self.menu_open.then(|| {
            let row = cx.entity().downgrade();
            let closing = row.clone();
            let side = match self.slot {
                PluginSlot::ComposerActions => Side::Top,
                PluginSlot::SessionToolbar | PluginSlot::Unknown => Side::Bottom,
            };
            let entries = buttons.iter().map(|button| {
                let (row, shown) = (row.clone(), button.clone());
                let item = MenuItem::new(button_label(button), move |_, cx| {
                    let _ = row.update(cx, |row, cx| {
                        row.set_menu_open(false, cx);
                        row.press(&shown, cx);
                    });
                });
                MenuEntry::Item(
                    item.icon(glyph(button.icon))
                        .disabled(locked(&button.action, can_paste)),
                )
            });
            ActionMenu::new(
                SharedString::from(format!("{}s-menu", self.prefix())),
                Anchor::Slot(self.anchor.clone()),
                MORE,
                move |_, _, cx| {
                    let _ = closing.update(cx, |row, cx| row.set_menu_open(false, cx));
                },
            )
            .align(Align::End)
            .side(side, DEFAULT_GAP)
            .entries(entries)
        });
        div()
            .relative()
            .flex_none()
            .child(self.anchor.probe())
            .child(probed(
                id.clone(),
                IconButton::new(
                    SharedString::from(id),
                    HugeIcon::MoreHorizontal,
                    px(ICON),
                    MORE,
                )
                .size(SIZE)
                .on_click(cx.listener(|row, _, _, cx| row.set_menu_open(!row.menu_open, cx))),
            ))
            .children(menu)
            .into_any_element()
    }
}

impl Render for PluginButtons {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let buttons = self.buttons(cx);
        let (shown, more) = shown_and_more(&buttons);
        let can_paste = self.can_paste(cx);
        let mut row: Vec<AnyElement> = shown
            .iter()
            .map(|button| self.icon_button(button, can_paste, cx))
            .collect();
        if !more.is_empty() {
            row.push(self.more(more, can_paste, cx));
        }
        let id = format!("{}s", self.prefix());
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(GAP))
            .named(Role::Group, "Plugin buttons")
            .children(row)
    }
}

fn glyph(icon: ButtonIcon) -> HugeIcon {
    match icon {
        ButtonIcon::Clipboard => HugeIcon::Clipboard,
        ButtonIcon::Pen => HugeIcon::Pencil,
    }
}

fn button_label(button: &PluginButton) -> String {
    format!("{} · {}", button.title, button.plugin_name)
}

fn locked(action: &ButtonAction, can_paste: bool) -> bool {
    *action == ButtonAction::Paste && !can_paste
}

fn probed(id: String, button: IconButton) -> AnyElement {
    div()
        .flex_none()
        .debug_selector(move || id)
        .child(button)
        .into_any_element()
}
