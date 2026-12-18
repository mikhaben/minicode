use gpui::{App, AppContext as _, Context, Div, Entity, ExternalPaths, IntoElement};
use minicode_connection::machines::MachineId;
use minicode_ui::drop_light::{DropLight, Palette, Payload, Target};

use super::Composer;
use crate::composer_files;
use crate::files::row_drag::DraggedFile;
use crate::question_form::QuestionForm;

pub(crate) fn new(cx: &mut App) -> Entity<DropLight> {
    cx.new(|_| DropLight::new(|cx| Palette::minicode(minicode_ui::theme(cx))))
}

pub(crate) trait DropHost: 'static + Sized {
    fn drop_light(&self) -> &Entity<DropLight>;
    fn drop_composer(&self) -> &Entity<Composer>;

    fn drop_answer(&self, _: &App) -> Option<Entity<QuestionForm>> {
        None
    }

    fn takes_files(&self, cx: &App) -> bool {
        self.drop_composer().read(cx).takes_file_drop(cx)
    }
}

impl Composer {
    pub(crate) fn host_file_drops(&mut self) {
        self.file_drops_hosted = true;
    }

    pub(crate) fn takes_file_drop(&self, cx: &App) -> bool {
        !self.actions_locked()
            && self.in_composer_queue_input(cx).is_none()
            && !self.queued_editing(cx)
    }
}

pub(crate) fn zone<V: DropHost>(
    host: &V,
    area: Div,
    content: impl IntoElement,
    cx: &Context<V>,
) -> Div {
    let view = cx.weak_entity();
    let can_attach = move |cx: &App| {
        view.upgrade()
            .is_some_and(|view| view.read(cx).takes_files(cx))
    };
    let local = host.drop_composer().read(cx).machine.id == MachineId::local();
    let view = cx.weak_entity();
    let row_view = view.clone();
    Target::new(area, host.drop_light(), host.takes_files(cx))
        .route(
            can_attach.clone(),
            move |paths: &ExternalPaths, _| {
                Payload::from_files(&composer_files::dropped_files(paths), local)
            },
            move |paths, cx| {
                if let Some(view) = view.upgrade() {
                    if let Some(answer) = view.read(cx).drop_answer(cx) {
                        answer.update(cx, |answer, cx| answer.drop_paths(paths, cx));
                    } else {
                        let composer = view.read(cx).drop_composer().clone();
                        composer.update(cx, |composer, cx| composer.drop_paths(paths, cx));
                    }
                }
            },
        )
        .route(
            can_attach,
            |file: &DraggedFile, _| Some(Payload::allowed(file.name.clone())),
            move |file, cx| {
                if let Some(view) = row_view.upgrade() {
                    if let Some(answer) = view.read(cx).drop_answer(cx) {
                        answer.update(cx, |answer, cx| answer.drop_row(file, cx));
                    } else {
                        let composer = view.read(cx).drop_composer().clone();
                        composer.update(cx, |composer, cx| composer.drop_row(file, cx));
                    }
                }
            },
        )
        .content(content)
}
