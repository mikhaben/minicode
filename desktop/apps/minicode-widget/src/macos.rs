use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char};

use futures::channel::mpsc;
use gpui::App;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{MainThreadMarker, msg_send};
use objc2_app_kit::NSScreen;
use objc2_foundation::NSString;

const SCREEN_NUMBER: &str = "NSScreenNumber";
const LOGIN_ITEM_ENABLED: isize = 1;

#[allow(
    unsafe_code,
    reason = "The linked Swift module owns its AppKit panel on the main thread"
)]
unsafe extern "C" {
    fn mcw_present(json: *const c_char, send: extern "C" fn(*const c_char)) -> i32;
    fn mcw_close();
}

thread_local! {
    static ACTIONS: RefCell<Option<mpsc::UnboundedSender<String>>> = const { RefCell::new(None) };
}

pub fn listen() -> mpsc::UnboundedReceiver<String> {
    let (send, receive) = mpsc::unbounded();
    ACTIONS.replace(Some(send));
    receive
}

#[allow(
    unsafe_code,
    reason = "Swift borrows a NUL-terminated UTF-8 action for this synchronous callback"
)]
extern "C" fn send(action: *const c_char) {
    let action = unsafe { CStr::from_ptr(action) }
        .to_string_lossy()
        .into_owned();
    ACTIONS.with_borrow(|sender| {
        if let Some(sender) = sender {
            let _ = sender.unbounded_send(action);
        }
    });
}

#[allow(
    unsafe_code,
    reason = "Swift decodes the JSON before returning to the main event loop"
)]
pub fn present(snapshot: &str) -> bool {
    let json = CString::new(snapshot).expect("JSON escapes NUL bytes");
    unsafe { mcw_present(json.as_ptr(), send) == 0 }
}

#[allow(
    unsafe_code,
    reason = "Quit runs on the main thread before GPUI tears down its event loop"
)]
pub fn close() {
    ACTIONS.take();
    unsafe { mcw_close() }
}

pub fn displays(cx: &App) -> Vec<(String, String)> {
    let Some(mtm) = MainThreadMarker::new() else {
        return Vec::new();
    };
    let screens = NSScreen::screens(mtm);
    cx.displays()
        .into_iter()
        .filter_map(|display| {
            let number = u64::from(display.id()) as u32;
            let screen = screens
                .iter()
                .find(|screen| screen_number(screen) == Some(number))?;
            Some((
                display.uuid().ok()?.to_string().to_uppercase(),
                screen.localizedName().to_string(),
            ))
        })
        .collect()
}

#[allow(
    unsafe_code,
    reason = "NSScreen's deviceDescription number is reached by message; objc2-app-kit's NSValue feature is not enabled"
)]
fn screen_number(screen: &NSScreen) -> Option<u32> {
    unsafe {
        let description: *mut AnyObject = msg_send![screen, deviceDescription];
        let key = NSString::from_str(SCREEN_NUMBER);
        let number: *mut AnyObject = msg_send![description.as_ref()?, objectForKey: &*key];
        let number: usize = msg_send![number.as_ref()?, unsignedIntegerValue];
        u32::try_from(number).ok()
    }
}

#[allow(
    unsafe_code,
    reason = "an empty extern block links ServiceManagement so SMAppService resolves at run time"
)]
#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

#[allow(
    unsafe_code,
    reason = "SMAppService has no objc2 binding in the workspace; it is reached by message"
)]
fn main_app_service() -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"SMAppService")?;
    unsafe { msg_send![class, mainAppService] }
}

#[allow(unsafe_code, reason = "SMAppService's status is reached by message")]
pub fn login_item_enabled() -> bool {
    main_app_service().is_some_and(|service| {
        let status: isize = unsafe { msg_send![&*service, status] };
        status == LOGIN_ITEM_ENABLED
    })
}

#[allow(
    unsafe_code,
    reason = "SMAppService's register and unregister are reached by message with an NSError out-pointer"
)]
pub fn set_login_item(on: bool) -> bool {
    let Some(service) = main_app_service() else {
        return false;
    };
    let mut error: *mut AnyObject = std::ptr::null_mut();
    let out: *mut *mut AnyObject = &mut error;
    let done: bool = unsafe {
        if on {
            msg_send![&*service, registerAndReturnError: out]
        } else {
            msg_send![&*service, unregisterAndReturnError: out]
        }
    };
    done
}
