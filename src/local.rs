//! Per-thread statics for Razdor, declared with [`local!`]: the same syntax and the same
//! `with` / `set` / `get` / `take` / `replace` / `with_borrow` calls as std's `thread_local!`,
//! but without a TLS key per static.
//!
//! std's `thread_local!` takes one pthread key for each static on Android (Rust's fallback
//! where the target has no native TLS), and bionic gives a process about 128 of them. Razdor has
//! more statics than that, so the army window aborted with "out of TLS keys" on a phone. Here
//! every [`Local`] takes an id on its first use, and all of them share ONE std thread local: a
//! per-thread table of boxed values, indexed by that id.
//!
//! Only this module may use std's `thread_local!` (a test checks it).

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering};

/// The thread pointer of the calling thread (the TLS block's base), on the targets where it is one
/// register read. It is the same value on every call of one thread, and differs between threads
/// while both live. 0 on the other targets, which then have no fast path (`on_main_thread` is false).
#[cfg(all(target_arch = "aarch64", any(target_os = "android", target_os = "linux")))]
fn thread_pointer() -> usize {
    let tp: usize;
    // SAFETY: reads the user thread pointer register `tpidr_el0`; no memory, no stack, no flags.
    unsafe { std::arch::asm!("mrs {}, tpidr_el0", out(reg) tp, options(nomem, nostack, preserves_flags)) };
    tp
}

#[cfg(all(target_arch = "arm", target_os = "android"))]
fn thread_pointer() -> usize {
    let tp: usize;
    // SAFETY: reads CP15's TPIDRURO (user read-only thread ID), which bionic keeps at the TLS block.
    unsafe { std::arch::asm!("mrc p15, 0, {}, c13, c0, 3", out(reg) tp, options(nomem, nostack, preserves_flags)) };
    tp
}

/// Desktop x86_64 has the same kind of pointer in `fs:0`. Only the tests use it, so the fast path
/// is exercised off the phone too; the game never reads it there.
#[cfg(all(test, target_arch = "x86_64", target_os = "linux"))]
fn thread_pointer() -> usize {
    let tp: usize;
    // SAFETY: reads the TCB self-pointer at `fs:0`, which is the thread's TLS base on x86_64 Linux.
    unsafe { std::arch::asm!("mov {}, fs:0", out(reg) tp, options(readonly, nostack, preserves_flags)) };
    tp
}

#[cfg(not(any(
    all(target_arch = "aarch64", any(target_os = "android", target_os = "linux")),
    all(target_arch = "arm", target_os = "android"),
    all(test, target_arch = "x86_64", target_os = "linux"),
)))]
fn thread_pointer() -> usize {
    0
}

/// The thread pointer of the thread that called `mark_main_thread` (0 until then, and 0 forever on
/// the targets without a fast path).
static MAIN: AtomicUsize = AtomicUsize::new(0);

/// Set by the first `mark_main_thread` call and never cleared: marking happens once per process.
static MARKED: AtomicBool = AtomicBool::new(false);

/// Whether the calling thread is the marked main thread (never true while `MAIN` is 0).
fn on_main_thread() -> bool {
    let me = thread_pointer();
    me != 0 && me == MAIN.load(Ordering::Relaxed)
}

/// Marks the calling thread as the main thread: from now on its `local!` reads may skip the table
/// (see [`Local::slot`]). Once per process: the first call marks its thread, every later call (on
/// any thread) does nothing, because the addresses cached on the marked thread belong to it alone.
/// Call it first thing in the game's main, on the thread that draws.
pub fn mark_main_thread() {
    if MARKED.swap(true, Ordering::AcqRel) {
        return;
    }
    // On a target without a fast path this stores 0, so nothing is ever marked there.
    MAIN.store(thread_pointer(), Ordering::Release);
}

/// This thread's values as the table: slot `id` holds the value of the local with that id.
/// Its `Drop` runs before the boxes drop (when the thread ends), and on the marked thread it turns
/// the fast path off first: from then on no `Local` hands out a cached address, and the table
/// answers `try_with` with `None` (the table is gone then).
struct Slots(RefCell<Vec<Option<Box<dyn Any>>>>);

