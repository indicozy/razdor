//! Native crashes: a signal (Unix: SIGSEGV, SIGBUS, SIGILL, SIGFPE, SIGABRT) or a Windows
//! exception is written as a pending crash report by Razdor's own small handler, in the same file
//! and format as a Rust panic (`crash::Pending`), so `crash::collect` sends it on the next start.
//! See `docs/specs/native-crash-reports-2026-11-28.md`.
//!
//! The handler runs in a signal context: it does no allocation, takes no lock, uses no `format!`
//! and no `std::fs`. It formats into a static buffer, writes with `open`/`write`/`close` (Windows:
//! `CreateFileW`/`WriteFile`/`CloseHandle`), then hands the signal back to the old action. The
//! frames come from `backtrace::trace_unsynchronized`, which is best effort: a broken stack gives
//! fewer frames.
//!
//! Three writes, in order. The first has no frames and comes before anything that enters the dynamic
//! linker. The second adds the frames: the unwinder finds its tables through the linker. The third
//! adds the library names: on Linux and Android one `dl_iterate_phdr`, which takes the loader's lock;
//! on Windows a `VirtualQuery` and an `NtQueryVirtualMemory` per frame, which take no lock. A
//! fault in the unwinder or in the name pass so leaves the write before it. Every write has the
//! lifecycle line (the app's last pause, resume and surface events, `note_lifecycle`, and the end of
//! the last frame, `note_frame`), when there is one.

#![cfg_attr(not(any(unix, windows)), allow(dead_code))]

use std::cell::UnsafeCell;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering::{Acquire, Relaxed, Release, SeqCst}};

/// The most frames a report carries.
const FRAMES_MAX: usize = 48;
/// The size of the static report buffer (a report with 48 frames is about 2 KiB).
const REPORT_MAX: usize = 8192;
/// The most stack entries (return addresses found on the stack) a Windows report carries.
const STACK_SCAN_MAX: usize = 48;
/// The most stack bytes the scan reads, from the faulting stack pointer up.
#[cfg(all(windows, target_arch = "x86_64"))]
const STACK_SCAN_BYTES: usize = 64 * 1024;
/// The pending path's size, with its NUL.
const PATH_MAX: usize = 1024;
/// The longest screen name kept (the rest is cut).
pub(crate) const SCREEN_MAX: usize = 63;
/// The longest panic message of the panic hook's entry kept for the report (the rest is cut).
const HOOK_MSG_MAX: usize = 200;
/// The longest library file name a frame's label keeps (the rest is cut).
const LIB_NAME_MAX: usize = 40;
/// The lifecycle ring's slots: the last events kept for the report.
const LIFE_SLOTS: usize = 8;
/// The milliseconds a lifecycle slot keeps (the kind takes the top byte).
const LIFE_MS_MASK: u64 = (1 << 56) - 1;

/// What the handler saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A Unix signal, by its name (`SIGSEGV`).
    Signal(&'static str),
    /// A Windows exception code (`0xC0000005`).
    Exception(u32),
}

/// What one report holds, before it is formatted.
pub struct Report<'a> {
    pub kind: Kind,
    /// The fault address (0 when the signal has none).
    pub fault: usize,
    /// The address the executable is loaded at (0 when unknown).
    pub base: usize,
    /// The end of the executable's loaded range (0 when unknown: every address from `base` is Razdor's).
    pub end: usize,
    pub frames: &'a [usize],
    /// The screen name, already cleaned by [`clean_screen`].
    pub screen: &'a [u8],
    /// Unix seconds.
    pub at: u64,
    /// How many times Razdor's panic hook was entered (0: it never ran, e.g. another hook replaced it).
    pub hook_entries: usize,
    /// The message of the first hook entry, cleaned by [`hook_message_bytes`] (empty: none).
    pub hook_message: &'a [u8],
    /// Windows access violations: `read`, `write` or `execute` (None: not one, or not known).
    pub access: Option<&'static str>,
    /// Windows: the address of the faulting instruction (`ExceptionAddress`).
    pub instruction: Option<usize>,
    /// Windows: the library label of the faulting instruction (the third write only; None: no name).
    pub instruction_lib: Option<&'a LibLabel>,
    /// Windows: whether the faulting thread is the one that armed the handler (None: not known).
    pub arming_thread: Option<bool>,
    /// Windows: the return addresses found on the stack (None: no scan was made).
    pub scan: Option<&'a [usize]>,
    /// The running background jobs of each kind (`jobs::running`), in the order of `jobs::Job`.
    pub jobs: [u32; crate::jobs::COUNT],
    /// The monotonic ms when the handler entered (the lifecycle line's ages are measured from it).
    pub now_ms: u64,
    /// The lifecycle events, newest first (empty: no line).
    pub life: &'a [LifeEntry],
    /// The frames' library labels, by frame index (empty: the names were not looked up).
    pub libs: &'a [LibLabel],
    /// Windows: the PC's memory and Razdor's share of it (None: not read, or not on Windows).
    pub memory: Option<crate::mem_probe::SystemMemory>,
}

/// What the handler learns beyond the signal or exception itself. Unix passes the default (all
/// empty), so its report text does not change.
#[derive(Clone, Copy, Default)]
struct Detail {
    access: Option<&'static str>,
    instruction: Option<usize>,
    arming_thread: Option<bool>,
    /// The faulting stack pointer, when the platform gives one.
    stack_ptr: Option<usize>,
    /// Windows: the PC's memory, read first by the handler (None: not read).
    memory: Option<crate::mem_probe::SystemMemory>,
}

/// A static that the handler reads. Written only by [`arm`], before the handler is installed, and
/// by the handler behind `IN_HANDLER`.
struct Shared<T>(UnsafeCell<T>);

// SAFETY: see the type's doc: the writes are ordered before the handler's installation, and the
// handler's own buffer is used by one handler run at a time.
unsafe impl<T> Sync for Shared<T> {}

static ARMED: AtomicBool = AtomicBool::new(false);
/// Set by the first handler run; a crash inside the handler goes straight to the old action.
static IN_HANDLER: AtomicBool = AtomicBool::new(false);
/// Set by `crash::note_panic`: after a panic the abort must not overwrite the panic's report.
static PANICKED: AtomicBool = AtomicBool::new(false);
static MODULE_BASE: AtomicUsize = AtomicUsize::new(0);
/// The end of Razdor's loaded range, read at `arm` (Unix; 0 when unknown).
static MODULE_END: AtomicUsize = AtomicUsize::new(0);
/// Windows: the executable's code (its `.text` range, clamped to the image), for the stack scan.
#[cfg(windows)]
static CODE_START: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static CODE_END: AtomicUsize = AtomicUsize::new(0);
/// Windows: the id of the thread that armed the handler.
#[cfg(windows)]
static ARM_THREAD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static SCREEN_BUF: [AtomicU8; SCREEN_MAX + 1] = [const { AtomicU8::new(0) }; SCREEN_MAX + 1];
static SCREEN_LEN: AtomicUsize = AtomicUsize::new(0);
static REPORT: Shared<[u8; REPORT_MAX]> = Shared(UnsafeCell::new([0; REPORT_MAX]));
#[cfg(unix)]
static PATH: Shared<[u8; PATH_MAX]> = Shared(UnsafeCell::new([0; PATH_MAX]));
#[cfg(windows)]
static PATH: Shared<[u16; PATH_MAX]> = Shared(UnsafeCell::new([0; PATH_MAX]));
/// How many times Razdor's panic hook was entered (`diag`), and the message of the first entry.
static HOOK_ENTRIES: AtomicUsize = AtomicUsize::new(0);
static HOOK_MSG_CLAIMED: AtomicBool = AtomicBool::new(false);
static HOOK_MSG_BUF: [AtomicU8; HOOK_MSG_MAX] = [const { AtomicU8::new(0) }; HOOK_MSG_MAX];
static HOOK_MSG_LEN: AtomicUsize = AtomicUsize::new(0);
/// The lifecycle ring: each slot is `(kind + 1) << 56 | ms` (0: empty). Claimed by `LIFE_NEXT`.
static LIFE_RING: [AtomicU64; LIFE_SLOTS] = [const { AtomicU64::new(0) }; LIFE_SLOTS];
static LIFE_NEXT: AtomicUsize = AtomicUsize::new(0);
/// The end of the last frame, in monotonic ms plus one (0: no frame was noted).
static FRAME_END: AtomicU64 = AtomicU64::new(0);
/// The library labels of the frames, written by the name pass (Linux, Android) in the handler.
#[cfg(any(target_os = "linux", target_os = "android", windows))]
static LIB_LABELS: Shared<[LibLabel; FRAMES_MAX]> = Shared(UnsafeCell::new([NO_LIB; FRAMES_MAX]));

/// The app's lifecycle and surface events, noted by `note_lifecycle` for the report's lifecycle line.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Life {
    Pause = 0,
    Resume = 1,
    SurfaceCreated = 2,
    SurfaceChanged = 3,
    SurfaceDestroyed = 4,
}

const LIFE_ALL: [Life; 5] = [Life::Pause, Life::Resume, Life::SurfaceCreated, Life::SurfaceChanged, Life::SurfaceDestroyed];

impl Life {
    /// The kind of a JNI code (the Java side's `razdorLifecycle` argument); None for any other.
    pub fn from_code(code: i32) -> Option<Life> {
        LIFE_ALL.get(usize::try_from(code).ok()?).copied()
    }

    fn name(self) -> &'static str {
        match self {
            Life::Pause => "pause",
            Life::Resume => "resume",
            Life::SurfaceCreated => "surface created",
            Life::SurfaceChanged => "surface changed",
            Life::SurfaceDestroyed => "surface destroyed",
        }
    }
}

/// The monotonic clock in milliseconds (0 where there is none: the ring is then never read).
#[cfg(unix)]
fn mono_ms() -> u64 {
    let mut ts: libc::timespec = unsafe { std::mem::zeroed() };
    // SAFETY: a plain system call that fills `ts`; async-signal-safe.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    (ts.tv_sec.max(0) as u64) * 1000 + (ts.tv_nsec.max(0) as u64) / 1_000_000
}

#[cfg(not(unix))]
fn mono_ms() -> u64 {
    0
}

fn pack_life(kind: Life, ms: u64) -> u64 {
    ((kind as u64 + 1) << 56) | (ms & LIFE_MS_MASK)
}

/// The event of a ring slot (None: an empty slot).
fn unpack_life(slot: u64) -> Option<(Life, u64)> {
    let kind = (slot >> 56).checked_sub(1)?;
    Some((*LIFE_ALL.get(kind as usize)?, slot & LIFE_MS_MASK))
}

/// Records a lifecycle or surface event (the Android side calls it through JNI). Never blocks.
pub fn note_lifecycle(kind: Life) {
    let n = LIFE_NEXT.fetch_add(1, SeqCst);
    LIFE_RING[n % LIFE_SLOTS].store(pack_life(kind, mono_ms()), Release);
}

/// Records the end of the frame that just finished (the frame loop calls it before waiting for the next).
pub fn note_frame() {
    FRAME_END.store(mono_ms() + 1, Relaxed);
}

/// One event of the lifecycle line: its name and the monotonic ms it was noted at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LifeEntry {
    pub name: &'static str,
    pub at_ms: u64,
}

