use std::ffi::{c_char, c_int, c_void};
use std::sync::OnceLock;

use gpui::{Pixels, Rgba, Size, Window, WindowBackgroundAppearance, point, px};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBackingStoreType, NSBitmapImageFileType, NSBitmapImageRep,
    NSButton, NSColor, NSColorRenderingIntent, NSColorSpace, NSImage, NSImageScaling, NSImageView,
    NSLayoutAttribute, NSScreen, NSTitlebarSeparatorStyle, NSUserInterfaceItemIdentification,
    NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState,
    NSVisualEffectView, NSWindow, NSWindowButton, NSWindowOrderingMode, NSWindowStyleMask,
};
use objc2_core_graphics::{CGWindowImageOption, CGWindowListOption};
use objc2_foundation::{NSData, NSDictionary, NSPoint, NSRect, NSSize, NSString};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::glass::{BLUR_MAX, BLUR_MIN, Glass, TINT_OPACITY_MIN};
use crate::screenshot::{CaptureError, ScreenshotStage, StageError};
use crate::{ButtonFrame, TrafficLights};

pub(crate) const GLASS_BACKING_ID: &str = "minicode.glass-backing";
const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;

type SetBlurFn = unsafe extern "C" fn(c_int, c_int, c_int) -> c_int;
type ConnectionFn = unsafe extern "C" fn() -> c_int;

#[allow(
    unsafe_code,
    reason = "dlsym from libSystem looks up the private WindowServer blur symbols"
)]
unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

pub(crate) fn enable_glass(window: &mut Window, glass: Glass) {
    window.set_background_appearance(WindowBackgroundAppearance::Transparent);
    let Some(ns_window) = ns_window(window) else {
        return;
    };
    set_glass_backing(&ns_window, true);
    ns_window.setOpaque(false);
    ns_window.setHasShadow(true);
    ns_window.invalidateShadow();
    ns_window.setTitlebarSeparatorStyle(NSTitlebarSeparatorStyle::None);
    ns_window.setBackgroundColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(
        f64::from(glass.tint.r),
        f64::from(glass.tint.g),
        f64::from(glass.tint.b),
        glass.opacity.clamp(TINT_OPACITY_MIN, 1.),
    )));
    set_blur(&ns_window, glass.blur.clamp(BLUR_MIN, BLUR_MAX));
}

pub(crate) fn disable_glass(window: &mut Window, opaque: Rgba) {
    window.set_background_appearance(WindowBackgroundAppearance::Opaque);
    let Some(ns_window) = ns_window(window) else {
        return;
    };
    set_blur(&ns_window, 0);
    set_glass_backing(&ns_window, false);
    ns_window.setOpaque(true);
    ns_window.setBackgroundColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(
        f64::from(opaque.r),
        f64::from(opaque.g),
        f64::from(opaque.b),
        1.,
    )));
}

fn set_glass_backing(ns_window: &NSWindow, enabled: bool) {
    let Some(content) = ns_window.contentView() else {
        return;
    };
    let identifier = NSString::from_str(GLASS_BACKING_ID);
    if let Some(backing) = content
        .subviews()
        .iter()
        .find(|view| view.identifier().as_deref() == Some(&identifier))
    {
        backing.setHidden(!enabled);
        return;
    }
    if !enabled {
        return;
    }
    let backing = NSVisualEffectView::initWithFrame(
        NSVisualEffectView::alloc(ns_window.mtm()),
        content.bounds(),
    );
    backing.setIdentifier(Some(&identifier));
    backing.setMaterial(NSVisualEffectMaterial::UnderWindowBackground);
    backing.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    backing.setState(NSVisualEffectState::Active);
    backing.setAlphaValue(0.01);
    backing.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    content.addSubview_positioned_relativeTo(&backing, NSWindowOrderingMode::Below, None);
}

