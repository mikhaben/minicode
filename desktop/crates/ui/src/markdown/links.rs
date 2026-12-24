use std::{borrow::Cow, ops::Range, rc::Rc};

use gpui::{App, ClipboardItem};
use minicode_app_client::rules::file_names::{inline_file_name, resolve_workspace_file_reference};

use super::{Handlers, LinkHandler, LinkMenuHandler, PathHandler};
use crate::code_block::CodePath;
use minicode_markdown::Inline;

pub fn linked_prose(inlines: &[Inline]) -> Cow<'_, [Inline]> {
    infer_prose(inlines, false)
}

fn infer_prose(inlines: &[Inline], paths: bool) -> Cow<'_, [Inline]> {
    let mut linked: Option<Vec<Inline>> = None;
    let mut previous = None;
    for (index, inline) in inlines.iter().enumerate() {
        let before = previous;
        previous = inline.text.chars().next_back().or(previous);
        let spans = if inline.link.is_none()
            && inline.image.is_none()
            && !inline.style.code
            && !inline.style.math
        {
            prose_spans(&inline.text, before, paths)
        } else {
            Vec::new()
        };
        if spans.is_empty() {
            if let Some(linked) = &mut linked {
                linked.push(inline.clone());
            }
            continue;
        }
        let linked = linked.get_or_insert_with(|| inlines[..index].to_vec());
        let piece = |text: &str, link| Inline {
            text: text.to_owned(),
            style: inline.style,
            link,
            image: None,
        };
        let mut at = 0;
        for span in spans {
            if at < span.start {
                linked.push(piece(&inline.text[at..span.start], None));
            }
            let text = &inline.text[span.clone()];
            linked.push(piece(text, Some(unescape_spaces(text).into_owned())));
            at = span.end;
        }
        if at < inline.text.len() {
            linked.push(piece(&inline.text[at..], None));
        }
    }
    linked.map_or(Cow::Borrowed(inlines), Cow::Owned)
}

fn prose_spans(text: &str, previous: Option<char>, paths: bool) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        let maybe_scheme = byte == b'h' || byte == b'H';
        let maybe_path = paths && (byte == b'/' || byte == b'~');
        if !maybe_scheme && !maybe_path {
            at += 1;
            continue;
        }
        let rest = &text[at..];
        let scheme = if maybe_scheme {
            ["https://", "http://"].into_iter().find(|scheme| {
                rest.get(..scheme.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
            })
        } else {
            None
        };
        let path = maybe_path
            && (rest.starts_with("~/")
                || rest
                    .strip_prefix('/')
                    .and_then(|path| path.split('/').next())
                    .is_some_and(|root| {
                        matches!(
                            root,
                            "Users"
                                | "home"
                                | "tmp"
                                | "private"
                                | "var"
                                | "opt"
                                | "etc"
                                | "Volumes"
                                | "Applications"
                                | "Library"
                                | "usr"
                                | "mnt"
                                | "srv"
                                | "root"
                                | "System"
                        )
                    }));
        if scheme.is_none() && !path {
            at += 1;
            continue;
        }
        let before = text[..at].chars().next_back().or(previous);
        let boundary = match scheme {
            Some(_) => {
                before.is_none_or(|ch| ch.is_whitespace() || matches!(ch, '*' | '_' | '~' | '('))
            }
            None => before
                .is_none_or(|ch| ch.is_whitespace() || matches!(ch, '(' | '[' | '<' | '"' | '\'')),
        };
        if !boundary {
            at += 1;
            continue;
        }
        let length = if scheme.is_some() {
            rest.find(|ch: char| ch.is_whitespace() || ch == '<')
                .unwrap_or(rest.len())
        } else {
            prose_path_length(rest)
        };
        let candidate = trim_prose_end(&rest[..length], scheme.is_none());
        let valid = match scheme {
            Some(scheme) => candidate
                .get(scheme.len()..)
                .and_then(|rest| rest.split(['/', '?', '#']).next())
                .is_some_and(|host| !host.is_empty()),
            None => {
                candidate
                    .strip_prefix("~/")
                    .unwrap_or(candidate)
                    .split('/')
                    .filter(|part| !part.is_empty())
                    .count()
                    >= 2
            }
        };
        if valid {
            spans.push(at..at + candidate.len());
            at += length;
        } else {
            at += 1;
        }
    }
    spans
}

