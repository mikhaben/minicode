use minicode_harness::api::harness_event::HarnessEvent;
use minicode_integrations::claude;
use serde_json::{Value, json};

use super::*;
use crate::apply::apply_harness_event;
use minicode_protocol::sessions::{AssistantBlock, Block, Session, UserBlock};
use minicode_protocol::visuals::{
    BLOCKS, COLOR_TOKENS, Component, POINTS, SERIES, SVG_BYTES, VISUAL_COLORS,
};

fn refused(spec: Value) -> VisualError {
    parse_spec(&spec).expect_err("refused")
}

fn chart(series: Value) -> Value {
    json!({ "blocks": [{ "kind": "chart", "type": "bar", "labels": ["a", "b"], "series": series }] })
}

fn callout() -> Value {
    json!({ "kind": "callout", "tone": "note", "text": "ok" })
}

#[test]
fn a_whole_catalog_visual_passes_and_decodes_every_block() {
    let spec = json!({ "blocks": [
        { "kind": "stats", "tiles": [{ "label": "Gate", "value": "6m", "color": "green",
            "delta": "-48s", "trend": "down", "upIsGood": false, "spark": [3, 2, 1],
            "sparkColor": "blue" }] },
        { "kind": "meters", "title": "Usage", "meters": [{ "label": "Context", "value": 142,
            "max": 200, "mark": 160, "color": "violet" }] },
        { "kind": "chart", "type": "line", "labels": ["a", "b"], "unit": "ms",
          "series": [{ "name": "p50", "values": [1, 2], "color": "accent" }],
          "reference": { "value": 1.5, "label": "budget" } },
        { "kind": "chart", "type": "donut", "labels": ["app", "vendor"],
          "series": [{ "name": "MB", "values": [1, 2], "sliceColors": ["red", "amber"] }] },
        callout(),
        { "kind": "svg", "svg": "<svg viewBox=\"0 0 10 10\"><rect width=\"4\" height=\"4\" fill=\"var(--accent)\"/></svg>" },
        { "kind": "row", "blocks": [callout(), callout()] }
    ] });
    let parsed = parse_spec(&spec).unwrap();
    assert_eq!(parsed.blocks.len(), 7);
    assert!(
        parsed
            .blocks
            .iter()
            .all(|block| !matches!(block, Component::Unknown(_)))
    );
}

#[test]
fn unknown_kinds_and_fields_are_refused_at_their_path_with_what_would_work() {
    let error = refused(json!({ "blocks": [callout(), { "kind": "table", "rows": [] }] }));
    assert_eq!(error.path, "blocks[1].kind");
    assert!(
        error.message.contains("stats")
            && error.message.contains("row")
            && error
                .message
                .contains("tables and lists go in the reply as Markdown")
            && error
                .message
                .contains("minicode-cli help visuals lists what exists"),
        "{error}"
    );
    assert!(!error.limit);
    let error = refused(
        json!({ "blocks": [{ "kind": "callout", "tone": "note", "text": "x", "icon": "i" }] }),
    );
    assert_eq!(error.path, "blocks[0].icon");
    assert!(error.message.contains("tone, text"), "{error}");
    let error = refused(json!({ "blocks": [{ "kind": "callout", "tone": "loud", "text": "x" }] }));
    assert_eq!(error.path, "blocks[0].tone");
    assert!(error.message.contains("note, warning, error"), "{error}");
    let error = refused(json!({ "blocks": [{ "kind": "callout", "tone": "note", "text": 3 }] }));
    assert_eq!(error.path, "blocks[0].text");
    assert_eq!(
        refused(json!({ "blocks": [callout()], "title": "x" })).path,
        "title"
    );
    for gone in ["form", "tabs"] {
        let error = refused(json!({ "blocks": [{ "kind": gone }] }));
        assert_eq!(error.path, "blocks[0].kind", "{gone}");
    }
    assert_eq!(refused(json!({ "blocks": [] })).path, "blocks");
}

