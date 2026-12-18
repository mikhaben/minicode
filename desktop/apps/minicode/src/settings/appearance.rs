use gpui::{App, Context, Entity, Global, Render, Role, Subscription, Window, div, prelude::*, px};
use minicode_app_client::rules::{appearance_prefs as rules, ui_scale};
use minicode_theme::{ACCENT_PRESETS, Appearance, DEFAULT_APPEARANCE, Rgb, derive_theme};
use minicode_ui::controls::{
    CustomSwatch, Segmented, SegmentedLook, Select, SelectLook, SettingsGroup, SettingsLook,
    SettingsPage, SettingsRow, Slider, SliderLook, SwatchLook, Swatches, Toggle, ToggleLook,
};
use minicode_ui::focus::ButtonStop;
use minicode_ui::{
    FieldColors, OrbColors, OrbFamily, OrbPalette, OrbPaletteMode, OrbPaletteStyle,
    OrbStatusColors, OrbStyle, theme,
};
use serde::{Deserialize, Serialize};

use super::PreferencesStore;
use super::background::{BackgroundPreview, sync};
use super::color_picker::{ColorPicker, Picked};
use super::remaining::local::{self, Local};
use crate::device::DeviceSettings;
use minicode_ui::a11y::Named;
use minicode_ui::popover::{Align, Anchor, AnchorSlot, PopoverOptions};
use minicode_ui::type_scale::{PX_12, TypeScaled};

pub const STORAGE_KEY: &str = "minicode.appearance";
pub const TASKS_PLACEMENT: &str = "Tasks and sticky notes";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Preferences {
    pub hue: u16,
    pub saturation: u8,
    pub lightness: u8,
    pub accent: Option<String>,
    pub transcript_layout: String,
    pub transcript_anchor: bool,
    pub show_changes_card: bool,
    pub tasks_placement: String,
    pub background_path: String,
    pub background_scope: String,
    pub background_effect: String,
    pub empty_opacity: f32,
    pub session_opacity: f32,
    pub sidebar_opacity: f32,
    pub blur: u8,
    pub body_glass: bool,
    pub ui_scale: f32,
    pub show_excluded_files: bool,
    pub clock: String,
    pub orb_style: String,
    pub orb_palette: String,
    pub orb_status_colors: String,
    pub vivid_status: bool,
    pub sessions_in: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionsIn {
    Rail,
    Explorer,
}

pub const SESSIONS_IN_RAIL: &str = "rail";
pub const SESSIONS_IN_EXPLORER: &str = "explorer";

pub fn sessions_in(cx: &App) -> SessionsIn {
    match cx.try_global::<Preferences>() {
        Some(prefs) if prefs.sessions_in == SESSIONS_IN_EXPLORER => SessionsIn::Explorer,
        _ => SessionsIn::Rail,
    }
}

#[cfg(test)]
pub fn lay_out_sessions_in(sessions_in: &str, cx: &mut App) {
    let mut prefs = cx.try_global::<Preferences>().cloned().unwrap_or_default();
    prefs.sessions_in = sessions_in.to_owned();
    cx.set_global(prefs);
    cx.refresh_windows();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TasksPlacement {
    Docked,
    Floating,
}

pub const TASKS_DOCKED: &str = "docked";
pub const TASKS_FLOATING: &str = "floating";

pub fn tasks_placement(cx: &App) -> TasksPlacement {
    match cx.try_global::<Preferences>() {
        Some(prefs) if prefs.tasks_placement == TASKS_FLOATING => TasksPlacement::Floating,
        _ => TasksPlacement::Docked,
    }
}

pub fn vivid_status(cx: &App) -> bool {
    cx.try_global::<Preferences>()
        .is_some_and(|prefs| prefs.vivid_status)
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            hue: DEFAULT_APPEARANCE.hue,
            saturation: DEFAULT_APPEARANCE.saturation,
            lightness: DEFAULT_APPEARANCE.lightness,
            accent: None,
            transcript_layout: "chat".into(),
            transcript_anchor: true,
            show_changes_card: true,
            tasks_placement: TASKS_DOCKED.into(),
            background_path: String::new(),
            background_scope: "all".into(),
            background_effect: "none".into(),
            empty_opacity: 0.24,
            session_opacity: 0.24,
            sidebar_opacity: 0.85,
            blur: 24,
            body_glass: cfg!(target_os = "macos"),
            ui_scale: 1.,
            show_excluded_files: false,
            clock: "system".into(),
            orb_style: OrbFamily::default().name().into(),
            orb_palette: OrbPaletteMode::default().name().into(),
            orb_status_colors: OrbStatusColors::default().name().into(),
            vivid_status: false,
            sessions_in: SESSIONS_IN_RAIL.into(),
        }
    }
}