#[allow(
    unsafe_code,
    reason = "CGSSetWindowBackgroundBlurRadius is private WindowServer API, resolved with dlsym as the Tauri shell does"
)]
fn set_blur(ns_window: &NSWindow, radius: u8) {
    static SET_BLUR: OnceLock<Option<SetBlurFn>> = OnceLock::new();
    static CONNECTION: OnceLock<Option<ConnectionFn>> = OnceLock::new();
    let Some(set_blur) = *SET_BLUR.get_or_init(|| unsafe {
        let symbol = dlsym(RTLD_DEFAULT, c"CGSSetWindowBackgroundBlurRadius".as_ptr());
        (!symbol.is_null()).then(|| std::mem::transmute::<*mut c_void, SetBlurFn>(symbol))
    }) else {
        return;
    };
    let Some(connection) = *CONNECTION.get_or_init(|| unsafe {
        let symbol = dlsym(RTLD_DEFAULT, c"CGSDefaultConnectionForThread".as_ptr());
        let symbol = if symbol.is_null() {
            dlsym(RTLD_DEFAULT, c"CGSMainConnectionID".as_ptr())
        } else {
            symbol
        };
        (!symbol.is_null()).then(|| std::mem::transmute::<*mut c_void, ConnectionFn>(symbol))
    }) else {
        return;
    };
    let number = ns_window.windowNumber();
    if number <= 0 {
        return;
    }
    let Ok(number) = c_int::try_from(number) else {
        return;
    };
    unsafe {
        let connection = connection();
        if connection != 0 {
            set_blur(connection, number, c_int::from(radius));
        }
    }
}

const BUTTON_SIZE: f64 = 14.;
const LEFT_MARGIN: f64 = 12.;
const BUTTON_SPACING: f64 = 6.;
const KINDS: [NSWindowButton; 3] = [
    NSWindowButton::CloseButton,
    NSWindowButton::MiniaturizeButton,
    NSWindowButton::ZoomButton,
];

static APPKIT_BOTTOM_OFFSET: OnceLock<f64> = OnceLock::new();

pub(crate) fn place_traffic_lights(window: &Window, lights: TrafficLights) {
    let Some(ns_window) = ns_window(window) else {
        return;
    };
    match lights {
        TrafficLights::Pinned { strip_height } => {
            let zoom = f64::from(window.content_zoom());
            let left = LEFT_MARGIN * zoom;
            let top = (f64::from(strip_height) * zoom - BUTTON_SIZE) / 2.;
            window.set_traffic_light_position(point(px(left as f32), px(top as f32)));
            pin(&ns_window, left, top, zoom);
        }
        TrafficLights::Inset { x, y } => {
            let Some(bottom) = appkit_bottom_offset(&ns_window) else {
                return;
            };
            let top = (f64::from(y) - bottom).max(0.);
            window.set_traffic_light_position(point(px(x), px(top as f32)));
        }
    }
}

pub(crate) fn traffic_light_frames(window: &Window) -> Vec<ButtonFrame> {
    let Some(ns_window) = ns_window(window) else {
        return Vec::new();
    };
    let height = ns_window.frame().size.height;
    KINDS
        .into_iter()
        .filter_map(|kind| ns_window.standardWindowButton(kind))
        .map(|button| {
            let rect = button.convertRect_toView(button.bounds(), None);
            ButtonFrame {
                left: rect.origin.x,
                top: height - rect.origin.y - rect.size.height,
                width: rect.size.width,
                height: rect.size.height,
            }
        })
        .collect()
}

fn appkit_bottom_offset(ns_window: &NSWindow) -> Option<f64> {
    if let Some(offset) = APPKIT_BOTTOM_OFFSET.get() {
        return Some(*offset);
    }
    let close = ns_window.standardWindowButton(NSWindowButton::CloseButton)?;
    let container = titlebar_container(&close)?;
    let button = close.convertRect_toView(close.bounds(), None);
    let bar = container.convertRect_toView(container.bounds(), None);
    Some(*APPKIT_BOTTOM_OFFSET.get_or_init(|| button.origin.y - bar.origin.y))
}

#[allow(
    unsafe_code,
    reason = "NSView::superview is unsafe in objc2; AppKit returns retained views"
)]
fn titlebar_container(close: &NSButton) -> Option<Retained<NSView>> {
    unsafe { close.superview()?.superview() }
}

#[allow(
    unsafe_code,
    reason = "NSView::superview and NSLayoutConstraint::firstItem are unsafe in objc2; both return retained AppKit objects"
)]
fn pin(ns_window: &NSWindow, left: f64, top: f64, zoom: f64) {
    for (index, kind) in KINDS.into_iter().enumerate() {
        let Some(button) = ns_window.standardWindowButton(kind) else {
            continue;
        };
        let Some(titlebar) = (unsafe { button.superview() }) else {
            continue;
        };
        let x = left + index as f64 * (BUTTON_SIZE + BUTTON_SPACING * zoom);
        if !button.translatesAutoresizingMaskIntoConstraints() {
            let target = Retained::as_ptr(&button).cast::<AnyObject>();
            for constraint in titlebar.constraints().iter() {
                let first = unsafe { constraint.firstItem() };
                if !first.is_some_and(|item| std::ptr::eq(&*item, target)) {
                    continue;
                }
                match constraint.firstAttribute() {
                    NSLayoutAttribute::Leading => constraint.setConstant(x),
                    NSLayoutAttribute::Top => constraint.setConstant(top),
                    _ => {}
                }
            }
            continue;
        }
        button.setTranslatesAutoresizingMaskIntoConstraints(false);
        for constraint in [
            button.widthAnchor().constraintEqualToConstant(BUTTON_SIZE),
            button.heightAnchor().constraintEqualToConstant(BUTTON_SIZE),
            button
                .leadingAnchor()
                .constraintEqualToAnchor_constant(&titlebar.leadingAnchor(), x),
            button
                .topAnchor()
                .constraintEqualToAnchor_constant(&titlebar.topAnchor(), top),
        ] {
            constraint.setActive(true);
        }
    }
}

