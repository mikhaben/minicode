//! Inline visuals (D418): a title and an ordered list of blocks from a fixed catalog, which a
//! session's agent shows with `minicode-cli visuals show` and which becomes a [`VisualBlock`] of
//! that session's transcript. The agent sends data, never code or markup, and names a part's
//! colour only from [`VisualColor`]: each client draws the catalog in its own look. Tables and
//! lists stay Markdown in the reply. These types are the catalog: the daemon checks an agent's
//! description against their JSON Schema, `minicode-cli help visuals` lists their fields from
//! it, and clients decode them. A visual is static: nothing in it asks the user anything.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The longest description, in bytes of compact JSON. Measured: a line chart at its
/// [`POINTS`] and [`SERIES`] limits with dated labels is 18,082 bytes, and an `svg` block at
/// [`SVG_BYTES`] about 33,000; this holds both, and a visual at it is 1/64 of a 4 MiB frame.
pub const SPEC_BYTES: usize = 65_536;
/// The most blocks in one visual, those inside rows included. Policy: the catalog
/// mock's longest conversation shows 4 in one reply; a visual sits between prose, not instead of
/// a page (an artifact).
pub const BLOCKS: usize = 20;
/// The most tiles a `stats` block holds: the mock's row fits 4 at 700 px; two rows of 4.
pub const TILES: usize = 8;
/// The most series a chart holds, and slices a donut holds: the catalog mock's chart palette
/// draws 6 distinct series (`visuals.js` `PAL`), and the 7 [`VisualColor`]s give each its own.
pub const SERIES: usize = 6;
/// The most labels a chart holds, each series one value per label: the mock's plot is 700 px
/// wide, and past 350 points two neighbours share a pixel.
pub const POINTS: usize = 350;
/// The most points of a stat tile's sparkline: the mock draws it 64 px wide, one point a pixel.
pub const SPARK_POINTS: usize = 64;
/// The most meters of a meters block. Policy: the catalog mock shows 3; 12 fill 360 px at its
/// 30 px a meter.
pub const METERS: usize = 12;
/// The longest title, label, name or short value, in characters: an artifact's title limit.
pub const LABEL_CHARS: usize = 200;
/// The longest text of a callout, in characters.
/// Policy: about a paragraph.
pub const TEXT_CHARS: usize = 2_000;
/// The longest `svg` block drawing, in bytes. Measured: the catalog mock's largest drawing, its
/// architecture diagram, is 4,106 bytes and its flowchart, sequence and state diagrams 3,793 to
/// 3,868; an agent's hand-made drawing repeats attributes the mock styles with classes, so this
/// leaves about eight times the largest.
pub const SVG_BYTES: usize = 32_768;

/// The colours an `svg` drawing names as `var(--<token>)`, which each client resolves from its
/// theme: the neutral text, muted text, hairline and surface, then every [`VisualColor`]. A
/// literal colour is drawn as written.
pub const COLOR_TOKENS: [&str; 11] = [
    "text", "muted", "hairline", "surface", "accent", "blue", "violet", "pink", "red", "amber",
    "green",
];

/// A visual as an agent describes it: the `--spec-file` of `minicode-cli visuals show`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VisualSpec {
    /// The blocks, top to bottom.
    #[schemars(length(min = 1, max = BLOCKS))]
    pub blocks: Vec<Component>,
}

/// One block of a visual, tagged by `kind`. A kind this build doesn't know decodes as
/// [`Component::Unknown`] with its fields kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Component {
    /// A row of number tiles: value, label, optional change and sparkline.
    Stats(StatsBlock),
    /// Labelled bars that fill toward a maximum, as usage against a limit.
    Meters(MetersBlock),
    /// A bar (single, grouped or stacked), horizontal bar, line, area or donut chart of named
    /// series.
    Chart(ChartBlock),
    /// A note, warning or error line.
    Callout(CalloutBlock),
    /// The agent's own static drawing, for a diagram the other blocks don't cover.
    Svg(SvgBlock),
    /// Two blocks side by side.
    Row(RowBlock),
    #[serde(untagged)]
    Unknown(UnknownComponent),
}

impl Component {
    /// The kind as the wire names it.
    pub fn kind(&self) -> &str {
        match self {
            Component::Stats(_) => "stats",
            Component::Meters(_) => "meters",
            Component::Chart(_) => "chart",
            Component::Callout(_) => "callout",
            Component::Svg(_) => "svg",
            Component::Row(_) => "row",
            Component::Unknown(unknown) => &unknown.kind,
        }
    }
}

/// The kinds [`Component`] knows, which an [`UnknownComponent`]'s kind never is.
pub const COMPONENT_KINDS: [&str; 6] = ["stats", "meters", "chart", "callout", "svg", "row"];

/// A block whose kind this build doesn't know, kept whole; a client shows it as unsupported.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct UnknownComponent {
    #[schemars(schema_with = "unknown_kind")]
    pub kind: String,
    #[serde(flatten)]
    pub fields: Map<String, Value>,
}