impl Deref for Slots {
    type Target = RefCell<Vec<Option<Box<dyn Any>>>>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for Slots {
    fn drop(&mut self) {
        if on_main_thread() {
            MAIN.store(0, Ordering::Release);
        }
    }
}

thread_local! {
    /// This thread's values. The one std thread local of the crate, so one TLS key.
    static SLOTS: Slots = const { Slots(RefCell::new(Vec::new())) };
}

/// The ids handed out so far (0 is "no id yet").
static NEXT_ID: AtomicUsize = AtomicUsize::new(1);

/// The address of the value of slot `id` in `slots`, if the slot is made and holds a `T` (None otherwise).
fn value_in<T: 'static>(slots: &[Option<Box<dyn Any>>], id: usize) -> Option<*const T> {
    let boxed = slots.get(id)?.as_ref()?;
    boxed.downcast_ref::<T>().map(|value| value as *const T)
}

/// One per-thread value of type `T`, made by `init` on the thread's first use. Declare it with
/// [`local!`]; the value lives in the thread's table until the thread ends, and is dropped then.
pub struct Local<T: 'static> {
    /// The id in the table (0 until the first use).
    id: AtomicUsize,
    init: fn() -> T,
    /// This local's value on the marked main thread, once that thread has looked it up in the
    /// table (null before). Written by the marked thread only, and read only by it: the other
    /// threads never take the fast path, so the cache is never seen elsewhere.
    main: AtomicPtr<T>,
}

impl<T: 'static> Local<T> {
    /// A local whose value `init` makes (the macro passes a closure, which coerces to `fn`).
    pub const fn new(init: fn() -> T) -> Local<T> {
        Local { id: AtomicUsize::new(0), init, main: AtomicPtr::new(std::ptr::null_mut()) }
    }

    /// This local's id in the tables: taken on the first use, the same on every thread.
    fn id(&self) -> usize {
        let id = self.id.load(Ordering::Acquire);
        if id != 0 {
            return id;
        }
        let fresh = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        match self.id.compare_exchange(0, fresh, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => fresh,
            Err(taken) => taken,
        }
    }

    /// The address of this thread's value, made first when it is not there yet. The box is
    /// never moved or freed before the thread ends, so the address stays valid.
    ///
    /// On the marked main thread the address is cached in `main` after the first lookup, and then
    /// returned without the table. Why that is sound: the cached box is in this thread's table, and
    /// the table's `Slots` drop turns `MAIN` to 0 before it frees any box, so `on_main_thread` is
    /// false from then on and the cache is not read after the box is gone. A `Local` is a static, so
    /// the marked thread's cache never outlives the thread's table, except in tests, which use a
    /// fresh `Local` for each marked thread.
    fn slot(&self) -> *const T {
        if on_main_thread() {
            let cached = self.main.load(Ordering::Relaxed);
            if !cached.is_null() {
                return cached;
            }
            let value = self.slot_in_table();
            self.main.store(value as *mut T, Ordering::Relaxed);
            return value;
        }
        self.slot_in_table()
    }

    /// The address of this thread's value through the table (the path every thread takes; the
    /// marked thread takes it once per local).
    fn slot_in_table(&self) -> *const T {
        let id = self.id();
        // The hit path (every access after the first on this thread) takes the table once.
        if let Some(value) = SLOTS.with(|slots| value_in(&slots.borrow(), id)) {
            return value;
        }
        // Made outside the table's borrow: `init` may use other locals.
        let made: Box<dyn Any> = Box::new((self.init)());
        SLOTS.with(|slots| {
            let mut slots = slots.borrow_mut();
            if slots.len() <= id {
                slots.resize_with(id + 1, || None);
            }
            if slots[id].is_none() {
                slots[id] = Some(made);
            }
        });
        SLOTS.with(|slots| value_in(&slots.borrow(), id)).expect("a slot holds its own local's type")
    }

    /// Runs `f` on this thread's value. Nested calls on other locals (or this one) are fine:
    /// the table is not borrowed while `f` runs.
    pub fn with<R>(&'static self, f: impl FnOnce(&T) -> R) -> R {
        let value = self.slot();
        // SAFETY: the box behind `value` lives in this thread's table until the thread ends,
        // and nothing takes it out of the table: only `&T` is handed out, so the value is
        // never moved or dropped while `f` runs (its mutation goes through the cell types).
        f(unsafe { &*value })
    }

    /// Runs `f` on this thread's value when the table is still there, else `None`: like
    /// `LocalKey::try_with`. For the code that can run while the thread's values are being
    /// destroyed (the panic hook, backlog 1721), where `with` would panic.
    pub fn try_with<R>(&'static self, f: impl FnOnce(&T) -> R) -> Option<R> {
        // The one std thread local holds every value; destroyed or being destroyed, `with`
        // below would panic.
        if SLOTS.try_with(|_| ()).is_err() {
            return None;
        }
        Some(self.with(f))
    }
}

