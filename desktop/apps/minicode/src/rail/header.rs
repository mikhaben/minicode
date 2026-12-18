use super::*;

pub(super) fn project_counts(
    section: &str,
    counts: ProjectCounts,
    theme: &Theme,
    palette: minicode_ui::OrbPalette,
) -> impl IntoElement {
    let selector = format!("rail-project-count-{section}");
    let total = counts.total();
    let kinds = [
        (counts.needs, "needs you"),
        (counts.working, "working"),
        (counts.failed, "failed"),
        (counts.done, "done"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, kind)| format!("{count} {kind}"))
    .collect::<Vec<_>>()
    .join(", ");
    let fill = super::indicator::status_ink(counts.latest, theme, palette);
    let square = div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(16.))
        .h(px(16.))
        .px(px(3.))
        .rounded(RADIUS_DESKTOP.xs)
        .text_step(META_TEXT)
        .line_height(relative(1.))
        .font_weight(FontWeight::SEMIBOLD)
        .font_features(tabular_nums())
        .bg(fill)
        .text_color(theme.bg)
        .named(Role::Status, format!("{total} need attention: {kinds}"))
        .child(total.to_string());
    let group = format!("rail-project-counts-{section}");
    div()
        .id(SharedString::from(group.clone()))
        .debug_selector(move || group.clone())
        .flex_none()
        .flex()
        .items_center()
        .child(square)
}

pub(super) fn swap_on_hover(id: ElementId, resting: Icon, hovered: Icon) -> impl IntoElement {
    div()
        .id(id)
        .relative()
        .flex_none()
        .size(px(GLYPH_SLOT))
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .group_hover(HOVER_GROUP, |style| style.opacity(0.))
                .child(resting),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .opacity(0.)
                .group_hover(HOVER_GROUP, |style| style.opacity(1.))
                .child(hovered),
        )
}

pub(super) fn header_glyph(kind: &SectionKind, expanded: bool, theme: &Theme) -> (Icon, Icon) {
    let chevron = if expanded {
        HugeIcon::ChevronDown
    } else {
        HugeIcon::ChevronRight
    };
    let resting = match (kind, expanded) {
        (SectionKind::Reminders, _) => Icon::new(HugeIcon::Clock, px(GLYPH), theme.needs),
        (SectionKind::Pinned, _) => Icon::new(HugeIcon::Pin, px(GLYPH), theme.text),
        (_, true) => Icon::new(HugeIcon::ChevronDown, px(GLYPH), theme.text),
        (_, false) => Icon::new(HugeIcon::Folder, px(GLYPH), theme.text),
    };
    (resting, Icon::new(chevron, px(GLYPH), theme.text))
}

pub(super) fn header_title(title: &str, is_project: bool, theme: &Theme) -> AnyElement {
    div()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_step(TITLE_TEXT)
        .line_height(relative(TITLE_LEADING))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(if is_project {
            theme.text_tertiary
        } else {
            theme.text
        })
        .child(SharedString::from(title.to_owned()))
        .into_any_element()
}

pub(super) fn spinner(id: String, state: OrbState, family: OrbFamily, _: &gpui::App) -> AnyElement {
    Orb::new(ElementId::Name(id.into()))
        .state(state)
        .family(family)
        .into_any_element()
}

#[derive(IntoElement)]
pub(super) struct RowOrb {
    pub id: String,
    pub state: Option<OrbState>,
    pub selected: bool,
    pub draft: bool,
    pub family: OrbFamily,
}