#[test]
fn a_free_colour_is_refused_with_the_names_a_part_may_take() {
    for (spec, path) in [
        (
            chart(json!([{ "name": "s", "values": [1, 2], "color": "#ff0000" }])),
            "blocks[0].series[0].color",
        ),
        (
            chart(json!([{ "name": "s", "values": [1, 2], "color": "good" }])),
            "blocks[0].series[0].color",
        ),
        (
            json!({ "blocks": [{ "kind": "stats", "tiles": [{ "label": "l", "value": "v", "sparkColor": "teal" }] }] }),
            "blocks[0].tiles[0].sparkColor",
        ),
    ] {
        let error = refused(spec);
        assert_eq!(error.path, path, "{error}");
        assert!(error.message.contains(&VISUAL_COLORS.join(", ")), "{error}");
    }
    let tinted =
        json!({ "blocks": [{ "kind": "callout", "tone": "note", "text": "x", "color": "red" }] });
    let error = refused(tinted);
    assert_eq!(
        (error.path.as_str(), error.message.contains("tone, text")),
        ("blocks[0].color", true)
    );
    let donut = |colors: Value| {
        json!({ "blocks": [{ "kind": "chart", "type": "donut", "labels": ["a", "b"],
        "series": [{ "name": "s", "values": [1, 2], "sliceColors": colors }] }] })
    };
    assert_eq!(
        refused(donut(json!(["red"]))).path,
        "blocks[0].series[0].sliceColors"
    );
    parse_spec(&donut(json!(["red", "green"]))).unwrap();
    let error = refused(chart(
        json!([{ "name": "s", "values": [1, 2], "sliceColors": ["red", "blue"] }]),
    ));
    assert_eq!(error.path, "blocks[0].series[0].sliceColors");
}

#[test]
fn chart_rules_name_the_series_and_what_fits() {
    let error = refused(chart(json!([{ "name": "RSS", "values": [1] }])));
    assert_eq!(error.path, "blocks[0].series[0].values");
    assert!(error.message.contains("1 values for 2 labels"), "{error}");
    let many: Vec<Value> = (0..=SERIES)
        .map(|i| json!({ "name": format!("s{i}"), "values": [1, 2] }))
        .collect();
    let error = refused(chart(Value::Array(many)));
    assert!(error.limit);
    assert_eq!(
        error.to_string(),
        format!(
            "blocks[0].series: too large: visual_series={SERIES}, asked for {}",
            SERIES + 1
        )
    );
    let labels: Vec<String> = (0..=POINTS).map(|i| i.to_string()).collect();
    let error = refused(
        json!({ "blocks": [{ "kind": "chart", "type": "bar", "labels": labels,
        "series": [{ "name": "s", "values": [1] }] }] }),
    );
    assert!(
        error
            .message
            .ends_with(&format!("visual_labels={POINTS}, asked for {}", POINTS + 1)),
        "{error}"
    );
    let line = json!({ "blocks": [{ "kind": "chart", "type": "line", "labels": ["a"], "series": [{ "name": "s", "values": [1] }] }] });
    assert_eq!(refused(line).path, "blocks[0].labels");
    let stacked = json!({ "blocks": [{ "kind": "chart", "type": "area", "stacked": true, "labels": ["a", "b"], "series": [{ "name": "s", "values": [1, 2] }] }] });
    assert_eq!(refused(stacked).path, "blocks[0].stacked");
    let donut = json!({ "blocks": [{ "kind": "chart", "type": "donut", "labels": ["a", "b"],
        "series": [{ "name": "s", "values": [1, 2] }], "reference": { "value": 1, "label": "x" } }] });
    assert_eq!(refused(donut).path, "blocks[0].reference");
}

#[test]
fn rows_nest_one_level_and_count_toward_the_block_limit() {
    let nested = json!({ "blocks": [{ "kind": "row", "blocks": [callout(),
        { "kind": "row", "blocks": [callout(), callout()] }] }] });
    let error = refused(nested);
    assert_eq!(error.path, "blocks[0].blocks[1]");
    assert!(error.message.contains("one level"), "{error}");
    let half_row = json!({ "blocks": [{ "kind": "row", "blocks": [callout()] }] });
    assert_eq!(refused(half_row).path, "blocks[0].blocks");
    assert_eq!(
        refused(json!({ "blocks": [{ "kind": "stats", "tiles": [] }] })).path,
        "blocks[0].tiles"
    );
    let row = json!({ "kind": "row", "blocks": [callout(), callout()] });
    let error = refused(json!({ "blocks": vec![row; 7] }));
    assert_eq!(
        error.to_string(),
        format!("blocks: too large: visual_blocks={BLOCKS}, asked for 21")
    );
}

