use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    App, AppContext, Bounds, DisplayId, Entity, Focusable, Global, Pixels, Subscription, Task,
    WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, point, px,
    size,
};
use minicode_app_client::rules::app_shortcuts::QUICK_COMPOSER_COMMAND;
use minicode_app_client::rules::appearance_prefs::stored_flag;
use minicode_app_client::rules::quick_shortcut::{
    HeldModifiers, QUICK_COMPOSER_DEFAULT_SHORTCUT, QUICK_COMPOSER_ENABLED_DEFAULT,
    QUICK_COMPOSER_ENABLED_KEY, QUICK_COMPOSER_SHORTCUT_KEY, is_global_shortcut, shortcut_of_key,
    stored_quick_shortcut,
};
use minicode_connection::connectivity::{Binding, install as install_connectivity};
use minicode_platform::hotkey::{GlobalHotkey, HotkeyError, register};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::draft_files::DraftFile;

use super::{QuickComposer, QuickEvent, QuickHost};
use crate::settings::PreferencesStore;
use crate::shortcuts::Shortcuts;

pub const WIDTH: f32 = 680.;
pub const INITIAL_HEIGHT: f32 = 128.;
pub const MAX_HEIGHT: f32 = 520.;
const TOP_FRACTION: f32 = 0.22;

type Spot = (Option<DisplayId>, Bounds<Pixels>);

pub struct QuickPanel {
    composer: Entity<QuickComposer>,
    window: Option<WindowHandle<QuickComposer>>,
    connectivity: Option<Binding>,
    claims_shortcut: bool,
    hotkey: Option<(String, GlobalHotkey)>,
    presses: mpsc::UnboundedSender<()>,
    _events: Subscription,
    _closed: Subscription,
    _presses: Task<()>,
}

impl Global for QuickPanel {}

pub fn install(host: QuickHost, claims_shortcut: bool, cx: &mut App) {
    let composer = cx.new(|cx| QuickComposer::new(host, cx));
    let events = cx.subscribe(&composer, |_, event: &QuickEvent, cx| match event {
        QuickEvent::Dismiss => hide(cx),
    });
    let closed = cx.on_window_closed(|cx, id| {
        if cx
            .try_global::<QuickPanel>()
            .and_then(|panel| panel.window)
            .is_some_and(|window| window.window_id() == id)
        {
            let panel = cx.global_mut::<QuickPanel>();
            panel.window = None;
            panel.connectivity = None;
        }
    });
    let (sender, mut presses) = mpsc::unbounded::<()>();
    let listen = cx.spawn(async move |cx| {
        while presses.next().await.is_some() {
            cx.update(toggle);
        }
    });
    cx.set_global(QuickPanel {
        composer,
        window: None,
        connectivity: None,
        claims_shortcut: claims_shortcut && cfg!(target_os = "macos"),
        hotkey: None,
        presses: sender,
        _events: events,
        _closed: closed,
        _presses: listen,
    });
}

pub fn set_enabled(enabled: bool, shortcut: &str, cx: &mut App) -> Result<(), HotkeyError> {
    let Some(panel) = cx.try_global::<QuickPanel>() else {
        return Ok(());
    };
    if !panel.claims_shortcut {
        return Ok(());
    }
    if !enabled {
        cx.global_mut::<QuickPanel>().hotkey = None;
        hide(cx);
        return Ok(());
    }
    if panel
        .hotkey
        .as_ref()
        .is_some_and(|(held, _)| held == shortcut)
    {
        return Ok(());
    }
    let sender = panel.presses.clone();
    let claimed = register(shortcut, move || drop(sender.unbounded_send(())))?;
    cx.global_mut::<QuickPanel>().hotkey = Some((shortcut.to_owned(), claimed));
    Ok(())
}

pub fn apply_settings(store: &PreferencesStore, cx: &mut App) -> Result<(), String> {
    let (enabled, shortcut) = {
        let store = store.borrow();
        (
            stored_flag(store.get(QUICK_COMPOSER_ENABLED_KEY))
                .unwrap_or(QUICK_COMPOSER_ENABLED_DEFAULT),
            stored_quick_shortcut(store.get(QUICK_COMPOSER_SHORTCUT_KEY)),
        )
    };
    set_enabled(enabled, &shortcut, cx)
        .map_err(|error| format!("The quick composer shortcut is off: {error}"))
}

pub fn is_shown(cx: &App) -> bool {
    cx.try_global::<QuickPanel>()
        .is_some_and(|panel| panel.window.is_some())
}

pub fn composer(cx: &App) -> Option<Entity<QuickComposer>> {
    cx.try_global::<QuickPanel>()
        .map(|panel| panel.composer.clone())
}

pub fn has_hotkey(cx: &App) -> bool {
    cx.try_global::<QuickPanel>()
        .is_some_and(|panel| panel.hotkey.is_some())
}

pub fn toggle(cx: &mut App) {
    if is_shown(cx) {
        hide(cx);
    } else {
        show(cx);
    }
}

fn placement(cx: &App) -> Spot {
    let display = minicode_platform::pointer_display()
        .and_then(|id| cx.find_display(DisplayId::new(u64::from(id))))
        .or_else(|| cx.primary_display());
    let area = display.as_ref().map_or_else(
        || Bounds::new(point(px(0.), px(0.)), size(px(WIDTH), px(INITIAL_HEIGHT))),
        |display| display.visible_bounds(),
    );
    let origin = point(
        area.origin.x + (area.size.width - px(WIDTH)) / 2.,
        area.origin.y + area.size.height * TOP_FRACTION,
    );
    (
        display.map(|display| display.id()),
        Bounds::new(origin, size(px(WIDTH), px(INITIAL_HEIGHT))),
    )
}

