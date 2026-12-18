use std::ffi::{c_char, c_void};

use block2::{Block, RcBlock};
use futures::channel::mpsc::UnboundedSender;
use gpui::Subscription;

use super::Signal;

const NW_PATH_STATUS_SATISFIED: i32 = 1;
const NW_PATH_STATUS_UNSATISFIED: i32 = 2;

#[link(name = "Network", kind = "framework")]
unsafe extern "C" {
    fn nw_path_monitor_create() -> *mut c_void;
    fn nw_path_monitor_set_update_handler(
        monitor: *mut c_void,
        handler: &Block<dyn Fn(*mut c_void)>,
    );
    fn nw_path_monitor_set_queue(monitor: *mut c_void, queue: *mut c_void);
    fn nw_path_monitor_start(monitor: *mut c_void);
    fn nw_path_monitor_cancel(monitor: *mut c_void);
    fn nw_path_get_status(path: *mut c_void) -> i32;
}

unsafe extern "C" {
    fn dispatch_queue_create(label: *const c_char, attr: *mut c_void) -> *mut c_void;
    fn dispatch_release(object: *mut c_void);
}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_release(object: *mut c_void);
}

struct Monitor {
    monitor: *mut c_void,
    queue: *mut c_void,
}

impl Drop for Monitor {
    fn drop(&mut self) {
        unsafe {
            nw_path_monitor_cancel(self.monitor);
            objc_release(self.monitor);
            dispatch_release(self.queue);
        }
    }
}

pub(super) fn subscribe(sender: UnboundedSender<Signal>) -> Result<Subscription, String> {
    unsafe {
        let monitor = nw_path_monitor_create();
        if monitor.is_null() {
            return Err("Cannot monitor network return: nw_path_monitor_create failed".into());
        }
        let queue = dispatch_queue_create(c"minicode.network-path".as_ptr(), std::ptr::null_mut());
        if queue.is_null() {
            objc_release(monitor);
            return Err("Cannot monitor network return: dispatch_queue_create failed".into());
        }
        let handler = RcBlock::new(move |path: *mut c_void| {
            let online = match nw_path_get_status(path) {
                NW_PATH_STATUS_SATISFIED => true,
                NW_PATH_STATUS_UNSATISFIED => false,
                _ => return,
            };
            let _ = sender.unbounded_send(Signal::Network(online));
        });
        nw_path_monitor_set_update_handler(monitor, &handler);
        nw_path_monitor_set_queue(monitor, queue);
        nw_path_monitor_start(monitor);
        let monitor = Monitor { monitor, queue };
        Ok(Subscription::new(move || drop(monitor)))
    }
}