impl Preferences {
    pub fn load(settings: &DeviceSettings) -> Result<Self, String> {
        let value: Self = settings
            .get(STORAGE_KEY)
            .map(serde_json::from_str)
            .transpose()
            .map_err(|error| format!("Cannot read appearance settings: {error}"))?
            .unwrap_or_default();
        Ok(value.normalized())
    }

    pub fn normalized(mut self) -> Self {
        let tint = self.tint().clamped();
        self.hue = tint.hue;
        self.saturation = tint.saturation;
        self.lightness = tint.lightness;
        self.accent = self.accent.filter(|color| Rgb::parse(color).is_some());
        self.transcript_layout = enum_name(rules::parse_transcript_layout(Some(
            &self.transcript_layout,
        )));
        self.background_scope = enum_name(rules::parse_chat_background_scope(Some(
            &self.background_scope,
        )));
        self.background_effect = enum_name(rules::parse_new_thread_background_effect(Some(
            &self.background_effect,
        )));
        if !["system", "12h", "24h"].contains(&self.clock.as_str()) {
            self.clock = "system".into();
        }
        if OrbFamily::from_name(&self.orb_style).is_none() {
            self.orb_style = OrbFamily::default().name().into();
        }
        if OrbPaletteMode::from_name(&self.orb_palette).is_none() {
            self.orb_palette = OrbPaletteMode::default().name().into();
        }
        if OrbStatusColors::from_name(&self.orb_status_colors).is_none() {
            self.orb_status_colors = OrbStatusColors::default().name().into();
        }
        if ![TASKS_DOCKED, TASKS_FLOATING].contains(&self.tasks_placement.as_str()) {
            self.tasks_placement = TASKS_DOCKED.into();
        }
        if ![SESSIONS_IN_RAIL, SESSIONS_IN_EXPLORER].contains(&self.sessions_in.as_str()) {
            self.sessions_in = SESSIONS_IN_RAIL.into();
        }
        self.ui_scale = normalize_scale(self.ui_scale);
        self.empty_opacity = rules::normalize_chat_background_opacity(
            Some(f64::from(self.empty_opacity)).filter(|value| value.is_finite()),
        ) as f32;
        self.session_opacity = rules::normalize_chat_background_opacity(
            Some(f64::from(self.session_opacity)).filter(|value| value.is_finite()),
        ) as f32;
        self.sidebar_opacity = rules::normalize_sidebar_opacity(
            Some(f64::from(self.sidebar_opacity)).filter(|value| value.is_finite()),
        ) as f32;
        self.blur = rules::normalize_sidebar_blur(Some(f64::from(self.blur))) as u8;
        self
    }

    pub fn tint(&self) -> Appearance {
        Appearance {
            hue: self.hue,
            saturation: self.saturation,
            lightness: self.lightness,
            accent: self.accent.as_deref().and_then(Rgb::parse),
        }
    }

    pub fn save(&self, settings: &mut DeviceSettings) -> Result<(), String> {
        Ok(settings.set(
            STORAGE_KEY,
            &serde_json::to_string(self).map_err(|error| error.to_string())?,
        )?)
    }