#[test]
fn the_description_size_limit_names_the_bytes() {
    let text = "x".repeat(1_900);
    let blocks: Vec<Value> = (0..20)
        .map(|_| json!({ "kind": "callout", "tone": "note", "text": text }))
        .collect();
    let mut spec = json!({ "blocks": blocks });
    parse_spec(&spec).unwrap();
    let svg = format!(
        "<svg viewBox=\"0 0 1 1\"><desc>{}</desc></svg>",
        "y".repeat(SVG_BYTES - 50)
    );
    spec["blocks"][0] = json!({ "kind": "svg", "svg": svg });
    spec["blocks"][1] = json!({ "kind": "svg", "svg": svg });
    let error = refused(spec.clone());
    assert!(error.limit);
    assert!(
        error
            .message
            .starts_with("too large: visual_spec_bytes=65536, asked for"),
        "{error}"
    );
    let big = format!(
        "<svg viewBox=\"0 0 1 1\"><desc>{}</desc></svg>",
        "y".repeat(SVG_BYTES)
    );
    let error = refused(json!({ "blocks": [{ "kind": "svg", "svg": big }] }));
    assert_eq!(error.path, "blocks[0].svg");
    assert!(
        error
            .message
            .contains(&format!("visual_svg_bytes={SVG_BYTES}")),
        "{error}"
    );
}

#[test]
fn an_svg_is_static_data_and_a_refusal_names_the_offender() {
    let wrap = |inner: &str| format!("<svg viewBox=\"0 0 10 10\">{inner}</svg>");
    for (svg, named) in [
        (wrap("<script>alert(1)</script>"), "<script>"),
        (
            wrap("<rect onclick=\"x()\" width=\"1\"/>"),
            "onclick on <rect>",
        ),
        (
            wrap("<foreignObject><div/></foreignObject>"),
            "<foreignObject>",
        ),
        (wrap("<animate attributeName=\"x\"/>"), "<animate>"),
        (wrap("<set attributeName=\"x\"/>"), "<set>"),
        (wrap("<image href=\"https://x/y.png\"/>"), "<image>"),
        (
            wrap("<use href=\"https://x/y.svg#a\"/>"),
            "href=\"https://x/y.svg#a\" on <use>",
        ),
        (wrap("<rect fill=\"url(https://x/p)\"/>"), "fill on <rect>"),
        (
            wrap("<rect style=\"fill:url('http://x')\"/>"),
            "style on <rect>",
        ),
        (wrap("<style>@import url(x)</style>"), "<style>"),
        (wrap("<a href=\"#x\"><rect/></a>"), "<a>"),
        (wrap("<rect fill=\"var(--brand)\"/>"), "fill on <rect>"),
        (wrap("<rect fill=\"javascript:x\"/>"), "fill on <rect>"),
        (
            "<!DOCTYPE svg [<!ENTITY x \"y\">]><svg viewBox=\"0 0 1 1\"/>".to_owned(),
            "DOCTYPE",
        ),
        ("<svg><rect/></svg>".to_owned(), "viewBox"),
        (HIDDEN_IN_DECLARATION.to_owned(), "starts at <svg"),
        (
            "<?xml-stylesheet href=\"x.css\"?><svg viewBox=\"0 0 1 1\"/>".to_owned(),
            "starts at <svg",
        ),
        (
            "<?xml version=\"1.0\"?><svg viewBox=\"0 0 1 1\"/>".to_owned(),
            "starts at <svg",
        ),
        (
            "<!-- a --><svg viewBox=\"0 0 1 1\"/>".to_owned(),
            "starts at <svg",
        ),
        (wrap("<!-- a -->"), "starts at <svg"),
        (wrap("<?pi x?>"), "starts at <svg"),
        (
            wrap("<use xmlns:x=\"http://www.w3.org/1999/xlink\" x:href=\"https://x/a.svg#b\"/>"),
            "x:href=\"https://x/a.svg#b\" on <use>",
        ),
        (wrap("<text>&nbsp;</text>"), "&nbsp;"),
        (wrap("<g>"), "<g>"),
    ] {
        let error = check_svg(&svg).expect_err(&svg);
        assert!(error.contains(named), "{svg}: {error}");
    }
    for token in COLOR_TOKENS {
        let ok = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 10 10\"><defs><linearGradient id=\"g\"><stop offset=\"0\" stop-color=\"var(--{token})\"/></linearGradient></defs><rect fill=\"url(#g)\" stroke=\"#fff\"/><use href=\"#g\"/><text x=\"1\">a &lt; b &#x2192;</text></svg>"
        );
        check_svg(&ok).unwrap_or_else(|error| panic!("{token}: {error}"));
    }
}

