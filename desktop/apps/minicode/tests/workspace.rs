mod workspace {
    mod decks {
        use minicode_app_client::rules::workspace_tabs::{
            FilePaneTab, LoadedSession, new_file_tab, new_tab,
        };
        use minicode_connection::minicode_protocol::sessions::HostSessionSummary;
        use minicode_native::device::DeviceSettings;
        use minicode_native::workspace::decks::{Closed, Decks, new_id};
        use minicode_native::workspace::snapshot;
        use serde_json::json;

        fn loaded(id: &str) -> LoadedSession {
            LoadedSession {
                id: id.into(),
                ..LoadedSession::default()
            }
        }

        fn file(path: &str) -> FilePaneTab {
            new_file_tab(new_id(), path, "/p", false, None, None)
        }

        fn row(id: &str, cwd: &str) -> HostSessionSummary {
            serde_json::from_value(json!({
                "id": id, "projectId": "p", "revision": 1, "status": "idle", "createdAt": 0,
                "updatedAt": 0, "title": id, "harness": "claude", "cwd": cwd,
                "model": "opus", "runtimeMode": "supervised"
            }))
            .expect("a session summary")
        }

        fn shown_paths(decks: &Decks) -> Vec<(String, bool)> {
            decks
                .tabs()
                .iter()
                .flat_map(|tab| &tab.editor_panes)
                .flat_map(|pane| &pane.files)
                .map(|file| (file.path.clone(), file.preview))
                .collect()
        }

        #[test]
        fn a_preview_is_replaced_by_the_next_preview_while_a_pinned_tab_stays() {
            let mut decks = Decks::default();
            decks.open_clicked_session("a1");
            let first = decks.open_file(file("/p/x.ts"), false);
            let second = decks.open_file(file("/p/y.ts"), false);
            assert_eq!(first, second, "the second preview reuses the preview's tab");
            assert_eq!(shown_paths(&decks), [("/p/y.ts".into(), true)]);

            let pinned = decks
                .preview_file_id(&second)
                .expect("the tab holds one preview file")
                .to_owned();
            assert!(decks.pin(&pinned));
            let third = decks.open_file(file("/p/z.ts"), false);
            assert_ne!(
                third, second,
                "a pinned file is never replaced by a preview"
            );
            assert_eq!(
                shown_paths(&decks),
                [("/p/y.ts".into(), false), ("/p/z.ts".into(), true)]
            );
            assert_eq!(decks.tabs().len(), 3);
        }

        #[test]
        fn closing_a_tab_releases_only_the_sessions_no_other_tab_shows_and_focuses_its_neighbour() {
            let first_loaded = [loaded("a1"), loaded("a2"), loaded("b1")];
            let still_loaded = [loaded("a1"), loaded("b1")];
            let mut decks = Decks::default();
            decks.open_clicked_session("a1");
            let agent = decks.open_agent("a2");
            let other = decks.open_agent("b1");

            assert_eq!(
                decks.close(&agent, &first_loaded, |_| false),
                Closed::Closed {
                    released: vec!["a2".into()]
                }
            );
            assert_eq!(
                decks.close(&other, &still_loaded, |_| false),
                Closed::Closed {
                    released: vec!["b1".into()]
                },
                "the last tab of a project closes like any other"
            );
            assert!(decks.tab(&other).is_none());
            assert_eq!(decks.tabs().len(), 1);
            assert_eq!(decks.active_id(), Some(decks.tabs()[0].id.as_str()));
        }

        #[test]
        fn renaming_a_folder_moves_its_open_files_and_deleting_it_closes_them() {
            let mut decks = Decks::default();
            let deck = decks.open_clicked_session("a1");
            decks.open_file(file("/p/src/a.ts"), true);
            decks.open_file(file("/p/src/deep/b.ts"), true);
            decks.open_file(file("/p/srcx/c.ts"), true);

            decks.remap_files("/p/src", "/p/lib");
            assert_eq!(
                shown_paths(&decks),
                [
                    ("/p/lib/a.ts".into(), false),
                    ("/p/lib/deep/b.ts".into(), false),
                    ("/p/srcx/c.ts".into(), false),
                ],
                "a sibling that only shares the name prefix keeps its path"
            );

            decks.drop_files("/p/lib");
            assert_eq!(shown_paths(&decks), [("/p/srcx/c.ts".into(), false)]);
            assert!(decks.tab(&deck).is_some(), "the session deck stays open");
        }

        #[test]
        fn a_relaunch_drops_tabs_whose_session_is_gone() {
            let mut decks = Decks::default();
            let kept = decks.open_clicked_session("a1");
            let file_tab = decks.open_file(file("/p/x.ts"), true);
            decks.open_agent("b1");

            let known = decks.known(&["a1"].into_iter().collect());
            assert!(known.tab(&kept).is_some());
            assert!(known.tab(&file_tab).is_some(), "file tabs need no session");
            assert_eq!(known.tabs().len(), 2);
            assert_eq!(known.active_id(), Some(kept.as_str()));
        }

        #[test]
        fn a_relaunch_restores_both_decks_their_files_and_the_active_tab() {
            let root = tempfile::tempdir().expect("a temporary data root");
            let rows = [row("a1", "/p"), row("b1", "/q")];
            let mut decks = Decks::default();
            decks.open_clicked_session("a1");
            let file_tab = decks.open_file(file("/p/x.ts"), true);
            let second = decks.open_agent("b1");

            let mut settings = DeviceSettings::load(root.path());
            let pane = decks.tab(&file_tab).expect("file tab").focused_id.clone();
            let memory = vec![("/p".to_owned(), pane)];
            snapshot::save(
                &decks,
                snapshot::Docks {
                    terminals: &[],
                    last_side: None,
                },
                &rows.iter().map(snapshot::stub).collect::<Vec<_>>(),
                "/q",
                &memory,
                &mut settings,
            )
            .expect("the snapshot saves");
            assert_eq!(
                snapshot::restore_project_return(&DeviceSettings::load(root.path())),
                memory
            );

            let restored = snapshot::restore(&DeviceSettings::load(root.path()))
                .expect("the snapshot reads back");
            let shape = |decks: &Decks| {
                decks
                    .tabs()
                    .iter()
                    .map(|tab| {
                        (
                            tab.id.clone(),
                            tab.content_id.clone(),
                            tab.editor_panes.len(),
                        )
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(shape(&restored), shape(&decks));
            assert_eq!(restored.active_id(), Some(second.as_str()));
            assert!(restored.tab(&file_tab).is_some());
        }

        #[test]
        fn a_tab_a_plain_click_moved_into_another_project_survives_a_relaunch() {
            let root = tempfile::tempdir().expect("a temporary data root");
            let rows = [row("a1", "/p"), row("b1", "/q"), row("b2", "/q")];
            let saved_tabs = vec![new_tab("t1".into(), "a1"), new_tab("t2".into(), "b1")];
            let mut decks = Decks::restored(saved_tabs, Some("t1".into()));
            assert_eq!(decks.open_clicked_session("b2"), "t1");

            let mut settings = DeviceSettings::load(root.path());
            snapshot::save(
                &decks,
                snapshot::Docks {
                    terminals: &[],
                    last_side: None,
                },
                &rows.iter().map(snapshot::stub).collect::<Vec<_>>(),
                "/q",
                &Vec::new(),
                &mut settings,
            )
            .expect("the snapshot saves");
            let restored = snapshot::restore(&DeviceSettings::load(root.path()))
                .expect("the snapshot reads back");
            let shown = |decks: &Decks| {
                decks
                    .tabs()
                    .iter()
                    .map(|tab| (tab.id.clone(), tab.content_id.clone()))
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                shown(&restored),
                [("t1".into(), "b2".into()), ("t2".into(), "b1".into())],
                "two tabs of one project both come back"
            );
        }
    }
}
