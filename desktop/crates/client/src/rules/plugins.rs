use minicode_protocol::plugins::{
    PluginAction, PluginBadge, PluginCommand, PluginIcon, PluginInfo, PluginSlot,
};
use unicode_general_category::{GeneralCategory, get_general_category};

pub const BUTTONS_SHOWN: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonIcon {
    Clipboard,
    Pen,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ButtonAction {
    Paste,
    OpenUrl(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginButton {
    pub key: String,
    pub title: String,
    pub plugin_name: String,
    pub icon: ButtonIcon,
    pub action: ButtonAction,
}

fn this_computer() -> &'static str {
    if cfg!(target_os = "macos") {
        "this Mac"
    } else {
        "this computer"
    }
}

pub fn buttons(plugins: &[PluginInfo], slot: PluginSlot) -> Vec<PluginButton> {
    plugins
        .iter()
        .filter(|plugin| plugin.enabled && !plugin.changed && plugin.problem.is_none())
        .flat_map(|plugin| {
            placed(plugin)
                .filter(move |(place, _)| *place == slot)
                .filter_map(move |(place, command)| button(plugin, place, command))
        })
        .collect()
}

pub fn shown_and_more(buttons: &[PluginButton]) -> (&[PluginButton], &[PluginButton]) {
    if buttons.len() <= BUTTONS_SHOWN {
        (buttons, &[])
    } else {
        buttons.split_at(BUTTONS_SHOWN - 1)
    }
}

pub fn what_it_can_do(plugin: &PluginInfo, remote_machine: Option<&str>) -> Vec<String> {
    let machine = remote_machine.unwrap_or(this_computer());
    let badges = plugin.badges.iter().map(|badge| runs(badge, machine));
    let buttons = placed(plugin).map(|(slot, command)| adds(slot, command, remote_machine));
    badges.chain(buttons).collect()
}

pub fn command_line(argv: &[String]) -> String {
    argv.iter()
        .map(|argument| shown_argument(argument))
        .collect::<Vec<_>>()
        .join(" ")
}

fn placed(plugin: &PluginInfo) -> impl Iterator<Item = (PluginSlot, &PluginCommand)> {
    plugin.placements.iter().filter_map(|placement| {
        plugin
            .commands
            .iter()
            .find(|command| command.id == placement.command_id)
            .map(|command| (placement.slot, command))
    })
}

fn button(plugin: &PluginInfo, slot: PluginSlot, command: &PluginCommand) -> Option<PluginButton> {
    if slot == PluginSlot::Unknown {
        return None;
    }
    let icon = match command.icon {
        PluginIcon::Clipboard => ButtonIcon::Clipboard,
        PluginIcon::Pen => ButtonIcon::Pen,
        PluginIcon::Unknown => return None,
    };
    let action = match &command.action {
        PluginAction::ComposerPaste => ButtonAction::Paste,
        PluginAction::UrlOpen { url } => ButtonAction::OpenUrl(url.clone()),
        PluginAction::Unknown => return None,
    };
    Some(PluginButton {
        key: format!("{}.{}", plugin.id, command.id),
        title: command.title.clone(),
        plugin_name: plugin.name.clone().unwrap_or_else(|| plugin.id.clone()),
        icon,
        action,
    })
}

fn runs(badge: &PluginBadge, machine: &str) -> String {
    format!(
        "Runs {} on {machine} as its user at the start and end of each turn. Not sandboxed. Edits to the script take effect without asking again.",
        command_line(&badge.command)
    )
}

fn adds(slot: PluginSlot, command: &PluginCommand, remote_machine: Option<&str>) -> String {
    let title = quoted(&command.title);
    let place = match slot {
        PluginSlot::SessionToolbar => "to the session toolbar",
        PluginSlot::ComposerActions => "above the composer",
        PluginSlot::Unknown => return unsupported(&title),
    };
    let click = match &command.action {
        _ if command.icon == PluginIcon::Unknown => return unsupported(&title),
        PluginAction::ComposerPaste => {
            "puts the clipboard's text and images into your draft. Runs no code and sends nothing."
                .to_owned()
        }
        PluginAction::UrlOpen { url } => format!("opens {} in another app.", visible(url)),
        PluginAction::Unknown => return unsupported(&title),
    };
    if let Some(machine) = remote_machine {
        format!(
            "Adds a {title} button {place} only in Minicode running on {machine}. Clicking it there {click}"
        )
    } else {
        let here = this_computer();
        format!("Adds a {title} button {place} on {here}. Clicking it {click}")
    }
}

fn unsupported(title: &str) -> String {
    format!("Declares a {title} button this version of Minicode does not support.")
}

fn shown_argument(argument: &str) -> String {
    let plain = |c: char| c != ' ' && c != '"' && c != '\\' && !hidden(c);
    if !argument.is_empty() && argument.chars().all(plain) {
        return argument.to_owned();
    }
    quoted(argument)
}

fn quoted(text: &str) -> String {
    let mut quoted = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            c => push_visible(&mut quoted, c),
        }
    }
    quoted.push('"');
    quoted
}

fn visible(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.chars() {
        push_visible(&mut shown, c);
    }
    shown
}

