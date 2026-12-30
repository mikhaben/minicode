use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{Context, Task, Window};

pub const POLL_INTERVAL: Duration = Duration::from_secs(5);

pub mod shared;

pub fn poll<V: 'static>(
    window: &mut Window,
    cx: &mut Context<V>,
    refresh: fn(&mut V, &mut Context<V>),
) -> Task<()> {
    let active = Rc::new(Cell::new(window.is_window_active()));
    let observed = active.clone();
    let activation = cx.observe_window_activation(window, move |_, window, _| {
        observed.set(window.is_window_active());
    });
    cx.spawn(async move |view, cx| {
        let _activation = activation;
        loop {
            cx.background_executor().timer(POLL_INTERVAL).await;
            if active.get() && view.update(cx, refresh).is_err() {
                return;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use gpui::{Context, IntoElement, Render, TestAppContext, Window, div};

    struct Page {
        reads: usize,
        _watch: gpui::Task<()>,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui::test]
    fn a_background_window_does_not_poll_and_its_foreground_return_resumes_polling(
        cx: &mut TestAppContext,
    ) {
        let (page, cx) = cx.add_window_view(|window, cx| Page {
            reads: 0,
            _watch: super::poll(window, cx, |page: &mut Page, _| page.reads += 1),
        });
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.executor().advance_clock(super::POLL_INTERVAL);
        cx.run_until_parked();
        assert_eq!(page.read_with(cx, |page, _| page.reads), 1);
        cx.deactivate_window();
        cx.executor().advance_clock(super::POLL_INTERVAL);
        cx.run_until_parked();
        assert_eq!(page.read_with(cx, |page, _| page.reads), 1);
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.executor().advance_clock(super::POLL_INTERVAL);
        cx.run_until_parked();
        assert_eq!(page.read_with(cx, |page, _| page.reads), 2);
    }
}
