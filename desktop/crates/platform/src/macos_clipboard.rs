use std::path::PathBuf;

use gpui::ImageFormat;
use objc2_app_kit::{NSPasteboard, NSPasteboardItem};
use objc2_foundation::{NSString, NSURL};

use crate::SeparateItem;

const FILE_URL: &str = "public.file-url";
const PLAIN_TEXT: &str = "public.utf8-plain-text";
const IMAGE_TYPES: [(&str, ImageFormat); 9] = [
    ("public.png", ImageFormat::Png),
    ("public.jpeg", ImageFormat::Jpeg),
    ("org.webmproject.webp", ImageFormat::Webp),
    ("com.compuserve.gif", ImageFormat::Gif),
    ("public.svg-image", ImageFormat::Svg),
    ("com.microsoft.bmp", ImageFormat::Bmp),
    ("public.tiff", ImageFormat::Tiff),
    ("com.microsoft.ico", ImageFormat::Ico),
    ("public.pbm", ImageFormat::Pnm),
];

pub(crate) fn general_separate_items() -> Vec<SeparateItem> {
    separate_items(&NSPasteboard::generalPasteboard())
}

fn separate_items(pasteboard: &NSPasteboard) -> Vec<SeparateItem> {
    pasteboard
        .pasteboardItems()
        .filter(|items| items.len() > 1)
        .map(|items| items.iter().filter_map(|item| preferred(&item)).collect())
        .unwrap_or_default()
}

fn preferred(item: &NSPasteboardItem) -> Option<SeparateItem> {
    file_path(item)
        .map(SeparateItem::File)
        .or_else(|| plain_text(item).map(SeparateItem::Text))
        .or_else(|| encoded_image(item))
}

fn file_path(item: &NSPasteboardItem) -> Option<PathBuf> {
    let url = item.stringForType(&NSString::from_str(FILE_URL))?;
    NSURL::URLWithString(&url)?.filePathURL()?.to_file_path()
}

fn plain_text(item: &NSPasteboardItem) -> Option<String> {
    let text = item
        .stringForType(&NSString::from_str(PLAIN_TEXT))?
        .to_string();
    (!text.is_empty()).then_some(text)
}

fn encoded_image(item: &NSPasteboardItem) -> Option<SeparateItem> {
    IMAGE_TYPES.into_iter().find_map(|(kind, format)| {
        let data = item.dataForType(&NSString::from_str(kind))?;
        Some(SeparateItem::EncodedImage(format, data.to_vec()))
    })
}

#[cfg(test)]
mod tests {
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::NSPasteboardWriting;
    use objc2_foundation::{NSArray, NSData};

    use super::*;

    type Forms<'a> = &'a [(&'a str, &'a [u8])];

    fn synthetic(items: &[Forms]) -> Retained<NSPasteboard> {
        let pasteboard = NSPasteboard::pasteboardWithUniqueName();
        pasteboard.clearContents();
        let objects: Vec<_> = items
            .iter()
            .map(|forms| {
                let item = NSPasteboardItem::new();
                for (kind, bytes) in *forms {
                    assert!(
                        item.setData_forType(&NSData::with_bytes(bytes), &NSString::from_str(kind)),
                        "the synthetic item takes {kind}"
                    );
                }
                ProtocolObject::<dyn NSPasteboardWriting>::from_retained(item)
            })
            .collect();
        assert!(
            pasteboard.writeObjects(&NSArray::from_retained_slice(&objects)),
            "the synthetic pasteboard takes its items"
        );
        pasteboard
    }

    fn text(text: &str) -> SeparateItem {
        SeparateItem::Text(text.into())
    }

    fn picture(format: ImageFormat, bytes: &[u8]) -> SeparateItem {
        SeparateItem::EncodedImage(format, bytes.to_vec())
    }

    fn file(path: &str) -> SeparateItem {
        SeparateItem::File(path.into())
    }

    #[test]
    fn a_note_and_its_screenshots_all_arrive_in_the_order_they_were_copied() {
        let pasteboard = synthetic(&[
            &[(PLAIN_TEXT, "Fix the h\u{e9}ader".as_bytes())],
            &[("public.png", b"first")],
            &[("public.jpeg", b"second")],
            &[("public.png", b"third")],
        ]);
        assert_eq!(
            separate_items(&pasteboard),
            [
                text("Fix the h\u{e9}ader"),
                picture(ImageFormat::Png, b"first"),
                picture(ImageFormat::Jpeg, b"second"),
                picture(ImageFormat::Png, b"third"),
            ],
            "the text must not hide the images, nor the first image the others"
        );
    }

    #[test]
    fn one_item_is_left_to_the_ordinary_clipboard_read() {
        let single: [Forms; 4] = [
            &[(PLAIN_TEXT, b"words")],
            &[("public.png", b"picture")],
            &[(PLAIN_TEXT, b"A1"), ("public.png", b"picture of A1")],
            &[(FILE_URL, b"file:///synthetic/notes.txt")],
        ];
        for forms in single {
            assert_eq!(
                separate_items(&synthetic(&[forms])),
                [],
                "a one-item clipboard keeps its present paste: {forms:?}"
            );
        }
    }

    #[test]
    fn several_forms_of_one_item_are_imported_once() {
        let pasteboard = synthetic(&[
            &[("public.png", b"picture of A1"), (PLAIN_TEXT, b"A1")],
            &[("public.tiff", b"same, larger"), ("public.png", b"shot")],
        ]);
        assert_eq!(
            separate_items(&pasteboard),
            [text("A1"), picture(ImageFormat::Png, b"shot")],
            "a cell is its text, not also a picture; a shot is one image, not one per format"
        );
    }

    #[test]
    fn copied_files_arrive_as_paths_and_not_as_their_names_or_icons() {
        let pasteboard = synthetic(&[
            &[
                (PLAIN_TEXT, b"my notes.txt"),
                ("public.png", b"icon"),
                (FILE_URL, b"file:///synthetic/my%20notes.txt"),
            ],
            &[(FILE_URL, b"file:///synthetic/shot.png")],
        ]);
        assert_eq!(
            separate_items(&pasteboard),
            [file("/synthetic/my notes.txt"), file("/synthetic/shot.png")],
            "a path must be decoded, and its name must not be typed into the draft"
        );
    }

    #[test]
    fn empty_text_and_unknown_types_add_nothing() {
        let unknown: Forms = &[("com.example.synthetic", b"opaque")];
        assert_eq!(
            separate_items(&synthetic(&[
                &[(PLAIN_TEXT, b"")],
                unknown,
                &[("public.png", b"shot")],
            ])),
            [picture(ImageFormat::Png, b"shot")],
            "an empty note must not add a blank line"
        );
        assert_eq!(
            separate_items(&synthetic(&[unknown, unknown])),
            [],
            "items with nothing to import fall back to the ordinary read"
        );
    }
}