fn push_visible(shown: &mut String, c: char) {
    match c {
        '\n' => shown.push_str("\\n"),
        '\r' => shown.push_str("\\r"),
        '\t' => shown.push_str("\\t"),
        c if hidden(c) => shown.push_str(&format!("\\u{{{:04X}}}", u32::from(c))),
        c => shown.push(c),
    }
}

fn hidden(c: char) -> bool {
    if c == ' ' {
        return false;
    }
    let invisible_category = matches!(
        get_general_category(c),
        GeneralCategory::Control
            | GeneralCategory::Format
            | GeneralCategory::LineSeparator
            | GeneralCategory::ParagraphSeparator
            | GeneralCategory::SpaceSeparator
            | GeneralCategory::PrivateUse
            | GeneralCategory::Unassigned
    );
    let blank_letter_or_mark = matches!(
        c,
        '\u{034F}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{17B4}'
            | '\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{2800}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FFA0}'
            | '\u{E0100}'..='\u{E01EF}'
    );
    invisible_category || blank_letter_or_mark
}

#[cfg(test)]
mod tests {
    use minicode_protocol::plugins::PluginPlacement;

    use super::*;

    const URL: &str = "https://example.invalid/open";

    fn command(id: &str, action: PluginAction) -> PluginCommand {
        PluginCommand {
            id: id.into(),
            title: format!("Title {id}"),
            icon: PluginIcon::Pen,
            action,
        }
    }

    fn place(slot: PluginSlot, id: &str) -> PluginPlacement {
        PluginPlacement {
            slot,
            command_id: id.into(),
        }
    }

    fn open() -> PluginAction {
        PluginAction::UrlOpen { url: URL.into() }
    }

    fn plugin(id: &str) -> PluginInfo {
        PluginInfo {
            id: id.into(),
            name: None,
            version: None,
            description: None,
            badges: Vec::new(),
            commands: vec![
                command("open", open()),
                command("paste", PluginAction::ComposerPaste),
            ],
            placements: vec![
                place(PluginSlot::SessionToolbar, "open"),
                place(PluginSlot::ComposerActions, "paste"),
            ],
            settings: Vec::new(),
            digest: "f".repeat(64),
            enabled: true,
            changed: false,
            problem: None,
            last_error: None,
        }
    }

    fn keys(plugins: &[PluginInfo], slot: PluginSlot) -> Vec<String> {
        buttons(plugins, slot)
            .into_iter()
            .map(|button| button.key)
            .collect()
    }

    #[test]
    fn each_slot_draws_only_the_commands_placed_in_it() {
        let plugins = [plugin("one"), plugin("two")];
        assert_eq!(
            keys(&plugins, PluginSlot::SessionToolbar),
            ["one.open", "two.open"]
        );
        let composer = buttons(&plugins[..1], PluginSlot::ComposerActions);
        assert_eq!(
            composer,
            [PluginButton {
                key: "one.paste".into(),
                title: "Title paste".into(),
                plugin_name: "one".into(),
                icon: ButtonIcon::Pen,
                action: ButtonAction::Paste,
            }]
        );
    }

    #[test]
    fn a_plugin_that_is_off_changed_or_invalid_draws_no_button() {
        type Spoil = fn(&mut PluginInfo);
        let spoils: [(&str, Spoil); 3] = [
            ("disabled", |plugin| plugin.enabled = false),
            ("changed", |plugin| plugin.changed = true),
            ("invalid", |plugin| plugin.problem = Some("bad".into())),
        ];
        for (name, spoil) in spoils {
            let mut spoiled = plugin("one");
            spoil(&mut spoiled);
            assert!(
                keys(&[spoiled.clone()], PluginSlot::SessionToolbar).is_empty()
                    && keys(&[spoiled], PluginSlot::ComposerActions).is_empty(),
                "a {name} plugin keeps a button"
            );
        }
    }

    #[test]
    fn a_placement_this_version_does_not_know_is_skipped_without_losing_its_neighbours() {
        let mut mixed = plugin("one");
        mixed.commands.push(command("later", PluginAction::Unknown));
        let mut pictured = command("pictured", open());
        pictured.icon = PluginIcon::Unknown;
        mixed.commands.push(pictured);
        mixed.placements = vec![
            place(PluginSlot::SessionToolbar, "later"),
            place(PluginSlot::SessionToolbar, "pictured"),
            place(PluginSlot::Unknown, "open"),
            place(PluginSlot::SessionToolbar, "open"),
        ];
        let list = [mixed];
        assert_eq!(keys(&list, PluginSlot::SessionToolbar), ["one.open"]);
        assert!(keys(&list, PluginSlot::Unknown).is_empty());
        let lines = what_it_can_do(&list[0], None);
        assert_eq!(
            lines[..3],
            [
                "Declares a \"Title later\" button this version of Minicode does not support.",
                "Declares a \"Title pictured\" button this version of Minicode does not support.",
                "Declares a \"Title open\" button this version of Minicode does not support.",
            ],
            "the review names what this version leaves out"
        );
    }

