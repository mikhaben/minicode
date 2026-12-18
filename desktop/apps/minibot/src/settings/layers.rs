use gpui::{App, Context, Entity};

use super::Settings;
use super::archives::Archives;
use super::engine::Engine;
use super::session::SettingsSession;
use crate::accounts::Accounts;
use crate::machines::MachinesPage;
use crate::routines::Routines;

enum PageLayer {
    Machines(Entity<MachinesPage>),
    Accounts(Entity<Accounts>),
    Routines(Entity<Routines>),
    Archives(Entity<Archives>),
    Engine(Entity<Engine>),
}

fn page_layer(settings: &Entity<Settings>, cx: &App) -> Option<PageLayer> {
    let settings = settings.read(cx);
    let view = settings.pages.get(&settings.page)?.clone();
    let view = match view.downcast::<MachinesPage>() {
        Ok(page) => return Some(PageLayer::Machines(page)),
        Err(view) => view,
    };
    let view = match view.downcast::<Accounts>() {
        Ok(page) => return Some(PageLayer::Accounts(page)),
        Err(view) => view,
    };
    let view = match view.downcast::<Routines>() {
        Ok(page) => return Some(PageLayer::Routines(page)),
        Err(view) => view,
    };
    let view = match view.downcast::<Archives>() {
        Ok(page) => return Some(PageLayer::Archives(page)),
        Err(view) => view,
    };
    view.downcast::<Engine>().ok().map(PageLayer::Engine)
}

pub fn page_dialog_open(settings: &Entity<Settings>, cx: &App) -> bool {
    match page_layer(settings, cx) {
        Some(PageLayer::Machines(page)) => page.read(cx).dialog.is_some(),
        Some(PageLayer::Accounts(page)) => page.read(cx).dialog().is_some(),
        Some(PageLayer::Routines(page)) => page.read(cx).has_dialog(),
        Some(PageLayer::Archives(page)) => page.read(cx).dialog.is_some(),
        Some(PageLayer::Engine(page)) => page.read(cx).layer_open(cx),
        None => false,
    }
}

pub fn dismiss_page_dialog(settings: &Entity<Settings>, cx: &mut App) -> bool {
    match page_layer(settings, cx) {
        Some(PageLayer::Machines(page)) => page.update(cx, |page, cx| page.dismiss_dialog(cx)),
        Some(PageLayer::Accounts(page)) => page.update(cx, |page, cx| page.dismiss_dialog(cx)),
        Some(PageLayer::Routines(page)) => page.update(cx, |page, cx| page.dismiss_dialog(cx)),
        Some(PageLayer::Archives(page)) => page.update(cx, |page, cx| page.dismiss_dialog(cx)),
        Some(PageLayer::Engine(page)) => page.update(cx, |page, cx| page.dismiss_dialog(cx)),
        None => false,
    }
}

impl SettingsSession {
    pub fn dismiss_top(&mut self, cx: &mut Context<Self>) -> bool {
        dismiss_page_dialog(&self.settings, cx)
    }
}
