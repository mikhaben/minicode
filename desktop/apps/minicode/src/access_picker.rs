use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, Role, StatefulInteractiveElement, Styled, Transformation,
    Window, div, percentage, prelude::FluentBuilder, px, svg,
};
use minicode_app_client::rules::labels::{RUNTIME_MODES, runtime_mode_hint, runtime_mode_label};
use minicode_connection::minicode_protocol::sessions::RuntimeMode;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, TracksButton, minicode_outline};
use minicode_ui::icon::{Glyph, HugeIcon, Icon};
use minicode_ui::menu::picker::{PickerOption, picker_option, picker_panel};
use minicode_ui::popover::{Align, Side};
use minicode_ui::theme::theme;
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{PX_11, PX_12, TextStep, TypeScaled};
use minicode_ui::{Anchor, AnchorSlot, PopoverOptions};

pub const ACCESS_PICKER: &str = "access-picker";
pub const ACCESS_MENU: &str = "access-picker-menu";
pub const ACCESS_NOTE: &str = "access-picker-note";
pub const NEXT_TURN_NOTE: &str =
    "Access changes apply to the next turn. Stop and resend to apply them now.";
const NEXT_TURN_HINT: &str = " Changes apply to the next turn.";
const MENU_WIDTH: f32 = 272.;
const MENU_PAD: f32 = 4.;
const TRIGGER_HEIGHT: f32 = 26.;
const TRIGGER_MAX: f32 = 208.;
const TRIGGER_GAP: f32 = 4.;
const TRIGGER_PAD: f32 = 6.;
const TRIGGER_ICON: f32 = 14.;
const TRIGGER_TEXT: TextStep = PX_11;
const CHEVRON: f32 = 12.;
const HALF_TURN: f32 = 0.5;
const ROW_PAD: f32 = 8.;
const HINT_TEXT: TextStep = PX_11;
const HINT_LINE: f32 = 16.;
const NOTE_PAD_Y: f32 = 6.;
const PLAIN_HEIGHT: f32 = 24.;
const PLAIN_GAP: f32 = 6.;
const PLAIN_ICON: f32 = 13.;
const PLAIN_TEXT: TextStep = PX_12;

pub fn mode_icon(mode: RuntimeMode) -> HugeIcon {
    match mode {
        RuntimeMode::Supervised | RuntimeMode::Unknown => HugeIcon::Lock,
        RuntimeMode::AutoAcceptEdits => HugeIcon::Pencil,
        RuntimeMode::Auto => HugeIcon::Sparkles,
        RuntimeMode::FullAccess => HugeIcon::Shield,
    }
}

pub fn mode_ink(mode: RuntimeMode, ink: Hsla, theme: &Theme) -> Hsla {
    if mode == RuntimeMode::FullAccess {
        theme.needs
    } else {
        ink
    }
}

