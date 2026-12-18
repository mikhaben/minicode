use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{Bounds, ListState, Pixels, Scene};
use serde_json::{Value, json};

#[derive(Clone)]
struct RowFrame {
    index: usize,
    top: f32,
    height: f32,
    fully_visible: bool,
    glyphs: Vec<[f32; 8]>,
    excluded_overlay_glyphs: usize,
}

#[derive(Default)]
struct State {
    step: usize,
    idle: bool,
    changed_image: Option<usize>,
    previous: Vec<RowFrame>,
    previous_code: Vec<(RowFrame, Option<f32>)>,
    frames: Vec<Value>,
    failures: Vec<String>,
    inspection: Duration,
    first_update_draw: bool,
    appearance_changed: bool,
}

pub struct Audit(Rc<RefCell<State>>);

impl Audit {
    pub fn start(list: &ListState, focus: usize, anchored: bool, fence: bool) -> Self {
        let state = Rc::new(RefCell::new(State::default()));
        let observed = state.clone();
        let list = list.clone();
        let anchor = list.logical_scroll_top();
        let anchor_y = list.measured_item_bounds(anchor.item_ix).map(|b| b.top());
        gpui::frame_stats::observe_draws(move |scene, elapsed, scale, counters, regions| {
            let inspection_started = Instant::now();
            let mut state = observed.borrow_mut();
            let at = list.logical_scroll_top();
            let viewport = list.viewport_bounds();
            let mut rows = Vec::new();
            for index in at.item_ix.saturating_sub(2)..list.item_count() {
                let Some(bounds) = list.measured_item_bounds(index) else {
                    continue;
                };
                if bounds.top() >= viewport.bottom() {
                    break;
                }
                rows.push(snapshot(index, bounds, viewport, scene, scale));
            }
            let code_rows: Vec<_> = regions
                .iter()
                .filter(|(name, _)| *name == "markdown-code")
                .enumerate()
                .map(|(index, (_, bounds))| {
                    let focused_from = regions
                        .iter()
                        .find(|(name, active)| {
                            *name == "markdown-code-focus"
                                && active.left() == bounds.left()
                                && active.bottom() == bounds.bottom()
                                && active.intersects(bounds)
                        })
                        .map(|(_, active)| f32::from(active.top() - bounds.top()));
                    (
                        snapshot(index, *bounds, viewport, scene, scale),
                        focused_from,
                    )
                })
                .collect();
            let stable = |index| {
                (!state.appearance_changed || state.idle)
                    && index < focus.saturating_sub(1)
                    && state.changed_image != Some(index)
            };
            let image_reflow = state
                .changed_image
                .filter(|index| *index >= at.item_ix)
                .and_then(|index| {
                    let old = state.previous.iter().find(|row| row.index == index)?;
                    let new = rows.iter().find(|row| row.index == index)?;
                    Some((index, new.height - old.height))
                });
            let mut failures = compare(
                &state.previous,
                &rows,
                |index| {
                    state.idle
                        || (!state.first_update_draw && !state.appearance_changed)
                        || stable(index)
                },
                stable,
                anchored,
                image_reflow,
            );
            if rows.iter().all(|row| row.glyphs.is_empty()) {
                failures.push("no painted row text was observed in the feed viewport".into());
            }
            let drift = list
                .measured_item_bounds(anchor.item_ix)
                .zip(anchor_y)
                .map(|(bounds, y)| f32::from(bounds.top() - y));
            if anchored
                && (at.item_ix != anchor.item_ix
                    || (f32::from(at.offset_in_item - anchor.offset_in_item)).abs() > 0.01
                    || drift.is_none_or(|value| value.abs() > 0.01))
            {
                failures.push(format!(
                    "anchor moved: {}+{} -> {}+{}, y drift {drift:?}",
                    anchor.item_ix,
                    f32::from(anchor.offset_in_item),
                    at.item_ix,
                    f32::from(at.offset_in_item)
                ));
            }
            let counts: BTreeMap<_, _> = counters.iter().copied().collect();
            let code = counts.get("code bytes submitted").copied().unwrap_or(0);
            let covered = counts
                .get("code bytes covered by runs")
                .copied()
                .unwrap_or(0);
            let colors = counts
                .get("colored code runs submitted")
                .copied()
                .unwrap_or(0);
            let painted_colors: BTreeSet<_> = code_rows
                .iter()
                .flat_map(|(row, _)| &row.glyphs)
                .map(|glyph| {
                    [
                        glyph[4].to_bits(),
                        glyph[5].to_bits(),
                        glyph[6].to_bits(),
                        glyph[7].to_bits(),
                    ]
                })
                .collect();
            if code != covered {
                failures.push(format!("partially prepared code: {covered}/{code} bytes"));
            }
            if fence && code > 0 && colors == 0 {
                failures.push("Rust fence submitted without syntax colors".into());
            }
            if fence
                && !anchored
                && !state.idle
                && state.first_update_draw
                && state.step % 20 == 9
                && (code == 0 || code_rows.is_empty() || painted_colors.len() < 2)
            {
                failures.push("first closed-fence draw did not paint syntax-colored code".into());
            }
            if fence && !state.idle {
                for (old, old_focus) in state
                    .previous_code
                    .iter()
                    .filter(|(row, _)| row.fully_visible)
                {
                    if let Some((new, new_focus)) = code_rows
                        .iter()
                        .find(|(row, _)| row.index == old.index && row.fully_visible)
                        .filter(|(row, _)| (row.top - old.top).abs() <= 0.01)
                    {
                        let last_line = old.glyphs.iter().map(|glyph| glyph[1]).fold(0., f32::max);
                        let prefix_end = old_focus
                            .iter()
                            .chain(new_focus.iter())
                            .copied()
                            .fold(last_line, f32::min);
                        let prefix = |row: &RowFrame| {
                            row.glyphs
                                .iter()
                                .filter(|glyph| glyph[1] < prefix_end - 0.01)
                                .copied()
                                .collect::<Vec<_>>()
                        };
                        let old_prefix = prefix(old);
                        let new_prefix = prefix(new);
                        if different(&old_prefix, &new_prefix) {
                            let changed = old_prefix
                                .iter()
                                .zip(&new_prefix)
                                .find(|(a, b)| different(&[**a], &[**b]));
                            failures.push(format!(
                                "painted fence prefix changed: {} -> {} glyphs, row top {}, height {} -> {}, first difference {changed:?}",
                                old_prefix.len(),new_prefix.len(),old.top,old.height,new.height
                            ));
                        }
                    }
                }
            }
            let frame = state.frames.len();
            let step = state.step;
            state.failures.extend(
                failures
                    .into_iter()
                    .map(|failure| format!("step {step} draw {frame}: {failure}")),
            );
            let row_values: Vec<_> = rows
                .iter()
                .map(|row| {
                    json!({
                        "row":row.index,"top":row.top,"height":row.height,
                        "fully_visible":row.fully_visible,"painted_glyphs":row.glyphs.len(),
                        "excluded_overlay_glyphs":row.excluded_overlay_glyphs
                    })
                })
                .collect();
            let idle = state.idle;
            let first_update_draw = state.first_update_draw;
            state.frames.push(json!({"step":step,"idle":idle,
                "first_update_draw":first_update_draw,
                "draw_ms":elapsed.as_secs_f64()*1000.,"anchor_row":at.item_ix,
                "anchor_offset":f32::from(at.offset_in_item),"anchor_drift_px":drift,
                "code_bytes":code,"code_run_bytes":covered,"code_color_transitions":colors,
                "painted_code_regions":code_rows.len(),
                "painted_code_colors":painted_colors.len(),
                "rows":row_values}));
            state.previous = rows;
            state.previous_code = code_rows;
            state.first_update_draw = false;
            state.inspection += inspection_started.elapsed();
        });
        Self(state)
    }