fn trim_prose_end(mut text: &str, path: bool) -> &str {
    let mut excess = text
        .chars()
        .filter(|ch| *ch == ')')
        .count()
        .saturating_sub(text.chars().filter(|ch| *ch == '(').count());
    let mut brackets = text
        .chars()
        .filter(|ch| *ch == ']')
        .count()
        .saturating_sub(text.chars().filter(|ch| *ch == '[').count());
    let mut quotes = ['"', '\''].map(|quote| {
        (
            quote,
            !text
                .chars()
                .filter(|ch| *ch == quote)
                .count()
                .is_multiple_of(2),
        )
    });
    while let Some(last) = text.chars().next_back() {
        if matches!(last, '.' | ',' | ':' | '!' | '?' | '*' | '_' | '~') {
            text = &text[..text.len() - last.len_utf8()];
        } else if last == ';'
            && let Some((before, entity)) = text[..text.len() - 1].rsplit_once('&')
            && !entity.is_empty()
            && entity.chars().all(|ch| ch.is_ascii_alphanumeric())
        {
            text = before;
        } else if last == ')' && excess > 0 {
            excess -= 1;
            text = &text[..text.len() - last.len_utf8()];
        } else if path && matches!(last, '>' | ';') {
            text = &text[..text.len() - last.len_utf8()];
        } else if path && last == ']' && brackets > 0 {
            brackets -= 1;
            text = &text[..text.len() - last.len_utf8()];
        } else if path
            && let Some((_, unmatched)) = quotes
                .iter_mut()
                .find(|(quote, unmatched)| *quote == last && *unmatched)
        {
            *unmatched = false;
            text = &text[..text.len() - last.len_utf8()];
        } else {
            break;
        }
    }
    text
}

#[derive(Clone, Default)]
pub(super) struct LinkRoot {
    pub(super) cwd: Option<String>,
    pub(super) home: Option<String>,
}

impl Handlers {
    pub(super) fn prose_links<'a>(&self, inlines: &'a [Inline]) -> Cow<'a, [Inline]> {
        infer_prose(
            inlines,
            self.code_path.is_some() || self.inline_code_path.is_some(),
        )
    }

    pub(super) fn followed(&self, root: &LinkRoot) -> Handlers {
        Handlers {
            link_menu: self.path_menu.as_ref().map(|handler| {
                let (handler, root) = (handler.clone(), root.clone());
                Rc::new(
                    move |link: &str, position, window: &mut gpui::Window, cx: &mut App| {
                        let decoded = unescape_spaces(link);
                        if let Some(file) = resolve_workspace_file_reference(
                            &decoded,
                            root.cwd.as_deref(),
                            root.home.as_deref(),
                        ) {
                            handler(
                                &CodePath {
                                    path: file.path,
                                    line: file
                                        .navigation
                                        .and_then(|navigation| u32::try_from(navigation.line).ok()),
                                },
                                position,
                                window,
                                cx,
                            );
                        }
                    },
                ) as LinkMenuHandler
            }),
            link: Some(self.link.clone().unwrap_or_else(|| {
                follow_link(
                    root.clone(),
                    self.code_path.clone().or(self.inline_code_path.clone()),
                )
            })),
            copy: Some(self.copy.clone().unwrap_or_else(|| Rc::new(write_copy))),
            inline_code_path: self.inline_code_path.clone().or(self.code_path.clone()),
            file_root: root.clone(),
            ..self.clone()
        }
    }

    pub(super) fn inline_file(&self, text: &str) -> Option<CodePath> {
        self.inline_code_path.as_ref()?;
        let candidate = if inline_file_name(text).is_some() {
            Cow::Borrowed(text)
        } else {
            spaced_inline_path(text)?
        };
        let file = resolve_workspace_file_reference(
            &candidate,
            self.file_root.cwd.as_deref(),
            self.file_root.home.as_deref(),
        )?;
        Some(CodePath {
            path: file.path,
            line: file
                .navigation
                .and_then(|navigation| u32::try_from(navigation.line).ok()),
        })
    }
}

fn prose_path_length(rest: &str) -> usize {
    let bytes = rest.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\' && bytes.get(index + 1) == Some(&b' ') {
            index += 2;
            continue;
        }
        let ch = rest[index..].chars().next().unwrap_or(' ');
        if ch.is_whitespace() || ch == '<' {
            break;
        }
        index += ch.len_utf8();
    }
    index
}

fn unescape_spaces(text: &str) -> Cow<'_, str> {
    if text.contains("\\ ") {
        Cow::Owned(text.replace("\\ ", " "))
    } else {
        Cow::Borrowed(text)
    }
}

fn spaced_inline_path(value: &str) -> Option<Cow<'_, str>> {
    let text = value.trim();
    if text.is_empty() || text.encode_utf16().count() > 240 || !text.contains('/') {
        return None;
    }
    let explicit = text.starts_with('/')
        || text.starts_with("~/")
        || text.starts_with("./")
        || text.starts_with("../")
        || text.starts_with("file://")
        || text.contains("\\ ");
    if !explicit
        || text.chars().any(|c| {
            matches!(
                c,
                ';' | '|' | '&' | '>' | '<' | '$' | '=' | '`' | '\n' | '\r' | '"' | '\''
            )
        })
    {
        return None;
    }
    let decoded = unescape_spaces(text);
    let base = decoded.split([':', '#']).next().unwrap_or(decoded.as_ref());
    let leaf = base.rsplit('/').next().filter(|leaf| !leaf.is_empty())?;
    let (_, ext) = leaf.rsplit_once('.')?;
    let mut chars = ext.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && ext.len() <= 12
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-'));
    valid.then_some(decoded)
}

