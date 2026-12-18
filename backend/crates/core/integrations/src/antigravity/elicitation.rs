use minicode_harness::api::UserQuestionReply;
use minicode_harness::shared::questions::CUSTOM_OPTION_ID;
use minicode_protocol::sessions::{UserQuestion, UserQuestionOption};
use serde_json::{Map, Value, json};

use super::acp::str_field;

#[derive(Debug)]
pub(super) struct Form {
    fields: Vec<Field>,
}

#[derive(Debug)]
struct Field {
    question: UserQuestion,
    custom_id: Option<String>,
}

impl Form {
    pub(super) fn parse(params: &Value) -> Option<Self> {
        if str_field(params, "mode") != Some("form") {
            return None;
        }
        let schema = params.get("requestedSchema")?;
        if str_field(schema, "type") != Some("object") {
            return None;
        }
        if let Some(required) = schema.get("required")
            && !required.as_array()?.is_empty()
        {
            return None;
        }
        let properties = schema.get("properties")?.as_object()?;
        let mut fields = Vec::new();
        for (id, field) in properties {
            if let Some(base) = id.strip_suffix("_other") {
                if !properties.contains_key(base)
                    || str_field(field, "type") != Some("string")
                    || str_field(field, "title") != Some("Other")
                {
                    return None;
                }
                continue;
            }
            let number: usize = id.strip_prefix('q')?.parse().ok()?;
            let write_in = format!("{id}_other");
            let custom_id = properties.contains_key(&write_in).then_some(write_in);
            fields.push((number, parse_field(id, field, custom_id)?));
        }
        if fields.is_empty() {
            return None;
        }
        fields.sort_by_key(|(index, _)| *index);
        Some(Self {
            fields: fields.into_iter().map(|(_, field)| field).collect(),
        })
    }

    pub(super) fn questions(&self) -> Vec<UserQuestion> {
        self.fields
            .iter()
            .map(|field| field.question.clone())
            .collect()
    }

    pub(super) fn answer(&self, reply: &UserQuestionReply) -> Option<Value> {
        let UserQuestionReply::Answered { answers, custom } = reply else {
            return None;
        };
        let mut content = Map::new();
        for field in &self.fields {
            let question = &field.question;
            let choices = answers.get(&question.id).map_or(&[][..], Vec::as_slice);
            let (write_in, selections): (Vec<_>, Vec<_>) = choices
                .iter()
                .partition(|id| field.custom_id.is_some() && id.as_str() == CUSTOM_OPTION_ID);
            if selections.iter().any(|id| {
                !question
                    .options
                    .iter()
                    .any(|option| option.id.as_str() == id.as_str())
            }) || !question.multi_select && selections.len() > 1
            {
                return None;
            }
            if let Some((id, text)) = field.custom_id.as_ref().zip(custom.get(&question.id))
                && !text.trim().is_empty()
            {
                content.insert(id.clone(), json!(text));
            } else if !write_in.is_empty() {
                return None;
            }
            if question.multi_select && !selections.is_empty() {
                content.insert(question.id.clone(), json!(selections));
            } else if let Some(id) = selections.first() {
                content.insert(question.id.clone(), json!(id));
            }
        }
        (!content.is_empty()).then_some(json!({"action":"accept", "content":content}))
    }
}

fn parse_field(id: &str, field: &Value, custom_id: Option<String>) -> Option<Field> {
    let multi_select = match str_field(field, "type")? {
        "array" => true,
        "string" => false,
        _ => return None,
    };
    let choices = if multi_select {
        field.get("items")?
    } else {
        field
    };
    let options = if let Some(variants) = choices.get("oneOf").or_else(|| choices.get("anyOf")) {
        variants
            .as_array()?
            .iter()
            .map(|option| {
                let id = str_field(option, "const")?;
                Some(UserQuestionOption {
                    id: id.to_owned(),
                    label: str_field(option, "title").unwrap_or(id).to_owned(),
                    description: None,
                })
            })
            .collect::<Option<Vec<_>>>()?
    } else {
        choices
            .get("enum")?
            .as_array()?
            .iter()
            .map(|option| {
                let id = option.as_str()?.to_owned();
                Some(UserQuestionOption {
                    label: id.clone(),
                    id,
                    description: None,
                })
            })
            .collect::<Option<Vec<_>>>()?
    };
    if options.is_empty()
        || options
            .iter()
            .any(|option| option.id.is_empty() || option.id == CUSTOM_OPTION_ID)
    {
        return None;
    }
    Some(Field {
        question: UserQuestion {
            id: id.to_owned(),
            header: None,
            prompt: str_field(field, "title")?.to_owned(),
            multi_select,
            allow_custom: custom_id.is_some(),
            options,
        },
        custom_id,
    })
}

pub(super) fn cancelled() -> Value {
    json!({"action":"cancel"})
}
