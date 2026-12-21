use super::*;
use gpui::ObjectFit;
use gpui::WeakEntity;
use minicode_app_client::rules::agent_tree::AgentTreeRow;
use minicode_app_client::rules::attachments::{MAX_ATTACHMENT_BYTES, format_file_size};
use minicode_connection::minicode_protocol::auth::DeviceKind;
use minicode_connection::minicode_protocol::files::SessionFile;
use minicode_connection::minicode_protocol::sessions::{Attachment, AttachmentKind};
use minicode_ui::draft_files::DraftFile;
use minicode_ui::photos::{Decoded, FileRef, ImageLoad};
use minicode_ui::row_fill::{ROW_FILL_GROUP, row_fill};

use crate::composer::cards::card_meta;
use crate::composer_files::FROM_A_PHONE;
use crate::scope::Scope;
use crate::session_view::{file_image, image_key};
use minicode_ui::file_icon::folder_type_icon;

const TILE_GAP: f32 = 4.;
const GRID_BELOW: f32 = 12.;
const ROW_GAP: f32 = 1.;
const STATE_ICON: f32 = 16.;
const INSET: f32 = 4.;
const MARK: f32 = 18.;
const MARK_ICON: f32 = 11.;
const CHIP_HEIGHT: f32 = 20.;
const CHIP_ICON: f32 = 12.;
const META_ICON: f32 = 10.;

pub(super) struct Producer {
    title: String,
    opens: Option<String>,
}

pub(super) struct Producers<'a> {
    own: &'a str,
    scope: Scope,
    rows: &'a [AgentTreeRow],
}

impl<'a> Producers<'a> {
    pub(super) fn of(view: &'a SessionView) -> Self {
        Producers {
            own: &view.key().session_id,
            scope: Scope::of(view.row_id()),
            rows: &view.agents().tree,
        }
    }

    pub(super) fn of_session(&self, session_id: &str) -> Option<Producer> {
        if session_id == self.own {
            return None;
        }
        let row = self.rows.iter().find(|row| row.id == session_id)?;
        Some(Producer {
            title: row.title.clone(),
            opens: (!row.is_tombstone()).then(|| self.scope.id(&row.id)),
        })
    }
}

pub(super) fn producer_chip(
    key: &str,
    producer: Producer,
    on_tile: bool,
    theme: &Theme,
    view: &WeakEntity<SessionView>,
) -> AnyElement {
    let view = view.clone();
    let selector = format!("overview-producer-{key}");
    let Producer { title, opens } = producer;
    let (hover, hover_ink) = (theme.fill_strong, theme.text);
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .flex()
        .min_w_0()
        .max_w_full()
        .items_center()
        .gap(px(4.))
        .h(px(CHIP_HEIGHT))
        .pl(px(5.))
        .pr(px(7.))
        .rounded(RADIUS_DESKTOP.sm)
        .bg(if on_tile {
            theme.scrim
        } else {
            theme.fill_control
        })
        .text_step(META_TEXT)
        .text_color(theme.text_secondary)
        .child(Icon::new(HugeIcon::Bot, px(CHIP_ICON), theme.text_tertiary))
        .child(
            div()
                .min_w_0()
                .truncate()
                .when(opens.is_some(), |title| title.underline())
                .child(title.clone()),
        )
        .when_some(opens, |chip, row_id| {
            chip.named(Role::Button, format!("Open {title}"))
                .reachable(minicode_ui::focus::minicode_outline(theme))
                .cursor_pointer()
                .hover(move |style| style.bg(hover).text_color(hover_ink))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let _gone = view.update(cx, |_, cx| {
                        cx.emit(SessionEvent::OpenSession(row_id.clone()))
                    });
                })
        })
        .into_any_element()
}

enum Tile<'a> {
    Ready(&'a Decoded),
    Loading,
    Over,
    Unavailable(Option<&'a str>),
}

fn tile_of<'a>(file: &SessionFile, view: &'a SessionView) -> Tile<'a> {
    if size(file) > MAX_ATTACHMENT_BYTES {
        return Tile::Over;
    }
    if image_key(file).is_none() {
        return Tile::Unavailable(None);
    }
    match file_image(view.transcript(), file) {
        None | Some(ImageLoad::Loading) => Tile::Loading,
        Some(ImageLoad::Ready(decoded)) => Tile::Ready(decoded),
        Some(ImageLoad::Failed(error)) => Tile::Unavailable(Some(error)),
    }
}