impl gpui::RenderOnce for RowOrb {
    fn render(self, window: &mut Window, cx: &mut gpui::App) -> impl IntoElement {
        let now = cx.background_executor().now();
        let completion = window.use_keyed_state(
            SharedString::from(format!("{}-completion", self.id)),
            cx,
            |_, _| std::cell::Cell::new(false),
        );
        let opened_at = window.use_keyed_state(
            SharedString::from(format!("{}-opened-at", self.id)),
            cx,
            |_, _| std::cell::Cell::new(None::<std::time::Instant>),
        );
        if self.draft {
            completion.read(cx).set(false);
        }
        if !self.selected && self.state.is_none() {
            completion.read(cx).set(false);
        }
        if !self.selected || self.state.is_some() {
            opened_at.read(cx).set(None);
        }
        match self.state {
            Some(OrbState::Done) => completion.read(cx).set(true),
            Some(_) => completion.read(cx).set(false),
            None => {}
        }
        let mut opened = self.selected && completion.read(cx).get();
        if opened && opened_at.read(cx).get().is_none() {
            opened_at.read(cx).set(Some(now));
        }
        let elapsed = opened_at
            .read(cx)
            .get()
            .map_or(0., |at| now.duration_since(at).as_secs_f32());
        let fade = ((elapsed - minicode_ui::orb::HOLD as f32) / 0.75).clamp(0., 1.);
        if opened && fade >= 1. {
            completion.read(cx).set(false);
            opened_at.read(cx).set(None);
            opened = false;
        } else if opened {
            window.request_animation_frame();
        }
        let state = self.state.or_else(|| opened.then_some(OrbState::Done));
        div()
            .flex_none()
            .when(state.is_none(), |row| row.hidden())
            .children(state.map(|state| {
                let selector = format!("rail-orb-{}", self.id);
                let orb = Orb::new(format!(
                    "{}-{}",
                    self.id,
                    if opened { "opened" } else { "status" }
                ))
                .state(state)
                .family(self.family)
                .flat()
                .in_step_with(&crate::transcript::phase_key(&self.id))
                .size(px(minicode_ui::orb::DEFAULT_SIZE));
                let orb = if state == OrbState::Done {
                    if opened {
                        orb.then_idle()
                    } else {
                        orb.looping_done()
                    }
                } else {
                    orb
                };
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector({
                        let selector = selector.clone();
                        move || selector
                    })
                    .relative()
                    .opacity(if opened { 1. - fade } else { 1. })
                    .size(px(minicode_ui::orb::DEFAULT_SIZE))
                    .children(minicode_ui::locator::surface(
                        cx,
                        selector,
                        format!("{state:?}"),
                    ))
                    .child(div().relative().child(orb))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn toggling_vivid_status_does_not_change_orb_palette_or_rail_ink(
        cx: &mut gpui::TestAppContext,
    ) {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.update(|cx| {
            let mut prefs = crate::settings::appearance::Preferences::default();
            prefs.apply(cx);
            let before_palette = minicode_ui::orb_palette(cx);
            let before_ink =
                super::indicator::status_ink(RowIndicatorKind::Working, &theme, before_palette);
            prefs.vivid_status = true;
            prefs.apply(cx);
            assert!(vivid_status(cx));
            assert_eq!(minicode_ui::orb_palette(cx), before_palette);
            assert_eq!(
                super::indicator::status_ink(
                    RowIndicatorKind::Working,
                    &theme,
                    minicode_ui::orb_palette(cx)
                ),
                before_ink
            );
        });
    }

    struct CompletionRow {
        unseen: bool,
        selected: bool,
    }

    impl gpui::Render for CompletionRow {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .child(RowOrb {
                    id: "completion".into(),
                    state: self.unseen.then_some(OrbState::Done),
                    selected: self.selected,
                    draft: false,
                    family: OrbFamily::Dots,
                })
                .children((!self.unseen).then(|| {
                    div()
                        .debug_selector(|| "completion-time".into())
                        .child("now")
                }))
        }
    }

    #[gpui::test]
    fn side_panel_opening_an_unseen_row_retains_done_once_not_on_later_idle_visits(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            cx.set_global(minicode_theme::derive_theme(
                &minicode_theme::DEFAULT_APPEARANCE,
            ))
        });
        let (row, cx) = cx.add_window_view(|_, _| CompletionRow {
            unseen: true,
            selected: false,
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("rail-orb-completion").is_some());
        for (selected, expected) in [(true, true), (true, true), (false, false), (true, false)] {
            row.update(cx, |row, cx| {
                row.unseen = false;
                row.selected = selected;
                cx.notify();
            });
            cx.run_until_parked();
            assert_eq!(
                cx.debug_bounds("rail-orb-completion").is_some(),
                expected,
                "selected={selected}"
            );
            assert!(
                cx.debug_bounds("completion-time").is_some(),
                "time after seen, selected={selected}"
            );
        }
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(3));
        cx.run_until_parked();
        assert!(cx.debug_bounds("rail-orb-completion").is_none());
        assert!(cx.debug_bounds("completion-time").is_some());
    }

    struct StatusRow(OrbState);

    impl gpui::Render for StatusRow {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().p(px(8.)).child(RowOrb {
                id: "status".into(),
                state: Some(self.0),
                selected: false,
                draft: false,
                family: OrbFamily::Dots,
            })
        }
    }

    const SIDE_SAMPLES: u32 = 12;
    const SAMPLE_STEP: std::time::Duration = std::time::Duration::from_millis(370);

    fn mean_painted_side(state: OrbState, cx: &mut gpui::TestAppContext) -> f32 {
        cx.update(|cx| {
            cx.set_global(minicode_theme::derive_theme(
                &minicode_theme::DEFAULT_APPEARANCE,
            ))
        });
        let (row, cx) = cx.add_window_view(|_, _| StatusRow(state));
        cx.run_until_parked();
        let slot = cx
            .debug_bounds("rail-orb-status")
            .expect("the rail orb is drawn");
        let mut total = 0.;
        for _ in 0..SIDE_SAMPLES {
            cx.executor().advance_clock(SAMPLE_STEP);
            row.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
            let painted = cx.update(|window, _| {
                let scale = window.scale_factor();
                window
                    .painted_quads()
                    .iter()
                    .map(|quad| {
                        gpui::Bounds::new(
                            gpui::point(
                                px(quad.bounds.origin.x.0 / scale),
                                px(quad.bounds.origin.y.0 / scale),
                            ),
                            gpui::size(
                                px(quad.bounds.size.width.0 / scale),
                                px(quad.bounds.size.height.0 / scale),
                            ),
                        )
                    })
                    .filter(|quad| slot.contains(&quad.center()))
                    .reduce(|a, b| a.union(&b))
                    .expect("the rail orb paints its dots")
            });
            total += (painted.size.width.as_f32() * painted.size.height.as_f32()).sqrt();
        }
        total / SIDE_SAMPLES as f32
    }

    #[gpui::test]
    fn a_background_rail_orb_fills_its_slot_like_a_working_one(
        working: &mut gpui::TestAppContext,
        background: &mut gpui::TestAppContext,
    ) {
        let working = mean_painted_side(OrbState::Working, working);
        let background = mean_painted_side(OrbState::Background, background);
        assert!(
            background >= working * 0.85,
            "a Background rail orb paints {background:.1} pt on average against Working's {working:.1} pt"
        );
    }
}