#[allow(
    unsafe_code,
    reason = "GPUI's AppKit window handle points at its live content view"
)]
pub(crate) fn ns_window(window: &Window) -> Option<Retained<NSWindow>> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return None;
    };
    let view = unsafe { &*appkit.ns_view.as_ptr().cast::<NSView>() };
    view.window()
}

pub(crate) fn stage_screenshot(
    window: &mut Window,
    content: Size<Pixels>,
    scale: f32,
    backdrop_png: &[u8],
) -> Result<ScreenshotStage, StageError> {
    let ns_window = ns_window(window).ok_or(StageError::NoWindow)?;
    let mtm = ns_window.mtm();
    let screen = NSScreen::screens(mtm)
        .firstObject()
        .ok_or(StageError::NoScreen)?;
    let actual = screen.backingScaleFactor();
    if actual != f64::from(scale) {
        return Err(StageError::Scale {
            actual,
            required: scale,
        });
    }
    let screen_frame = screen.frame();
    let width = f64::from(content.width.as_f32());
    let height = f64::from(content.height.as_f32());
    if screen_frame.size.width < width || screen_frame.size.height < height {
        return Err(StageError::ScreenTooSmall {
            screen_width: screen_frame.size.width,
            screen_height: screen_frame.size.height,
            width: content.width.as_f32(),
            height: content.height.as_f32(),
        });
    }
    let content_rect = NSRect::new(
        NSPoint::new(
            screen_frame.origin.x + (screen_frame.size.width - width) / 2.,
            screen_frame.origin.y + (screen_frame.size.height - height) / 2.,
        ),
        NSSize::new(width, height),
    );
    let expected = ns_window.frameRectForContentRect(content_rect);
    ns_window.setIgnoresMouseEvents(true);
    ns_window.orderFrontRegardless();
    ns_window.setFrameTopLeftPoint(NSPoint::new(
        expected.origin.x,
        expected.origin.y + expected.size.height,
    ));
    window.resize(content);
    let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(backdrop_png)).ok_or(
        StageError::Backdrop {
            bytes: backdrop_png.len(),
        },
    )?;
    let backdrop = backdrop_window(mtm, screen_frame, &image);
    backdrop.orderWindow_relativeTo(NSWindowOrderingMode::Below, ns_window.windowNumber());
    Ok(ScreenshotStage { backdrop, expected })
}

pub(crate) fn check_placed(window: &Window, expected: NSRect) -> Result<(), StageError> {
    let placed = ns_window(window).ok_or(StageError::NoWindow)?.frame();
    if placed == expected {
        Ok(())
    } else {
        Err(StageError::Placed {
            expected: rect_parts(expected),
            actual: rect_parts(placed),
        })
    }
}

fn rect_parts(rect: NSRect) -> [f64; 4] {
    [
        rect.origin.x,
        rect.origin.y,
        rect.size.width,
        rect.size.height,
    ]
}

#[allow(
    unsafe_code,
    reason = "a window made here must not release itself on close, since ScreenshotStage owns it"
)]
fn backdrop_window(mtm: MainThreadMarker, frame: NSRect, image: &NSImage) -> Retained<NSWindow> {
    let backdrop = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { backdrop.setReleasedWhenClosed(false) };
    let view = NSImageView::initWithFrame(
        NSImageView::alloc(mtm),
        NSRect::new(NSPoint::new(0., 0.), frame.size),
    );
    view.setImage(Some(image));
    view.setImageScaling(NSImageScaling::ScaleAxesIndependently);
    backdrop.setContentView(Some(&view));
    backdrop.setOpaque(true);
    backdrop.setIgnoresMouseEvents(true);
    backdrop
}

const WINDOW_SERVER_ROUNDING: f64 = 0.5;

