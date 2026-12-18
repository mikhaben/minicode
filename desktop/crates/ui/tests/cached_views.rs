use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, StyleRefinement, Styled,
    TestAppContext, Window, div,
};

struct Count(u32);

#[derive(Default)]
struct Label(u32);

impl gpui::Global for Label {}

struct Reader {
    count: Entity<Count>,
    renders: Rc<Cell<u32>>,
    seen: Rc<Cell<u32>>,
}

impl Render for Reader {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get() + 1);
        let value = self.count.read(cx).0 + cx.try_global::<Label>().map_or(0, |label| label.0);
        self.seen.set(value);
        div().size_full().child(format!("{value}"))
    }
}

struct Host {
    reader: Entity<Reader>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            self.reader
                .clone()
                .cached(StyleRefinement::default().size_full()),
        )
    }
}

struct World {
    count: Entity<Count>,
    other: Entity<Count>,
    host: Entity<Host>,
    renders: Rc<Cell<u32>>,
    seen: Rc<Cell<u32>>,
}

fn open(cx: &mut TestAppContext) -> (World, &mut gpui::VisualTestContext) {
    let renders = Rc::new(Cell::new(0));
    let seen = Rc::new(Cell::new(0));
    let count = cx.new(|_| Count(0));
    let other = cx.new(|_| Count(0));
    let (host, cx) = cx.add_window_view({
        let (count, renders, seen) = (count.clone(), renders.clone(), seen.clone());
        move |_, cx| Host {
            reader: cx.new(|_| Reader {
                count,
                renders,
                seen,
            }),
        }
    });
    cx.run_until_parked();
    (
        World {
            count,
            other,
            host,
            renders,
            seen,
        },
        cx,
    )
}

#[gpui::test]
fn a_cached_view_draws_the_new_value_of_an_entity_it_reads(cx: &mut TestAppContext) {
    let (world, cx) = open(cx);
    assert_eq!(world.seen.get(), 0);
    world.count.update(cx, |count, cx| {
        count.0 = 7;
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(
        world.seen.get(),
        7,
        "a cached view that read an entity re-renders when that entity notifies"
    );
}

#[gpui::test]
fn a_cached_view_is_reused_when_an_entity_it_never_read_notifies(cx: &mut TestAppContext) {
    let (world, cx) = open(cx);
    let before = world.renders.get();
    world.other.update(cx, |other, cx| {
        other.0 = 1;
        cx.notify();
    });
    world.host.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(
        world.renders.get(),
        before,
        "the host re-rendered, but the cached reader reused its last frame"
    );
}

#[gpui::test]
fn a_cached_view_draws_the_new_value_of_a_global_it_reads(cx: &mut TestAppContext) {
    let (world, cx) = open(cx);
    cx.update(|_, cx| cx.set_global(Label(40)));
    world.host.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(
        world.seen.get(),
        40,
        "a cached view that read a global re-renders after the global changes"
    );
}
