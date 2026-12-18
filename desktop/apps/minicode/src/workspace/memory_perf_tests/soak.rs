use super::*;
use crate::session_view::feed_perf_tests::{apply, stress};

const CYCLES: usize = 30;
const SESSIONS_PER_CYCLE: usize = 3;
const BLOCKS: usize = 600;
const IMAGES: usize = 4;
const DELTAS: usize = 40;
const WARM_UP_CYCLES: usize = 10;

struct Sample {
    footprint_mib: f64,
    live_heap_mib: f64,
    gpu_mib: f64,
}

impl Sample {
    fn take() -> Self {
        let pid = std::process::id().to_string();
        let output = std::process::Command::new("vmmap")
            .args(["-summary", &pid])
            .output()
            .expect("vmmap -summary");
        let text = String::from_utf8_lossy(&output.stdout);
        let footprint = text
            .lines()
            .find_map(|line| line.strip_prefix("Physical footprint:"))
            .expect("vmmap names the physical footprint");
        let (_, zones) = text
            .split_once("\nMALLOC ZONE ")
            .expect("vmmap lists the malloc zones");
        let allocated = zones
            .lines()
            .find(|line| line.starts_with("TOTAL"))
            .and_then(|line| line.split_whitespace().nth(BYTES_ALLOCATED_COLUMN))
            .expect("vmmap totals the live allocations");
        Self {
            footprint_mib: size_mib(footprint.trim()),
            live_heap_mib: size_mib(allocated),
            gpu_mib: gpu_mib(),
        }
    }
}

const BYTES_ALLOCATED_COLUMN: usize = 6;

fn size_mib(text: &str) -> f64 {
    let digits = text.trim_end_matches(char::is_alphabetic);
    let number: f64 = digits.parse().expect("a size in vmmap");
    match &text[digits.len()..] {
        "G" => number * 1024.,
        "M" => number,
        "K" => number / 1024.,
        "" => number / (1024. * 1024.),
        other => panic!("unknown size unit {other}"),
    }
}

fn slope(values: &[f64]) -> f64 {
    let count = values.len() as f64;
    let middle = (count - 1.) / 2.;
    let mean = values.iter().sum::<f64>() / count;
    let (mut rise, mut run) = (0., 0.);
    for (index, value) in values.iter().enumerate() {
        let offset = index as f64 - middle;
        rise += offset * (value - mean);
        run += offset * offset;
    }
    rise / run
}

fn stream(world: &mut MemoryWorld, view: &Entity<SessionView>, host: &HostSession) {
    let mut header = host.clone();
    let mut texts = stress::model_texts(host);
    header.session.blocks.clear();
    let focus = format!("a{}-{}", BLOCKS / 60 - 1, 59);
    for index in 0..DELTAS {
        let sync = stress::delta(
            &mut header,
            &mut texts,
            &focus,
            &format!(" Streamed clause {index} with `code` and a few more words."),
        );
        world.capture.app().update(|cx| {
            view.update(cx, |view, cx| {
                apply(view, vec![stress::Mutation::Sync(Box::new(sync))], cx);
            });
        });
        world.settle();
    }
    let streamed = world.capture.app().read_entity(view, |view, _| {
        view.transcript().prepared_text(&focus).map(str::to_owned)
    });
    assert_eq!(
        streamed.as_ref(),
        texts.get(&focus),
        "every streamed clause reached the transcript"
    );
}

pub(super) fn live_heap_mib() -> f64 {
    Sample::take().live_heap_mib
}

fn gpu_mib() -> f64 {
    mib(gpui_apple::metal_renderer::gpu_memory().allocated)
}

fn draw_first_turn(world: &mut MemoryWorld, view: &Entity<SessionView>) -> f64 {
    world.capture.app().update(|cx| {
        view.update(cx, |view, cx| {
            view.transcript()
                .feed()
                .state()
                .scroll_to(gpui::ListOffset::default());
            cx.notify();
        });
    });
    let handle: AnyWindowHandle = world.window.into();
    world.settle();
    world
        .capture
        .app()
        .capture_screenshot(handle)
        .expect("the Metal headless renderer draws the images");
    gpu_mib()
}