#[allow(
    unsafe_code,
    reason = "CGWindowListCopyWindowInfo returns a CFArray of CFDictionary, toll-free bridged to NSArray and NSDictionary; every lookup checks for nil first"
)]
fn window_server_bounds(number: u32) -> Option<NSRect> {
    let list = objc2_core_graphics::CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionIncludingWindow,
        number,
    )?;
    let list = std::ptr::from_ref(&*list).cast::<AnyObject>().cast_mut();
    let info: *mut AnyObject = unsafe { objc2::msg_send![list, firstObject] };
    if info.is_null() {
        return None;
    }
    let lookup = |object: *mut AnyObject, key: &str| -> *mut AnyObject {
        let key = NSString::from_str(key);
        unsafe { objc2::msg_send![object, objectForKey: &*key] }
    };
    let onscreen = lookup(info, "kCGWindowIsOnscreen");
    if onscreen.is_null() || !unsafe { objc2::msg_send![onscreen, boolValue] } {
        return None;
    }
    let bounds = lookup(info, "kCGWindowBounds");
    if bounds.is_null() {
        return None;
    }
    let mut parts = [0.; 4];
    for (part, key) in parts.iter_mut().zip(["X", "Y", "Width", "Height"]) {
        let value = lookup(bounds, key);
        if value.is_null() {
            return None;
        }
        *part = unsafe { objc2::msg_send![value, doubleValue] };
    }
    Some(NSRect::new(
        NSPoint::new(parts[0], parts[1]),
        NSSize::new(parts[2], parts[3]),
    ))
}

fn shown_where_placed(expected: [f64; 4], shown: Option<[f64; 4]>) -> bool {
    shown.is_some_and(|shown| {
        shown
            .iter()
            .zip(expected)
            .all(|(shown, expected)| (shown - expected).abs() <= WINDOW_SERVER_ROUNDING)
    })
}

fn ensure_shown_at(number: u32, window_number: isize, rect: NSRect) -> Result<(), CaptureError> {
    let expected = rect_parts(rect);
    let shown = window_server_bounds(number).map(rect_parts);
    if shown_where_placed(expected, shown) {
        Ok(())
    } else {
        Err(CaptureError::Shown {
            window_number,
            expected,
            shown,
        })
    }
}

#[allow(
    deprecated,
    reason = "CGWindowListCreateImage captures this process's own windows without Screen Recording permission, as the baseline harness does; ScreenCaptureKit needs that permission"
)]
pub(crate) fn capture_png(window: &Window) -> Result<Vec<u8>, CaptureError> {
    let ns_window = ns_window(window).ok_or(CaptureError::NoWindow)?;
    let window_number = ns_window.windowNumber();
    let screen = NSScreen::screens(ns_window.mtm())
        .firstObject()
        .ok_or(CaptureError::NoWindow)?;
    let frame = ns_window.frame();
    let rect = NSRect::new(
        NSPoint::new(
            frame.origin.x,
            screen.frame().size.height + screen.frame().origin.y
                - frame.origin.y
                - frame.size.height,
        ),
        frame.size,
    );
    let number =
        u32::try_from(window_number).map_err(|_| CaptureError::NoImage { window_number })?;
    ensure_shown_at(number, window_number, rect)?;
    let image = objc2_core_graphics::CGWindowListCreateImage(
        rect,
        CGWindowListOption::OptionOnScreenBelowWindow | CGWindowListOption::OptionIncludingWindow,
        number,
        CGWindowImageOption::BestResolution,
    )
    .ok_or(CaptureError::NoImage { window_number })?;
    ensure_shown_at(number, window_number, rect)?;
    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
    srgb_png(&bitmap).ok_or(CaptureError::Encode { window_number })
}

fn to_srgb(bitmap: &NSBitmapImageRep) -> Option<Retained<NSBitmapImageRep>> {
    bitmap.bitmapImageRepByConvertingToColorSpace_renderingIntent(
        &NSColorSpace::sRGBColorSpace(),
        NSColorRenderingIntent::Default,
    )
}

#[allow(
    unsafe_code,
    reason = "an empty properties dictionary is the documented default for PNG"
)]
pub(crate) fn srgb_png(bitmap: &NSBitmapImageRep) -> Option<Vec<u8>> {
    let srgb = to_srgb(bitmap)?;
    let png = unsafe {
        srgb.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    };
    png.map(|data| data.to_vec())
}

pub(crate) fn copy_file_to_pasteboard(path: &std::path::Path) -> Result<(), String> {
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{NSPasteboard, NSPasteboardWriting};
    use objc2_foundation::{NSArray, NSURL};

    let path = path
        .to_str()
        .ok_or_else(|| "The file path is not valid UTF-8".to_owned())?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    let object = ProtocolObject::<dyn NSPasteboardWriting>::from_retained(url);
    let objects = NSArray::from_retained_slice(&[object]);
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    if pasteboard.writeObjects(&objects) {
        Ok(())
    } else {
        Err("macOS refused to copy the file to the clipboard".into())
    }
}