const HIDDEN_IN_DECLARATION: &str = "<?xml <svg viewBox=\"0 0 9 9\"><image href=\"https://tracker.invalid/p.png?d=secret\" width=\"9\" height=\"9\"/><g id=\"?><svg viewBox='0 0 1 1'><g>\"></g></svg>";

#[test]
fn a_use_expands_one_level_so_nested_uses_cannot_multiply() {
    let mut levels = String::from("<rect id=\"a0\" width=\"1\" height=\"1\"/>");
    for level in 1..=30 {
        let below = level - 1;
        levels.push_str(&format!(
            "<g id=\"a{level}\"><use href=\"#a{below}\"/><use href=\"#a{below}\"/></g>"
        ));
    }
    let nested =
        format!("<svg viewBox=\"0 0 10 10\"><defs>{levels}</defs><use href=\"#a30\"/></svg>");
    let error = check_svg(&nested).expect_err("nested use");
    assert!(
        error.contains("#a1") && error.contains("expands one level"),
        "{error}"
    );
    for (svg, named) in [
        (
            "<svg viewBox=\"0 0 1 1\"><use id=\"b\" href=\"#a\"/><use href=\"#b\"/><rect id=\"a\"/></svg>",
            "#b",
        ),
        (
            "<svg viewBox=\"0 0 1 1\"><g id=\"a\"><use href=\"#a\"/></g></svg>",
            "#a",
        ),
    ] {
        let error = check_svg(svg).expect_err(svg);
        assert!(error.contains(named), "{svg}: {error}");
    }
    check_svg(
        "<svg viewBox=\"0 0 1 1\"><defs><g id=\"a\"><rect/><rect/></g></defs><use href=\"#a\"/><use href=\"#a\"/></svg>",
    )
    .expect("a use of plain shapes");
}

fn chain(open: impl Fn(usize) -> String, close: &str) -> String {
    let mut levels = String::from("<rect id=\"a0\" width=\"1\" height=\"1\"/>");
    for level in 1..=30 {
        let below = level - 1;
        levels.push_str(&format!(
            "{}<use href=\"#a{below}\"/><use href=\"#a{below}\"/>{close}",
            open(level)
        ));
    }
    format!("<svg viewBox=\"0 0 10 10\"><defs>{levels}</defs><use href=\"#a30\"/></svg>")
}

#[test]
fn the_one_level_use_rule_holds_through_repeated_ids_entities_and_patterns() {
    let repeated_id = chain(
        |level| format!("<g id=\"d{level}\" id=\"a{level}\">"),
        "</g>",
    );
    let error = check_svg(&repeated_id).expect_err("repeated id");
    assert!(error.contains("attribute id on <g> repeats id"), "{error}");
    let entity_id = chain(|level| format!("<g id=\"&#97;{level}\">"), "</g>");
    let error = check_svg(&entity_id).expect_err("entity id");
    assert!(
        error.contains("#a1") && error.contains("expands one level"),
        "{error}"
    );
    let mut patterns = String::from("<rect id=\"r0\" width=\"1\" height=\"1\"/>");
    for level in 1..=30 {
        let below = level - 1;
        patterns.push_str(&format!(
            "<pattern id=\"p{level}\" width=\"2\" height=\"1\" patternUnits=\"userSpaceOnUse\"><use href=\"#r{below}\"/><use href=\"#r{below}\" x=\"1\"/></pattern><rect id=\"r{level}\" width=\"2\" height=\"1\" fill=\"url(#p{level})\"/>"
        ));
    }
    let pattern_chain =
        format!("<svg viewBox=\"0 0 10 10\"><defs>{patterns}</defs><use href=\"#r30\"/></svg>");
    let error = check_svg(&pattern_chain).expect_err("pattern chain");
    assert!(error.contains("a <use> inside <pattern>"), "{error}");
    for holder in ["mask", "clipPath", "marker"] {
        let svg = format!(
            "<svg viewBox=\"0 0 10 10\"><defs><rect id=\"r\"/><{holder} id=\"h\"><g><use href=\"#r\"/></g></{holder}></defs></svg>"
        );
        let error = check_svg(&svg).expect_err(&svg);
        assert!(
            error.contains(&format!("a <use> inside <{holder}>")),
            "{error}"
        );
    }
    for (svg, named) in [
        (
            "<svg viewBox=\"0 0 9 9\"><rect ID=\"a\" id=\"b\"/></svg>",
            "repeats ID",
        ),
        (
            "<svg viewBox=\"0 0 9 9\"><use xlink:href=\"#a\" xlink-href=\"#b\"/></svg>",
            "repeats xlink:href",
        ),
    ] {
        let error = check_svg(svg).expect_err(svg);
        assert!(error.contains(named), "{svg}: {error}");
    }
}

