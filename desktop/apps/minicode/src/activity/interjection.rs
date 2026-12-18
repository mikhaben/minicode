use minicode_connection::minicode_protocol::sessions::InterjectionSeverity;

use super::*;

pub struct InterjectionChrome {
    pub label: String,
    pub severity: Option<(&'static str, Hsla)>,
}

pub fn interjection_chrome(meta: &Interjection, theme: &Theme) -> InterjectionChrome {
    let label = match meta.custom_type.as_str() {
        "advisor" => "Advisor".to_owned(),
        "custom" => "Notice".to_owned(),
        other => other.to_owned(),
    };
    let severity = meta.severity.and_then(|severity| match severity {
        InterjectionSeverity::Blocker => Some(("Blocker", theme.failed)),
        InterjectionSeverity::Concern => Some(("Concern", theme.needs)),
        InterjectionSeverity::Nit => Some(("Nit", theme.text_tertiary)),
        InterjectionSeverity::Unknown => None,
    });
    InterjectionChrome { label, severity }
}

pub fn interjection_body(text: &str, theme: &Theme) -> gpui::Div {
    div()
        .min_w_0()
        .text_step(INTERJECTION_TEXT)
        .line_height(px(LINE))
        .text_color(theme.text_secondary)
        .child(text.to_owned())
}

impl Activity<'_> {
    pub(super) fn interjection_row(&self, id: &str, meta: &Interjection, text: &str) -> AnyElement {
        let theme = self.theme;
        let marks = self.find.map(|find| find.marks(id));
        let marks = marks.as_ref();
        let chrome = interjection_chrome(meta, theme);
        let summary = prose_summary(text);
        let selector = format!("row-{id}");
        let group = selector.clone();
        let label = div()
            .min_w_0()
            .flex_1()
            .truncate()
            .text_color(theme.text_tertiary)
            .child(find_marked(chrome.label.clone(), marks))
            .children(chrome.severity.map(|(words, tone)| {
                div()
                    .text_step(SEVERITY_TEXT)
                    .text_color(tone)
                    .child(format!(" {words}"))
            }))
            .children((!summary.is_empty()).then(|| {
                div()
                    .text_color(theme.text_tertiary)
                    .group_hover(group.clone(), |style| {
                        style.text_color(theme.text_secondary)
                    })
                    .child(find_marked(format!(" \u{b7} {summary}"), marks))
            }));
        let label = div().flex().min_w_0().flex_1().child(label);
        if text.trim().is_empty() {
            return row_frame()
                .debug_selector(move || selector.clone())
                .child(label)
                .into_any_element();
        }
        let open = self.expanded.contains(id);
        let toggle = self.actions.toggle_row.clone();
        let row_id = id.to_owned();
        let header = row_frame()
            .id(SharedString::from(selector.clone()))
            .debug_selector({
                let selector = selector.clone();
                move || selector.clone()
            })
            .group(group)
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                toggle(&row_id, !open, window, cx);
            })
            .child(label);
        let body = open.then(|| {
            let selector = format!("{selector}-open");
            interjection_body(text, theme)
                .debug_selector(move || selector.clone())
                .pb(px(OPENED_PAD_BOTTOM))
        });
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(header)
            .children(body)
            .into_any_element()
    }
}