/// The events for the lifecycle line, newest first: the ring's last `LIFE_SLOTS` claims (`next` is
/// the claim count, `slots` the ring's values) and the frame end (`frame_end`: 0 when none). Pure.
fn life_entries(next: usize, slots: &[u64; LIFE_SLOTS], frame_end: u64, out: &mut [LifeEntry; LIFE_SLOTS + 1]) -> usize {
    let mut n = 0;
    for k in 0..next.min(LIFE_SLOTS) {
        if let Some((kind, ms)) = unpack_life(slots[(next - 1 - k) % LIFE_SLOTS]) {
            out[n] = LifeEntry { name: kind.name(), at_ms: ms };
            n += 1;
        }
    }
    if frame_end != 0 {
        out[n] = LifeEntry { name: "frame end", at_ms: frame_end - 1 };
        n += 1;
    }
    // A small insertion sort, newest first (no allocation).
    for i in 1..n {
        let mut j = i;
        while j > 0 && out[j - 1].at_ms < out[j].at_ms {
            out.swap(j - 1, j);
            j -= 1;
        }
    }
    n
}

/// The label of one frame from the name pass: the offset in its library and the library's file name.
/// `len` 0 means no name (the frame is unmatched, or its object has none).
#[derive(Clone, Copy)]
pub struct LibLabel {
    pub offset: usize,
    pub len: usize,
    pub name: [u8; LIB_NAME_MAX],
}

const NO_LIB: LibLabel = LibLabel { offset: 0, len: 0, name: [0; LIB_NAME_MAX] };

/// Whether `ip` is in Razdor's own range (`base` 0: unknown, so no address is).
fn in_razdor(ip: usize, base: usize, end: usize) -> bool {
    base != 0 && ip >= base && (end == 0 || ip < end)
}

/// The offset of `ip` in the object loaded at `addr`, when it lies in one of the object's loadable
/// segments, given as `(p_vaddr, p_memsz)`. Pure.
#[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
fn module_offset(ip: usize, addr: usize, segments: impl IntoIterator<Item = (usize, usize)>) -> Option<usize> {
    let inside = segments.into_iter().any(|(vaddr, memsz)| {
        match addr.checked_add(vaddr).and_then(|start| Some((start, start.checked_add(memsz)?))) {
            Some((start, end)) => ip >= start && ip < end,
            None => false,
        }
    });
    if inside && ip >= addr {
        Some(ip - addr)
    } else {
        None
    }
}

/// The name a label shows: the file name after the last '/', printable ASCII only (no `"` or `\`),
/// cut to `LIB_NAME_MAX` bytes. Returns the length written. Pure.
#[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
fn lib_name(path: &[u8], out: &mut [u8; LIB_NAME_MAX]) -> usize {
    let file = match path.iter().rposition(|&b| b == b'/') {
        Some(i) => &path[i + 1..],
        None => path,
    };
    let mut n = 0;
    for &b in file {
        if n == LIB_NAME_MAX {
            break;
        }
        if (0x20..0x7f).contains(&b) && b != b'"' && b != b'\\' {
            out[n] = b;
            n += 1;
        }
    }
    n
}

/// The name a Windows label shows: the file name after the last `\` (the NT path's), each character
/// that is not printable ASCII or is `"` replaced by `?`, cut to `LIB_NAME_MAX`. Returns the length
/// written. Pure, so it is tested on every platform.
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_lib_name(path: &[u16], out: &mut [u8; LIB_NAME_MAX]) -> usize {
    let file = match path.iter().rposition(|&u| u == u16::from(b'\\')) {
        Some(i) => &path[i + 1..],
        None => path,
    };
    let mut n = 0;
    for &u in file {
        if n == LIB_NAME_MAX {
            break;
        }
        out[n] = if (0x20..0x7f).contains(&u) && u != u16::from(b'"') { u as u8 } else { b'?' };
        n += 1;
    }
    n
}

/// The name pass's input: Razdor's range and the frames to name.
#[cfg(any(target_os = "linux", target_os = "android"))]
struct NamePass<'a> {
    base: usize,
    end: usize,
    frames: &'a [usize],
}

/// `dl_iterate_phdr` callback of the name pass: labels every frame outside Razdor's range that lies in
/// this object's loadable segments. Stores into `LIB_LABELS` (the handler's only writer).
#[cfg(any(target_os = "linux", target_os = "android"))]
unsafe extern "C" fn name_object(info: *mut libc::dl_phdr_info, _size: libc::size_t, data: *mut libc::c_void) -> libc::c_int {
    // SAFETY: the loader passes a live `dl_phdr_info` and the `NamePass` that `name_frames` points to.
    let (info, pass) = unsafe { (&*info, &*(data as *const NamePass)) };
    let addr = info.dlpi_addr as usize;
    let count = info.dlpi_phnum as usize;
    for (i, &ip) in pass.frames.iter().enumerate() {
        if in_razdor(ip, pass.base, pass.end) {
            continue;
        }
        // SAFETY: the loader's program header table has `dlpi_phnum` entries.
        let segments = (0..count).map(|k| unsafe { &*info.dlpi_phdr.add(k) }).filter(|ph| ph.p_type == libc::PT_LOAD).map(|ph| (ph.p_vaddr as usize, ph.p_memsz as usize));
        if let Some(offset) = module_offset(ip, addr, segments) {
            // SAFETY: only the handler's first run writes here (IN_HANDLER), and `i` is in the frames' range.
            let slot = unsafe { &mut (*LIB_LABELS.0.get())[i] };
            slot.offset = offset;
            slot.len = if info.dlpi_name.is_null() {
                0
            } else {
                // SAFETY: the loader's name is a NUL-terminated string that lives as long as the object.
                lib_name(unsafe { std::ffi::CStr::from_ptr(info.dlpi_name) }.to_bytes(), &mut slot.name)
            };
        }
    }
    0
}

/// The library labels of `frames` (the third write's): one pass over the loaded objects, with the
/// labels of the frames it names; the others have no name.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn name_frames(frames: &[usize], base: usize, end: usize) -> &'static [LibLabel] {
    let labels = LIB_LABELS.0.get();
    // SAFETY: only the handler's first run gets here (IN_HANDLER), so nothing else uses the labels.
    unsafe {
        for l in (*labels).iter_mut().take(frames.len()) {
            *l = NO_LIB;
        }
        let mut pass = NamePass { base, end, frames };
        libc::dl_iterate_phdr(Some(name_object), &mut pass as *mut NamePass as *mut libc::c_void);
        &(&*labels)[..frames.len()]
    }
}

/// The name pass's header of a Windows file name: the `UNICODE_STRING` that `NtQueryVirtualMemory`
/// writes first, its text following it in the same buffer.
#[cfg(windows)]
#[repr(C)]
struct NameHeader {
    length: u16,
    maximum_length: u16,
    buffer: usize,
}

/// The name buffer's size in 8-byte words: a header and about 1000 UTF-16 units.
#[cfg(windows)]
const NAME_WORDS: usize = 260;

#[cfg(windows)]
#[link(name = "ntdll")]
extern "system" {
    fn NtQueryVirtualMemory(
        process: winapi::um::winnt::HANDLE,
        address: *const std::ffi::c_void,
        class: u32,
        info: *mut std::ffi::c_void,
        length: usize,
        return_length: *mut usize,
    ) -> i32;
}

/// The label of one frame outside Razdor's range: its offset in the image it lies in, and the
/// image's file name. Only an image's committed memory is named (`MEM_IMAGE`). No loader lock, no
/// allocation. A failed query gives no name (`len` 0).
#[cfg(windows)]
fn module_label(ip: usize) -> LibLabel {
    use winapi::um::memoryapi::VirtualQuery;
    use winapi::um::processthreadsapi::GetCurrentProcess;
    use winapi::um::winnt::{MEMORY_BASIC_INFORMATION, MEM_COMMIT, MEM_IMAGE};
    let mut label = NO_LIB;
    // SAFETY: MEMORY_BASIC_INFORMATION is plain integers and pointers; all zeros is a valid value.
    let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: VirtualQuery writes at most `size_of::<MEMORY_BASIC_INFORMATION>()` bytes into `mbi`; it reads no memory of the address.
    let got = unsafe { VirtualQuery(ip as *const _, &mut mbi, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) };
    if got == 0 || mbi.State != MEM_COMMIT || mbi.Type != MEM_IMAGE {
        return label;
    }
    let alloc = mbi.AllocationBase as usize;
    if alloc == 0 || ip < alloc {
        return label;
    }
    label.offset = ip - alloc;
    let mut buf = [0u64; NAME_WORDS];
    let mut returned = 0usize;
    // SAFETY: the buffer is `size_of_val(&buf)` bytes and lives across the call; the current process's
    // handle is a pseudo handle that needs no closing. The query takes no loader lock.
    let status = unsafe {
        NtQueryVirtualMemory(
            GetCurrentProcess(),
            ip as *const std::ffi::c_void,
            2, // MemoryMappedFilenameInformation
            buf.as_mut_ptr() as *mut std::ffi::c_void,
            std::mem::size_of_val(&buf),
            &mut returned,
        )
    };
    if status < 0 {
        return label;
    }
    let room = std::mem::size_of_val(&buf) - std::mem::size_of::<NameHeader>();
    // SAFETY: the query wrote a `NameHeader` at the buffer's start (8-byte aligned), and its text
    // follows it, inside the buffer: `room` bytes are the most that can be read.
    let units = unsafe {
        let header = &*(buf.as_ptr() as *const NameHeader);
        let bytes = usize::from(header.length).min(room);
        let text = (buf.as_ptr() as *const u8).add(std::mem::size_of::<NameHeader>()) as *const u16;
        std::slice::from_raw_parts(text, bytes / 2)
    };
    label.len = windows_lib_name(units, &mut label.name);
    label
}

/// The library labels of `frames` (the third write's), on Windows: each frame outside Razdor's range
/// is looked up by `module_label`; the others have no name.
#[cfg(windows)]
fn name_frames(frames: &[usize], base: usize, end: usize) -> &'static [LibLabel] {
    let labels = LIB_LABELS.0.get();
    // SAFETY: only the handler's first run gets here (IN_HANDLER), so nothing else uses the labels.
    unsafe {
        for (slot, &ip) in (*labels).iter_mut().zip(frames.iter()) {
            *slot = if in_razdor(ip, base, end) { NO_LIB } else { module_label(ip) };
        }
        &(&*labels)[..frames.len()]
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
fn name_frames(_frames: &[usize], _base: usize, _end: usize) -> &'static [LibLabel] {
    &[]
}

/// Records that a Rust panic was reported: the handler then writes nothing (`crash::note_panic`).
pub fn note_panicked() {
    PANICKED.store(true, SeqCst);
}

/// Records that Razdor's panic hook was entered, with its message (`diag`, called first thing in
/// the hook). Only the first entry's message is kept, so a later abort shows what panicked first.
/// Lock-free and allocation-free: the hook runs on any thread, and a native abort may follow it.
pub fn note_hook_entry(message: &str) {
    HOOK_ENTRIES.fetch_add(1, SeqCst);
    if HOOK_MSG_CLAIMED.swap(true, SeqCst) {
        return;
    }
    let mut buf = [0u8; HOOK_MSG_MAX];
    let n = hook_message_bytes(message, &mut buf);
    for (slot, &b) in HOOK_MSG_BUF.iter().zip(&buf[..n]) {
        slot.store(b, Relaxed);
    }
    HOOK_MSG_LEN.store(n, Release);
}

/// Copies a panic message for the report: printable ASCII only (a cut inside a multi-byte character
/// would make the JSON invalid), at most [`HOOK_MSG_MAX`] bytes. Returns the number of bytes written.
fn hook_message_bytes(message: &str, out: &mut [u8; HOOK_MSG_MAX]) -> usize {
    let mut n = 0;
    for b in message.bytes().take(HOOK_MSG_MAX) {
        out[n] = if (0x20..0x7f).contains(&b) { b } else { b' ' };
        n += 1;
    }
    n
}