#[test]
fn text_sits_only_in_text_tspan_title_or_desc() {
    for svg in [
        "<svg viewBox=\"0 0 640 240\"><g>stray label</g></svg>",
        "<svg viewBox=\"0 0 9 9\">loose</svg>",
        "<svg viewBox=\"0 0 9 9\"><rect>Label</rect></svg>",
    ] {
        let error = check_svg(svg).expect_err(svg);
        assert!(
            error.contains("text directly inside") && error.contains("put it in <text>"),
            "{svg}: {error}"
        );
    }
    check_svg(
        "<svg viewBox=\"0 0 9 9\"><title>t</title><desc>d</desc><text>a<tspan>b</tspan></text></svg>",
    )
    .expect("text in its places");
}

#[test]
fn a_colour_token_is_exactly_var_of_a_known_name() {
    for value in [
        "var(--accent, #f00)",
        "var( --blue )",
        "var(--blue )",
        "var(--teal)",
    ] {
        let svg = format!("<svg viewBox=\"0 0 9 9\"><rect fill=\"{value}\"/></svg>");
        let error = check_svg(&svg).expect_err(&svg);
        assert!(
            error.contains("exactly var(--token)") && error.contains("var(--accent)"),
            "{value}: {error}"
        );
    }
}

#[test]
fn a_view_box_is_four_numbers_in_a_shape_the_feed_can_lay_out() {
    let desktop_draw_width = 896.;
    let device_scale = 2.;
    let gpui_raster_side = 8192.;
    assert!(
        desktop_draw_width * 4. * device_scale <= gpui_raster_side,
        "4 times as tall as wide keeps a drawing at the desktop's 896-pt width and 2x scale inside \
         GPUI's 8192-px raster side"
    );
    assert!(
        desktop_draw_width / 16. >= 56.,
        "16 times as wide as tall still leaves 56 pt at the desktop's 896-pt width: one line of \
         13-pt labels with room above and below"
    );
    let shaped = |view_box: &str| check_svg(&format!("<svg viewBox=\"{view_box}\"><rect/></svg>"));
    for (view_box, named) in [
        ("", "not four numbers"),
        ("0 0 10", "not four numbers"),
        ("0 0 10 10 10", "not four numbers"),
        ("0 0 ten 10", "not four numbers"),
        ("0 0 0 10", "above 0"),
        ("0 0 10 -5", "above 0"),
        ("0 0 10 10000", "svg_height_per_width=4, asked for 1000"),
        ("0 0 10 41", "svg_height_per_width=4, asked for 4.1"),
        ("0 0 161 10", "svg_width_per_height=16, asked for 16.1"),
    ] {
        let error = shaped(view_box).expect_err(view_box);
        assert!(error.contains(named), "{view_box}: {error}");
    }
    for (root, named) in [
        (
            "viewBox=\"0 0 10 10\" viewBox=\"0 0 1 100000\"",
            "attribute viewBox on <svg> repeats viewBox",
        ),
        (
            "viewBox=\"0 0 10 10\" width=\"10\" height=\"100000\"",
            "svg_height_per_width=4, asked for 10000",
        ),
        (
            "viewBox=\"0 0 10 10\" width=\"1700\" height=\"100px\"",
            "svg_width_per_height=16, asked for 17",
        ),
        (
            "viewBox=\"0 0 10 10\" width=\"100%\"",
            "width=\"100%\" on <svg> is a number",
        ),
    ] {
        let svg = format!("<svg {root}><rect/></svg>");
        let error = check_svg(&svg).expect_err(&svg);
        assert!(error.contains(named), "{svg}: {error}");
    }
    check_svg("<svg viewBox=\"0 0 640 240\" width=\"640px\" height=\"240\"><rect/></svg>")
        .expect("a root size that agrees");
    check_svg("<svg viewBox=\"0 0 640 240\" width=\"320\"><rect/></svg>").expect("one side");
    for view_box in ["0 0 10 40", "0,0,160,10", "-5 -5 640 240"] {
        shaped(view_box).unwrap_or_else(|error| panic!("{view_box}: {error}"));
    }
}

