use gpui::{Hsla, Rgba};
use minicode_theme::{ARTIFACT_CHART_COLORS, RADIUS_DESKTOP, Theme};

pub const HTML_SCHEME: &str = "minicodeartifact";
pub const PAGE_URL: &str = "minicodeartifact://localhost/page";
pub const PAGE_CHARS: usize = 240_000;

pub const HTML_CSP: &str = "sandbox allow-scripts; default-src 'none'; \
    script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
    img-src data: blob:; font-src data:; media-src data: blob:; \
    worker-src blob:; connect-src 'none'; frame-src 'none'; form-action 'none'; base-uri 'none'";

const FONT_SANS: &str = "system-ui, -apple-system, BlinkMacSystemFont, \"Segoe UI\", Roboto, \
    Oxygen, Ubuntu, Cantarell, \"Fira Sans\", \"Droid Sans\", \"Helvetica Neue\", sans-serif";
const FONT_MONO: &str = "ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, \
    \"Liberation Mono\", \"Courier New\", monospace";

const BOOTSTRAP_HEAD: &str = r##"<script>(function(){var s=document.createElement("style"),c=document.currentScript;c.parentNode.insertBefore(s,c.nextSibling);var base="html{background:var(--background);color:var(--foreground);font-family:var(--font-sans)}body{margin:0}";window.__minicodeTheme=function(css){s.textContent=css+base;};window.__minicodeTheme("##;
const BOOTSTRAP_TAIL: &str = r##");document.addEventListener("click",function(e){var a=e.target&&e.target.closest?e.target.closest("a[href]"):null,u;if(!a)return;try{u=new URL(a.getAttribute("href"),document.baseURI);}catch(x){return;}if(u.hash&&u.href.split("#")[0]===location.href.split("#")[0])return;e.preventDefault();if(/^https?:$/.test(u.protocol)&&e.isTrusted&&window.ipc)window.ipc.postMessage(JSON.stringify({type:"minicode:open-link",url:u.href}));},true);})();</script>"##;

fn css(color: Rgba) -> String {
    let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u8;
    format!(
        "rgb({} {} {} / {})",
        channel(color.r),
        channel(color.g),
        channel(color.b),
        (color.a.clamp(0., 1.) * 1000.).round() / 1000.
    )
}

fn mix(color: Hsla, amount: f32, base: Hsla) -> Rgba {
    let (color, base) = (color.to_rgb(), base.to_rgb());
    let blend = |a: f32, b: f32| a * amount + b * (1. - amount);
    Rgba {
        r: blend(color.r, base.r),
        g: blend(color.g, base.g),
        b: blend(color.b, base.b),
        a: blend(color.a, base.a),
    }
}

pub fn page_theme(theme: &Theme) -> String {
    let chart = ARTIFACT_CHART_COLORS.iter().map(|color| Rgba {
        r: f32::from(color.r) / 255.,
        g: f32::from(color.g) / 255.,
        b: f32::from(color.b) / 255.,
        a: 1.,
    });
    let colors = [
        ("--background", theme.bg.to_rgb()),
        ("--foreground", theme.text.to_rgb()),
        ("--muted", mix(theme.text, 0.55, theme.bg)),
        ("--surface", mix(theme.text, 0.05, theme.bg)),
        ("--border", mix(theme.text, 0.12, theme.bg)),
        ("--accent", theme.accent.to_rgb()),
        ("--link", theme.link.to_rgb()),
        ("--positive", theme.done.to_rgb()),
        ("--negative", theme.failed.to_rgb()),
    ]
    .into_iter()
    .map(|(name, color)| (name.to_owned(), css(color)))
    .chain(
        std::iter::once(theme.working.to_rgb())
            .chain(chart)
            .enumerate()
            .map(|(index, color)| (format!("--chart-{}", index + 1), css(color))),
    );
    let mut vars: String = colors
        .map(|(name, value)| format!("{name}:{value};"))
        .collect();
    vars.push_str(&format!(
        "--font-sans:{FONT_SANS};--font-mono:{FONT_MONO};--radius:{}px;",
        f32::from(RADIUS_DESKTOP.md)
    ));
    format!(":root{{color-scheme:dark;{vars}}}")
}

pub fn theme_script(theme: &Theme) -> String {
    format!(
        "window.__minicodeTheme({})",
        json_string(&page_theme(theme))
    )
}

fn json_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned())
}

pub fn too_long(chars: usize) -> Option<String> {
    (chars > PAGE_CHARS).then(|| {
        format!(
            "This visual is too long to show: artifact_page_chars={PAGE_CHARS}, asked for {chars}"
        )
    })
}

