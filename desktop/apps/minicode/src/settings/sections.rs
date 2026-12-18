use minicode_ui::controls::{SettingsNavGroup, SettingsNavItem};

pub(super) struct Group {
    pub label: &'static str,
    pub sections: &'static [(&'static str, &'static str)],
}

pub(super) const GROUPS: &[Group] = &[
    Group {
        label: "App",
        sections: &[
            ("general", "General"),
            ("machines", "Connections"),
            ("permissions", "Permissions"),
            ("appearance", "Appearance"),
            ("keybindings", "Keybindings"),
        ],
    },
    Group {
        label: "Agents",
        sections: &[
            ("chat", "Chat"),
            ("clis", "Providers"),
            ("accounts", "Accounts"),
            ("mcp", "MCP servers"),
            ("skills", "Skills"),
            ("plugins", "Plugins"),
        ],
    },
    Group {
        label: "Workspace",
        sections: &[
            ("inbox", "Inbox"),
            ("archive", "Archived"),
            ("worktrees", "Worktrees"),
        ],
    },
];

pub(super) fn navigation() -> Vec<SettingsNavGroup> {
    GROUPS
        .iter()
        .map(|group| SettingsNavGroup {
            heading: Some(group.label.into()),
            items: group
                .sections
                .iter()
                .map(|&(id, label)| SettingsNavItem {
                    id: id.into(),
                    label: label.into(),
                    icon: Some(icon(id).into()),
                    lead: None,
                    trailing: None,
                })
                .collect(),
        })
        .collect()
}

fn icon(page: &str) -> minicode_ui::HugeIcon {
    use minicode_ui::HugeIcon;
    match page {
        "general" => HugeIcon::SlidersHorizontal,
        "machines" => HugeIcon::Internet,
        "permissions" => HugeIcon::Lock,
        "appearance" => HugeIcon::Palette,
        "keybindings" => HugeIcon::Keyboard,
        "chat" => HugeIcon::MessageSquare,
        "clis" => HugeIcon::Bot,
        "accounts" => HugeIcon::Users,
        "mcp" => HugeIcon::Globe,
        "skills" => HugeIcon::Sparkles,
        "plugins" => HugeIcon::Package,
        "inbox" => HugeIcon::Inbox,
        "archive" => HugeIcon::Archive,
        "worktrees" => HugeIcon::FolderTree,
        _ => HugeIcon::Settings,
    }
}

pub(super) fn description(page: &str) -> &'static str {
    match page {
        "general" => "How Minicode reaches you and the panels it shows.",
        "appearance" => "Color, translucency, layout, display and chat backgrounds.",
        "keybindings" => {
            "Every shortcut the workspace handles, from the app menu and the key handler."
        }
        "chat" => {
            "What new chats start with, how transcripts read, what the composer does with a follow-up, and how files save."
        }
        "inbox" => "Manage Inbox services and notification preferences for each project.",
        "archive" => "Projects and conversations you have archived.",
        "worktrees" => "Manage additional worktrees for each project.",
        _ => "",
    }
}

pub(super) fn label(page: &str) -> &'static str {
    if page == "pair" {
        return "Pair a device";
    }
    GROUPS
        .iter()
        .flat_map(|group| group.sections)
        .find(|(id, _)| *id == page)
        .map_or("Settings", |(_, label)| label)
}

#[cfg(test)]
mod tests;