    pub fn orb_palette_config(&self, ground: gpui::Rgba) -> OrbPalette {
        let accent = self
            .accent
            .as_deref()
            .and_then(Rgb::parse)
            .map(|rgb| gpui::Rgba {
                r: f32::from(rgb.r) / 255.,
                g: f32::from(rgb.g) / 255.,
                b: f32::from(rgb.b) / 255.,
                a: 1.,
            });
        OrbPalette::new(
            OrbPaletteMode::from_name(&self.orb_palette).unwrap_or_default(),
            OrbStatusColors::from_name(&self.orb_status_colors).unwrap_or_default(),
            OrbColors::from_accent(accent, ground),
        )
    }

    pub fn apply(&self, cx: &mut App) {
        let previous = cx.try_global::<Preferences>().cloned();
        if previous.as_ref() == Some(self) {
            return;
        }
        let glass_before = previous.is_some().then(|| crate::glass::window_glass(cx));
        let theme = derive_theme(&self.tint());
        set_if_changed(FieldColors::minicode(&theme), cx);
        set_if_changed(theme, cx);
        set_if_changed(
            OrbStyle(OrbFamily::from_name(&self.orb_style).unwrap_or_default()),
            cx,
        );
        set_if_changed(
            OrbPaletteStyle(self.orb_palette_config(theme.bg.to_rgb())),
            cx,
        );
        cx.set_global(self.clone());
        minicode_ui::redraw::redraw_windows(cx);
        let zoom = self.ui_scale;
        let glass = crate::glass::window_glass(cx);
        let glass_changed = glass_before != Some(glass);
        cx.defer(move |cx| {
            for window in cx.windows() {
                let _ = window.update(cx, |_, window, cx| {
                    window.set_content_zoom(zoom, cx);
                    if glass_changed {
                        #[cfg(test)]
                        gpui::frame_stats::count("window glass applied");
                        crate::glass::apply_window(window, glass);
                    }
                });
            }
        });
    }
}

impl Global for Preferences {}

fn set_if_changed<G: Global + PartialEq>(value: G, cx: &mut App) {
    if cx.try_global::<G>() != Some(&value) {
        cx.set_global(value);
    }
}

pub fn opaque_body(cx: &App) -> bool {
    cx.try_global::<Preferences>()
        .is_some_and(|prefs| !prefs.body_glass)
}

#[cfg(test)]
#[path = "appearance_tests.rs"]
mod tests;

fn accent_rgb(prefs: &Preferences) -> u32 {
    let accent = prefs
        .tint()
        .accent
        .or(ACCENT_PRESETS[1].color)
        .expect("the blue accent exists");
    u32::from(accent.r) << 16 | u32::from(accent.g) << 8 | u32::from(accent.b)
}

fn enum_name(value: impl Serialize) -> String {
    serde_json::to_value(value)
        .expect("appearance choices serialize")
        .as_str()
        .expect("appearance choices are strings")
        .to_owned()
}

pub fn normalize_scale(value: f32) -> f32 {
    ui_scale::normalize_ui_scale(f64::from(value)) as f32
}

pub struct AppearancePage {
    pub prefs: Preferences,
    settings: PreferencesStore,
    pub error: Option<String>,
    photo: Option<gpui::Task<()>>,
    preview: Entity<BackgroundPreview>,
    custom: Entity<ColorPicker>,
    custom_open: bool,
    custom_anchor: AnchorSlot,
    _custom_changed: Subscription,
    pub chat: bool,
    pub(crate) reveal: super::search::Reveal,
}

impl AppearancePage {
    pub fn new(settings: PreferencesStore, cx: &mut Context<Self>) -> Self {
        let loaded = Preferences::load(&settings.borrow());
        let error = loaded.as_ref().err().cloned();
        let prefs = loaded.unwrap_or_default();
        prefs.apply(cx);
        let preview = cx.new(|_| BackgroundPreview::new());
        sync(
            &preview,
            prefs.background_path.clone(),
            &prefs.background_effect,
            cx,
        );
        let color = accent_rgb(&prefs);
        let custom = cx.new(|cx| ColorPicker::new(color, cx));
        let changed = cx.subscribe(&custom, |page: &mut Self, _, picked: &Picked, cx| {
            page.prefs.accent = Some(format!("#{:06x}", picked.0));
            page.commit(cx);
        });
        Self {
            prefs,
            settings,
            error,
            photo: None,
            preview,
            custom,
            custom_open: false,
            custom_anchor: AnchorSlot::default(),
            _custom_changed: changed,
            chat: false,
            reveal: Default::default(),
        }
    }