impl<T: Copy + 'static> Local<Cell<T>> {
    /// The value of the cell (`Cell::get`).
    pub fn get(&'static self) -> T {
        self.with(Cell::get)
    }
}

impl<T: 'static> Local<Cell<T>> {
    /// Stores `value` in the cell (`LocalKey::set`).
    pub fn set(&'static self, value: T) {
        self.with(|cell| cell.set(value))
    }

    /// Stores `value` and returns the old one (`LocalKey::replace`).
    pub fn replace(&'static self, value: T) -> T {
        self.with(|cell| cell.replace(value))
    }

    /// Takes the value out, leaving the default (`LocalKey::take`).
    pub fn take(&'static self) -> T
    where
        T: Default,
    {
        self.with(Cell::take)
    }
}

impl<T: 'static> Local<RefCell<T>> {
    /// Runs `f` on a shared borrow of the cell's value (`LocalKey::with_borrow`).
    pub fn with_borrow<R>(&'static self, f: impl FnOnce(&T) -> R) -> R {
        self.with(|cell| f(&cell.borrow()))
    }

    /// Runs `f` on a mutable borrow of the cell's value (`LocalKey::with_borrow_mut`).
    pub fn with_borrow_mut<R>(&'static self, f: impl FnOnce(&mut T) -> R) -> R {
        self.with(|cell| f(&mut cell.borrow_mut()))
    }

    /// Replaces the cell's value (`LocalKey::set`).
    pub fn set(&'static self, value: T) {
        self.with(|cell| *cell.borrow_mut() = value)
    }

    /// Replaces the cell's value and returns the old one (`LocalKey::replace`).
    pub fn replace(&'static self, value: T) -> T {
        self.with(|cell| cell.replace(value))
    }

    /// Takes the value out, leaving the default (`LocalKey::take`).
    pub fn take(&'static self) -> T
    where
        T: Default,
    {
        self.with(RefCell::take)
    }
}

