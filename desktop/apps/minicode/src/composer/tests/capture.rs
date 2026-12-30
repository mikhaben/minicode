use super::*;

#[cfg(target_os = "macos")]
struct AvailabilityHost(gpui::AnyView);

#[cfg(target_os = "macos")]
impl Render for AvailabilityHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .p(px(24.))
            .bg(minicode_ui::theme(cx).bg)
            .flex()
            .flex_col()
            .justify_end()
            .child(self.0.clone())
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen model availability; set VISUALS_CAPTURE_OUT"]
fn capture_minicode_model_availability() {
    use minicode_app_client::rules::catalog::HARNESSES;
    use minicode_app_client::rules::models::ModelCatalogState;
    use minicode_connection::minicode_protocol::{HarnessId, sessions::HostModelCatalog};
    use minicode_connection::{link::ConnectInfo, model_catalogs::ModelCatalogs};
    use minicode_launch::headless::Capture;
    use std::{cell::RefCell, path::PathBuf, sync::Arc};

    let out = PathBuf::from(std::env::var("VISUALS_CAPTURE_OUT").expect("isolated output"));
    std::fs::create_dir_all(&out).expect("capture directory");
    for (mode, appearance) in [
        ("night", gpui::WindowAppearance::Dark),
        ("day", gpui::WindowAppearance::Light),
    ] {
        for shot in ["zero-draft", "substitute", "bound-sign-in", "bound-retry"] {
            let runtime = minicode_connection::runtime().expect("synthetic runtime");
            let handle = runtime.handle().clone();
            let server = crate::support::serve_manual("demo");
            let root = tempfile::tempdir().expect("isolated settings");
            let mut capture = Capture::new(minicode_ui::IconAssets);
            capture.app().update(|cx| {
                crate::settings::runtime::init(root.path(), cx);
                minicode_ui::screenshot::enter_capture_mode(cx);
            });
            let mounted = Rc::new(RefCell::new(None));
            let saved = mounted.clone();
            let source = Arc::new(ConnectInfo {
                url: server.url.clone(),
                ticket: server.ticket.clone(),
            });
            capture.open(appearance, move |_, cx| {
                let machines = cx.new(|_| Machines::new(handle, crate::app::client_options()));
                let machine = Machine::local(machines, source, cx);
                let project = "project-atlas";
                let view: gpui::AnyView = if shot.starts_with("bound") {
                    let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
                    let host = serde_json::from_value(serde_json::json!({
                        "app":"minicode","projectId":project,"revision":0,"status":"idle","createdAt":0,"updatedAt":0,
                        "session":{"id":"capture","title":"Synthetic chat","cwd":"/synthetic","harness":"claude","model":"claude:opus-5-5","modelSettings":{},"runtimeMode":"supervised",
                            "blocks":[{"id":"notice","role":"system","notice":"error","text":"Provider refused.","authRequired":shot=="bound-sign-in"}]}
                    })).expect("synthetic session");
                    composer.update(cx, |composer, cx| { composer.follow_model(&host, cx); composer.set_text("Keep the typed message", cx); });
                    composer.into()
                } else {
                    let draft = cx.new(|cx| crate::new_session::NewSession::new(machine.clone(), "Synthetic".into(),
                        Some(project.into()), "/synthetic".into(), cx));
                    draft.update(cx, |draft, cx| {
                        draft.restore_model_choice(crate::new_session::Start {
                            choice: minicode_app_client::rules::new_chat::NewChatChoice {
                                harness: HarnessId::new("claude"), model: "claude:opus-5-5".into(), model_settings: Default::default(),
                            }, access: minicode_connection::minicode_protocol::sessions::RuntimeMode::Supervised,
                        }, cx);
                        draft.composer().update(cx, |composer, cx| composer.set_text("Keep the typed message", cx));
                    });
                    draft.into()
                };
                *saved.borrow_mut() = Some(machine);
                AvailabilityHost(view)
            });
            let machine = mounted.borrow().clone().expect("mounted machine");
            capture
                .until("initial catalog settles", |app| {
                    app.update(|cx| {
                        ModelCatalogs::read_shared(cx)
                            .and_then(|store| store.state(&machine.id, Some("project-atlas")))
                            .is_some_and(|state| state.settled(&HARNESSES))
                    })
                })
                .expect("catalog ready");
            let models = if shot == "substitute" {
                serde_json::json!({"codex":[{"id":"codex:gpt-5.4","harness":"codex","name":"GPT-5.4"}]})
            } else {
                serde_json::json!({})
            };
            let catalog: HostModelCatalog = serde_json::from_value(serde_json::json!({
                "models": models, "errors":{"claude":"The provider refused this request."}
            }))
            .expect("synthetic catalog");
            let state = HARNESSES
                .into_iter()
                .fold(ModelCatalogState::default(), |prior, harness| {
                    prior.read(harness, &catalog).expect("first answer")
                });
            capture.app().update(|cx| {
                ModelCatalogs::shared(cx).update(cx, |store, cx| {
                    store.set_state(
                        &machine.machines,
                        &machine.id,
                        Some("project-atlas"),
                        state,
                        cx,
                    )
                })
            });
            capture.settle(shot);
            capture.save_png(&out.join(format!("minicode-{shot}-{mode}.png")));
        }
    }
}

