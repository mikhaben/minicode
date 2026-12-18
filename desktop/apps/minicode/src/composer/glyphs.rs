use super::*;
use minicode_app_client::rules::automation_mentions::{AUTOMATION_SIGIL, automation_spans};
use minicode_app_client::rules::file_mentions::mention_spans;
use minicode_app_client::rules::note_mentions::{NOTE_MENTION_PREFIX, is_note_mention_path};
use minicode_ui::field::{ReplacementContent, ReplacementGlyph};
use minicode_ui::file_icon::{file_icon_asset, folder_icon_asset};

impl Composer {
    pub(super) fn inline_glyphs(
        &self,
        text: &str,
        highlights: &mut Vec<Highlight>,
        cx: &App,
    ) -> Vec<ReplacementGlyph> {
        let theme = *theme(cx);
        let mut glyphs = Vec::new();
        if let Some(name) = super::draft_mode::leading_mode(text) {
            let icon = match name {
                "draft" if self.draft_active(cx) => Some(HugeIcon::CircleDashed),
                "objective" if self.objectives_offered() => Some(HugeIcon::Target),
                "operator" if self.operator_offered() => Some(HugeIcon::CursorMagicSelection),
                _ => None,
            };
            if let Some(icon) = icon {
                let color = if name == "operator" {
                    theme.link
                } else {
                    theme.text_secondary
                };
                highlights.push(Highlight {
                    range: 0..name.len() + 1,
                    color,
                });
                glyphs.push(ReplacementGlyph {
                    range: 0..1,
                    content: ReplacementContent::Icon {
                        glyph: icon.into(),
                        color,
                    },
                    size: px(14.),
                    indent: px(13.),
                });
            }
        }
        let units = text.encode_utf16().collect::<Vec<_>>();
        let menus = self.menus.read(cx);
        for range in mention_spans(text, &self.mention_labels) {
            let token = String::from_utf16_lossy(&units[range.start + 1..range.end]);
            let label = token.split(" (").next().unwrap_or(&token);
            let file = menus.mention_file(label);
            let content = if file.is_some_and(|file| is_note_mention_path(&file.path))
                || label.starts_with(NOTE_MENTION_PREFIX)
            {
                Some(ReplacementContent::Icon {
                    glyph: HugeIcon::StickyNote.into(),
                    color: theme.link,
                })
            } else {
                let name = file.map_or_else(
                    || {
                        label
                            .trim_end_matches('/')
                            .rsplit('/')
                            .next()
                            .unwrap_or(label)
                    },
                    |file| file.name.as_str(),
                );
                let asset = if file.is_some_and(|file| file.is_dir) || label.ends_with('/') {
                    folder_icon_asset(name, false)
                } else {
                    file_icon_asset(name)
                };
                asset.map(|asset| ReplacementContent::Image {
                    asset: asset.into(),
                })
            };
            if let Some(content) = content {
                glyphs.push(ReplacementGlyph {
                    range: range.start..range.start + 1,
                    content,
                    size: px(if label.starts_with(NOTE_MENTION_PREFIX) {
                        14.
                    } else {
                        13.
                    }),
                    indent: px(0.),
                });
            }
        }
        let sigil = AUTOMATION_SIGIL.len();
        for (range, _) in automation_spans(text, menus.automation_picks()) {
            highlights.push(Highlight {
                range: range.start + sigil..range.end,
                color: theme.needs,
            });
            glyphs.push(ReplacementGlyph {
                range: range.start..range.start + sigil,
                content: ReplacementContent::Icon {
                    glyph: minicode_ui::icon::AUTOMATION_ICON.into(),
                    color: theme.needs,
                },
                size: px(13.),
                indent: px(0.),
            });
        }
        glyphs
    }
}
