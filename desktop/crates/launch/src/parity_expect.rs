use minicode_ui::locator::Find;

fn id(value: &str) -> Find {
    Find::Id(value.into())
}

pub(super) fn state_target(app: &str, state: &str, selector: &str) -> Result<Find, String> {
    if state == "minicode-notes-filtered" && selector == "[aria-label=\"Notes\"]" {
        return Ok(id("palette-scope-notes"));
    }
    if state == "minicode-overlay-usage-popover" && selector == "[role=\"dialog\"]" {
        return Ok(id("provider-usage-details"));
    }
    if state == "minicode-overlay-model-picker" && selector == "[data-model-picker=\"true\"]" {
        return Ok(id("composer-model-card"));
    }
    target(app, selector)
}

fn target(app: &str, selector: &str) -> Result<Find, String> {
    if selector == "[data-project-search-ready]" {
        return Ok(id("project-search-0-0"));
    }
    if app == "minicode" && selector == "[aria-label=\"Close Terminal\"]" {
        return Ok(id("terminal-tabs-tab-0-close"));
    }
    if let Some(label) = selector
        .strip_prefix("[role=\"menu\"][aria-label=\"")
        .and_then(|value| value.strip_suffix("\"]"))
    {
        return Ok(id(&format!("menu:{label}")));
    }
    if selector == "[aria-label=\"Model selector\"]" {
        return Ok(id("model-picker-menu"));
    }
    if selector == "[aria-label=\"Add attachment\"][aria-expanded=\"true\"]" {
        return Ok(id("quick-choose-files"));
    }
    if app == "minicode" && selector.ends_with("[aria-label=\"Refresh logins and usage\"]") {
        return Ok(id("refresh-accounts"));
    }
    if selector.contains(".set-nav") {
        let page = selector
            .rsplit_once("[aria-label=\"")
            .and_then(|(_, tail)| tail.split('"').next());
        return Ok(page.map_or_else(
            || id("settings-current"),
            |page| id(&format!("settings-nav-current-{page}")),
        ));
    }
    if selector.contains("[role=\"dialog\"]")
        && (selector.contains("Search")
            || selector.contains("Command Palette")
            || selector.contains("data-file-picker"))
    {
        return Ok(id("minicode-palette"));
    }
    if let Some((_, tail)) = selector
        .rsplit_once("[aria-label=\"")
        .or_else(|| selector.rsplit_once("[aria-label^=\""))
        && let Some(label) = tail.split('"').next()
        && label != "Workspace"
    {
        return Ok(Find::Label(label.into()));
    }
    Ok(match selector {
        "#root > div" => id("quick-composer"),
        "[data-quick-git-popup=\"true\"]" => id("quick-git"),
        ".agent-transcript" => id("agent-transcript"),
        "[role=\"tablist\"][aria-label=\"Workspace\"]" => id("workspace"),
        "[data-app-settings=\"true\"] .connection-wire-flow" | ".connection-wire-flow" => {
            id("connection-topology")
        }
        "[data-app-settings=\"true\"] .sidebar-opacity-slider" => {
            Find::Label("Sidebar opacity".into())
        }
        "[data-app-settings=\"true\"]" => id("settings"),
        "[data-compact-project-rail=\"true\"]" => id("project-rail"),
        "[data-app-automations=\"true\"]" => id("automations"),
        "[data-app-notes=\"true\"]" => id("notes"),
        "[data-app-inbox=\"true\"]" => id("inbox"),
        "[data-inbox-detail-header=\"true\"]" => id("inbox-detail"),
        ".cm-editor" => id("file-editor"),
        "[role=\"tree\"]" => id("files-tree"),
        ".git-history-item" => id("git-history-row"),
        "[role=\"dialog\"], [role=\"alertdialog\"]" | "[role=\"dialog\"]" | ".dialog-layer" => {
            id("dialog")
        }
        "[role=\"menu\"]" => id("menu"),
        "[data-model-picker=\"true\"]" => id("model-picker-menu"),
        "[data-access-picker=\"true\"]" => id("access-picker-menu"),
        "[role=\"listbox\"]" => id("composer-completions"),
        "textarea[placeholder^=\"Ask, build\"]" => Find::Label("Ask, build".into()),
        "[data-overview-section=\"agents\"]" => id("overview-agents"),
        "[data-notice-stack]" => id("notice-stack"),
        ".onboarding [aria-label=\"Agent\"]" => Find::Label("Agent".into()),
        ".onboarding input" => Find::Label("Name".into()),
        ".onboarding .swatches" => id("onboarding-look"),
        ".onboarding" => id("onboarding"),
        ".main-pane .main" => id("minibot-home"),
        ".main-pane .bubble" => id("conversation-bubble"),
        "section.colx" | "[data-column]" => id("session-column"),
        ".hd-readonly" => id("session-readonly"),
        ".main-pane .composer" => id("minibot-composer"),
        ".sa-col" => id("subagents-column"),
        ".main-pane h2" => id("minibot-home-state"),
        ".boot-wait" => id("startup-waiting"),
        ".boot button" => Find::Label("Try again".into()),
        ".card-col" => id("card-column"),
        ".newtask" => id("dialog"),
        ".live-spot" => id("dialog"),
        ".r-top" => id("minibot-rail"),
        ".hello" => id("minibot-home"),
        ".sc .sc-head" => id("session-column"),
        _ => {
            return Err(format!(
                "{app} expect selector {selector:?} has no native locator mapping"
            ));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_access_picker_expectation_requires_its_open_menu() {
        assert_eq!(
            target("minicode", "[data-access-picker=\"true\"]"),
            Ok(id("access-picker-menu"))
        );
    }

    #[test]
    fn terminal_and_model_expectations_name_the_actual_native_surfaces() {
        assert_eq!(
            target("minicode", "[aria-label=\"Close Terminal\"]"),
            Ok(id("terminal-tabs-tab-0-close"))
        );
        assert_eq!(
            target("minicode", "[data-model-picker=\"true\"]"),
            Ok(id("model-picker-menu"))
        );
        assert_eq!(
            target("minicode", "[aria-label=\"Model selector\"]"),
            Ok(id("model-picker-menu"))
        );
        assert_eq!(
            state_target(
                "minicode",
                "minicode-overlay-usage-popover",
                "[role=\"dialog\"]"
            ),
            Ok(id("provider-usage-details"))
        );
        assert_eq!(
            state_target("minicode", "another-dialog", "[role=\"dialog\"]"),
            Ok(id("dialog"))
        );
        assert_eq!(
            state_target(
                "minicode",
                "minicode-overlay-model-picker",
                "[data-model-picker=\"true\"]"
            ),
            Ok(id("composer-model-card"))
        );
    }

    #[test]
    fn editor_and_account_expectations_name_their_actual_native_controls() {
        assert_eq!(target("minicode", ".cm-editor"), Ok(id("file-editor")));
        assert_eq!(
            target(
                "minicode",
                "[data-app-settings=\"true\"] [aria-label=\"Refresh logins and usage\"]"
            ),
            Ok(id("refresh-accounts"))
        );
        assert_eq!(
            target("minicode", "textarea[placeholder^=\"Ask, build\"]"),
            Ok(Find::Label("Ask, build".into()))
        );
    }
}