#[cfg(target_os = "macos")]
struct CaptureHost {
    input: Entity<Composer>,
    width: f32,
    edge: bool,
    _view: Entity<crate::session_view::SessionView>,
}

#[cfg(target_os = "macos")]
impl Render for CaptureHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(minicode_ui::theme(cx).bg)
            .flex()
            .items_end()
            .when(self.edge, |host| host.justify_end().p(px(0.)))
            .when(!self.edge, |host| host.justify_center().p(px(24.)))
            .child(div().w(px(self.width)).child(self.input.clone()))
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen composer states; set COMPOSER_CAPTURE_OUT to an isolated directory"]
fn capture_composer_states() {
    use crate::usage_footer::{UsageFooter, UsageTarget};
    use minicode_connection::link::ConnectInfo;
    use minicode_connection::minicode_protocol::HarnessId;
    use minicode_launch::{Action, headless::Capture};
    use minicode_ui::locator::Find;
    use std::{cell::RefCell, path::PathBuf, sync::Arc};

    let out = PathBuf::from(std::env::var("COMPOSER_CAPTURE_OUT").expect("isolated output"));
    std::fs::create_dir_all(&out).expect("capture directory");
    let attachments: Vec<Attachment> = serde_json::from_value(serde_json::json!([
        {"path":"/synthetic/tiers.csv","name":"tiers.csv","kind":"file","mimeType":"text/csv","size":182000},
        {"path":"/synthetic/quarterly-pricing-specification-final.md","name":"quarterly-pricing-specification-final.md","kind":"file","mimeType":"text/markdown","size":9216,
         "origin":{"kind":"mobile","deviceId":"synthetic-phone"}},
        {"path":"/synthetic/src","name":"src","kind":"folder","mimeType":"inode/directory","size":0}
    ]))
    .expect("synthetic attachments");
    for (name, text, files, busy, editing, clicks) in [
        (
            "inline-mentions",
            "/draft @docs/features/README.md /test",
            false,
            false,
            false,
            vec![],
        ),
        ("empty", "", false, false, false, vec![]),
        (
            "typing",
            "Fix the pricing tiers",
            false,
            false,
            false,
            vec![],
        ),
        (
            "multiline",
            "Fix the pricing tiers\nand update the changelog",
            false,
            false,
            false,
            vec![],
        ),
        ("cards", "", true, false, false, vec![]),
        ("working", "", false, true, false, vec![]),
        (
            "session-jobs",
            "",
            false,
            true,
            false,
            vec!["composer-jobs"],
        ),
        ("edit", "Ship it after the gate", false, true, true, vec![]),
        ("model", "", false, false, false, vec!["composer-model"]),
        ("model-recent", "", false, false, false, vec![]),
        (
            "model-list",
            "",
            false,
            false,
            false,
            vec!["composer-model", "composer-card-model"],
        ),
        (
            "access",
            "",
            false,
            false,
            false,
            vec![crate::access_picker::ACCESS_PICKER],
        ),
        ("plus", "", false, false, false, vec!["composer-plus"]),
        (
            "usage",
            "",
            false,
            false,
            false,
            vec!["footer-provider-usage"],
        ),
        ("badge", "", false, false, false, vec![]),
        ("badges-narrow", "", false, false, false, vec![]),
        ("armed", "", false, true, false, vec![]),
        ("armed-edge", "", false, true, false, vec![]),
    ] {
        let (badges, width): (&[(&str, &str)], f32) = match name {
            "badge" | "session-jobs" => (&[("role", "captain")], 760.),
            "badges-narrow" => (
                &[
                    ("lane", "ui"),
                    ("role", "captain-of-the-plugins-lane-0001"),
                    ("model", "model-name-that-runs-to-32-chars"),
                    ("task", "plugins"),
                    ("zone", "eu"),
                ],
                420.,
            ),
            "armed-edge" => (&[], 300.),
            _ => (&[], 760.),
        };
        let runtime = minicode_connection::runtime().expect("mock runtime");
        let server = crate::support::serve_manual("demo");
        let root = tempfile::tempdir().expect("isolated settings");
        let mut capture = Capture::new(minicode_ui::IconAssets);
        capture.app().update(|cx| {
            crate::settings::runtime::init(root.path(), cx);
            minicode_ui::screenshot::enter_capture_mode(cx);
        });
        let slot = Rc::new(RefCell::new(None));
        let staged = slot.clone();
        let viewed = Rc::new(RefCell::new(None));
        let staged_view = viewed.clone();
        let handle = runtime.handle().clone();
        let source = Arc::new(ConnectInfo {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        });
        let shown = attachments.clone();
        capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
            let machines = cx.new(|_| Machines::new(handle, crate::app::client_options()));
            let machine = Machine::local(machines, source, cx);
            let input = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
            let status = cx.new(|cx| {
                let mut status = UsageFooter::new(Rc::new(|_, _, _| {}), cx);
                status.set_target(
                    Some(machine.clone()),
                    Some(UsageTarget {
                        session_id: "session-rich".into(),
                        harness: HarnessId::new("claude"),
                        model: "claude:opus-5-5".into(),
                    }),
                    cx,
                );
                status
            });
            input.update(cx, |input, cx| {
                input.show_status(status, cx);
                if files {
                    input.recall(text, shown.clone(), cx);
                } else {
                    input.set_text(text, cx);
                }
                input.set_editing(editing, cx);
            });
            let view = cx.new(|cx| {
                crate::session_view::SessionView::new(
                    crate::drafts::DraftKey {
                        environment_id: "local".into(),
                        session_id: "session-rich".into(),
                    },
                    "session-rich".into(),
                    input.clone(),
                    machine,
                    Rc::new(crate::listing::Clock::system()),
                    cx,
                )
            });
            *staged.borrow_mut() = Some(input.clone());
            *staged_view.borrow_mut() = Some(view.clone());
            CaptureHost {
                input,
                width,
                edge: name == "armed-edge",
                _view: view,
            }
        });
        let input: Entity<Composer> = slot.borrow().as_ref().expect("composer").clone();
        capture
            .until(name, |app| {
                app.update(|cx| {
                    input.read(cx).model_picker().is_some() && !input.read(cx).models_pending(cx)
                })
            })
            .expect("models ready");
        if !badges.is_empty() {
            let view: Entity<crate::session_view::SessionView> =
                viewed.borrow().as_ref().expect("session view").clone();
            view.update(capture.app(), |view, cx| {
                let mut host = view.live().value().cloned().expect("the followed session");
                host.attributes = super::badges::badge_attributes(badges);
                view.seed(host, cx);
            });
        }
        if name == "session-jobs" {
            viewed
                .borrow()
                .as_ref()
                .expect("session view")
                .update(capture.app(), |view, cx| {
                    view.set_agent_listing(
                        crate::session_view::AgentListing {
                            paths: HashMap::from([("p".into(), "/synthetic".into())]),
                            ..Default::default()
                        },
                        cx,
                    );
                    let watched = serde_json::from_value(serde_json::json!([{
                    "sessionId": "build-agent", "relation": "child", "reports": true,
                    "row": {"projectId": "p", "title": "Build agent", "status": "running",
                            "needsInput": false, "createdAt": 1, "parentSessionId": "session-rich"}
                }])).expect("a synthetic build agent");
                    view.take_agent_feeds(Some(watched), None, cx);
                });
        }
        input.update(capture.app(), |input, cx| {
            if name == "inline-mentions" {
                input.offer_draft(true);
                input.set_vocabulary(
                    HashMap::from([("test".to_owned(), SlashKind::Skill)]),
                    HashSet::from(["docs/features/README.md".to_owned()]),
                    cx,
                );
            }
            input.busy = busy;
            if name == "session-jobs" {
                let mut jobs = crate::jobs::capture_tests::populated_state();
                for job in jobs
                    .running
                    .iter_mut()
                    .chain(&mut jobs.queued)
                    .chain(&mut jobs.recent)
                {
                    job.session_id = Some("session-rich".into());
                }
                jobs.running[0].session_id = Some("build-agent".into());
                for job in &mut jobs.recent {
                    job.ended_at = Some(input.session_jobs_now(cx));
                }
                input.apply_session_jobs(jobs, MachineId::local(), cx);
            }
            cx.notify();
        });
        capture.settle(name);
        let actions = clicks
            .into_iter()
            .map(|id| Action::Click(Find::Id(id.into())))
            .collect::<Vec<_>>();
        if !actions.is_empty() {
            capture.replay(name, actions).expect("state reached");
            capture.settle(name);
        }
        if name.starts_with("armed") {
            let window = capture.app().update(|cx| cx.windows()[0]);
            capture
                .app()
                .update_window(window, |_, window, cx| {
                    input.update(cx, |input, cx| {
                        input.escape(window, cx);
                        input.hold_armed();
                    });
                })
                .expect("Esc arms Stop");
            assert!(
                input.read_with(capture.app(), |input, cx| input.is_armed(cx)),
                "the first Esc arms Stop"
            );
            capture.settle(name);
        }
        if name == "model-recent" {
            let picker = input.read_with(capture.app(), |input, _| {
                input.model_picker().expect("model picker").clone()
            });
            let window = capture.app().update(|cx| cx.windows()[0]);
            capture
                .app()
                .update_window(window, |_, window, cx| {
                    picker.update(cx, |picker, cx| picker.open_recent(window, cx));
                })
                .expect("recent models open");
            capture.settle(name);
        }
        capture.save_png(&out.join(format!("{name}.png")));
        capture.save_locators(&out.join(format!("{name}.json")));
    }
}