/// Copies the screen name for the handler: ASCII, at most [`SCREEN_MAX`] bytes, no `"`, no `\`
/// and no control characters. Returns the number of bytes written to `out`.
pub fn clean_screen(name: &str, out: &mut [u8; SCREEN_MAX]) -> usize {
    let mut n = 0;
    for b in name.bytes() {
        if n == SCREEN_MAX {
            break;
        }
        if (0x20..0x7f).contains(&b) && b != b'"' && b != b'\\' {
            out[n] = b;
            n += 1;
        }
    }
    n
}

/// Stores the screen the player is on, for the handler (`crash::set_screen` calls it on a change).
pub fn set_screen(name: &str) {
    let mut buf = [0u8; SCREEN_MAX];
    let n = clean_screen(name, &mut buf);
    for (slot, &b) in SCREEN_BUF.iter().zip(&buf[..n]) {
        slot.store(b, Relaxed);
    }
    SCREEN_LEN.store(n, Release);
}

/// A byte writer over a fixed buffer: no allocation. Once the buffer is full it stops and marks the
/// output as not fitting. `esc` writes a JSON string body (`"`, `\` and newlines escaped).
struct Out<'a> {
    buf: &'a mut [u8],
    len: usize,
    fits: bool,
}

impl Out<'_> {
    fn byte(&mut self, b: u8) {
        if self.len < self.buf.len() {
            self.buf[self.len] = b;
            self.len += 1;
        } else {
            self.fits = false;
        }
    }

    fn bytes(&mut self, s: &[u8]) {
        for &b in s {
            self.byte(b);
        }
    }

    fn str(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }

    fn nl(&mut self) {
        self.bytes(b"\\n");
    }

    fn esc(&mut self, s: &[u8]) {
        for &b in s {
            match b {
                b'"' => self.bytes(b"\\\""),
                b'\\' => self.bytes(b"\\\\"),
                b'\n' => self.nl(),
                b if b < 0x20 || b == 0x7f => self.byte(b' '),
                b => self.byte(b),
            }
        }
    }

    /// `digits` hex digits of `v`, most significant first.
    fn hex(&mut self, v: u64, digits: u32, upper: bool) {
        for i in (0..digits).rev() {
            let d = ((v >> (i * 4)) & 0xf) as u8;
            let c = match d {
                0..=9 => b'0' + d,
                _ if upper => b'A' + d - 10,
                _ => b'a' + d - 10,
            };
            self.byte(c);
        }
    }

    /// `0x` and 16 hex digits.
    fn addr(&mut self, v: u64) {
        self.str("0x");
        self.hex(v, 16, false);
    }

    /// The offset with no leading zeros.
    fn hex_min(&mut self, v: u64) {
        let digits = (64 - v.leading_zeros()).div_ceil(4).max(1);
        self.hex(v, digits, false);
    }

    /// The label after an address: its offset in Razdor's range, or its absolute address when it is
    /// another library's (or below the base), marked as not Razdor's.
    fn label(&mut self, ip: usize, r: &Report) {
        self.label_lib(ip, r, None);
    }

    /// As `label`, and for a frame outside Razdor's range the library's name and offset when the name
    /// pass found one (`lib` with a name): `libX.so+0x<offset>`.
    fn label_lib(&mut self, ip: usize, r: &Report, lib: Option<&LibLabel>) {
        if in_razdor(ip, r.base, r.end) {
            self.str(" razdor+0x");
            self.hex_min((ip - r.base) as u64);
        } else if let Some(l) = lib.filter(|l| l.len > 0) {
            self.str(" ");
            self.bytes(&l.name[..l.len]);
            self.str("+0x");
            self.hex_min(l.offset as u64);
        } else {
            self.str(" ?+0x");
            self.hex_min(ip as u64);
        }
    }

    fn dec(&mut self, mut v: u64) {
        let mut tmp = [0u8; 20];
        let mut n = 0;
        loop {
            tmp[n] = b'0' + (v % 10) as u8;
            n += 1;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        while n > 0 {
            n -= 1;
            self.byte(tmp[n]);
        }
    }
}

/// Formats one report as the JSON of `crash::Pending`, with the text layout of the spec. Returns
/// the length written, or 0 when it does not fit in `out` (then nothing is written).
pub fn format_report(out: &mut [u8], r: &Report) -> usize {
    let mut w = Out { buf: out, len: 0, fits: true };
    w.str("{\"at\":");
    w.dec(r.at);
    w.str(",\"screen\":\"");
    w.esc(r.screen);
    w.str("\",\"panic_text\":\"native crash: ");
    match r.kind {
        Kind::Signal(name) => w.str(name),
        Kind::Exception(code) => {
            w.str("Windows exception 0x");
            w.hex(u64::from(code), 8, true);
        }
    }
    w.nl();
    w.str("fault address: ");
    w.addr(r.fault as u64);
    w.nl();
    w.str("module base: ");
    w.addr(r.base as u64);
    w.nl();
    if let Some(access) = r.access {
        w.str("access: ");
        w.str(access);
        w.nl();
    }
    if let Some(ip) = r.instruction {
        w.str("instruction: ");
        w.addr(ip as u64);
        w.label_lib(ip, r, r.instruction_lib);
        w.nl();
    }
    if let Some(arming) = r.arming_thread {
        w.str(if arming { "thread: arming" } else { "thread: other" });
        w.nl();
    }
    // The PC's memory, in MB, as the log's start writes it (see `diag::summary`). Only when it was read.
    if let Some(m) = r.memory {
        w.str("memory: ");
        w.dec(m.phys_free_mb);
        w.str(" of ");
        w.dec(m.phys_total_mb);
        w.str(" MB free, commit ");
        w.dec(m.commit_free_mb);
        w.str(" of ");
        w.dec(m.commit_total_mb);
        w.str(" MB free, razdor ");
        w.dec(m.process_mb);
        w.str(" MB");
        w.nl();
    }
    // The running jobs, by name, read from the job counters (see `jobs`). Only when one runs.
    if r.jobs.iter().any(|&n| n > 0) {
        w.str("jobs: ");
        let mut first = true;
        for (job, &n) in crate::jobs::Job::ALL.iter().zip(r.jobs.iter()) {
            if n > 0 {
                if !first {
                    w.str(", ");
                }
                w.str(job.name());
                first = false;
            }
        }
        w.nl();
    }
    // The app's last lifecycle events, with their ages from the handler's entry. Only when there are some.
    if !r.life.is_empty() {
        w.str("lifecycle: ");
        for (i, e) in r.life.iter().enumerate() {
            if i > 0 {
                w.str(", ");
            }
            w.str(e.name);
            w.byte(b' ');
            if e.at_ms > r.now_ms {
                w.str("after");
            } else {
                w.dec(r.now_ms - e.at_ms);
                w.str(" ms");
            }
        }
        w.nl();
    }
    w.str("frames:");
    for (i, &ip) in r.frames.iter().enumerate() {
        w.nl();
        w.addr(ip as u64);
        w.label_lib(ip, r, r.libs.get(i));
    }
    if let Some(scan) = r.scan {
        w.nl();
        w.str("stack scan:");
        for &ip in scan {
            w.nl();
            w.addr(ip as u64);
            w.label(ip, r);
        }
    }
    w.nl();
    w.str("panic hook: entered ");
    w.dec(r.hook_entries as u64);
    if !r.hook_message.is_empty() {
        w.nl();
        w.str("panic message: ");
        w.esc(r.hook_message);
    }
    w.str("\"}");
    if w.fits {
        w.len
    } else {
        0
    }
}

/// The frames of the current stack, at most [`FRAMES_MAX`]; returns how many were stored.
fn capture(frames: &mut [usize; FRAMES_MAX]) -> usize {
    let mut n = 0;
    // SAFETY: the callback only stores the instruction pointers into `frames`.
    unsafe {
        backtrace::trace_unsynchronized(|frame| {
            frames[n] = frame.ip() as usize;
            n += 1;
            n < FRAMES_MAX
        });
    }
    n
}

/// The body shared by both platforms' handlers: the first run formats and writes the report;
/// later runs and runs after a panic write nothing.
fn report(kind: Kind, fault: usize, detail: Detail) {
    if IN_HANDLER.swap(true, SeqCst) || PANICKED.load(SeqCst) {
        return;
    }
    let mut screen = [0u8; SCREEN_MAX];
    let len = SCREEN_LEN.load(Acquire).min(SCREEN_MAX);
    for (dst, src) in screen.iter_mut().zip(SCREEN_BUF.iter()).take(len) {
        *dst = src.load(Relaxed);
    }
    // The clock and the lifecycle ring are read on entry: the ages are measured from this moment.
    let now_ms = mono_ms();
    let mut slots = [0u64; LIFE_SLOTS];
    for (dst, src) in slots.iter_mut().zip(LIFE_RING.iter()) {
        *dst = src.load(Acquire);
    }
    let mut life_buf = [LifeEntry { name: "", at_ms: 0 }; LIFE_SLOTS + 1];
    let life_len = life_entries(LIFE_NEXT.load(SeqCst), &slots, FRAME_END.load(Acquire), &mut life_buf);
    let life = &life_buf[..life_len];
    let base = MODULE_BASE.load(Relaxed);
    let jobs = crate::jobs::running();
    let at = now_unix();
    let hook_entries = HOOK_ENTRIES.load(SeqCst);
    let mut hook_msg = [0u8; HOOK_MSG_MAX];
    let hook_len = HOOK_MSG_LEN.load(Acquire).min(HOOK_MSG_MAX);
    for (dst, src) in hook_msg.iter_mut().zip(HOOK_MSG_BUF.iter()).take(hook_len) {
        *dst = src.load(Relaxed);
    }
    let hook_message = &hook_msg[..hook_len];
    // SAFETY: only the first handler run gets here (IN_HANDLER), so nothing else uses the buffer.
    let buf = unsafe { &mut *REPORT.0.get() };
    // The report goes to the file without frames first. The unwinder below walks a stack that may be
    // broken, and a fault inside it ends the process (the handler's own signal is blocked): without
    // this first write, that fault would leave no report at all. A complete report replaces it.
    let written = format_report(
        buf,
        &Report {
            kind,
            fault,
            base,
            end: MODULE_END.load(Relaxed),
            frames: &[],
            screen: &screen[..len],
            at,
            hook_entries,
            hook_message,
            access: detail.access,
            instruction: detail.instruction,
            instruction_lib: None,
            arming_thread: detail.arming_thread,
            memory: detail.memory,
            scan: None,
            jobs,
            now_ms,
            life,
            libs: &[],
        },
    );
    if written > 0 {
        write_file(&buf[..written]);
    }
    let mut frames = [0usize; FRAMES_MAX];
    let n = capture(&mut frames);
    // The stack scan reads the stack the fault left behind: it runs only for the complete report.
    let mut scan = [0usize; STACK_SCAN_MAX];
    let scan_len = stack_scan_at(detail.stack_ptr, &mut scan);
    let written = format_report(
        buf,
        &Report {
            kind,
            fault,
            base,
            end: MODULE_END.load(Relaxed),
            frames: &frames[..n],
            screen: &screen[..len],
            at,
            hook_entries,
            hook_message,
            access: detail.access,
            instruction: detail.instruction,
            instruction_lib: None,
            arming_thread: detail.arming_thread,
            memory: detail.memory,
            scan: scan_len.map(|k| &scan[..k]),
            jobs,
            now_ms,
            life,
            libs: &[],
        },
    );
    if written > 0 {
        write_file(&buf[..written]);
    }
    // The third write adds the library names (the linker's lock: see the module's header).
    let libs = name_frames(&frames[..n], base, MODULE_END.load(Relaxed));
    // The faulting instruction's label, named the same way (Windows; Unix has no instruction line).
    #[cfg(windows)]
    let instruction_lib = detail.instruction.filter(|&ip| !in_razdor(ip, base, MODULE_END.load(Relaxed))).map(module_label);
    #[cfg(not(windows))]
    let instruction_lib: Option<LibLabel> = None;
    let written = format_report(
        buf,
        &Report {
            kind,
            fault,
            base,
            end: MODULE_END.load(Relaxed),
            frames: &frames[..n],
            screen: &screen[..len],
            at,
            hook_entries,
            hook_message,
            access: detail.access,
            instruction: detail.instruction,
            instruction_lib: instruction_lib.as_ref(),
            arming_thread: detail.arming_thread,
            memory: detail.memory,
            scan: scan_len.map(|k| &scan[..k]),
            jobs,
            now_ms,
            life,
            libs,
        },
    );
    if written > 0 {
        write_file(&buf[..written]);
    }
}

