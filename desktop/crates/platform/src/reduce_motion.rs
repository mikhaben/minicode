use std::sync::Once;

use futures::future::BoxFuture;
use gpui::App;

pub const ANIMATIONS_NAMESPACE: &str = "org.gnome.desktop.interface";
pub const ANIMATIONS_KEY: &str = "enable-animations";

pub trait SettingsPortal: Send + 'static {
    fn read_bool(&self, namespace: &str, key: &str) -> BoxFuture<'static, Result<bool, String>>;
}

static UNREADABLE: Once = Once::new();

pub fn portal_reduce_motion(
    portal: &impl SettingsPortal,
) -> impl Future<Output = bool> + Send + 'static {
    let read = portal.read_bool(ANIMATIONS_NAMESPACE, ANIMATIONS_KEY);
    async move {
        match read.await {
            Ok(enabled) => !enabled,
            Err(error) => {
                UNREADABLE.call_once(|| {
                    eprintln!(
                        "reduced motion: cannot read {ANIMATIONS_NAMESPACE} {ANIMATIONS_KEY} from the settings portal ({error}); animations stay on until the desktop answers"
                    );
                });
                false
            }
        }
    }
}

pub fn follow_portal(portal: impl SettingsPortal, cx: &mut App) {
    let read = cx
        .background_executor()
        .spawn(portal_reduce_motion(&portal));
    cx.spawn(async move |cx| {
        let reduced = read.await;
        cx.update(|cx| cx.set_reduce_motion(reduced));
    })
    .detach();
}

#[cfg(target_os = "linux")]
pub struct DesktopPortal;

#[cfg(target_os = "linux")]
impl SettingsPortal for DesktopPortal {
    fn read_bool(&self, namespace: &str, key: &str) -> BoxFuture<'static, Result<bool, String>> {
        let (namespace, key) = (namespace.to_owned(), key.to_owned());
        Box::pin(async move {
            let settings = ashpd::desktop::settings::Settings::new()
                .await
                .map_err(|error| error.to_string())?;
            settings
                .read::<bool>(&namespace, &key)
                .await
                .map_err(|error| error.to_string())
        })
    }
}

pub fn refresh_reduce_motion(cx: &mut App) {
    #[cfg(target_os = "macos")]
    cx.set_reduce_motion(crate::macos::reduce_motion());
    #[cfg(target_os = "linux")]
    follow_portal(DesktopPortal, cx);
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    struct Fake(Result<bool, String>);

    impl SettingsPortal for Fake {
        fn read_bool(
            &self,
            namespace: &str,
            key: &str,
        ) -> BoxFuture<'static, Result<bool, String>> {
            assert_eq!((namespace, key), (ANIMATIONS_NAMESPACE, ANIMATIONS_KEY));
            let answer = self.0.clone();
            Box::pin(async move { answer })
        }
    }

    #[test]
    fn animations_turned_off_on_the_desktop_mean_reduced_motion() {
        let read = |answer| futures::executor::block_on(portal_reduce_motion(&Fake(answer)));
        assert!(read(Ok(false)));
        assert!(!read(Ok(true)));
        assert!(!read(Err(
            "org.freedesktop.portal.Desktop is not running".into()
        )));
    }

    #[gpui::test]
    fn the_portals_answer_reaches_the_apps_reduced_motion(cx: &mut TestAppContext) {
        cx.update(|cx| follow_portal(Fake(Ok(false)), cx));
        cx.run_until_parked();
        assert!(cx.update(|cx| cx.reduce_motion()));
        cx.update(|cx| follow_portal(Fake(Ok(true)), cx));
        cx.run_until_parked();
        assert!(!cx.update(|cx| cx.reduce_motion()));
    }
}
