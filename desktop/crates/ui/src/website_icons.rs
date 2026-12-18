use std::borrow::Cow;

type Website = (&'static [&'static str], &'static str, &'static [u8]);

const WEBSITES: &[Website] = &[
    (
        &["x.com", "twitter.com"],
        "minicode/websites/x.svg",
        include_bytes!("../assets/websites/x.svg"),
    ),
    (
        &["facebook.com", "fb.com", "fb.watch"],
        "minicode/websites/facebook.svg",
        include_bytes!("../assets/websites/facebook.svg"),
    ),
    (
        &["instagram.com", "instagr.am"],
        "minicode/websites/instagram.svg",
        include_bytes!("../assets/websites/instagram.svg"),
    ),
    (
        &["reddit.com", "redd.it"],
        "minicode/websites/reddit.svg",
        include_bytes!("../assets/websites/reddit.svg"),
    ),
    (
        &["threads.com", "threads.net"],
        "minicode/websites/threads.svg",
        include_bytes!("../assets/websites/threads.svg"),
    ),
    (
        &["bsky.app"],
        "minicode/websites/bluesky.svg",
        include_bytes!("../assets/websites/bluesky.svg"),
    ),
    (
        &["mastodon.social"],
        "minicode/websites/mastodon.svg",
        include_bytes!("../assets/websites/mastodon.svg"),
    ),
    (
        &["linkedin.com", "lnkd.in"],
        "minicode/websites/linkedin.svg",
        include_bytes!("../assets/websites/linkedin.svg"),
    ),
    (
        &["youtube.com", "youtu.be"],
        "minicode/websites/youtube.svg",
        include_bytes!("../assets/websites/youtube.svg"),
    ),
    (
        &["tiktok.com"],
        "minicode/websites/tiktok.svg",
        include_bytes!("../assets/websites/tiktok.svg"),
    ),
    (
        &["pinterest.com", "pin.it"],
        "minicode/websites/pinterest.svg",
        include_bytes!("../assets/websites/pinterest.svg"),
    ),
    (
        &["snapchat.com"],
        "minicode/websites/snapchat.svg",
        include_bytes!("../assets/websites/snapchat.svg"),
    ),
    (
        &["twitch.tv"],
        "minicode/websites/twitch.svg",
        include_bytes!("../assets/websites/twitch.svg"),
    ),
    (
        &["discord.com", "discord.gg"],
        "minicode/websites/discord.svg",
        include_bytes!("../assets/websites/discord.svg"),
    ),
    (
        &["slack.com"],
        "minicode/websites/slack.svg",
        include_bytes!("../assets/websites/slack.svg"),
    ),
    (
        &["telegram.org", "t.me"],
        "minicode/websites/telegram.svg",
        include_bytes!("../assets/websites/telegram.svg"),
    ),
    (
        &["whatsapp.com", "wa.me"],
        "minicode/websites/whatsapp.svg",
        include_bytes!("../assets/websites/whatsapp.svg"),
    ),
    (
        &["signal.org"],
        "minicode/websites/signal.svg",
        include_bytes!("../assets/websites/signal.svg"),
    ),
    (
        &["messenger.com"],
        "minicode/websites/messenger.svg",
        include_bytes!("../assets/websites/messenger.svg"),
    ),
    (
        &["wechat.com"],
        "minicode/websites/wechat.svg",
        include_bytes!("../assets/websites/wechat.svg"),
    ),
    (
        &["openai.com", "chatgpt.com"],
        "minicode/websites/openai.svg",
        include_bytes!("../assets/icons/hugeicons/openai-mark.svg"),
    ),
    (
        &["anthropic.com"],
        "minicode/websites/anthropic.svg",
        include_bytes!("../assets/icons/hugeicons/anthropic-mark.svg"),
    ),
    (
        &["claude.ai", "claude.com"],
        "minicode/websites/claude.svg",
        include_bytes!("../assets/websites/claude.svg"),
    ),
    (
        &["meta.com", "llama.com"],
        "minicode/websites/meta.svg",
        include_bytes!("../assets/websites/meta.svg"),
    ),
    (
        &["huggingface.co", "hf.co"],
        "minicode/websites/huggingface.svg",
        include_bytes!("../assets/websites/huggingface.svg"),
    ),
    (
        &["mistral.ai"],
        "minicode/websites/mistral.svg",
        include_bytes!("../assets/websites/mistral.svg"),
    ),
    (
        &["midjourney.com"],
        "minicode/websites/midjourney.svg",
        include_bytes!("../assets/websites/midjourney.svg"),
    ),
    (
        &["deepseek.com"],
        "minicode/websites/deepseek.svg",
        include_bytes!("../assets/websites/deepseek.svg"),
    ),
    (
        &["perplexity.ai"],
        "minicode/websites/perplexity.svg",
        include_bytes!("../assets/websites/perplexity.svg"),
    ),
    (
        &["cohere.com"],
        "minicode/websites/cohere.svg",
        include_bytes!("../assets/websites/cohere.svg"),
    ),
    (
        &["replicate.com"],
        "minicode/websites/replicate.svg",
        include_bytes!("../assets/websites/replicate.svg"),
    ),
    (
        &["stability.ai"],
        "minicode/websites/stability.svg",
        include_bytes!("../assets/websites/stability.svg"),
    ),
    (
        &["together.ai"],
        "minicode/websites/together.svg",
        include_bytes!("../assets/websites/together.svg"),
    ),
    (
        &["fireworks.ai"],
        "minicode/websites/fireworks.svg",
        include_bytes!("../assets/websites/fireworks.svg"),
    ),
    (
        &["groq.com"],
        "minicode/websites/groq.svg",
        include_bytes!("../assets/websites/groq.svg"),
    ),
    (
        &["ollama.com"],
        "minicode/websites/ollama.svg",
        include_bytes!("../assets/websites/ollama.svg"),
    ),
    (
        &["lmstudio.ai"],
        "minicode/websites/lmstudio.svg",
        include_bytes!("../assets/websites/lmstudio.svg"),
    ),
    (
        &["qwen.ai"],
        "minicode/websites/qwen.svg",
        include_bytes!("../assets/websites/qwen.svg"),
    ),
    (
        &["cursor.com", "cursor.sh"],
        "minicode/websites/cursor.svg",
        include_bytes!("../assets/websites/cursor.svg"),
    ),
    (
        &["windsurf.com", "codeium.com"],
        "minicode/websites/windsurf.svg",
        include_bytes!("../assets/websites/windsurf.svg"),
    ),
    (
        &["v0.dev", "v0.app"],
        "minicode/websites/v0.svg",
        include_bytes!("../assets/websites/v0.svg"),
    ),
    (
        &["lovable.dev"],
        "minicode/websites/lovable.svg",
        include_bytes!("../assets/websites/lovable.svg"),
    ),
    (
        &["replit.com"],
        "minicode/websites/replit.svg",
        include_bytes!("../assets/websites/replit.svg"),
    ),
    (
        &["vercel.com"],
        "minicode/websites/vercel.svg",
        include_bytes!("../assets/websites/vercel.svg"),
    ),
    (
        &["runwayml.com"],
        "minicode/websites/runway.svg",
        include_bytes!("../assets/websites/runway.svg"),
    ),
    (
        &["suno.com"],
        "minicode/websites/suno.svg",
        include_bytes!("../assets/websites/suno.svg"),
    ),
    (
        &["sambanova.ai"],
        "minicode/websites/sambanova.svg",
        include_bytes!("../assets/websites/sambanova.svg"),
    ),
    (
        &["nvidia.com"],
        "minicode/websites/nvidia.svg",
        include_bytes!("../assets/websites/nvidia.svg"),
    ),
    (
        &["amd.com"],
        "minicode/websites/amd.svg",
        include_bytes!("../assets/websites/amd.svg"),
    ),
    (
        &["google.com", "goo.gl", "ai.google.dev"],
        "minicode/websites/google.svg",
        include_bytes!("../assets/websites/google.svg"),
    ),
    (
        &["gemini.google.com"],
        "minicode/websites/googlegemini.svg",
        include_bytes!("../assets/websites/googlegemini.svg"),
    ),
    (
        &["drive.google.com"],
        "minicode/websites/googledrive.svg",
        include_bytes!("../assets/websites/googledrive.svg"),
    ),
    (
        &["docs.google.com"],
        "minicode/websites/googledocs.svg",
        include_bytes!("../assets/websites/googledocs.svg"),
    ),
    (
        &["colab.research.google.com"],
        "minicode/websites/googlecolab.svg",
        include_bytes!("../assets/websites/googlecolab.svg"),
    ),
    (
        &["apple.com", "icloud.com"],
        "minicode/websites/apple.svg",
        include_bytes!("../assets/websites/apple.svg"),
    ),
    (
        &["microsoft.com", "live.com", "office.com"],
        "minicode/websites/microsoft.svg",
        include_bytes!("../assets/websites/microsoft.svg"),
    ),
    (
        &["bing.com"],
        "minicode/websites/bing.svg",
        include_bytes!("../assets/websites/bing.svg"),
    ),
    (
        &["amazon.com", "amzn.to"],
        "minicode/websites/amazon.svg",
        include_bytes!("../assets/websites/amazon.svg"),
    ),
    (
        &["aws.amazon.com"],
        "minicode/websites/aws.svg",
        include_bytes!("../assets/websites/aws.svg"),
    ),
    (
        &["azure.microsoft.com", "azure.com"],
        "minicode/websites/azure.svg",
        include_bytes!("../assets/websites/azure.svg"),
    ),
    (
        &["github.com", "github.io", "gist.github.com"],
        "minicode/websites/github.svg",
        include_bytes!("../assets/forge/github.svg"),
    ),
    (
        &["gitlab.com"],
        "minicode/websites/gitlab.svg",
        include_bytes!("../assets/websites/gitlab.svg"),
    ),
    (
        &["bitbucket.org"],
        "minicode/websites/bitbucket.svg",
        include_bytes!("../assets/websites/bitbucket.svg"),
    ),
    (
        &["stackoverflow.com", "stackexchange.com"],
        "minicode/websites/stackoverflow.svg",
        include_bytes!("../assets/websites/stackoverflow.svg"),
    ),
    (
        &["npmjs.com"],
        "minicode/websites/npm.svg",
        include_bytes!("../assets/websites/npm.svg"),
    ),
    (
        &["pypi.org"],
        "minicode/websites/pypi.svg",
        include_bytes!("../assets/websites/pypi.svg"),
    ),
    (
        &["rust-lang.org", "crates.io", "docs.rs"],
        "minicode/websites/rust.svg",
        include_bytes!("../assets/websites/rust.svg"),
    ),
    (
        &["docker.com", "docker.io"],
        "minicode/websites/docker.svg",
        include_bytes!("../assets/websites/docker.svg"),
    ),
    (
        &["kubernetes.io"],
        "minicode/websites/kubernetes.svg",
        include_bytes!("../assets/websites/kubernetes.svg"),
    ),
    (
        &["cloudflare.com"],
        "minicode/websites/cloudflare.svg",
        include_bytes!("../assets/websites/cloudflare.svg"),
    ),
    (
        &["netlify.com"],
        "minicode/websites/netlify.svg",
        include_bytes!("../assets/websites/netlify.svg"),
    ),
    (
        &["supabase.com"],
        "minicode/websites/supabase.svg",
        include_bytes!("../assets/websites/supabase.svg"),
    ),
    (
        &["firebase.google.com"],
        "minicode/websites/firebase.svg",
        include_bytes!("../assets/websites/firebase.svg"),
    ),
    (
        &["mongodb.com"],
        "minicode/websites/mongodb.svg",
        include_bytes!("../assets/websites/mongodb.svg"),
    ),
    (
        &["postgresql.org"],
        "minicode/websites/postgresql.svg",
        include_bytes!("../assets/websites/postgresql.svg"),
    ),
    (
        &["redis.io"],
        "minicode/websites/redis.svg",
        include_bytes!("../assets/websites/redis.svg"),
    ),
    (
        &["digitalocean.com"],
        "minicode/websites/digitalocean.svg",
        include_bytes!("../assets/websites/digitalocean.svg"),
    ),
    (
        &["render.com"],
        "minicode/websites/render.svg",
        include_bytes!("../assets/websites/render.svg"),
    ),
    (
        &["railway.com", "railway.app"],
        "minicode/websites/railway.svg",
        include_bytes!("../assets/websites/railway.svg"),
    ),
    (
        &["fly.io"],
        "minicode/websites/fly.svg",
        include_bytes!("../assets/websites/fly.svg"),
    ),
    (
        &["sentry.io"],
        "minicode/websites/sentry.svg",
        include_bytes!("../assets/websites/sentry.svg"),
    ),
    (
        &["postman.com"],
        "minicode/websites/postman.svg",
        include_bytes!("../assets/websites/postman.svg"),
    ),
    (
        &["figma.com"],
        "minicode/websites/figma.svg",
        include_bytes!("../assets/websites/figma.svg"),
    ),
    (
        &["canva.com"],
        "minicode/websites/canva.svg",
        include_bytes!("../assets/websites/canva.svg"),
    ),
    (
        &["adobe.com"],
        "minicode/websites/adobe.svg",
        include_bytes!("../assets/websites/adobe.svg"),
    ),
    (
        &["notion.so", "notion.com"],
        "minicode/websites/notion.svg",
        include_bytes!("../assets/websites/notion.svg"),
    ),
    (
        &["linear.app"],
        "minicode/websites/linear.svg",
        include_bytes!("../assets/websites/linear.svg"),
    ),
    (
        &["trello.com"],
        "minicode/websites/trello.svg",
        include_bytes!("../assets/websites/trello.svg"),
    ),
    (
        &["asana.com"],
        "minicode/websites/asana.svg",
        include_bytes!("../assets/websites/asana.svg"),
    ),
    (
        &["atlassian.com", "atlassian.net"],
        "minicode/websites/atlassian.svg",
        include_bytes!("../assets/websites/atlassian.svg"),
    ),
    (
        &["jira.com"],
        "minicode/websites/jira.svg",
        include_bytes!("../assets/websites/jira.svg"),
    ),
    (
        &["confluence.com"],
        "minicode/websites/confluence.svg",
        include_bytes!("../assets/websites/confluence.svg"),
    ),
    (
        &["dropbox.com"],
        "minicode/websites/dropbox.svg",
        include_bytes!("../assets/websites/dropbox.svg"),
    ),
    (
        &["zoom.us", "zoom.com"],
        "minicode/websites/zoom.svg",
        include_bytes!("../assets/websites/zoom.svg"),
    ),
    (
        &["wikipedia.org", "wikimedia.org"],
        "minicode/websites/wikipedia.svg",
        include_bytes!("../assets/websites/wikipedia.svg"),
    ),
    (
        &["medium.com"],
        "minicode/websites/medium.svg",
        include_bytes!("../assets/websites/medium.svg"),
    ),
    (
        &["substack.com"],
        "minicode/websites/substack.svg",
        include_bytes!("../assets/websites/substack.svg"),
    ),
    (
        &["spotify.com", "spoti.fi"],
        "minicode/websites/spotify.svg",
        include_bytes!("../assets/websites/spotify.svg"),
    ),
    (
        &["soundcloud.com"],
        "minicode/websites/soundcloud.svg",
        include_bytes!("../assets/websites/soundcloud.svg"),
    ),
    (
        &["vimeo.com"],
        "minicode/websites/vimeo.svg",
        include_bytes!("../assets/websites/vimeo.svg"),
    ),
    (
        &["steampowered.com", "steamcommunity.com"],
        "minicode/websites/steam.svg",
        include_bytes!("../assets/websites/steam.svg"),
    ),
    (
        &["itch.io"],
        "minicode/websites/itchdotio.svg",
        include_bytes!("../assets/websites/itchdotio.svg"),
    ),
    (
        &["patreon.com"],
        "minicode/websites/patreon.svg",
        include_bytes!("../assets/websites/patreon.svg"),
    ),
    (
        &["ko-fi.com"],
        "minicode/websites/kofi.svg",
        include_bytes!("../assets/websites/kofi.svg"),
    ),
    (
        &["buymeacoffee.com"],
        "minicode/websites/buymeacoffee.svg",
        include_bytes!("../assets/websites/buymeacoffee.svg"),
    ),
    (
        &["gumroad.com"],
        "minicode/websites/gumroad.svg",
        include_bytes!("../assets/websites/gumroad.svg"),
    ),
    (
        &["producthunt.com"],
        "minicode/websites/producthunt.svg",
        include_bytes!("../assets/websites/producthunt.svg"),
    ),
    (
        &["news.ycombinator.com"],
        "minicode/websites/hackernews.svg",
        include_bytes!("../assets/websites/hackernews.svg"),
    ),
    (
        &["arxiv.org"],
        "minicode/websites/arxiv.svg",
        include_bytes!("../assets/websites/arxiv.svg"),
    ),
    (
        &["kaggle.com"],
        "minicode/websites/kaggle.svg",
        include_bytes!("../assets/websites/kaggle.svg"),
    ),
    (
        &["paperswithcode.com"],
        "minicode/websites/paperswithcode.svg",
        include_bytes!("../assets/websites/paperswithcode.svg"),
    ),
    (
        &["dev.to"],
        "minicode/websites/devdotto.svg",
        include_bytes!("../assets/websites/devdotto.svg"),
    ),
    (
        &["hashnode.com"],
        "minicode/websites/hashnode.svg",
        include_bytes!("../assets/websites/hashnode.svg"),
    ),
    (
        &["readthedocs.io"],
        "minicode/websites/readthedocs.svg",
        include_bytes!("../assets/websites/readthedocs.svg"),
    ),
    (
        &["coursera.org"],
        "minicode/websites/coursera.svg",
        include_bytes!("../assets/websites/coursera.svg"),
    ),
    (
        &["udemy.com"],
        "minicode/websites/udemy.svg",
        include_bytes!("../assets/websites/udemy.svg"),
    ),
    (
        &["edx.org"],
        "minicode/websites/edx.svg",
        include_bytes!("../assets/websites/edx.svg"),
    ),
    (
        &["duolingo.com"],
        "minicode/websites/duolingo.svg",
        include_bytes!("../assets/websites/duolingo.svg"),
    ),
    (
        &["stripe.com"],
        "minicode/websites/stripe.svg",
        include_bytes!("../assets/websites/stripe.svg"),
    ),
    (
        &["paypal.com", "paypal.me"],
        "minicode/websites/paypal.svg",
        include_bytes!("../assets/websites/paypal.svg"),
    ),
    (
        &["shopify.com", "myshopify.com"],
        "minicode/websites/shopify.svg",
        include_bytes!("../assets/websites/shopify.svg"),
    ),
    (
        &["etsy.com"],
        "minicode/websites/etsy.svg",
        include_bytes!("../assets/websites/etsy.svg"),
    ),
    (
        &["ebay.com"],
        "minicode/websites/ebay.svg",
        include_bytes!("../assets/websites/ebay.svg"),
    ),
    (
        &["walmart.com"],
        "minicode/websites/walmart.svg",
        include_bytes!("../assets/websites/walmart.svg"),
    ),
    (
        &["aliexpress.com"],
        "minicode/websites/aliexpress.svg",
        include_bytes!("../assets/websites/aliexpress.svg"),
    ),
    (
        &["booking.com"],
        "minicode/websites/bookingdotcom.svg",
        include_bytes!("../assets/websites/bookingdotcom.svg"),
    ),
    (
        &["airbnb.com"],
        "minicode/websites/airbnb.svg",
        include_bytes!("../assets/websites/airbnb.svg"),
    ),
    (
        &["uber.com"],
        "minicode/websites/uber.svg",
        include_bytes!("../assets/websites/uber.svg"),
    ),
    (
        &["lyft.com"],
        "minicode/websites/lyft.svg",
        include_bytes!("../assets/websites/lyft.svg"),
    ),
    (
        &["openstreetmap.org"],
        "minicode/websites/openstreetmap.svg",
        include_bytes!("../assets/websites/openstreetmap.svg"),
    ),
    (
        &["proton.me", "protonmail.com"],
        "minicode/websites/proton.svg",
        include_bytes!("../assets/websites/proton.svg"),
    ),
    (
        &["brave.com"],
        "minicode/websites/brave.svg",
        include_bytes!("../assets/websites/brave.svg"),
    ),
    (
        &["mozilla.org", "firefox.com"],
        "minicode/websites/firefox.svg",
        include_bytes!("../assets/websites/firefox.svg"),
    ),
    (
        &["opera.com"],
        "minicode/websites/opera.svg",
        include_bytes!("../assets/websites/opera.svg"),
    ),
    (
        &["vivaldi.com"],
        "minicode/websites/vivaldi.svg",
        include_bytes!("../assets/websites/vivaldi.svg"),
    ),
    (
        &["obsidian.md"],
        "minicode/websites/obsidian.svg",
        include_bytes!("../assets/websites/obsidian.svg"),
    ),
    (
        &["logseq.com"],
        "minicode/websites/logseq.svg",
        include_bytes!("../assets/websites/logseq.svg"),
    ),
    (
        &["bitwarden.com"],
        "minicode/websites/bitwarden.svg",
        include_bytes!("../assets/websites/bitwarden.svg"),
    ),
    (
        &["1password.com"],
        "minicode/websites/1password.svg",
        include_bytes!("../assets/websites/1password.svg"),
    ),
];

