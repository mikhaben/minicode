use std::io::{ErrorKind, Read};
use std::path::Path;

use minicode_platform::fs::{open_regular_nonblocking, write_atomic};
use minicode_protocol::minibot::{MinibotSideChatAgent, MinibotTone};

use super::error::MinibotError;

const FILES: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];
const KEEP_IN_MIND: &str = ".minibot/keep-in-mind.md";
const SIDE_CHAT_AGENT: &str = ".minibot/side-chat-agent.json";

pub(crate) fn render(name: &str, tone: MinibotTone, keep_in_mind: &str) -> String {
    let tone = match tone {
        MinibotTone::Brief => "Keep replies short: lead with the answer and skip the preamble.\n",
        MinibotTone::Warm => "Be friendly and conversational, and still get to the point.\n",
        MinibotTone::Thorough => {
            "Explain your reasoning and cover the details the user may need.\n"
        }
        MinibotTone::Unknown => "",
    };
    let keep_in_mind = keep_in_mind.trim();
    let keep_in_mind = if keep_in_mind.is_empty() {
        String::new()
    } else {
        format!("\n## Always keep in mind\n\n{keep_in_mind}\n")
    };
    format!(
        "<!-- MiniBot writes this file from its settings; edits here are replaced. -->\n\
         # {name}\n\nYou are {name}, the user's personal assistant on this machine.\n{tone}\
         {keep_in_mind}"
    )
}

pub(crate) fn write(
    home: &Path,
    name: &str,
    tone: MinibotTone,
    keep_in_mind: &str,
) -> Result<(), MinibotError> {
    std::fs::create_dir_all(home).map_err(|source| MinibotError::Write {
        path: home.to_owned(),
        source,
    })?;
    let text = render(name, tone, keep_in_mind);
    for file in FILES {
        let path = home.join(file);
        write_atomic(&path, text.as_bytes())
            .map_err(|source| MinibotError::Write { path, source })?;
    }
    Ok(())
}

pub(crate) async fn read_keep_in_mind(home: &Path) -> Result<String, MinibotError> {
    Ok(read(home, KEEP_IN_MIND)
        .await?
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default())
}

pub(crate) fn write_keep_in_mind(home: &Path, text: &str) -> Result<(), MinibotError> {
    let bytes = (!text.is_empty()).then_some(text.as_bytes());
    replace(&home.join(KEEP_IN_MIND), bytes)
}

pub(crate) async fn read_side_chat_agent(
    home: &Path,
) -> Result<Option<MinibotSideChatAgent>, MinibotError> {
    let Some(bytes) = read(home, SIDE_CHAT_AGENT).await? else {
        return Ok(None);
    };
    match serde_json::from_slice(&bytes) {
        Ok(agent) => Ok(Some(agent)),
        Err(_) => {
            tracing::warn!(
                error_kind = "store.decode",
                event = "minibot.side_chat_agent",
                subsystem = "minibot",
                outcome = "ignored",
                "MiniBot's side chat agent file isn't an agent, so side chats start with Mini's"
            );
            Ok(None)
        }
    }
}

async fn read(home: &Path, name: &'static str) -> Result<Option<Vec<u8>>, MinibotError> {
    let path = home.join(name);
    let owned = path.clone();
    let result = tokio::task::spawn_blocking(move || {
        let mut file = open_regular_nonblocking(&owned)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    })
    .await
    .map_err(|error| MinibotError::Read {
        path: path.clone(),
        source: std::io::Error::other(error),
    })?;
    match result {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) if error.kind() == ErrorKind::InvalidInput => {
            tracing::warn!(
                event = "minibot.profile_file",
                subsystem = "minibot",
                outcome = "ignored",
                error_kind = "file.not_regular",
                "MiniBot's {name} isn't a regular file"
            );
            Ok(None)
        }
        Err(source) => Err(MinibotError::Read { path, source }),
    }
}

pub(crate) fn write_side_chat_agent(
    home: &Path,
    agent: Option<&MinibotSideChatAgent>,
) -> Result<(), MinibotError> {
    let path = home.join(SIDE_CHAT_AGENT);
    let json = agent
        .map(serde_json::to_vec)
        .transpose()
        .map_err(|error| MinibotError::Write {
            path: path.clone(),
            source: error.into(),
        })?;
    replace(&path, json.as_deref())
}

fn replace(path: &Path, bytes: Option<&[u8]>) -> Result<(), MinibotError> {
    let Some(bytes) = bytes else {
        return match std::fs::remove_file(path) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(MinibotError::Write {
                path: path.to_owned(),
                source: error,
            }),
            _ => Ok(()),
        };
    };
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|source| MinibotError::Write {
            path: folder.to_owned(),
            source,
        })?;
    }
    write_atomic(path, bytes).map_err(|source| MinibotError::Write {
        path: path.to_owned(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BRIEF: &str = "<!-- MiniBot writes this file from its settings; edits here are replaced. -->\n\
                         # Mini\n\n\
                         You are Mini, the user's personal assistant on this machine.\n\
                         Keep replies short: lead with the answer and skip the preamble.\n";

    #[test]
    fn the_text_is_the_decisions() {
        assert_eq!(render("Mini", MinibotTone::Brief, ""), BRIEF);
        assert_eq!(render("Mini", MinibotTone::Brief, " \n\t\n"), BRIEF);
        assert_eq!(
            render(
                "Mini",
                MinibotTone::Brief,
                "\nCall me Robin.\n- Metric units\n\n"
            ),
            format!(
                "{BRIEF}\n## Always keep in mind\n\n\
                 Call me Robin.\n- Metric units\n"
            )
        );
    }

    #[test]
    fn every_tone_keeps_the_section() {
        for (tone, sentence) in [
            (
                MinibotTone::Brief,
                "Keep replies short: lead with the answer and skip the preamble.\n",
            ),
            (
                MinibotTone::Warm,
                "Be friendly and conversational, and still get to the point.\n",
            ),
            (
                MinibotTone::Thorough,
                "Explain your reasoning and cover the details the user may need.\n",
            ),
            (MinibotTone::Unknown, ""),
        ] {
            let text = render("Mini", tone, "Call me Robin");
            let expected = format!(
                "<!-- MiniBot writes this file from its settings; edits here are replaced. -->\n\
                 # Mini\n\nYou are Mini, the user's personal assistant on this machine.\n\
                 {sentence}\n## Always keep in mind\n\nCall me Robin\n"
            );
            assert_eq!(text, expected);
            assert_eq!(text.matches("## Always keep in mind").count(), 1, "{text}");
        }
    }
}
