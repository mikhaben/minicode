use std::rc::Rc;

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, PathPromptOptions,
    Render, Role, Subscription, Window, div, prelude::*, px,
};
use minicode_app_client::rules::appearance::{
    HexColor, Mascot, PROJECT_MASCOTS, ProjectAppearance, ProjectIcon, ProjectMark,
    resolve_project_appearance,
};
use minicode_connection::minicode_protocol::sessions::{
    ProjectIdentity, ProjectLogoParams, ProjectUpdateParams, ProjectsLogoClear, ProjectsLogoSet,
};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::menu::{MenuEntry, MenuItem};
use minicode_ui::{Field, FieldEvent, FieldKind, theme};

use super::{MarkPlace, ProjectImages, logos, metadata, project_mark};
use crate::machine::Machine;
use crate::sessions::ProjectLook;
use crate::settings::color_picker::{ColorPicker, Picked};
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_11, PX_12, TypeScaled};
use minicode_ui::{InputLook, TextInput};

pub enum Event {
    Close,
    Background,
}

pub struct AppearanceControls {
    pub project: String,
    machine: Machine,
    id: String,
    look: ProjectLook,
    saved: ProjectLook,
    pub name: Entity<Field>,
    color: Entity<ColorPicker>,
    custom_open: bool,
    busy: bool,
    error: Option<String>,
    write_error: Option<String>,
    writes: Entity<metadata::ProjectWrites>,
    _events: Vec<Subscription>,
}

impl EventEmitter<Event> for AppearanceControls {}

