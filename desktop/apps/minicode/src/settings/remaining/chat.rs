use super::super::{PreferencesStore, appearance::AppearancePage};
use super::{local::Local, new_chats::NewChats};
use minicode_app_core::machine::Machine;
use minicode_app_core::machine_settings::{Data, observe};
use gpui::{
    AppContext, Context, Entity, IntoElement, Render, Subscription, Window, div, prelude::*, px,
};
use minicode_app_client::rules::settings::AppSettingChange;
use minicode_ui::controls::{Segmented, SegmentedLook, SettingsGroup, SettingsRow};

pub(super) fn owns(key: &str) -> bool {
    key.starts_with("editor.") || key.starts_with("models.")
}

pub struct Chat {
    reveal: crate::settings::search::Reveal,
    store: PreferencesStore,
    pub(in crate::settings) transcript: Entity<AppearancePage>,
    data: Option<Entity<Data>>,
    new_chats: Option<Entity<NewChats>>,
    error: Option<String>,
    _data: Option<Subscription>,
}

impl Chat {
    pub(crate) fn new(
        machine: Option<Machine>,
        store: PreferencesStore,
        reveal: crate::settings::search::Reveal,
        cx: &mut Context<Self>,
    ) -> Self {
        let data = machine.map(|machine| Data::shared(machine, cx));
        let watched = data.as_ref().map(|data| observe(data, cx));
        let transcript = cx.new(|cx| {
            let mut page = AppearancePage::new(store.clone(), cx);
            page.chat = true;
            page.reveal = reveal.clone();
            page
        });
        let new_chats = data.as_ref().map(|data| {
            cx.new(|cx| {
                let mut page = NewChats::new(data.clone(), cx);
                page.reveal = reveal.clone();
                page
            })
        });
        Self {
            reveal,
            store,
            transcript,
            data,
            new_chats,
            error: None,
            _data: watched,
        }
    }
    fn local(&mut self, key: &str, value: &str, cx: &mut Context<Self>) {
        self.error = Local::write(&self.store, key, value, cx).err();
        cx.notify();
    }

    fn segmented(
        &self,
        id: &'static str,
        label: &'static str,
        value: &str,
        choices: &[(&str, &str)],
        key: &'static str,
        cx: &Context<Self>,
    ) -> SettingsRow {
        let weak = cx.weak_entity();
        self.reveal.row(
            id,
            SettingsRow::new(label),
            Segmented::new(
                id,
                label,
                choices
                    .iter()
                    .map(|(id, label)| (id.to_string(), (*label).into()))
                    .collect(),
                value.to_owned(),
                SegmentedLook::minicode(minicode_ui::theme(cx)),
            )
            .on_change(move |value, _, cx| {
                let _ = weak.update(cx, |page, cx| page.local(key, value, cx));
            }),
            cx,
        )
    }
}

impl Render for Chat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prefs = Local::load(&self.store);
        let data = self.data.as_ref().map(|data| data.read(cx));
        let values = data.as_ref().map(|data| data.values()).unwrap_or_default();
        let format_disabled = data
            .as_ref()
            .is_none_or(|data| data.disabled("editor.formatOnSave", cx));
        let retry = data.as_ref().is_some_and(|data| !data.failures.is_empty());
        let offline = data
            .as_ref()
            .is_none_or(|data| !super::online(&data.machine, cx));
        let errors: Vec<_> = data
            .iter()
            .flat_map(|data| {
                let refused = data.refusal_of(owns);
                data.failures.values().cloned().chain(refused)
            })
            .chain(self.error.clone())
            .collect();
        div().flex().flex_col().gap(px(32.)).when(data.is_none(),|body|body.child("Connect a machine to read its editor and new-chat settings.")).children(self.new_chats.clone())
            .child(SettingsGroup::new(super::look(cx)).title("Editor").description("What happens when you save a file in the workspace editor.")
                .row(super::toggle(&self.reveal,"format-on-save", "Format on save", values.app.editor_format_on_save, format_disabled, cx, |page, on, cx| { if let Some(data) = &page.data { data.update(cx, |data, cx| data.set_app(AppSettingChange::EditorFormatOnSave(on), cx)); } }).description("Run Prettier on supported files before writing. Off keeps the text you typed, including quote style.")))
            .child(self.transcript.clone())
            .child(SettingsGroup::new(super::look(cx)).title("Sending").description("What the composer does with what you type.")
                .row(super::toggle(&self.reveal,"undo-send", "Undo send", prefs.undo_send, false, cx, |page, on, cx| page.local(crate::device::UNDO_SEND, if on { "1" } else { "0" }, cx)).description("Wait three seconds before sending. Escape or Undo restores your message."))
                .row(self.segmented("follow-up", "While it works", &prefs.follow_up, &[("steer", "Steer"), ("queue", "Queue")], crate::device::FOLLOW_UP, cx).description("Queue sends a message after the turn ends. Steer adds it to the running turn without stopping a running tool, though the agent may cut short the reply it is writing. ⌘↩ does the other.")))
            .children(errors.into_iter().map(|error| super::error(error, cx)))
            .when(retry, |body| body.child(minicode_ui::Button::secondary("retry-chat", "Retry").disabled(offline).on_click(cx.listener(|page,_,_,cx|{if let Some(data)=&page.data {data.update(cx,|data,cx|data.watch(cx));}}))))
    }
}
