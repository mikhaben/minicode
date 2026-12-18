use minicode_kernel::LimitExceeded;
use minicode_protocol::AppId;
use minicode_protocol::minibot::{
    MinibotHome, MinibotProfile, MinibotProfileUpdateParams, MinibotSideChatAgent, MinibotTone,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::error::MinibotError;

const DEFAULT_NAME: &str = "Mini";
const DEFAULT_SHAPE: &str = "squircle";
const DEFAULT_COLOR: &str = "#3EF0B1";
const DEFAULT_TONE: MinibotTone = MinibotTone::Warm;

const NAME_CHARS: u64 = 64;
const SHAPE_CHARS: u64 = 32;
const KEEP_IN_MIND_CHARS: u64 = 4000;
const MODEL_CHARS: u64 = 200;
const MODEL_SETTINGS: u64 = 20;
const MODEL_SETTING_KEY_CHARS: usize = 64;
const MODEL_SETTING_CHARS: u64 = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Row {
    pub name: String,
    pub shape: String,
    pub color: String,
    pub tone: MinibotTone,
    pub onboarded: bool,
    pub home_session_id: Option<String>,
    pub home_project_id: Option<String>,
    pub pending: Option<(String, String)>,
    pub updated_at: i64,
}

impl Default for Row {
    fn default() -> Row {
        Row {
            name: DEFAULT_NAME.to_owned(),
            shape: DEFAULT_SHAPE.to_owned(),
            color: DEFAULT_COLOR.to_owned(),
            tone: DEFAULT_TONE,
            onboarded: false,
            home_session_id: None,
            home_project_id: None,
            pending: None,
            updated_at: 0,
        }
    }
}

impl Row {
    pub fn profile(
        &self,
        home: Option<MinibotHome>,
        keep_in_mind: String,
        side_chat_agent: Option<MinibotSideChatAgent>,
    ) -> MinibotProfile {
        MinibotProfile {
            name: self.name.clone(),
            shape: self.shape.clone(),
            color: self.color.clone(),
            tone: self.tone,
            keep_in_mind,
            side_chat_agent,
            onboarded: self.onboarded,
            home,
            updated_at: self.updated_at,
        }
    }

    pub fn apply(&mut self, patch: &MinibotProfileUpdateParams) -> Result<(), MinibotError> {
        if let Some(name) = &patch.name {
            let name = name.trim();
            check_name(name)?;
            self.name = name.to_owned();
        }
        if let Some(shape) = &patch.shape {
            check_shape(shape)?;
            self.shape.clone_from(shape);
        }
        if let Some(color) = &patch.color {
            check_color(color)?;
            self.color.clone_from(color);
        }
        if let Some(tone) = patch.tone {
            if tone == MinibotTone::Unknown {
                return Err(MinibotError::Invalid(
                    "tone must be brief, warm or thorough".to_owned(),
                ));
            }
            self.tone = tone;
        }
        if let Some(onboarded) = patch.onboarded {
            self.onboarded = onboarded;
        }
        Ok(())
    }
}

fn check_name(name: &str) -> Result<(), MinibotError> {
    let chars = name.chars().count() as u64;
    if chars > NAME_CHARS {
        return Err(MinibotError::Limit {
            sentence: "The MiniBot name is too long.",
            limit: LimitExceeded {
                name: "minibot_name_chars",
                limit: NAME_CHARS,
                actual: chars,
            },
        });
    }
    if name.trim().is_empty() || name.chars().any(char::is_control) {
        return Err(MinibotError::Invalid(
            "name must hold a visible character and no control characters".to_owned(),
        ));
    }
    Ok(())
}

fn check_shape(shape: &str) -> Result<(), MinibotError> {
    let chars = shape.chars().count() as u64;
    if chars > SHAPE_CHARS {
        return Err(MinibotError::Limit {
            sentence: "The MiniBot shape id is too long.",
            limit: LimitExceeded {
                name: "minibot_shape_chars",
                limit: SHAPE_CHARS,
                actual: chars,
            },
        });
    }
    let valid = !shape.is_empty()
        && shape
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !valid {
        return Err(MinibotError::Invalid(
            "shape must be 1 to 32 of a-z, 0-9 and -".to_owned(),
        ));
    }
    Ok(())
}

pub(crate) fn keep_in_mind(text: &str) -> Result<&str, MinibotError> {
    let text = text.trim_end();
    let chars = text.chars().count() as u64;
    if chars > KEEP_IN_MIND_CHARS {
        return Err(MinibotError::Limit {
            sentence: "The MiniBot keep-in-mind text is too long.",
            limit: LimitExceeded {
                name: "minibot_keep_in_mind_chars",
                limit: KEEP_IN_MIND_CHARS,
                actual: chars,
            },
        });
    }
    if text.contains('\0') {
        return Err(MinibotError::Invalid(
            "keepInMind must hold no NUL characters".to_owned(),
        ));
    }
    Ok(text)
}

pub(crate) fn check_side_chat_agent(agent: &MinibotSideChatAgent) -> Result<(), MinibotError> {
    if agent.model.trim().is_empty() || agent.model.contains('\0') {
        return Err(MinibotError::Invalid(
            "sideChatAgent.model is blank or holds NUL".to_owned(),
        ));
    }
    at_most(
        "The side chat model is too long.",
        "model_chars",
        MODEL_CHARS,
        agent.model.chars().count() as u64,
    )?;
    at_most(
        "There are too many side chat model settings.",
        "model_settings",
        MODEL_SETTINGS,
        agent.model_settings.len() as u64,
    )?;
    for (key, value) in &agent.model_settings {
        let mut letters = key.chars();
        let valid_key = letters
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic())
            && letters.all(|rest| rest.is_ascii_alphanumeric())
            && key.len() <= MODEL_SETTING_KEY_CHARS;
        if !valid_key || value.contains('\0') {
            return Err(MinibotError::Invalid(format!(
                "sideChatAgent.modelSettings {key:?} needs a letter followed by at most 63 \
                 letters or digits, and a value without NUL"
            )));
        }
        at_most(
            "A side chat model setting is too long.",
            "model_setting_chars",
            MODEL_SETTING_CHARS,
            value.chars().count() as u64,
        )?;
    }
    Ok(())
}

