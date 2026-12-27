use super::*;
use gpui::frame_stats;
use minicode_launch::headless::Capture;

#[derive(Clone, Debug, Default, PartialEq)]
struct Inks {
    dots: Vec<gpui::Hsla>,
    words: Vec<gpui::Hsla>,
}

struct Layer {
    host: Entity<Host>,
}

impl Render for Layer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.host.read_with(cx, |host, cx| {
            host.history.then(|| {
                host.transcript.history_title(
                    host.ticked.as_ref(),
                    &host.theme,
                    cx.background_executor().now(),
                    false,
                )
            })
        });
        let theme = *minicode_ui::theme(cx);
        minicode_ui::orb::layer(
            "vivid-contract-orbs",
            minicode_ui::orb::layer_root(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .text_color(theme.text)
                    .children(title)
                    .child(self.host.clone()),
            ),
        )
    }
}

fn rendered(vivid: bool, history: bool) -> Inks {
    let root = tempfile::tempdir().expect("isolated appearance");
    let inks = Rc::new(RefCell::new(Inks::default()));
    frame_stats::enable();
    frame_stats::observe_draws({
        let inks = inks.clone();
        move |scene, _, scale, _, _| {
            *inks.borrow_mut() = Inks {
                dots: scene
                    .quads
                    .iter()
                    .filter(|quad| {
                        quad.bounds.size.width.0 < 5. * scale
                            && quad.bounds.size.height.0 < 5. * scale
                    })
                    .filter_map(|quad| quad.background.as_solid())
                    .collect(),
                words: scene
                    .monochrome_sprites
                    .iter()
                    .filter(|sprite| !frame_stats::is_svg_tile(sprite.tile))
                    .map(|sprite| sprite.color)
                    .collect(),
            };
        }
    });
    let mut capture = Capture::new(minicode_ui::IconAssets);
    capture.app().update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        minicode_ui::screenshot::enter_capture_mode(cx);
        let mut prefs = cx
            .global::<crate::settings::appearance::Preferences>()
            .clone();
        prefs.vivid_status = vivid;
        prefs.hue = DEFAULT_APPEARANCE.hue;
        prefs.saturation = DEFAULT_APPEARANCE.saturation;
        prefs.lightness = DEFAULT_APPEARANCE.lightness;
        prefs.orb_palette = "mono".into();
        prefs.apply(cx);
    });
    capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
        let mut host_session = session(json!([
            {"role":"user", "id":"u1", "text":"Inspect", "turn":{"runId":"run", "state":"running"}},
            {"role":"reasoning", "id":"r1", "text":"Thinking", "streaming":true}
        ]));
        host_session.status =
            minicode_connection::minicode_protocol::sessions::SessionStatus::Running;
        host_session.session.busy = true;
        let mut transcript = Transcript::default();
        transcript.sync(&host_session);
        if history {
            transcript.toggle_history("agent:u1", minicode_ui::focus::ButtonFocus::new(cx));
        }
        let theme = *minicode_ui::theme(cx);
        let host = cx.new(|_| Host {
            transcript,
            seen: Rc::new(Seen::default()),
            ticked: Some(Ticked::still(&WorkStatus {
                key: "thinking".into(),
                label: "Thinking…".into(),
                live: true,
                wave: false,
            })),
            approvals: Vec::new(),
            editing: false,
            drafts: Vec::new(),
            notes: Vec::new(),
            opened: Vec::new(),
            native_ticked: HashMap::new(),
            photos_opened: Vec::new(),
            galleries_opened: Vec::new(),
            videos_played: Vec::new(),
            user_accent: false,
            history,
            theme,
            notes_enabled: false,
            find: None,
            shown_tasks: None,
            appear: false,
        });
        Layer { host }
    });
    capture.settle("neutral feed and turn history");
    frame_stats::stop_observing_draws();
    let value = inks.borrow().clone();
    assert!(
        !value.dots.is_empty(),
        "the real feed/history orb must paint"
    );
    assert!(
        !value.words.is_empty(),
        "the real feed/history words must paint"
    );
    value
}

#[test]
fn vivid_status_does_not_recolour_the_feed_head_live_word_or_turn_history() {
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    let mut wrong = Vec::new();
    for history in [false, true] {
        let plain = rendered(false, history);
        let vivid = rendered(true, history);
        if vivid != plain {
            wrong.push(format!("Vivid recoloured history={history}"));
        }
        for (mode, inks) in [("plain", plain), ("vivid", vivid)] {
            if !inks.words.contains(&theme.text_tertiary) || inks.words.contains(&theme.working) {
                wrong.push(format!(
                    "history={history} {mode} words lost their neutral ink"
                ));
            }
            if inks.dots.iter().any(|ink| ink.s != theme.text.s) {
                wrong.push(format!(
                    "history={history} {mode} orb lost its neutral saturation"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