#[cfg(target_os = "macos")]
struct BubbleHost(Entity<crate::new_session::NewSession>);

#[cfg(target_os = "macos")]
impl Render for BubbleHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(minicode_ui::theme(cx).bg)
            .flex()
            .items_end()
            .justify_center()
            .p(px(24.))
            .child(div().w(px(480.)).child(self.0.read(cx).composer().clone()))
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen workspace project labels; set COMPOSER_CAPTURE_OUT"]
fn capture_workspace_project_segments() {
    use crate::project_picker::PickerProject;
    use minicode_app_client::rules::appearance::{
        PROJECT_MASCOTS, Paint, ProjectIcon, ProjectMark,
    };
    use minicode_connection::link::ConnectInfo;
    use minicode_launch::headless::Capture;
    use std::sync::Arc;
    let out =
        std::path::PathBuf::from(std::env::var("COMPOSER_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("capture directory");
    for (name, label) in [
        ("bubble-project", Some("Atlas")),
        ("bubble-folder", None),
        (
            "bubble-long",
            Some("An exceptionally long project name that cannot fit beside checkout and branch"),
        ),
    ] {
        let server = crate::support::serve_manual("demo");
        let runtime = minicode_connection::runtime().expect("runtime");
        let handle = runtime.handle().clone();
        let source = Arc::new(ConnectInfo {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        });
        let root = tempfile::tempdir().expect("isolated preferences");
        let mut capture = Capture::new(minicode_ui::IconAssets);
        capture.app().update(|cx| {
            crate::settings::runtime::init(root.path(), cx);
            minicode_ui::screenshot::enter_capture_mode(cx);
        });
        let logo = root.path().join("logo.svg");
        std::fs::write(&logo, br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><rect width="32" height="32" rx="8" fill="#7c5cff"/></svg>"##).expect("synthetic logo");
        capture.app().update(|cx| {
            crate::project_appearance::logos::seed("/synthetic/logo", logo, cx);
        });
        let cwd = if name == "bubble-project" {
            "/Users/demo/code/minicode"
        } else {
            "/synthetic/folder"
        };
        capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
            let machines = cx.new(|_| Machines::new(handle, crate::app::client_options()));
            let machine = Machine::local(machines, source, cx);
            let session = cx.new(|cx| {
                let mut session = crate::new_session::NewSession::new(
                    machine,
                    "Synthetic".into(),
                    Some("p".into()),
                    cwd.into(),
                    cx,
                );
                if let Some(label) = label {
                    session.set_projects(
                        vec![
                            PickerProject {
                                path: cwd.into(),
                                label: label.into(),
                                mark: ProjectMark::Icon {
                                    icon: ProjectIcon::Rocket,
                                    color: Paint::Palette(1),
                                },
                                listed: true,
                            },
                            PickerProject {
                                path: "/synthetic/plain".into(),
                                label: "Plain folder".into(),
                                mark: ProjectMark::None,
                                listed: true,
                            },
                            PickerProject {
                                path: "/synthetic/mascot".into(),
                                label: "Mascot project".into(),
                                mark: ProjectMark::Mascot {
                                    mascot: &PROJECT_MASCOTS[0],
                                    color: Paint::Palette(2),
                                },
                                listed: true,
                            },
                            PickerProject {
                                path: "/synthetic/logo".into(),
                                label: "Logo project".into(),
                                mark: ProjectMark::Logo {
                                    project: "/synthetic/logo".into(),
                                },
                                listed: true,
                            },
                        ],
                        cx,
                    );
                }
                session.composer().update(cx, |composer, cx| {
                    composer.set_machines(super::top_row::two_machines(), cx)
                });
                session
            });
            BubbleHost(session)
        });
        capture.settle(name);
        capture.save_png(&out.join(format!("{name}.png")));
        capture.save_locators(&out.join(format!("{name}.json")));
        if name == "bubble-project" {
            use minicode_launch::Action;
            use minicode_ui::locator::{self, Find};
            capture
                .replay(
                    "branch ready",
                    vec![Action::Wait(Find::Label("Branch main".into()))],
                )
                .expect("repository ready");
            for (segment, menu) in [
                ("composer-machine", "composer-machine-menu"),
                ("project-picker", "project-picker-menu"),
                ("workspace-mode", "workspace-mode-menu"),
                ("branch-picker", "branch-picker-popover"),
            ] {
                let window = capture.app().update(|cx| {
                    locator::start_locating(cx);
                    cx.windows()[0]
                });
                capture
                    .app()
                    .update_window(window, |_, window, cx| {
                        let target = locator::fresh_frame(window, cx)
                            .into_iter()
                            .find(|target| target.id.as_deref() == Some(segment))
                            .expect("bubble segment");
                        window.dispatch_event(
                            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                                position: target.bounds.center(),
                                modifiers: Default::default(),
                                pressed_button: None,
                            }),
                            cx,
                        );
                    })
                    .expect("hover segment");
                capture.settle(segment);
                capture.save_png(&out.join(format!("bubble-{segment}-hover.png")));
                capture
                    .replay(
                        segment,
                        vec![
                            Action::Click(Find::Id(segment.into())),
                            Action::Wait(Find::Id(menu.into())),
                        ],
                    )
                    .expect("bubble picker opens");
                capture.settle(menu);
                capture.save_png(&out.join(format!("bubble-{segment}-open.png")));
                capture
                    .replay(
                        "close picker",
                        minicode_launch::parity::parse_actions(r#"[{"key":"escape"}]"#)
                            .expect("escape action"),
                    )
                    .expect("picker closes");
            }
        }
    }
}