impl Focusable for AppearanceControls {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl AppearanceControls {
    pub fn new(
        project: String,
        id: String,
        look: ProjectLook,
        machine: Machine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let appearance = resolve_project_appearance(&project, look.fields());
        let name = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_label("Group name");
            field.set_text(appearance.label, cx);
            field.select_range(0..field.text().len(), cx);
            field
        });
        let rgb = minicode_ui::paint_color(&appearance.color).to_rgb();
        let packed = ((rgb.r * 255.).round() as u32) << 16
            | ((rgb.g * 255.).round() as u32) << 8
            | (rgb.b * 255.).round() as u32;
        let color = cx.new(|cx| ColorPicker::new(packed, cx));
        let writes = metadata::writes(cx);
        let events = vec![
            cx.subscribe(&name, |this, _, event: &FieldEvent, cx| {
                if *event == FieldEvent::Submit {
                    this.commit_name(cx);
                    cx.emit(Event::Close);
                }
            }),
            cx.on_blur(&name.focus_handle(cx), window, |this, _, cx| {
                this.commit_name(cx)
            }),
            cx.subscribe(&color, |this, _, picked: &Picked, cx| {
                let color = format!("#{:06x}", picked.0);
                this.look.color_index = None;
                this.look.custom_color = Some(color.clone());
                this.save(
                    ProjectUpdateParams {
                        project_id: this.id.clone(),
                        custom_color: Some(color),
                        ..Default::default()
                    },
                    cx,
                );
            }),
            cx.subscribe(&writes, |this, _, result: &metadata::WriteResult, cx| {
                if result.project_id == this.id && result.machine == this.machine.id {
                    match &result.result {
                        Ok(look) => {
                            this.saved = look.clone();
                            this.write_error = None;
                        }
                        Err(error) => {
                            this.write_error = Some(error.clone());
                            this.look = this.saved.clone();
                            let label =
                                resolve_project_appearance(&this.project, this.look.fields()).label;
                            this.name.update(cx, |field, cx| field.set_text(label, cx));
                        }
                    }
                    cx.notify();
                }
            }),
        ];
        Self {
            project,
            machine,
            id,
            saved: look.clone(),
            look,
            name,
            color,
            custom_open: false,
            busy: false,
            error: cx
                .try_global::<ProjectImages>()
                .and_then(|images| images.0.borrow().problem()),
            write_error: None,
            writes,
            _events: events,
        }
    }

    fn save(&mut self, params: ProjectUpdateParams, cx: &mut Context<Self>) {
        self.writes.update(cx, |writes, cx| {
            writes.save(self.machine.clone(), params, cx)
        });
        cx.notify();
    }

    pub fn commit_name(&mut self, cx: &mut Context<Self>) {
        let value = self.name.read(cx).text().trim();
        let current = resolve_project_appearance(&self.project, self.look.fields()).label;
        if value == current {
            return;
        }
        let params = metadata::rename(self.id.clone(), value);
        self.look.label = params.label.clone();
        self.save(params, cx);
    }

    fn choose_logo(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose project logo".into()),
        });
        let project_id = self.id.clone();
        cx.spawn(async move |this, cx| {
            let upload = match picker.await {
                Ok(Ok(Some(paths))) if !paths.is_empty() => {
                    let source = paths[0].clone();
                    cx.background_executor()
                        .spawn(async move { logos::upload(&source, project_id).map(Some) })
                        .await
                }
                Ok(Ok(_)) => Ok(None),
                _ => Err("Could not open the image picker.".into()),
            };
            let request = this.update(cx, |this, cx| match upload {
                Ok(Some(params)) => Some(this.machine.request::<ProjectsLogoSet>(params, cx)),
                Ok(None) => None,
                Err(error) => {
                    this.error = Some(error);
                    None
                }
            });
            let result = match request {
                Ok(Some(request)) => request
                    .await
                    .map(|_| ())
                    .map_err(|error| format!("Saving the project logo failed: {error}")),
                _ => Ok(()),
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if let Err(error) = result {
                    this.error = Some(error);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn clear_logo(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        let request = self.machine.request::<ProjectsLogoClear>(
            ProjectLogoParams {
                project_id: self.id.clone(),
                app: None,
            },
            cx,
        );
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Err(error) => {
                        this.error = Some(format!("Removing the project logo failed: {error}"));
                    }
                    Ok(_) => this.logo_removed(cx),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl AppearanceControls {
    pub fn menu_entries(controls: &Entity<Self>, cx: &App) -> Vec<MenuEntry> {
        let identity = controls.read(cx).identity();
        let none = controls.downgrade();
        let mut entries = vec![
            MenuItem::new("None", move |_, cx| {
                let _ = none.update(cx, |this, cx| {
                    this.choose_identity(ProjectIdentity::None, cx)
                });
            })
            .selected(identity == ProjectIdentity::None)
            .into(),
        ];
        entries.push(MenuEntry::Heading("Image".into()));
        let image = controls.clone();
        entries.push(MenuEntry::Content(Rc::new(move |cx| {
            image.update(cx, |this, cx| {
                let has_logo = logos::shown(&this.project, cx).is_some();
                this.logo_row(has_logo, cx).into_any_element()
            })
        })));
        for (label, kind) in [
            ("Icon", ProjectIdentity::Icon),
            ("Mascot", ProjectIdentity::Mascot),
        ] {
            entries.push(MenuEntry::Heading(label.into()));
            let controls = controls.clone();
            entries.push(MenuEntry::Content(Rc::new(move |cx| {
                controls.update(cx, |this, cx| {
                    let appearance = resolve_project_appearance(&this.project, this.look.fields());
                    let choices = if kind == ProjectIdentity::Icon {
                        this.choices("project-icon", icon_choices(&appearance), cx)
                    } else {
                        this.choices("project-mascot", mascot_choices(&appearance), cx)
                    };
                    choices.into_any_element()
                })
            })));
        }
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Heading("Color".into()));
        let controls = controls.clone();
        entries.push(MenuEntry::Content(Rc::new(move |cx| {
            controls.update(cx, |this, cx| this.swatches(cx).into_any_element())
        })));
        entries
    }

    fn swatches(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let pick = cx.weak_entity();
        let custom_pick = cx.weak_entity();
        let custom = self.look.custom_color.as_deref().and_then(HexColor::parse);
        let look = *theme(cx);
        let swatches = crate::swatches::color_swatches(
            self.look.color_index,
            custom,
            &look,
            move |index, _, cx| {
                let _ = pick.update(cx, |this, cx| {
                    this.look.color_index = (index != 0).then_some(index as u32);
                    this.look.custom_color = None;
                    this.custom_open = false;
                    this.save(metadata::color(this.id.clone(), index), cx);
                });
            },
            move |_, cx| {
                let _ = custom_pick.update(cx, |this, cx| {
                    this.custom_open = !this.custom_open;
                    cx.notify();
                });
            },
            cx,
        );
        div()
            .child(swatches)
            .when(self.custom_open, |view| view.child(self.color.clone()))
    }

    fn logo_removed(&mut self, cx: &mut Context<Self>) {
        if self.identity() == ProjectIdentity::Logo {
            self.choose_identity(ProjectIdentity::None, cx);
        }
    }

    fn choose_identity(&mut self, identity: ProjectIdentity, cx: &mut Context<Self>) {
        self.look.identity = Some(identity);
        self.save(metadata::identity(self.id.clone(), identity), cx);
    }

    fn choose_icon(&mut self, icon: ProjectIcon, cx: &mut Context<Self>) {
        self.look.identity = Some(ProjectIdentity::Icon);
        self.look.icon = Some(icon.id().to_owned());
        self.save(metadata::icon(self.id.clone(), icon), cx);
    }

    fn choose_mascot(&mut self, mascot: &'static Mascot, cx: &mut Context<Self>) {
        self.look.identity = Some(ProjectIdentity::Mascot);
        self.look.mascot = Some(mascot.name.to_owned());
        self.save(metadata::mascot(self.id.clone(), mascot), cx);
    }

    fn identity(&self) -> ProjectIdentity {
        match self.look.identity {
            Some(ProjectIdentity::Unknown) | None => ProjectIdentity::None,
            Some(identity) => identity,
        }
    }

    fn choices(&self, key: &'static str, cells: Vec<Choice>, cx: &mut Context<Self>) -> gpui::Div {
        let theme = *theme(cx);
        minicode_ui::menu::picker::picker_grid().children(cells.into_iter().enumerate().map(
            |(index, choice)| {
                let selector = format!("{key}-{index}");
                let located = selector.clone();
                let Choice {
                    name,
                    selected,
                    mark,
                    pick,
                } = choice;
                let key_pick = pick.clone();
                minicode_ui::menu::picker::picker_glyph(
                    (key, index),
                    name.clone(),
                    selected,
                    &theme,
                )
                .children(minicode_ui::locator::locator(
                    cx,
                    minicode_ui::locator::Target::Press,
                    Some(located.into()),
                    name.clone().into(),
                ))
                .reachable(minicode_outline(&theme))
                .debug_selector(move || selector)
                .children(project_mark(&mark, px(CHOICE_MARK), MarkPlace::Leading, cx))
                .on_click(cx.listener(move |this, _, _, cx| pick(this, cx)))
                .on_key_down(cx.listener(
                    move |this, event: &gpui::KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            key_pick(this, cx);
                            cx.stop_propagation();
                        }
                    },
                ))
            },
        ))
    }

    fn logo_row(&self, has_logo: bool, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        use minicode_ui::menu::picker::{
            PickerRowState, picker_check, picker_detail, picker_mark, picker_row, picker_title,
        };
        let theme = *theme(cx);
        let mark = super::logo(&self.project, px(LOGO_MARK), cx).unwrap_or_else(|| {
            minicode_ui::Icon::new(
                minicode_ui::HugeIcon::ImagePlus,
                px(LOGO_MARK),
                theme.text_tertiary,
            )
            .into_any_element()
        });
        picker_row(
            "choose-project-logo",
            Role::Button,
            if has_logo {
                "Change project logo"
            } else {
                "Add project logo"
            },
            PickerRowState::Idle.disabled(self.busy),
            &theme,
        )
        .debug_selector(|| "choose-project-logo".to_owned())
        .items_center()
        .reachable(minicode_outline(&theme))
        .when(!self.busy, |row| {
            row.on_click(cx.listener(|this, _, _, cx| {
                this.choose_identity(ProjectIdentity::Logo, cx);
                this.choose_logo(cx);
            }))
        })
        .child(
            picker_mark(mark)
                .size(px(LOGO_MARK))
                .debug_selector(|| "choose-project-logo-mark".to_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(picker_title("Project logo", theme.text))
                .child(match &self.error {
                    Some(error) if !self.busy => picker_detail(error.clone(), &theme)
                        .text_color(theme.failed)
                        .debug_selector(|| "project-logo-error".to_owned()),
                    _ => picker_detail(
                        if self.busy {
                            "Saving image…"
                        } else {
                            super::logo_image::HINT
                        },
                        &theme,
                    ),
                }),
        )
        .when(has_logo, |row| {
            row.child(
                minicode_ui::IconButton::new(
                    "remove-project-logo",
                    minicode_ui::HugeIcon::Trash2,
                    px(14.),
                    "Remove project logo",
                )
                .disabled(self.busy)
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.clear_logo(cx);
                })),
            )
        })
        .child(picker_check(
            self.identity() == ProjectIdentity::Logo,
            &theme,
        ))
    }
}

