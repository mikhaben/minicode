use gpui::{Context, IntoElement, Render, TestAppContext, Window, div, prelude::*, px};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::controls::{
    Segmented, SegmentedLook, Select, SelectLook, SettingsLook, SettingsNav, SettingsNavGroup,
    SettingsNavItem, Slider, SliderLook, Toggle, ToggleLook,
};
use minicode_ui::locator::{self, Find, Target};

#[derive(Default)]
struct Controls {
    on: bool,
    disabled: bool,
    segment: usize,
}

impl Render for Controls {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        locator::begin_frame(cx);
        let look = derive_theme(&DEFAULT_APPEARANCE);
        let this = cx.entity();
        let segments = cx.entity();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .w(px(400.))
            .child(
                Toggle::new(
                    "changes",
                    "Changed files card",
                    self.on,
                    ToggleLook::minicode(&look),
                )
                .disabled(self.disabled)
                .on_change(move |on, _, cx| {
                    this.update(cx, |this, cx| {
                        this.on = on;
                        cx.notify();
                    })
                }),
            )
            .child(Slider::new(
                "opacity",
                "Sidebar opacity",
                0.0..=1.0,
                0.1,
                0.5,
                SliderLook::minicode(&look),
            ))
            .child(Select::new(
                "theme",
                "Theme",
                vec![(0, "Dark".into()), (1, "Light".into())],
                0,
                SelectLook::minicode(&look),
            ))
            .child(SettingsNav::new(
                "settings-nav",
                vec![SettingsNavGroup {
                    heading: None,
                    items: ["General", "Appearance"]
                        .map(|name| SettingsNavItem {
                            id: name.into(),
                            label: name.into(),
                            icon: None,
                            lead: None,
                            trailing: None,
                        })
                        .into(),
                }],
                "Appearance",
                SettingsLook::minicode(&look),
            ))
            .child(
                Segmented::new(
                    "scope",
                    "Show project background on",
                    vec![(0, "Empty chats".into()), (1, "All chats".into())],
                    self.segment,
                    SegmentedLook::minicode(&look),
                )
                .on_change(move |value, _, cx| {
                    segments.update(cx, |this, cx| {
                        this.segment = *value;
                        cx.notify();
                    })
                }),
            )
    }
}

#[gpui::test]
fn a_segmented_group_and_its_real_options_are_reachable(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
        locator::start_locating(cx);
    });
    let (controls, cx) = cx.add_window_view(|_, _| Controls::default());
    cx.run_until_parked();
    assert!(cx.read(|cx| {
        locator::find(
            locator::located(cx),
            &Find::Label("Show project background on".into()),
            Some(Target::Surface),
        )
        .is_some()
    }));
    let option = cx
        .read(|cx| {
            locator::find(
                locator::located(cx),
                &Find::Id("scope-option-1".into()),
                Some(Target::Press),
            )
            .cloned()
        })
        .expect("the real All chats option");
    cx.update(|window, cx| locator::press(&option, window, cx));
    assert_eq!(controls.read_with(cx, |this, _| this.segment), 1);
}

struct DisabledMenu;

impl Render for DisabledMenu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use minicode_ui::{ActionMenu, Anchor, MenuItem};
        locator::begin_frame(cx);
        div().size_full().child(
            ActionMenu::new(
                "disabled-menu",
                Anchor::Point(gpui::point(px(100.), px(100.))),
                "Disabled actions",
                |_, _, _| {},
            )
            .entries(vec![
                MenuItem::new("Unavailable", |_, _| {
                    panic!("a disabled menu item cannot be invoked")
                })
                .disabled(true)
                .into(),
            ]),
        )
    }
}

#[gpui::test]
fn a_disabled_menu_item_is_not_advertised_as_a_replay_action(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
        locator::start_locating(cx);
    });
    let (_, cx) = cx.add_window_view(|_, _| DisabledMenu);
    cx.run_until_parked();
    assert!(cx.read(|cx| {
        locator::find(
            locator::located(cx),
            &Find::Label("Unavailable".into()),
            Some(Target::Press),
        )
        .is_none()
    }));
    assert!(cx.read(|cx| {
        locator::find(
            locator::located(cx),
            &Find::Label("Unavailable".into()),
            Some(Target::Surface),
        )
        .is_some()
    }));
}

#[gpui::test]
fn capture_locators_follow_real_controls_and_only_the_selected_settings_tab(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
        locator::start_locating(cx);
    });
    let (controls, cx) = cx.add_window_view(|_, _| Controls::default());
    cx.run_until_parked();
    let items = cx.update(|_, cx| locator::located(cx).to_vec());
    let toggle = locator::find(
        &items,
        &Find::Label("Changed files".into()),
        Some(Target::Press),
    )
    .expect("visible switch")
    .clone();
    assert!(locator::find(&items, &Find::Label("Sidebar opacity".into()), None).is_some());
    assert!(
        locator::find(
            &items,
            &Find::Label("Theme: Dark".into()),
            Some(Target::Press)
        )
        .is_some()
    );
    assert!(
        locator::find(
            &items,
            &Find::Id("settings-nav-current-Appearance".into()),
            Some(Target::Surface)
        )
        .is_some()
    );
    assert!(
        locator::find(
            &items,
            &Find::Id("settings-nav-current-General".into()),
            None
        )
        .is_none()
    );
    cx.update(|window, cx| locator::press(&toggle, window, cx));
    cx.run_until_parked();
    assert!(controls.read_with(cx, |this, _| this.on));
    controls.update(cx, |this, cx| {
        this.disabled = true;
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let items = locator::located(cx);
        assert!(locator::find(items, &Find::Id("changes".into()), Some(Target::Press)).is_none());
        assert!(locator::find(items, &Find::Id("changes".into()), Some(Target::Surface)).is_some());
    });
}