/// Any kind but a known one, so a malformed known block fails the schema instead of passing as
/// an unknown one.
fn unknown_kind(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "string",
        "not": { "enum": COMPONENT_KINDS },
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StatsBlock {
    /// The tiles, left to right; at least 1.
    #[schemars(length(max = TILES))]
    pub tiles: Vec<StatTile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StatTile {
    /// What the number is, as `Gate time`.
    #[schemars(length(min = 1, max = LABEL_CHARS))]
    pub label: String,
    /// The number as it should read, unit included, as `6m 12s`.
    #[schemars(length(min = 1, max = LABEL_CHARS))]
    pub value: String,
    /// The value's colour; absent, the client's text colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<VisualColor>,
    /// The change as it should read, as `-48s vs main`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = LABEL_CHARS))]
    pub delta: Option<String>,
    /// Which way the change went; with `upIsGood` it decides whether the change reads as good or
    /// bad, which no colour changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trend: Option<Trend>,
    /// Whether a rise is good news; true when absent. False for times, sizes and failures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up_is_good: Option<bool>,
    /// Earlier values, oldest first, at least 2.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = SPARK_POINTS))]
    pub spark: Vec<f64>,
    /// The sparkline's colour; absent, `accent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spark_color: Option<VisualColor>,
}

/// Which way a value changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Trend {
    Up,
    Down,
    Flat,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MetersBlock {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = LABEL_CHARS))]
    pub title: Option<String>,
    /// The meters, top to bottom; at least 1.
    #[schemars(length(max = METERS))]
    pub meters: Vec<Meter>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Meter {
    #[schemars(length(min = 1, max = LABEL_CHARS))]
    pub label: String,
    /// How full it is, from 0; past `max` it shows full and over.
    #[schemars(range(min = 0.0))]
    pub value: f64,
    /// Full, above 0.
    pub max: f64,
    /// The value as it should read, as `142K of 200K`; absent, the client writes the share.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = LABEL_CHARS))]
    pub text: Option<String>,
    /// A warning threshold to mark on the bar, from 0 to `max`; past it the bar takes the
    /// client's warning colour, whatever `color` says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<f64>,
    /// The fill's colour; absent, `accent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<VisualColor>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChartBlock {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = LABEL_CHARS))]
    pub title: Option<String>,
    #[serde(rename = "type")]
    pub chart: ChartType,
    /// For bar and horizontalBar with several series: stack them instead of grouping them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stacked: Option<bool>,
    /// The categories, or a donut's slices, in order: at least 1, and 2 for line and area.
    #[schemars(length(max = POINTS))]
    pub labels: Vec<String>,
    /// Each named series with one value per label: at least 1, and exactly 1 for a donut.
    #[schemars(length(max = SERIES))]
    pub series: Vec<Series>,
    /// What the values count, as `ms`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 16))]
    pub unit: Option<String>,
    /// One line across the plot at a value, as a budget; not on a donut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<ReferenceLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ChartType {
    Bar,
    HorizontalBar,
    Line,
    Area,
    Donut,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Series {
    #[schemars(length(min = 1, max = LABEL_CHARS))]
    pub name: String,
    /// One value per label of the chart, each 0 or more.
    #[schemars(length(max = POINTS))]
    pub values: Vec<f64>,
    /// The series' colour; absent, the client gives the series the colours in list order from
    /// `accent`. Not on a donut, whose slices take `sliceColors`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<VisualColor>,
    /// A donut's colour for each slice, one per label; absent, the colours in list order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = SERIES))]
    pub slice_colors: Vec<VisualColor>,
}

/// A colour a visual's part may pick: the user's current `accent` or one of the app's accent
/// presets (`packages/theme` `ACCENT_PRESETS`). Each client resolves it from its theme, tuned to
/// read on the feed's background; a status meaning a block sets itself (good, warning, error)
/// is never one of them and wins over a picked colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum VisualColor {
    Accent,
    Blue,
    Violet,
    Pink,
    Red,
    Amber,
    Green,
    #[serde(other)]
    Unknown,
}

/// The names of [`VisualColor`] in list order, the order clients assign them in.
pub const VISUAL_COLORS: [&str; 7] = ["accent", "blue", "violet", "pink", "red", "amber", "green"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReferenceLine {
    pub value: f64,
    #[schemars(length(min = 1, max = LABEL_CHARS))]
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CalloutBlock {
    pub tone: CalloutTone,
    #[schemars(length(min = 1, max = TEXT_CHARS))]
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum CalloutTone {
    Note,
    Warning,
    Error,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SvgBlock {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = LABEL_CHARS))]
    pub title: Option<String>,
    /// One static `<svg>` element, starting at `<svg` with no declaration or comment, whose
    /// `viewBox` is four numbers from 4 times as tall as wide to 16 times as wide as tall:
    /// shapes, text, gradients and markers, no script, event attribute, foreignObject,
    /// animation, style element or external reference. A `<use>` points at shapes, never at
    /// another `<use>`. A colour is a literal or exactly a theme token, as `var(--accent)`.
    pub svg: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RowBlock {
    /// Exactly 2, left then right: any block but a row.
    #[schemars(length(max = 2))]
    pub blocks: Vec<Component>,
}

/// A visual in a session's transcript, where its agent showed it (D418). `--id` revises it in
/// place: same id and place, `revision` one higher.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VisualBlock {
    pub id: String,
    pub title: String,
    /// 1 when shown, one higher with each revision.
    pub revision: u32,
    pub blocks: Vec<Component>,
}