    #[test]
    fn a_fourth_button_moves_the_third_into_the_menu_so_the_row_stays_three_wide() {
        let many: Vec<_> = (0..BUTTONS_SHOWN + 1)
            .flat_map(|index| buttons(&[plugin(&format!("p{index}"))], PluginSlot::ComposerActions))
            .collect();
        let (shown, more) = shown_and_more(&many[..BUTTONS_SHOWN]);
        assert_eq!((shown.len(), more.len()), (BUTTONS_SHOWN, 0));
        let (shown, more) = shown_and_more(&many);
        assert_eq!(shown.len() + 1, BUTTONS_SHOWN);
        assert_eq!([shown, more].concat(), many, "no button is lost");
    }

    #[test]
    fn the_lines_say_what_each_badge_and_button_does_and_where() {
        let mut full = plugin("one");
        full.badges.push(PluginBadge {
            key: "status".into(),
            command: vec!["./status.sh".into(), "--short".into()],
        });
        let here = this_computer();
        assert_eq!(
            what_it_can_do(&full, None),
            [
                format!(
                    "Runs ./status.sh --short on {here} as its user at the start and end of each turn. Not sandboxed. Edits to the script take effect without asking again."
                ),
                format!(
                    "Adds a \"Title open\" button to the session toolbar on {here}. Clicking it opens https://example.invalid/open in another app."
                ),
                format!(
                    "Adds a \"Title paste\" button above the composer on {here}. Clicking it puts the clipboard's text and images into your draft. Runs no code and sends nothing."
                ),
            ]
        );
    }

    #[test]
    fn a_button_in_the_other_slot_is_described_where_it_is_drawn() {
        let mut swapped = plugin("one");
        swapped.placements = vec![
            place(PluginSlot::ComposerActions, "open"),
            place(PluginSlot::SessionToolbar, "paste"),
        ];
        assert_eq!(
            what_it_can_do(&swapped, Some("Studio")),
            [
                "Adds a \"Title open\" button above the composer only in Minicode running on Studio. Clicking it there opens https://example.invalid/open in another app.",
                "Adds a \"Title paste\" button to the session toolbar only in Minicode running on Studio. Clicking it there puts the clipboard's text and images into your draft. Runs no code and sends nothing.",
            ]
        );
    }

    #[test]
    fn the_command_line_shows_characters_that_could_disguise_what_runs() {
        let shown = |argument: &str| command_line(&[argument.to_owned()]);
        for (argument, expected) in [
            ("safe\u{202E}hs.live", "\"safe\\u{202E}hs.live\""),
            ("a\u{2066}b\u{2069}", "\"a\\u{2066}b\\u{2069}\""),
            ("a\u{200B}b", "\"a\\u{200B}b\""),
            ("a\u{FEFF}b", "\"a\\u{FEFF}b\""),
            ("a\u{00AD}b", "\"a\\u{00AD}b\""),
            ("a\u{1B}[2Kb", "\"a\\u{001B}[2Kb\""),
            ("a\u{0}b", "\"a\\u{0000}b\""),
            ("a\u{2028}b\u{2029}c", "\"a\\u{2028}b\\u{2029}c\""),
            ("a\u{00A0}b", "\"a\\u{00A0}b\""),
            ("a\u{3164}b", "\"a\\u{3164}b\""),
            ("a\u{E0041}b", "\"a\\u{E0041}b\""),
            ("one\ntwo\tthree\r", "\"one\\ntwo\\tthree\\r\""),
        ] {
            assert_eq!(shown(argument), expected, "{argument:?}");
        }
        assert_eq!(shown("./статус.sh"), "./статус.sh");
    }

    #[test]
    fn the_command_line_keeps_arguments_apart() {
        let line = |argv: &[&str]| {
            command_line(&argv.iter().map(|part| part.to_string()).collect::<Vec<_>>())
        };
        assert_eq!(line(&["sh", "-c", "rm -r x"]), "sh -c \"rm -r x\"");
        assert_eq!(line(&["run", "", "x"]), "run \"\" x");
        assert_ne!(line(&["a b"]), line(&["a", "b"]));
        assert_ne!(line(&["\"a b\""]), line(&["a b"]));
        assert_ne!(line(&["a\\nb"]), line(&["a\nb"]));
    }

    #[test]
    fn an_opened_address_cannot_hide_its_real_host() {
        let mut disguised = plugin("one");
        disguised.commands[0].action = PluginAction::UrlOpen {
            url: "https://bad.invalid/\u{202E}moc.doog".into(),
        };
        assert!(
            what_it_can_do(&disguised, None)[0]
                .contains("opens https://bad.invalid/\\u{202E}moc.doog in another app.")
        );
    }

    #[test]
    fn a_quoted_button_title_escapes_its_own_quotes() {
        let mut plugin = plugin("one");
        plugin.commands[0].title = "Open \"Preview\"".into();
        assert!(
            what_it_can_do(&plugin, None)[0].starts_with(r#"Adds a "Open \"Preview\"" button"#)
        );
        plugin.commands[0].icon = PluginIcon::Unknown;
        assert!(
            what_it_can_do(&plugin, None)[0].starts_with(r#"Declares a "Open \"Preview\"" button"#)
        );
    }
}
