use minicode_markdown::{
    CodeFence, DIAGRAM_FILE_NAME, DiagramLook, diagram_code_fence, is_mermaid, mermaid_svg,
};

fn quiet() -> DiagramLook {
    let named = |name: &str| name.to_owned();
    DiagramLook {
        font: named("sans-serif"),
        text: named("whitesmoke"),
        muted: named("silver"),
        surface: named("black"),
        outline: named("dimgray"),
        line: named("gray"),
        lifeline: named("darkslategray"),
        group: named("midnightblue"),
        group_line: named("slategray"),
        note: named("darkgoldenrod"),
        note_line: named("goldenrod"),
        activation: named("darkgray"),
        series: [
            "white",
            "steelblue",
            "mediumpurple",
            "hotpink",
            "tomato",
            "orange",
            "seagreen",
        ]
        .map(named),
    }
}

const CORPUS: [(&str, &str); 12] = [
    (
        "flowchart",
        "flowchart LR\n  A[Start] --> B{Ready?}\n  B -->|yes| C[Ship]\n  B -->|no| D[Fix]\n  D --> B",
    ),
    (
        "graph",
        "graph TD\n  client --> daemon\n  daemon --> harness",
    ),
    (
        "sequence",
        "sequenceDiagram\n  participant App\n  participant Daemon\n  App->>Daemon: hello\n  Daemon-->>App: welcome",
    ),
    (
        "class",
        "classDiagram\n  class Session {\n    +String id\n    +send()\n  }\n  Session <|-- Child",
    ),
    (
        "state",
        "stateDiagram-v2\n  [*] --> Idle\n  Idle --> Running: send\n  Running --> Idle: done",
    ),
    (
        "er",
        "erDiagram\n  PROJECT ||--o{ SESSION : holds\n  SESSION ||--o{ BLOCK : has",
    ),
    (
        "gantt",
        "gantt\n  title Port\n  dateFormat YYYY-MM-DD\n  section Phase 3\n  Artifacts :a1, 2026-11-06, 2d",
    ),
    (
        "pie",
        "pie title Languages\n  \"Rust\" : 60\n  \"TypeScript\" : 40",
    ),
    (
        "journey",
        "journey\n  title Send a prompt\n  section Compose\n    Type: 5: User\n    Send: 4: User",
    ),
    (
        "mindmap",
        "mindmap\n  root((Minicode))\n    Desktop\n    Phone",
    ),
    (
        "timeline",
        "timeline\n  title Releases\n  2026-10 : React desktop\n  2026-11 : Native desktop",
    ),
    (
        "gitGraph",
        "gitGraph\n  commit\n  branch lane\n  commit\n  checkout main\n  merge lane",
    ),
];

#[test]
fn every_diagram_kind_the_transcript_meets_renders_to_an_svg() {
    let failed: Vec<(&str, String)> = CORPUS
        .iter()
        .filter_map(|(kind, code)| match mermaid_svg(code, &quiet()) {
            Ok(svg) if svg.contains("<svg") => None,
            Ok(svg) => Some((*kind, format!("no svg: {}", &svg[..svg.len().min(80)]))),
            Err(error) => Some((*kind, error)),
        })
        .collect();
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
fn a_broken_diagram_is_an_error_for_the_code_fallback_not_an_empty_picture() {
    assert!(mermaid_svg("flowchart LR\n  A -->", &quiet()).is_err());
    assert!(mermaid_svg("not a diagram at all", &quiet()).is_err());
}

#[test]
fn only_a_mermaid_fence_is_a_diagram() {
    assert!(is_mermaid("mermaid"));
    assert!(is_mermaid("Mermaid"));
    assert!(!is_mermaid("mmd"));
    assert!(!is_mermaid(""));
}

#[test]
fn a_diagram_shown_as_code_takes_the_diagram_icon_without_line_numbers() {
    let fence = diagram_code_fence(CodeFence::parse(Some("mermaid"), ""));
    assert_eq!(fence.icon_file_name().as_deref(), Some(DIAGRAM_FILE_NAME));
    assert!(!fence.line_numbers);
    let rust = diagram_code_fence(CodeFence::parse(Some("rust"), ""));
    assert_eq!(rust, CodeFence::parse(Some("rust"), ""));
}

#[test]
fn the_quiet_look_replaces_every_stock_colour_the_flowchart_sequence_and_state_kinds_draw() {
    let stock = mermaid_rs_renderer::Theme::dark();
    let look = quiet();
    for kind in ["flowchart", "sequence", "state"] {
        let code = CORPUS
            .iter()
            .find(|(name, _)| *name == kind)
            .map(|(_, code)| *code)
            .unwrap_or_else(|| panic!("{kind} is in the corpus"));
        let svg = mermaid_svg(code, &look).unwrap_or_else(|error| panic!("{kind}: {error}"));
        assert!(
            svg.contains(&look.outline) || svg.contains(&look.line),
            "{kind}"
        );
        for colour in [
            &stock.primary_color,
            &stock.primary_border_color,
            &stock.line_color,
            &stock.sequence_actor_border,
            &stock.edge_label_background,
        ] {
            assert!(
                !svg.contains(colour.as_str()),
                "{kind} keeps the stock {colour}"
            );
        }
    }
}
