use std::collections::HashMap;

use super::super::pure_cases;
use minicode_app_client::rules::mcp::{
    McpAvailability, McpTag, mcp_context_text, mcp_picker_servers, mcp_tag_parts, new_mcp_tag,
    tagged_mcp_servers,
};
use minicode_protocol::context::{McpConnection, McpHealthState};
use serde_json::{Value, json};

fn server(value: &Value) -> Result<McpConnection, String> {
    let mut connection = json!({ "transport": "stdio", "enabled": true });
    if let (Some(base), Some(fields)) = (connection.as_object_mut(), value.as_object()) {
        base.extend(fields.clone());
    }
    serde_json::from_value(connection).map_err(|error| format!("not an MCP server: {error}"))
}

fn servers(value: &Value) -> Result<Vec<McpConnection>, String> {
    value
        .as_array()
        .ok_or("not a server list")?
        .iter()
        .map(server)
        .collect()
}

fn tags(value: &Value) -> Result<Vec<McpTag>, String> {
    value
        .as_array()
        .ok_or("input.tags is not an array")?
        .iter()
        .map(|tag| {
            Ok(McpTag {
                server: server(&tag["server"])?,
                token: tag["token"]
                    .as_str()
                    .ok_or("tag.token is not a string")?
                    .to_owned(),
            })
        })
        .collect()
}

fn text(input: &Value, name: &str) -> Result<String, String> {
    input[name]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("input.{name} is not a string"))
}

fn server_json(server: &McpConnection) -> Value {
    json!({
        "provider": server.provider.as_str(),
        "name": server.name,
        "scope": server.scope,
        "configPath": server.config_path,
    })
}

pub fn new_tag(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        Ok(json!(
            new_mcp_tag(&server(&input["server"])?, &tags(&input["existing"])?).token
        ))
    })
}

pub fn tag_parts(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let text = text(input, "text")?;
        let tags = tags(&input["tags"])?;
        Ok(json!(
            mcp_tag_parts(&text, &tags)
                .into_iter()
                .map(|part| json!({
                    "text": &text[part.range],
                    "token": part.tag.map(|index| tags[index].token.clone()),
                }))
                .collect::<Vec<_>>()
        ))
    })
}

pub fn tagged_servers(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let tagged = tagged_mcp_servers(&text(input, "text")?, &tags(&input["tags"])?);
        Ok(json!(tagged.iter().map(server_json).collect::<Vec<_>>()))
    })
}

pub fn context_text(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        Ok(json!(mcp_context_text(
            &servers(&input["servers"])?,
            &text(input, "text")?
        )))
    })
}

pub fn picker_servers(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let health: HashMap<String, McpHealthState> = input["claudeHealth"]
            .as_array()
            .ok_or("input.claudeHealth is not an array")?
            .iter()
            .map(|pair| {
                serde_json::from_value::<(String, McpHealthState)>(pair.clone())
                    .map_err(|error| format!("not a health pair: {error}"))
            })
            .collect::<Result<_, _>>()?;
        let rows = mcp_picker_servers(
            &servers(&input["connections"])?,
            &text(input, "harness")?,
            &health,
            &text(input, "query")?,
        );
        Ok(json!(
            rows.iter()
                .map(|row| json!({
                    "provider": row.server.provider.as_str(),
                    "name": row.server.name,
                    "scope": row.server.scope,
                    "availability": match row.availability {
                        McpAvailability::Available => "available",
                        McpAvailability::Authentication => "authentication",
                        McpAvailability::Unavailable => "unavailable",
                    },
                    "detail": row.detail,
                }))
                .collect::<Vec<_>>()
        ))
    })
}
