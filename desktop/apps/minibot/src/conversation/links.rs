use super::*;
use minicode_connection::machines::Machines;
use minicode_connection::minicode_protocol::inbox::{LinksPreview, LinksPreviewParams};
use minicode_ui::feed_links::{
    LinkMeta, LinkTextLook, LinkedText, ReplyLinks, decode_favicon, parse_user_message_link,
    parse_user_message_links,
};

type Machine = (Entity<Machines>, MachineId);

#[derive(Default)]
pub(super) struct Links {
    scope: Option<(Machine, String)>,
    references: Rc<ReplyLinks>,
    metadata: HashMap<String, Option<LinkMeta>>,
}

impl Links {
    pub(super) fn follow(&mut self, live: &Live, owner: gpui::EntityId) {
        let next = live
            .machine()
            .zip(live.home.as_ref().map(|home| home.session.cwd.clone()));
        if self.scope == next {
            return;
        }
        self.references = Rc::new(
            next.as_ref()
                .map_or_else(ReplyLinks::default, |(machine, cwd)| {
                    ReplyLinks::live(machine.clone(), cwd.clone(), owner)
                }),
        );
        self.metadata.clear();
        self.scope = next;
    }

    pub(super) fn references(&self) -> Rc<ReplyLinks> {
        self.references.clone()
    }
}

impl Conversation {
    pub(super) fn load_link_metadata(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some((machine, _)) = self.links.scope.clone() else {
            return;
        };
        for (_, link) in parse_user_message_links(text) {
            if self.links.metadata.contains_key(&link.url)
                || minicode_ui::markdown::LinkReferences::forge(&*self.links.references, &link.url)
                    .is_some()
            {
                continue;
            }
            let url = link.url;
            self.links.metadata.insert(url.clone(), None);
            let request = machine.0.read(cx).request::<LinksPreview>(
                &machine.1,
                LinksPreviewParams { url: url.clone() },
                cx,
            );
            let references = self.links.references.clone();
            cx.spawn(async move |view, cx| {
                let result = request.await.ok();
                let _ = view.update(cx, |view, cx| {
                    if !Rc::ptr_eq(&view.links.references, &references) {
                        return;
                    }
                    let metadata = result.map(|preview| LinkMeta {
                        title: preview.title,
                        favicon: preview
                            .favicon_data_url
                            .as_deref()
                            .and_then(|url| decode_favicon(url, cx)),
                        github: None,
                    });
                    view.links.metadata.insert(url, metadata);
                    cx.notify();
                });
            })
            .detach();
        }
    }
}

pub(super) fn sent_text(
    text: &str,
    selection: (&minicode_ui::text_selection::Selection, SharedString),
    look: Rc<MarkdownLook>,
    links: &Links,
    bubble_ink: Option<gpui::Hsla>,
) -> AnyElement {
    if let Some(message) = parse_user_message_link(text) {
        let metadata = parse_user_message_links(text)
            .into_iter()
            .filter_map(|(_, link)| {
                links
                    .metadata
                    .get(&link.url)
                    .map(|meta| (link.url, meta.clone()))
            })
            .collect();
        let look = bubble_ink.map_or_else(
            || look.clone(),
            |ink| {
                Rc::new(MarkdownLook {
                    ink,
                    link: ink,
                    ..(*look).clone()
                })
            },
        );
        return LinkedText {
            id: selection.1,
            message,
            metadata,
            look: LinkTextLook::MiniBot {
                look,
                selection: selection.0.clone(),
                references: links.references(),
            },
            open: Rc::new(|url, _, cx| cx.open_url(url)),
            marks: None,
            highlights: Default::default(),
        }
        .into_any_element();
    }
    minicode_ui::text_selection::selectable_text(
        Some(selection.0),
        selection.1,
        text.to_owned().into(),
        gpui::StyledText::new(text.to_owned()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn sent_and_reply_links_have_distinct_destinations_and_reply_marks(
        cx: &mut gpui::TestAppContext,
    ) {
        let mut session = super::super::tests::quiet_session(false);
        session.session.blocks = serde_json::from_value(serde_json::json!([
            {"role":"user","id":"u1","text":"See https://x.com/first and https://unknown.invalid/path.","turn":{"runId":"r1","state":"settled"}},
            {"role":"assistant","id":"a1","text":"[OpenAI docs](https://platform.openai.com/docs) and [PR](https://github.com/acme/app/pull/42)."}
        ])).expect("synthetic feed");
        let (_, cx) = super::super::tests::drawn(cx, session);
        cx.simulate_a11y_activation();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let links = cx
            .update(|window, _| minicode_ui::a11y::Tree::read(window))
            .expect("feed accessibility")
            .measurements();
        for (label, url) in [
            ("Open x.com", "https://x.com/first"),
            ("Open unknown.invalid", "https://unknown.invalid/path"),
            ("OpenAI docs", "https://platform.openai.com/docs"),
            ("PR", "https://github.com/acme/app/pull/42"),
        ] {
            let link = links
                .iter()
                .find(|node| node.control.role == "Link" && node.control.name == label)
                .unwrap_or_else(|| panic!("missing link {label}"));
            let [x, y, width, height] = link.bounds;
            cx.simulate_click(
                gpui::point(px((x + width / 2.) as f32), px((y + height / 2.) as f32)),
                gpui::Modifiers::none(),
            );
            assert_eq!(cx.opened_url().as_deref(), Some(url));
        }
        assert!(
            cx.debug_bounds("markdown-link-website-minicode/websites/openai.svg")
                .is_some()
        );
        assert!(cx.debug_bounds("markdown-link-forge").is_some());
    }
}
