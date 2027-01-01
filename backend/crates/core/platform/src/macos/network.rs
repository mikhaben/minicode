use std::collections::HashSet;
use std::ffi::{CStr, c_void};
use std::io;
use std::net::Ipv4Addr;
use std::ptr::{self, NonNull};

use objc2_core_foundation::{CFRetained, CFString};

use crate::lan::InterfaceAddress;

#[link(name = "SystemConfiguration", kind = "framework")]
unsafe extern "C" {
    fn SCDynamicStoreCopyLocalHostName(store: *const c_void) -> *mut CFString;
}

pub(crate) fn bonjour_label() -> Option<String> {
    let name = NonNull::new(unsafe { SCDynamicStoreCopyLocalHostName(ptr::null()) })?;
    Some(unsafe { CFRetained::from_raw(name) }.to_string())
}

const IFT_ETHER: libc::c_uchar = 0x6;

struct List(*mut libc::ifaddrs);

impl Drop for List {
    fn drop(&mut self) {
        unsafe { libc::freeifaddrs(self.0) };
    }
}

pub(crate) fn interface_addresses() -> io::Result<Vec<InterfaceAddress>> {
    let mut head = ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let list = List(head);
    let mut ethernet = HashSet::new();
    let mut addresses = Vec::new();
    let mut next = list.0;
    while let Some(entry) = unsafe { next.as_ref() } {
        next = entry.ifa_next;
        let Some(address) = (unsafe { entry.ifa_addr.as_ref() }) else {
            continue;
        };
        let name = unsafe { CStr::from_ptr(entry.ifa_name) }
            .to_string_lossy()
            .into_owned();
        match i32::from(address.sa_family) {
            libc::AF_LINK => {
                let link = entry.ifa_addr.cast::<libc::sockaddr_dl>();
                if unsafe { link.read_unaligned() }.sdl_type == IFT_ETHER {
                    ethernet.insert(name);
                }
            }
            libc::AF_INET if !entry.ifa_netmask.is_null() => addresses.push(InterfaceAddress {
                name,
                address: unsafe { ipv4(entry.ifa_addr) },
                netmask: unsafe { ipv4(entry.ifa_netmask) },
                ethernet: false,
                active: active(entry.ifa_flags),
            }),
            _ => {}
        }
    }
    for address in &mut addresses {
        address.ethernet = ethernet.contains(&address.name);
    }
    Ok(addresses)
}

fn active(flags: libc::c_uint) -> bool {
    let wanted = (libc::IFF_UP | libc::IFF_RUNNING | libc::IFF_BROADCAST) as libc::c_uint;
    let unwanted = (libc::IFF_LOOPBACK | libc::IFF_POINTOPOINT) as libc::c_uint;
    flags & wanted == wanted && flags & unwanted == 0
}

unsafe fn ipv4(address: *const libc::sockaddr) -> Ipv4Addr {
    let address = unsafe { address.cast::<libc::sockaddr_in>().read_unaligned() };
    Ipv4Addr::from_bits(u32::from_be(address.sin_addr.s_addr))
}
