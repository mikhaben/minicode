use minicode_protocol::sessions::{AttrValue, Attributes, HostProject, ProjectIdentity};

use crate::rules::paths::project_name;

pub const PROJECT_COLOR_COUNT: usize = 9;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HexColor(String);

impl HexColor {
    pub fn parse(text: &str) -> Option<HexColor> {
        let digits = text.strip_prefix('#')?;
        (digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| HexColor(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn packed(&self) -> u32 {
        self.0[1..]
            .bytes()
            .fold(0, |packed, digit| (packed << 4) | hex_digit(digit))
    }

    fn lowercase(self) -> HexColor {
        HexColor(self.0.to_ascii_lowercase())
    }
}

fn hex_digit(digit: u8) -> u32 {
    u32::from(match digit {
        b'0'..=b'9' => digit - b'0',
        b'a'..=b'f' => digit - b'a' + 10,
        _ => digit - b'A' + 10,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Paint {
    Palette(usize),
    Custom(HexColor),
}

fn palette_index(index: Option<i64>) -> Option<usize> {
    index
        .filter(|index| (0..PROJECT_COLOR_COUNT as i64).contains(index))
        .map(|index| index as usize)
}

pub fn project_color(seed: &str) -> usize {
    let hash = seed.encode_utf16().fold(0u32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(u32::from(unit))
    });
    (hash as usize % (PROJECT_COLOR_COUNT - 1)) + 1
}

pub fn appearance_color(custom: Option<&str>, index: Option<i64>, seed: &str) -> Paint {
    if let Some(custom) = custom.and_then(HexColor::parse) {
        return Paint::Custom(custom);
    }
    Paint::Palette(palette_index(index).unwrap_or_else(|| project_color(seed)))
}

pub fn folder_accent(index: Option<i64>, custom: Option<&str>) -> Option<Paint> {
    if let Some(custom) = custom.and_then(HexColor::parse) {
        return Some(Paint::Custom(custom.lowercase()));
    }
    palette_index(index)
        .filter(|index| *index > 0)
        .map(Paint::Palette)
}

pub const MASCOT_GRID: usize = 8;

#[derive(Debug, PartialEq, Eq)]
pub struct Mascot {
    pub name: &'static str,
    pub rest: [&'static str; MASCOT_GRID],
    pub talk: [&'static str; MASCOT_GRID],
}

pub const PROJECT_MASCOTS: [Mascot; 10] = [
    Mascot {
        name: "invader",
        rest: [
            "..#..#..", ".######.", "##.##.##", "########", ".######.", ".#.##.#.", "#.#..#.#",
            "........",
        ],
        talk: [
            "..#..#..", ".######.", "##.##.##", "########", ".######.", "#.####.#", ".#....#.",
            "#......#",
        ],
    },
    Mascot {
        name: "ghost",
        rest: [
            "..####..", ".######.", "##.##.##", "########", "########", "########", "########",
            "#.##.##.",
        ],
        talk: [
            "..####..", ".######.", "#.##.###", "########", "########", "########", "########",
            ".##.##.#",
        ],
    },
    Mascot {
        name: "robot",
        rest: [
            "...#....", ".######.", ".#.##.#.", ".######.", ".#....#.", ".######.", "..#..#..",
            "........",
        ],
        talk: [
            "....#...", ".######.", ".#.##.#.", ".######.", ".##..##.", ".######.", ".#....#.",
            "........",
        ],
    },
    Mascot {
        name: "cat",
        rest: [
            ".#....#.", ".##..##.", "########", "#.####.#", "########", "###..###", ".######.",
            "..#..#..",
        ],
        talk: [
            ".#....#.", ".##..##.", "########", "#.####.#", "########", "########", ".######.",
            ".#....#.",
        ],
    },
    Mascot {
        name: "skull",
        rest: [
            ".######.", "########", "##.##.##", "########", ".##..##.", ".######.", ".#.##.#.",
            "........",
        ],
        talk: [
            ".######.", "########", "##.##.##", "########", ".##..##.", ".######.", ".#....#.",
            "..####..",
        ],
    },
    Mascot {
        name: "crab",
        rest: [
            "#......#", ".#....#.", ".######.", "##.##.##", "########", "#.####.#", "#......#",
            "........",
        ],
        talk: [
            "#......#", "##....##", ".######.", "##.##.##", "########", ".######.", "#.#..#.#",
            "........",
        ],
    },
    Mascot {
        name: "mushroom",
        rest: [
            "..####..", ".######.", "########", "##.##.##", "########", "...##...", "...##...",
            "..####..",
        ],
        talk: [
            "........", "..####..", ".######.", "########", "##.##.##", "...##...", "...##...",
            "..####..",
        ],
    },
    Mascot {
        name: "rocket",
        rest: [
            "...##...", "..####..", "..#..#..", "..####..", ".######.", ".######.", "##....##",
            "..####..",
        ],
        talk: [
            "...##...", "..####..", "..#..#..", "..####..", ".######.", ".######.", "##....##",
            "...##...",
        ],
    },
    Mascot {
        name: "dino",
        rest: [
            "...#####", "...##.##", "...#####", ".#######", "########", "#####...", ".##.##..",
            "..#..#..",
        ],
        talk: [
            "...#####", "...##.##", "...#####", ".#######", "########", "#####...", "..##.##.",
            "..#...#.",
        ],
    },
    Mascot {
        name: "frog",
        rest: [
            "........", "##....##", "#.####.#", "########", "########", ".######.", "##....##",
            "........",
        ],
        talk: [
            "##....##", "#.####.#", "########", "########", ".######.", "##....##", "#......#",
            "........",
        ],
    },
];

const SESSION_MASCOT_NAMESPACES: [&str; 2] = ["app:minicode", "module:agents"];
const MASCOT_ATTRIBUTE: &str = "mascot";

pub const BADGE_NAMESPACE: &str = "module:plugins";
pub const BADGES_SHOWN: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionBadge {
    pub key: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionBadges {
    pub shown: Vec<SessionBadge>,
    pub more: usize,
}

pub fn session_badges(attributes: &Attributes) -> SessionBadges {
    let Some(values) = attributes.get(BADGE_NAMESPACE) else {
        return SessionBadges::default();
    };
    let mut badges: Vec<_> = values
        .iter()
        .filter_map(|(key, value)| match value {
            AttrValue::Text(text) if !text.is_empty() => Some(SessionBadge {
                key: key.clone(),
                text: text.clone(),
            }),
            AttrValue::Text(_) | AttrValue::Bool(_) | AttrValue::Int(_) => None,
        })
        .collect();
    badges.sort_by(|left, right| left.key.encode_utf16().cmp(right.key.encode_utf16()));
    let mut seen = std::collections::HashSet::new();
    badges.retain(|badge| seen.insert(badge.text.clone()));
    let more = badges.len().saturating_sub(BADGES_SHOWN);
    badges.truncate(BADGES_SHOWN);
    SessionBadges {
        shown: badges,
        more,
    }
}

pub fn session_mascot(attributes: &Attributes) -> Option<&str> {
    SESSION_MASCOT_NAMESPACES.iter().find_map(|namespace| {
        match attributes.get(*namespace)?.get(MASCOT_ATTRIBUTE)? {
            AttrValue::Text(name) => Some(name.as_str()),
            AttrValue::Bool(_) | AttrValue::Int(_) => None,
        }
    })
}

pub fn project_mascot(project: &str, name: Option<&str>) -> &'static Mascot {
    if let Some(chosen) = name
        .filter(|name| !name.is_empty())
        .and_then(|name| PROJECT_MASCOTS.iter().find(|mascot| mascot.name == name))
    {
        return chosen;
    }
    let hash = project.encode_utf16().fold(0u32, |hash, unit| {
        hash.wrapping_mul(131).wrapping_add(u32::from(unit))
    });
    &PROJECT_MASCOTS[hash as usize % PROJECT_MASCOTS.len()]
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProjectFields<'a> {
    pub label: Option<&'a str>,
    pub mascot: Option<&'a str>,
    pub identity: Option<ProjectIdentity>,
    pub icon: Option<&'a str>,
    pub color_index: Option<i64>,
    pub custom_color: Option<&'a str>,
}

impl<'a> From<&'a HostProject> for ProjectFields<'a> {
    fn from(project: &'a HostProject) -> Self {
        ProjectFields {
            label: project.label.as_deref(),
            mascot: project.mascot.as_deref(),
            identity: project.identity,
            icon: project.icon.as_deref(),
            color_index: project.color_index.map(i64::from),
            custom_color: project.custom_color.as_deref(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectIcon {
    Code,
    Globe,
    Rocket,
    Book,
    Terminal,
    Package,
    Flask,
    Database,
    Phone,
    Palette,
}

impl ProjectIcon {
    pub const ALL: [ProjectIcon; 10] = [
        ProjectIcon::Code,
        ProjectIcon::Globe,
        ProjectIcon::Rocket,
        ProjectIcon::Book,
        ProjectIcon::Terminal,
        ProjectIcon::Package,
        ProjectIcon::Flask,
        ProjectIcon::Database,
        ProjectIcon::Phone,
        ProjectIcon::Palette,
    ];

    pub fn id(self) -> &'static str {
        match self {
            ProjectIcon::Code => "code",
            ProjectIcon::Globe => "globe",
            ProjectIcon::Rocket => "rocket",
            ProjectIcon::Book => "book",
            ProjectIcon::Terminal => "terminal",
            ProjectIcon::Package => "package",
            ProjectIcon::Flask => "flask",
            ProjectIcon::Database => "database",
            ProjectIcon::Phone => "phone",
            ProjectIcon::Palette => "palette",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ProjectIcon::Code => "Code",
            ProjectIcon::Globe => "Globe",
            ProjectIcon::Rocket => "Rocket",
            ProjectIcon::Book => "Book",
            ProjectIcon::Terminal => "Terminal",
            ProjectIcon::Package => "Package",
            ProjectIcon::Flask => "Test tube",
            ProjectIcon::Database => "Database",
            ProjectIcon::Phone => "Phone",
            ProjectIcon::Palette => "Paint",
        }
    }

    pub fn parse(id: &str) -> Option<ProjectIcon> {
        ProjectIcon::ALL.into_iter().find(|icon| icon.id() == id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectMark {
    None,
    Icon {
        icon: ProjectIcon,
        color: Paint,
    },
    Mascot {
        mascot: &'static Mascot,
        color: Paint,
    },
    Logo {
        project: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectAppearance {
    pub mascot: &'static Mascot,
    pub color: Paint,
    pub label: String,
    pub mark: ProjectMark,
}

pub fn resolve_project_appearance(cwd: &str, fields: ProjectFields) -> ProjectAppearance {
    let name = project_name(cwd);
    let label = fields
        .label
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .unwrap_or(name);
    let mascot = project_mascot(name, fields.mascot);
    let color = appearance_color(fields.custom_color, fields.color_index, name);
    let mark = match fields.identity.unwrap_or_default() {
        ProjectIdentity::Icon => ProjectMark::Icon {
            icon: fields
                .icon
                .and_then(ProjectIcon::parse)
                .unwrap_or(ProjectIcon::Code),
            color: color.clone(),
        },
        ProjectIdentity::Mascot => ProjectMark::Mascot {
            mascot,
            color: color.clone(),
        },
        ProjectIdentity::Logo => ProjectMark::Logo {
            project: cwd.to_owned(),
        },
        ProjectIdentity::None | ProjectIdentity::Unknown => ProjectMark::None,
    };
    ProjectAppearance {
        mascot,
        color,
        label: label.to_owned(),
        mark,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_accent_is_a_non_neutral_palette_colour_unless_a_valid_custom_one_wins() {
        assert_eq!(folder_accent(Some(3), Some("red")), Some(Paint::Palette(3)));
        assert_eq!(folder_accent(Some(8), None), Some(Paint::Palette(8)));
        assert_eq!(folder_accent(Some(0), None), None);
        assert_eq!(folder_accent(Some(9), None), None);
        assert_eq!(folder_accent(Some(-1), None), None);
        assert_eq!(folder_accent(None, None), None);
    }

    fn mark(identity: Option<ProjectIdentity>, icon: Option<&str>) -> ProjectMark {
        resolve_project_appearance(
            "/work/atlas",
            ProjectFields {
                identity,
                icon,
                mascot: Some("cat"),
                color_index: Some(3),
                ..Default::default()
            },
        )
        .mark
    }

    #[test]
    fn an_absent_or_unknown_identity_draws_no_mark_even_with_a_saved_mascot() {
        assert_eq!(mark(None, Some("rocket")), ProjectMark::None);
        assert_eq!(
            mark(Some(ProjectIdentity::Unknown), Some("rocket")),
            ProjectMark::None
        );
        assert_eq!(mark(Some(ProjectIdentity::None), None), ProjectMark::None);
    }

    #[test]
    fn an_icon_identity_draws_its_wire_icon_in_the_project_colour() {
        assert_eq!(
            mark(Some(ProjectIdentity::Icon), Some("rocket")),
            ProjectMark::Icon {
                icon: ProjectIcon::Rocket,
                color: Paint::Palette(3),
            }
        );
        assert_eq!(
            mark(Some(ProjectIdentity::Icon), Some("Rocket!")),
            ProjectMark::Icon {
                icon: ProjectIcon::Code,
                color: Paint::Palette(3),
            }
        );
        assert_eq!(
            mark(Some(ProjectIdentity::Icon), None),
            ProjectMark::Icon {
                icon: ProjectIcon::Code,
                color: Paint::Palette(3),
            }
        );
    }

    #[test]
    fn a_mascot_identity_draws_the_saved_mascot_and_a_logo_identity_names_its_project() {
        assert_eq!(
            mark(Some(ProjectIdentity::Mascot), None),
            ProjectMark::Mascot {
                mascot: project_mascot("atlas", Some("cat")),
                color: Paint::Palette(3),
            }
        );
        assert_eq!(
            mark(Some(ProjectIdentity::Logo), None),
            ProjectMark::Logo {
                project: "/work/atlas".into(),
            }
        );
    }

    #[test]
    fn every_project_icon_round_trips_through_its_wire_id() {
        let ids = ProjectIcon::ALL.map(ProjectIcon::id);
        assert_eq!(
            ids,
            [
                "code", "globe", "rocket", "book", "terminal", "package", "flask", "database",
                "phone", "palette",
            ]
        );
        for icon in ProjectIcon::ALL {
            assert_eq!(ProjectIcon::parse(icon.id()), Some(icon));
        }
    }
}
