mod faces;
pub(crate) mod presentation;
pub mod selection;

use std::rc::Rc;

use futures::StreamExt;
use gpui::{App, Context, Entity, Subscription, Task};

use crate::connect::Feed;
use crate::macos;
use crate::prefs::Prefs;
use crate::readings::RingKey;

pub struct Notch {
    feed: Rc<Feed>,
    prefs: Entity<Prefs>,
    last: String,
    pending: bool,
    _subscriptions: Vec<Subscription>,
    _events: Task<()>,
}

impl Notch {
    pub fn new(
        feed: Rc<Feed>,
        prefs: Entity<Prefs>,
        open_settings: Rc<dyn Fn(&mut App)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.observe(feed.session(), |notch, _, cx| notch.schedule(cx)),
            cx.observe(feed.machines(), |notch, _, cx| notch.schedule(cx)),
            cx.observe(&prefs, |notch, _, cx| notch.schedule(cx)),
            cx.on_app_quit(|_, _| {
                macos::close();
                async {}
            }),
        ];
        let mut events = macos::listen();
        let preferences = prefs.clone();
        let actions = cx.spawn(async move |_, cx| {
            while let Some(action) = events.next().await {
                cx.update(|cx| match action.as_str() {
                    "settings" => open_settings(cx),
                    "quit" => cx.quit(),
                    _ => match order(&action) {
                        Some(keys) => preferences.update(cx, |prefs, cx| {
                            prefs.change(|settings| settings.reorder(&keys), cx)
                        }),
                        None => eprintln!("Invalid ring order from the widget panel"),
                    },
                });
            }
        });
        let mut notch = Self {
            feed,
            prefs,
            last: String::new(),
            pending: false,
            _subscriptions: subscriptions,
            _events: actions,
        };
        notch.schedule(cx);
        notch
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.pending = true;
        let entity = cx.entity();
        cx.defer(move |cx| {
            let next = entity.update(cx, |notch, cx| {
                notch.pending = false;
                let next = presentation::snapshot(
                    &notch.feed.readings(cx),
                    &notch.feed.connection(cx),
                    notch.prefs.read(cx).settings(),
                    notch.feed.session().read(cx).store().now,
                );
                (next != notch.last).then_some(next)
            });
            if let Some(next) = next {
                if macos::present(&next) {
                    entity.update(cx, |notch, _| notch.last = next);
                } else {
                    eprintln!("Minicode Widget could not present the notch");
                    cx.quit();
                }
            }
        });
    }
}

fn order(action: &str) -> Option<Vec<RingKey>> {
    let keys = serde_json::from_str::<Vec<String>>(action).ok()?;
    keys.iter().map(|key| key.parse().ok()).collect()
}
