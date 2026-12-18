use super::*;

#[test]
fn full_screen_stays_clear_unless_explicitly_enabled() {
    assert!(!parse("{}").show_in_full_screen);
    assert!(parse(r#"{"showInFullScreen":true}"#).show_in_full_screen);
}

fn key(raw: &str) -> RingKey {
    raw.parse().expect("ring key")
}

#[test]
fn saved_display_matches_the_system_uuid_even_if_lowercase() {
    let settings = parse(r#"{"display":"37d8832a-2d66-02ca-b9f7-8f30a301b230"}"#);
    assert_eq!(
        settings.display.as_deref(),
        Some("37D8832A-2D66-02CA-B9F7-8F30A301B230")
    );
}

#[test]
fn settings_rings_and_order_survive_a_restart() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = path(dir.path());
    let mut settings = Settings::default();
    settings.set_ring(
        &key("claude:acc-1"),
        Ring {
            visible: false,
            scope: Scope::Window("weekly:".into()),
        },
    );
    settings.set_ring(
        &key("codex:acc-2"),
        Ring {
            visible: true,
            scope: Scope::MostUsed,
        },
    );
    settings.order = vec![key("codex:acc-2"), key("claude:acc-1")];
    settings.side = Edge::Top;
    settings.display = Some("37D8832A-2D66-02CA-B9F7-8F30A301B230".into());
    save(&file, &settings).expect("save");
    assert_eq!(load(&file), settings);
}

#[test]
fn settings_clamp_out_of_range_values_and_drop_junk() {
    let text = r#"{
        "size": 3.0, "warningAt": -20, "criticalAt": 400, "layout": "nonsense",
        "side": "bottom", "order": ["claude:a", "hermes:b", "junk"],
        "rings": { "claude:a": { "visible": false, "scope": "window:" }, "hermes:x": { "visible": false }, "codex:b": 4 }
    }"#;
    let settings = parse(text);
    assert_eq!(settings.size, 1.1);
    assert_eq!(settings.warning_at, 0.);
    assert_eq!(settings.critical_at, 100.);
    assert_eq!(settings.layout, CardLayout::Spotlight);
    assert_eq!(settings.side, Edge::Right);
    assert_eq!(settings.order, vec![key("claude:a")]);
    assert_eq!(settings.rings.len(), 1);
    assert_eq!(
        settings.ring(&key("claude:a")),
        Ring {
            visible: false,
            scope: Scope::Primary
        }
    );
}

#[test]
fn settings_a_broken_file_reads_as_defaults_and_a_bad_field_keeps_the_rest() {
    assert_eq!(parse("{not json"), Settings::default());
    let settings = parse(r#"{ "warningAt": "high", "criticalAt": 90, "hideInactive": true }"#);
    assert_eq!(settings.warning_at, 50.);
    assert_eq!(settings.critical_at, 90.);
    assert!(settings.hide_inactive);
}

#[test]
fn settings_store_rings_sparsely_and_keep_new_accounts_after_ordered_ones() {
    let mut settings = Settings::default();
    settings.set_ring(&key("claude:a"), Ring::default());
    assert!(settings.rings.is_empty());
    settings.order = vec![key("codex:b")];
    let keys = [key("claude:a"), key("codex:b"), key("claude:c")];
    assert_eq!(
        settings.in_order(&keys),
        vec![key("codex:b"), key("claude:a"), key("claude:c")]
    );
}

#[test]
fn settings_reorder_keeps_hidden_rings_where_they_were() {
    let mut settings = Settings {
        order: vec![
            key("claude:a"),
            key("codex:hidden"),
            key("claude:b"),
            key("claude:c"),
        ],
        ..Settings::default()
    };
    settings.reorder(&[key("claude:c"), key("claude:a"), key("claude:b")]);
    assert_eq!(
        settings.order,
        vec![
            key("claude:c"),
            key("codex:hidden"),
            key("claude:a"),
            key("claude:b")
        ]
    );
    settings.reorder(&[key("claude:b"), key("claude:new")]);
    assert_eq!(settings.order.len(), 5);
    assert_eq!(settings.order[1], key("codex:hidden"));
    assert_eq!(settings.order[4], key("claude:new"));
}

#[test]
fn settings_thresholds_stay_a_point_apart_and_in_range_even_from_a_reversed_file() {
    let mut settings = Settings {
        warning_at: 90.,
        critical_at: 0.,
        ..Settings::default()
    };
    settings.set_warning(40.);
    assert_eq!(settings.warning_at, 0.);
    settings.set_critical(0.);
    assert_eq!(settings.critical_at, 1.);
    settings.set_critical(100.);
    settings.set_warning(100.);
    assert_eq!((settings.warning_at, settings.critical_at), (99., 100.));
    settings.set_critical(50.);
    assert_eq!(settings.critical_at, 100.);
}
