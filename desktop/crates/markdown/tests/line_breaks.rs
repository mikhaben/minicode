use minicode_markdown::{Block, Document};

fn texts(document: &Document) -> Vec<String> {
    fn walk(block: &Block, texts: &mut Vec<String>) {
        match block {
            Block::Paragraph(inlines) | Block::Heading { inlines, .. } => {
                texts.push(inlines.iter().map(|inline| inline.text.as_str()).collect())
            }
            Block::List { items, .. } => {
                for item in items {
                    for block in &item.blocks {
                        walk(block, texts);
                    }
                }
            }
            Block::Quote(blocks) => {
                for block in blocks {
                    walk(block, texts);
                }
            }
            Block::Code { code, .. } => texts.push(code.clone()),
            _ => {}
        }
    }
    let mut texts = Vec::new();
    for top in document.blocks() {
        walk(&top.block, &mut texts);
    }
    texts
}

const NOTE: &str = "first line \nsecond *em\nphasis*\n\n- item one\n  item two\n\n> quoted\n> again\n\n```\ncode\nlines\n```\n";

#[test]
fn a_document_keeps_each_wrapped_line_as_a_line_break() {
    let document = Document::with_hard_breaks(NOTE);
    assert_eq!(
        texts(&document),
        [
            "first line\nsecond em\nphasis",
            "item one\nitem two",
            "quoted\nagain",
            "code\nlines\n",
        ]
    );
}

#[test]
fn a_hard_break_document_reparses_its_edits_with_hard_breaks() {
    let mut document = Document::with_hard_breaks("a\nb");
    document.set_text("a\nb\nc");
    assert_eq!(texts(&document), ["a\nb\nc"]);
}