fn view_photo(world: &mut MemoryWorld, view: &Entity<SessionView>, photo: Decoded) -> f64 {
    let handle: AnyWindowHandle = world.window.into();
    let gallery = minicode_ui::viewer::Gallery::new(
        Rc::from([minicode_ui::viewer::ViewerItem::image(
            photo,
            "shot.png".into(),
        )]),
        0,
    )
    .expect("gallery");
    world
        .capture
        .app()
        .update_window(handle, |_, window, cx| {
            view.update(cx, |view, cx| view.open_viewer(gallery, window, cx));
        })
        .expect("open viewer");
    world.settle();
    world
        .capture
        .app()
        .capture_screenshot(handle)
        .expect("the Metal headless renderer draws the viewer");
    let shown = gpu_mib();
    world
        .capture
        .app()
        .update_window(handle, |_, window, cx| {
            view.update(cx, |view, cx| view.close_viewer(window, cx));
        })
        .expect("close viewer");
    world.capture.app().advance_clock(Duration::from_secs(1));
    world.settle();
    shown
}

#[test]
#[ignore = "memory profiling probe; run explicitly with --ignored --nocapture --test-threads=1"]
fn memory_probe_soak_open_stream_switch_close() {
    let ids: Vec<String> = (0..CYCLES * SESSIONS_PER_CYCLE)
        .map(|index| format!("soak{index}"))
        .collect();
    let mut world = MemoryWorld::new(&ids);
    let baseline = Sample::take();
    eprintln!(
        "PROBE soak baseline footprint_mib={:.1} live_heap_mib={:.2} gpu_mib={}",
        baseline.footprint_mib, baseline.live_heap_mib, baseline.gpu_mib
    );
    let mut samples = Vec::new();
    let mut closed: Vec<WeakEntity<SessionView>> = Vec::new();
    for (cycle, ids) in ids.chunks(SESSIONS_PER_CYCLE).enumerate() {
        let mut peak_gpu: f64 = 0.;
        for (slot, id) in ids.iter().enumerate() {
            let host = synthetic_session(id, BLOCKS, IMAGES);
            let photos: Vec<_> = (0..IMAGES)
                .map(|shot| {
                    (
                        format!("{id}-img-{shot}"),
                        synthetic_photo(cycle * 100 + slot * 10 + shot, 1600, 1000),
                    )
                })
                .collect();
            let shown = photos[0].1.clone();
            let view = world.open_tab(id, host.clone(), photos);
            peak_gpu = peak_gpu.max(draw_first_turn(&mut world, &view));
            peak_gpu = peak_gpu.max(view_photo(&mut world, &view, shown));
            stream(&mut world, &view, &host);
            closed.push(view.downgrade());
        }
        for id in ids.iter().chain(ids) {
            world
                .window
                .update(world.capture.app(), |workspace, window, cx| {
                    workspace.decks.open_agent(id);
                    workspace.show_active(window, cx);
                    cx.notify();
                })
                .expect("switch tab");
            world.settle();
        }
        let open = snapshot_json("open");
        world.close_all_tabs();
        world.capture.app().advance_clock(Duration::from_secs(60));
        world.settle();
        let sample = Sample::take();
        let alive = closed.iter().filter(|view| view.is_upgradable()).count();
        eprintln!(
            "PROBE soak cycle={cycle} footprint_mib={:.1} live_heap_mib={:.2} gpu_mib={} peak_gpu_mib={peak_gpu} alive_views={alive} open={open} closed={}",
            sample.footprint_mib,
            sample.live_heap_mib,
            sample.gpu_mib,
            snapshot_json("closed")
        );
        assert!(
            peak_gpu > sample.gpu_mib,
            "the images never reached the GPU: {peak_gpu} MiB at most"
        );
        samples.push(sample);
    }
    let per_cycle = |value: fn(&Sample) -> f64| {
        slope(
            &samples[WARM_UP_CYCLES..]
                .iter()
                .map(value)
                .collect::<Vec<_>>(),
        )
    };
    eprintln!(
        "PROBE soak slope_after_cycle_{WARM_UP_CYCLES} footprint_mib_per_cycle={:.3} live_heap_mib_per_cycle={:.4} gpu_mib_per_cycle={:.3}",
        per_cycle(|sample| sample.footprint_mib),
        per_cycle(|sample| sample.live_heap_mib),
        per_cycle(|sample| sample.gpu_mib)
    );
    eprintln!("VMMAP soak:\n{}", vmmap_summary());
}
