use super::*;

impl Workspace {
    pub(in crate::workspace) fn project_rail_menu(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<ActionMenu> {
        let workspace = cx.entity().downgrade();
        let close = move |reason: Dismiss, _: &mut Window, cx: &mut App| {
            let _ = workspace.update(cx, |workspace, cx| {
                if reason == Dismiss::Outside {
                    workspace.commit_group_name(cx);
                }
                if reason == Dismiss::Outside
                    && let Some(appearance) = &workspace.projects_ui.appearance
                {
                    appearance
                        .controls
                        .update(cx, |controls, cx| controls.commit_name(cx));
                }
                workspace.close_rail_menu(cx)
            });
        };
        let act = |cx: &mut Context<Self>, run: RailAction| {
            let workspace = cx.entity().downgrade();
            move |window: &mut Window, cx: &mut App| {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.projects_ui.menu = None;
                    run(workspace, window, cx);
                });
            }
        };
        match self.projects_ui.menu.as_ref()? {
            RailMenu::Project { path, at } => {
                let (made, made_at) = (path.clone(), *at);
                let mut groups = vec![MenuEntry::Item(
                    MenuItem::new(
                        NEW_GROUP_ITEM,
                        act(
                            cx,
                            Rc::new(move |workspace, _, cx| {
                                workspace.create_project_group(Some(&made), made_at, cx)
                            }),
                        ),
                    )
                    .icon(HugeIcon::Plus),
                )];
                let current = self.projects.group_of(path);
                if !self.projects.groups.is_empty() {
                    groups.push(MenuEntry::Separator);
                }
                for group in &self.projects.groups {
                    let (moved, id) = (path.clone(), group.id.clone());
                    groups.push(
                        MenuItem::new(
                            group.name.clone(),
                            act(
                                cx,
                                Rc::new(move |workspace, _, cx| {
                                    workspace.assign_project_group(&moved, Some(&id), cx)
                                }),
                            ),
                        )
                        .selected(current == Some(group.id.as_str()))
                        .into(),
                    );
                }
                if !self.projects.groups.is_empty() {
                    groups.push(MenuEntry::Separator);
                }
                let freed = path.clone();
                groups.push(
                    MenuItem::new(
                        UNGROUPED,
                        act(
                            cx,
                            Rc::new(move |workspace, _, cx| {
                                workspace.assign_project_group(&freed, None, cx)
                            }),
                        ),
                    )
                    .selected(current.is_none())
                    .into(),
                );
                let mut entries = Vec::new();
                if let Some(appearance) = self.project_appearance(path) {
                    let choices =
                        crate::project_appearance::controls::AppearanceControls::menu_entries(
                            &appearance,
                            cx,
                        );
                    let mark = resolve_project_appearance(
                        path,
                        self.sessions
                            .projects()
                            .iter()
                            .find(|project| project.cwd == *path)
                            .map(|project| project.look.fields())
                            .unwrap_or_default(),
                    )
                    .mark;
                    entries.push(
                        MenuItem::submenu("Appearance", choices)
                            .leading(move |cx| {
                                crate::project_appearance::project_mark(
                                    &mark,
                                    px(14.),
                                    crate::project_appearance::MarkPlace::Leading,
                                    cx,
                                )
                                .unwrap_or_else(|| div().into_any_element())
                            })
                            .into(),
                    );
                }
                if !path.starts_with(crate::scope::REMOTE_PATH_PREFIX) {
                    let controls = self.project_appearance(path);
                    entries.push(
                        MenuItem::new("Background image…", move |_, cx| {
                            if let Some(controls) = &controls {
                                controls.update(cx, |_, cx| {
                                    cx.emit(crate::project_appearance::controls::Event::Background)
                                });
                            }
                        })
                        .icon(HugeIcon::ImagePlus)
                        .into(),
                    );
                }
                entries.push(MenuEntry::Separator);
                entries.push(
                    MenuItem::submenu(MOVE_TO_GROUP, groups)
                        .icon(HugeIcon::FolderTree)
                        .into(),
                );
                let pinned = self.projects.is_pinned(path);
                let toggled = path.clone();
                entries.push(
                    MenuItem::new(
                        if pinned {
                            "Unpin project"
                        } else {
                            "Pin project"
                        },
                        act(
                            cx,
                            Rc::new(move |workspace, _, cx| {
                                workspace.toggle_project_pin(&toggled, cx)
                            }),
                        ),
                    )
                    .icon(if pinned {
                        HugeIcon::PinOff
                    } else {
                        HugeIcon::Pin
                    })
                    .into(),
                );
                if let Some(actions) = &self.projects_ui.actions
                    && actions.read(cx).is_open()
                {
                    let menu = actions.downgrade();
                    let pick: Pick = Rc::new(move |choice, window, cx| {
                        let _ = menu.update(cx, |menu, cx| menu.pick(choice, Some(window), cx));
                    });
                    entries.extend(actions.read(cx).entries(pick, cx));
                }
                let archived = path.clone();
                entries.push(MenuEntry::Separator);
                entries.push(
                    MenuItem::new(
                        "Archive",
                        act(
                            cx,
                            Rc::new(move |workspace, window, cx| {
                                workspace.archive_project(&archived, window, cx)
                            }),
                        ),
                    )
                    .icon(HugeIcon::Archive)
                    .into(),
                );
                Some(
                    ActionMenu::new(
                        "project-rail-menu",
                        Anchor::Point(*at),
                        "Project actions",
                        close,
                    )
                    .width(px(RAIL_MENU_WIDTH))
                    .header(div().children(self.project_appearance(path)))
                    .side(Side::Right, px(0.))
                    .align(Align::Start)
                    .entries(entries),
                )
            }
            RailMenu::Group { id, at } => {
                let group = self.projects.groups.iter().find(|group| group.id == *id)?;
                let look = *theme(cx);
                let workspace = cx.entity().downgrade();
                let custom = workspace.clone();
                let painted = id.clone();
                let swatches = swatches::color_swatches(
                    group.color_index,
                    group.custom_color.as_deref().and_then(HexColor::parse),
                    theme(cx),
                    move |index, _, cx| {
                        let _ = workspace.update(cx, |workspace, cx| {
                            workspace.set_project_group_color(&painted, index, cx)
                        });
                    },
                    move |_, cx| {
                        let _ = custom
                            .update(cx, |workspace, cx| workspace.toggle_group_colour_picker(cx));
                    },
                    cx,
                );
                let deleted = id.clone();
                let delete = MenuItem::new(
                    "Delete group",
                    act(
                        cx,
                        Rc::new(move |workspace, _, cx| {
                            workspace.delete_project_group(&deleted, cx)
                        }),
                    ),
                )
                .icon(HugeIcon::Trash2)
                .hint("Projects will become ungrouped")
                .danger(true);
                Some(
                    ActionMenu::new(
                        "project-group-menu",
                        Anchor::Point(*at),
                        "Project group actions",
                        close,
                    )
                    .side(Side::Right, px(0.))
                    .align(Align::Start)
                    .header(
                        div().children(self.projects_ui.group_name.clone()).child(
                            swatches.children(self.group_colour_picker(id)).child(
                                self.group_mascots(
                                    id,
                                    project_mascot(&group.id, group.mascot.as_deref()).name,
                                    &group.paint(),
                                    &look,
                                    cx,
                                ),
                            ),
                        ),
                    )
                    .entry(MenuEntry::Separator)
                    .entry(delete),
                )
            }
        }
    }
}
