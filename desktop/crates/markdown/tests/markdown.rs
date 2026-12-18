use std::ops::Range;

use minicode_markdown::{Alert, Block, Document, Inline, InlineStyle, parse_blocks, split_alert};

#[test]
fn document_images_keep_their_target_instead_of_becoming_unlinked_alt_text() {
    let document = Document::new("Before ![Logo](assets/logo.png \"Project\") after");
    let parsed = format!("{:?}", document.blocks());
    assert!(
        parsed.contains("assets/logo.png"),
        "image source was lost: {parsed}"
    );
    assert!(parsed.contains("Project"), "image title was lost: {parsed}");
}

#[test]
fn html_document_images_are_image_content_instead_of_literal_markup() {
    let document = Document::new(
        "<p align=\"center\"><img src=\"assets/logo.png\" alt=\"Logo\" width=\"80\"></p>",
    );
    assert!(
        matches!(&document.blocks()[0].block, Block::Paragraph(_)),
        "image markup was not parsed: {:?}",
        document.blocks()
    );
}

const FRAGMENTS: [&str; 32] = [
    "A paragraph with **bold**, `code` and [a link](https://example.com).\n\n",
    "A line that continues\nonto a second line.\n\n",
    "Setext heading\n===\n\n",
    "Setext two\n---\n\n",
    "# Heading\n\n",
    "    indented code\n    more code\n\n",
    "\tTabbed code\n\n",
    "> A quote\n> that goes on\n\n",
    "> Quote then lazy\ncontinuation\n\n",
    "- one\n- two\n\n",
    "- loose\n\n- items\n\n",
    "1. first\n2. second\n\n",
    "- item\n\n  continued paragraph\n\n",
    "| a | b |\n| - | - |\n| 1 | 2 |\n\n",
    "```ts\nconst x = 1;\n```\n\n",
    "~~~\nliteral **text**\n~~~\n\n",
    "```markdown\n# inside\n\n- list\n```\n\n",
    "<div>\n\nInside a div\n\n</div>\n\n",
    "<details><summary>More</summary>\n\nHidden\n\n</details>\n\n",
    "<span>inline html</span> after\n\n",
    "<!-- a comment -->\n\n",
    "$$\nx^2 + y^2\n$$\n\n",
    "Inline $$a$$ math\n\n",
    "$$\nunclosed math\n\n",
    "Text with a [reference][ref].\n\n",
    "[ref]: https://example.com/ref\n\n",
    "A footnote[^1] here.\n\n",
    "[^1]: The footnote.\n\n",
    "***\n\n",
    "Trailing spaces  \nhard break\n\n",
    "\n\n\n",
    "Unfinished **emphasis and [link](https://example",
];

struct Lcg(u32);

impl Lcg {
    fn below(&mut self, below: usize) -> usize {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        self.0 as usize % below
    }
}

fn document_for(random: &mut Lcg) -> String {
    let count = 6 + random.below(10);
    (0..count)
        .map(|_| FRAGMENTS[random.below(FRAGMENTS.len())])
        .collect()
}

fn shapes(document: &Document) -> Vec<(Range<usize>, Block)> {
    document
        .blocks()
        .iter()
        .map(|top| (top.range.clone(), top.block.clone()))
        .collect()
}

fn whole(text: &str) -> Vec<(Range<usize>, Block)> {
    parse_blocks(text)
}

fn text(value: &str) -> Inline {
    Inline {
        text: value.into(),
        style: InlineStyle::default(),
        link: None,
        image: None,
    }
}

fn quoted(source: &str) -> Vec<Block> {
    match Document::new(source).blocks() {
        [top] => match &top.block {
            Block::Quote(blocks) => blocks.clone(),
            other => panic!("a quote, got {other:?}"),
        },
        other => panic!("one block, got {other:?}"),
    }
}

mod markdown {
    use super::*;

