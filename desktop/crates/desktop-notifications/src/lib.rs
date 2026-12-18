use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

const BACKEND_PREFIX: &str = "backend-notification:";

#[derive(Clone, Copy)]
pub struct NotificationConfig {
    pub app_name: &'static str,

    pub icon: &'static str,
    pub category: &'static str,

    pub click_event: &'static str,

    pub backend_click_event: &'static str,
}

pub type EmitClick = Arc<dyn Fn(&'static str, &str) + Send + Sync>;

#[derive(Clone)]
pub struct Notifications {
    config: NotificationConfig,
    emit: EmitClick,
}

#[derive(Default)]
struct BackendClicks(HashMap<String, Vec<String>>);

impl BackendClicks {
    fn push(&mut self, identifier: &str) -> Option<String> {
        let (namespace, id) = identifier.strip_prefix(BACKEND_PREFIX)?.split_once(':')?;
        if !matches!(namespace, "prod" | "dev") || id.is_empty() || id.contains('\0') {
            return None;
        }
        let ids = self.0.entry(namespace.into()).or_default();
        if !ids.iter().any(|pending| pending == id) {
            ids.push(id.into());
        }
        Some(namespace.into())
    }

    fn take(&mut self, namespace: &str) -> Result<Vec<String>, String> {
        if !matches!(namespace, "prod" | "dev") {
            return Err(format!(
                "Unsupported backend notification namespace: {namespace}"
            ));
        }
        Ok(self.0.remove(namespace).unwrap_or_default())
    }
}

static BACKEND_CLICKS: LazyLock<Mutex<BackendClicks>> =
    LazyLock::new(|| Mutex::new(BackendClicks::default()));

pub fn take_backend_open(namespace: &str) -> Result<Vec<String>, String> {
    BACKEND_CLICKS
        .lock()
        .map_err(|_| "Backend notification click queue is unavailable".to_string())?
        .take(namespace)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Permission {
    Prompt,
    Granted,

    Denied,

    Unsupported,
}

impl Notifications {
    pub fn new(config: NotificationConfig, emit: EmitClick) -> Self {
        Self { config, emit }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn handle_click(&self, identifier: &str) {
        if identifier.starts_with(BACKEND_PREFIX) {
            if let Ok(mut clicks) = BACKEND_CLICKS.lock()
                && let Some(namespace) = clicks.push(identifier)
            {
                (self.emit)(self.config.backend_click_event, &namespace);
            }
        } else {
            (self.emit)(self.config.click_event, identifier);
        }
    }

    pub fn permission(&self) -> Permission {
        platform::permission()
    }

    pub fn request_permission(&self) -> Permission {
        platform::request_permission()
    }

    pub fn show(
        &self,
        session_id: &str,
        title: &str,
        subtitle: &str,
        body: &str,
        sound: bool,
    ) -> Result<(), String> {
        platform::show(self, session_id, title, subtitle, body, sound)
    }

    pub fn open_settings(&self, bundle_identifier: &str) -> Result<(), String> {
        platform::open_settings(bundle_identifier)
    }

    #[cfg(target_os = "macos")]
    pub fn install_delegate(&self) {
        platform::install_delegate(self);
    }
}

#[cfg(test)]
mod backend_click_tests {
    #![allow(clippy::unwrap_used, reason = "synthetic fixture assertions")]
    use super::BackendClicks;

    #[test]
    fn click_before_attach_is_retained_and_taken_once() {
        let mut clicks = BackendClicks::default();
        assert_eq!(
            clicks.push("backend-notification:dev:input:request"),
            Some("dev".into())
        );
        clicks.push("backend-notification:dev:input:request");
        assert_eq!(clicks.take("dev").unwrap(), vec!["input:request"]);
        assert!(clicks.take("dev").unwrap().is_empty());
    }

    #[test]
    fn namespaces_are_isolated_and_unknown_namespaces_are_refused() {
        let mut clicks = BackendClicks::default();
        clicks.push("backend-notification:dev:development");
        clicks.push("backend-notification:prod:production");
        assert!(clicks.push("backend-notification:other:invalid").is_none());
        assert!(clicks.push("backend-notification:prod:").is_none());
        assert!(clicks.take("other").is_err());
        assert_eq!(clicks.take("dev").unwrap(), vec!["development"]);
        assert_eq!(clicks.take("prod").unwrap(), vec!["production"]);
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{Notifications, Permission};

    pub(super) fn permission() -> Permission {
        Permission::Granted
    }

    pub(super) fn request_permission() -> Permission {
        Permission::Granted
    }

    pub(super) fn show(
        notifications: &Notifications,
        session_id: &str,
        title: &str,
        subtitle: &str,
        body: &str,
        sound: bool,
    ) -> Result<(), String> {
        let mut notification = notify_rust::Notification::new();
        notification
            .appname(notifications.config.app_name)
            .summary(&format!("{title}: {subtitle}"))
            .body(&escape_markup(body))
            .icon(notifications.config.icon)
            .action("default", "Show");
        if sound {
            notification.sound_name("message-new-instant");
        }
        let handle = notification.show().map_err(|err| err.to_string())?;
        let notifications = notifications.clone();
        let session_id = session_id.to_string();

        std::thread::spawn(move || {
            handle.wait_for_action(|action| {
                if action == "default" {
                    notifications.handle_click(&session_id);
                }
            });
        });
        Ok(())
    }

    fn escape_markup(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for ch in text.chars() {
            match ch {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                _ => out.push(ch),
            }
        }
        out
    }

    pub(super) fn open_settings(_bundle_identifier: &str) -> Result<(), String> {
        Err("no notification settings page on this platform".into())
    }

    #[cfg(test)]
    mod tests {
        #![allow(clippy::unwrap_used, reason = "synthetic fixture assertions")]
        use super::escape_markup;

        #[test]
        fn escapes_markup_in_bodies() {
            assert_eq!(
                escape_markup("<b>x</b> & y"),
                "&lt;b&gt;x&lt;/b&gt; &amp; y"
            );
        }
    }
}

#[cfg(target_os = "macos")]
#[allow(
    unsafe_code,
    reason = "Objective-C delegates and callback pointers follow the OS notification lifetime contract"
)]
mod platform {
    use std::cell::RefCell;
    use std::path::Path;
    use std::ptr::NonNull;
    use std::sync::mpsc;
    use std::time::Duration;

    use super::{Notifications, Permission};
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{AnyThread, DefinedClass, MainThreadMarker, define_class};
    use objc2_foundation::{NSArray, NSError, NSSet, NSString};
    use objc2_user_notifications::{
        UNAlertStyle, UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent,
        UNNotification, UNNotificationAction, UNNotificationActionOptions, UNNotificationCategory,
        UNNotificationCategoryOptions, UNNotificationPresentationOptions, UNNotificationRequest,
        UNNotificationResponse, UNNotificationSetting, UNNotificationSettings, UNNotificationSound,
        UNUserNotificationCenter, UNUserNotificationCenterDelegate,
    };

    const ID_PREFIX: &str = "session:";

    fn request_identifier(session_id: &str) -> String {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        format!("{ID_PREFIX}{session_id}/{nanos}")
    }

    fn session_from_identifier(identifier: &str) -> Option<&str> {
        let rest = identifier.strip_prefix(ID_PREFIX)?;
        Some(rest.split('/').next().unwrap_or(rest))
    }

    fn in_app_bundle(exe: &Path) -> bool {
        exe.parent()
            .is_some_and(|dir| dir.ends_with("Contents/MacOS"))
            && exe
                .ancestors()
                .any(|dir| dir.extension().is_some_and(|extension| extension == "app"))
    }

    fn center_available() -> bool {
        std::env::current_exe().is_ok_and(|exe| in_app_bundle(&exe))
    }

    fn options() -> UNAuthorizationOptions {
        UNAuthorizationOptions::Alert
            | UNAuthorizationOptions::Sound
            | UNAuthorizationOptions::Badge
    }

    fn map_permission(
        authorization: UNAuthorizationStatus,
        alert_setting: UNNotificationSetting,
        alert_style: UNAlertStyle,
    ) -> Permission {
        match authorization {
            UNAuthorizationStatus::NotDetermined => Permission::Prompt,
            UNAuthorizationStatus::Denied => Permission::Denied,

            _ if alert_setting == UNNotificationSetting::Disabled
                || alert_style == UNAlertStyle::None =>
            {
                Permission::Denied
            }
            _ => Permission::Granted,
        }
    }

    fn map_settings(settings: &UNNotificationSettings) -> Permission {
        map_permission(
            settings.authorizationStatus(),
            settings.alertSetting(),
            settings.alertStyle(),
        )
    }

    fn query_permission() -> mpsc::Receiver<Permission> {
        let (tx, rx) = mpsc::channel();
        let handler = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
            let settings = unsafe { settings.as_ref() };
            let _ = tx.send(map_settings(settings));
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .getNotificationSettingsWithCompletionHandler(&handler);
        rx
    }

    fn start_request() -> mpsc::Receiver<()> {
        let (tx, rx) = mpsc::channel();
        let handler = RcBlock::new(move |_granted: Bool, _error: *mut NSError| {
            let _ = tx.send(());
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .requestAuthorizationWithOptions_completionHandler(options(), &handler);
        rx
    }

    const DISPATCH_TIMEOUT: Duration = Duration::from_secs(5);

    fn wait<T>(rx: mpsc::Receiver<T>, timeout: Option<Duration>) -> Option<T> {
        match timeout {
            Some(timeout) => rx.recv_timeout(timeout).ok(),
            None => rx.recv().ok(),
        }
    }

    pub(super) fn permission() -> Permission {
        if !center_available() {
            return Permission::Unsupported;
        }
        wait(query_permission(), None).unwrap_or(Permission::Denied)
    }

    pub(super) fn request_permission() -> Permission {
        if !center_available() {
            return Permission::Unsupported;
        }
        wait(start_request(), None);
        permission()
    }

    fn start_show(
        category: &str,
        session_id: &str,
        title: &str,
        subtitle: &str,
        body: &str,
        sound: bool,
    ) -> mpsc::Receiver<Result<(), String>> {
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(title));
        content.setSubtitle(&NSString::from_str(subtitle));
        content.setBody(&NSString::from_str(body));
        content.setCategoryIdentifier(&NSString::from_str(category));
        if sound {
            content.setSound(Some(&UNNotificationSound::defaultSound()));
        }
        let identifier = NSString::from_str(&request_identifier(session_id));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &identifier,
            &content,
            None,
        );
        let (tx, rx) = mpsc::channel();
        let handler = RcBlock::new(move |error: *mut NSError| {
            let result = match NonNull::new(error) {
                Some(error) => Err(format!("notification rejected: {}", unsafe {
                    error.as_ref()
                })),
                None => Ok(()),
            };
            let _ = tx.send(result);
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .addNotificationRequest_withCompletionHandler(&request, Some(&handler));
        rx
    }

    pub(super) fn show(
        notifications: &Notifications,
        session_id: &str,
        title: &str,
        subtitle: &str,
        body: &str,
        sound: bool,
    ) -> Result<(), String> {
        if !center_available()
            || wait(query_permission(), Some(DISPATCH_TIMEOUT)) != Some(Permission::Granted)
        {
            return Err("notifications are not authorized".into());
        }
        wait(
            start_show(
                notifications.config.category,
                session_id,
                title,
                subtitle,
                body,
                sound,
            ),
            Some(DISPATCH_TIMEOUT),
        )
        .unwrap_or_else(|| Err("notification dispatch timed out".into()))
    }

    pub(super) fn open_settings(bundle_identifier: &str) -> Result<(), String> {
        let url = format!(
            "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id={bundle_identifier}"
        );
        std::process::Command::new("open")
            .arg(url)
            .spawn()
            .map(|_| ())
            .map_err(|err| err.to_string())
    }

    struct DelegateIvars {
        notifications: Notifications,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "MonoCodeNotificationDelegate"]
        #[ivars = DelegateIvars]
        struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}

        unsafe impl UNUserNotificationCenterDelegate for Delegate {
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: &UNUserNotificationCenter,
                _notification: &UNNotification,
                completion: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
            ) {
                completion.call((UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::List
                    | UNNotificationPresentationOptions::Sound,));
            }

            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive(
                &self,
                _center: &UNUserNotificationCenter,
                response: &UNNotificationResponse,
                completion: &block2::DynBlock<dyn Fn()>,
            ) {
                let identifier = response.notification().request().identifier().to_string();
                if let Some(session_id) = session_from_identifier(&identifier) {
                    self.ivars().notifications.handle_click(session_id);
                }
                completion.call(());
            }
        }
    );

    thread_local! {
        static DELEGATE: RefCell<Option<Retained<Delegate>>> = const { RefCell::new(None) };
    }

    pub(super) fn install_delegate(notifications: &Notifications) {
        if MainThreadMarker::new().is_none() || !center_available() {
            return;
        }
        let category_id = notifications.config.category;
        let delegate = Delegate::alloc().set_ivars(DelegateIvars {
            notifications: notifications.clone(),
        });
        let delegate: Retained<Delegate> = unsafe { objc2::msg_send![super(delegate), init] };
        let center = UNUserNotificationCenter::currentNotificationCenter();
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        DELEGATE.with(|slot| *slot.borrow_mut() = Some(delegate));

        let show = UNNotificationAction::actionWithIdentifier_title_options(
            &NSString::from_str(&format!("{category_id}.show")),
            &NSString::from_str("Show"),
            UNNotificationActionOptions::Foreground,
        );
        let category =
            UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
                &NSString::from_str(category_id),
                &NSArray::from_retained_slice(&[show]),
                &NSArray::new(),
                UNNotificationCategoryOptions::empty(),
            );
        center.setNotificationCategories(&NSSet::from_retained_slice(&[category]));
    }

    #[cfg(test)]
    mod tests {
        #![allow(clippy::unwrap_used, reason = "synthetic fixture assertions")]
        use super::*;
        use objc2::runtime::AnyProtocol;
        use objc2::{ClassType, sel};

        #[test]
        fn identifier_round_trips_the_session() {
            let id = request_identifier("549ae7ac");
            assert_eq!(session_from_identifier(&id), Some("549ae7ac"));
            assert_eq!(session_from_identifier("other"), None);
        }

        #[test]
        fn only_an_app_bundle_may_reach_the_center() {
            assert!(in_app_bundle(Path::new(
                "/Applications/Mini.app/Contents/MacOS/mini"
            )));
            assert!(!in_app_bundle(Path::new("/repo/target/debug/mini")));
            assert!(!in_app_bundle(Path::new(
                "/repo/target/debug/deps/mini-1234"
            )));
        }

        #[test]
        fn permission_requires_a_visible_alert_style() {
            assert_eq!(
                map_permission(
                    UNAuthorizationStatus::Authorized,
                    UNNotificationSetting::Enabled,
                    UNAlertStyle::None,
                ),
                Permission::Denied,
            );
            assert_eq!(
                map_permission(
                    UNAuthorizationStatus::Authorized,
                    UNNotificationSetting::Enabled,
                    UNAlertStyle::Banner,
                ),
                Permission::Granted,
            );
        }

        #[test]
        fn wait_reports_what_the_completion_handler_sent() {
            let (tx, rx) = mpsc::channel();
            tx.send(Err::<(), String>("rejected".into())).unwrap();
            let got = wait(rx, None);
            assert_eq!(got, Some(Err("rejected".into())));
        }

        #[test]
        fn wait_gives_up_when_the_completion_handler_never_runs() {
            let (tx, rx) = mpsc::channel::<Result<(), String>>();
            let got = wait(rx, Some(Duration::from_millis(20)));
            assert_eq!(got, None);
            drop(tx);
        }

        #[test]
        fn delegate_registers_protocol_methods() {
            let cls = Delegate::class();
            let proto =
                AnyProtocol::get(c"UNUserNotificationCenterDelegate").expect("protocol loaded");
            assert!(cls.conforms_to(proto));
            assert!(cls.responds_to(sel!(
                userNotificationCenter:willPresentNotification:withCompletionHandler:
            )));
            assert!(cls.responds_to(sel!(
                userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:
            )));
        }
    }
}