fn mode_index(mode: RuntimeMode) -> usize {
    RUNTIME_MODES
        .iter()
        .position(|known| *known == mode)
        .unwrap_or(0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessPicked(pub RuntimeMode);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlainLabels {
    FullAccessOnly,
    All,
    IconsOnly,
}

impl PlainLabels {
    pub(crate) fn composer(compact: bool) -> Self {
        if compact { Self::IconsOnly } else { Self::All }
    }
}

pub struct AccessPicker {
    value: RuntimeMode,
    busy: bool,
    locked: bool,
    open: bool,
    active: usize,
    activity: minicode_ui::menu::picker::PickerActivity,
    focus: FocusHandle,
    trigger: minicode_ui::focus::ButtonFocus,
    restore: Option<FocusHandle>,
    anchor: AnchorSlot,
    plain: Option<PlainLabels>,
}

impl EventEmitter<AccessPicked> for AccessPicker {}

impl Focusable for AccessPicker {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl AccessPicker {
    pub fn new(value: RuntimeMode, restore: Option<FocusHandle>, cx: &mut Context<Self>) -> Self {
        Self {
            value,
            busy: false,
            locked: false,
            open: false,
            active: mode_index(value),
            activity: Default::default(),
            focus: cx.focus_handle(),
            trigger: minicode_ui::focus::ButtonFocus::new(cx),
            restore,
            anchor: AnchorSlot::default(),
            plain: None,
        }
    }

    pub(crate) fn set_plain(&mut self, labels: PlainLabels) {
        self.plain = Some(labels);
    }

    pub fn value(&self) -> RuntimeMode {
        self.value
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn set(&mut self, value: RuntimeMode, busy: bool, cx: &mut Context<Self>) {
        if self.value != value || self.busy != busy {
            if self.open && self.value != value {
                self.active = mode_index(value);
            }
            self.value = value;
            self.busy = busy;
            cx.notify();
        }
    }

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked {
            return;
        }
        if self.open {
            self.dismiss(true, window, cx);
            return;
        }
        self.open = true;
        self.active = mode_index(self.value);
        if self.plain.is_some() {
            self.trigger.focus(window, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn dismiss(&mut self, restore: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        if restore && let Some(focus) = &self.restore {
            window.focus(focus, cx);
        }
        cx.notify();
    }

    fn pick(&mut self, mode: RuntimeMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked {
            return;
        }
        cx.emit(AccessPicked(mode));
        self.dismiss(true, window, cx);
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        match event.keystroke.key.as_str() {
            "down" => {
                self.activity.navigation();
                self.active = (self.active + 1).min(RUNTIME_MODES.len() - 1);
            }
            "up" => {
                self.activity.navigation();
                self.active = self.active.saturating_sub(1);
            }
            "enter" => {
                if let Some(mode) = RUNTIME_MODES.get(self.active).copied() {
                    self.pick(mode, window, cx);
                }
            }
            "escape" if self.plain.is_some() => {
                self.open = false;
                self.trigger.focus(window, cx);
            }
            "escape" => self.dismiss(true, window, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub fn set_locked(&mut self, locked: bool, cx: &mut Context<Self>) {
        if self.locked != locked {
            self.locked = locked;
            if locked {
                self.open = false;
            }
            cx.notify();
        }
    }

    fn render_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let weak = cx.entity().downgrade();
        let rows = RUNTIME_MODES.iter().enumerate().map(|(index, mode)| {
            let mode = *mode;
            let picked = mode == self.value;
            let lit = self.activity.lit(index == self.active);
            let id = format!("access-mode-{}", runtime_mode_label(mode));
            picker_option(
                ("access-mode", index),
                Role::ListBoxOption,
                PickerOption {
                    icon: mode_icon(mode).into(),
                    icon_ink: mode_ink(mode, theme.text_secondary, theme),
                    label: runtime_mode_label(mode).into(),
                    label_ink: if picked {
                        mode_ink(mode, theme.text, theme)
                    } else {
                        theme.text
                    },
                    detail: Some(runtime_mode_hint(mode).into()),
                    checked: picked,
                    state: lit,
                },
                theme,
            )
            .debug_selector(move || id.clone())
            .on_hover(cx.listener(move |picker, hovered: &bool, _, cx| {
                if *hovered && (picker.activity.pointer() || picker.active != index) {
                    picker.active = index;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |picker, _, window, cx| picker.pick(mode, window, cx)))
        });
        let note = self.busy.then(|| {
            div()
                .debug_selector(|| ACCESS_NOTE.to_owned())
                .px(px(ROW_PAD))
                .py(px(NOTE_PAD_Y))
                .text_step(HINT_TEXT)
                .line_height(px(HINT_LINE))
                .text_color(theme.text_tertiary)
                .child(NEXT_TURN_NOTE)
        });
        minicode_ui::menu::picker::picker_popover(ACCESS_MENU, Anchor::Slot(self.anchor.clone()))
            .options(PopoverOptions {
                side: Side::Top,
                align: Align::Start,
                viewport_margin: px(MENU_PAD),
                width: Some(px(MENU_WIDTH)),
                ..PopoverOptions::default()
            })
            .keep_on_escape()
            .on_dismiss(move |_, window, cx| {
                let _ = weak.update(cx, |picker, cx| picker.dismiss(false, window, cx));
            })
            .child(
                picker_panel()
                    .id("access-picker-list")
                    .debug_selector(|| ACCESS_MENU.to_owned())
                    .named(Role::ListBox, "Access")
                    .children(rows)
                    .children(note),
            )
    }
}

impl AccessPicker {
    fn render_plain(
        &self,
        labels: PlainLabels,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let value = self.value;
        let full = value == RuntimeMode::FullAccess;
        let ink = if self.locked {
            theme.text_faint
        } else if full {
            theme.needs
        } else if self.open {
            theme.text
        } else {
            crate::composer::plain_ink(theme)
        };
        let hover_ink = if full {
            theme.needs
        } else {
            theme.text_secondary
        };
        let hover_fill = theme.fill_hover;
        let outline = minicode_outline(theme);
        let label = format!("Access: {}", runtime_mode_label(value));
        div()
            .id(ACCESS_PICKER)
            .debug_selector(|| ACCESS_PICKER.to_owned())
            .group(ACCESS_PICKER)
            .relative()
            .flex()
            .flex_none()
            .h(px(PLAIN_HEIGHT))
            .items_center()
            .gap(px(PLAIN_GAP))
            .px(px(TRIGGER_PAD))
            .rounded(RADIUS_DESKTOP.sm)
            .text_step(PLAIN_TEXT)
            .text_color(ink)
            .named(
                if self.locked {
                    Role::Status
                } else {
                    Role::Button
                },
                label.clone(),
            )
            .tooltip(tooltip(label.clone()))
            .when(!self.locked, |trigger| {
                trigger
                    .when(self.open, |trigger| trigger.bg(theme.fill_hover))
                    .hover(move |trigger| trigger.bg(hover_fill).text_color(hover_ink))
                    .track_button(&self.trigger)
                    .focus_visible(move |style| {
                        style.outline(outline.width, outline.offset, outline.color)
                    })
                    .children(minicode_ui::locator::locator(
                        cx,
                        minicode_ui::locator::Target::Press,
                        Some(ACCESS_PICKER.into()),
                        label.into(),
                    ))
                    .on_click(cx.listener(|picker, event, window, cx| {
                        picker.activity.from_click(event);
                        picker.toggle(window, cx);
                    }))
            })
            .child(self.anchor.probe())
            .child(
                Icon::new(mode_icon(value), px(PLAIN_ICON), ink)
                    .group_hover_color(ACCESS_PICKER, hover_ink),
            )
            .when(
                labels == PlainLabels::All || (full && labels == PlainLabels::FullAccessOnly),
                |trigger| {
                    trigger.child(
                        div()
                            .debug_selector(|| "access-picker-label".into())
                            .child(runtime_mode_label(value)),
                    )
                },
            )
    }

    pub(crate) fn render_footer(
        &self,
        labels: PlainLabels,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .capture_key_down(cx.listener(Self::key))
            .flex()
            .flex_none()
            .child(self.render_plain(labels, theme, cx))
            .children(self.open.then(|| self.render_menu(theme, cx)))
    }
}

impl Render for AccessPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        if let Some(labels) = self.plain {
            return self.render_footer(labels, &theme, cx);
        }
        let value = self.value;
        let hint = format!(
            "{}{}",
            runtime_mode_hint(value),
            if self.busy { NEXT_TURN_HINT } else { "" }
        );
        let chevron = Glyph::from(HugeIcon::ChevronDown);
        let open = self.open;
        let hover = theme.fill_strong;
        let trigger = div()
            .id(ACCESS_PICKER)
            .debug_selector(|| ACCESS_PICKER.to_owned())
            .relative()
            .flex()
            .flex_none()
            .max_w(px(TRIGGER_MAX))
            .h(px(TRIGGER_HEIGHT))
            .items_center()
            .gap(px(TRIGGER_GAP))
            .px(px(TRIGGER_PAD))
            .rounded(RADIUS_DESKTOP.sm)
            .bg(theme.fill_control)
            .text_color(theme.text)
            .cursor_pointer()
            .reachable(minicode_outline(&theme))
            .named(Role::Button, runtime_mode_label(value))
            .children(minicode_ui::locator::locator(
                cx,
                minicode_ui::locator::Target::Press,
                Some(ACCESS_PICKER.into()),
                runtime_mode_label(value).into(),
            ))
            .tooltip(tooltip(hint))
            .when(!open, |trigger| {
                trigger.hover(move |trigger| trigger.bg(hover))
            })
            .on_click(cx.listener(|picker, event, window, cx| {
                picker.activity.from_click(event);
                picker.toggle(window, cx);
            }))
            .child(self.anchor.probe())
            .child(Icon::new(
                mode_icon(value),
                px(TRIGGER_ICON),
                mode_ink(value, theme.text, &theme),
            ))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_step(TRIGGER_TEXT)
                    .child(runtime_mode_label(value)),
            )
            .child(
                svg()
                    .path(chevron.asset_path(chevron.default_stroke()))
                    .size(px(CHEVRON))
                    .flex_none()
                    .text_color(theme.text_tertiary)
                    .with_transformation(Transformation::rotate(percentage(if open {
                        HALF_TURN
                    } else {
                        0.
                    }))),
            );
        div()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::key))
            .flex()
            .flex_none()
            .child(trigger)
            .children(open.then(|| self.render_menu(&theme, cx)))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
    use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

    use super::*;

    struct Host {
        picker: Entity<AccessPicker>,
        field: FocusHandle,
        picked: Vec<RuntimeMode>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .flex_col()
                .justify_end()
                .child(div().track_focus(&self.field).h(px(20.)))
                .child(self.picker.clone())
        }
    }

    fn open_on(
        value: RuntimeMode,
        cx: &mut TestAppContext,
    ) -> (Entity<Host>, &mut VisualTestContext) {
        cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
        let (host, cx) = cx.add_window_view(|_, cx| {
            let field = cx.focus_handle();
            let restore = field.clone();
            let picker = cx.new(|cx| AccessPicker::new(value, Some(restore), cx));
            cx.subscribe(&picker, |host: &mut Host, _, AccessPicked(mode), _| {
                host.picked.push(*mode)
            })
            .detach();
            Host {
                picker,
                field,
                picked: Vec::new(),
            }
        });
        host.update_in(cx, |host, window, cx| {
            window.focus(&host.field, cx);
            host.picker
                .update(cx, |picker, cx| picker.toggle(window, cx));
        });
        cx.run_until_parked();
        (host, cx)
    }

    fn state(host: &Entity<Host>, cx: &mut VisualTestContext) -> (bool, bool, Vec<RuntimeMode>) {
        host.update_in(cx, |host, window, cx| {
            (
                host.picker.read(cx).is_open(),
                host.field.is_focused(window),
                host.picked.clone(),
            )
        })
    }

    #[gpui::test]
    fn the_arrows_start_at_the_current_mode_and_enter_picks_then_returns_focus(
        cx: &mut TestAppContext,
    ) {
        let (host, cx) = open_on(RuntimeMode::Auto, cx);
        assert!(cx.debug_bounds(ACCESS_MENU).is_some());
        cx.simulate_keystrokes("down enter");
        assert_eq!(
            state(&host, cx),
            (false, true, vec![RuntimeMode::FullAccess])
        );
    }

    #[gpui::test]
    fn access_menu_padding_insets_rows_not_viewport_edges(cx: &mut TestAppContext) {
        let (_host, cx) = open_on(RuntimeMode::Supervised, cx);
        let menu = cx.debug_bounds(ACCESS_MENU).expect("access menu");
        let row = cx
            .debug_bounds("access-mode-Supervised")
            .expect("first access row");
        assert_eq!(row.left() - menu.left(), px(4.));
        assert_eq!(row.top() - menu.top(), px(4.));
        assert_eq!(menu.size.width - row.size.width, px(8.));
    }

    #[gpui::test]
    fn an_open_menu_tracks_a_changed_mode_before_enter(cx: &mut TestAppContext) {
        let (host, cx) = open_on(RuntimeMode::Supervised, cx);
        host.update(cx, |host, cx| {
            host.picker
                .update(cx, |picker, cx| picker.set(RuntimeMode::Auto, true, cx));
        });
        cx.simulate_keystrokes("enter");
        assert_eq!(state(&host, cx), (false, true, vec![RuntimeMode::Auto]));
    }

    #[gpui::test]
    fn escape_closes_the_menu_without_a_change_and_returns_focus(cx: &mut TestAppContext) {
        let (host, cx) = open_on(RuntimeMode::Supervised, cx);
        cx.simulate_keystrokes("up escape");
        assert_eq!(state(&host, cx), (false, true, vec![]));
        assert!(cx.debug_bounds(ACCESS_MENU).is_none());
    }
}