#[cfg(unix)]
fn now_unix() -> u64 {
    let mut ts: libc::timespec = unsafe { std::mem::zeroed() };
    // SAFETY: a plain system call that fills `ts`.
    unsafe { libc::clock_gettime(libc::CLOCK_REALTIME, &mut ts) };
    ts.tv_sec.max(0) as u64
}

#[cfg(windows)]
fn now_unix() -> u64 {
    let mut ft = winapi::shared::minwindef::FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    // SAFETY: fills `ft`.
    unsafe { winapi::um::sysinfoapi::GetSystemTimeAsFileTime(&mut ft) };
    let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
    // 100-ns ticks since 1601-01-01; the Unix epoch is 11644473600 s later.
    (ticks / 10_000_000).saturating_sub(11_644_473_600)
}

#[cfg(not(any(unix, windows)))]
fn now_unix() -> u64 {
    0
}

#[cfg(not(any(unix, windows)))]
fn write_file(_bytes: &[u8]) {}

#[cfg(unix)]
fn write_file(bytes: &[u8]) {
    // SAFETY: `arm` stored the path NUL-terminated and it is not written again.
    let path = unsafe { (*PATH.0.get()).as_ptr() as *const libc::c_char };
    // SAFETY: a plain system call with a NUL-terminated path. The mode goes through C's variadic
    // arguments, so it is passed as an unsigned int: `mode_t` is u16 on 32-bit Android (armv7),
    // which Rust refuses to pass to a variadic function.
    let fd = unsafe {
        libc::open(path, libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC, 0o644 as libc::c_uint)
    };
    if fd < 0 {
        return;
    }
    let mut done = 0;
    while done < bytes.len() {
        // SAFETY: the pointer and length are inside `bytes`.
        let n = unsafe { libc::write(fd, bytes[done..].as_ptr().cast(), bytes.len() - done) };
        if n <= 0 {
            break;
        }
        done += n as usize;
    }
    // SAFETY: closes the descriptor opened above.
    unsafe { libc::close(fd) };
}

#[cfg(windows)]
fn write_file(bytes: &[u8]) {
    use winapi::shared::minwindef::DWORD;
    use winapi::um::fileapi::{CreateFileW, WriteFile, CREATE_ALWAYS};
    use winapi::um::handleapi::{CloseHandle, INVALID_HANDLE_VALUE};
    use winapi::um::winnt::{FILE_ATTRIBUTE_NORMAL, GENERIC_WRITE};
    // SAFETY: `arm` stored the UTF-16 path NUL-terminated and it is not written again.
    let path = unsafe { (*PATH.0.get()).as_ptr() };
    // SAFETY: plain system calls with the path above and a handle they return.
    unsafe {
        let h = CreateFileW(
            path,
            GENERIC_WRITE,
            0,
            std::ptr::null_mut(),
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            return;
        }
        let mut written: DWORD = 0;
        WriteFile(h, bytes.as_ptr().cast(), bytes.len() as DWORD, &mut written, std::ptr::null_mut());
        CloseHandle(h);
    }
}

/// Points the report at `pending` and installs the handlers (once per run; `telemetry::start`).
/// A path that is empty, too long or has a NUL is not armed.
#[cfg(unix)]
pub fn arm(pending: &Path) {
    use std::os::unix::ffi::OsStrExt;
    if ARMED.load(SeqCst) {
        return;
    }
    let bytes = pending.as_os_str().as_bytes();
    if bytes.is_empty() || bytes.len() >= PATH_MAX || bytes.contains(&0) {
        return;
    }
    // SAFETY: written before any handler is installed (below), so the handler never sees it changing.
    unsafe {
        let p = &mut *PATH.0.get();
        p[..bytes.len()].copy_from_slice(bytes);
        p[bytes.len()] = 0;
    }
    // SAFETY: `dladdr` fills the zeroed info for an address of this module.
    let base = unsafe {
        let mut info: libc::Dl_info = std::mem::zeroed();
        if libc::dladdr(arm as fn(&Path) as *const libc::c_void, &mut info) != 0 {
            info.dli_fbase as usize
        } else {
            0
        }
    };
    MODULE_BASE.store(base, SeqCst);
    // The range of Razdor's object: a frame past it is another library's (`format_report`). Collected here,
    // not at report time (`dladdr` is not signal safe).
    // `dl_iterate_phdr` is ELF only: on macOS and iOS the end stays 0, and the report bounds frames by the base only.
    // SAFETY: `module_end` only reads the program headers it is given, and stores into a static.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    unsafe {
        libc::dl_iterate_phdr(Some(module_end), &base as *const usize as *mut libc::c_void);
    }
    // The old actions are kept first, so the handler can hand the signal back to them.
    let mut olds: [libc::sigaction; SIGNALS.len()] = std::array::from_fn(|_| unsafe { std::mem::zeroed() });
    for (old, &sig) in olds.iter_mut().zip(SIGNALS.iter()) {
        // SAFETY: a query only (null new action).
        unsafe { libc::sigaction(sig, std::ptr::null(), old) };
    }
    // SAFETY: written before the handlers below are installed.
    unsafe { *OLD.0.get() = Some(olds) };
    for &sig in SIGNALS.iter() {
        // SAFETY: a zeroed sigaction with our handler, SA_SIGINFO and SA_ONSTACK.
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_signal as usize as libc::sighandler_t;
            sa.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
            libc::sigemptyset(&mut sa.sa_mask);
            libc::sigaction(sig, &sa, std::ptr::null_mut());
        }
    }
    ARMED.store(true, SeqCst);
}

/// `dl_iterate_phdr` callback: the object loaded at `*data` (Razdor's base) and its end, the last byte of its
/// loadable segments.
#[cfg(any(target_os = "linux", target_os = "android"))]
unsafe extern "C" fn module_end(info: *mut libc::dl_phdr_info, _size: libc::size_t, data: *mut libc::c_void) -> libc::c_int {
    // SAFETY: the loader passes a live `dl_phdr_info` and the `usize` that `arm` points to.
    let (info, want) = unsafe { (&*info, *(data as *const usize)) };
    if info.dlpi_addr as usize != want {
        return 0;
    }
    let mut end = 0usize;
    for i in 0..info.dlpi_phnum as usize {
        // SAFETY: the loader's program header table has `dlpi_phnum` entries.
        let ph = unsafe { &*info.dlpi_phdr.add(i) };
        if ph.p_type == libc::PT_LOAD {
            end = end.max(info.dlpi_addr as usize + ph.p_vaddr as usize + ph.p_memsz as usize);
        }
    }
    MODULE_END.store(end, SeqCst);
    1
}

/// Windows: the path is kept as UTF-16, and the unhandled exception filter writes the report.
#[cfg(windows)]
pub fn arm(pending: &Path) {
    use std::os::windows::ffi::OsStrExt;
    if ARMED.load(SeqCst) {
        return;
    }
    let wide: Vec<u16> = pending.as_os_str().encode_wide().collect();
    if wide.is_empty() || wide.len() >= PATH_MAX || wide.contains(&0) {
        return;
    }
    // SAFETY: written before the filter is installed (below).
    unsafe {
        let p = &mut *PATH.0.get();
        p[..wide.len()].copy_from_slice(&wide);
        p[wide.len()] = 0;
    }
    // SAFETY: a plain system call; the null name is the executable's own module.
    let base = unsafe { winapi::um::libloaderapi::GetModuleHandleW(std::ptr::null()) } as usize;
    MODULE_BASE.store(base, SeqCst);
    if base != 0 {
        // SAFETY: the first page of a loaded image is its header, mapped and readable while the process runs.
        let head = unsafe { std::slice::from_raw_parts(base as *const u8, 4096) };
        if let Some(layout) = pe_layout(head) {
            // Razdor's range is the whole image; the stack scan looks only in the code.
            let end = base + layout.image_size;
            let code_start = base + layout.code_rva;
            MODULE_END.store(end, SeqCst);
            CODE_START.store(code_start, SeqCst);
            CODE_END.store(end.min(code_start + layout.code_size), SeqCst);
        }
    }
    // SAFETY: a plain system call with no arguments.
    ARM_THREAD.store(unsafe { winapi::um::processthreadsapi::GetCurrentThreadId() }, SeqCst);
    // SAFETY: installs the filter; the previous one is not needed (the process ends after it).
    unsafe { winapi::um::errhandlingapi::SetUnhandledExceptionFilter(Some(on_exception)) };
    ARMED.store(true, SeqCst);
}

/// Other platforms have no handler: nothing is armed.
#[cfg(not(any(unix, windows)))]
pub fn arm(_pending: &Path) {}

/// The parts of a loaded PE image the handler needs, as offsets from the image base.
#[cfg(any(test, windows))]
#[derive(Debug, PartialEq, Eq)]
struct PeLayout {
    code_rva: usize,
    code_size: usize,
    image_size: usize,
}

/// Reads the layout from the start of a PE image (PE32 or PE32+). None when it is not one.
#[cfg(any(test, windows))]
fn pe_layout(head: &[u8]) -> Option<PeLayout> {
    let u32_at = |at: usize| -> Option<u32> { Some(u32::from_le_bytes(head.get(at..at.checked_add(4)?)?.try_into().ok()?)) };
    if head.get(0..2)? != &b"MZ"[..] {
        return None;
    }
    // The NT headers start at the offset stored at 0x3c; the optional header follows the signature
    // and the 20-byte file header.
    let pe = u32_at(0x3c)? as usize;
    if head.get(pe..pe.checked_add(4)?)? != &b"PE\0\0"[..] {
        return None;
    }
    let opt = pe.checked_add(24)?;
    let magic = u16::from_le_bytes(head.get(opt..opt + 2)?.try_into().ok()?);
    if magic != 0x10b && magic != 0x20b {
        return None;
    }
    // SizeOfCode at 4, BaseOfCode at 20 and SizeOfImage at 56 are the same in PE32 and PE32+.
    Some(PeLayout {
        code_size: u32_at(opt + 4)? as usize,
        code_rva: u32_at(opt + 20)? as usize,
        image_size: u32_at(opt + 56)? as usize,
    })
}

