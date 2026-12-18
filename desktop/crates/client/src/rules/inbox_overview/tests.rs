use super::*;

#[test]
fn a_short_plain_description_shows_whole() {
    let excerpt = description_excerpt("Fixes the sidebar.\n\nKeeps focus visible.");
    assert_eq!(
        excerpt,
        Excerpt {
            text: "Fixes the sidebar.\nKeeps focus visible.".into(),
            images: 0,
            truncated: false,
        }
    );
}

#[test]
fn the_excerpt_drops_markup_media_code_and_details_and_says_it_was_cut() {
    let body = "## Summary\n<!-- template -->\n- [x] **Bold** item with [a link](https://x.y)\n> quoted `code`\n![shot](https://github.com/a.png)\n<img src=\"a\">\n```rust\nfn hidden() {}\n```\n---\n| a | b |\n1. first\n<details><summary>More</summary>secret</details>\ntail";
    let excerpt = description_excerpt(body);
    assert_eq!(
        excerpt.text,
        "Summary\nBold item with a link\nquoted code\nfirst"
    );
    assert_eq!(excerpt.images, 2);
    assert!(excerpt.truncated);
}

#[test]
fn an_unclosed_comment_stays_while_an_unclosed_fence_cuts_to_the_end() {
    assert_eq!(description_excerpt("a <!-- b").text, "a <!-- b");
    assert_eq!(description_excerpt("a\n```\nb\nc").text, "a");
}

#[test]
fn long_text_clips_at_360_characters_with_an_ellipsis() {
    let excerpt = description_excerpt(&"word ".repeat(100));
    assert!(excerpt.truncated);
    assert!(excerpt.text.ends_with('…'));
    assert_eq!(excerpt.text.chars().count(), 360);
    let just_over = description_excerpt(&"word ".repeat(80));
    assert!(just_over.truncated);
    assert_eq!(just_over.text.chars().count(), 360);
    let exact = description_excerpt(&"a".repeat(360));
    assert!(!exact.truncated);
    assert_eq!(exact.text.chars().count(), 360);
}

#[test]
fn churn_bars_scale_to_the_largest_file_with_an_eight_pixel_floor() {
    assert_eq!(churn_bar(30, 10, 40), (48., 36.));
    assert_eq!(churn_bar(1, 0, 400), (8., 8.));
    assert_eq!(churn_bar(0, 0, 0), (8., 0.));
    assert_eq!(split_path("src/ui/a.ts"), ("src/ui/", "a.ts"));
    assert_eq!(split_path("a.ts"), ("", "a.ts"));
}
