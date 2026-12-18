use crate::{Alert, Block, Inline};

const MARKERS: [(&str, Alert); 5] = [
    ("NOTE", Alert::Note),
    ("TIP", Alert::Tip),
    ("IMPORTANT", Alert::Important),
    ("WARNING", Alert::Warning),
    ("CAUTION", Alert::Caution),
];

impl Alert {
    pub fn title(self) -> &'static str {
        match self {
            Alert::Note => "Note",
            Alert::Tip => "Tip",
            Alert::Important => "Important",
            Alert::Warning => "Warning",
            Alert::Caution => "Caution",
        }
    }
}

fn marker(text: &str) -> Option<(Alert, usize)> {
    let rest = text.strip_prefix("[!")?;
    MARKERS.iter().find_map(|(name, alert)| {
        let after = rest.get(..name.len())?;
        let tail = rest[name.len()..].strip_prefix(']')?;
        if !after.eq_ignore_ascii_case(name) {
            return None;
        }
        let spaces = tail.len() - tail.trim_start_matches([' ', '\t']).len();
        let after_spaces = &tail[spaces..];
        let consumed = if let Some(rest) = after_spaces.strip_prefix('\n') {
            tail.len() - rest.len()
        } else if spaces > 0 || after_spaces.is_empty() {
            spaces
        } else {
            return None;
        };
        Some((*alert, 2 + name.len() + 1 + consumed))
    })
}

pub fn split_alert(blocks: &[Block]) -> Option<(Alert, Vec<Block>)> {
    let (Block::Paragraph(inlines), rest) = blocks.split_first()? else {
        return None;
    };
    let (first, others) = inlines.split_first()?;
    if first.style != Default::default() || first.link.is_some() || first.image.is_some() {
        return None;
    }
    let (alert, consumed) = marker(&first.text)?;
    let mut paragraph: Vec<Inline> = Vec::new();
    let remaining = &first.text[consumed..];
    if !remaining.is_empty() {
        paragraph.push(Inline {
            text: remaining.to_owned(),
            ..first.clone()
        });
    }
    paragraph.extend(others.iter().cloned());
    let mut kept = Vec::new();
    if !paragraph.is_empty() {
        kept.push(Block::Paragraph(paragraph));
    }
    kept.extend(rest.iter().cloned());
    Some((alert, kept))
}
