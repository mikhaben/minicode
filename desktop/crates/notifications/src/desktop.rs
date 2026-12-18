use std::sync::Arc;

use futures::channel::mpsc;
use minicode_desktop_notifications::{NotificationConfig, Notifications};
use minicode_protocol::Namespace;

use crate::Permission;
use crate::machines::{Banner, Notifier};

pub struct DesktopNotifier(Notifications);

fn permission_of(permission: minicode_desktop_notifications::Permission) -> Permission {
    match permission {
        minicode_desktop_notifications::Permission::Prompt => Permission::Prompt,
        minicode_desktop_notifications::Permission::Granted => Permission::Granted,
        minicode_desktop_notifications::Permission::Denied => Permission::Denied,
        minicode_desktop_notifications::Permission::Unsupported => Permission::Unsupported,
    }
}

impl DesktopNotifier {
    pub fn start(config: NotificationConfig) -> (Arc<dyn Notifier>, mpsc::UnboundedReceiver<()>) {
        let (clicks, received) = mpsc::unbounded();
        let notifications = Notifications::new(
            config,
            Arc::new(move |event, _| {
                if event == config.backend_click_event {
                    let _ = clicks.unbounded_send(());
                }
            }),
        );
        #[cfg(target_os = "macos")]
        notifications.install_delegate();
        (Arc::new(DesktopNotifier(notifications)), received)
    }
}

impl Notifier for DesktopNotifier {
    fn permission(&self) -> Permission {
        permission_of(self.0.permission())
    }

    fn request_permission(&self) -> Permission {
        permission_of(self.0.request_permission())
    }

    fn show(&self, banner: &Banner) -> Result<(), String> {
        self.0.show(
            &banner.identifier,
            &banner.title,
            &banner.subtitle,
            &banner.body,
            banner.sound,
        )
    }

    fn take_open(&self, namespace: Namespace) -> Result<Vec<String>, String> {
        minicode_desktop_notifications::take_backend_open(namespace.as_str())
    }
}

pub struct SilentNotifier;

impl Notifier for SilentNotifier {
    fn permission(&self) -> Permission {
        Permission::Unsupported
    }

    fn request_permission(&self) -> Permission {
        Permission::Unsupported
    }

    fn show(&self, _: &Banner) -> Result<(), String> {
        Ok(())
    }

    fn take_open(&self, _: Namespace) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}
