#![allow(
    unsafe_code,
    reason = "macOS process accounting, malloc sizes, and SQLite status"
)]

use std::collections::{BTreeMap, HashMap};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use minicode_protocol::sessions::{Block, HostSessionSummary, Session};

use super::{SessionCore, SessionState};

#[repr(C)]
#[derive(Default)]
struct Usage {
    uuid: [u8; 16],
    counters: [u64; 18],
}

#[repr(C)]
#[derive(Default)]
struct MallocStats {
    blocks: u32,
    in_use: usize,
    high_water: usize,
    allocated: usize,
}

unsafe extern "C" {
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut c_void) -> i32;
    fn malloc_zone_statistics(zone: *mut c_void, stats: *mut MallocStats);
    fn malloc_size(ptr: *const c_void) -> usize;
    fn malloc_good_size(size: usize) -> usize;
}

fn rusage() -> Usage {
    let mut usage = Usage::default();
    let result = unsafe { proc_pid_rusage(std::process::id() as i32, 2, (&raw mut usage).cast()) };
    assert_eq!(result, 0, "{}", std::io::Error::last_os_error());
    usage
}

pub(super) fn disk_bytes_written() -> u64 {
    rusage().counters[17]
}

fn malloc_stats() -> MallocStats {
    let mut stats = MallocStats::default();
    unsafe { malloc_zone_statistics(std::ptr::null_mut(), &raw mut stats) };
    stats
}

fn size_class(requested: usize) -> usize {
    unsafe { malloc_good_size(requested) }
}

pub(super) fn type_sizes() {
    for (name, requested) in [
        ("Block", size_of::<Block>()),
        ("Arc<Block>", arc_block_size()),
        ("Session", size_of::<Session>()),
        ("SessionState", size_of::<SessionState>()),
        ("HostSessionSummary", size_of::<HostSessionSummary>()),
    ] {
        println!(
            "type {name} requested={requested} malloc_class={}",
            size_class(requested)
        );
    }
}

fn arc_block_size() -> usize {
    std::alloc::Layout::new::<[usize; 2]>()
        .extend(std::alloc::Layout::new::<Block>())
        .unwrap()
        .0
        .pad_to_align()
        .size()
}

fn string_bytes(text: &String) -> usize {
    if text.capacity() == 0 {
        0
    } else {
        unsafe { malloc_size(text.as_ptr().cast()) }
    }
}

fn allocation(block: &Arc<Block>) -> Allocation {
    let (strings, other) = match &**block {
        Block::Assistant(block) => (string_bytes(&block.id) + string_bytes(&block.text), false),
        Block::User(block) => {
            let strings = string_bytes(&block.id)
                + string_bytes(&block.text)
                + block.provider_turn_id.as_ref().map_or(0, string_bytes);
            (strings, true)
        }
        _ => (0, true),
    };
    Allocation {
        pointer: Arc::as_ptr(block) as usize,
        bytes: size_class(arc_block_size()) + strings,
        partial: other,
    }
}

#[derive(Clone, Copy)]
struct Allocation {
    pointer: usize,
    bytes: usize,
    partial: bool,
}

static ACTIVE: AtomicBool = AtomicBool::new(false);
static OPENINGS: Mutex<BTreeMap<String, Vec<Allocation>>> = Mutex::new(BTreeMap::new());

pub(super) fn enable() {
    ACTIVE.store(true, Ordering::Relaxed);
}

pub(crate) struct OpeningBlocks(Option<String>);

impl OpeningBlocks {
    pub(crate) fn record(session: &Session) -> Self {
        if !ACTIVE.load(Ordering::Relaxed) {
            return Self(None);
        }
        let allocations = session.blocks.iter().map(allocation).collect();
        OPENINGS
            .lock()
            .unwrap()
            .insert(session.id.clone(), allocations);
        Self(Some(session.id.clone()))
    }
}

