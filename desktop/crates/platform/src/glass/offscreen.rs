use gpui::Window;

pub fn park(window: &Window) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    return macos::park(window);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        Err("parking a window off every display needs macOS's window server".into())
    }
}

pub fn capture(window: &Window) -> Result<Vec<u8>, String> {
    #[cfg(target_os = "macos")]
    return macos::capture(window);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        Err("capturing a window alone needs macOS's window server".into())
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use gpui::Window;
    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2::{AnyThread, MainThreadOnly};
    use objc2_app_kit::{NSBitmapImageRep, NSScreen, NSWindow};
    use objc2_core_graphics::{CGWindowImageOption, CGWindowListOption};
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    use crate::macos::{ns_window, srgb_png};

    const PARKED_AT: NSPoint = NSPoint::new(-20000., -20000.);

    extern "C-unwind" fn keep_frame(
        _: *mut AnyObject,
        _: Sel,
        frame: NSRect,
        _: *mut AnyObject,
    ) -> NSRect {
        frame
    }

    #[allow(
        unsafe_code,
        reason = "AppKit pulls titled windows back onto a display through constrainFrameRect:toScreen:; replacing it on the window's own class lets a measurement window stay off every display"
    )]
    fn keep_frames(ns_window: &NSWindow) {
        let keep: extern "C-unwind" fn(*mut AnyObject, Sel, NSRect, *mut AnyObject) -> NSRect =
            keep_frame;
        unsafe {
            let class = objc2::ffi::object_getClass(std::ptr::from_ref(ns_window).cast())
                .cast_mut()
                .cast::<AnyClass>();
            let imp = std::mem::transmute::<
                extern "C-unwind" fn(*mut AnyObject, Sel, NSRect, *mut AnyObject) -> NSRect,
                Imp,
            >(keep);
            objc2::ffi::class_replaceMethod(
                class,
                objc2::sel!(constrainFrameRect:toScreen:),
                imp,
                c"{CGRect={CGPoint=dd}{CGSize=dd}}@:{CGRect={CGPoint=dd}{CGSize=dd}}@".as_ptr(),
            );
        }
    }

    fn on_a_display(ns_window: &NSWindow) -> Option<NSRect> {
        let frame = ns_window.frame();
        NSScreen::screens(ns_window.mtm())
            .iter()
            .map(|screen| screen.frame())
            .find(|screen| {
                frame.origin.x < screen.origin.x + screen.size.width
                    && screen.origin.x < frame.origin.x + frame.size.width
                    && frame.origin.y < screen.origin.y + screen.size.height
                    && screen.origin.y < frame.origin.y + frame.size.height
            })
    }

    pub(super) fn park(window: &Window) -> Result<(), String> {
        let ns_window = ns_window(window).ok_or("the window has no AppKit window")?;
        if ns_window.isVisible() {
            return Err(
                "park takes a window opened with show: false; this one is already on a display"
                    .into(),
            );
        }
        ns_window.setAlphaValue(0.);
        ns_window.setIgnoresMouseEvents(true);
        keep_frames(&ns_window);
        ns_window.orderFrontRegardless();
        ns_window.setFrameOrigin(PARKED_AT);
        if let Some(screen) = on_a_display(&ns_window) {
            ns_window.orderOut(None);
            return Err(format!(
                "AppKit kept the window at {:?}, which overlaps the display at {screen:?}; it was hidden at alpha 0",
                ns_window.frame()
            ));
        }
        ns_window.setAlphaValue(1.);
        Ok(())
    }

    #[allow(
        deprecated,
        reason = "CGWindowListCreateImage captures this process's own window without Screen Recording permission; ScreenCaptureKit needs that permission"
    )]
    pub(super) fn capture(window: &Window) -> Result<Vec<u8>, String> {
        let ns_window = ns_window(window).ok_or("the window has no AppKit window")?;
        if let Some(screen) = on_a_display(&ns_window) {
            return Err(format!(
                "the window at {:?} overlaps the display at {screen:?}; only a parked window is captured",
                ns_window.frame()
            ));
        }
        let number = u32::try_from(ns_window.windowNumber()).map_err(|_| {
            format!(
                "window number {} is not a window server id",
                ns_window.windowNumber()
            )
        })?;
        let image = objc2_core_graphics::CGWindowListCreateImage(
            NSRect::new(
                NSPoint::new(f64::INFINITY, f64::INFINITY),
                NSSize::new(0., 0.),
            ),
            CGWindowListOption::OptionIncludingWindow,
            number,
            CGWindowImageOption::BestResolution | CGWindowImageOption::BoundsIgnoreFraming,
        )
        .ok_or_else(|| format!("CGWindowListCreateImage returned no image for window {number}"))?;
        let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
        srgb_png(&bitmap)
            .ok_or_else(|| format!("cannot encode window {number}'s capture as sRGB PNG"))
    }
}
