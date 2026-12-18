use std::collections::HashMap;

pub const GRAPH_ROW_PX: f32 = 28.;
pub const LANE_PITCH: f32 = 14.;
pub const LANE_LINE_WIDTH: f32 = 1.5;
pub const NODE_RADIUS: f32 = 3.5;
pub const HALO_RADIUS: f32 = 6.5;
pub const RING_RADIUS: f32 = 6.;
pub const RING_STROKE: f32 = 2.5;
const LANE_COLORS: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaneColor {
    Lane(usize),
    Current,
    Upstream,
}

const FALLBACK: LaneColor = LaneColor::Current;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitRef {
    pub name: String,
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphCommit {
    pub sha: String,
    pub parents: Vec<String>,
    pub head: bool,
    pub refs: Vec<CommitRef>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphRef {
    pub name: String,
    pub kind: String,
    pub color: Option<LaneColor>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Swimlane {
    pub id: String,
    pub color: LaneColor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Head,
    Node,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryItem {
    pub sha: String,
    pub parent_ids: Vec<String>,
    pub kind: NodeKind,
    pub input: Vec<Swimlane>,
    pub output: Vec<Swimlane>,
    pub refs: Vec<GraphRef>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GraphPath {
    pub d: String,
    pub color: LaneColor,
    pub stroke_width: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NodeStyle {
    Ring { stroke_width: f32 },
    Haloed { halo: f32 },
    Plain,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GraphNode {
    pub cx: f32,
    pub cy: f32,
    pub r: f32,
    pub style: NodeStyle,
    pub color: LaneColor,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HistoryItemGraph {
    pub width: f32,
    pub height: f32,
    pub paths: Vec<GraphPath>,
    pub node: GraphNode,
}

fn ref_id(item: &CommitRef) -> String {
    format!("{}:{}", item.kind, item.name)
}

fn current_ref_ids(commits: &[GraphCommit]) -> (Option<String>, Option<String>) {
    let head = commits.iter().find(|commit| commit.head);
    let local = head.and_then(|head| head.refs.iter().find(|item| item.kind == "local"));
    let remote = local.and_then(|local| {
        head?
            .refs
            .iter()
            .find(|item| item.kind == "remote" && remote_of(&item.name, &local.name))
    });
    (local.map(ref_id), remote.map(ref_id))
}

pub fn remote_of(remote: &str, local: &str) -> bool {
    remote
        .split_once('/')
        .is_some_and(|(remote_name, branch)| !remote_name.is_empty() && branch == local)
}

fn build_color_map(commits: &[GraphCommit]) -> HashMap<String, Option<LaneColor>> {
    let mut map = HashMap::new();
    let (local, remote) = current_ref_ids(commits);
    if let Some(local) = local {
        map.insert(local, Some(LaneColor::Current));
        if let Some(remote) = remote {
            map.insert(remote, Some(LaneColor::Upstream));
        }
    }
    for commit in commits {
        for item in &commit.refs {
            map.entry(ref_id(item)).or_insert(None);
        }
    }
    map
}

fn label_color(refs: &[CommitRef], map: &HashMap<String, Option<LaneColor>>) -> Option<LaneColor> {
    refs.iter()
        .find_map(|item| map.get(&ref_id(item)).copied().flatten())
}

fn lane_color(output: &[Swimlane], input: &[Swimlane], index: usize) -> LaneColor {
    output
        .get(index)
        .or_else(|| input.get(index))
        .map_or(FALLBACK, |lane| lane.color)
}

pub fn layout_git_graph(commits: &[GraphCommit]) -> Vec<HistoryItem> {
    let colors = build_color_map(commits);
    let (current_local, current_remote) = current_ref_ids(commits);
    let mut by_sha: HashMap<&str, &GraphCommit> = HashMap::with_capacity(commits.len());
    for commit in commits {
        by_sha.entry(commit.sha.as_str()).or_insert(commit);
    }
    let mut next_lane: Option<usize> = None;
    let mut items: Vec<HistoryItem> = Vec::with_capacity(commits.len());
    for commit in commits {
        let input = items
            .last()
            .map(|item| item.output.clone())
            .unwrap_or_default();
        let mut output = Vec::new();
        let parent_ids: Vec<String> = commit
            .parents
            .iter()
            .filter(|parent| !parent.is_empty())
            .cloned()
            .collect();
        let mut first_parent_added = false;
        if !parent_ids.is_empty() {
            for node in &input {
                if node.id == commit.sha {
                    if !first_parent_added {
                        output.push(Swimlane {
                            id: parent_ids[0].clone(),
                            color: label_color(&commit.refs, &colors).unwrap_or(node.color),
                        });
                        first_parent_added = true;
                    }
                    continue;
                }
                output.push(node.clone());
            }
        }
        for (index, parent) in parent_ids
            .iter()
            .enumerate()
            .skip(usize::from(first_parent_added))
        {
            let color = if index == 0 {
                label_color(&commit.refs, &colors)
            } else {
                by_sha
                    .get(parent.as_str())
                    .and_then(|item| label_color(&item.refs, &colors))
            };
            let color = color.unwrap_or_else(|| {
                let lane = next_lane.map_or(0, |lane| (lane + 1) % LANE_COLORS);
                next_lane = Some(lane);
                LaneColor::Lane(lane)
            });
            output.push(Swimlane {
                id: parent.clone(),
                color,
            });
        }
        let circle_index = input
            .iter()
            .position(|node| node.id == commit.sha)
            .unwrap_or(input.len());
        let mut refs: Vec<GraphRef> = commit
            .refs
            .iter()
            .map(|item| GraphRef {
                name: item.name.clone(),
                kind: item.kind.clone(),
                color: match colors.get(&ref_id(item)) {
                    Some(Some(color)) => Some(*color),
                    Some(None) => Some(lane_color(&output, &input, circle_index)),
                    None => None,
                },
            })
            .collect();
        let order = |item: &GraphRef| {
            let id = format!("{}:{}", item.kind, item.name);
            if current_local.as_ref() == Some(&id) {
                1
            } else if current_remote.as_ref() == Some(&id) {
                2
            } else if item.color.is_some() {
                4
            } else {
                99
            }
        };
        refs.sort_by_key(order);
        items.push(HistoryItem {
            sha: commit.sha.clone(),
            parent_ids,
            kind: if commit.head {
                NodeKind::Head
            } else {
                NodeKind::Node
            },
            input,
            output,
            refs,
        });
    }
    items
}

fn lane_x(index: usize) -> f32 {
    LANE_PITCH * (index as f32 + 1.)
}

fn s_curve(from: (f32, f32), to: (f32, f32)) -> String {
    let (x0, y0) = from;
    let (x1, y1) = to;
    let middle = (y0 + y1) / 2.;
    format!("M {x0} {y0} C {x0} {middle} {x1} {middle} {x1} {y1}")
}

pub fn history_item_graph(item: &HistoryItem) -> HistoryItemGraph {
    const ROW: f32 = GRAPH_ROW_PX;
    let middle = ROW / 2.;
    let (input, output) = (&item.input, &item.output);
    let input_index = input.iter().position(|node| node.id == item.sha);
    let circle = input_index.unwrap_or(input.len());
    let node_x = lane_x(circle);
    let own_lane = output.get(circle).or_else(|| input.get(circle));
    let node_color = own_lane.map_or(FALLBACK, |lane| lane.color);
    let mut paths = Vec::new();
    let mut push = |d: String, color: LaneColor| {
        paths.push(GraphPath {
            d,
            color,
            stroke_width: LANE_LINE_WIDTH,
        })
    };
    let mut out = 0;
    for (index, lane) in input.iter().enumerate() {
        let x = lane_x(index);
        if lane.id == item.sha {
            if index == circle {
                out += 1;
            } else {
                push(s_curve((x, 0.), (node_x, middle)), lane.color);
            }
        } else if out < output.len() && lane.id == output[out].id {
            if index == out {
                push(format!("M {x} 0 V {ROW}"), lane.color);
            } else {
                push(s_curve((x, 0.), (lane_x(out), ROW)), lane.color);
            }
            out += 1;
        }
    }
    for parent in item.parent_ids.iter().skip(1) {
        let Some(at) = output.iter().rposition(|lane| lane.id == *parent) else {
            continue;
        };
        push(
            s_curve((node_x, middle), (lane_x(at), ROW)),
            output[at].color,
        );
    }
    let above = input_index.map(|at| input[at].color);
    let below = (!item.parent_ids.is_empty()).then_some(node_color);
    match (above, below) {
        (Some(above), Some(below)) if above == below => {
            push(format!("M {node_x} 0 V {ROW}"), above);
        }
        (above, below) => {
            if let Some(above) = above {
                push(format!("M {node_x} 0 V {middle}"), above);
            }
            if let Some(below) = below {
                push(format!("M {node_x} {middle} V {ROW}"), below);
            }
        }
    }
    let branch_lane =
        own_lane.is_some_and(|lane| matches!(lane.color, LaneColor::Current | LaneColor::Upstream));
    let (r, style) = match item.kind {
        NodeKind::Head => (
            RING_RADIUS,
            NodeStyle::Ring {
                stroke_width: RING_STROKE,
            },
        ),
        NodeKind::Node if branch_lane => (NODE_RADIUS, NodeStyle::Haloed { halo: HALO_RADIUS }),
        NodeKind::Node => (NODE_RADIUS, NodeStyle::Plain),
    };
    let lanes = input.len().max(output.len()).max(circle + 1);
    HistoryItemGraph {
        width: lane_x(lanes),
        height: ROW,
        paths,
        node: GraphNode {
            cx: node_x,
            cy: middle,
            r,
            style,
            color: node_color,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(sha: &str, parents: &[&str], head: bool, refs: &[(&str, &str)]) -> GraphCommit {
        GraphCommit {
            sha: sha.into(),
            parents: parents.iter().map(|parent| (*parent).into()).collect(),
            head,
            refs: refs
                .iter()
                .map(|(name, kind)| CommitRef {
                    name: (*name).into(),
                    kind: (*kind).into(),
                })
                .collect(),
        }
    }

    fn graphs(commits: &[GraphCommit]) -> Vec<HistoryItemGraph> {
        layout_git_graph(commits)
            .iter()
            .map(history_item_graph)
            .collect()
    }

    fn cubic(d: &str) -> Option<[f32; 8]> {
        if !d.contains(" C ") {
            return None;
        }
        let numbers: Vec<f32> = d
            .split_whitespace()
            .filter(|token| !matches!(*token, "M" | "C"))
            .map(|token| token.parse().expect("a path number"))
            .collect();
        Some(numbers.try_into().expect("one move and one cubic"))
    }

    fn merge_history() -> Vec<GraphCommit> {
        vec![
            commit("m", &["a", "b"], true, &[("main", "local")]),
            commit("b", &["a"], false, &[("side", "local")]),
            commit("a", &[], false, &[]),
        ]
    }

    #[test]
    fn a_straight_history_draws_one_unbroken_lane_through_each_middle_node() {
        let rows = graphs(&[
            commit("c3", &["c2"], true, &[("main", "local")]),
            commit("c2", &["c1"], false, &[]),
            commit("c1", &[], false, &[]),
        ]);
        let lane = lane_x(0);
        assert_eq!(
            rows[1].paths,
            [GraphPath {
                d: format!("M {lane} 0 V {GRAPH_ROW_PX}"),
                color: LaneColor::Current,
                stroke_width: LANE_LINE_WIDTH,
            }]
        );
        assert_eq!(rows[1].height, GRAPH_ROW_PX);
        assert_eq!(
            (rows[1].node.cx, rows[1].node.cy),
            (lane, GRAPH_ROW_PX / 2.)
        );
    }

    #[test]
    fn a_merge_reaches_its_second_parent_with_a_vertical_tangent_curve() {
        let rows = graphs(&merge_history());
        let middle = GRAPH_ROW_PX / 2.;
        let merge = rows[0]
            .paths
            .iter()
            .find_map(|path| cubic(&path.d))
            .expect("the merge row curves to its second parent");
        assert_eq!(
            merge,
            [
                lane_x(0),
                middle,
                lane_x(0),
                (middle + GRAPH_ROW_PX) / 2.,
                lane_x(1),
                (middle + GRAPH_ROW_PX) / 2.,
                lane_x(1),
                GRAPH_ROW_PX,
            ]
        );
        for (index, row) in rows.iter().enumerate() {
            for path in &row.paths {
                assert!(
                    !path.d.contains(" A ") && !path.d.contains(" H "),
                    "{path:?}"
                );
                if let Some([x0, _, x1, _, x2, _, x3, _]) = cubic(&path.d) {
                    assert!(x0 == x1 && x2 == x3, "row {index}: {}", path.d);
                }
            }
        }
        assert!(
            rows[2]
                .paths
                .iter()
                .any(|path| path.d == s_curve((lane_x(1), 0.), (lane_x(0), middle))),
            "the branch point takes the side lane back into its node: {:?}",
            rows[2].paths
        );
    }

    #[test]
    fn head_is_a_ring_and_a_side_lane_commit_is_a_plain_dot() {
        let rows = graphs(&merge_history());
        assert_eq!(
            (rows[0].node.r, rows[0].node.style),
            (
                RING_RADIUS,
                NodeStyle::Ring {
                    stroke_width: RING_STROKE
                }
            )
        );
        assert_eq!(rows[1].node.cx, lane_x(1));
        assert_eq!(
            (rows[1].node.r, rows[1].node.style),
            (NODE_RADIUS, NodeStyle::Plain)
        );
        assert_eq!(rows[2].node.style, NodeStyle::Haloed { halo: HALO_RADIUS });
    }

    #[test]
    fn commits_below_a_branch_one_ahead_of_its_upstream_keep_the_halo() {
        let rows = graphs(&[
            commit("c3", &["c2"], true, &[("main", "local")]),
            commit("c2", &["c1"], false, &[("origin/main", "remote")]),
            commit("c1", &[], false, &[]),
        ]);
        for row in &rows[1..] {
            assert_eq!(row.node.style, NodeStyle::Haloed { halo: HALO_RADIUS });
        }
    }

    #[test]
    fn a_detached_head_rings_head_and_haloes_nothing() {
        let rows = graphs(&[
            commit("c3", &["c2"], true, &[]),
            commit("c2", &["c1"], false, &[]),
            commit("c1", &[], false, &[]),
        ]);
        assert!(matches!(rows[0].node.style, NodeStyle::Ring { .. }));
        assert!(
            rows[1..]
                .iter()
                .all(|row| row.node.style == NodeStyle::Plain),
            "{:?}",
            rows[1..]
                .iter()
                .map(|row| row.node.style)
                .collect::<Vec<_>>()
        );
    }

    const MEASURED_COMMITS: usize = 5_000;
    const MEASURED_RUNS: usize = 9;

    fn merge_heavy_history() -> Vec<GraphCommit> {
        let merges = MEASURED_COMMITS / 2;
        let main = |index: usize| format!("m{index}");
        (0..merges)
            .flat_map(|index| {
                let below = if index + 1 == merges {
                    Vec::new()
                } else {
                    vec![main(index + 1)]
                };
                let side = format!("s{index}");
                let mut parents: Vec<&str> = below.iter().map(String::as_str).collect();
                parents.push(side.as_str());
                let refs: &[(&str, &str)] = if index == 0 {
                    &[("main", "local"), ("origin/main", "remote")]
                } else {
                    &[]
                };
                let merge = commit(&main(index), &parents, index == 0, refs);
                let below: Vec<&str> = below.iter().map(String::as_str).collect();
                [merge, commit(&side, &below, false, &[])]
            })
            .collect()
    }

    #[test]
    #[ignore = "measures one lane layout of 5,000 merge-heavy commits; run with --release"]
    fn measure_the_layout_of_five_thousand_merge_heavy_commits() {
        let commits = merge_heavy_history();
        assert_eq!(commits.len(), MEASURED_COMMITS);
        let mut layouts = Vec::new();
        let mut drawings = Vec::new();
        for _ in 0..MEASURED_RUNS {
            let started = std::time::Instant::now();
            let items = layout_git_graph(&commits);
            layouts.push(started.elapsed());
            let started = std::time::Instant::now();
            let drawn: Vec<HistoryItemGraph> = items.iter().map(history_item_graph).collect();
            drawings.push(started.elapsed());
            assert_eq!(drawn.len(), MEASURED_COMMITS);
        }
        layouts.sort();
        drawings.sort();
        eprintln!(
            "{MEASURED_COMMITS} merge-heavy commits, median of {MEASURED_RUNS}: layout_git_graph {:?}, history_item_graph for every row {:?}",
            layouts[MEASURED_RUNS / 2],
            drawings[MEASURED_RUNS / 2]
        );
    }
}
