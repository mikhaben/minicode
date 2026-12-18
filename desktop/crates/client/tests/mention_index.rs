use minicode_app_client::rules::file_mentions::mention_spans;
use minicode_display::mentions::{MentionIndex, ProjectFile, with_mention_directories};

fn file(name: &str, path: &str, relative: &str) -> ProjectFile {
    ProjectFile {
        name: name.into(),
        path: path.into(),
        relative: relative.into(),
        is_dir: false,
    }
}

fn files() -> Vec<ProjectFile> {
    vec![
        file(
            "App.tsx",
            "/p/apps/desktop/src/App.tsx",
            "apps/desktop/src/App.tsx",
        ),
        file("App.tsx", "/p/apps/web/src/App.tsx", "apps/web/src/App.tsx"),
        file(
            "Composer.tsx",
            "/p/src/chrome/Composer.tsx",
            "src/chrome/Composer.tsx",
        ),
        file("read me.md", "/p/docs/read me.md", "docs/read me.md"),
    ]
}

fn dir(name: &str, path: &str, relative: &str) -> ProjectFile {
    ProjectFile {
        is_dir: true,
        ..file(name, path, relative)
    }
}

#[test]
fn unique_basenames_get_short_labels_and_ambiguous_ones_their_path() {
    let files = files();
    let index = MentionIndex::new(&files);
    assert_eq!(index.label(&files[2]), "Composer.tsx");
    assert_eq!(index.label(&files[0]), "apps/desktop/src/App.tsx");
}

#[test]
fn a_spaced_path_stays_one_token() {
    let files = files();
    let index = MentionIndex::new(&files);
    assert_eq!(index.label(&files[3]), "docs/read-me.md");
    assert_eq!(index.file("docs/read-me.md"), Some(&files[3]));
    assert_eq!(index.file("read me.md"), None);
}

#[test]
fn an_encoded_label_never_takes_a_real_paths_token() {
    let spaced = file("read me.md", "/p/notes/read me.md", "notes/read me.md");
    let existing = file("read-me.md", "/p/notes/read-me.md", "notes/read-me.md");
    let index = MentionIndex::new(&[spaced.clone(), existing.clone()]);
    assert_eq!(index.label(&existing), "read-me.md");
    assert_eq!(index.file("notes/read-me.md"), Some(&existing));
    assert_eq!(index.label(&spaced), "notes/read-me.md~2");
    assert_eq!(index.file("notes/read-me.md~2"), Some(&spaced));
}

#[test]
fn paths_that_leave_the_project_or_break_the_tokenizer_are_left_out() {
    let index = MentionIndex::new(&[
        file("secret", "/etc/secret", "../secret"),
        file("abs", "/tmp/abs", "/tmp/abs"),
        file("at.md", "/p/at.md", "see@me.md"),
        file("nul", "/p/nul", "bad\0name.md"),
        file("ls.md", "/p/ls.md", "docs/read\u{2028}me.md"),
        file("ps.md", "/p/ps.md", "docs/read\u{2029}me.md"),
        file("nel.md", "/p/nel.md", "a\u{85}b.md"),
        file("bidi.md", "/p/bidi.md", "photo\u{202E}gpj.md"),
        file("zwsp.ts", "/p/zwsp.ts", "file\u{200B}.ts"),
        file("url", "/p/url", "https://x.dev/a"),
        file("dot", "/p/dot", "./a"),
        file("empty", "/p/empty", "a//b"),
    ]);
    assert!(index.is_empty(), "{:?}", index.label_set());
}

#[test]
fn the_relative_path_is_always_a_label() {
    let files = files();
    let index = MentionIndex::new(&files);
    assert_eq!(index.file("apps/web/src/App.tsx"), Some(&files[1]));
    assert_eq!(index.file("src/chrome/Composer.tsx"), Some(&files[2]));
}

#[test]
fn parent_folders_are_indexed_so_they_can_be_mentioned() {
    let index = MentionIndex::new(&files());
    let chrome = index.file("src/chrome").expect("the chrome folder");
    assert_eq!(chrome, &dir("chrome", "/p/src/chrome", "src/chrome"));
    assert_eq!(index.label(chrome), "src/chrome");
    assert_eq!(index.file("chrome"), None);
    assert_eq!(index.file("src"), Some(&dir("src", "/p/src", "src")));
    assert!(
        index
            .file("apps/web/src")
            .is_some_and(|folder| folder.is_dir)
    );
    assert_eq!(index.file("docs"), Some(&dir("docs", "/p/docs", "docs")));
}

#[test]
fn a_spaced_folder_is_written_as_one_token() {
    let cat = file("cat.png", "/p/My Photos/cat.png", "My Photos/cat.png");
    let index = MentionIndex::new(std::slice::from_ref(&cat));
    let folder = dir("My Photos", "/p/My Photos", "My Photos");
    assert_eq!(index.file("My-Photos"), Some(&folder));
    assert_eq!(index.label(&folder), "My-Photos");
    assert_eq!(index.label(&cat), "cat.png");
}

#[test]
fn the_index_labels_feed_the_composer_highlight() {
    let index = MentionIndex::new(&files());
    let text = "see @docs/read-me.md now and @Composer.tsx, not @App.tsx";
    let spans: Vec<&str> = mention_spans(text, &index.label_set())
        .into_iter()
        .map(|span| &text[span])
        .collect();
    assert_eq!(spans, ["@docs/read-me.md", "@Composer.tsx"]);
}

#[test]
fn parent_folders_come_from_file_paths_once() {
    let entries = with_mention_directories(&files());
    let dirs: Vec<&ProjectFile> = entries.iter().filter(|entry| entry.is_dir).collect();
    for expected in [
        dir("src", "/p/src", "src"),
        dir("chrome", "/p/src/chrome", "src/chrome"),
        dir("apps", "/p/apps", "apps"),
    ] {
        assert!(dirs.contains(&&expected), "{expected:?}");
    }
    assert_eq!(with_mention_directories(&entries), entries);
}

#[test]
fn folders_with_spaces_are_kept() {
    let entries =
        with_mention_directories(&[file("cat.png", "/p/My Photos/cat.png", "My Photos/cat.png")]);
    assert!(
        entries
            .iter()
            .any(|entry| entry.relative == "My Photos" && entry.is_dir)
    );
}

#[test]
fn folder_paths_are_rebuilt_on_windows_separators() {
    let entries = with_mention_directories(&[file(
        "App.tsx",
        "C:\\p\\apps\\web\\src\\App.tsx",
        "apps/web/src/App.tsx",
    )]);
    let web = entries
        .iter()
        .find(|entry| entry.relative == "apps/web")
        .expect("the web folder");
    assert_eq!(web, &dir("web", "C:\\p\\apps\\web", "apps/web"));
}