fn at_most(
    sentence: &'static str,
    name: &'static str,
    limit: u64,
    actual: u64,
) -> Result<(), MinibotError> {
    if actual <= limit {
        return Ok(());
    }
    Err(MinibotError::Limit {
        sentence,
        limit: LimitExceeded {
            name,
            limit,
            actual,
        },
    })
}

fn check_color(color: &str) -> Result<(), MinibotError> {
    let valid = color.len() == 7
        && color.starts_with('#')
        && color[1..].bytes().all(|b| b.is_ascii_hexdigit());
    if !valid {
        return Err(MinibotError::Invalid("color must be #RRGGBB".to_owned()));
    }
    Ok(())
}

fn tone_text(tone: MinibotTone) -> &'static str {
    match tone {
        MinibotTone::Brief => "brief",
        MinibotTone::Warm => "warm",
        MinibotTone::Thorough => "thorough",
        MinibotTone::Unknown => "unknown",
    }
}

fn tone_of(text: &str) -> MinibotTone {
    match text {
        "brief" => MinibotTone::Brief,
        "warm" => MinibotTone::Warm,
        "thorough" => MinibotTone::Thorough,
        _ => MinibotTone::Unknown,
    }
}

pub(crate) fn read(conn: &Connection, app: AppId) -> Result<Row, MinibotError> {
    let row = conn
        .prepare_cached(
            "SELECT name, shape, color, tone, onboarded, home_session_id, home_project_id, \
             pending_command_id, pending_params, updated_at FROM minibot_profiles WHERE app = ?1",
        )?
        .query_row([app.as_str()], |row| {
            let pending: (Option<String>, Option<String>) = (row.get(7)?, row.get(8)?);
            Ok(Row {
                name: row.get(0)?,
                shape: row.get(1)?,
                color: row.get(2)?,
                tone: tone_of(&row.get::<_, String>(3)?),
                onboarded: row.get(4)?,
                home_session_id: row.get(5)?,
                home_project_id: row.get(6)?,
                pending: pending.0.zip(pending.1),
                updated_at: row.get(9)?,
            })
        })
        .optional()?;
    Ok(row.unwrap_or_default())
}