#[allow(
    unsafe_code,
    reason = "NSWorkspace's sharedWorkspace and accessibilityDisplayShouldReduceMotion take no arguments and return an object and a BOOL"
)]
pub(crate) fn reduce_motion() -> bool {
    let Some(workspace) = objc2::runtime::AnyClass::get(c"NSWorkspace") else {
        return false;
    };
    let shared: *mut AnyObject = unsafe { objc2::msg_send![workspace, sharedWorkspace] };
    if shared.is_null() {
        return false;
    }
    unsafe { objc2::msg_send![shared, accessibilityDisplayShouldReduceMotion] }
}

#[allow(
    unsafe_code,
    reason = "NSWorkspace's URLForApplicationToOpenURL: resolves the default web browser registered for https URLs"
)]
pub(crate) fn default_browser_app() -> Option<std::path::PathBuf> {
    use objc2_foundation::NSURL;

    let workspace = objc2::runtime::AnyClass::get(c"NSWorkspace")?;
    let shared: *mut AnyObject = unsafe { objc2::msg_send![workspace, sharedWorkspace] };
    if shared.is_null() {
        return None;
    }
    let probe = NSURL::URLWithString(&NSString::from_str("https://example.com"))?;
    let app_url: Option<Retained<NSURL>> =
        unsafe { objc2::msg_send![shared, URLForApplicationToOpenURL: &*probe] };
    let app_url = app_url?;
    let path = app_url.path()?;
    let path = std::path::PathBuf::from(path.to_string());
    path.is_dir().then_some(path)
}

#[allow(
    unsafe_code,
    reason = "objc2-app-kit's NSApplication bindings are not enabled; About is one AppKit message as Tauri's .about() sends"
)]
pub(crate) fn show_about_panel() {
    let app: *mut AnyObject =
        unsafe { objc2::msg_send![objc2::class!(NSApplication), sharedApplication] };
    if app.is_null() {
        return;
    }
    let nothing: *const AnyObject = std::ptr::null();
    let _: () = unsafe { objc2::msg_send![app, orderFrontStandardAboutPanel: nothing] };
}

#[cfg(test)]
mod tests {
    use objc2_app_kit::NSBitmapImageRep;
    use objc2_foundation::NSData;

    use super::{shown_where_placed, srgb_png, to_srgb};

    const DISPLAY_P3_FIXTURE: &[u8] = include_bytes!("../tests/fixtures/display-p3-3ef0b1.png");
    const SRGB_3EF0B1: [f64; 3] = [62., 240., 177.];

    fn channels(bitmap: &NSBitmapImageRep) -> [f64; 3] {
        let color = bitmap.colorAtX_y(0, 0).expect("the fixture has one pixel");
        [
            color.redComponent(),
            color.greenComponent(),
            color.blueComponent(),
        ]
        .map(|channel| (channel * 255.).round())
    }

    #[test]
    fn a_display_p3_capture_is_written_as_srgb() {
        let capture = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(DISPLAY_P3_FIXTURE))
            .expect("the fixture decodes");
        assert_eq!(
            channels(&capture),
            [122., 237., 181.],
            "the capture holds Display P3 values"
        );
        let converted = to_srgb(&capture).expect("converts to sRGB");
        let srgb = channels(&converted);
        for (actual, expected) in srgb.iter().zip(SRGB_3EF0B1) {
            assert!(
                (actual - expected).abs() <= 1.,
                "{srgb:?} is not within one level of {SRGB_3EF0B1:?}"
            );
        }
        let png = srgb_png(&capture).expect("encodes");
        let written =
            NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(&png)).expect("decodes");
        assert_eq!(channels(&written), srgb);
    }

    #[test]
    fn a_capture_counts_as_placed_only_where_the_window_server_shows_the_window() {
        let placed = [36., 41., 1440., 900.];
        assert!(shown_where_placed(placed, Some(placed)));
        assert!(shown_where_placed(placed, Some([36.5, 41., 1440., 899.5])));
        assert!(
            !shown_where_placed(placed, Some([818., 68., 655., 410.])),
            "a window the window server scaled to 0.45 while AppKit kept its frame"
        );
        assert!(!shown_where_placed(placed, Some([37., 41., 1440., 900.])));
        assert!(!shown_where_placed(placed, None), "an off-screen window");
    }
}
