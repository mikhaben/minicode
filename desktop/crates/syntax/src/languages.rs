use std::sync::OnceLock;

use serde::Deserialize;

include!(concat!(env!("OUT_DIR"), "/grammars.rs"));

#[derive(Debug, Deserialize)]
pub struct Language {
    pub id: String,
    pub aliases: Vec<String>,
    pub root: String,
    pub grammars: Vec<String>,
}

#[derive(Deserialize)]
struct Index {
    languages: Vec<Language>,
}

pub fn languages() -> &'static [Language] {
    static INDEX: OnceLock<Index> = OnceLock::new();
    &INDEX
        .get_or_init(|| {
            serde_json::from_str(include_str!("../languages.json"))
                .expect("languages.json is written by write-shiki.ts")
        })
        .languages
}

pub fn language_id(name: &str) -> Option<&'static str> {
    let wanted = name.trim().to_lowercase();
    languages()
        .iter()
        .find(|language| language.id == wanted || language.aliases.contains(&wanted))
        .map(|language| language.id.as_str())
}

pub(crate) fn language(id: &str) -> Option<&'static Language> {
    languages().iter().find(|language| language.id == id)
}

pub(crate) fn grammar_json(name: &str) -> &'static str {
    let index = GRAMMARS
        .binary_search_by(|(candidate, _)| (*candidate).cmp(name))
        .unwrap_or_else(|_| panic!("languages.json names grammar {name}, which grammars/ lacks"));
    GRAMMARS[index].1
}