pub fn framed_page(body: &str, theme: &Theme) -> String {
    let bootstrap = format!(
        "{BOOTSTRAP_HEAD}{}{BOOTSTRAP_TAIL}",
        json_string(&page_theme(theme))
    );
    let lower = body.to_ascii_lowercase();
    let at = tag_end(&lower, "<head")
        .or_else(|| tag_end(&lower, "<html"))
        .or_else(|| {
            let start = lower.len() - lower.trim_start().len();
            lower[start..]
                .starts_with("<!doctype")
                .then(|| lower[start..].find('>').map(|end| start + end + 1))
                .flatten()
        })
        .unwrap_or(0);
    let mut page = String::with_capacity(body.len() + bootstrap.len());
    page.push_str(&body[..at]);
    page.push_str(&bootstrap);
    page.push_str(&body[at..]);
    page
}

fn tag_end(lower: &str, name: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(found) = lower[from..].find(name) {
        let start = from + found;
        let next = start + name.len();
        match lower.as_bytes().get(next) {
            Some(b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r' | b'\x0c') => {
                return lower[next..].find('>').map(|end| next + end + 1);
            }
            _ => from = next,
        }
    }
    None
}

pub fn served(method: &str, path: &str) -> bool {
    method.eq_ignore_ascii_case("GET") && path == "/page"
}

pub fn allows_navigation(url: &str) -> bool {
    url == PAGE_URL || url.starts_with(&format!("{PAGE_URL}#"))
}

pub fn link_to_open(message: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(message).ok()?;
    if value.get("type")?.as_str()? != "minicode:open-link" {
        return None;
    }
    let url = value.get("url")?.as_str()?;
    let scheme = url.split_once("://")?.0;
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        .then(|| url.to_owned())
}

#[cfg(test)]
mod tests {
    use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

    use super::*;

    fn theme() -> Theme {
        derive_theme(&DEFAULT_APPEARANCE)
    }

    #[test]
    fn the_bootstrap_leads_the_head_and_never_precedes_the_doctype() {
        let theme = theme();
        let page = framed_page(
            "<!DOCTYPE html><html><head><title>t</title></head><body><header>x</header></body></html>",
            &theme,
        );
        assert!(
            page.starts_with("<!DOCTYPE html><html><head><script>"),
            "{page}"
        );
        assert!(
            page.ends_with(
                "</script><title>t</title></head><body><header>x</header></body></html>"
            )
        );
        let bare = framed_page("<!doctype html>\n<p>x</p>", &theme);
        assert!(bare.starts_with("<!doctype html><script>"));
        assert!(framed_page("<header>x</header>", &theme).starts_with("<script>"));
    }

    #[test]
    fn the_page_carries_the_app_theme_as_its_named_colors() {
        let css = page_theme(&theme());
        for name in [
            "--background",
            "--foreground",
            "--muted",
            "--surface",
            "--border",
            "--accent",
            "--link",
            "--positive",
            "--negative",
            "--chart-1",
            "--chart-6",
            "--font-sans",
            "--font-mono",
            "--radius",
        ] {
            assert!(css.contains(&format!("{name}:")), "{name} in {css}");
        }
        assert!(
            !css.contains("var("),
            "a page cannot resolve the app's variables: {css}"
        );
        assert!(css.contains("--chart-2:rgb(16 185 129 / 1);"), "{css}");
    }

    #[test]
    fn the_policy_names_no_network_source() {
        assert!(HTML_CSP.starts_with("sandbox allow-scripts;"));
        assert!(HTML_CSP.contains("connect-src 'none'"));
        assert!(!HTML_CSP.contains("http"));
        assert!(!HTML_CSP.contains("'self'"));
    }

    #[test]
    fn only_the_page_itself_serves_and_loads() {
        assert!(served("GET", "/page"));
        assert!(!served("POST", "/page"));
        assert!(!served("GET", "/other"));
        assert!(allows_navigation(PAGE_URL));
        assert!(allows_navigation(&format!("{PAGE_URL}#section")));
        assert!(!allows_navigation("https://example.com/"));
        assert!(!allows_navigation("minicodeartifact://localhost/other"));
    }

    #[test]
    fn only_a_web_link_the_reader_clicked_opens() {
        let message = |url: &str| format!(r#"{{"type":"minicode:open-link","url":"{url}"}}"#);
        assert_eq!(
            link_to_open(&message("https://example.com/a")),
            Some("https://example.com/a".to_owned())
        );
        assert_eq!(link_to_open(&message("file:///etc/hosts")), None);
        assert_eq!(link_to_open(&message("javascript:alert(1)")), None);
        assert_eq!(link_to_open(r#"{"type":"other","url":"https://x"}"#), None);
        assert_eq!(link_to_open("not json"), None);
    }

    #[test]
    fn a_page_over_the_daemons_cap_names_the_cap_and_its_length() {
        assert_eq!(too_long(PAGE_CHARS), None);
        assert_eq!(
            too_long(PAGE_CHARS + 1),
            Some(format!(
                "This visual is too long to show: artifact_page_chars={PAGE_CHARS}, asked for {}",
                PAGE_CHARS + 1
            ))
        );
    }
}
