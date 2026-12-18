pub use minicode_ui::feed_links::{
    GithubPreview, LinkMeta, LinkTextLook, LinkedText, OpenLink, ReplyLinks, StatusReads,
    decode_base64, decode_favicon, parse_user_message_link, parse_user_message_links,
};
#[cfg(test)]
use minicode_ui::feed_links::{favicon_image, parse_http_url};
#[cfg(test)]
#[path = "link_status_tests.rs"]
mod status_tests;
#[cfg(test)]
use gpui::{
    Context, Entity, ImageFormat, IntoElement, ParentElement, Render, Styled, StyledText, TextGap,
    Window, canvas, div, point, prelude::*, px,
};
#[cfg(test)]
use minicode_ui::feed_links::link_label_origin;
#[cfg(test)]
use minicode_ui::type_scale::TypeScaled;

#[cfg(test)]
#[path = "link_preview_controls_tests.rs"]
mod control_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_web_link_is_found_with_trailing_punctuation_and_unbalanced_brackets_left_out() {
        let found = parse_user_message_link("See (https://www.Example.com/a?b=1#c), then reply.")
            .expect("a link");
        assert_eq!(found.before, "See (");
        assert_eq!(found.link.url, "https://www.example.com/a?b=1#c");
        assert_eq!(found.link.host, "example.com");
        assert_eq!(found.link.display_url, "example.com/a?b=1#c");
        assert_eq!(found.after, "), then reply.");
        let wiki = parse_user_message_link("https://en.wikipedia.org/wiki/Rust_(language).")
            .expect("a link");
        assert_eq!(
            wiki.link.url,
            "https://en.wikipedia.org/wiki/Rust_(language)"
        );
        assert_eq!(wiki.after, ".");
    }

    #[test]
    fn links_with_credentials_other_schemes_or_no_host_are_not_previewed() {
        assert!(parse_user_message_link("ftp://example.com").is_none());
        assert!(parse_user_message_link("https://user:pw@example.com/x").is_none());
        assert!(parse_user_message_link("https:///path").is_none());
        let bare = parse_http_url("https://example.com.").expect("a link");
        assert_eq!(
            (bare.url.as_str(), bare.display_url.as_str()),
            ("https://example.com./", "example.com")
        );
    }

    #[test]
    fn a_favicon_data_url_decodes_its_base64_and_names_its_format() {
        assert_eq!(decode_base64("TWFu").as_deref(), Some(&b"Man"[..]));
        assert_eq!(decode_base64("TWE=").as_deref(), Some(&b"Ma"[..]));
        assert_eq!(decode_base64("TQ==").as_deref(), Some(&b"M"[..]));
        assert!(decode_base64("T").is_none());
        let (format, bytes) = favicon_image("data:image/png;base64,iVBORw0K").expect("a png");
        assert_eq!(format, ImageFormat::Png);
        assert_eq!(&bytes[1..4], b"PNG");
        assert!(favicon_image("data:image/x-icon;base64,AAAB").is_none());
    }
}
