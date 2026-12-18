use gpui::{Pixels, Size, Window};
use objc2::runtime::AnyObject;
use objc2::runtime::NSObjectProtocol;
use objc2::{ClassType, MainThreadMarker, class, msg_send};
use objc2_app_kit::{NSScreen, NSView, NSVisualEffectView};
use objc2_foundation::{NSPoint, NSString};

const SCREEN_NUMBER: &str = "NSScreenNumber";

pub(crate) fn fit_keeping_top(window: &mut Window, size: Size<Pixels>) {
    let Some(ns_window) = crate::macos::ns_window(window) else {
        window.resize(size);
        return;
    };
    let mut frame = ns_window.frame();
    let height = f64::from(size.height.as_f32());
    frame.origin.y += frame.size.height - height;
    frame.size.width = f64::from(size.width.as_f32());
    frame.size.height = height;
    ns_window.setFrame_display(frame, false);
    ns_window.invalidateShadow();
}

pub(crate) fn round_backdrop(window: &Window, radius: Pixels) {
    let Some(ns_window) = crate::macos::ns_window(window) else {
        return;
    };
    let Some(content) = ns_window.contentView() else {
        return;
    };
    for view in content.subviews().iter() {
        if view.isKindOfClass(NSVisualEffectView::class()) {
            view.setWantsLayer(true);
            round_layer(&view, f64::from(radius.as_f32()));
        }
    }
    ns_window.invalidateShadow();
}

#[allow(
    unsafe_code,
    reason = "CALayer's cornerRadius and masksToBounds are reached by message; objc2-quartz-core is not a dependency"
)]
fn round_layer(view: &NSView, radius: f64) {
    unsafe {
        let layer: *mut AnyObject = msg_send![view, layer];
        let Some(layer) = layer.as_ref() else {
            return;
        };
        let _: () = msg_send![layer, setCornerRadius: radius];
        let _: () = msg_send![layer, setMasksToBounds: true];
    }
}

#[allow(
    unsafe_code,
    reason = "NSEvent's mouseLocation and NSScreen's deviceDescription number are reached by message; objc2-app-kit's NSEvent and NSValue features are not enabled"
)]
pub(crate) fn pointer_display() -> Option<u32> {
    let mtm = MainThreadMarker::new()?;
    let pointer: NSPoint = unsafe { msg_send![class!(NSEvent), mouseLocation] };
    let screens = NSScreen::screens(mtm);
    let screen = screens.iter().find(|screen| {
        let frame = screen.frame();
        pointer.x >= frame.origin.x
            && pointer.x < frame.origin.x + frame.size.width
            && pointer.y >= frame.origin.y
            && pointer.y < frame.origin.y + frame.size.height
    })?;
    unsafe {
        let description: *mut AnyObject = msg_send![&*screen, deviceDescription];
        let key = NSString::from_str(SCREEN_NUMBER);
        let number: *mut AnyObject = msg_send![description.as_ref()?, objectForKey: &*key];
        let number: usize = msg_send![number.as_ref()?, unsignedIntegerValue];
        u32::try_from(number).ok()
    }
}