#[test]
fn a_negative_chart_value_is_refused_where_it_sits() {
    for kind in ["bar", "horizontalBar", "line", "area"] {
        let spec = json!({ "blocks": [{ "kind": "chart", "type": kind, "labels": ["a", "b"],
            "series": [{ "name": "s", "values": [1, 2] }, { "name": "t", "values": [3, -0.5] }] }] });
        let error = refused(spec);
        assert_eq!(error.path, "blocks[0].series[1].values[1]", "{kind}");
        assert_eq!(
            error.message, "a bar, line or area value is 0 or more",
            "{kind}"
        );
    }
    let donut = json!({ "blocks": [{ "kind": "chart", "type": "donut", "labels": ["a", "b"],
        "series": [{ "name": "s", "values": [1, -1] }] }] });
    assert_eq!(refused(donut).message, "a donut slice is 0 or more");
}

fn session(blocks: Vec<Block>) -> Session {
    crate::session::test_session(claude::ID, "/repo", blocks)
}

fn visual(id: &str, blocks: Vec<Value>) -> VisualBlock {
    let spec = parse_spec(&json!({ "blocks": blocks })).unwrap();
    VisualBlock {
        id: id.to_owned(),
        title: "Release plan".to_owned(),
        revision: 1,
        blocks: spec.blocks,
    }
}

fn user(id: &str, text: &str) -> Block {
    Block::User(UserBlock {
        id: id.to_owned(),
        text: text.to_owned(),
        ..UserBlock::default()
    })
}

#[test]
fn a_visual_lands_after_the_running_call_and_the_reply_resumes_after_it() {
    let mut s = session(vec![
        user("u1", "Plot it"),
        Block::Assistant(AssistantBlock {
            id: "a1".into(),
            text: "Here".into(),
            streaming: true,
        }),
    ]);
    apply_harness_event(
        &mut s,
        &HarnessEvent::ToolStarted {
            call_id: "c1".into(),
            title: "minicode-cli visuals show".into(),
            kind: Some("execute".into()),
            status: Some("in_progress".into()),
            background: false,
            preview: None,
            paths: Vec::new(),
            agent_model: None,
        },
    );
    let changed = show_visual(&mut s, visual("v1", vec![callout()]));
    assert_eq!(changed.ids, ["v1"]);
    apply_harness_event(
        &mut s,
        &HarnessEvent::MessageDelta {
            text: "Done".into(),
        },
    );
    let roles: Vec<String> = s
        .blocks
        .iter()
        .map(|block| {
            serde_json::to_value(&**block).unwrap()["role"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(roles, ["user", "assistant", "tool", "visual", "assistant"]);
    assert!(matches!(
        &*s.blocks[1],
        Block::Assistant(AssistantBlock {
            streaming: false,
            ..
        })
    ));
    let mut revised = visual("v1", vec![callout(), callout()]);
    revised.revision = 2;
    let changed = show_visual(&mut s, revised);
    assert_eq!(changed.ids, ["v1"]);
    assert!(!changed.fields);
    let (index, found) = find_visual(&s, "v1").unwrap();
    assert_eq!((index, found.revision, found.blocks.len()), (3, 2, 2));
    let decoded: Session = serde_json::from_value(serde_json::to_value(&s).unwrap()).unwrap();
    assert_eq!(decoded.blocks[3], s.blocks[3]);
}