    #[test]
    fn every_prefix_of_generated_replies_splits_as_the_whole_text_does() {
        let mut random = Lcg(46381);
        let mut compared = 0;
        for reply in 0..180 {
            let full = document_for(&mut random);
            let mut document = Document::default();
            let mut end = 0;
            while end <= full.len() {
                let prefix = &full[..end];
                document.set_text(prefix);
                assert_eq!(shapes(&document), whole(prefix), "{prefix:?}");
                compared += 1;
                end += if reply % 3 == 0 {
                    1
                } else {
                    1 + random.below(24)
                };
            }
            document.set_text(&full);
            assert_eq!(shapes(&document), whole(&full));
        }
        assert!(compared > 15_000, "{compared}");
    }

    #[test]
    fn constructs_that_reach_back_split_as_the_whole_text_does() {
        let cases = [
            ("Intro.\n\nMore.\n\nAgain.\n\n- a\n\n", "- b\n"),
            ("Intro.\n\nMore.\n\nAgain.\n\nTitle\n", "===\n"),
            (
                "Intro.\n\nMore.\n\nAgain.\n\n| a | b |\n",
                "| - | - |\n| 1 | 2 |\n",
            ),
            ("Intro.\n\nMore.\n\nAgain.\n\nLast.\n\n", "See[^1].\n"),
            (
                "[r]: https://a.example\n\nIntro.\n\nMore.\n\nAgain.\n\n",
                "[r]: https://b.example\n",
            ),
            (
                "[a\\]b]: /first\n\nOne.\n\nTwo.\n\nThree.\n\nFour.\n\nFive.\n\n",
                "[a\\]b]: /second\n",
            ),
            (
                "Intro.\n\nMore.\n\n$$\nx\n\nAgain.\n\nLast.\n\n",
                "$$\n\nAfter.\n",
            ),
            (
                "Intro.\n\nMore.\n\n<div>\n\nInside.\n\nStill.\n\n",
                "</div>\n\nAfter.\n",
            ),
            (
                "Intro.\r\n\r\nMore.\r\n\r\nAgain.\r\n\r\nLast.\r\n\r\n",
                "Tail.\r\n",
            ),
            (
                "Intro.\n\nMore.\n\nAgain.\n\nLast.\n\nOne.\n\n",
                "Tail.\r\nNext.\r\n",
            ),
            (
                "Intro.\r\n\r\nMore.\r\n\r\nAgain.\n\nLast.\n\nOne.\n\nTwo.\n\n",
                "Tail.\n",
            ),
        ];
        for (before, after) in cases {
            let mut document = Document::new(before);
            let mut later = format!("{before}{after}");
            document.append(after);
            assert_eq!(shapes(&document), whole(&later), "{later:?}");
            for paragraph in [
                "\nMore.",
                "\n\nStill more.",
                "\n\nAnd more.",
                "\n\nNearly.",
                "\n\nThe end.\n",
            ] {
                later.push_str(paragraph);
                document.append(paragraph);
                assert_eq!(shapes(&document), whole(&later), "{later:?}");
            }
        }
    }

    #[test]
    fn replaced_shortened_and_shared_text_splits_from_scratch() {
        let a = "One.\n\nTwo.\n\nThree.\n\nFour.\n\nFive.\n\n";
        let b = "Uno.\n\n- dos\n\n- tres\n\n| x |\n| - |\n\nCuatro.\n\n";
        let mut first = Document::new(a);
        let mut second = Document::new(b);
        first.set_text(&format!("{a}Six."));
        assert_eq!(shapes(&first), whole(&format!("{a}Six.")));
        second.set_text(&format!("{b}Cinco."));
        assert_eq!(shapes(&second), whole(&format!("{b}Cinco.")));
        first.set_text(&a[..12]);
        assert_eq!(shapes(&first), whole(&a[..12]));
        first.set_text(b);
        assert_eq!(shapes(&first), whole(b));
    }

