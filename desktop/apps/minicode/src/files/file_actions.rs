use std::path::Path;
use std::rc::Rc;

use gpui::{App, ClipboardItem, Window};
use minicode_display::paths::display_path;
use minicode_ui::HugeIcon;
use minicode_ui::menu::{MenuEntry, MenuItem};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileAction {
    OpenDefault,
    Reveal,
    CopyPath,
    CopyRelativePath,
    CopyName,
}

impl FileAction {
    pub fn label(self) -> &'static str {
        match self {
            FileAction::OpenDefault => "Open in Default App",
            FileAction::Reveal => REVEAL_LABEL,
            FileAction::CopyPath => "Copy Path",
            FileAction::CopyRelativePath => "Copy Relative Path",
            FileAction::CopyName => "Copy File Name",
        }
    }

    pub fn icon(self) -> HugeIcon {
        match self {
            FileAction::OpenDefault => HugeIcon::ExternalLink,
            FileAction::Reveal => REVEAL_ICON,
            FileAction::CopyPath => HugeIcon::Link,
            FileAction::CopyRelativePath => HugeIcon::CornerDownRight,
            FileAction::CopyName => HugeIcon::Copy,
        }
    }

    fn copies(self) -> bool {
        !matches!(self, FileAction::OpenDefault | FileAction::Reveal)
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

pub type PickFileAction = Rc<dyn Fn(FileAction, &mut Window, &mut App)>;

pub fn inline_opens_default(path: &str, local: bool) -> bool {
    local
        && crate::scope::host_path(path).0.is_none()
        && Path::new(path)
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("html") || extension.eq_ignore_ascii_case("htm")
            })
}

pub fn file_menu_entries(local: bool, pick: PickFileAction) -> Vec<MenuEntry> {
    file_actions(local)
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
        FileAction::OpenDefault => format!("Couldn’t open {name}"),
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

pub fn run_file_action(
    action: FileAction,
    path: &str,
    cwd: Option<&str>,
    cx: &mut App,
) -> Result<(), Box<FileActionFailure>> {
    let copied = match action {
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

pub type FileActionDone = Rc<dyn Fn(Option<Box<FileActionFailure>>, &mut Window, &mut App)>;

pub fn file_tab_entries(path: &str, cwd: &str, done: FileActionDone) -> Vec<MenuEntry> {
    let local = crate::scope::host_path(path).0.is_none();
    let (path, cwd) = (path.to_owned(), cwd.to_owned());
    let mut entries = file_menu_entries(
        local,
        Rc::new(move |action, window, cx| {
            let failure = run_file_action(action, &path, Some(&cwd), cx).err();
            done(failure, window, cx);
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
            Rc::new(move |failure, _, _| seen.borrow_mut().push(failure.is_none()));
        let entries = move || file_tab_entries(path, "remote://atlas/work/p", done_with.clone());
        assert_eq!(
            entries().len(),
            4,
            "three copies and the separator before Close Tab"
        );
        let local = file_tab_entries("/work/p/a.rs", "/work/p", Rc::new(|_, _, _| {}));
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