/// Whether the bytes before `at` (an address in `code`) are a call instruction, so that `at` is a
/// return address. Looks for `E8` (call rel32), or `FF` with ModRM reg 2 (call through a register or
/// memory), whose length (2, 3, 6 or 7 bytes) depends on the ModRM, SIB and displacement bytes.
#[cfg(any(test, all(windows, target_arch = "x86_64")))]
fn is_call_return(code: &[u8], at: usize) -> bool {
    let byte = |i: Option<usize>| i.and_then(|i| code.get(i)).copied();
    if byte(at.checked_sub(5)) == Some(0xe8) {
        return true;
    }
    [2usize, 3, 6, 7].iter().any(|&back| {
        let Some(op) = at.checked_sub(back) else {
            return false;
        };
        byte(Some(op)) == Some(0xff) && byte(Some(op + 1)).is_some_and(|m| (m >> 3) & 7 == 2)
    })
}

/// Scans `stack` (raw bytes, 8-byte words, lowest address first) for return addresses into `code`,
/// which starts at `code_start`. Writes at most `out.len()` of them and returns how many.
#[cfg(any(test, all(windows, target_arch = "x86_64")))]
fn scan_stack(stack: &[u8], code: &[u8], code_start: usize, out: &mut [usize]) -> usize {
    let mut n = 0;
    for word in stack.chunks_exact(8) {
        if n == out.len() {
            break;
        }
        let mut b = [0u8; 8];
        b.copy_from_slice(word);
        let Some(ip) = usize::try_from(u64::from_le_bytes(b)).ok() else {
            continue;
        };
        if ip.checked_sub(code_start).is_some_and(|at| is_call_return(code, at)) {
            out[n] = ip;
            n += 1;
        }
    }
    n
}

/// Windows x86_64: scans the live stack from `rsp` up, within its committed region and at most
/// [`STACK_SCAN_BYTES`]. None when that stack is not readable (a guard page) or the code range is unknown.
#[cfg(all(windows, target_arch = "x86_64"))]
fn scan_live_stack(rsp: usize, out: &mut [usize]) -> Option<usize> {
    use winapi::um::memoryapi::VirtualQuery;
    use winapi::um::winnt::{MEMORY_BASIC_INFORMATION, MEM_COMMIT};
    const PAGE_GUARD: u32 = 0x100;
    // SAFETY: MEMORY_BASIC_INFORMATION is plain numbers and pointers; all zero is a valid value.
    let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: VirtualQuery writes one MEMORY_BASIC_INFORMATION into `mbi` and does not read the address.
    let got = unsafe { VirtualQuery(rsp as *const _, &mut mbi, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) };
    // Readable protections only: no-access, and guard pages (which would fault), are refused.
    let readable = matches!(mbi.Protect & 0xff, 0x02 | 0x04 | 0x08 | 0x20 | 0x40 | 0x80);
    if got == 0 || mbi.State != MEM_COMMIT || mbi.Protect & PAGE_GUARD != 0 || !readable {
        return None;
    }
    let end = (mbi.BaseAddress as usize).checked_add(mbi.RegionSize)?;
    let len = end.checked_sub(rsp)?.min(STACK_SCAN_BYTES);
    let code_start = CODE_START.load(Relaxed);
    let code_end = CODE_END.load(Relaxed);
    if code_start == 0 || code_end <= code_start {
        return None;
    }
    // SAFETY: [rsp, rsp + len) is inside the committed, readable region checked above. It is the faulting
    // thread's own stack, which nothing else writes while the filter runs.
    let stack = unsafe { std::slice::from_raw_parts(rsp as *const u8, len) };
    // SAFETY: [code_start, code_end) is inside the executable's image, which arm read and which stays mapped.
    let code = unsafe { std::slice::from_raw_parts(code_start as *const u8, code_end - code_start) };
    Some(scan_stack(stack, code, code_start, out))
}

/// The stack scan of a report, when the platform can make one; None otherwise.
#[cfg(all(windows, target_arch = "x86_64"))]
fn stack_scan_at(rsp: Option<usize>, out: &mut [usize; STACK_SCAN_MAX]) -> Option<usize> {
    scan_live_stack(rsp?, out)
}

/// No stack scan on this platform.
#[cfg(not(all(windows, target_arch = "x86_64")))]
fn stack_scan_at(_rsp: Option<usize>, _out: &mut [usize; STACK_SCAN_MAX]) -> Option<usize> {
    None
}

#[cfg(unix)]
const SIGNALS: [libc::c_int; 5] = [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGFPE, libc::SIGABRT];

#[cfg(unix)]
static OLD: Shared<Option<[libc::sigaction; 5]>> = Shared(UnsafeCell::new(None));

#[cfg(unix)]
fn signal_name(sig: libc::c_int) -> &'static str {
    match sig {
        libc::SIGSEGV => "SIGSEGV",
        libc::SIGBUS => "SIGBUS",
        libc::SIGILL => "SIGILL",
        libc::SIGFPE => "SIGFPE",
        libc::SIGABRT => "SIGABRT",
        _ => "SIGNAL",
    }
}

/// The signal handler: writes the report (first run only) and restores the old action. Then, for
/// a fault from the kernel (`si_code > 0`, not SIGABRT), it returns: the faulting instruction runs
/// again and the old action gets the real siginfo (Rust's stack-overflow message, Android's
/// debuggerd tombstone). Any other signal (sent by kill, raise or tgkill, or SIGABRT, or with no
/// siginfo) is raised once more, so the old action (or the default, which ends the process)
/// takes it from there.
#[cfg(unix)]
extern "C" fn on_signal(sig: libc::c_int, info: *mut libc::siginfo_t, _ctx: *mut libc::c_void) {
    let (fault, from_kernel) = if info.is_null() {
        (0, false)
    } else {
        // SAFETY: the kernel passes a valid siginfo_t to a SA_SIGINFO handler.
        unsafe { ((*info).si_addr() as usize, (*info).si_code > 0) }
    };
    report(Kind::Signal(signal_name(sig)), fault, Detail::default());
    // SAFETY: restores the action saved by `arm`; raising the signal is only for the other cases.
    unsafe {
        if let Some(olds) = (*OLD.0.get()).as_ref() {
            if let Some(i) = SIGNALS.iter().position(|&s| s == sig) {
                libc::sigaction(sig, &olds[i], std::ptr::null_mut());
            }
        }
        if from_kernel && sig != libc::SIGABRT {
            return;
        }
        libc::raise(sig);
    }
}

