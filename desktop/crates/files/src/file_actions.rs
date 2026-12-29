use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, ClipboardItem, Global, Window};
use minicode_app_client::rules::file_preview::{
    DocumentPreviewKind, document_preview_kind, local_file_url,
};
use minicode_display::paths::display_path;
use minicode_ui::HugeIcon;
use minicode_ui::menu::{MenuEntry, MenuItem};

pub const OPEN_IN_BROWSER_LABEL: &str = "Open in Default Browser";
pub const REVEAL_LABEL: &str = if cfg!(target_os = "macos") {
    "Reveal in Finder"
} else {
    "Open Containing Folder"
};
pub const REVEAL_ICON: HugeIcon = if cfg!(target_os = "macos") {
    HugeIcon::AppleFinder
} else {
    HugeIcon::FolderOpen
};
pub const COPY_PATH: &str = "Copy path";

pub type BrowserOpenHook = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

#[derive(Clone)]
pub struct DefaultBrowserOverride(pub BrowserOpenHook);

impl Global for DefaultBrowserOverride {}

pub fn is_html_file(path: &str) -> bool {
    document_preview_kind(path) == Some(DocumentPreviewKind::Html)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileAction {
    OpenDefaultBrowser,
    OpenDefault,
    Reveal,
    CopyPath,
    CopyRelativePath,
    CopyName,
}

impl FileAction {
    pub fn label(self) -> &'static str {
        match self {
            FileAction::OpenDefaultBrowser => OPEN_IN_BROWSER_LABEL,
            FileAction::OpenDefault => "Open in Default App",
            FileAction::Reveal => REVEAL_LABEL,
            FileAction::CopyPath => "Copy Path",
            FileAction::CopyRelativePath => "Copy Relative Path",
            FileAction::CopyName => "Copy File Name",
        }
    }

    pub fn icon(self) -> HugeIcon {
        match self {
            FileAction::OpenDefaultBrowser => HugeIcon::Globe,
            FileAction::OpenDefault => HugeIcon::ExternalLink,
            FileAction::Reveal => REVEAL_ICON,
            FileAction::CopyPath => HugeIcon::Link,
            FileAction::CopyRelativePath => HugeIcon::CornerDownRight,
            FileAction::CopyName => HugeIcon::Copy,
        }
    }

    fn copies(self) -> bool {
        !matches!(
            self,
            FileAction::OpenDefaultBrowser | FileAction::OpenDefault | FileAction::Reveal
        )
    }
}

pub fn file_actions(local: bool) -> Vec<Option<FileAction>> {
    let native = [
        Some(FileAction::OpenDefault),
        Some(FileAction::Reveal),
        None,
    ];
    let copies = [
        Some(FileAction::CopyPath),
        Some(FileAction::CopyRelativePath),
        Some(FileAction::CopyName),
    ];
    let mut actions = if local { native.to_vec() } else { Vec::new() };
    actions.extend(copies);
    actions
}

pub fn file_actions_for(local: bool, path: &str) -> Vec<Option<FileAction>> {
    let mut actions = file_actions(local);
    if local && is_html_file(path) {
        actions.insert(0, Some(FileAction::OpenDefaultBrowser));
    }
    actions
}

pub type PickFileAction = Rc<dyn Fn(FileAction, &mut Window, &mut App)>;

pub fn file_menu_entries(local: bool, pick: PickFileAction) -> Vec<MenuEntry> {
    menu_entries(file_actions(local), pick)
}

pub fn file_menu_entries_for(local: bool, path: &str, pick: PickFileAction) -> Vec<MenuEntry> {
    menu_entries(file_actions_for(local, path), pick)
}