type Pick = Rc<dyn Fn(&mut AppearanceControls, &mut Context<AppearanceControls>)>;

struct Choice {
    name: String,
    selected: bool,
    mark: ProjectMark,
    pick: Pick,
}

const CHOICE_MARK: f32 = 14.;
const LOGO_MARK: f32 = 20.;

fn pick(
    choose: impl Fn(&mut AppearanceControls, &mut Context<AppearanceControls>) + 'static,
) -> Pick {
    Rc::new(choose)
}

fn icon_choices(appearance: &ProjectAppearance) -> Vec<Choice> {
    ProjectIcon::ALL
        .into_iter()
        .map(|icon| {
            let mark = ProjectMark::Icon {
                icon,
                color: appearance.color.clone(),
            };
            Choice {
                name: format!("Icon {}", icon.label()),
                selected: mark == appearance.mark,
                mark,
                pick: pick(move |this, cx| this.choose_icon(icon, cx)),
            }
        })
        .collect()
}

fn mascot_choices(appearance: &ProjectAppearance) -> Vec<Choice> {
    PROJECT_MASCOTS
        .iter()
        .map(|mascot| {
            let mark = ProjectMark::Mascot {
                mascot,
                color: appearance.color.clone(),
            };
            Choice {
                name: format!("Mascot {}", mascot.name),
                selected: mark == appearance.mark,
                mark,
                pick: pick(move |this, cx| this.choose_mascot(mascot, cx)),
            }
        })
        .collect()
}