    pub(crate) fn toggle_custom(&mut self, cx: &mut Context<Self>) {
        self.custom_open = !self.custom_open;
        if self.custom_open {
            let color = accent_rgb(&self.prefs);
            self.custom
                .update(cx, |picker, cx| picker.set_color(color, cx));
        }
        cx.notify();
    }

    pub fn commit(&mut self, cx: &mut Context<Self>) {
        let next = self.prefs.clone().normalized();
        let saved = next.save(&mut self.settings.borrow_mut());
        match saved {
            Ok(()) => {
                self.prefs = next;
                self.prefs.apply(cx);
                sync(
                    &self.preview,
                    self.prefs.background_path.clone(),
                    &self.prefs.background_effect,
                    cx,
                );
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }

    pub fn restore_defaults(&mut self, cx: &mut Context<Self>) {
        let current = self.prefs.clone();
        self.prefs = Preferences {
            transcript_layout: current.transcript_layout.clone(),
            transcript_anchor: current.transcript_anchor,
            show_changes_card: current.show_changes_card,
            tasks_placement: current.tasks_placement.clone(),
            ..Preferences::default()
        };
        self.custom_open = false;
        self.commit(cx);
        if self.error.is_some() {
            self.prefs = current;
            cx.notify();
            return;
        }
        if let Err(error) = Local::write(&self.settings, local::DIFF_VIEWER, "editor", cx) {
            self.error = Some(error);
        }
        self.clean_photo(current.background_path, cx);
    }

    fn change<T: 'static>(
        &self,
        cx: &Context<Self>,
        set: fn(&mut Preferences, T),
    ) -> impl Fn(T, &mut Window, &mut App) + use<T> {
        let weak = cx.weak_entity();
        move |value, _, cx| {
            let _ = weak.update(cx, |page, cx| {
                set(&mut page.prefs, value);
                page.commit(cx);
            });
        }
    }

    fn slider(
        &self,
        id: &'static str,
        label: &'static str,
        value: f32,
        range: std::ops::RangeInclusive<f32>,
        set: fn(&mut Preferences, f32),
        cx: &Context<Self>,
    ) -> SettingsRow {
        self.reveal.row(
            id,
            SettingsRow::new(label),
            Slider::new(id, label, range, 1., value, SliderLook::minicode(theme(cx)))
                .display(match id {
                    "hue" => format!("{value:.0}°"),
                    "blur" => format!("{value:.0}"),
                    _ => format!("{value:.0}%"),
                })
                .on_change(self.change(cx, set)),
            cx,
        )
    }

    fn toggle(
        &self,
        id: &'static str,
        label: &'static str,
        value: bool,
        set: fn(&mut Preferences, bool),
        cx: &Context<Self>,
    ) -> SettingsRow {
        self.reveal.row(
            id,
            SettingsRow::new(label),
            Toggle::new(id, label, value, ToggleLook::minicode(theme(cx)))
                .on_change(crate::settings::with_switch_sound(self.change(cx, set))),
            cx,
        )
    }

    fn segmented(
        &self,
        id: &'static str,
        label: &'static str,
        value: &str,
        options: &[(&str, &str)],
        set: fn(&mut Preferences, String),
        cx: &Context<Self>,
    ) -> SettingsRow {
        let change = self.change(cx, set);
        self.reveal.row(
            id,
            SettingsRow::new(label),
            Segmented::new(
                id,
                label,
                options
                    .iter()
                    .map(|(value, label)| ((*value).to_owned(), (*label).into()))
                    .collect(),
                value.to_owned(),
                SegmentedLook::minicode(theme(cx)),
            )
            .on_change(move |value, window, cx| change(value.clone(), window, cx)),
            cx,
        )
    }

    fn choose_photo(&mut self, cx: &mut Context<Self>) {
        if self.photo.is_some() {
            return;
        }
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose chat background".into()),
        });
        self.photo = Some(cx.spawn(async move |page, cx| {
            let result = picked.await;
            let _ = page.update(cx, |page, cx| {
                page.photo = None;
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first() {
                            let directory = cx
                                .global::<super::runtime::SettingsRuntime>()
                                .backgrounds
                                .clone();
                            let path = path.clone();
                            let imported = cx.background_spawn(async move {
                                super::background_pixels::import_image(&path, &directory)
                            });
                            page.photo = Some(cx.spawn(async move |page, cx| {
                                let result = imported.await;
                                let _ = page.update(cx, |page, cx| {
                                    page.photo = None;
                                    match result {
                                        Ok(path) => {
                                            page.replace_photo(path, cx);
                                        }
                                        Err(error) => page.error = Some(error),
                                    }
                                    cx.notify();
                                });
                            }));
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => page.error = Some(error.to_string()),
                    Err(error) => page.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn replace_photo(&mut self, path: String, cx: &mut Context<Self>) {
        let previous = std::mem::replace(&mut self.prefs.background_path, path);
        self.commit(cx);
        let remove = if self.error.is_some() {
            std::mem::replace(&mut self.prefs.background_path, previous)
        } else {
            previous
        };
        self.clean_photo(remove, cx);
    }

    fn clean_photo(&mut self, remove: String, cx: &mut Context<Self>) {
        let directory = cx
            .global::<super::runtime::SettingsRuntime>()
            .backgrounds
            .clone();
        let cleanup = cx.background_spawn(async move {
            super::background_pixels::remove_managed_image(&remove, &directory)
        });
        self.photo = Some(cx.spawn(async move |page, cx| {
            let result = cleanup.await;
            let _ = page.update(cx, |page, cx| {
                page.photo = None;
                if let Err(error) = result {
                    page.error = Some(error);
                }
                cx.notify();
            });
        }));
    }
}

impl Render for AppearancePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let look = SettingsLook::minicode(&theme);
        let photo_busy = self.photo.is_some();
        let p = &self.prefs;
        if self.chat {
            return div()
                .child(
                    SettingsGroup::new(look)
                        .title("Transcript")
                        .description("How a conversation reads as it grows.")
                        .row(self.segmented(
                            "transcript-layout",
                            "Transcript layout",
                            &p.transcript_layout,
                            &[("full", "Full width"), ("chat", "Chat")],
                            |p, value| p.transcript_layout = value,
                            cx,
                        ).description("Full width keeps user prompts as a spanning card. Chat aligns them to the right with a max width, like a messaging app."))
                        .row(self.toggle(
                            "anchor-prompts",
                            "Anchor prompts to top",
                            p.transcript_anchor,
                            |p, value| p.transcript_anchor = value,
                            cx,
                        ).description("When you send, the new prompt sits at the top of the transcript and the reply grows into the space below. Turn this off to keep the classic layout, with the latest message resting on the composer."))
                        .row(self.toggle(
                            "changes-card",
                            "Changed files card",
                            p.show_changes_card,
                            |p, value| p.show_changes_card = value,
                            cx,
                        ).description("After a turn that edits files, list them with Undo, Keep and Review. Hidden, they stay in Changes."))
                        .row(self.segmented(
                            "tasks-placement",
                            TASKS_PLACEMENT,
                            &p.tasks_placement,
                            &[(TASKS_DOCKED, "Docked"), (TASKS_FLOATING, "Floating")],
                            |p, value| p.tasks_placement = value,
                            cx,
                        ).description("Docked shows the agent's tasks and sticky notes under the conversation. Floating keeps them behind a pill at the top right.")),
                )
                .into_any_element();
        }
        let accents = ACCENT_PRESETS
            .iter()
            .map(|preset| {
                (
                    preset
                        .color
                        .map_or(theme.text, minicode_theme::terminal_rgb),
                    format!("{}{}", preset.id[..1].to_uppercase(), &preset.id[1..]).into(),
                )
            })
            .collect();
        let selected = ACCENT_PRESETS
            .iter()
            .position(|preset| preset.color == p.tint().accent);
        let toggle = cx.weak_entity();
        let swatches = Swatches::new(
            "accent-color",
            accents,
            selected,
            SwatchLook::minicode(&theme),
        )
        .custom(CustomSwatch {
            colour: selected.is_none().then_some(theme.accent),
            open: self.custom_open,
            on_toggle: std::rc::Rc::new(move |_, cx| {
                let _ = toggle.update(cx, |page, cx| page.toggle_custom(cx));
            }),
        })
        .on_pick({
            let weak = cx.weak_entity();
            move |index, _, cx| {
                let _ = weak.update(cx, |page, cx| {
                    page.custom_open = false;
                    page.prefs.accent = ACCENT_PRESETS[index]
                        .color
                        .map(|color| format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b));
                    page.commit(cx);
                });
            }
        });
        let swatches = div()
            .relative()
            .w(px(192.))
            .child(self.custom_anchor.probe())
            .child(swatches);
        let custom = self.custom_open.then(|| {
            let weak = cx.weak_entity();
            minicode_ui::menu::picker::picker_popover(
                "custom-accent-popover",
                Anchor::Slot(self.custom_anchor.clone()),
            )
            .options(PopoverOptions {
                width: Some(px(248.)),
                align: Align::End,
                ..Default::default()
            })
            .on_dismiss(move |_, _, cx| {
                let _ = weak.update(cx, |page, cx| {
                    page.custom_open = false;
                    cx.notify();
                });
            })
            .child(self.custom.clone())
        });
        let colors = SettingsGroup::new(look)
            .title("Color")
            .description(
                "Hue and saturation tint every surface. Lightness controls the base brightness.",
            )
            .row(self.slider(
                "hue",
                "Hue",
                f32::from(p.hue),
                0. ..=360.,
                |p, v| p.hue = v as u16,
                cx,
            ).description("Base hue for accents and tinted surfaces."))
            .row(self.slider(
                "saturation",
                "Saturation",
                f32::from(p.saturation),
                0. ..=100.,
                |p, v| p.saturation = v as u8,
                cx,
            ).description("How strongly the hue tints the interface. Zero keeps it neutral."))
            .row(self.slider(
                "dark-lightness",
                "Background lightness",
                f32::from(p.lightness),
                0. ..=30.,
                |p, v| p.lightness = v as u8,
                cx,
            ).description("Base brightness of the dark theme. Lower values are darker; zero is true black."))
            .row(
                self.reveal.row(
                    "accent-color",
                    SettingsRow::new("Accent color").description("Used for the composer send button, your message bubbles and the text cursor."),
                    swatches,
                    cx,
                ),
            );
        let translucency = SettingsGroup::new(look).title("Translucency")
            .description("How much of the desktop shows through Minicode. Blur costs more to composite the higher it goes.")
            .row(self.slider("sidebar-opacity", "Sidebar opacity", p.sidebar_opacity * 100., 15. ..=100., |p, v| p.sidebar_opacity = v / 100., cx).description("Applies to the project rail and the other glass panes."))
            .row(self.slider("blur", "Blur radius", f32::from(p.blur), 1. ..=64., |p, v| p.blur = v as u8, cx).description("Background blur behind the window."))
            .row(self.toggle("main-pane-glass", "Main pane glass", p.body_glass, |p, v| p.body_glass = v, cx).description("Extend the translucent treatment to the main pane behind sessions and editors."));
        let scale_change = self.change(cx, |p, value: u32| p.ui_scale = value as f32 / 100.);
        let diff_viewer = Local::load(&self.settings).diff_viewer;
        let diff_page = cx.weak_entity();
        let diff_view = self.reveal.row(
                "diff-view",
                SettingsRow::new("Diff view")
                    .description("Editor keeps working-tree changes in the file. Unified stacks every changed file in one review, with sticky headers and collapsed unchanged lines."),
                Segmented::new(
                    "diff-view",
                    "Diff view",
                    [("editor", "Editor"), ("unified", "Unified")]
                        .into_iter()
                        .map(|(value, label)| (value.to_owned(), label.into()))
                        .collect(),
                    diff_viewer,
                    SegmentedLook::minicode(&theme),
                )
                .on_change(move |value, _, cx| {
                    let _ = diff_page.update(cx, |page, cx| {
                        page.error = Local::write(&page.settings, local::DIFF_VIEWER, value, cx).err();
                        cx.notify();
                    });
                }),
                cx,
            );
        let layout = SettingsGroup::new(look).title("Layout")
            .row(self.segmented(
                "sessions-in",
                "Sessions in",
                &p.sessions_in,
                &[(SESSIONS_IN_RAIL, "Rail"), (SESSIONS_IN_EXPLORER, "Explorer")],
                |p, v| p.sessions_in = v,
                cx,
            ))
            .row(self.reveal.row("interface-scale", SettingsRow::new("Interface scale").description("Zoom the whole interface. You can also use Ctrl+=, Ctrl+-, and Ctrl+0 (Cmd on macOS)."),
                Select::new("interface-scale", "Interface scale",
                    ui_scale::ui_scale_percents().into_iter().map(|percent| (percent, format!("{percent}%").into())).collect(),
                    (p.ui_scale * 100.).round() as u32, SelectLook::minicode(&theme))
                    .on_change(move |value, window, cx| scale_change(*value, window, cx)), cx))
            .row(self.toggle("show-excluded-files", "Show excluded files", p.show_excluded_files, |p, v| p.show_excluded_files = v, cx).description("Show files and folders Git excludes, such as build output and dependencies, in the explorer."))
            .row(diff_view);
        let display = SettingsGroup::new(look)
            .title("Display")
            .row(self.segmented(
                "clock-format",
                "Clock",
                &p.clock,
                &[("system", "System"), ("12h", "12-hour"), ("24h", "24-hour")],
                |p, v| p.clock = v,
                cx,
            ))
            .row(self.segmented(
                "orb-style",
                "Orb style",
                &p.orb_style,
                &[
                    ("dots", "Dots"),
                    ("rings", "Rings"),
                    ("lattice", "Lattice"),
                    ("matrix", "Matrix"),
                ],
                |p, v| p.orb_style = v,
                cx,
            ))
            .row(self.segmented(
                "orb-palette",
                "Orb palette",
                &p.orb_palette,
                &[
                    ("mono", "Monochrome"),
                    ("tinted", "Tinted"),
                    ("full", "Full color"),
                ],
                |p, v| p.orb_palette = v,
                cx,
            ))
            .row(self.toggle(
                "orb-status-colors",
                "Use status colors",
                p.orb_status_colors == OrbStatusColors::Special.name(),
                |p, on| {
                    p.orb_status_colors = if on {
                        OrbStatusColors::Special
                    } else {
                        OrbStatusColors::Palette
                    }
                    .name()
                    .into();
                },
                cx,
            ))
            .row(
                self.toggle(
                    "vivid-status",
                    "Vivid status",
                    p.vivid_status,
                    |p, v| p.vivid_status = v,
                    cx,
                )
                .description("Show status words like “3 working” in the session list."),
            );
        let mut background = SettingsGroup::new(look)
            .title("Chat background")
            .description("An image behind your chat panes. It stays on this device.");
        if p.background_path.is_empty() {
            background = background.child(
                div().p_4().child(
                    div()
                        .id("choose-background")
                        .relative()
                        .named(Role::Button, "Photo")
                        .children(minicode_ui::locator::locator(
                            cx,
                            if photo_busy {
                                minicode_ui::locator::Target::Surface
                            } else {
                                minicode_ui::locator::Target::Press
                            },
                            Some("choose-background".into()),
                            "Photo".into(),
                        ))
                        .when(!photo_busy, |button| button.button_stop())
                        .w_full()
                        .h(px(144.))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .rounded(minicode_theme::RADIUS_DESKTOP.md)
                        .border_1()
                        .border_color(theme.stroke_control)
                        .text_color(theme.text_faint)
                        .when(photo_busy, |button| {
                            button.opacity(minicode_theme::OPACITY.disabled)
                        })
                        .focus_visible(move |style| style.outline(px(2.), px(2.), theme.accent))
                        .when(!photo_busy, |button| {
                            button.child(minicode_ui::Icon::new(
                                minicode_ui::HugeIcon::ImagePlus,
                                px(20.),
                                theme.text_faint,
                            ))
                        })
                        .when(photo_busy, |button| {
                            button.child(minicode_ui::spinner::loader(
                                "background-photo-busy",
                                px(20.),
                                theme.text_faint,
                            ))
                        })
                        .child(div().text_step(PX_12).child("Photo"))
                        .when(!photo_busy, |button| {
                            button
                                .cursor_pointer()
                                .hover(move |style| {
                                    style.bg(theme.fill_subtle).text_color(theme.text_secondary)
                                })
                                .on_click(cx.listener(|page, _, _, cx| page.choose_photo(cx)))
                        }),
                ),
            );
        } else {
            background = background
                .child(
                    div()
                        .p_4()
                        .child(
                            div()
                                .overflow_hidden()
                                .rounded(minicode_theme::RADIUS_DESKTOP.md)
                                .border_1()
                                .border_color(theme.stroke_control)
                                .child(
                                    div()
                                        .id("chat-background-preview")
                                        .debug_selector(|| "chat-background-preview".into())
                                        .relative()
                                        .w_full()
                                        .h(px(144.))
                                        .child(
                                            div()
                                                .opacity(p.empty_opacity)
                                                .child(self.preview.clone()),
                                        )
                                        .child(
                                            div()
                                                .absolute()
                                                .bottom_2()
                                                .left_2()
                                                .text_step(minicode_ui::type_scale::PX_11)
                                                .text_color(theme.text_faint)
                                                .child(format!(
                                                    "Empty chat preview at {}%",
                                                    (p.empty_opacity * 100.).round() as u32
                                                )),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .mt_3()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .child(
                                    minicode_ui::Button::secondary("change-background", "Change")
                                        .loading(photo_busy)
                                        .on_click(
                                            cx.listener(|page, _, _, cx| page.choose_photo(cx)),
                                        ),
                                )
                                .child(
                                    minicode_ui::Button::secondary("remove-background", "Remove")
                                        .disabled(photo_busy)
                                        .danger(true)
                                        .on_click(cx.listener(|page, _, _, cx| {
                                            page.replace_photo(String::new(), cx);
                                        })),
                                ),
                        ),
                )
                .row(self.segmented(
                    "background-effect",
                    "Background effect",
                    &p.background_effect,
                    &[
                        ("none", "None"),
                        ("dither", "Dither"),
                        ("ascii", "ASCII"),
                        ("halftone", "Halftone"),
                        ("scanlines", "Scanlines"),
                        ("gradient-blur", "Haze"),
                    ],
                    |p, v| p.background_effect = v,
                    cx,
                ))
                .row(self.segmented(
                    "background-scope",
                    "Show on",
                    &p.background_scope,
                    &[("empty", "Empty only"), ("all", "All sessions")],
                    |p, v| p.background_scope = v,
                    cx,
                ))
                .row(self.slider(
                    "background-empty-strength",
                    "Strength, empty chat",
                    p.empty_opacity * 100.,
                    5. ..=65.,
                    |p, v| p.empty_opacity = v / 100.,
                    cx,
                ))
                .row(self.slider(
                    "background-session-strength",
                    "Strength, conversation",
                    p.session_opacity * 100.,
                    5. ..=65.,
                    |p, v| p.session_opacity = v / 100.,
                    cx,
                ));
        }
        SettingsPage::new("Appearance", look)
            .description("Color, translucency, layout, display and chat backgrounds.")
            .child(
                div()
                    .flex()
                    .flex_col()
                    .pt_8()
                    .gap(px(32.))
                    .child(colors)
                    .child(translucency)
                    .child(layout)
                    .child(display)
                    .child(self.reveal.control("chat-background", background, cx))
                    .children(custom)
                    .children(
                        self.error.clone().map(|error| {
                            div().text_step(PX_12).text_color(theme.failed).child(error)
                        }),
                    ),
            )
            .into_any_element()
    }
}