fn size(file: &SessionFile) -> u64 {
    match (&file.image, &file.attachment) {
        (Some(image), _) => image.size,
        (None, Some(attachment)) => attachment.size,
        (None, None) => 0,
    }
}

fn name(file: &SessionFile) -> String {
    match (&file.image, &file.attachment) {
        (Some(image), _) => FileRef::of_image(image).alt,
        (None, Some(attachment)) => attachment.name.clone(),
        (None, None) => String::new(),
    }
}

fn is_image(file: &SessionFile) -> bool {
    file.image.is_some()
        || file
            .attachment
            .as_ref()
            .is_some_and(|attachment| attachment.kind == AttachmentKind::Image)
}

fn from_phone(file: &SessionFile) -> bool {
    file.attachment
        .as_ref()
        .and_then(|attachment| attachment.origin.as_ref())
        .is_some_and(|origin| origin.kind == DeviceKind::Mobile)
}

fn file_key(file: &SessionFile) -> String {
    format!("{}-{}-{}", file.session_id, file.block_id, file.index)
}

fn over_limit() -> String {
    format!("Over {}", format_file_size(MAX_ATTACHMENT_BYTES))
}

impl SessionOverview {
    pub(super) fn render_files(
        &self,
        artifacts: Option<AnyElement>,
        view: &Entity<SessionView>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let weak = view.downgrade();
        let read = view.read(cx);
        let producers = Producers::of(read);
        let mut tiles = Vec::new();
        let mut rows = Vec::new();
        for file in read.files() {
            let producer = producers.of_session(&file.session_id);
            if is_image(file) {
                tiles.push(tile(file, tile_of(file, read), producer, theme, &weak));
            } else if let Some(attachment) = &file.attachment {
                rows.push(file_row(file, attachment, producer, theme, &weak));
            }
        }
        let grid = (!tiles.is_empty()).then(|| {
            div()
                .debug_selector(|| "overview-files-grid".to_owned())
                .grid()
                .grid_cols(3)
                .gap(px(TILE_GAP))
                .children(tiles)
        });
        let below = grid.is_some();
        let listed = artifacts.is_some();
        let files = (!rows.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(ROW_GAP))
                .when(listed, |files| files.mt(px(ROW_GAP)))
                .children(rows)
        });
        let list = (listed || files.is_some()).then(|| {
            div()
                .flex()
                .flex_col()
                .when(below, |list| list.mt(px(GRID_BELOW)))
                .children(artifacts)
                .children(files)
        });
        div().flex().flex_col().children(grid).children(list)
    }
}

fn tile(
    file: &SessionFile,
    tile: Tile<'_>,
    producer: Option<Producer>,
    theme: &Theme,
    view: &WeakEntity<SessionView>,
) -> AnyElement {
    let key = file_key(file);
    let selector = format!("overview-file-{key}");
    let name = name(file);
    let frame = div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .relative()
        .w_full()
        .aspect_square()
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center()
        .rounded(RADIUS_DESKTOP.sm)
        .bg(theme.fill_subtle)
        .border_1()
        .border_color(theme.stroke_separator);
    let state = |icon: HugeIcon, lines: Vec<AnyElement>| {
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .px(px(6.))
            .text_center()
            .text_step(META_TEXT)
            .text_color(theme.text_faint)
            .child(Icon::new(icon, px(STATE_ICON), theme.text_faint))
            .children(lines)
    };
    let size = format_file_size(size(file));
    let frame = match tile {
        Tile::Ready(decoded) => {
            let opened = (file.session_id.clone(), file.block_id.clone(), file.index);
            let view = view.clone();
            frame
                .named(Role::Button, format!("Open {name} full screen"))
                .tooltip(tooltip(name))
                .reachable(minicode_ui::focus::minicode_outline(theme))
                .cursor_pointer()
                .child(
                    minicode_ui::photos::decoded_img(decoded.thumbnail())
                        .absolute()
                        .inset_0()
                        .size_full()
                        .rounded(RADIUS_DESKTOP.sm)
                        .object_fit(ObjectFit::Cover),
                )
                .on_click(move |_, window, cx| {
                    let (session_id, block_id, index) = &opened;
                    let _gone = view.update(cx, |view, cx| {
                        view.open_file((session_id.as_str(), block_id.as_str(), *index), window, cx)
                    });
                })
        }
        Tile::Loading => frame.named(Role::Image, format!("Loading {name}")),
        Tile::Over => frame
            .named(Role::Image, format!("{name}, {}", over_limit()))
            .tooltip(tooltip(format!(
                "{size} is over the {} limit.",
                format_file_size(MAX_ATTACHMENT_BYTES)
            )))
            .child(state(
                HugeIcon::CircleAlert,
                vec![
                    div().child(size).into_any_element(),
                    div()
                        .text_color(theme.failed)
                        .child(over_limit())
                        .into_any_element(),
                ],
            )),
        Tile::Unavailable(error) => frame
            .named(Role::Image, format!("{name}, unavailable"))
            .when_some(error.map(str::to_owned), |frame, error| {
                frame.tooltip(tooltip(error))
            })
            .child(state(
                HugeIcon::CircleAlert,
                vec![div().child("Unavailable").into_any_element()],
            )),
    };
    let phone = from_phone(file);
    frame
        .when(phone, |frame| {
            frame.child(
                div()
                    .id(SharedString::from(format!("overview-phone-{key}")))
                    .debug_selector({
                        let selector = format!("overview-phone-{key}");
                        move || selector.clone()
                    })
                    .named(Role::Image, FROM_A_PHONE)
                    .absolute()
                    .right(px(INSET))
                    .bottom(px(INSET))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(MARK))
                    .rounded(RADIUS_DESKTOP.xs)
                    .bg(theme.scrim)
                    .child(Icon::new(
                        HugeIcon::Smartphone,
                        px(MARK_ICON),
                        theme.text_secondary,
                    )),
            )
        })
        .when_some(producer, |frame, producer| {
            frame.child(
                div()
                    .absolute()
                    .left(px(INSET))
                    .right(px(if phone { INSET + MARK + INSET } else { INSET }))
                    .bottom(px(INSET))
                    .flex()
                    .child(producer_chip(&key, producer, true, theme, view)),
            )
        })
        .into_any_element()
}