impl Render for AppearanceControls {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        div()
            .id("project-appearance-controls")
            .debug_selector(|| "project-appearance-controls".into())
            .named(Role::Group, "Project appearance")
            .flex()
            .flex_col()
            .gap_2()
            .text_color(theme.text)
            .text_step(PX_12)
            .child(TextInput::new(
                "project-appearance-name",
                self.name.clone(),
                InputLook::minicode(&theme)
                    .height(px(34.))
                    .padding_x(px(10.))
                    .radius(RADIUS_DESKTOP.md)
                    .fill(theme.fill_subtle),
            ))
            .children(
                self.error
                    .clone()
                    .or_else(|| self.write_error.clone())
                    .map(|error| div().text_step(PX_11).text_color(theme.failed).child(error)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};
    use minicode_connection::machines::{MachineId, Machines};

    struct LogoControls(Entity<AppearanceControls>);

    struct AppearanceMenu(Entity<AppearanceControls>);

    impl Render for AppearanceMenu {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            minicode_ui::menu::ActionMenu::new(
                "appearance-proof",
                minicode_ui::Anchor::Point(gpui::point(px(10.), px(10.))),
                "Project",
                |_, _, _| {},
            )
            .entry(MenuItem::submenu(
                "Appearance",
                AppearanceControls::menu_entries(&self.0, cx),
            ))
        }
    }

