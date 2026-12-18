use std::path::Path;
use std::rc::Rc;

use gpui::{
    ActivationPolicy, App, AppContext, Bounds, Context, Entity, FocusHandle, FontWeight, Global,
    InteractiveElement, IntoElement, ParentElement, Render, Rgba, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, TitlebarOptions, Window,
    WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowOptions, actions, div,
    prelude::FluentBuilder, px, size,
};
use minicode_platform::glass::{self, BLUR_DEFAULT, Glass};
use minicode_protocol::HarnessId;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::badge::{Badge, BadgeTone};
use minicode_ui::controls::{
    Segmented, SegmentedLook, Select, SelectLook, SettingsGroup, SettingsLook, SettingsRow, Slider,
    SliderLook, Toggle, ToggleLook,
};
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TypeScaled};

use crate::connect::{Connection, Feed};
use crate::macos;
use crate::notch::selection;
use crate::prefs::Prefs;
use crate::readings::Reading;
use crate::settings::Edge;
use crate::settings::{CardLayout, CardTrigger, Ring, Settings, clamp_size, clamp_threshold};

actions!(minicode_widget, [CloseSettings]);

pub const TITLE: &str = "Minicode Widget Settings";
const FOOTER: &str = concat!("Minicode Widget · v", env!("CARGO_PKG_VERSION"));
const WIDTH: f32 = 640.;
const HEIGHT: f32 = 780.;
const MIN_WIDTH: f32 = 520.;
const MIN_HEIGHT: f32 = 420.;
const PAGE_PAD: f32 = 24.;
const GROUP_GAP: f32 = 20.;
const MARK: f32 = 18.;
const TILE: f32 = 32.;
const LIMIT_WIDTH: f32 = 144.;
const SELECT_WIDTH: f32 = 160.;
const DISPLAY_WIDTH: f32 = 200.;
const HIDDEN_RING: f32 = 0.45;
const WINDOW_BACKGROUND_OPACITY: f64 = 0.4;
const SIDEBAR_OPACITY: f64 = 0.85;
const NO_USAGE: &str = "No usage yet";
const NOT_INSTALLED: &str = "Move Minicode Widget to /Applications to enable this.";
const LOGIN_REFUSED: &str = "macOS refused the change. Check Login Items in System Settings.";

fn group_look(theme: &Theme) -> SettingsLook {
    SettingsLook {
        row_centered: true,
        row_gap: px(12.),
        row_padding_y: px(10.),
        row_min_height: Some(px(46.)),
        caption_gap: px(8.),
        ..SettingsLook::minicode(theme)
    }
}

struct Open(WindowHandle<SettingsView>);

impl Global for Open {}

pub fn open(feed: Rc<Feed>, prefs: Entity<Prefs>, cx: &mut App) {
    cx.set_activation_policy(ActivationPolicy::Regular);
    cx.activate(true);
    if let Some(handle) = cx.try_global::<Open>().map(|open| open.0)
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    let bounds = Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(TITLE.into()),
            appears_transparent: false,
            traffic_light_position: None,
        }),
        window_background: WindowBackgroundAppearance::Transparent,
        window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
        focus: true,
        show: true,
        is_resizable: true,
        ..WindowOptions::default()
    };
    let opened = cx.open_window(options, |window, cx| {
        glass::enable(window, shell_glass(minicode_ui::theme(cx)));
        let view = cx.new(|cx| SettingsView::new(feed, prefs, cx));
        let focus = view.read(cx).focus.clone();
        window.focus(&focus, cx);
        view
    });
    match opened {
        Ok(handle) => cx.set_global(Open(handle)),
        Err(error) => {
            cx.set_activation_policy(ActivationPolicy::Accessory);
            eprintln!("cannot open {TITLE}: {error}");
        }
    }
}

fn byte_channel(channel: f32) -> f32 {
    (channel.clamp(0., 1.) * 255.).round() / 255.
}

fn shell_glass(theme: &Theme) -> Glass {
    let page = Rgba::from(theme.bg);
    Glass {
        tint: Rgba {
            r: byte_channel(page.r),
            g: byte_channel(page.g),
            b: byte_channel(page.b),
            a: 1.,
        },
        opacity: WINDOW_BACKGROUND_OPACITY + SIDEBAR_OPACITY * (1. - WINDOW_BACKGROUND_OPACITY),
        blur: BLUR_DEFAULT,
    }
}

pub fn installed(exe: &Path, home: Option<&Path>) -> bool {
    exe.starts_with("/Applications")
        || home.is_some_and(|home| exe.starts_with(home.join("Applications")))
}

struct LoginItem {
    installed: bool,
    enabled: bool,
    error: Option<&'static str>,
}

