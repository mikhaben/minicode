use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

const PREVIEW: &str = include_str!("../preview.json");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Preview {
    name_suffix: String,
    identifier_suffix: String,
    #[serde(rename = "archiveSuffix")]
    _archive_suffix: String,
    executables: BTreeMap<String, String>,
}

fn preview() -> Result<Preview, String> {
    serde_json::from_str(PREVIEW).map_err(|error| format!("packaging/preview.json: {error}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum App {
    Minicode,
    Minibot,
}

impl App {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "minicode" => Ok(App::Minicode),
            "minibot" => Ok(App::Minibot),
            other => Err(format!("--app is minicode or minibot, not {other}")),
        }
    }

    fn key(self) -> &'static str {
        match self {
            App::Minicode => "minicode",
            App::Minibot => "minibot",
        }
    }

    pub fn native_binary(self) -> Result<String, String> {
        preview()?
            .executables
            .remove(self.key())
            .ok_or_else(|| format!("packaging/preview.json names no {} executable", self.key()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Linux,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Identity {
    Preview,
    Release,
}

impl Identity {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "preview" => Ok(Identity::Preview),
            "release" => Ok(Identity::Release),
            other => Err(format!("--identity is preview or release, not {other}")),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Input {
    display_name: String,
    bundle_name: String,
    bundle_identifier: String,
    executable: String,
    version: String,
    #[serde(rename = "archiveName")]
    _archive_name: String,
    icons: Vec<String>,
    resources: BTreeMap<String, String>,
    category: Option<String>,
    payload_target: String,
    info_plist: String,
    entitlements: Option<String>,
    linux: Option<Linux>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Linux {
    category: Option<String>,
    resources: Option<BTreeMap<String, String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Descriptor {
    pub product_name: String,
    pub bundle_name: String,
    pub bundle_id: String,
    pub executable: String,
    pub version: String,
    pub icons: Vec<PathBuf>,
    pub resources: BTreeMap<PathBuf, String>,
    pub category: Option<String>,
    pub payload_target: String,
    pub entitlements: Option<PathBuf>,
    pub info_plist: plist::Dictionary,
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
}

fn asset(base: &Path, path: &str) -> Result<PathBuf, String> {
    let full = base.join(path);
    if !full.is_file() {
        return Err(format!(
            "{}: missing descriptor asset {path}",
            base.display()
        ));
    }
    Ok(full)
}

impl Descriptor {
    pub fn read(
        repo: &Path,
        app: App,
        identity: Identity,
        platform: Platform,
    ) -> Result<Self, String> {
        let base = repo.join("desktop/packaging/apps").join(app.key());
        let mut input: Input = read_json(&base.join("app.json"))?;
        if platform == Platform::Linux
            && let Some(linux) = input.linux
        {
            if let Some(category) = linux.category {
                input.category = Some(category);
            }
            if let Some(resources) = linux.resources {
                input.resources = resources;
            }
        }
        let (product_name, bundle_name, bundle_id, executable) = match identity {
            Identity::Release => (
                input.display_name,
                input.bundle_name,
                input.bundle_identifier,
                input.executable,
            ),
            Identity::Preview => {
                let preview = preview()?;
                (
                    format!("{}{}", input.display_name, preview.name_suffix),
                    format!("{}{}", input.bundle_name, preview.name_suffix),
                    format!("{}{}", input.bundle_identifier, preview.identifier_suffix),
                    app.native_binary()?,
                )
            }
        };
        let icons = input
            .icons
            .iter()
            .map(|path| asset(&base, path))
            .collect::<Result<Vec<_>, _>>()?;
        if icons.is_empty() {
            return Err(format!("{}: icons must not be empty", base.display()));
        }
        let resources = input
            .resources
            .into_iter()
            .map(|(source, target)| Ok((asset(&base, &source)?, target)))
            .collect::<Result<BTreeMap<_, _>, String>>()?;
        let entitlements = input
            .entitlements
            .map(|path| asset(&base, &path))
            .transpose()?;
        let mut info_plist = plist::Value::from_file(asset(&base, &input.info_plist)?)
            .map_err(|error| format!("{}: {error}", base.display()))?
            .into_dictionary()
            .ok_or_else(|| format!("{}: infoPlist must be a dictionary", base.display()))?;
        for (key, value) in [
            ("CFBundleIdentifier", &bundle_id),
            ("CFBundleDisplayName", &product_name),
            ("CFBundleName", &bundle_name),
            ("CFBundleExecutable", &executable),
            ("CFBundleShortVersionString", &input.version),
            ("CFBundleVersion", &input.version),
        ] {
            info_plist.insert(key.into(), plist::Value::String(value.clone()));
        }
        Ok(Self {
            product_name,
            bundle_name,
            bundle_id,
            executable,
            version: input.version,
            icons,
            resources,
            category: input.category,
            payload_target: input.payload_target,
            entitlements,
            info_plist,
        })
    }
}

#[cfg(test)]
mod tests;
