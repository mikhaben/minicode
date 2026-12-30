use minicode_protocol::accounts::AccountProvider;

#[test]
fn supported_subscription_models_map_to_their_own_managed_place_only() {
    use minicode_integrations::{antigravity, claude, codex, opencode, pi};
    let claude = claude::harness();
    let codex = codex::harness();
    let pi = pi::harness();
    let opencode = opencode::harness();
    let agy = antigravity::harness();
    assert_eq!(
        claude.rotation_place("claude:sonnet-5", AccountProvider::Claude),
        Some("default")
    );
    assert_eq!(
        codex.rotation_place("codex:gpt-6-luna", AccountProvider::Codex),
        Some("default")
    );
    assert_eq!(
        pi.rotation_place("pi:anthropic/claude-sonnet-5", AccountProvider::Claude),
        Some("@pi")
    );
    assert_eq!(
        pi.rotation_place("pi:openai-codex/gpt-6-luna", AccountProvider::Codex),
        Some("@pi")
    );
    assert_eq!(
        pi.rotation_place("pi:openai/gpt-6-luna", AccountProvider::Codex),
        None,
        "metered OpenAI is not Codex subscription provenance"
    );
    assert_eq!(
        opencode.rotation_place("opencode:opencode-go/kimi-k2.5", AccountProvider::Opencode),
        Some("default")
    );
    assert_eq!(
        opencode.rotation_place(
            "opencode:anthropic/claude-sonnet-5",
            AccountProvider::Opencode
        ),
        None
    );
    assert_eq!(
        agy.rotation_place("antigravity:gemini-3.5-flash", AccountProvider::Antigravity),
        Some("default")
    );
    assert_eq!(
        agy.rotation_place("antigravity:gemini-3.5-flash", AccountProvider::Claude),
        None
    );
    assert_eq!(
        claude.rotation_place("claude:sonnet-5", AccountProvider::Codex),
        None
    );
}
