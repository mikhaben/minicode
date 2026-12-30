use std::rc::Rc;

use gpui::{App, Global};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiSound {
    Scan,
}

type UiSoundHook = Rc<dyn Fn(UiSound, &App) -> bool>;

struct UiSoundPlayer(UiSoundHook);

impl Global for UiSoundPlayer {}

pub fn install_ui_sound_player(hook: impl Fn(UiSound, &App) -> bool + 'static, cx: &mut App) {
    cx.set_global(UiSoundPlayer(Rc::new(hook)));
}

pub fn has_ui_sound_player(cx: &App) -> bool {
    cx.has_global::<UiSoundPlayer>()
}

pub fn play_ui_sound(sound: UiSound, cx: &App) -> bool {
    let Some(hook) = cx
        .try_global::<UiSoundPlayer>()
        .map(|global| global.0.clone())
    else {
        tracing::error!(
            event = "sound.missing_ui_sound_player",
            "ui sound player hook was not registered"
        );
        debug_assert!(false, "ui sound player hook was not registered");
        return false;
    };
    hook(sound, cx)
}
