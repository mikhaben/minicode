use minicode_app_client::rules::machines::{
    MachineVia, default_device_icon, default_machine_icon, is_machine_icon,
};
use minicode_protocol::auth::DeviceKind;

pub const MACHINE_ICON_GLYPHS: [(&str, &str, &str); 16] = [
    ("laptop", "laptop", "Laptop"),
    ("computer", "monitor", "Computer"),
    ("phone", "smartphone", "Phone"),
    ("server", "server", "Server"),
    ("cloud", "cloud", "Cloud"),
    ("home", "house", "Home"),
    ("work", "briefcase", "Work"),
    ("office", "building", "Office"),
    ("cpu", "cpu", "CPU"),
    ("database", "database", "Database"),
    ("game", "gamepad-2", "Game"),
    ("coffee", "coffee", "Coffee"),
    ("travel", "plane", "Travel"),
    ("rocket", "rocket", "Rocket"),
    ("satellite", "satellite", "Satellite"),
    ("atom", "atom", "Atom"),
];

fn glyph_of(icon: &str) -> Option<(&'static str, &'static str)> {
    MACHINE_ICON_GLYPHS
        .iter()
        .find(|(id, _, _)| *id == icon)
        .map(|(_, glyph, label)| (*glyph, *label))
}

pub fn machine_icon_label(icon: &str) -> Option<&'static str> {
    glyph_of(icon).map(|(_, label)| label)
}

pub fn machine_icon_id(icon: Option<&str>) -> &str {
    match icon {
        Some(icon) if is_machine_icon(Some(icon)) => icon,
        _ => default_machine_icon(MachineVia::Paired),
    }
}

pub fn machine_glyph(icon: Option<&str>) -> &'static str {
    glyph_of(machine_icon_id(icon)).map_or("monitor", |(glyph, _)| glyph)
}

pub fn device_glyph(kind: DeviceKind, icon: Option<&str>) -> &'static str {
    let shown = match icon {
        Some(icon) if is_machine_icon(Some(icon)) => Some(icon),
        _ => default_device_icon(kind),
    };
    match shown.and_then(glyph_of) {
        Some((glyph, _)) => glyph,
        None => match kind {
            DeviceKind::Desktop => "monitor",
            DeviceKind::Web => "globe",
            DeviceKind::Mobile | DeviceKind::Unknown => "smartphone",
        },
    }
}