    #[test]
    fn a_long_streamed_reply_reparses_only_its_trailing_blocks() {
        let paragraph = "A paragraph with **bold**, `code` and [a link](https://example.com).\n\n";
        let mut document = Document::new(&paragraph.repeat(2_000));
        assert_eq!(document.blocks().len(), 2_000);
        let mut parsed = 0;
        let tokens = 200;
        for _ in 0..tokens {
            document.append("word ");
            parsed += document.last_parse_bytes();
        }
        assert!(document.text().len() > 140_000);
        assert!(
            parsed / tokens < 2_000,
            "{} bytes per token",
            parsed / tokens
        );
    }

    #[test]
    fn settled_blocks_keep_their_ids_while_the_end_grows() {
        let mut document = Document::new("One.\n\nTwo.\n\nThree.\n\nFour.\n\nFive.\n\nSix");
        let before: Vec<_> = document.blocks().iter().map(|top| top.id).collect();
        document.append(" more");
        let after: Vec<_> = document.blocks().iter().map(|top| top.id).collect();
        assert_eq!(before[..5], after[..5]);
        assert_ne!(before[5], after[5]);
    }

    #[test]
    fn an_unclosed_fence_streams_as_code_and_closes_cleanly() {
        let mut document = Document::new("Intro.\n\n```ts\nconst x = 1;\n");
        assert_eq!(
            document.blocks()[1].block,
            Block::Code {
                language: Some("ts".into()),
                meta: String::new(),
                code: "const x = 1;\n".into(),
                closed: false
            }
        );
        document.append("```\n\nAfter.\n");
        let blocks: Vec<_> = document
            .blocks()
            .iter()
            .map(|top| top.block.clone())
            .collect();
        assert_eq!(
            blocks[1..],
            [
                Block::Code {
                    language: Some("ts".into()),
                    meta: String::new(),
                    code: "const x = 1;\n".into(),
                    closed: true
                },
                Block::Paragraph(vec![text("After.")])
            ]
        );
    }

    #[test]
    fn a_table_streamed_row_by_row_keeps_one_table() {
        let mut document = Document::new("| a | b |\n| - | - |\n");
        for row in 1..=3 {
            document.append(&format!("| {row} | {} |\n", row * 2));
            let [top] = document.blocks() else {
                panic!("one block, got {:?}", document.blocks());
            };
            let Block::Table { rows, header, .. } = &top.block else {
                panic!("a table, got {:?}", top.block);
            };
            assert_eq!(header.len(), 2);
            assert_eq!(rows.len(), row);
        }
    }

    #[test]
    fn a_quote_that_opens_with_a_marker_is_an_alert() {
        let (alert, rest) =
            split_alert(&quoted("> [!warning] Mind the gap\n> next line")).expect("an alert");
        assert_eq!(alert, Alert::Warning);
        assert_eq!(
            rest,
            [Block::Paragraph(vec![text("Mind the gap next line")])]
        );
        assert_eq!(
            split_alert(&quoted("> [!NOTE]\n> Only this")),
            Some((Alert::Note, vec![Block::Paragraph(vec![text("Only this")])]))
        );
        assert_eq!(split_alert(&quoted("> [!NOTEX] no")), None);
    }
}

#[test]
fn a_document_with_hard_breaks_keeps_each_line_and_leaves_code_alone() {
    let text = "First line\nsecond line\n\n```\na\nb\n```\n";
    let soft = Document::new(text);
    let hard = Document::with_hard_breaks(text);
    let paragraph = |document: &Document| match &document.blocks()[0].block {
        Block::Paragraph(inlines) => inlines.clone(),
        other => panic!("a paragraph, not {other:?}"),
    };
    let joined = |inlines: Vec<Inline>| -> String {
        inlines.into_iter().map(|inline| inline.text).collect()
    };
    assert_eq!(joined(paragraph(&soft)), "First line second line");
    assert_eq!(joined(paragraph(&hard)), "First line\nsecond line");
    assert_eq!(soft.blocks()[1].block, hard.blocks()[1].block);
}