    pub fn begin_step(&self, step: usize, image_row: Option<usize>, appearance_changed: bool) {
        let mut state = self.0.borrow_mut();
        state.step = step;
        state.idle = false;
        state.changed_image = image_row;
        state.first_update_draw = true;
        state.appearance_changed = appearance_changed;
        if appearance_changed {
            state.previous.clear();
            state.previous_code.clear();
        }
    }

    pub fn idle(&self) {
        self.0.borrow_mut().idle = true;
    }

    pub fn inspection_time(&self) -> Duration {
        self.0.borrow().inspection
    }

    pub fn receipt(&self) -> Value {
        let state = self.0.borrow();
        let times: Vec<_> = state
            .frames
            .iter()
            .map(|frame| frame["draw_ms"].as_f64().expect("draw time"))
            .collect();
        assert!(
            !times.is_empty(),
            "the streaming audit must observe actual draws"
        );
        json!({"actual_draws":state.frames.len(),"draw_cpu":super::summary(&times),
            "passed":state.failures.is_empty(),"failures":state.failures,"frames":state.frames,
            "inspection_excluded_from_cpu":true,"geometry_tolerance_px":0.01,
            "inspection_ms":state.inspection.as_secs_f64()*1000.,
            "height_check":"static rows throughout; every row after the first draw of each mutation batch",
            "paint_check":"unchanged fully visible text glyph geometry and colors; excludes SVG icons and non-feed overlays; not presentation"})
    }
}

