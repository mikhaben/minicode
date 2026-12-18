use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Once;

use crate::hotkey::{Chord, HotkeyError};

type OsStatus = i32;
type EventTargetRef = *mut c_void;
type EventRef = *mut c_void;
type EventHandlerCallRef = *mut c_void;
type EventHandlerRef = *mut c_void;
type EventHotKeyRef = *mut c_void;
type EventHandler = extern "C" fn(EventHandlerCallRef, EventRef, *mut c_void) -> OsStatus;

#[repr(C)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct EventHotKeyId {
    signature: u32,
    id: u32,
}

const KEYBOARD_CLASS: u32 = u32::from_be_bytes(*b"keyb");
const HOT_KEY_PRESSED: u32 = 5;
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
const HOT_KEY_ID_TYPE: u32 = u32::from_be_bytes(*b"hkid");
const SIGNATURE: u32 = u32::from_be_bytes(*b"mncd");
const NO_ERR: OsStatus = 0;

#[allow(
    unsafe_code,
    reason = "Carbon's hot key API is the macOS call for an OS-wide shortcut; global-hotkey uses the same"
)]
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> EventTargetRef;
    fn InstallEventHandler(
        target: EventTargetRef,
        handler: EventHandler,
        count: u32,
        types: *const EventTypeSpec,
        user_data: *mut c_void,
        out: *mut EventHandlerRef,
    ) -> OsStatus;
    fn RegisterEventHotKey(
        key_code: u32,
        modifiers: u32,
        id: EventHotKeyId,
        target: EventTargetRef,
        options: u32,
        out: *mut EventHotKeyRef,
    ) -> OsStatus;
    fn UnregisterEventHotKey(hot_key: EventHotKeyRef) -> OsStatus;
    fn GetEventParameter(
        event: EventRef,
        name: u32,
        desired_type: u32,
        actual_type: *mut u32,
        size: usize,
        actual_size: *mut usize,
        data: *mut c_void,
    ) -> OsStatus;
}

thread_local! {
    static HANDLERS: RefCell<HashMap<u32, Box<dyn Fn()>>> = RefCell::new(HashMap::new());
    static NEXT_ID: RefCell<u32> = const { RefCell::new(1) };
}

static INSTALL: Once = Once::new();

#[allow(
    unsafe_code,
    reason = "Carbon hands the pressed hot key's id through GetEventParameter"
)]
extern "C" fn on_hot_key(_: EventHandlerCallRef, event: EventRef, _: *mut c_void) -> OsStatus {
    let mut pressed = EventHotKeyId::default();
    let status = unsafe {
        GetEventParameter(
            event,
            DIRECT_OBJECT,
            HOT_KEY_ID_TYPE,
            std::ptr::null_mut(),
            size_of::<EventHotKeyId>(),
            std::ptr::null_mut(),
            (&raw mut pressed).cast(),
        )
    };
    if status != NO_ERR || pressed.signature != SIGNATURE {
        return status;
    }
    HANDLERS.with(|handlers| {
        if let Some(handler) = handlers.borrow().get(&pressed.id) {
            handler();
        }
    });
    NO_ERR
}

pub(crate) struct Registration {
    id: u32,
    hot_key: EventHotKeyRef,
}

#[allow(
    unsafe_code,
    reason = "Carbon registers the hot key on the application event target"
)]
pub(crate) fn register(
    shortcut: &str,
    chord: Chord,
    on_press: Box<dyn Fn()>,
) -> Result<Registration, HotkeyError> {
    INSTALL.call_once(|| {
        let spec = EventTypeSpec {
            event_class: KEYBOARD_CLASS,
            event_kind: HOT_KEY_PRESSED,
        };
        unsafe {
            InstallEventHandler(
                GetApplicationEventTarget(),
                on_hot_key,
                1,
                &spec,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
        }
    });
    let id = NEXT_ID.with(|next| {
        let mut next = next.borrow_mut();
        let id = *next;
        *next += 1;
        id
    });
    let mut hot_key: EventHotKeyRef = std::ptr::null_mut();
    let status = unsafe {
        RegisterEventHotKey(
            chord.key_code,
            chord.modifiers,
            EventHotKeyId {
                signature: SIGNATURE,
                id,
            },
            GetApplicationEventTarget(),
            0,
            &mut hot_key,
        )
    };
    if status != NO_ERR {
        return Err(HotkeyError::Refused {
            shortcut: shortcut.to_owned(),
            status,
        });
    }
    HANDLERS.with(|handlers| handlers.borrow_mut().insert(id, on_press));
    Ok(Registration { id, hot_key })
}

impl Drop for Registration {
    #[allow(
        unsafe_code,
        reason = "Carbon releases the hot key this registration made"
    )]
    fn drop(&mut self) {
        unsafe {
            UnregisterEventHotKey(self.hot_key);
        }
        HANDLERS.with(|handlers| handlers.borrow_mut().remove(&self.id));
    }
}
