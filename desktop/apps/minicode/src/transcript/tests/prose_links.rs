use super::*;
use gpui::frame_stats;
use minicode_launch::headless::Capture;
use minicode_ui::a11y::Tree;

fn links(cx: &mut VisualTestContext) -> Vec<minicode_ui::a11y::MeasuredControl> {
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| Tree::read(window))
        .expect("feed accessibility")
        .measurements()
        .into_iter()
        .filter(|node| node.control.role == "Link")
        .collect()
}

#[gpui::test]
fn user_and_agent_messages_open_each_link_and_show_service_marks(cx: &mut TestAppContext) {
    let mut transcript = Transcript::default();
    transcript.sync(&session(json!([
        {"role":"user","id":"u1","text":"See https://x.com/first, https://x.com/second"},
        {"role":"assistant","id":"a1","text":"[OpenAI docs](https://platform.openai.com/docs) and https://reddit.com/r/rust"}
    ])));
    for (url, title) in [
        ("https://x.com/first", "First account"),
        ("https://x.com/second", "Second account"),
    ] {
        transcript.set_link(
            url.into(),
            crate::link_preview::LinkMeta {
                title: Some(title.into()),
                ..Default::default()
            },
        );
    }
    let (_, cx) = mount_transcript(transcript, cx);
    let found = links(cx);
    assert_eq!(found.len(), 4, "both message types expose each destination");
    for (label, url) in [
        ("Open First account", "https://x.com/first"),
        ("Open Second account", "https://x.com/second"),
        ("OpenAI docs", "https://platform.openai.com/docs"),
        ("https://reddit.com/r/rust", "https://reddit.com/r/rust"),
    ] {
        let node = found
            .iter()
            .find(|node| node.control.name == label)
            .expect(label);
        let [x, y, width, height] = node.bounds;
        cx.simulate_click(
            point(px((x + width / 2.) as f32), px((y + height / 2.) as f32)),
            Modifiers::none(),
        );
        assert_eq!(cx.opened_url().as_deref(), Some(url));
    }
    for selector in [
        "markdown-link-website-minicode/websites/openai.svg",
        "markdown-link-website-minicode/websites/reddit.svg",
    ] {
        assert!(
            cx.debug_bounds(selector).is_some(),
            "agent service mark {selector}"
        );
    }
}

#[gpui::test]
fn prose_links_use_the_feeds_existing_web_and_file_actions(cx: &mut TestAppContext) {
    let url = "https://github.com/Blade-Labs/zeroh/pull/2048";
    let path = "/Users/synthetic/Projects/demo/index.html";
    let (seen, cx) = mount(&asked_and_answered(&format!("{url}\n\n**{path}**")), cx);
    let found = links(cx);
    let mut labels: Vec<_> = found
        .iter()
        .map(|node| node.control.name.as_str())
        .collect();
    labels.sort_unstable();
    assert_eq!(labels, [path, url]);
    for target in [url, path] {
        let node = found
            .iter()
            .find(|node| node.control.name == target)
            .expect("prose link");
        let [x, y, width, height] = node.bounds;
        cx.simulate_click(
            point(px((x + width / 2.) as f32), px((y + height / 2.) as f32)),
            Modifiers::none(),
        );
    }
    assert_eq!(cx.opened_url().as_deref(), Some(url));
    assert_eq!(
        *seen.opened.borrow(),
        [CodePath {
            path: path.into(),
            line: None
        }]
    );
    assert!(cx.debug_bounds("markdown-link-forge").is_some());
}

#[gpui::test]
fn prose_links_trim_punctuation_balance_parentheses_and_leave_code_and_commands_alone(
    cx: &mut TestAppContext,
) {
    let reply = "https://example.invalid/period. https://example.invalid/comma, (https://example.invalid/paren) https://example.invalid/a(b). https://example.invalid/colon:\n\n/var/log/build.txt, ~/projects/demo/main.rs. /compact\n\n`https://example.invalid/code`\n\n```text\nhttps://example.invalid/fence\n/var/log/fence.txt\n```";
    let (_, cx) = mount(&asked_and_answered(reply), cx);
    let mut actual: Vec<_> = links(cx)
        .into_iter()
        .map(|node| node.control.name)
        .collect();
    actual.sort_unstable();
    let mut expected = [
        "https://example.invalid/period",
        "https://example.invalid/comma",
        "https://example.invalid/paren",
        "https://example.invalid/a(b)",
        "https://example.invalid/colon",
        "/var/log/build.txt",
        "~/projects/demo/main.rs",
    ]
    .map(str::to_owned)
    .to_vec();
    expected.sort_unstable();
    assert_eq!(actual, expected);
}

