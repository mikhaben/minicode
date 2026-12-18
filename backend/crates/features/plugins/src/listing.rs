use std::collections::BTreeMap;

use minicode_protocol::plugins::{EnabledPlugin, PluginInfo, PluginRunError, PluginSettings};

use crate::discovery::Found;
use crate::settings::with_stored;

pub(crate) fn info(
    found: Found,
    enabled: &[EnabledPlugin],
    stored: &PluginSettings,
    errors: &BTreeMap<String, PluginRunError>,
) -> PluginInfo {
    match found.manifest {
        Ok(manifest) => {
            let listed = enabled.iter().find(|entry| entry.id == manifest.id);
            let on = listed.is_some_and(|entry| entry.digest == found.digest);
            PluginInfo {
                last_error: errors
                    .get(&manifest.id)
                    .filter(|error| {
                        on && manifest
                            .badges
                            .iter()
                            .any(|badge| badge.key == error.badge_key)
                    })
                    .cloned(),
                settings: with_stored(manifest.settings, stored.get(&manifest.id)),
                id: manifest.id,
                name: Some(manifest.name),
                version: Some(manifest.version),
                description: manifest.description,
                badges: manifest.badges,
                commands: manifest.commands,
                placements: manifest.placements,
                digest: found.digest,
                enabled: on,
                changed: listed.is_some() && !on,
                problem: None,
            }
        }
        Err(problem) => PluginInfo {
            id: found.folder_name,
            name: None,
            version: None,
            description: None,
            badges: Vec::new(),
            commands: Vec::new(),
            placements: Vec::new(),
            settings: Vec::new(),
            digest: String::new(),
            enabled: false,
            changed: false,
            problem: Some(problem),
            last_error: None,
        },
    }
}