    struct Opened<'a> {
        _root: tempfile::TempDir,
        _runtime: tokio::runtime::Runtime,
        cx: &'a mut gpui::VisualTestContext,
    }

    #[gpui::test]
    fn removing_the_logo_of_a_project_shown_by_its_logo_picks_none(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("isolated appearance");
        cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
        let runtime = minicode_connection::runtime().expect("runtime");
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        let (root, cx) = cx.add_window_view(|window, cx| {
            LogoControls(cx.new(|cx| {
                AppearanceControls::new(
                    "/synthetic/project".into(),
                    "p".into(),
                    ProjectLook {
                        identity: Some(ProjectIdentity::Logo),
                        ..Default::default()
                    },
                    Machine {
                        machines,
                        id: MachineId::local(),
                    },
                    window,
                    cx,
                )
            }))
        });
        let controls = root.read_with(cx, |root, _| root.0.clone());
        controls.update(cx, |controls, cx| controls.logo_removed(cx));
        assert_eq!(
            controls.read_with(cx, |controls, _| controls.identity()),
            ProjectIdentity::None
        );
    }

    fn open_appearance(cx: &mut TestAppContext) -> Opened<'_> {
        let root = tempfile::tempdir().expect("isolated appearance");
        let runtime = minicode_connection::runtime().expect("runtime");
        cx.update(|cx| {
            crate::settings::runtime::init(root.path(), cx);
            cx.set_reduce_motion(true);
        });
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        let (_, cx) = cx.add_window_view(|window, cx| {
            AppearanceMenu(cx.new(|cx| {
                AppearanceControls::new(
                    "/synthetic/project".into(),
                    "p".into(),
                    ProjectLook {
                        identity: Some(ProjectIdentity::Mascot),
                        ..Default::default()
                    },
                    Machine {
                        machines,
                        id: MachineId::local(),
                    },
                    window,
                    cx,
                )
            }))
        });
        cx.run_until_parked();
        let trigger = cx
            .debug_bounds("appearance-proof-item-0")
            .expect("Appearance row");
        cx.simulate_click(trigger.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        Opened {
            _root: root,
            _runtime: runtime,
            cx,
        }
    }

    #[gpui::test]
    fn the_none_row_has_no_empty_icon_column_and_the_logo_mark_spans_both_lines(
        cx: &mut TestAppContext,
    ) {
        let opened = open_appearance(cx);
        let cx = opened.cx;
        let none = cx
            .debug_bounds("appearance-proof-submenu-0-item-0")
            .expect("None row");
        let label = cx
            .debug_bounds("appearance-proof-submenu-0-item-0-label")
            .expect("None label");
        assert_eq!(
            label.left(),
            none.left() + px(8.),
            "None starts at the row padding"
        );
        let row = cx.debug_bounds("choose-project-logo").expect("logo row");
        let mark = cx
            .debug_bounds("choose-project-logo-mark")
            .expect("logo mark");
        assert_eq!(mark.size.height, px(LOGO_MARK));
        assert!(
            (mark.center().y - row.center().y).abs() < px(0.5),
            "the mark sits between the title and detail lines: {mark:?} in {row:?}"
        );
    }

    #[gpui::test]
    fn leaving_none_for_the_appearance_grid_does_not_keep_none_filled(cx: &mut TestAppContext) {
        let opened = open_appearance(cx);
        let cx = opened.cx;
        let none = cx
            .debug_bounds("appearance-proof-submenu-0-item-0")
            .expect("None row");
        cx.simulate_mouse_move(none.center(), None, gpui::Modifiers::none());
        cx.run_until_parked();
        let grid = cx.debug_bounds("project-icon-0").expect("icon grid");
        cx.simulate_mouse_move(grid.center(), None, gpui::Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("appearance-proof-submenu-0-item-0")
                .is_some(),
            "the side menu remains open over its grid"
        );
        let filled = cx.update(|window, cx| {
            let theme = theme(cx);
            let scale = window.scale_factor();
            window.painted_quads().iter().any(|quad| {
                [theme.fill_selected, theme.fill_subtle, theme.fill_control]
                    .into_iter()
                    .any(|fill| quad.background.as_solid() == Some(fill))
                    && (quad.bounds.origin.y.0 / scale - f32::from(none.top())).abs() < 0.5
                    && (quad.bounds.size.height.0 / scale - f32::from(none.size.height)).abs() < 0.5
            })
        });
        assert!(
            !filled,
            "None is neither picked nor under the pointer nor keyboard-active"
        );
    }

    impl Render for LogoControls {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |controls, cx| {
                let has_logo = logos::shown(&controls.project, cx).is_some();
                controls.logo_row(has_logo, cx)
            })
        }
    }

    #[gpui::test]
    fn removing_the_project_logo_is_named_and_a_failed_removal_keeps_it_and_says_why(
        cx: &mut TestAppContext,
    ) {
        use minicode_ui::locator::{self, Find, Target};

        let root = tempfile::tempdir().expect("isolated logo controls");
        let runtime = minicode_connection::runtime().expect("disconnected runtime");
        let source = root.path().join("logo.svg");
        std::fs::write(&source, br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><path d="M0 0h8v8H0z"/></svg>"#).expect("synthetic logo");
        cx.update(|cx| {
            crate::settings::runtime::init(root.path(), cx);
            locator::start_locating(cx);
            logos::seed("/project", source.clone(), cx);
        });
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        let (_, cx) = cx.add_window_view(|window, cx| {
            LogoControls(cx.new(|cx| {
                AppearanceControls::new(
                    "/project".into(),
                    "p".into(),
                    ProjectLook {
                        identity: Some(ProjectIdentity::Logo),
                        ..Default::default()
                    },
                    Machine {
                        machines,
                        id: MachineId::local(),
                    },
                    window,
                    cx,
                )
            }))
        });
        let target = minicode_launch::testing::locate(
            cx,
            &Find::Label("Remove project logo".into()),
            Some(Target::Press),
        )
        .expect("the real remove-logo action has a distinct accessible name");
        cx.update(|window, cx| locator::press(&target, window, cx));
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| logos::shown("/project", cx)),
            Some(logos::Shown::Read(source))
        );
        assert!(
            minicode_launch::testing::locate(
                cx,
                &Find::Label("Remove project logo".into()),
                Some(Target::Press)
            )
            .is_some()
        );
        assert!(
            cx.debug_bounds("project-logo-error").is_some(),
            "an unreachable machine's refusal is shown, not swallowed"
        );
    }

    #[gpui::test]
    fn project_name_commits_on_enter_not_on_each_typed_character(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("isolated project identity");
        let runtime = minicode_connection::runtime().expect("disconnected test runtime");
        cx.update(|cx| {
            crate::settings::runtime::init(root.path(), cx);
            minicode_ui::field::bind_keys(cx);
        });
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        let (controls, cx) = cx.add_window_view(|window, cx| {
            AppearanceControls::new(
                "/project".into(),
                "p".into(),
                ProjectLook {
                    label: Some("Project".into()),
                    ..Default::default()
                },
                Machine {
                    machines,
                    id: MachineId::local(),
                },
                window,
                cx,
            )
        });
        let field = controls.read_with(cx, |controls, _| controls.name.clone());
        controls.update_in(cx, |_, window, cx| {
            window.focus(&field.focus_handle(cx), cx)
        });
        cx.simulate_input("Renamed");
        assert_eq!(
            controls
                .read_with(cx, |controls, _| controls.look.label.clone())
                .as_deref(),
            Some("Project")
        );
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(
            controls
                .read_with(cx, |controls, _| controls.look.label.clone())
                .as_deref(),
            Some("Project")
        );
        assert!(controls.read_with(cx, |controls, _| controls.write_error.is_some()));
    }

    fn sections(
        project: &str,
        identity: ProjectIdentity,
        machines: &Entity<Machines>,
        cx: &mut TestAppContext,
    ) -> (Vec<String>, usize) {
        let machines = machines.clone();
        let machine = if project.starts_with(crate::scope::REMOTE_PATH_PREFIX) {
            MachineId("other".into())
        } else {
            MachineId::local()
        };
        let project = project.to_owned();
        let (controls, cx) = cx.add_window_view(|window, cx| {
            AppearanceControls::new(
                project,
                "p".into(),
                ProjectLook {
                    identity: Some(identity),
                    ..Default::default()
                },
                Machine {
                    machines,
                    id: machine,
                },
                window,
                cx,
            )
        });
        cx.run_until_parked();
        let entries = cx.read(|cx| AppearanceControls::menu_entries(&controls, cx));
        let headings = entries
            .iter()
            .filter_map(|entry| match entry {
                MenuEntry::Heading(label) => Some(label.to_string()),
                _ => None,
            })
            .collect();
        let panels = entries
            .iter()
            .filter(|entry| matches!(entry, MenuEntry::Content(_)))
            .count();
        (headings, panels)
    }

    #[gpui::test]
    fn the_appearance_submenu_always_offers_color_for_every_identity(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("isolated project identity");
        let runtime = minicode_connection::runtime().expect("disconnected test runtime");
        cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        for identity in [
            ProjectIdentity::None,
            ProjectIdentity::Icon,
            ProjectIdentity::Mascot,
            ProjectIdentity::Logo,
        ] {
            assert_eq!(
                sections("/project", identity, &machines, cx),
                (
                    vec![
                        "Image".into(),
                        "Icon".into(),
                        "Mascot".into(),
                        "Color".into()
                    ],
                    4
                )
            );
        }
    }

    #[gpui::test]
    fn a_remote_project_offers_its_machines_logo_like_a_local_one(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("isolated remote identity");
        let runtime = minicode_connection::runtime().expect("disconnected test runtime");
        cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        assert_eq!(
            sections(
                "remote://other/project",
                ProjectIdentity::Mascot,
                &machines,
                cx
            ),
            (
                vec![
                    "Image".into(),
                    "Icon".into(),
                    "Mascot".into(),
                    "Color".into()
                ],
                4
            )
        );
    }
}