pub fn show(cx: &mut App) {
    let Some(composer) = composer(cx) else {
        return;
    };
    composer.update(cx, |quick, cx| quick.shown(cx));
    let spot = placement(cx);
    present(composer, spot, cx);
}

fn present(composer: Entity<QuickComposer>, (display_id, bounds): Spot, cx: &mut App) {
    if is_shown(cx) {
        focus_panel(cx);
        return;
    }
    let root = composer.clone();
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            focus: true,
            show: true,
            kind: WindowKind::PopUp,
            is_movable: true,
            is_resizable: false,
            is_minimizable: false,
            display_id,
            window_background: WindowBackgroundAppearance::Blurred,
            ..WindowOptions::default()
        },
        move |window, cx| {
            minicode_platform::round_backdrop(window, RADIUS_DESKTOP.xl);
            if let Some(machine) = (root.read(cx).host.machine)(None, cx) {
                match install_connectivity(&machine.machines, window, cx) {
                    Ok(binding) => cx.global_mut::<QuickPanel>().connectivity = Some(binding),
                    Err(error) => eprintln!("{error}"),
                }
            }
            let prompt = root.read(cx).prompt.focus_handle(cx);
            window.focus(&prompt, cx);
            root
        },
    );
    match opened {
        Ok(handle) => cx.global_mut::<QuickPanel>().window = Some(handle),
        Err(error) => composer.update(cx, |quick, cx| {
            quick.error = Some(format!("Could not open the composer: {error}"));
            cx.notify();
        }),
    }
}

pub fn focus_panel(cx: &mut App) {
    let Some(handle) = cx.try_global::<QuickPanel>().and_then(|panel| panel.window) else {
        return;
    };
    cx.defer(move |cx| {
        let _closed = handle.update(cx, |quick, window, cx| {
            window.activate_window();
            quick.focus_prompt(window, cx);
        });
    });
}

pub fn hide(cx: &mut App) {
    if !cx.has_global::<QuickPanel>() {
        return;
    }
    if let Some(composer) = composer(cx) {
        composer.update(cx, |quick, cx| quick.close_git(cx));
    }
    let panel = cx.global_mut::<QuickPanel>();
    panel.connectivity = None;
    let Some(handle) = panel.window.take() else {
        return;
    };
    let _closed = handle.update(cx, |_, window, _| window.remove_window());
}

fn current_spot(cx: &mut App) -> Option<Spot> {
    let handle = cx.try_global::<QuickPanel>()?.window?;
    handle
        .update(cx, |_, window, cx| {
            (
                window.display(cx).map(|display| display.id()),
                window.bounds(),
            )
        })
        .ok()
}

pub fn capture_screen(cx: &mut App) -> Task<Result<Option<DraftFile>, String>> {
    let spot = current_spot(cx);
    hide(cx);
    let capture = super::screenshot::interactive(cx);
    cx.spawn(async move |cx| {
        let captured = capture.await;
        cx.update(|cx| {
            if let Some(composer) = composer(cx) {
                let spot = spot.unwrap_or_else(|| placement(cx));
                present(composer, spot, cx);
            }
        });
        captured
    })
}

pub fn record_shortcut(
    shortcuts: &Shortcuts,
    chord: &str,
    store: &PreferencesStore,
    cx: &mut App,
) -> Result<(), String> {
    let keystroke =
        gpui::Keystroke::parse(chord).map_err(|error| format!("Invalid shortcut: {error}"))?;
    if let Some(owner) = shortcuts.conflict(QUICK_COMPOSER_COMMAND, &keystroke) {
        return Err(format!("Shortcut belongs to {owner}"));
    }
    let modifiers = keystroke.modifiers;
    let held = HeldModifiers {
        command: modifiers.platform,
        control: modifiers.control,
        option: modifiers.alt,
        shift: modifiers.shift,
    };
    let next = shortcut_of_key(&keystroke.key, held)
        .filter(|next| is_global_shortcut(next))
        .ok_or_else(|| "Quick Composer needs ⌘ or Ctrl as a global hotkey".to_owned())?;
    let enabled = stored_flag(store.borrow().get(QUICK_COMPOSER_ENABLED_KEY))
        .unwrap_or(QUICK_COMPOSER_ENABLED_DEFAULT);
    if enabled {
        set_enabled(true, &next, cx).map_err(|error| error.to_string())?;
    }
    Ok(store.borrow_mut().set(QUICK_COMPOSER_SHORTCUT_KEY, &next)?)
}

pub fn reset_shortcut(store: &PreferencesStore, cx: &mut App) -> Result<(), String> {
    set_enabled(true, QUICK_COMPOSER_DEFAULT_SHORTCUT, cx).map_err(|error| error.to_string())?;
    let mut store = store.borrow_mut();
    store.set(QUICK_COMPOSER_ENABLED_KEY, "1")?;
    Ok(store.set(QUICK_COMPOSER_SHORTCUT_KEY, QUICK_COMPOSER_DEFAULT_SHORTCUT)?)
}
