use std::rc::Rc;
#[cfg(test)]
#[path = "actions_tests.rs"]
mod tests;

use gpui::{App, Context, IntoElement, Render, Window, div, prelude::*, px};
use minicode_ui::notice::{NoticeRow, NoticeShell, NoticeTone};
use minicode_ui::type_scale::{PX_11, TypeScaled};
use minicode_ui::{Icon, icon::HugeIcon};

pub type Run = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub struct Action {
    pub label: String,
    pub run: Run,
}

#[derive(Clone)]
pub struct ActionNotice {
    pub key: String,
    pub title: String,
    pub name: String,
    pub reason: String,
    pub path: Option<String>,
    pub action: Option<Action>,
}

#[derive(Default)]
pub struct Actions {
    entries: Vec<ActionNotice>,
}

impl Actions {
    pub fn show(&mut self, notice: ActionNotice, cx: &mut Context<Self>) {
        self.entries.retain(|item| item.key != notice.key);
        self.entries.insert(0, notice);
        cx.notify();
    }

    pub fn visible(&self) -> bool {
        !self.entries.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn keys(&self) -> Vec<String> {
        self.entries.iter().map(|entry| entry.key.clone()).collect()
    }

    pub(crate) fn dismiss(&mut self, key: &str, cx: &mut Context<Self>) {
        let before = self.entries.len();
        self.entries.retain(|item| item.key != key);
        if self.entries.len() != before {
            cx.notify();
        }
    }
}

impl Render for Actions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *minicode_ui::theme(cx);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(self.entries.iter().map(|notice| {
                let key = notice.key.clone();
                let below = div().text_step(PX_11).child(match &notice.path {
                    Some(path) => format!(
                        "{} · {}",
                        notice.reason,
                        path.split('/').collect::<Vec<_>>().join("/\u{200b}")
                    ),
                    None => notice.reason.clone(),
                });
                let mut row = NoticeRow::new(
                    format!("action-row-{key}"),
                    Icon::new(HugeIcon::File, px(16.), look.text_tertiary),
                    notice.name.clone(),
                )
                .below(below);
                if let Some(action) = &notice.action {
                    let run = action.run.clone();
                    row = row.child(
                        super::button(
                            format!("action-{key}"),
                            action.label.clone(),
                            false,
                            false,
                            cx,
                        )
                        .on_click(move |_, window, cx| run(window, cx)),
                    );
                }
                NoticeShell::new(
                    format!("action-notice-{key}"),
                    notice.title.clone(),
                    notice.title.clone(),
                )
                .tone(NoticeTone::Error)
                .on_dismiss(
                    format!("Dismiss: {}", notice.title),
                    false,
                    cx.listener(move |this, _, _, cx| this.dismiss(&key, cx)),
                )
                .child(row)
            }))
    }
}