impl Drop for Audit {
    fn drop(&mut self) {
        gpui::frame_stats::stop_observing_draws();
    }
}

fn snapshot(
    index: usize,
    bounds: Bounds<Pixels>,
    viewport: Bounds<Pixels>,
    scene: &Scene,
    scale: f32,
) -> RowFrame {
    let mut glyphs = Vec::new();
    let mut excluded_overlay_glyphs = 0;
    for (glyph_bounds, mask, color) in scene
        .monochrome_sprites
        .iter()
        .filter(|s| !gpui::frame_stats::is_svg_tile(s.tile))
        .map(|s| (s.bounds, s.content_mask.bounds, s.color))
        .chain(
            scene
                .subpixel_sprites
                .iter()
                .map(|s| (s.bounds, s.content_mask.bounds, s.color)),
        )
    {
        let clipped = glyph_bounds.intersect(&mask);
        let center = clipped.center();
        let x = center.x.0 / scale;
        let y = center.y.0 / scale;
        if !clipped.is_empty()
            && x >= f32::from(bounds.left())
            && x < f32::from(bounds.right())
            && y >= f32::from(bounds.top().max(viewport.top()))
            && y < f32::from(bounds.bottom().min(viewport.bottom()))
        {
            let belongs_to_feed = mask.top().0 / scale >= f32::from(viewport.top()) - 0.01
                && mask.bottom().0 / scale <= f32::from(viewport.bottom()) + 0.01
                && mask.left().0 / scale >= f32::from(viewport.left()) - 0.01
                && mask.right().0 / scale <= f32::from(viewport.right()) + 0.01;
            if !belongs_to_feed {
                excluded_overlay_glyphs += 1;
                continue;
            }
            glyphs.push([
                x - f32::from(bounds.left()),
                y - f32::from(bounds.top()),
                glyph_bounds.size.width.0 / scale,
                glyph_bounds.size.height.0 / scale,
                color.h,
                color.s,
                color.l,
                color.a,
            ]);
        }
    }
    glyphs.sort_by(|a, b| a[1].total_cmp(&b[1]).then(a[0].total_cmp(&b[0])));
    RowFrame {
        index,
        top: f32::from(bounds.top()),
        height: f32::from(bounds.size.height),
        fully_visible: bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom(),
        glyphs,
        excluded_overlay_glyphs,
    }
}