#[gpui::test]
fn prose_file_links_keep_the_sessions_remote_machine_and_home(cx: &mut TestAppContext) {
    let mut source = asked_and_answered("/etc/demo/config.toml and ~/projects/demo/index.html");
    source.session.cwd = "remote://boreal/home/demo/project".into();
    let (seen, cx) = mount(&source, cx);
    for node in links(cx) {
        let [x, y, width, height] = node.bounds;
        cx.simulate_click(
            point(px((x + width / 2.) as f32), px((y + height / 2.) as f32)),
            Modifiers::none(),
        );
    }
    let mut opened: Vec<_> = seen
        .opened
        .borrow()
        .iter()
        .map(|path| path.path.as_str())
        .map(str::to_owned)
        .collect();
    opened.sort_unstable();
    assert_eq!(
        opened,
        [
            "remote://boreal/etc/demo/config.toml",
            "remote://boreal/home/demo/projects/demo/index.html"
        ]
    );
    assert!(
        cx.opened_url().is_none(),
        "remote prose paths never leave for the local browser"
    );
}

fn painted_marks(blocks: Value) -> Vec<gpui::Hsla> {
    let marks = Rc::new(RefCell::new(Vec::new()));
    frame_stats::enable();
    frame_stats::observe_draws({
        let marks = marks.clone();
        move |scene, _, scale, _, _| {
            let mut drawn = scene
                .monochrome_sprites
                .iter()
                .filter(|sprite| frame_stats::is_svg_tile(sprite.tile))
                .map(|sprite| {
                    (
                        sprite.bounds.map(|side| (side.0 / scale).round() as i32),
                        sprite.color,
                    )
                })
                .filter(|(bounds, color)| {
                    bounds.size.width == 14 && bounds.size.height == 14 && color.a == 1.
                })
                .collect::<Vec<_>>();
            drawn.sort_by_key(|(bounds, _)| (bounds.origin.y, bounds.origin.x));
            *marks.borrow_mut() = drawn.into_iter().map(|(_, color)| color).collect();
        }
    });
    let mut capture = Capture::new(minicode_ui::IconAssets);
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    capture.app().update(|cx| {
        cx.set_global(theme);
        cx.set_reduce_motion(true);
        minicode_ui::screenshot::enter_capture_mode(cx);
    });
    capture.open(gpui::WindowAppearance::Dark, move |_, _| {
        let mut transcript = Transcript::default();
        transcript.sync(&session(blocks));
        Host::new(transcript)
    });
    capture.settle("message link marks");
    frame_stats::stop_observing_draws();
    marks.take()
}

#[test]
fn a_replys_service_marks_use_the_same_ink_as_the_users_own_message() {
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    let sent = painted_marks(json!([
        {"role":"user", "id":"u1", "text":"See https://x.com/a https://huggingface.co/docs"}
    ]));
    let reply = painted_marks(json!([
        {"role":"assistant", "id":"a1", "text":"[X](https://x.com/a) [Hugging Face](https://huggingface.co/docs) [PR](https://github.com/synthetic/repo/pull/42)"}
    ]));
    assert_eq!(sent, [theme.text; 2]);
    assert_eq!(reply, [theme.text; 3]);
}

#[test]
fn a_replys_globe_and_file_marks_keep_the_link_ink() {
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    let reply = painted_marks(json!([
        {"role":"assistant", "id":"a1", "text":"[Unknown](https://example.invalid/page) [Folder](/tmp/p1/src)"}
    ]));
    assert_eq!(reply, [theme.link; 2]);
}
