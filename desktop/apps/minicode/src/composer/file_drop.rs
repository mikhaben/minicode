use gpui::{App, AppContext as _, Context, Div, Entity, ExternalPaths, IntoElement};
use minicode_connection::machines::MachineId;
use minicode_ui::drop_light::{Aim, Areas, DropLight, Palette, Payload, Target};

use super::Composer;
use crate::composer_files::{self, ADD_TO_MESSAGE};
use minicode_files::row_drag::DraggedFile;
use crate::question_form::QuestionForm;

pub(crate) fn new(cx: &mut App) -> Entity<DropLight> {
    cx.new(|_| DropLight::new(|cx| Palette::minicode(minicode_ui::theme(cx))))
}

pub(crate) const ADD_TO_ANSWER: &str = "Add to answer";

pub(crate) trait DropHost: 'static + Sized {
    fn drop_light(&self) -> &Entity<DropLight>;
    fn drop_composer(&self) -> &Entity<Composer>;

    fn drop_answer(&self, _: &App) -> Option<Entity<QuestionForm>> {
        None
    }

    fn composer_takes_files(&self, cx: &App) -> bool {
        self.drop_composer().read(cx).takes_file_drop(cx)
    }

    fn drop_areas(&self, cx: &App) -> Option<Areas> {
        match (self.drop_answer(cx), self.composer_takes_files(cx)) {
            (Some(answer), true) => Some(Areas::Two {
                top: ADD_TO_ANSWER.into(),
                bottom: ADD_TO_MESSAGE.into(),
                boundary: answer.read(cx).card_bottom(),
            }),
            (None, false) => None,
            _ => Some(Areas::One),
        }
    }

    fn drop_receiver(&self, aim: Aim, cx: &App) -> Receiver {
        self.drop_answer(cx)
            .filter(|_| aim != Aim::Bottom)
            .map_or_else(
                || Receiver::Message(self.drop_composer().clone()),
                Receiver::Answer,
            )
    }
}

pub(crate) enum Receiver {
    Answer(Entity<QuestionForm>),
    Message(Entity<Composer>),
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
    let areas = move |cx: &App| view.upgrade()?.read(cx).drop_areas(cx);
    let local = host.drop_composer().read(cx).machine.id == MachineId::local();
    let view = cx.weak_entity();
    let row_view = view.clone();
    Target::new(area, host.drop_light(), host.drop_areas(cx).is_some())
        .route_areas(
            areas.clone(),
            move |paths: &ExternalPaths, _| {
                Payload::from_files(&composer_files::dropped_files(paths), local)
            },
            move |paths, aim, cx| {
                let Some(view) = view.upgrade() else { return };
                match view.read(cx).drop_receiver(aim, cx) {
                    Receiver::Answer(form) => {
                        form.update(cx, |form, cx| form.drop_paths(paths, cx))
                    }
                    Receiver::Message(composer) => {
                        composer.update(cx, |composer, cx| composer.drop_paths(paths, cx))
                    }
                }
            },
        )
        .route_areas(
            areas,
            |file: &DraggedFile, _| Some(Payload::allowed(file.name.clone())),
            move |file, aim, cx| {
                let Some(view) = row_view.upgrade() else {
                    return;
                };
                match view.read(cx).drop_receiver(aim, cx) {
                    Receiver::Answer(form) => form.update(cx, |form, cx| form.drop_row(file, cx)),
                    Receiver::Message(composer) => {
                        composer.update(cx, |composer, cx| composer.drop_row(file, cx))
                    }
                }
            },
        )
        .content(content)
}