impl LoginItem {
    fn read() -> Self {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let installed = std::env::current_exe().is_ok_and(|exe| installed(&exe, home.as_deref()));
        Self {
            installed,
            enabled: installed && macos::login_item_enabled(),
            error: None,
        }
    }
}

pub struct SettingsView {
    feed: Rc<Feed>,
    prefs: Entity<Prefs>,
    login: LoginItem,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _observing: Vec<Subscription>,
}

impl SettingsView {
    pub fn new(feed: Rc<Feed>, prefs: Entity<Prefs>, cx: &mut Context<Self>) -> Self {
        cx.on_release(|_, cx| cx.set_activation_policy(ActivationPolicy::Accessory))
            .detach();
        let observing = vec![
            cx.observe(feed.session(), |_, _, cx| cx.notify()),
            cx.observe(feed.machines(), |_, _, cx| cx.notify()),
            cx.observe(&prefs, |_, _, cx| cx.notify()),
        ];
        Self {
            feed,
            prefs,
            login: LoginItem::read(),
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            _observing: observing,
        }
    }

    fn edit<T: 'static>(
        &self,
        apply: impl Fn(&mut Settings, T) + 'static,
    ) -> impl Fn(T, &mut Window, &mut App) + 'static {
        let prefs = self.prefs.clone();
        let apply = Rc::new(apply);
        move |value, _, cx| {
            let apply = apply.clone();
            prefs.update(cx, |prefs, cx| {
                prefs.change(|settings| apply(settings, value), cx)
            });
        }
    }

    fn pick<T: Clone + 'static>(
        &self,
        apply: impl Fn(&mut Settings, T) + 'static,
    ) -> impl Fn(&T, &mut Window, &mut App) + 'static {
        let edit = self.edit(apply);
        move |value: &T, window, cx| edit(value.clone(), window, cx)
    }

    fn set_login_item(&mut self, on: bool, cx: &mut Context<Self>) {
        let done = macos::set_login_item(on);
        self.login.enabled = macos::login_item_enabled();
        self.login.error = (!done || self.login.enabled != on).then_some(LOGIN_REFUSED);
        cx.notify();
    }

    fn account_row(
        &self,
        reading: &Reading,
        settings: &Settings,
        theme: &Theme,
        divided: bool,
    ) -> impl IntoElement + use<> {
        let key = reading.key.clone();
        let ring = settings.ring(&key);
        let shown = selection::shown(reading, &ring.scope);
        let options: Vec<_> = if reading.meters.is_empty() {
            vec![(shown.clone(), SharedString::from(NO_USAGE))]
        } else {
            selection::options(reading)
                .into_iter()
                .map(|(scope, label)| (scope, SharedString::from(label)))
                .collect()
        };
        let visible_key = key.clone();
        let show = Toggle::new(
            SharedString::from(format!("show-{key}")),
            format!("Show {}", reading.name),
            ring.visible,
            ToggleLook::minicode(theme),
        )
        .on_change(self.edit(move |settings, on: bool| {
            let ring = settings.ring(&visible_key);
            settings.set_ring(
                &visible_key,
                Ring {
                    visible: on,
                    ..ring
                },
            );
        }));
        let limit = Select::new(
            SharedString::from(format!("limit-{key}")),
            format!("Ring for {}", reading.name),
            options,
            shown,
            SelectLook::minicode(theme),
        )
        .width(px(LIMIT_WIDTH))
        .disabled(reading.meters.is_empty())
        .on_change(self.pick(move |settings, scope: crate::settings::Scope| {
            let ring = settings.ring(&key);
            settings.set_ring(&key, Ring { scope, ..ring });
        }));
        let tile = div()
            .size(px(TILE))
            .flex_none()
            .rounded(RADIUS_DESKTOP.md)
            .bg(theme.fill_subtle)
            .border_1()
            .border_color(theme.stroke_separator)
            .flex()
            .items_center()
            .justify_center()
            .child(minicode_ui::harness::harness_mark(
                &HarnessId::new(reading.key.provider.as_str()),
                px(MARK),
                theme.text,
            ));
        let limit = div()
            .opacity(if ring.visible { 1. } else { HIDDEN_RING })
            .child(limit);
        let look = group_look(theme);
        div()
            .flex()
            .items_center()
            .gap(look.row_gap)
            .px(look.row_padding_x)
            .py(look.row_padding_y)
            .when(divided, |row| row.border_t_1().border_color(look.separator))
            .child(tile)
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .truncate()
                            .text_step(PX_13)
                            .font_weight(FontWeight::MEDIUM)
                            .child(reading.name.clone()),
                    )
                    .when_some(reading.email.clone(), |col, email| {
                        col.child(
                            div()
                                .truncate()
                                .text_step(PX_12)
                                .text_color(look.muted)
                                .child(email),
                        )
                    }),
            )
            .child(limit.flex_none())
            .child(show)
    }

    fn accounts(&self, settings: &Settings, theme: &Theme, cx: &App) -> SettingsGroup {
        let connection = self.feed.connection(cx);
        let readings = self.feed.readings(cx);
        let (label, tone) = match &connection {
            Connection::Connected => ("Connected to Minicode", BadgeTone::Ok),
            Connection::Connecting => ("Connecting", BadgeTone::Neutral),
            Connection::Offline(_) => ("Not connected", BadgeTone::Warn),
        };
        let look = group_look(theme);
        let mut group = SettingsGroup::new(look)
            .title("Accounts")
            .action(Badge::new("connection", label).tone(tone).dot(true));
        if readings.is_empty() {
            return group.empty(match connection {
                Connection::Offline(message) => message,
                Connection::Connecting => "Connecting to Minicode…".to_owned(),
                Connection::Connected => "No accounts in Minicode yet".to_owned(),
            });
        }
        if let Connection::Offline(message) = &connection {
            group = group.description(message.clone());
        }
        let keys: Vec<_> = readings.iter().map(|reading| reading.key.clone()).collect();
        group.children(
            settings
                .in_order(&keys)
                .iter()
                .enumerate()
                .filter_map(|(index, key)| {
                    let reading = readings.iter().find(|reading| reading.key == *key)?;
                    Some(self.account_row(reading, settings, theme, index > 0))
                }),
        )
    }

    fn notch(&self, settings: &Settings, theme: &Theme, cx: &App) -> SettingsGroup {
        let mut group = SettingsGroup::new(group_look(theme)).title("Notch").row(
            SettingsRow::new("Side").control(
                Segmented::new(
                    "side",
                    "Side",
                    vec![
                        (Edge::Left, "Left".into()),
                        (Edge::Top, "Top".into()),
                        (Edge::Right, "Right".into()),
                    ],
                    settings.side,
                    SegmentedLook::minicode(theme),
                )
                .on_change(self.pick(|settings, side: Edge| settings.side = side)),
            ),
        );
        let displays = macos::displays(cx);
        if displays.len() > 1 || settings.display.is_some() {
            let mut options: Vec<(Option<String>, SharedString)> =
                vec![(None, "Main display".into())];
            options.extend(
                displays
                    .iter()
                    .map(|(uuid, name)| (Some(uuid.clone()), name.clone().into())),
            );
            if let Some(saved) = &settings.display
                && !displays
                    .iter()
                    .any(|(uuid, _)| uuid.eq_ignore_ascii_case(saved))
            {
                options.push((Some(saved.clone()), "Disconnected display".into()));
            }
            group = group.row(
                SettingsRow::new("Display").control(
                    Select::new(
                        "display",
                        "Display",
                        options,
                        settings.display.clone(),
                        SelectLook::minicode(theme),
                    )
                    .width(px(DISPLAY_WIDTH))
                    .on_change(self.pick(
                        |settings, display: Option<String>| {
                            settings.display = display;
                        },
                    )),
                ),
            );
        }
        let size = (settings.size * 100.).round() as f32;
        group
            .row(
                SettingsRow::new("Size").control(
                    Slider::new(
                        "size",
                        "Size",
                        70. ..=110.,
                        5.,
                        size,
                        SliderLook::minicode(theme),
                    )
                    .display(format!("{size:.0}%"))
                    .on_change(self.edit(|settings, value: f32| {
                        settings.size = clamp_size(f64::from(value) / 100.);
                    })),
                ),
            )
            .row(
                SettingsRow::new("Show card").control(
                    Segmented::new(
                        "card-trigger",
                        "Show card",
                        vec![
                            (CardTrigger::Hover, "On hover".into()),
                            (CardTrigger::Click, "On click".into()),
                        ],
                        settings.card_trigger,
                        SegmentedLook::minicode(theme),
                    )
                    .on_change(self.pick(|settings, trigger: CardTrigger| {
                        settings.card_trigger = trigger;
                    })),
                ),
            )
            .row(self.toggle(
                "hide-inactive",
                "Hide inactive accounts",
                settings.hide_inactive,
                |settings, on| settings.hide_inactive = on,
                theme,
            ))
            .row(self.toggle(
                "full-screen",
                "Show in full screen",
                settings.show_in_full_screen,
                |settings, on| settings.show_in_full_screen = on,
                theme,
            ))
    }

    fn toggle(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        set: fn(&mut Settings, bool),
        theme: &Theme,
    ) -> SettingsRow {
        SettingsRow::new(label).control(
            Toggle::new(id, label, on, ToggleLook::minicode(theme))
                .on_change(self.edit(move |settings, on: bool| set(settings, on))),
        )
    }

    fn threshold(
        &self,
        id: &'static str,
        label: &'static str,
        value: f64,
        set: fn(&mut Settings, f64),
        theme: &Theme,
    ) -> SettingsRow {
        let value = value.round() as f32;
        let mut look = SliderLook::minicode(theme);
        look.fill = Some(if id == "warning-at" {
            theme.needs
        } else {
            theme.failed
        });
        SettingsRow::new(label).control(
            Slider::new(id, label, 0. ..=100., 1., value, look)
                .display(format!("{value:.0}%"))
                .on_change(self.edit(move |settings, value: f32| {
                    set(settings, clamp_threshold(f64::from(value)));
                })),
        )
    }

    fn card(&self, settings: &Settings, theme: &Theme) -> SettingsGroup {
        SettingsGroup::new(group_look(theme))
            .title("Card")
            .row(
                SettingsRow::new("Layout").control(
                    Select::new(
                        "layout",
                        "Layout",
                        vec![
                            (CardLayout::Simple, "Minimal".into()),
                            (CardLayout::Linear, "Linear".into()),
                            (CardLayout::DotMatrix, "Dot-matrix".into()),
                            (CardLayout::Spotlight, "Spotlight".into()),
                        ],
                        settings.layout,
                        SelectLook::minicode(theme),
                    )
                    .width(px(SELECT_WIDTH))
                    .on_change(self.pick(|settings, layout: CardLayout| {
                        settings.layout = layout;
                    })),
                ),
            )
            .row(self.toggle(
                "limit-resets",
                "Show limit resets",
                settings.show_limit_resets,
                |settings, on| settings.show_limit_resets = on,
                theme,
            ))
    }

    fn thresholds(&self, settings: &Settings, theme: &Theme) -> SettingsGroup {
        SettingsGroup::new(group_look(theme))
            .title("Alert thresholds")
            .row(self.threshold(
                "warning-at",
                "Warning at",
                settings.warning_at,
                |settings, value| settings.set_warning(value),
                theme,
            ))
            .row(self.threshold(
                "critical-at",
                "Critical at",
                settings.critical_at,
                |settings, value| settings.set_critical(value),
                theme,
            ))
    }

    fn startup(&self, theme: &Theme, cx: &Context<Self>) -> SettingsGroup {
        let mut row = SettingsRow::new("Launch at login").control(
            Toggle::new(
                "launch-at-login",
                "Launch at login",
                self.login.enabled,
                ToggleLook::minicode(theme),
            )
            .disabled(!self.login.installed)
            .on_change({
                let view = cx.entity().downgrade();
                move |on, _, cx| {
                    view.update(cx, |view, cx| view.set_login_item(on, cx)).ok();
                }
            }),
        );
        if !self.login.installed {
            row = row.description(NOT_INSTALLED);
        } else if let Some(error) = self.login.error {
            row = row.description(error);
        }
        SettingsGroup::new(group_look(theme))
            .title("Startup")
            .row(row)
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *minicode_ui::theme(cx);
        let prefs = self.prefs.read(cx);
        let settings = prefs.settings().clone();
        let error = prefs.error.clone();
        let page = div()
            .w_full()
            .max_w(px(WIDTH))
            .px(px(PAGE_PAD))
            .py(px(PAGE_PAD))
            .flex()
            .flex_col()
            .gap(px(GROUP_GAP))
            .child(self.accounts(&settings, &theme, cx))
            .child(self.notch(&settings, &theme, cx))
            .child(self.card(&settings, &theme))
            .child(self.thresholds(&settings, &theme))
            .child(self.startup(&theme, cx))
            .child(
                div()
                    .text_center()
                    .text_step(PX_11)
                    .text_color(theme.text_faint)
                    .child(FOOTER),
            )
            .children(
                error.map(|error| div().text_step(PX_12).text_color(theme.failed).child(error)),
            );
        div()
            .id("widget-settings")
            .key_context("WidgetSettings")
            .track_focus(&self.focus)
            .on_action(|_: &CloseSettings, window, _| window.remove_window())
            .size_full()
            .text_color(theme.text)
            .child(
                div()
                    .id("widget-settings-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(div().w_full().flex().justify_center().child(page)),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::installed;

    #[test]
    fn settings_offer_launch_at_login_only_from_an_applications_folder() {
        let home = Path::new("/Users/someone");
        let exe = "Minicode Widget.app/Contents/MacOS/minicode-widget";
        assert!(installed(&Path::new("/Applications").join(exe), Some(home)));
        assert!(installed(&home.join("Applications").join(exe), Some(home)));
        assert!(!installed(
            &Path::new("/ApplicationsOld").join(exe),
            Some(home)
        ));
        assert!(!installed(&home.join("Downloads").join(exe), Some(home)));
        assert!(!installed(
            Path::new("/tmp/target/debug/minicode-widget"),
            None
        ));
    }
}