#[cfg(windows)]
extern "system" fn on_exception(
    ep: *mut winapi::um::winnt::EXCEPTION_POINTERS,
) -> winapi::um::winnt::LONG {
    const ACCESS_VIOLATION: u32 = 0xC000_0005;
    // The filter's answer: let the search go on (winapi's `excpt` module is not enabled; diag.rs has the same).
    const EXCEPTION_CONTINUE_SEARCH: winapi::um::winnt::LONG = 0;
    // The memory is read before anything else, while the PC's figures are still those of the crash.
    let memory = crate::mem_probe::system_memory();
    if !ep.is_null() {
        // SAFETY: the system passes the live exception record to the filter.
        let rec = unsafe { (*ep).ExceptionRecord };
        if !rec.is_null() {
            // SAFETY: as above; the record's parameters are read only up to NumberParameters.
            let (code, fault, access) = unsafe {
                let code = (*rec).ExceptionCode;
                if code == ACCESS_VIOLATION && (*rec).NumberParameters >= 2 {
                    // Parameter 0 is the kind of access: 0 read, 1 write, 8 execute (data execution prevention).
                    let access = match (*rec).ExceptionInformation[0] {
                        0 => Some("read"),
                        1 => Some("write"),
                        8 => Some("execute"),
                        _ => None,
                    };
                    (code, (*rec).ExceptionInformation[1], access)
                } else {
                    (code, 0, None)
                }
            };
            // SAFETY: the record is live; ExceptionAddress is only read as a value.
            let instruction = unsafe { (*rec).ExceptionAddress } as usize;
            // The faulting stack pointer, from the context the system saved for the fault.
            #[cfg(target_arch = "x86_64")]
            // SAFETY: ContextRecord is the faulting thread's context, live during the filter; only Rsp is read.
            let stack_ptr = unsafe { (*ep).ContextRecord.as_ref() }.map(|c| c.Rsp as usize);
            #[cfg(not(target_arch = "x86_64"))]
            let stack_ptr: Option<usize> = None;
            // SAFETY: a plain system call with no arguments.
            let thread = unsafe { winapi::um::processthreadsapi::GetCurrentThreadId() };
            let detail = Detail {
                access,
                instruction: Some(instruction),
                arming_thread: Some(thread == ARM_THREAD.load(SeqCst)),
                stack_ptr,
                memory,
            };
            report(Kind::Exception(code), fault, detail);
        }
    }
    EXCEPTION_CONTINUE_SEARCH
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[derive(serde::Deserialize)]
    struct Parsed {
        at: u64,
        screen: String,
        panic_text: String,
    }

    fn format(kind: Kind, fault: usize, base: usize, frames: &[usize], screen: &[u8]) -> Vec<u8> {
        format_hook(kind, fault, base, frames, screen, 0, b"")
    }

    /// A report whose Razdor's range ends at `end`.
    fn format_ranged(base: usize, end: usize, frames: &[usize]) -> Vec<u8> {
        let r = Report {
            kind: Kind::Signal("SIGSEGV"),
            fault: 0,
            base,
            end,
            frames,
            screen: b"",
            at: 0,
            hook_entries: 0,
            hook_message: b"",
            access: None,
            instruction: None,
            instruction_lib: None,
            arming_thread: None,
            memory: None,
            scan: None,
            now_ms: 0,
            life: &[],
            libs: &[],
            jobs: [0; crate::jobs::COUNT],
        };
        let mut out = vec![0u8; REPORT_MAX];
        let n = format_report(&mut out, &r);
        out.truncate(n);
        out
    }

    fn format_hook(
        kind: Kind,
        fault: usize,
        base: usize,
        frames: &[usize],
        screen: &[u8],
        hook_entries: usize,
        hook_message: &[u8],
    ) -> Vec<u8> {
        let mut buf = vec![0u8; REPORT_MAX];
        let n = format_report(&mut buf, &Report {
            kind,
            fault,
            base,
            end: 0,
            frames,
            screen,
            at: 1_700_000_000,
            hook_entries,
            hook_message,
            access: None,
            instruction: None,
            instruction_lib: None,
            arming_thread: None,
            memory: None,
            scan: None,
            now_ms: 0,
            life: &[],
            libs: &[],
            jobs: [0; crate::jobs::COUNT],
        });
        assert!(n > 0, "the report fits");
        buf.truncate(n);
        buf
    }

    #[test]
    fn a_report_without_a_hook_entry_says_entered_zero() {
        let p = parse(&format(Kind::Signal("SIGABRT"), 0, 0, &[], b""));
        assert!(p.panic_text.contains("\npanic hook: entered 0"), "{}", p.panic_text);
        assert!(!p.panic_text.contains("panic message:"), "{}", p.panic_text);
    }

    #[test]
    fn a_recorded_hook_message_is_in_the_report_escaped() {
        let bytes = format_hook(Kind::Signal("SIGABRT"), 0, 0, &[0x1000], b"", 1, b"bad \"x\"\\ here");
        let p = parse(&bytes);
        assert!(p.panic_text.contains("\npanic hook: entered 1\n"), "{}", p.panic_text);
        assert!(p.panic_text.contains("\npanic message: bad \"x\"\\ here"), "{}", p.panic_text);
    }

    #[test]
    fn a_newline_in_the_hook_message_does_not_break_the_report() {
        let p = parse(&format_hook(Kind::Signal("SIGABRT"), 0, 0, &[], b"", 2, b"first\nsecond"));
        assert!(p.panic_text.contains("panic message: first\nsecond"), "{}", p.panic_text);
    }

    #[test]
    fn the_hook_message_is_printable_ascii_and_cut() {
        let mut out = [0u8; HOOK_MSG_MAX];
        let n = hook_message_bytes("a\u{e9}b\nc", &mut out);
        // Each byte of the two-byte "é" becomes a space: the output stays ASCII.
        assert_eq!(&out[..n], b"a  b c");
        let n = hook_message_bytes(&"x".repeat(500), &mut out);
        assert_eq!(n, HOOK_MSG_MAX);
    }

    fn parse(bytes: &[u8]) -> Parsed {
        serde_json::from_slice(bytes).expect("the report is JSON with at, screen and panic_text")
    }

    #[test]
    fn the_report_parses_and_starts_with_the_signal_name() {
        let bytes = format(Kind::Signal("SIGSEGV"), 0x10, 0x5000, &[], b"Menu");
        let p = parse(&bytes);
        assert_eq!(p.at, 1_700_000_000);
        assert_eq!(p.screen, "Menu");
        assert_eq!(p.panic_text.lines().next(), Some("native crash: SIGSEGV"));
        assert!(p.panic_text.contains("fault address: 0x0000000000000010"));
        assert!(p.panic_text.contains("module base: 0x0000000000005000"));
        assert!(p.panic_text.contains("\nframes:"));
    }

    #[test]
    fn a_windows_exception_names_its_code() {
        let bytes = format(Kind::Exception(0xC000_0005), 0, 0x1000, &[], b"");
        let p = parse(&bytes);
        assert_eq!(p.panic_text.lines().next(), Some("native crash: Windows exception 0xC0000005"));
    }

    #[test]
    fn a_frame_below_the_base_has_no_offset_and_one_above_has_it() {
        let base = 0x0000_55d0_c0a0_0000;
        let frames = [0x0000_0000_0040_1000, base + 0x12_a1f0];
        let p = parse(&format(Kind::Signal("SIGSEGV"), 0, base, &frames, b""));
        let lines: Vec<&str> = p.panic_text.lines().collect();
        let below = lines.iter().position(|l| l.starts_with("0x0000000000401000")).expect("the frame below the base");
        assert_eq!(lines[below], "0x0000000000401000 ?+0x401000", "not Razdor's: its absolute address");
        assert!(lines.contains(&"0x000055d0c0b2a1f0 razdor+0x12a1f0"));
    }

    #[test]
    fn a_frame_past_razdors_range_is_another_modules_and_one_inside_it_is_razdors() {
        let base = 0x0000_55d0_c0a0_0000;
        let end = base + 0x40_0000;
        let frames = [base + 0x12_a1f0, 0x0000_7f00_0037_f943, base + 0x40_0000];
        let p = parse(&format_ranged(base, end, &frames));
        let text = p.panic_text.clone();
        let lines: Vec<&str> = p.panic_text.lines().collect();
        assert!(lines.contains(&"0x000055d0c0b2a1f0 razdor+0x12a1f0"));
        assert!(lines.contains(&"0x00007f000037f943 ?+0x7f000037f943"), "another library's frame: {text}");
        assert!(lines.contains(&"0x000055d0c0e00000 ?+0x55d0c0e00000"), "the end is past Razdor's range");
    }

    #[test]
    fn a_screen_with_quotes_and_backslashes_is_cleaned() {
        let mut out = [0u8; SCREEN_MAX];
        let n = clean_screen("a\"b\\c\nd", &mut out);
        assert_eq!(&out[..n], b"abcd");
        let mut long = [0u8; SCREEN_MAX];
        assert_eq!(clean_screen(&"x".repeat(100), &mut long), SCREEN_MAX);
        // The formatter escapes what gets through anyway: the report still parses.
        let p = parse(&format(Kind::Signal("SIGABRT"), 0, 0, &[], b"q\"\\"));
        assert_eq!(p.screen, "q\"\\");
    }

    #[test]
    fn a_report_too_big_for_the_buffer_is_not_written() {
        let frames = [0x1000usize; FRAMES_MAX];
        let mut small = [0u8; 64];
        let n = format_report(&mut small, &Report {
            kind: Kind::Signal("SIGSEGV"),
            fault: 0,
            base: 0,
            end: 0,
            frames: &frames,
            screen: b"",
            at: 0,
            hook_entries: 0,
            hook_message: b"",
            access: None,
            instruction: None,
            instruction_lib: None,
            arming_thread: None,
            memory: None,
            scan: None,
            now_ms: 0,
            life: &[],
            libs: &[],
            jobs: [0; crate::jobs::COUNT],
        });
        assert_eq!(n, 0);
    }

    #[test]
    fn a_unix_report_keeps_its_text_byte_for_byte() {
        let frames = [0x5100usize];
        let bytes = format_hook(Kind::Signal("SIGSEGV"), 0x10, 0x5000, &frames, b"Menu", 1, b"x");
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            r#"{"at":1700000000,"screen":"Menu","panic_text":"native crash: SIGSEGV\nfault address: 0x0000000000000010\nmodule base: 0x0000000000005000\nframes:\n0x0000000000005100 razdor+0x100\npanic hook: entered 1\npanic message: x"}"#
        );
    }

    #[test]
    fn a_windows_report_has_the_access_instruction_thread_and_stack_scan_in_order() {
        let base = 0x0000_7ff6_0000_0000usize;
        let end = base + 0x10_0000;
        let frames = [base + 0x1000];
        let scan = [base + 0x2468, 0x0000_7ffe_0000_0010];
        let r = Report {
            kind: Kind::Exception(0xC000_0005),
            fault: base + 0x9000,
            base,
            end,
            frames: &frames,
            screen: b"",
            at: 0,
            hook_entries: 0,
            hook_message: b"",
            access: Some("execute"),
            instruction: Some(base + 0x9000),
            instruction_lib: None,
            arming_thread: Some(true),
            memory: None,
            scan: Some(&scan),
            now_ms: 0,
            life: &[],
            libs: &[],
            jobs: [0; crate::jobs::COUNT],
        };
        let mut out = vec![0u8; REPORT_MAX];
        let n = format_report(&mut out, &r);
        assert!(n > 0, "the report fits");
        let text = parse(&out[..n]).panic_text;
        let lines: Vec<&str> = text.lines().collect();
        let at = |prefix: &str| lines.iter().position(|l| l.starts_with(prefix)).unwrap_or_else(|| panic!("{prefix} in {text}"));
        let access = at("access: execute");
        let instruction = at("instruction: 0x00007ff600009000 razdor+0x9000");
        assert_eq!(at("thread: arming"), instruction + 1);
        assert!(access < instruction && instruction < at("frames:"), "{text}");
        let stack = at("stack scan:");
        assert_eq!(lines[stack + 1], "0x00007ff600002468 razdor+0x2468");
        assert_eq!(lines[stack + 2], "0x00007ffe00000010 ?+0x7ffe00000010");
        assert!(stack > at("frames:") && at("panic hook:") > stack, "{text}");
    }

    #[test]
    fn a_windows_report_without_the_new_fields_has_no_such_lines() {
        let text = parse(&format(Kind::Exception(0xC000_0005), 0x10, 0x1000, &[], b"")).panic_text;
        assert!(!text.contains("access:") && !text.contains("instruction:") && !text.contains("thread:"), "{text}");
        assert!(!text.contains("stack scan:"), "{text}");
    }

    #[test]
    fn a_return_address_is_found_after_a_call_and_nothing_else_is() {
        // Code: nops, a `call rel32` (E8) ending at index 15, a `call rax` (FF D0) ending at index 22,
        // a `call [rax+8]` (FF 50 08) ending at 33, and a `jmp rax` (FF E0) ending at 40.
        let mut code = vec![0x90u8; 64];
        code[10] = 0xe8;
        code[20] = 0xff;
        code[21] = 0xd0;
        code[30] = 0xff;
        code[31] = 0x50;
        code[32] = 0x08;
        code[38] = 0xff;
        code[39] = 0xe0;
        let start = 0x0040_1000usize;
        let mut stack = Vec::new();
        for ip in [start + 15, start + 3, start + 22, start + 33, start + 40, 0x7ff0_0000, start + 15] {
            stack.extend_from_slice(&(ip as u64).to_le_bytes());
        }
        let mut out = [0usize; 8];
        let n = scan_stack(&stack, &code, start, &mut out);
        assert_eq!(&out[..n], &[start + 15, start + 22, start + 33, start + 15]);
    }

    #[test]
    fn the_stack_scan_stops_at_its_limit() {
        let code = vec![0xe8u8; 1024];
        let start = 0x2000usize;
        let mut stack = Vec::new();
        for _ in 0..100 {
            stack.extend_from_slice(&((start + 5) as u64).to_le_bytes());
        }
        let mut out = [0usize; STACK_SCAN_MAX];
        assert_eq!(scan_stack(&stack, &code, start, &mut out), STACK_SCAN_MAX);
    }

    #[test]
    fn a_pe_header_gives_the_code_and_the_image_size() {
        // PE32+: "MZ", e_lfanew 0x80, "PE\0\0", a 20-byte file header, then the optional header at 0x98.
        let mut head = vec![0u8; 0x200];
        head[0..2].copy_from_slice(b"MZ");
        head[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        head[0x80..0x84].copy_from_slice(b"PE\0\0");
        head[0x98..0x9a].copy_from_slice(&0x20bu16.to_le_bytes());
        head[0x9c..0xa0].copy_from_slice(&0x3000u32.to_le_bytes());
        head[0xac..0xb0].copy_from_slice(&0x1000u32.to_le_bytes());
        head[0xd0..0xd4].copy_from_slice(&0x8000u32.to_le_bytes());
        assert_eq!(pe_layout(&head), Some(PeLayout { code_rva: 0x1000, code_size: 0x3000, image_size: 0x8000 }));
        // PE32: the same fields, with the magic 0x10b.
        head[0x98..0x9a].copy_from_slice(&0x10bu16.to_le_bytes());
        assert!(pe_layout(&head).is_some());
        // Not a PE image.
        head[0x80..0x84].copy_from_slice(b"XX\0\0");
        assert_eq!(pe_layout(&head), None);
        assert_eq!(pe_layout(b"MZ"), None);
    }

    /// The child: when `RAZDOR_NATIVE_CHILD` names a file, arm there and jump to data. The parent
    /// starts this test again as that child (Windows x86_64) and reads the report it wrote.
    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn a_windows_native_crash_writes_the_report() {
        /// Data, not code: a jump here is an execute access violation.
        static DATA: [u8; 16] = [0x90; 16];
        /// Calls `addr` as a function: the return address is pushed on the stack the fault leaves.
        #[inline(never)]
        fn jump_to(addr: usize) {
            // SAFETY: a deliberate jump to non-executable data, to test the handler; it ends the child.
            let f = unsafe { std::mem::transmute::<usize, extern "C" fn()>(addr) };
            f();
        }
        if let Some(path) = std::env::var_os("RAZDOR_NATIVE_CHILD") {
            arm(Path::new(&path));
            jump_to(std::hint::black_box(DATA.as_ptr() as usize));
            return;
        }
        let dir: PathBuf = std::env::temp_dir().join(format!("razdor-native-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a temp folder");
        let file = dir.join("crash-pending.json");
        let out = std::process::Command::new(std::env::current_exe().expect("the test binary"))
            .args([
                "--exact",
                "telemetry::native::tests::a_windows_native_crash_writes_the_report",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("RAZDOR_NATIVE_CHILD", &file)
            .output()
            .expect("the child runs");
        let child = format!(
            "{}; stdout: {:?}; stderr: {:?}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!out.status.success(), "the child died of the exception: {child}");
        let bytes = std::fs::read(&file).unwrap_or_else(|e| panic!("the child wrote no report ({e}); child: {child}"));
        let _ = std::fs::remove_dir_all(&dir);
        let p = parse(&bytes);
        let text = p.panic_text;
        assert!(text.starts_with("native crash: Windows exception 0xC0000005"), "{text}");
        assert!(text.contains("\naccess: execute\n"), "{text}");
        assert!(text.contains("\nthread: arming\n"), "{text}");
        assert!(text.contains("\nmemory: "), "{text}");
        // "memory: <phys free> of <phys total> MB free, ...": the total is the third word.
        let total: u64 = text.lines().find_map(|l| l.strip_prefix("memory: "))
            .and_then(|m| m.split(' ').nth(2)).and_then(|t| t.parse().ok()).expect("the physical total in MB");
        assert!(total > 0, "{text}");
        let fault = text.lines().find_map(|l| l.strip_prefix("fault address: ")).expect("a fault address line");
        let ip = text.lines().find_map(|l| l.strip_prefix("instruction: ")).expect("an instruction line");
        assert!(ip.starts_with(fault), "the instruction is the faulting address: {text}");
        let scan = text.split("\nstack scan:\n").nth(1).expect("a stack scan");
        assert!(scan.lines().next().is_some_and(|l| l.contains(" razdor+0x")), "a return address: {text}");
        // The frames past Razdor's own (the test harness, the loader's thread start) are named by their image.
        let frames = text.split("\nframes:").nth(1).and_then(|s| s.split("\nstack scan:").next()).expect("a frames section");
        assert!(frames.contains(".dll+0x"), "a frame outside Razdor names its system library: {text}");
    }

    /// The child: when `RAZDOR_MEMORY_CHILD` names a file, arm there and fail a 1 MiB allocation. On
    /// Windows the abort calls no exception filter, so the parent finds no report, and the line the
    /// abort prints to stderr is the only trace (`crash::memory_exit` matches it).
    #[cfg(windows)]
    #[test]
    fn a_windows_memory_exit_writes_no_report() {
        if let Some(path) = std::env::var_os("RAZDOR_MEMORY_CHILD") {
            arm(Path::new(&path));
            let layout = std::alloc::Layout::from_size_align(1 << 20, 8).expect("a layout");
            std::alloc::handle_alloc_error(layout);
        }
        let dir: PathBuf = std::env::temp_dir().join(format!("razdor-memory-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a temp folder");
        let file = dir.join("crash-pending.json");
        let out = std::process::Command::new(std::env::current_exe().expect("the test binary"))
            .args([
                "--exact",
                "telemetry::native::tests::a_windows_memory_exit_writes_no_report",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("RAZDOR_MEMORY_CHILD", &file)
            .output()
            .expect("the child runs");
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        let child = format!("{}; stderr: {:?}", out.status, stderr);
        assert!(!out.status.success(), "the child aborted: {child}");
        assert!(!file.exists(), "an out-of-memory exit writes no report: {child}");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            crate::telemetry::crash::memory_exit(&stderr).as_deref(),
            Some("memory allocation of 1048576 bytes failed"),
            "{child}"
        );
    }

    /// The child: when `RAZDOR_NATIVE_CHILD` names a file, arm there and fault. The parent
    /// (the normal test run) starts this test again as that child and reads the file it wrote.
    #[cfg(all(unix, not(target_os = "android")))]
    #[test]
    fn a_native_segfault_writes_the_report() {
        if let Some(path) = std::env::var_os("RAZDOR_NATIVE_CHILD") {
            arm(Path::new(&path));
            // A real fault, not `raise`: the handler's old action (Rust's own SIGSEGV handler) resets
            // the disposition, and a re-executed fault then ends the process; a raised signal would
            // return to this code and let the child live.
            // SAFETY: a deliberate access violation, to test the handler; it ends the child.
            unsafe { std::ptr::null_mut::<u8>().write_volatile(1) };
            return;
        }
        let dir: PathBuf = std::env::temp_dir().join(format!("razdor-native-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a temp folder");
        let file = dir.join("crash-pending.json");
        // The child's exit status and output go into the failure text, so a CI failure says why
        // the child died (a signal name, what it printed) and not only that no report came.
        let out = std::process::Command::new(std::env::current_exe().expect("the test binary"))
            .args([
                "--exact",
                "telemetry::native::tests::a_native_segfault_writes_the_report",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("RAZDOR_NATIVE_CHILD", &file)
            .output()
            .expect("the child runs");
        let child = format!(
            "{}; stdout: {:?}; stderr: {:?}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!out.status.success(), "the child died of the signal: {child}");
        let bytes = std::fs::read(&file).unwrap_or_else(|e| panic!("the child wrote no report ({e}); child: {child}"));
        let _ = std::fs::remove_dir_all(&dir);
        let p = parse(&bytes);
        assert!(p.panic_text.starts_with("native crash: SIGSEGV"), "{}", p.panic_text);
        assert!(p.panic_text.contains("frames:"));
        // A frame outside the test binary (libc, the Rust runtime's shared objects) is named by its
        // library when the stack has one; the frames inside the test binary keep `razdor+0x`.
        let outside: Vec<&str> = p.panic_text.lines().filter(|l| l.starts_with("0x") && !l.contains("razdor+0x")).collect();
        if !outside.is_empty() {
            assert!(outside.iter().any(|l| l.contains(".so") && l.contains("+0x")), "no frame outside the binary has a library label: {outside:?}");
        }
        println!("native segfault labels: {:?}", p.panic_text.lines().filter(|l| l.starts_with("0x")).collect::<Vec<_>>());
    }
}

#[cfg(test)]
mod job_and_size_tests {
    use super::*;

    fn text_of(r: &Report) -> String {
        let mut out = vec![0u8; REPORT_MAX];
        let n = format_report(&mut out, r);
        assert!(n > 0, "the report fits");
        String::from_utf8(out[..n].to_vec()).unwrap()
    }

    fn plain<'a>(frames: &'a [usize], jobs: [u32; crate::jobs::COUNT]) -> Report<'a> {
        Report {
            kind: Kind::Signal("SIGSEGV"),
            fault: 0x10,
            base: 0x5000,
            end: 0,
            frames,
            screen: b"Menu",
            at: 1_700_000_000,
            hook_entries: 0,
            hook_message: b"",
            access: None,
            instruction: None,
            instruction_lib: None,
            arming_thread: None,
            memory: None,
            scan: None,
            now_ms: 0,
            life: &[],
            libs: &[],
            jobs,
        }
    }

    #[test]
    fn a_report_names_the_running_jobs_on_one_line_before_the_frames() {
        let frames = [0x5100];
        let text = text_of(&plain(&frames, [1, 0, 1, 0, 0]));
        assert!(text.contains(r"\njobs: cloud, music\nframes:"), "{text}");
    }

    #[test]
    fn a_report_with_no_running_job_has_no_jobs_line() {
        let frames = [0x5100];
        let text = text_of(&plain(&frames, [0; crate::jobs::COUNT]));
        assert!(!text.contains("jobs:"), "{text}");
        let all = text_of(&plain(&frames, [1, 1, 1, 1, 0]));
        assert!(all.contains(r"\njobs: cloud, hub, music, session\n"), "{all}");
    }

    #[test]
    fn a_worst_case_report_fits_the_buffer() {
        // 48 frames and 48 scan entries with the longest labels (16 hex digits each), the longest
        // screen name and the longest hook message, every character escaped, and all jobs running.
        let frames: Vec<usize> = (0..FRAMES_MAX).map(|i| usize::MAX - 0x1000 + i).collect();
        let scan: Vec<usize> = (0..STACK_SCAN_MAX).map(|i| usize::MAX - 0x2000 + i).collect();
        let screen = [b'"'; SCREEN_MAX];
        let hook = [b'\\'; HOOK_MSG_MAX];
        let r = Report {
            kind: Kind::Exception(0xC000_0005),
            fault: usize::MAX,
            base: 1,
            end: usize::MAX,
            frames: &frames,
            screen: &screen,
            at: u64::MAX,
            hook_entries: usize::MAX,
            hook_message: &hook,
            access: Some("execute"),
            instruction: Some(usize::MAX),
            instruction_lib: None,
            arming_thread: Some(true),
            memory: Some(crate::mem_probe::SystemMemory {
                phys_free_mb: u64::MAX,
                phys_total_mb: u64::MAX,
                commit_free_mb: u64::MAX,
                commit_total_mb: u64::MAX,
                process_mb: u64::MAX,
            }),
            scan: Some(&scan),
            now_ms: 0,
            life: &[],
            libs: &[],
            jobs: [1; crate::jobs::COUNT],
        };
        let mut out = vec![0u8; REPORT_MAX];
        let n = format_report(&mut out, &r);
        assert!(n > 0 && n <= REPORT_MAX, "the worst case is {n} bytes, the buffer is {REPORT_MAX}");
        let text = String::from_utf8(out[..n].to_vec()).unwrap();
        assert_eq!(text.matches("razdor+0x").count(), FRAMES_MAX + STACK_SCAN_MAX, "every frame and scan entry is labelled");
        assert!(text.contains(r"\njobs: cloud, hub, music, session, effect\n"));
        println!("worst-case report: {n} bytes of {REPORT_MAX}");
    }
}

#[cfg(test)]
mod lifecycle_and_library_tests {
    use super::*;

    fn text_of(r: &Report) -> String {
        let mut out = vec![0u8; REPORT_MAX];
        let n = format_report(&mut out, r);
        assert!(n > 0, "the report fits");
        String::from_utf8(out[..n].to_vec()).unwrap()
    }

    fn plain<'a>(life: &'a [LifeEntry], now_ms: u64, frames: &'a [usize], libs: &'a [LibLabel]) -> Report<'a> {
        Report {
            kind: Kind::Signal("SIGSEGV"),
            fault: 0x10,
            base: 0x1000,
            end: 0x2000,
            frames,
            screen: b"Menu",
            at: 1_700_000_000,
            hook_entries: 0,
            hook_message: b"",
            access: None,
            instruction: None,
            instruction_lib: None,
            arming_thread: None,
            memory: None,
            scan: None,
            jobs: [0; crate::jobs::COUNT],
            now_ms,
            life,
            libs,
        }
    }

    fn lib(name: &[u8], offset: usize) -> LibLabel {
        let mut l = NO_LIB;
        l.len = lib_name(name, &mut l.name);
        l.offset = offset;
        l
    }

    #[test]
    fn a_frame_in_two_segments_is_matched_by_its_offset_and_the_gap_is_not() {
        // A 32-bit address space: the object at 0x4000_0000, two loadable segments.
        let segs = [(0x0usize, 0x1000usize), (0x2000, 0x800)];
        let addr = 0x4000_0000usize;
        assert_eq!(module_offset(0x4000_0800, addr, segs), Some(0x800));
        assert_eq!(module_offset(0x4000_2400, addr, segs), Some(0x2400));
        assert_eq!(module_offset(0x4000_1800, addr, segs), None, "the gap between the segments");
        assert_eq!(module_offset(0x4000_2800, addr, segs), None, "the end is exclusive");
        assert_eq!(module_offset(0x3FFF_FFFF, addr, segs), None, "below the object");
        assert_eq!(module_offset(0x4000_0000, addr, [(usize::MAX, 2)]), None, "a segment past the address space");
    }

    #[test]
    fn a_library_name_is_its_file_name_printable_and_cut() {
        let mut out = [0u8; LIB_NAME_MAX];
        let n = lib_name(b"/data/app/~~x==/io.github.indicozy.razdor-y==/base.apk!/lib/arm64-v8a/libfoo.so", &mut out);
        assert_eq!(&out[..n], b"libfoo.so", "the apk path gives its library's file name");
        let long = [b'a'; 60];
        let n = lib_name(&long, &mut out);
        assert_eq!(n, LIB_NAME_MAX, "a long name is cut to 40 bytes");
        let n = lib_name("lib\u{e9}x\u{4e2d}.so".as_bytes(), &mut out);
        assert_eq!(&out[..n], b"libx.so", "non-ASCII bytes are dropped");
        let n = lib_name(b"lib\"a\\b\n.so", &mut out);
        assert_eq!(&out[..n], b"libab.so", "quotes, backslashes and control characters are dropped");
        assert_eq!(lib_name(b"", &mut out), 0, "an empty name stays empty");
        assert_eq!(lib_name(b"/data/x/", &mut out), 0, "a path ending in '/' has no file name");
    }

    #[test]
    fn a_frame_with_a_library_label_shows_the_name_and_offset_and_others_do_not() {
        let frames = [0x7000usize, 0x9000, 0x1500];
        let libs = [lib(b"libfoo.so", 0x123), NO_LIB, lib(b"libbar.so", 0x40)];
        let text = text_of(&plain(&[], 0, &frames, &libs));
        assert!(text.contains(r"frames:\n0x0000000000007000 libfoo.so+0x123\n0x0000000000009000 ?+0x9000\n0x0000000000001500 razdor+0x500"), "{text}");
        // An empty name stays `?` even when the frame is matched.
        let text = text_of(&plain(&[], 0, &[0x7000], &[lib(b"", 0x9)]));
        assert!(text.contains("0x0000000000007000 ?+0x7000"), "{text}");
    }

    #[test]
    fn the_ring_keeps_the_last_events_newest_first_and_wraps() {
        let mut slots = [0u64; LIFE_SLOTS];
        slots[0] = pack_life(Life::Pause, 10);
        slots[1] = pack_life(Life::Resume, 20);
        slots[2] = pack_life(Life::SurfaceCreated, 30);
        let mut out = [LifeEntry { name: "", at_ms: 0 }; LIFE_SLOTS + 1];
        let n = life_entries(3, &slots, 0, &mut out);
        let names: Vec<(&str, u64)> = out[..n].iter().map(|e| (e.name, e.at_ms)).collect();
        assert_eq!(names, [("surface created", 30), ("resume", 20), ("pause", 10)]);

        // Ten events into eight slots: the first two are gone, the order is still newest first.
        let mut slots = [0u64; LIFE_SLOTS];
        for i in 0..10usize {
            slots[i % LIFE_SLOTS] = pack_life(Life::SurfaceChanged, i as u64 * 10);
        }
        let n = life_entries(10, &slots, 0, &mut out);
        let ms: Vec<u64> = out[..n].iter().map(|e| e.at_ms).collect();
        assert_eq!(ms, [90, 80, 70, 60, 50, 40, 30, 20]);
    }

    #[test]
    fn the_frame_end_sits_among_the_events_by_time_and_an_empty_ring_gives_nothing() {
        let mut slots = [0u64; LIFE_SLOTS];
        slots[0] = pack_life(Life::Pause, 240);
        slots[1] = pack_life(Life::SurfaceDestroyed, 999);
        let mut out = [LifeEntry { name: "", at_ms: 0 }; LIFE_SLOTS + 1];
        let n = life_entries(2, &slots, 997 + 1, &mut out);
        let names: Vec<&str> = out[..n].iter().map(|e| e.name).collect();
        assert_eq!(names, ["surface destroyed", "frame end", "pause"]);
        assert_eq!(life_entries(0, &[0; LIFE_SLOTS], 0, &mut out), 0);
        assert_eq!(unpack_life(0), None);
        assert_eq!(unpack_life(pack_life(Life::SurfaceDestroyed, 5)), Some((Life::SurfaceDestroyed, 5)));
        assert_eq!(Life::from_code(4), Some(Life::SurfaceDestroyed));
        assert_eq!(Life::from_code(5), None);
        assert_eq!(Life::from_code(-1), None);
    }

    #[test]
    fn the_lifecycle_line_gives_ages_before_the_frames_and_after_for_newer_events() {
        let life = [
            LifeEntry { name: "frame end", at_ms: 997 },
            LifeEntry { name: "surface destroyed", at_ms: 999 },
            LifeEntry { name: "pause", at_ms: 760 },
        ];
        let text = text_of(&plain(&life, 1000, &[0x1500], &[]));
        assert!(text.contains(r"\nlifecycle: frame end 3 ms, surface destroyed 1 ms, pause 240 ms\nframes:"), "{text}");
        let late = [LifeEntry { name: "frame end", at_ms: 1005 }];
        let text = text_of(&plain(&late, 1000, &[], &[]));
        assert!(text.contains(r"\nlifecycle: frame end after\nframes:"), "{text}");
    }

    #[test]
    fn an_empty_ring_gives_no_lifecycle_line() {
        let text = text_of(&plain(&[], 1000, &[0x1500], &[]));
        assert!(!text.contains("lifecycle:"), "{text}");
    }

    #[test]
    fn a_worst_case_report_with_library_names_and_a_full_lifecycle_line_fits_the_buffer() {
        // 48 frames, each named by a 40-byte file name and a 16-digit offset, nine lifecycle events
        // (the ring and the frame end) with the longest name and the largest ages, and all jobs.
        let frames: Vec<usize> = (0..FRAMES_MAX).map(|i| 0x7f00_0000_0000 + i * 0x1000).collect();
        let libs: Vec<LibLabel> = (0..FRAMES_MAX).map(|_| lib(&[b'a'; 35].iter().chain(b".so").copied().collect::<Vec<u8>>(), usize::MAX)).collect();
        let life: Vec<LifeEntry> = (0..=LIFE_SLOTS).map(|_| LifeEntry { name: "surface destroyed", at_ms: 0 }).collect();
        let hook = [b'\\'; HOOK_MSG_MAX];
        let r = Report {
            kind: Kind::Signal("SIGSEGV"),
            fault: usize::MAX,
            base: 1,
            end: 2,
            frames: &frames,
            screen: &[b'"'; SCREEN_MAX],
            at: u64::MAX,
            hook_entries: usize::MAX,
            hook_message: &hook,
            access: None,
            instruction: Some(usize::MAX),
            instruction_lib: None,
            arming_thread: None,
            memory: Some(crate::mem_probe::SystemMemory {
                phys_free_mb: u64::MAX,
                phys_total_mb: u64::MAX,
                commit_free_mb: u64::MAX,
                commit_total_mb: u64::MAX,
                process_mb: u64::MAX,
            }),
            scan: None,
            jobs: [1; crate::jobs::COUNT],
            now_ms: u64::MAX,
            life: &life,
            libs: &libs,
        };
        let mut out = vec![0u8; REPORT_MAX];
        let n = format_report(&mut out, &r);
        assert!(n > 0 && n <= REPORT_MAX, "the worst case is {n} bytes, the buffer is {REPORT_MAX}");
        let text = String::from_utf8(out[..n].to_vec()).unwrap();
        assert_eq!(text.matches(".so+0x").count(), FRAMES_MAX, "every frame is named");
        assert!(text.contains(r"\nlifecycle: surface destroyed 18446744073709551615 ms,"), "{text}");
        println!("worst-case library report: {n} bytes of {REPORT_MAX}");
    }

    #[test]
    fn a_worst_case_windows_report_with_everything_fits_the_buffer() {
        // 48 named frames, 48 stack scan entries (Razdor's, 16 digits each), a named instruction, the
        // lifecycle line with nine events, the largest memory figures, all jobs and the hook message.
        let frames: Vec<usize> = (0..FRAMES_MAX).map(|i| usize::MAX - 0x1000 + i).collect();
        let scan: Vec<usize> = (0..STACK_SCAN_MAX).map(|i| usize::MAX - 0x3000 + i).collect();
        let name = [b'a'; 35].iter().chain(b".dll").copied().collect::<Vec<u8>>();
        let libs: Vec<LibLabel> = (0..FRAMES_MAX).map(|_| lib(&name, usize::MAX)).collect();
        let instruction_lib = lib(&name, usize::MAX);
        let life: Vec<LifeEntry> = (0..=LIFE_SLOTS).map(|_| LifeEntry { name: "surface destroyed", at_ms: 0 }).collect();
        let hook = [b'\\'; HOOK_MSG_MAX];
        let r = Report {
            kind: Kind::Exception(0xC000_0005),
            fault: usize::MAX,
            base: 1,
            end: usize::MAX - 0x2000,
            frames: &frames,
            screen: &[b'"'; SCREEN_MAX],
            at: u64::MAX,
            hook_entries: usize::MAX,
            hook_message: &hook,
            access: Some("execute"),
            instruction: Some(usize::MAX),
            instruction_lib: Some(&instruction_lib),
            arming_thread: Some(true),
            memory: Some(crate::mem_probe::SystemMemory {
                phys_free_mb: u64::MAX,
                phys_total_mb: u64::MAX,
                commit_free_mb: u64::MAX,
                commit_total_mb: u64::MAX,
                process_mb: u64::MAX,
            }),
            scan: Some(&scan),
            jobs: [1; crate::jobs::COUNT],
            now_ms: u64::MAX,
            life: &life,
            libs: &libs,
        };
        let mut out = vec![0u8; REPORT_MAX];
        let n = format_report(&mut out, &r);
        assert!(n > 0 && n <= REPORT_MAX, "the worst case is {n} bytes, the buffer is {REPORT_MAX}");
        let text = String::from_utf8(out[..n].to_vec()).unwrap();
        let named = format!(" {}+0x", String::from_utf8_lossy(&name));
        assert_eq!(text.matches(&named).count(), FRAMES_MAX + 1, "every frame and the instruction are named: {text}");
        assert_eq!(text.matches("razdor+0x").count(), STACK_SCAN_MAX, "every scan entry is Razdor's: {text}");
        println!("worst-case windows report: {n} bytes of {REPORT_MAX}");
    }

    #[test]
    fn a_windows_library_name_is_the_file_name_after_the_last_backslash() {
        let path: Vec<u16> = r"\Device\HarddiskVolume3\Games\razdor\libx.dll".encode_utf16().collect();
        let mut out = [0u8; LIB_NAME_MAX];
        let n = windows_lib_name(&path, &mut out);
        assert_eq!(&out[..n], b"libx.dll");
        let bare: Vec<u16> = "plain.dll".encode_utf16().collect();
        let n = windows_lib_name(&bare, &mut out);
        assert_eq!(&out[..n], b"plain.dll");
    }

    #[test]
    fn a_windows_library_name_has_question_marks_for_non_ascii_and_quotes_and_is_cut() {
        let path: Vec<u16> = "a\u{e9}\"\u{1F600}b.dll".encode_utf16().collect();
        let mut out = [0u8; LIB_NAME_MAX];
        let n = windows_lib_name(&path, &mut out);
        // 'é' and '"' are one unit each, the emoji is a surrogate pair (two units): four '?'.
        assert_eq!(&out[..n], b"a????b.dll");
        let long: Vec<u16> = "x".repeat(60).encode_utf16().collect();
        let n = windows_lib_name(&long, &mut out);
        assert_eq!(n, LIB_NAME_MAX);
        assert!(out.iter().all(|&b| b == b'x'));
    }
}