fn file_row(
    file: &SessionFile,
    attachment: &Attachment,
    producer: Option<Producer>,
    theme: &Theme,
    view: &WeakEntity<SessionView>,
) -> AnyElement {
    let key = file_key(file);
    let selector = format!("overview-file-{key}");
    let draft = DraftFile::from_attachment(attachment.clone());
    let plays = draft.opens_as_video();
    let icon = if draft.is_folder() {
        folder_type_icon(&attachment.name, px(ICON))
    } else {
        file_type_icon(&attachment.name, px(ICON))
    };
    let meta = card_meta(&draft, None);
    let hover = theme.fill_subtle;
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap(px(10.))
        .rounded(RADIUS_DESKTOP.sm)
        .px(px(8.))
        .py(px(8.))
        .relative()
        .group(ROW_FILL_GROUP)
        .tooltip(tooltip(attachment.name.clone()))
        .when(plays, |row| {
            let (played, view) = (attachment.clone(), view.clone());
            row.named(Role::Button, format!("Play {}", attachment.name))
                .reachable(minicode_ui::focus::minicode_outline(theme))
                .cursor_pointer()
                .child(
                    row_fill()
                        .rounded(RADIUS_DESKTOP.sm)
                        .group_hover(ROW_FILL_GROUP, move |style| style.bg(hover)),
                )
                .on_click(move |_, _, cx| {
                    let _gone = view.update(cx, |view, cx| view.play_attachment(&played, cx));
                })
        })
        .child(
            div()
                .flex()
                .flex_none()
                .size(px(ARTIFACT_ICON_BOX))
                .items_center()
                .justify_center()
                .rounded(RADIUS_DESKTOP.sm)
                .bg(theme.fill_hover)
                .child(icon),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .truncate()
                        .text_step(ROW_TEXT)
                        .line_height(px(ROW_LINE))
                        .text_color(theme.text_secondary)
                        .child(attachment.name.clone()),
                )
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(3.))
                        .text_step(META_TEXT)
                        .line_height(px(META_LINE))
                        .text_color(theme.text_faint)
                        .when(from_phone(file), |meta| {
                            meta.child(
                                div()
                                    .id(SharedString::from(format!("overview-row-phone-{key}")))
                                    .flex_none()
                                    .named(Role::Image, FROM_A_PHONE)
                                    .child(Icon::new(
                                        HugeIcon::Smartphone,
                                        px(META_ICON),
                                        theme.text_faint,
                                    )),
                            )
                        })
                        .child(div().truncate().child(meta)),
                ),
        )
        .children(producer.map(|producer| producer_chip(&key, producer, false, theme, view)))
        .when(plays, |row| {
            row.child(Icon::new(HugeIcon::Play, px(ICON), theme.text_tertiary))
        })
        .into_any_element()
}
