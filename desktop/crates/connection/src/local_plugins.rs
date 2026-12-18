use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::{App, AppContext, Context, Entity, Global, Subscription, Task};
use minicode_app_client::rules::plugins::{PluginButton, buttons};
use minicode_client::Step;
use minicode_protocol::backend::NoParams;
#[cfg(feature = "testing")]
use minicode_protocol::plugins::PluginInfo;
use minicode_protocol::plugins::{
    EnabledPlugin, PluginSettings, PluginSlot, PluginsList, PluginsListResult,
};
use minicode_protocol::settings::{SettingsTopic, SettingsTopicParams};

use crate::link::Link;
use crate::machines::Machines;

pub const RESUBSCRIBE: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Moment(u64);

impl Moment {
    pub fn next() -> Self {
        static PASSED: AtomicU64 = AtomicU64::new(0);
        Self(PASSED.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Clone, Debug)]
pub struct Listing {
    pub asked: Moment,
    pub result: Result<PluginsListResult, String>,
}

#[derive(Clone)]
struct Source {
    link: Link,
    generation: u64,
}

impl Source {
    fn matches(&self, link: &Link, generation: u64) -> bool {
        self.generation == generation && self.link.same_connection(link)
    }
}

#[derive(Default)]
struct Shown {
    toolbar: Rc<[PluginButton]>,
    composer: Rc<[PluginButton]>,
}

pub struct LocalPlugins {
    machines: Entity<Machines>,
    source: Option<Source>,
    settings: Option<(Vec<EnabledPlugin>, PluginSettings)>,
    listing: Option<Listing>,
    shown: Shown,
    _watching: Option<Task<()>>,
    _reading: Option<Task<()>>,
    _status: Subscription,
}

#[derive(Default)]
struct Shared(Option<Entity<LocalPlugins>>);

impl Global for Shared {}

impl LocalPlugins {
    pub fn shared(machines: &Entity<Machines>, cx: &mut App) -> Entity<LocalPlugins> {
        if let Some(plugins) = cx.default_global::<Shared>().0.clone()
            && plugins.read(cx).machines == *machines
        {
            return plugins;
        }
        let plugins = cx.new(|cx| Self::new(machines.clone(), cx));
        cx.global_mut::<Shared>().0 = Some(plugins.clone());
        plugins
    }

    fn new(machines: Entity<Machines>, cx: &mut Context<Self>) -> Self {
        let status = cx.observe(&machines, |plugins: &mut Self, _, cx| {
            plugins.status_changed(cx)
        });
        let mut plugins = Self {
            machines,
            source: None,
            settings: None,
            listing: None,
            shown: Shown::default(),
            _watching: None,
            _reading: None,
            _status: status,
        };
        plugins.status_changed(cx);
        plugins
    }

    pub fn buttons(&self, slot: PluginSlot) -> Rc<[PluginButton]> {
        match slot {
            PluginSlot::SessionToolbar => self.shown.toolbar.clone(),
            PluginSlot::ComposerActions => self.shown.composer.clone(),
            PluginSlot::Unknown => Rc::default(),
        }
    }

    fn set_listing(&mut self, listing: Option<Listing>) {
        self.listing = listing;
        self.relist();
    }

    fn relist(&mut self) {
        let plugins = self
            .listing
            .as_ref()
            .and_then(|listing| listing.result.as_ref().ok())
            .map_or(&[][..], |list| &list.plugins);
        self.shown = Shown {
            toolbar: buttons(plugins, PluginSlot::SessionToolbar).into(),
            composer: buttons(plugins, PluginSlot::ComposerActions).into(),
        };
    }

    pub fn listing(&self) -> Option<&Listing> {
        self.listing.as_ref()
    }

    pub fn active_button(
        &self,
        slot: PluginSlot,
        shown: &PluginButton,
        cx: &App,
    ) -> Option<PluginButton> {
        if self
            .source
            .as_ref()
            .is_some_and(|source| !self.is_current(source, cx))
        {
            return None;
        }
        self.buttons(slot)
            .iter()
            .find(|button| *button == shown)
            .cloned()
    }

