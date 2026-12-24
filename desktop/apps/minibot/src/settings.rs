use crate::pressable::Pressable;
pub mod appearance;
pub mod archives;
pub mod cells;
pub mod dialog;
pub mod engine;
pub mod layers;
pub mod notifications;
pub mod permissions;
pub mod session;
pub mod ui;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui::{
    AnyView, Context, Div, EventEmitter, Global, IntoElement, Render, Role, ScrollHandle,
    SharedString, Stateful, Window, div, point, prelude::*, px,
};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_minibot_logic::rules::agent_options::HomeAgent;
use minicode_theme::MiniTokens;
use minicode_ui::LucideIcon;
use minicode_ui::a11y::Named;
use minicode_ui::controls::{SettingsLook, SettingsNav, SettingsNavGroup, SettingsNavItem};
use minicode_ui::type_scale::{PX_20, TypeScaled};
use serde::{Deserialize, Serialize};

pub const NO_MACHINE: &str = "No machine to set up yet";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Page {
    Mini,
    Memory,
    Routines,
    Connectors,
    Skills,
    Permissions,
    Approvals,
    Chats,
    Notifications,
    Appearance,
    Engine,
    Accounts,
    Machines,
}

impl Page {
    pub const GROUPS: &'static [&'static [Page]] = &[
        &[Self::Mini, Self::Memory, Self::Routines],
        &[
            Self::Connectors,
            Self::Skills,
            Self::Permissions,
            Self::Approvals,
        ],
        &[Self::Chats, Self::Notifications, Self::Appearance],
        &[Self::Engine, Self::Accounts, Self::Machines],
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Mini => "Mini",
            Self::Memory => "Memory",
            Self::Routines => "Routines",
            Self::Connectors => "Connectors",
            Self::Skills => "Skills",
            Self::Permissions => "Permissions",
            Self::Approvals => "Approvals",
            Self::Chats => "Chats",
            Self::Notifications => "Notifications",
            Self::Appearance => "Appearance",
            Self::Engine => "Engine",
            Self::Accounts => "Accounts",
            Self::Machines => "Machines",
        }
    }

    pub fn machine_owned(self) -> bool {
        !matches!(
            self,
            Self::Notifications | Self::Appearance | Self::Machines
        )
    }

    fn icon(self) -> LucideIcon {
        match self {
            Self::Mini => LucideIcon::Circle,
            Self::Memory => LucideIcon::Brain,
            Self::Routines => LucideIcon::Clock,
            Self::Connectors => LucideIcon::Link,
            Self::Skills => LucideIcon::Sparkles,
            Self::Permissions => LucideIcon::Lock,
            Self::Approvals => LucideIcon::ShieldCheck,
            Self::Chats => LucideIcon::MessagesSquare,
            Self::Notifications => LucideIcon::Bell,
            Self::Appearance => LucideIcon::Palette,
            Self::Engine => LucideIcon::Cpu,
            Self::Accounts => LucideIcon::CircleUser,
            Self::Machines => LucideIcon::Monitor,
        }
    }

    pub fn visible(self, synthetic: bool, mac: bool, notifications: bool) -> bool {
        (synthetic || !matches!(self, Self::Memory | Self::Approvals))
            && (mac || self != Self::Permissions)
            && (notifications || self != Self::Notifications)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct DevicePreferences {
    pub theme: appearance::ThemeChoice,
    pub feed_width: appearance::FeedWidth,
    pub side_chats: appearance::SideChats,
    pub main_share: f32,
    pub show_model_picker: bool,
    pub reveal_unsupported_files: bool,
    pub default_models: BTreeMap<String, DefaultModel>,
    pub notifications_enabled: bool,
    pub alerts: BTreeMap<String, bool>,
    pub rail: crate::rail_layout::RailState,
    pub rail_width: f32,
}

impl Default for DevicePreferences {
    fn default() -> Self {
        Self {
            theme: appearance::ThemeChoice::System,
            feed_width: appearance::FeedWidth::Normal,
            side_chats: appearance::SideChats::Tabs,
            main_share: crate::side_chats::DEFAULT_SHARE,
            show_model_picker: true,
            reveal_unsupported_files: false,
            default_models: BTreeMap::new(),
            notifications_enabled: false,
            alerts: notifications::ALERTS
                .iter()
                .map(|(key, _)| ((*key).into(), true))
                .collect(),
            rail: crate::rail_layout::RailState::Folded,
            rail_width: crate::rail_layout::RAIL_RESET,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DefaultModel {
    pub harness: HarnessId,
    pub model: String,
    #[serde(default)]
    pub model_settings: BTreeMap<String, String>,
}

impl DefaultModel {
    pub fn agent(&self) -> HomeAgent {
        HomeAgent {
            harness: self.harness,
            model: self.model.clone(),
            model_settings: self.model_settings.clone(),
        }
    }
}

pub struct DefaultModels(pub BTreeMap<String, DefaultModel>);

impl Global for DefaultModels {}

pub struct RevealUnsupportedFiles(pub bool);

impl Global for RevealUnsupportedFiles {}

#[derive(Clone, Debug)]
pub struct DeviceStore {
    path: PathBuf,
}

impl DeviceStore {
    pub fn new(data_root: &Path) -> Self {
        Self {
            path: data_root.join("settings-device.json"),
        }
    }

    pub fn read(&self) -> Result<DevicePreferences, String> {
        self.read_existing().map(|value| value.unwrap_or_default())
    }

    pub fn read_existing(&self) -> Result<Option<DevicePreferences>, String> {
        match std::fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|error| format!("Cannot read {}: {error}", self.path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!("Cannot read {}: {error}", self.path.display())),
        }
    }

    pub fn write(&self, value: &DevicePreferences) -> Result<(), String> {
        let bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
        let parent = self
            .path
            .parent()
            .ok_or("Device store has no parent directory")?;
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        let pending = self.path.with_extension("json.pending");
        std::fs::write(&pending, bytes)
            .and_then(|()| std::fs::rename(&pending, &self.path))
            .map_err(|error| format!("Not saved to {}: {error}", self.path.display()))
    }
}

#[derive(Clone, Debug)]
pub enum SettingsEvent {
    Closed,
    Page { page: Page, machine: Option<String> },
    Device(DevicePreferences),
    RequestNotifications,
    OpenNotificationSettings,
    OpenFullDiskAccess,
}

pub struct Settings {
    pub page: Page,
    pub machine: Option<String>,
    pub machine_name: String,
    pub name: String,
    pub face: Option<(String, String)>,
    pub machines_notice: bool,
    pub synthetic: bool,
    pub mac: bool,
    pub notifications_available: bool,
    pub permission: notifications::Permission,
    pub error: Option<String>,
    pub preferences: DevicePreferences,
    pub pages: BTreeMap<Page, AnyView>,
    scroll: ScrollHandle,
    store: DeviceStore,
}

impl EventEmitter<SettingsEvent> for Settings {}

impl Settings {
    pub fn new(data_root: &Path, page: Page) -> Self {
        let store = DeviceStore::new(data_root);
        let loaded = store.read();
        let error = loaded.as_ref().err().cloned();
        Self {
            page,
            machine: None,
            machine_name: String::new(),
            name: "Mini".into(),
            face: None,
            machines_notice: false,
            synthetic: false,
            mac: cfg!(target_os = "macos"),
            notifications_available: false,
            permission: notifications::Permission::Unknown,
            error,
            preferences: loaded.unwrap_or_default(),
            pages: BTreeMap::new(),
            scroll: ScrollHandle::new(),
            store,
        }
    }

    pub fn select(&mut self, page: Page, cx: &mut Context<Self>) {
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.page = page;
        cx.emit(SettingsEvent::Page {
            page,
            machine: self.machine.clone(),
        });
        cx.notify();
    }

    pub fn save_device(
        &mut self,
        edit: impl FnOnce(&mut DevicePreferences),
        cx: &mut Context<Self>,
    ) -> bool {
        let mut next = self.preferences.clone();
        edit(&mut next);
        match self.store.write(&next) {
            Ok(()) => {
                self.preferences = next;
                self.error = None;
                cx.emit(SettingsEvent::Device(self.preferences.clone()));
                cx.notify();
                true
            }
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                false
            }
        }
    }
}

fn button_base(id: SharedString, label: SharedString, look: &MiniTokens) -> Stateful<Div> {
    let selector = id.clone();
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .named(Role::Button, label)
        .pressable(look)
        .flex()
        .items_center()
        .cursor_pointer()
}

pub fn action(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    look: &MiniTokens,
) -> Stateful<Div> {
    let label = label.into();
    let hover = look.raised;
    button_base(id.into(), label.clone(), look)
        .gap_2()
        .px_3()
        .py_2()
        .rounded(look.r_sm)
        .text_color(look.ink)
        .hover(move |style| style.bg(hover))
        .when(!label.is_empty(), |button| button.child(label))
}

pub fn icon_action(
    id: impl Into<SharedString>,
    icon: LucideIcon,
    label: impl Into<SharedString>,
    look: &MiniTokens,
) -> Stateful<Div> {
    let label = label.into();
    let hover = look.raised;
    button_base(id.into(), label.clone(), look)
        .gap_2()
        .px_3()
        .py_2()
        .rounded(look.r_sm)
        .text_color(look.ink)
        .hover(move |style| style.bg(hover))
        .child(minicode_ui::Icon::new(icon, px(ACTION_ICON), look.ink))
        .child(label)
}

pub fn round_back(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    look: &MiniTokens,
) -> Stateful<Div> {
    let hover = look.sunk2;
    button_base(id.into(), label.into(), look)
        .flex_none()
        .justify_center()
        .size(px(ROUND_BACK))
        .rounded_full()
        .bg(look.sunk)
        .hover(move |style| style.bg(hover))
        .child(minicode_ui::Icon::new(
            LucideIcon::ChevronLeft,
            px(ROUND_ICON),
            look.ink,
        ))
}

pub fn icon_button(
    id: impl Into<SharedString>,
    icon: LucideIcon,
    label: impl Into<SharedString>,
    look: &MiniTokens,
) -> Stateful<Div> {
    let (hover, ink) = (look.sunk, look.ink);
    button_base(id.into(), label.into(), look)
        .flex_none()
        .justify_center()
        .size(px(ICON_BUTTON))
        .rounded_full()
        .text_color(look.ink3)
        .hover(move |style| style.bg(hover).text_color(ink))
        .child(minicode_ui::Icon::new(icon, px(ACTION_ICON), look.ink3))
}

const ACTION_ICON: f32 = 15.;
const ROUND_ICON: f32 = 18.;
const ROUND_BACK: f32 = 40.;
const ICON_BUTTON: f32 = 36.;

pub fn heading(label: impl Into<SharedString>, look: &MiniTokens) -> Div {
    div()
        .text_step(PX_20)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(look.ink)
        .child(label.into())
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = minicode_ui::minibot_tokens(cx).clone();
        let groups = Page::GROUPS
            .iter()
            .map(|group| SettingsNavGroup {
                heading: None,
                items: group
                    .iter()
                    .copied()
                    .filter(|page| {
                        page.visible(self.synthetic, self.mac, self.notifications_available)
                    })
                    .map(|page| SettingsNavItem {
                        id: format!("{page:?}").into(),
                        label: if page == Page::Mini {
                            self.name.clone().into()
                        } else {
                            page.title().into()
                        },
                        icon: (page != Page::Mini).then(|| page.icon().into()),
                        lead: (page == Page::Mini).then(|| {
                            crate::mascot::face(
                                crate::mascot::shape(
                                    self.face.as_ref().map(|(shape, _)| shape.as_str()),
                                ),
                                crate::mascot::profile_color(
                                    self.face.as_ref().map(|(_, color)| color.as_str()),
                                    &look,
                                ),
                                px(22.),
                                &look,
                            )
                            .into_any_element()
                        }),
                        trailing: (page == Page::Machines && self.machines_notice).then(|| {
                            div()
                                .id("settings-machines-notice")
                                .debug_selector(|| "settings-machines-notice".into())
                                .size(px(7.))
                                .rounded_full()
                                .bg(look.attn)
                                .into_any_element()
                        }),
                    })
                    .collect(),
            })
            .collect();
        let entity = cx.entity();
        let nav = div()
            .id("settings-navigation")
            .w(px(252.))
            .h_full()
            .overflow_y_scroll()
            .flex_none()
            .bg(look.side)
            .rounded_tl(look.r_xl + px(6.))
            .rounded_bl(look.r_xl + px(6.))
            .p_3()
            .py_6()
            .flex()
            .flex_col()
            .child(
                SettingsNav::new(
                    "settings-nav",
                    groups,
                    format!("{:?}", self.page),
                    SettingsLook::minibot(&look),
                )
                .on_select(move |id, _, cx| {
                    if let Some(page) = Page::GROUPS
                        .iter()
                        .flat_map(|group| group.iter())
                        .find(|page| format!("{page:?}") == id.as_ref())
                        .copied()
                    {
                        entity.update(cx, |this, cx| this.select(page, cx));
                    }
                }),
            );
        let body = if self.page.machine_owned() && self.machine.is_none() {
            let settings = cx.entity();
            crate::states::state_panel(
                &look,
                crate::states::StatePanel {
                    mood: crate::states::Mood::Curious,
                    title: NO_MACHINE.to_owned(),
                    detail: Some(format!(
                        "{} settings live on each paired machine.",
                        if self.page == Page::Mini {
                            &self.name
                        } else {
                            self.page.title()
                        }
                    )),
                    badge: Some(LucideIcon::Unplug),
                    action: Some(crate::states::StateAction {
                        id: "settings-pair",
                        label: "Pair a machine",
                        on_click: std::rc::Rc::new(move |_, cx| {
                            settings.update(cx, |this, cx| this.select(Page::Machines, cx))
                        }),
                    }),
                    secondary: None,
                },
            )
        } else {
            match self.page {
                Page::Appearance => appearance::page(self, &look, cx),
                Page::Notifications => notifications::page(self, &look, cx),
                page => self.pages.get(&page).map_or_else(
                    || {
                        div()
                            .child(heading(page.title(), &look))
                            .child(div().text_color(look.ink3).child("Reading…"))
                            .into_any_element()
                    },
                    |view| view.clone().into_any_element(),
                ),
            }
        };
        let new_routine = (self.page == Page::Routines)
            .then(|| {
                self.pages
                    .get(&Page::Routines)?
                    .clone()
                    .downcast::<crate::routines::Routines>()
                    .ok()
            })
            .flatten()
            .filter(|routines| routines.read(cx).can_create())
            .map(|routines| {
                crate::routines::new_action(routines, &look)
                    .absolute()
                    .right_6()
                    .bottom_6()
            });
        div()
            .relative()
            .w(px(1240.))
            .max_w_full()
            .h(px(740.))
            .max_h_full()
            .flex()
            .bg(look.panel)
            .text_color(look.ink)
            .rounded(look.r_xl + px(6.))
            .overflow_hidden()
            .child(nav)
            .child(
                div()
                    .id(format!("settings-page-{:?}", self.page))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .pt_10()
                    .pr(px(58.))
                    .pb_12()
                    .pl_8()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .child(
                        div()
                            .debug_selector(|| "settings-content".into())
                            .w_full()
                            .child(body),
                    )
                    .children(
                        self.error
                            .as_ref()
                            .map(|error| div().text_color(look.attn).child(error.clone())),
                    ),
            )
            .children(new_routine)
            .child(
                div()
                    .id("settings-close")
                    .debug_selector(|| "settings-close".into())
                    .named(Role::Button, "Close settings")
                    .pressable(&look)
                    .absolute()
                    .right_4()
                    .top_4()
                    .size(px(42.))
                    .rounded_full()
                    .bg(look.glass_pill)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|style| style.bg(look.glass_pill_hover))
                    .child(minicode_ui::Icon::new(LucideIcon::X, px(18.), look.ink))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Closed))),
            )
    }
}
