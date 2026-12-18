use super::*;

pub(super) fn normalize_group(value: &Value) -> Option<ProjectGroup> {
    let id = value
        .get("id")?
        .as_str()
        .filter(|id| !id.trim().is_empty())?;
    let name = value
        .get("name")?
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty())?;
    let custom_color = value
        .get("customColor")
        .and_then(Value::as_str)
        .and_then(HexColor::parse)
        .map(|hex| hex.as_str().to_ascii_lowercase());
    let color_index = value
        .get("colorIndex")
        .and_then(Value::as_u64)
        .filter(|index| (*index as usize) < PROJECT_COLOR_COUNT)
        .map(|index| index as u32)
        .filter(|_| custom_color.is_none());
    let mascot = value
        .get("mascot")
        .and_then(Value::as_str)
        .filter(|mascot| PROJECT_MASCOTS.iter().any(|known| known.name == *mascot))
        .map(str::to_owned);
    Some(ProjectGroup {
        id: id.to_owned(),
        name: name.to_owned(),
        collapsed: value.get("collapsed") == Some(&Value::Bool(true)),
        color_index,
        custom_color,
        mascot,
    })
}

pub(super) fn json(value: &impl Serialize) -> Result<String, WriteFailure> {
    serde_json::to_string(value)
        .map_err(|error| WriteFailure::other(format!("Saving the projects rail failed: {error}")))
}
