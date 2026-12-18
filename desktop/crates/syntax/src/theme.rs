use std::ops::Range;
use std::sync::OnceLock;

use syntaxmate::{FontModifiers, RgbColor, Scopes, Theme};

use crate::spans::Highlighted;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl From<RgbColor> for Rgb {
    fn from(color: RgbColor) -> Self {
        Self {
            r: color.red,
            g: color.green,
            b: color.blue,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TokenStyle {
    pub color: Rgb,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StyledRun {
    pub range: Range<usize>,
    pub style: TokenStyle,
}

pub struct CodeTheme {
    theme: Theme,
    plain: TokenStyle,
}

impl CodeTheme {
    pub fn github_dark() -> &'static CodeTheme {
        static GITHUB_DARK: OnceLock<CodeTheme> = OnceLock::new();
        GITHUB_DARK.get_or_init(|| {
            CodeTheme::shiki("github-dark", include_str!("../themes/github-dark.json"))
        })
    }

    fn shiki(name: &str, json: &str) -> Self {
        let theme = Theme::from_json(json)
            .unwrap_or_else(|error| panic!("Shiki theme {name} does not load: {error}"));
        let color = theme
            .default_style()
            .foreground
            .unwrap_or_else(|| panic!("Shiki theme {name} has no default foreground"))
            .into();
        Self {
            plain: TokenStyle {
                color,
                bold: false,
                italic: false,
                underline: false,
                strikethrough: false,
            },
            theme,
        }
    }

    pub fn plain(&self) -> TokenStyle {
        self.plain
    }

    pub fn style(&self, scopes: Scopes<'_>) -> TokenStyle {
        let style = self.theme.resolve(scopes);
        let has = |modifier| style.modifiers.contains(modifier);
        TokenStyle {
            color: style.foreground.map_or(self.plain.color, Rgb::from),
            bold: has(FontModifiers::BOLD),
            italic: has(FontModifiers::ITALIC),
            underline: has(FontModifiers::UNDERLINED),
            strikethrough: has(FontModifiers::CROSSED_OUT),
        }
    }

    pub fn runs(&self, highlighted: &Highlighted) -> Vec<StyledRun> {
        let mut runs: Vec<StyledRun> = Vec::new();
        let mut push = |range: Range<usize>, style: TokenStyle| {
            if range.is_empty() {
                return;
            }
            match runs.last_mut() {
                Some(last) if last.style == style && last.range.end == range.start => {
                    last.range.end = range.end;
                }
                _ => runs.push(StyledRun { range, style }),
            }
        };
        let mut at = 0;
        for span in highlighted.spans() {
            let range = span.range();
            push(at..range.start, self.plain);
            push(range.clone(), self.style(span.scopes()));
            at = range.end;
        }
        push(at..highlighted.len(), self.plain);
        runs
    }
}
