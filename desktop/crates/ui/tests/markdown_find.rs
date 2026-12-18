use minicode_markdown::Document;
use minicode_theme::{DEFAULT_APPEARANCE, MiniMode, derive_theme, minibot_tokens};
use minicode_ui::markdown::{MarkdownLook, marked_texts};

const SOURCE: &str = "# Title **bold**

Intro with `code`.

- one
  - nested
- [x] done

> [!NOTE]
> Alert body

> plain quote

| a | b |
|---|---|
| 1 |

```rust
let hidden = 1;
```

---
";

fn texts(look: &MarkdownLook) -> Vec<String> {
    Document::new(SOURCE)
        .blocks()
        .iter()
        .flat_map(|top| marked_texts(&top.block, look))
        .collect()
}

fn expected(alert: &str) -> Vec<String> {
    [
        "Title bold",
        "Intro with code.",
        "one",
        "nested",
        "done",
        alert,
        "plain quote",
        "a",
        "b",
        "1",
        "",
    ]
    .map(str::to_owned)
    .to_vec()
}

#[test]
fn marked_texts_follow_the_order_the_element_paints_its_text() {
    let look = MarkdownLook::minicode(&derive_theme(&DEFAULT_APPEARANCE), "Mono");
    assert!(look.alerts.is_none());
    assert_eq!(texts(&look), expected("[!NOTE] Alert body"));
}

#[test]
fn an_alert_look_paints_its_title_apart_from_the_body() {
    let look = MarkdownLook::minibot(&minibot_tokens(MiniMode::Night));
    assert!(look.alerts.is_some());
    assert_eq!(texts(&look), expected("Alert body"));
}

#[test]
fn rendered_image_find_joins_only_visible_text_as_the_dom_walk_does() {
    let look = MarkdownLook::minicode(&derive_theme(&DEFAULT_APPEARANCE), "Mono");
    let document = Document::new("Before ![  Badge  ](logo.png) after");
    let block = &document.blocks()[0].block;
    assert_eq!(
        minicode_ui::markdown::marked_texts_with_images(block, &look, &|_| false),
        ["Before  after"]
    );
    assert_eq!(
        minicode_ui::markdown::marked_texts_with_images(block, &look, &|_| true),
        ["Before Badge after"]
    );
}