pub fn for_host(host: &str) -> Option<&'static str> {
    if !host
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'))
    {
        return None;
    }
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    WEBSITES
        .iter()
        .flat_map(|(domains, path, _)| {
            domains.iter().filter_map(|domain| {
                (host == *domain
                    || host
                        .strip_suffix(domain)
                        .is_some_and(|prefix| prefix.ends_with('.')))
                .then_some((domain.len(), *path))
            })
        })
        .max_by_key(|(length, _)| *length)
        .map(|(_, path)| path)
}

pub fn for_url(url: &str) -> Option<&'static str> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains('@') {
        return None;
    }
    for_host(authority.split(':').next()?)
}

pub fn load_asset(path: &str) -> Option<Cow<'static, [u8]>> {
    WEBSITES
        .iter()
        .find(|(_, candidate, _)| *candidate == path)
        .map(|(_, _, bytes)| Cow::Borrowed(*bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AssetSource;

    #[gpui::test]
    fn arxiv_keeps_four_visible_arms_at_chat_size(cx: &mut gpui::TestAppContext) {
        let renderer = cx.update(|cx| cx.svg_renderer());
        let bytes =
            load_asset(for_url("https://arxiv.org/abs/1234").expect("arXiv")).expect("mark");
        let image = renderer
            .render_single_frame(&bytes, 14. / 24.)
            .expect("SVG");
        let width = usize::from(image.size(0).width);
        let pixels = image.as_bytes(0).expect("ink");
        for y in [width / 4, width * 3 / 4] {
            let row = &pixels[4 * width * y..4 * width * (y + 1)];
            for arm in row.chunks_exact(2 * width) {
                assert!(
                    arm.as_chunks::<4>().0.iter().any(|pixel| pixel[3] >= 128),
                    "missing arm on row {y}"
                );
            }
        }
    }

    #[gpui::test]
    fn x_mark_ink_fits_within_the_globes_height(cx: &mut gpui::TestAppContext) {
        let renderer = cx.update(|cx| cx.svg_renderer());
        let ink_height = |path| {
            let bytes = crate::IconAssets
                .load(path)
                .expect("asset lookup")
                .expect("bundled mark");
            let image = renderer
                .render_single_frame(&bytes, 4.)
                .expect("valid SVG mark");
            let size = image.size(0);
            let width = usize::from(size.width);
            let height = usize::from(size.height);
            let bytes = image.as_bytes(0).expect("rasterized ink");
            let mut rows = bytes
                .chunks_exact(width * 4)
                .enumerate()
                .filter_map(|(row, bytes)| {
                    bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|pixel| pixel[3] >= 128)
                        .then_some(row)
                });
            let top = rows.next().expect("visible ink");
            let bottom = rows.next_back().unwrap_or(top);
            (bottom + 1 - top) as f32 / height as f32
        };
        let x = ink_height(for_host("x.com").expect("X mark"));
        let globe = ink_height(crate::icon::Glyph::Huge(crate::icon::HugeIcon::Globe).path());
        assert!(
            x <= globe,
            "X covers {x:.3} of its tile and globe covers {globe:.3}"
        );
    }

    #[test]
    fn subdomains_share_marks_without_matching_unrelated_hosts() {
        assert_eq!(
            for_url("HTTPS://platform.openai.com:443/docs"),
            Some("minicode/websites/openai.svg")
        );
        for url in [
            "https://openai.com@evil.invalid/",
            "file://openai.com/page",
            "https://openai.com.evil.invalid/",
        ] {
            assert_eq!(for_url(url), None);
        }
        for host in [
            "openai.com",
            "platform.openai.com",
            "docs.openai.com",
            "PLATFORM.OPENAI.COM.",
        ] {
            assert_eq!(for_host(host), Some("minicode/websites/openai.svg"));
        }
        assert_eq!(
            for_host("docs.anthropic.com"),
            Some("minicode/websites/anthropic.svg")
        );
        assert_eq!(
            for_host("gemini.google.com"),
            Some("minicode/websites/googlegemini.svg")
        );
        for host in [
            "notopenai.com",
            "evil.example\\.openai.com",
            "openai.com.example.org",
            "reddit.com.evil.invalid",
            "example.invalid",
        ] {
            assert_eq!(for_host(host), None);
        }
    }

    #[gpui::test]
    fn every_registered_domain_loads_its_bundled_svg(cx: &mut gpui::TestAppContext) {
        let renderer = cx.update(|cx| cx.svg_renderer());
        for (domains, path, _) in WEBSITES {
            let bytes = crate::IconAssets
                .load(path)
                .expect("asset lookup")
                .expect("bundled mark");
            assert!(
                std::str::from_utf8(&bytes)
                    .expect("SVG text")
                    .contains("<svg")
            );
            renderer
                .render_single_frame(&bytes, 1.)
                .unwrap_or_else(|error| panic!("{path}: {error}"));
            for domain in *domains {
                assert_eq!(for_host(domain), Some(*path), "{domain}");
            }
        }
    }
}