pub(crate) fn write(tx: &Transaction<'_>, app: AppId, row: &Row) -> Result<(), MinibotError> {
    let (pending_command_id, pending_params) = row
        .pending
        .as_ref()
        .map(|(id, params)| (Some(id.as_str()), Some(params.as_str())))
        .unwrap_or_default();
    tx.prepare_cached(
        "INSERT INTO minibot_profiles (app, name, shape, color, tone, onboarded, home_session_id, \
         home_project_id, pending_command_id, pending_params, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) ON CONFLICT (app) DO UPDATE SET \
         name = excluded.name, shape = excluded.shape, color = excluded.color, \
         tone = excluded.tone, onboarded = excluded.onboarded, \
         home_session_id = excluded.home_session_id, home_project_id = excluded.home_project_id, \
         pending_command_id = excluded.pending_command_id, \
         pending_params = excluded.pending_params, updated_at = excluded.updated_at",
    )?
    .execute(params![
        app.as_str(),
        row.name,
        row.shape,
        row.color,
        tone_text(row.tone),
        row.onboarded,
        row.home_session_id,
        row.home_project_id,
        pending_command_id,
        pending_params,
        row.updated_at,
    ])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patch() -> MinibotProfileUpdateParams {
        MinibotProfileUpdateParams::default()
    }

    #[test]
    fn each_field_is_checked() {
        let mut row = Row::default();
        let long = "x".repeat(65);
        match row.apply(&MinibotProfileUpdateParams {
            name: Some(long),
            ..patch()
        }) {
            Err(MinibotError::Limit { limit, .. }) => {
                assert_eq!(limit.to_string(), "minibot_name_chars=64, asked for 65");
            }
            other => panic!("{other:?}"),
        }
        let refused = [
            MinibotProfileUpdateParams {
                name: Some("  ".into()),
                ..patch()
            },
            MinibotProfileUpdateParams {
                name: Some("Mi\nni".into()),
                ..patch()
            },
            MinibotProfileUpdateParams {
                shape: Some("Squircle".into()),
                ..patch()
            },
            MinibotProfileUpdateParams {
                shape: Some(String::new()),
                ..patch()
            },
            MinibotProfileUpdateParams {
                color: Some("#3EF0B".into()),
                ..patch()
            },
            MinibotProfileUpdateParams {
                color: Some("#3EF0BZ".into()),
                ..patch()
            },
            MinibotProfileUpdateParams {
                tone: Some(MinibotTone::Unknown),
                ..patch()
            },
        ];
        for refused in refused {
            assert!(
                matches!(row.apply(&refused), Err(MinibotError::Invalid(_))),
                "{refused:?}"
            );
        }
        assert_eq!(row, Row::default());
        row.apply(&MinibotProfileUpdateParams {
            name: Some("Ada".into()),
            shape: Some("blob-2".into()),
            color: Some("#a1b2c3".into()),
            tone: Some(MinibotTone::Brief),
            keep_in_mind: None,
            side_chat_agent: None,
            onboarded: Some(true),
            app: None,
        })
        .unwrap();
        assert_eq!(
            (row.name.as_str(), row.shape.as_str(), row.color.as_str()),
            ("Ada", "blob-2", "#a1b2c3")
        );
        assert_eq!((row.tone, row.onboarded), (MinibotTone::Brief, true));
    }

    #[test]
    fn keep_in_mind_is_checked_in_characters() {
        let accented = "\u{e9}".repeat(4000);
        assert_eq!(
            keep_in_mind(&format!("{accented}\n \t\n")).unwrap(),
            accented
        );
        assert_eq!(
            keep_in_mind("  Call me Robin\n").unwrap(),
            "  Call me Robin"
        );
        assert_eq!(keep_in_mind(" \n").unwrap(), "");
        match keep_in_mind(&format!("{accented}x")) {
            Err(MinibotError::Limit { limit, .. }) => {
                assert_eq!(
                    limit.to_string(),
                    "minibot_keep_in_mind_chars=4000, asked for 4001"
                );
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            keep_in_mind("Call\0me"),
            Err(MinibotError::Invalid(_))
        ));
    }

    #[test]
    fn the_side_chat_agent_is_checked_as_a_create_would() {
        let agent = |model: &str, settings: &[(&str, &str)]| MinibotSideChatAgent {
            harness: "codex".parse().unwrap(),
            model: model.to_owned(),
            model_settings: settings
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
        };
        let at_limits = agent(&"\u{e9}".repeat(200), &[("effort", &"h".repeat(128))]);
        check_side_chat_agent(&at_limits).unwrap();
        let many: Vec<(String, String)> = (0..21).map(|n| (format!("k{n}"), "v".into())).collect();
        let many: Vec<(&str, &str)> = many.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        for (over, limit) in [
            (
                agent(&"x".repeat(201), &[]),
                "model_chars=200, asked for 201",
            ),
            (agent("gpt-5", &many), "model_settings=20, asked for 21"),
            (
                agent("gpt-5", &[("effort", &"h".repeat(129))]),
                "model_setting_chars=128, asked for 129",
            ),
        ] {
            match check_side_chat_agent(&over) {
                Err(MinibotError::Limit { limit: found, .. }) => {
                    assert_eq!(found.to_string(), limit);
                }
                other => panic!("{other:?}"),
            }
        }
        for refused in [
            agent(" ", &[]),
            agent("gpt\0-5", &[]),
            agent("gpt-5", &[("1effort", "high")]),
            agent("gpt-5", &[("reasoning-effort", "high")]),
            agent("gpt-5", &[("effort", "hi\0gh")]),
        ] {
            assert!(
                matches!(
                    check_side_chat_agent(&refused),
                    Err(MinibotError::Invalid(_))
                ),
                "{refused:?}"
            );
        }
    }
}
