use gpui::{px, size};
use minicode_theme::MiniTokens;
use minicode_ui::photos::{FilesLook, Frame};
use minicode_ui::type_scale::{PX_12, PX_13};

pub fn look(t: &MiniTokens) -> FilesLook {
    FilesLook {
        radius: t.r_sm,
        tile_radius: t.r_xs,
        frame: Frame::Ring(t.line2),
        texts: None,
        caption: None,
        fill: t.sunk,
        tile_fill: t.sunk2,
        ink: t.ink,
        ink2: t.ink2,
        ink3: t.ink3,
        reply: size(px(420.), px(300.)),
        sent: size(px(120.), px(90.)),
        sent_share: 0.7,
        gap: px(6.),
        mark_gap: px(4.),
        icon: px(18.),
        small_icon: px(15.),
        chip: size(px(230.), px(56.)),
        chip_tile: px(36.),
        chip_gap: px(8.),
        chip_pad_right: px(12.),
        name_size: PX_13,
        meta_size: PX_12,
        chip_line: 1.3,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::rc::Rc;

    use gpui::{Context, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, div};
    use minicode_app_client::rules::blobs::Blob;
    use minicode_theme::{MiniMode, minibot_tokens};
    use minicode_ui::photos::{File, FileRef, ImageLoad, OpenPhoto, Variant, decoded_image, files};

    use super::look;

    const WIDE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="840" height="300"><rect width="840" height="300" fill="red"/></svg>"#;

    struct Shown(Vec<File>);

    impl Render for Shown {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let open: OpenPhoto = Rc::new(|_, _, _| {});
            let look = look(minicode_ui::minibot_tokens(cx));
            div()
                .size_full()
                .child(files(&look, &self.0, Variant::Reply, &open))
        }
    }

    fn file(key: &str, images: &HashMap<String, ImageLoad>) -> File {
        File::new(
            FileRef {
                key: key.into(),
                blob_id: Some(key.into()),
                name: format!("{key}.svg"),
                alt: format!("{key}.svg"),
                mime_type: "image/svg+xml".into(),
                size: 2_000,
                detail: None,
                from_phone: false,
            },
            images,
        )
    }

    #[gpui::test]
    fn minibots_photos_draw_a_tile_a_chip_and_a_bare_frame_with_no_words_or_caption(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| crate::app::apply_theme(MiniMode::Night, cx));
        let blob = Blob {
            name: "wide.svg".into(),
            mime_type: "image/svg+xml".into(),
            size: WIDE.len() as u64,
            bytes: WIDE.as_bytes().to_vec(),
        };
        let image = decoded_image(blob, cx.update(|cx| cx.svg_renderer())).expect("decodes");
        let images = HashMap::from([
            ("wide".to_owned(), ImageLoad::Ready(image)),
            ("late".to_owned(), ImageLoad::Loading),
            ("lost".to_owned(), ImageLoad::Failed("denied".into())),
        ]);
        let shown = ["wide", "late", "lost"]
            .map(|key| file(key, &images))
            .to_vec();
        let (_, cx) = cx.add_window_view(move |_, _| Shown(shown));
        cx.run_until_parked();
        let frame = cx.debug_bounds("photo-wide").expect("the reply photo");
        assert_eq!(frame.size, gpui::size(gpui::px(420.), gpui::px(150.)));
        assert!(cx.debug_bounds("caption-wide").is_none());
        assert!(cx.debug_bounds("photo-late").is_some(), "no loading tile");
        assert!(cx.debug_bounds("file-lost").is_some(), "no failure chip");
        for words in ["photo-text-late", "photo-text-lost"] {
            assert!(cx.debug_bounds(words).is_none(), "{words} drew words");
        }
    }

    #[test]
    fn a_reply_image_shrinks_to_fit_420_by_300_and_never_grows() {
        let look = look(&minibot_tokens(MiniMode::Night));
        assert_eq!(look.reply_size(200., 100.), (200., 100.));
        assert_eq!(look.reply_size(840., 300.), (420., 150.));
        assert_eq!(look.reply_size(1000., 1000.), (300., 300.));
        assert_eq!(look.reply_size(420., 300.), (420., 300.));
    }
}