fn compare(
    old: &[RowFrame],
    new: &[RowFrame],
    unchanged: impl Fn(usize) -> bool,
    paint_unchanged: impl Fn(usize) -> bool,
    position_unchanged: bool,
    image_reflow: Option<(usize, f32)>,
) -> Vec<String> {
    let mut failures = Vec::new();
    for previous in old.iter().filter(|row| unchanged(row.index)) {
        let Some(current) = new.iter().find(|row| row.index == previous.index) else {
            continue;
        };
        if (current.height - previous.height).abs() > 0.01 {
            failures.push(format!(
                "row {} height flicker: {} -> {}",
                current.index, previous.height, current.height
            ));
        }
        let expected_shift = image_reflow
            .filter(|(owner, _)| current.index > *owner)
            .map_or(0., |(_, growth)| growth);
        if position_unchanged && (current.top - previous.top - expected_shift).abs() > 0.01 {
            failures.push(format!(
                "unchanged row {} moved: {} -> {}",
                current.index, previous.top, current.top
            ));
        }
        if previous.fully_visible
            && current.fully_visible
            && paint_unchanged(current.index)
            && (previous.top - current.top).abs() <= 0.01
            && different(&previous.glyphs, &current.glyphs)
        {
            failures.push(format!(
                "row {} paint changed without a source change: {} -> {} glyphs, first difference {:?}",
                current.index,
                previous.glyphs.len(),
                current.glyphs.len(),
                previous.glyphs.iter().zip(&current.glyphs).find(|(a,b)| different(&[**a], &[**b]))
            ));
        }
    }
    failures
}

fn different(a: &[[f32; 8]], b: &[[f32; 8]]) -> bool {
    a.len() != b.len()
        || a.iter()
            .zip(b)
            .any(|(a, b)| a.iter().zip(b).any(|(a, b)| (a - b).abs() > 0.01))
}

#[test]
fn intermediate_blank_and_height_flicker_cannot_hide_behind_a_correct_final_frame() {
    let stable = RowFrame {
        index: 3,
        top: 20.,
        height: 40.,
        fully_visible: true,
        glyphs: vec![[1.; 8]],
        excluded_overlay_glyphs: 0,
    };
    let mut blank = stable.clone();
    blank.glyphs.clear();
    assert_eq!(
        compare(
            std::slice::from_ref(&stable),
            &[blank],
            |_| true,
            |_| true,
            true,
            None
        )
        .len(),
        1
    );
    let mut flicker = stable.clone();
    flicker.height += 1.;
    assert_eq!(
        compare(
            std::slice::from_ref(&stable),
            &[flicker],
            |_| true,
            |_| true,
            true,
            None
        )
        .len(),
        1
    );
    assert!(
        compare(
            std::slice::from_ref(&stable),
            std::slice::from_ref(&stable),
            |_| true,
            |_| true,
            true,
            None
        )
        .is_empty()
    );
}

#[test]
fn an_image_may_reflow_only_lower_rows_by_its_own_height_change() {
    let owner = RowFrame {
        index: 3,
        top: 20.,
        height: 40.,
        fully_visible: true,
        glyphs: Vec::new(),
        excluded_overlay_glyphs: 0,
    };
    let below = RowFrame {
        index: 4,
        top: 60.,
        ..owner.clone()
    };
    let grown = RowFrame {
        height: 80.,
        ..owner.clone()
    };
    let moved = RowFrame {
        top: 100.,
        ..below.clone()
    };
    let old = [owner, below];
    let new = [grown, moved];
    assert!(
        compare(
            &old,
            &new,
            |index| index != 3,
            |_| true,
            true,
            Some((3, 40.))
        )
        .is_empty()
    );
    assert_eq!(
        compare(&old, &new, |index| index != 3, |_| true, true, None).len(),
        1
    );
    let mut wrong = new;
    wrong[1].top += 1.;
    assert_eq!(
        compare(
            &old,
            &wrong,
            |index| index != 3,
            |_| true,
            true,
            Some((3, 40.))
        )
        .len(),
        1
    );
}

#[test]
fn missing_moved_or_recolored_text_is_not_a_stable_paint() {
    let old = [[1.; 8]];
    let mut changed = old;
    changed[0][4] = 0.5;
    assert!(different(&old, &changed));
    changed[0][0] += 1.;
    assert!(different(&old, &changed));
    assert!(different(&old, &[]));
}