fn menu_entries(actions: Vec<Option<FileAction>>, pick: PickFileAction) -> Vec<MenuEntry> {
    actions
        .into_iter()
        .map(|action| match action {
            None => MenuEntry::Separator,
            Some(action) => {
                let pick = pick.clone();
                MenuItem::new(action.label(), move |window, cx| pick(action, window, cx))
                    .icon(action.icon())
                    .into()
            }
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileActionFailure {
    pub key: String,
    pub title: String,
    pub name: String,
    pub reason: String,
    pub path: String,
    pub offers_copy_path: bool,
}

impl FileActionFailure {
    pub fn message(&self) -> String {
        format!("{}: {}", self.title, self.reason)
    }
}

fn base_name(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
}

pub fn file_action_reason(path: &str, error: &str) -> String {
    let text = error.trim();
    if text.ends_with("(os error 2)") {
        return "Not found".into();
    }
    if text.ends_with("(os error 13)") {
        return "Permission denied".into();
    }
    text.strip_prefix(&format!("{path}: "))
        .unwrap_or(text)
        .to_owned()
}

pub fn failure(action: FileAction, path: &str, error: &str) -> FileActionFailure {
    let name = base_name(path).to_owned();
    let title = match action {
        FileAction::OpenDefaultBrowser | FileAction::OpenDefault => format!("Couldn’t open {name}"),
        FileAction::Reveal => format!("Couldn’t reveal {name}"),
        _ => "Couldn’t copy to the clipboard".to_owned(),
    };
    FileActionFailure {
        key: format!("file:{}:{path}", action.label()),
        title,
        name,
        reason: file_action_reason(path, error),
        path: path.to_owned(),
        offers_copy_path: !action.copies(),
    }
}

fn reachable(path: &str) -> Result<(), String> {
    std::fs::metadata(path)
        .map(|_| ())
        .map_err(|error| format!("{path}: {error}"))
}

pub fn check_local_html_open(path: &str) -> Result<(), Box<FileActionFailure>> {
    reachable(path).map_err(|error| Box::new(failure(FileAction::OpenDefault, path, &error)))
}

fn validate_browser_open(path: &str) -> Result<String, Box<FileActionFailure>> {
    let action = FileAction::OpenDefaultBrowser;
    if !is_html_file(path) {
        return Err(Box::new(failure(
            action,
            path,
            "Only HTML files can open in the default browser",
        )));
    }
    let metadata = std::fs::metadata(path)
        .map_err(|error| Box::new(failure(action, path, &format!("{path}: {error}"))))?;
    if !metadata.is_file() {
        return Err(Box::new(failure(action, path, "Not a file")));
    }
    local_file_url(Path::new(path)).map_err(|error| Box::new(failure(action, path, &error)))
}

pub fn dispatch_file_action(
    action: FileAction,
    path: &str,
    cwd: Option<&str>,
    cx: &mut App,
    on_failure: impl FnOnce(Box<FileActionFailure>, &mut App) + 'static,
) {
    if action != FileAction::OpenDefaultBrowser {
        if let Err(failed) = run_file_action(action, path, cwd, cx) {
            on_failure(failed, cx);
        }
        return;
    }
    let url = match validate_browser_open(path) {
        Ok(url) => url,
        Err(failed) => {
            on_failure(failed, cx);
            return;
        }
    };
    if let Some(override_hook) = cx.try_global::<DefaultBrowserOverride>().cloned() {
        if let Err(error) = (override_hook.0)(&url) {
            on_failure(Box::new(failure(action, path, &error)), cx);
        }
        return;
    }
    #[cfg(any(test, feature = "testing"))]
    {
        let _ = url;
        on_failure(
            Box::new(failure(action, path, "Browser launch disabled in tests")),
            cx,
        );
    }
    #[cfg(not(any(test, feature = "testing")))]
    {
        use gpui::AppContext;
        let path_owned = path.to_owned();
        let launch_path = std::path::PathBuf::from(&path_owned);
        let launched = cx.background_spawn(async move {
            minicode_platform::default_browser::open_in_default_browser(&launch_path)
        });
        cx.spawn(async move |cx| {
            if let Err(error) = launched.await {
                cx.update(|cx| {
                    on_failure(Box::new(failure(action, &path_owned, &error)), cx);
                });
            }
        })
        .detach();
    }
}

pub fn run_file_action(
    action: FileAction,
    path: &str,
    cwd: Option<&str>,
    cx: &mut App,
) -> Result<(), Box<FileActionFailure>> {
    let copied = match action {
        FileAction::OpenDefaultBrowser => {
            return Err(Box::new(failure(
                action,
                path,
                "Browser actions require asynchronous dispatch",
            )));
        }
        FileAction::OpenDefault | FileAction::Reveal => {
            reachable(path).map_err(|error| Box::new(failure(action, path, &error)))?;
            if action == FileAction::OpenDefault {
                cx.open_with_system(Path::new(path));
            } else {
                cx.reveal_path(Path::new(path));
            }
            return Ok(());
        }
        FileAction::CopyPath => path,
        FileAction::CopyRelativePath => display_path(path, cwd),
        FileAction::CopyName => base_name(path),
    };
    cx.write_to_clipboard(ClipboardItem::new_string(copied.to_owned()));
    Ok(())
}

pub type FileActionDone = Rc<dyn Fn(Option<Box<FileActionFailure>>, &mut App)>;

pub fn file_tab_entries(path: &str, cwd: &str, done: FileActionDone) -> Vec<MenuEntry> {
    let local = minicode_app_core::scope::host_path(path).0.is_none();
    let (path_owned, cwd_owned) = (path.to_owned(), cwd.to_owned());
    let mut entries = file_menu_entries_for(
        local,
        path,
        Rc::new(move |action, _, cx| {
            let reported = Rc::new(std::cell::Cell::new(false));
            let done_fail = done.clone();
            let reported_fail = reported.clone();
            dispatch_file_action(
                action,
                &path_owned,
                Some(&cwd_owned),
                cx,
                move |failed, cx| {
                    reported_fail.set(true);
                    done_fail(Some(failed), cx);
                },
            );
            if !reported.get() {
                done(None, cx);
            }
        }),
    );
    entries.push(MenuEntry::Separator);
    entries
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[test]
    fn a_local_file_offers_the_native_actions_first_and_a_remote_one_only_copies() {
        use FileAction::*;
        assert_eq!(
            file_actions(true),
            [
                Some(OpenDefault),
                Some(Reveal),
                None,
                Some(CopyPath),
                Some(CopyRelativePath),
                Some(CopyName),
            ]
        );
        assert_eq!(
            file_actions(false),
            [Some(CopyPath), Some(CopyRelativePath), Some(CopyName)]
        );
        assert_eq!(
            file_actions_for(true, "/work/p/report.html"),
            [
                Some(OpenDefaultBrowser),
                Some(OpenDefault),
                Some(Reveal),
                None,
                Some(CopyPath),
                Some(CopyRelativePath),
                Some(CopyName),
            ]
        );
        assert_eq!(
            file_actions_for(true, "/work/p/index.HTM"),
            file_actions_for(true, "/work/p/report.html")
        );
        assert_eq!(
            file_actions_for(true, "/work/p/notes.md"),
            file_actions(true)
        );
        assert_eq!(
            file_actions_for(false, "remote://atlas/work/p/report.html"),
            file_actions(false)
        );
    }

    #[gpui::test]
    fn opening_a_local_html_file_in_the_default_browser_passes_the_encoded_file_url(
        cx: &mut TestAppContext,
    ) {
        use std::sync::{Arc, Mutex};

        let dir = tempfile::tempdir().expect("temp dir");
        let html = dir.path().join("my report #1.html");
        std::fs::write(&html, "<h1>Report</h1>").expect("write html");
        let html_str = html.to_string_lossy().into_owned();
        let opened = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = opened.clone();
        cx.update(|cx| {
            cx.set_global(DefaultBrowserOverride(Arc::new(move |url| {
                sink.lock().expect("opened").push(url.to_owned());
                Ok(())
            })));
        });

        let dispatch = |target: &str, cx: &mut TestAppContext| {
            let failed = Rc::new(std::cell::RefCell::new(None));
            let sink = failed.clone();
            cx.update(|cx| {
                dispatch_file_action(
                    FileAction::OpenDefaultBrowser,
                    target,
                    None,
                    cx,
                    move |error, _| {
                        *sink.borrow_mut() = Some(error);
                    },
                );
            });
            failed.borrow_mut().take()
        };

        assert!(
            dispatch(&html_str, cx).is_none(),
            "existing local html opens in default browser"
        );
        assert_eq!(
            opened.lock().expect("opened").as_slice(),
            [local_file_url(&html).expect("encoded url")]
        );
        assert!(
            opened.lock().expect("opened")[0].ends_with("/my%20report%20%231.html"),
            "file URL encodes spaces and #"
        );

        let missing = dir
            .path()
            .join("missing.html")
            .to_string_lossy()
            .into_owned();
        let failed = dispatch(&missing, cx).expect("missing html fails");
        assert_eq!(failed.title, "Couldn’t open missing.html");
        assert_eq!(failed.reason, "Not found");
        assert!(failed.offers_copy_path);

        let rs = dir.path().join("main.rs");
        std::fs::write(&rs, "fn main() {}").expect("write rs");
        let rs_str = rs.to_string_lossy().into_owned();
        assert!(
            dispatch(&rs_str, cx).is_some(),
            "non-html files are refused"
        );
        assert_eq!(opened.lock().expect("opened").len(), 1);
    }

    #[test]
    fn a_failure_reads_as_the_desktop_words_it() {
        let gone = failure(
            FileAction::Reveal,
            "/p/a.txt",
            "/p/a.txt: No such file or directory (os error 2)",
        );
        assert_eq!(gone.title, "Couldn’t reveal a.txt");
        assert_eq!(gone.reason, "Not found");
        assert!(gone.offers_copy_path);
        let locked = failure(
            FileAction::OpenDefault,
            "/p/a.txt",
            "/p/a.txt: Permission denied (os error 13)",
        );
        assert_eq!(
            (locked.title.as_str(), locked.reason.as_str()),
            ("Couldn’t open a.txt", "Permission denied")
        );
        let other = failure(FileAction::CopyName, "/p/a.txt", "/p/a.txt: busy");
        assert_eq!(other.title, "Couldn’t copy to the clipboard");
        assert_eq!(other.reason, "busy");
        assert!(!other.offers_copy_path);
    }

    #[gpui::test]
    fn copies_write_the_path_the_relative_path_and_the_name(cx: &mut TestAppContext) {
        let copied = |action, cx: &mut TestAppContext| {
            cx.update(|cx| {
                run_file_action(action, "/work/p/src/a.rs", Some("/work/p"), cx)
                    .expect("copies succeed");
                cx.read_from_clipboard().and_then(|item| item.text())
            })
        };
        assert_eq!(
            copied(FileAction::CopyPath, cx).as_deref(),
            Some("/work/p/src/a.rs")
        );
        assert_eq!(
            copied(FileAction::CopyRelativePath, cx).as_deref(),
            Some("src/a.rs")
        );
        assert_eq!(copied(FileAction::CopyName, cx).as_deref(), Some("a.rs"));
    }

    struct MenuHost {
        entries: Box<dyn Fn() -> Vec<MenuEntry>>,
    }

    impl gpui::Render for MenuHost {
        fn render(
            &mut self,
            _: &mut Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            minicode_ui::menu::ActionMenu::new(
                "tab-menu",
                minicode_ui::popover::Anchor::Point(gpui::point(gpui::px(10.), gpui::px(10.))),
                "Tab actions",
                |_, _, _| {},
            )
            .entries((self.entries)())
            .opened_by_keyboard()
        }
    }

    #[gpui::test]
    fn a_remote_file_tab_copies_its_path_first_and_reports_success(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(minicode_theme::derive_theme(
                &minicode_theme::DEFAULT_APPEARANCE,
            ));
            minicode_ui::menu::bind_keys(cx);
        });
        let done = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = done.clone();
        let path = "remote://atlas/work/p/a.rs";
        let done_with: FileActionDone =
            Rc::new(move |failure, _| seen.borrow_mut().push(failure.is_none()));
        let entries = move || file_tab_entries(path, "remote://atlas/work/p", done_with.clone());
        assert_eq!(
            entries().len(),
            4,
            "three copies and the separator before Close Tab"
        );
        let local = file_tab_entries("/work/p/a.rs", "/work/p", Rc::new(|_, _| {}));
        assert_eq!(
            local.len(),
            7,
            "the native pair, a separator, three copies, a separator"
        );
        let (_, cx) = cx.add_window_view(|_, _| MenuHost {
            entries: Box::new(entries),
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(done.borrow().as_slice(), [true]);
        assert_eq!(
            cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())),
            Some(path.to_owned())
        );
    }

    #[gpui::test]
    fn revealing_a_missing_file_fails_with_not_found(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("a temp dir");
        let gone = dir.path().join("gone.txt").to_string_lossy().into_owned();
        let failed = cx.update(|cx| run_file_action(FileAction::Reveal, &gone, None, cx));
        let failed = failed.expect_err("a missing file fails");
        assert_eq!(failed.reason, "Not found");
        assert_eq!(failed.title, "Couldn’t reveal gone.txt");
    }
}