impl Drop for OpeningBlocks {
    fn drop(&mut self) {
        if let Some(id) = &self.0 {
            OPENINGS.lock().unwrap().remove(id);
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct OwnerTotal {
    blocks: usize,
    block_bytes: usize,
    partial_blocks: usize,
}

pub(crate) struct Snapshot {
    footprint: u64,
    resident: u64,
    disk_bytes: u64,
    malloc: MallocStats,
    owners: [OwnerTotal; 8],
    slots_bytes: [usize; 3],
    pub(super) sessions: usize,
    pub(super) openings: usize,
    registry_bytes: usize,
    sqlite_cache_heap: i64,
}

impl Snapshot {
    pub(super) fn print(&self, label: &str) {
        println!(
            "{label} footprint={} resident={} disk_bytes={} malloc_in_use={} malloc_allocated={} malloc_high_water={} malloc_blocks={} core_sessions={} opening_tasks={} probe_registry_bytes={} arc_slot_bytes={:?}",
            self.footprint,
            self.resident,
            self.disk_bytes,
            self.malloc.in_use,
            self.malloc.allocated,
            self.malloc.high_water,
            self.malloc.blocks,
            self.sessions,
            self.openings,
            self.registry_bytes,
            self.slots_bytes,
        );
        println!(
            "{label} sqlite_pagecache_overflow_bytes={} page_slots_at_5120={}",
            self.sqlite_cache_heap,
            self.sqlite_cache_heap / 5120
        );
        for (mask, total) in self.owners.iter().enumerate().skip(1) {
            println!(
                "{label} owner_mask={mask} unique_blocks={} block_bytes={} partial_blocks={}",
                total.blocks, total.block_bytes, total.partial_blocks
            );
        }
    }
}

pub(super) fn snapshot(core: &SessionCore) -> Snapshot {
    let usage = rusage();
    let malloc = malloc_stats();
    let openings = OPENINGS.lock().unwrap();
    let mut allocations = HashMap::new();
    let mut slots_bytes = [0; 3];
    let mut add = |block: Allocation, owner| {
        let (_, mask) = allocations.entry(block.pointer).or_insert((block, 0));
        *mask |= owner;
    };
    for state in core.state.sessions.values() {
        for blocks in [&state.value.session.blocks, &state.saved.session.blocks] {
            slots_bytes[0] += blocks.capacity() * size_of::<Arc<Block>>();
            blocks
                .iter()
                .map(allocation)
                .for_each(|block| add(block, 1));
        }
    }
    let mut registry_bytes = 0;
    for blocks in openings.values() {
        slots_bytes[1] += blocks.len() * size_of::<Arc<Block>>();
        registry_bytes += blocks.capacity() * size_of::<Allocation>();
        blocks.iter().copied().for_each(|block| add(block, 2));
    }
    core.events.recent.audit_blocks(|blocks| {
        slots_bytes[2] += std::mem::size_of_val(blocks);
        blocks
            .iter()
            .map(allocation)
            .for_each(|block| add(block, 4));
    });
    let mut owners = [OwnerTotal::default(); 8];
    for (block, mask) in allocations.into_values() {
        let total = &mut owners[mask];
        total.blocks += 1;
        total.block_bytes += block.bytes;
        total.partial_blocks += usize::from(block.partial);
    }
    Snapshot {
        footprint: usage.counters[7],
        resident: usage.counters[6],
        disk_bytes: usage.counters[17],
        malloc,
        owners,
        slots_bytes,
        sessions: core.state.sessions.len(),
        openings: openings.len(),
        registry_bytes,
        sqlite_cache_heap: sqlite_heap_pages(),
    }
}

fn sqlite_heap_pages() -> i64 {
    let mut current = 0;
    let mut high = 0;
    let result = unsafe {
        rusqlite::ffi::sqlite3_status64(
            rusqlite::ffi::SQLITE_STATUS_PAGECACHE_OVERFLOW,
            &mut current,
            &mut high,
            0,
        )
    };
    assert_eq!(result, rusqlite::ffi::SQLITE_OK);
    current
}

pub(super) fn sqlite_cache(conn: &rusqlite::Connection) -> (usize, usize, i64) {
    use rusqlite::ffi;
    let mut cache_bytes = 0;
    let mut high = 0;
    let result = unsafe {
        ffi::sqlite3_db_status64(
            conn.handle(),
            ffi::SQLITE_DBSTATUS_CACHE_USED,
            &mut cache_bytes,
            &mut high,
            0,
        )
    };
    assert_eq!(result, ffi::SQLITE_OK);
    let size = conn
        .pragma_query_value(None, "page_size", |r| r.get(0))
        .unwrap();
    (
        unsafe { conn.handle() } as usize,
        cache_bytes as usize,
        size,
    )
}