fn write_copy(text: &str, _: &mut gpui::Window, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
}

fn follow_link(root: LinkRoot, code_path: Option<PathHandler>) -> LinkHandler {
    Rc::new(move |link, window, cx| {
        let decoded = unescape_spaces(link);
        if let Some(open) = &code_path
            && let Some(file) = resolve_workspace_file_reference(
                &decoded,
                root.cwd.as_deref(),
                root.home.as_deref(),
            )
        {
            let line = file
                .navigation
                .and_then(|navigation| u32::try_from(navigation.line).ok());
            open(
                &CodePath {
                    path: file.path,
                    line,
                },
                window,
                cx,
            );
            return;
        }
        if opens_in_browser(link) {
            cx.open_url(link);
        }
    })
}

fn opens_in_browser(link: &str) -> bool {
    let scheme = link.split_once("://").map(|(scheme, _)| scheme);
    scheme.is_some_and(|scheme| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prose_link_boundaries_keep_balanced_suffixes_and_skip_code_and_authored_targets() {
        let source = [
            ("\"/Users/me/x/report.md\".", vec!["/Users/me/x/report.md"]),
            ("'/home/me/report.md',", vec!["/home/me/report.md"]),
            ("[/tmp/report.md]", vec!["/tmp/report.md"]),
            ("[/tmp/a[1]]", vec!["/tmp/a[1]"]),
            ("/var/log/report.md>;", vec!["/var/log/report.md"]),
            (
                "GET /api/users/:id the /settings/appearance page /foo/g ${ROOT}/a/b",
                vec![],
            ),
            (
                "https://example.invalid/bracket] https://example.invalid/a\"b",
                vec![
                    "https://example.invalid/bracket]",
                    "https://example.invalid/a\"b",
                ],
            ),
            (
                "https://example.invalid/star* https://example.invalid/underscore_ https://example.invalid/tilde~",
                vec![
                    "https://example.invalid/star",
                    "https://example.invalid/underscore",
                    "https://example.invalid/tilde",
                ],
            ),
            (
                "https://example.invalid/query&hl; https://example.invalid/semicolon;",
                vec![
                    "https://example.invalid/query",
                    "https://example.invalid/semicolon;",
                ],
            ),
            (
                "HTTP://example.invalid/a(b)),",
                vec!["HTTP://example.invalid/a(b)"],
            ),
            (
                "/var/log/a(b)): ~/projects/demo/main.rs.",
                vec!["/var/log/a(b)", "~/projects/demo/main.rs"],
            ),
            (
                "/compact prefixhttps://example.invalid/a src/relative/file.rs //server/share/file",
                vec![],
            ),
        ];
        let mut failures = Vec::new();
        for (text, expected) in source {
            let input = [Inline {
                text: text.into(),
                style: Default::default(),
                link: None,
                image: None,
            }];
            let actual: Vec<_> = infer_prose(&input, true)
                .iter()
                .filter_map(|inline| inline.link.clone())
                .collect();
            if actual != expected {
                failures.push((text, actual, expected));
            }
        }
        assert!(failures.is_empty(), "prose boundary failures: {failures:?}");
        let mut code = Inline {
            text: "/var/log/build.txt https://example.invalid/code".into(),
            style: Default::default(),
            link: None,
            image: None,
        };
        code.style.code = true;
        let authored = Inline {
            text: "https://example.invalid/label".into(),
            style: Default::default(),
            link: Some("https://example.invalid/target".into()),
            image: None,
        };
        let input = [code, authored];
        assert_eq!(linked_prose(&input).as_ref(), input.as_slice());
    }

    #[test]
    fn markdown_path_boundaries_look_back_across_code_and_emphasis_inlines() {
        for code in [false, true] {
            for tail in ["/projects/demo", "/Users/me/report.md"] {
                let first = Inline {
                    text: "$HOME".into(),
                    style: minicode_markdown::InlineStyle {
                        code,
                        bold: !code,
                        ..Default::default()
                    },
                    link: None,
                    image: None,
                };
                let second = Inline {
                    text: tail.into(),
                    style: Default::default(),
                    link: None,
                    image: None,
                };
                let input = [first, second];
                assert!(
                    infer_prose(&input, true)
                        .iter()
                        .all(|inline| inline.link.is_none()),
                    "{input:?} must remain one non-path expression"
                );
            }
        }
    }

    #[test]
    fn only_web_addresses_leave_for_the_browser() {
        assert!(opens_in_browser("https://example.com/a"));
        assert!(opens_in_browser("HTTP://example.com"));
        assert!(!opens_in_browser("mailto:me@example.com"));
        assert!(!opens_in_browser("#heading"));
        assert!(!opens_in_browser("file:///tmp/a.rs"));
        assert!(!opens_in_browser("src/main.rs"));
    }
}