/// Declares per-thread statics with the syntax of std's `thread_local!`:
///
/// ```ignore
/// local! {
///     /// Doc comments and attributes pass through.
///     pub static COUNT: Cell<u32> = const { Cell::new(0) };
///     static NAME: RefCell<String> = RefCell::new(String::new());
/// }
/// ```
///
/// Each static becomes a `static NAME: Local<T>`; use it as a `thread_local!` static.
#[macro_export]
macro_rules! local {
    () => {};
    ($(#[$attr:meta])* $vis:vis static $name:ident : $t:ty = const { $init:expr } ; $($rest:tt)*) => {
        $(#[$attr])* $vis static $name: $crate::local::Local<$t> = $crate::local::Local::new(|| $init);
        $crate::local!($($rest)*);
    };
    ($(#[$attr:meta])* $vis:vis static $name:ident : $t:ty = $init:expr ; $($rest:tt)*) => {
        $(#[$attr])* $vis static $name: $crate::local::Local<$t> = $crate::local::Local::new(|| $init);
        $crate::local!($($rest)*);
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU8};

    local! {
        static COUNTER: Cell<u32> = const { Cell::new(10) };
        static TEXT: RefCell<String> = RefCell::new(String::from("start"));
    }

    static INITS: AtomicUsize = AtomicUsize::new(0);
    local! {
        static ONCE: RefCell<u32> = { INITS.fetch_add(1, Ordering::SeqCst); RefCell::new(7) };
    }

    local! {
        static OUTER: Cell<u32> = const { Cell::new(1) };
        static INNER: Cell<u32> = const { Cell::new(100) };
    }

    /// Dropped when its thread ends (the table frees it then).
    struct Dropper;
    static DROPPED: AtomicBool = AtomicBool::new(false);
    impl Drop for Dropper {
        fn drop(&mut self) {
            DROPPED.store(true, Ordering::SeqCst);
        }
    }
    local! {
        static DROPS: Dropper = Dropper;
    }

    /// Calls `try_with` on another local when its thread ends: std runs the thread-local
    /// destructors by then, so the table is being destroyed and `try_with` must answer `None`
    /// instead of panicking (backlog 1721: the panic hook runs in this spot too, and a second
    /// panic there aborts the process).
    struct TryInDrop;
    /// 0 = the drop did not run, 1 = `try_with` got `None`, 2 = it got `Some`.
    static TRY_IN_DROP: AtomicU8 = AtomicU8::new(0);
    impl Drop for TryInDrop {
        fn drop(&mut self) {
            let got = TRY_IN_DROP_TARGET.try_with(|_| ());
            TRY_IN_DROP.store(if got.is_none() { 1 } else { 2 }, Ordering::SeqCst);
        }
    }
    local! {
        static TRY_IN_DROP_TARGET: Cell<u32> = const { Cell::new(0) };
        static IN_DROP: TryInDrop = TryInDrop;
    }

    #[test]
    fn each_thread_has_its_own_value() {
        COUNTER.set(3);
        let other = std::thread::spawn(|| {
            let before = COUNTER.get();
            COUNTER.set(99);
            (before, COUNTER.get())
        })
        .join()
        .unwrap();
        assert_eq!(other, (10, 99), "a new thread starts from the initial value");
        assert_eq!(COUNTER.get(), 3, "the other thread did not change this one");
    }

    #[test]
    fn init_runs_once_per_thread_on_first_use() {
        let before = INITS.load(Ordering::SeqCst);
        ONCE.with_borrow(|v| assert_eq!(*v, 7));
        ONCE.with_borrow_mut(|v| *v += 1);
        ONCE.with_borrow(|v| assert_eq!(*v, 8));
        assert_eq!(INITS.load(Ordering::SeqCst) - before, 1, "the init ran once for this thread");
        std::thread::spawn(|| ONCE.with_borrow(|v| assert_eq!(*v, 7))).join().unwrap();
        assert_eq!(INITS.load(Ordering::SeqCst) - before, 2, "another thread makes its own");
    }

    #[test]
    fn nested_with_on_other_locals_works() {
        let sum = OUTER.with(|o| {
            let before = o.get();
            INNER.with(|i| {
                // Setting the outer local inside the inner call is fine too.
                OUTER.set(5);
                before + i.get()
            })
        });
        assert_eq!(sum, 101);
        assert_eq!(OUTER.get(), 5);
    }

    #[test]
    fn cell_and_refcell_helpers() {
        assert_eq!(COUNTER.replace(4), 10);
        assert_eq!(COUNTER.get(), 4);
        assert_eq!(COUNTER.take(), 4);
        assert_eq!(COUNTER.get(), 0);
        TEXT.set("abc".to_string());
        assert_eq!(TEXT.replace("xyz".to_string()), "abc");
        TEXT.with_borrow_mut(|s| s.push('!'));
        assert_eq!(TEXT.with_borrow(|s| s.clone()), "xyz!");
        assert_eq!(TEXT.take(), "xyz!");
        assert_eq!(TEXT.with_borrow(|s| s.len()), 0);
    }

    #[test]
    fn values_are_dropped_when_the_thread_ends() {
        assert!(!DROPPED.load(Ordering::SeqCst));
        std::thread::spawn(|| DROPS.with(|_| ())).join().unwrap();
        assert!(DROPPED.load(Ordering::SeqCst), "the thread's value was dropped with the thread");
    }

    #[test]
    fn try_with_is_none_while_the_thread_values_are_dropped() {
        // The thread must end without a panic: its table is destroyed, and the drop of its
        // value asks another local with `try_with` (backlog 1721).
        std::thread::spawn(|| IN_DROP.with(|_| ())).join().unwrap();
        assert_eq!(
            TRY_IN_DROP.load(Ordering::SeqCst),
            1,
            "inside the thread-local destructors `try_with` must answer None"
        );
    }

    /// Fails if std's `thread_local!` comes back anywhere in `src/` but here: each one takes a
    /// TLS key, and Android has about 128 of them for the whole process.
    #[test]
    fn no_std_thread_local_outside_this_module() {
        fn walk(dir: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("local.rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    if text.contains("thread_local!") {
                        found.push(path.display().to_string());
                    }
                }
            }
        }
        let mut found = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
        assert!(found.is_empty(), "use razdor's local! instead of thread_local! in: {found:?}");
    }
}

/// The tests of the main thread's fast path. They need a target whose `thread_pointer` is real
/// (x86_64 under cfg(test), or aarch64 Linux); the once-only state is process-wide, so they run
/// under one lock, and each marked thread uses its own `Local`s: a cached address outlives its
/// thread's table only in a test, and no other thread reads it.
#[cfg(all(test, target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
mod main_thread {
    use super::*;
    use std::sync::Mutex;

    /// Serialises the tests that mark a thread (the once-only state is process-wide).
    static MARK_LOCK: Mutex<()> = Mutex::new(());

    /// Clears the once-only state so a test can mark its thread. Called under `MARK_LOCK`.
    fn reset_marking() {
        MARKED.store(false, Ordering::SeqCst);
        MAIN.store(0, Ordering::SeqCst);
    }

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        MARK_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    local! {
        static FAST: Cell<u32> = const { Cell::new(0) };
        static FAST_TEXT: RefCell<String> = RefCell::new(String::from("fast"));
        static ENDED_TARGET: Cell<u32> = const { Cell::new(0) };
        static ENDED_IN_DROP: EndedInDrop = EndedInDrop;
    }

    /// 0 = its drop did not run, 1 = `try_with` got `None` in it, 2 = it got `Some`.
    static ENDED_RESULT: AtomicUsize = AtomicUsize::new(0);

    /// Asks another local with `try_with` when the marked thread ends.
    struct EndedInDrop;
    impl Drop for EndedInDrop {
        fn drop(&mut self) {
            let got = ENDED_TARGET.try_with(|_| ());
            ENDED_RESULT.store(if got.is_none() { 1 } else { 2 }, Ordering::SeqCst);
        }
    }

    #[test]
    fn fast_and_slow_path_give_the_same_value() {
        let _guard = lock();
        reset_marking();
        mark_main_thread();
        assert!(on_main_thread(), "the marking thread is the main thread");
        FAST.set(41);
        assert!(!FAST.main.load(Ordering::Relaxed).is_null(), "the first lookup cached the address");
        assert_eq!(FAST.slot(), FAST.slot_in_table(), "the cached and the table's address are the same");
        FAST.set(42);
        assert_eq!(FAST.get(), 42);
        assert_eq!(FAST.slot(), FAST.slot_in_table());
        reset_marking();
    }

    #[test]
    fn another_thread_gets_its_own_value_while_main_is_marked() {
        let _guard = lock();
        reset_marking();
        mark_main_thread();
        FAST_TEXT.set("main".to_string());
        let other = std::thread::spawn(|| {
            let before = FAST_TEXT.with_borrow(|s| s.clone());
            FAST_TEXT.set("other".to_string());
            (before, FAST_TEXT.with_borrow(|s| s.clone()))
        })
        .join()
        .unwrap();
        assert_eq!(other, ("fast".to_string(), "other".to_string()), "a new thread starts from init");
        assert_eq!(FAST_TEXT.with_borrow(|s| s.clone()), "main", "the marked thread kept its value");
        reset_marking();
    }

    #[test]
    fn a_marked_thread_that_ends_turns_the_fast_path_off() {
        let _guard = lock();
        reset_marking();
        let ended = std::thread::spawn(|| {
            mark_main_thread();
            ENDED_IN_DROP.with(|_| ());
            on_main_thread()
        })
        .join()
        .unwrap();
        assert!(ended, "the spawned thread was the marked one");
        assert_eq!(MAIN.load(Ordering::SeqCst), 0, "the table's drop turned the fast path off");
        assert_eq!(
            ENDED_RESULT.load(Ordering::SeqCst),
            1,
            "in the drop of the marked thread's value, try_with answers None"
        );
        mark_main_thread();
        assert_eq!(MAIN.load(Ordering::SeqCst), 0, "a mark after the end does nothing");
        reset_marking();
    }

    #[test]
    fn a_second_mark_is_ignored() {
        let _guard = lock();
        reset_marking();
        mark_main_thread();
        let first = MAIN.load(Ordering::SeqCst);
        assert_eq!(first, thread_pointer(), "the first mark stores this thread");
        let other = std::thread::spawn(|| {
            mark_main_thread();
            thread_pointer()
        })
        .join()
        .unwrap();
        assert_ne!(other, first, "the other thread has its own pointer");
        assert_eq!(MAIN.load(Ordering::SeqCst), first, "a second mark, on another thread, does nothing");
        mark_main_thread();
        assert_eq!(MAIN.load(Ordering::SeqCst), first, "nor does one on this thread");
        reset_marking();
    }
}