    fn is_current(&self, source: &Source, cx: &App) -> bool {
        self.machines
            .read(cx)
            .local_plugin_link()
            .is_some_and(|(_, link, generation)| source.matches(link, generation))
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.settings.is_none() {
            return;
        }
        let Some(source) = self.source.clone() else {
            return;
        };
        self._reading = Some(cx.spawn(async move |plugins, cx| {
            loop {
                let Ok(Some(request)) = plugins.update(cx, |plugins, cx| {
                    let machines = plugins.machines.read(cx);
                    let (id, link, generation) = machines.local_plugin_link()?;
                    source
                        .matches(link, generation)
                        .then(|| machines.request::<PluginsList>(id, NoParams {}, cx))
                }) else {
                    return;
                };
                let asked = Moment::next();
                let result = request.await.map_err(|error| error.to_string());
                let retry = result.is_err();
                let published = plugins.update(cx, |plugins, cx| {
                    if !plugins.is_current(&source, cx) {
                        return false;
                    }
                    plugins.set_listing(Some(Listing { asked, result }));
                    cx.notify();
                    true
                });
                if !retry || !matches!(published, Ok(true)) {
                    return;
                }
                cx.background_executor().timer(RESUBSCRIBE).await;
            }
        }));
    }

    #[cfg(feature = "testing")]
    pub fn set_plugins(&mut self, plugins: Vec<PluginInfo>, cx: &mut Context<Self>) {
        self.set_listing(Some(Listing {
            asked: Moment::next(),
            result: Ok(PluginsListResult {
                folder: String::new(),
                plugins,
                truncated: false,
            }),
        }));
        cx.notify();
    }

    fn status_changed(&mut self, cx: &mut Context<Self>) {
        let source = self
            .machines
            .read(cx)
            .local_plugin_link()
            .map(|(_, link, generation)| Source {
                link: link.clone(),
                generation,
            });
        match (&self.source, &source) {
            (None, None) => return,
            (Some(before), Some(now)) if before.matches(&now.link, now.generation) => return,
            _ => {}
        }
        self.source.clone_from(&source);
        self.settings = None;
        self._reading = None;
        self._watching = source.map(|source| Self::watch(source, cx));
        self.set_listing(None);
        cx.notify();
    }

    fn watch(source: Source, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |plugins, cx| {
            loop {
                if let Ok(mut subscription) = source
                    .link
                    .subscribe::<SettingsTopic>(SettingsTopicParams {})
                {
                    while let Some(step) = subscription.next().await {
                        let (state, snapshot) = match step {
                            Ok(Step::Snapshot { data, .. }) => (data, true),
                            Ok(Step::Event { data, .. }) => (data, false),
                            Ok(Step::End { .. }) | Err(_) => break,
                            Ok(_) => continue,
                        };
                        let gone = plugins.update(cx, |plugins, cx| {
                            if !plugins.is_current(&source, cx) {
                                plugins.status_changed(cx);
                                return false;
                            }
                            plugins.settings_changed(
                                state.settings.plugins_enabled,
                                state.settings.plugins_settings,
                                snapshot,
                                cx,
                            );
                            true
                        });
                        if !matches!(gone, Ok(true)) {
                            return;
                        }
                    }
                }
                cx.background_executor().timer(RESUBSCRIBE).await;
            }
        })
    }

    fn settings_changed(
        &mut self,
        enabled: Vec<EnabledPlugin>,
        stored: PluginSettings,
        snapshot: bool,
        cx: &mut Context<Self>,
    ) {
        let settings = (enabled, stored);
        if self.settings.as_ref() == Some(&settings) {
            if snapshot {
                self.refresh(cx);
            }
            return;
        }
        if let Some(Listing {
            result: Ok(list), ..
        }) = self.listing.as_mut()
        {
            for plugin in &mut list.plugins {
                let approval = settings.0.iter().find(|entry| entry.id == plugin.id);
                plugin.enabled &= approval.is_some_and(|entry| entry.digest == plugin.digest);
                plugin.changed = plugin.problem.is_none()
                    && approval.is_some_and(|entry| entry.digest != plugin.digest);
            }
        }
        self.relist();
        self.settings = Some(settings);
        cx.notify();
        self.refresh(cx);
    }
}
