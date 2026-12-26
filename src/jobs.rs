//! Background jobs: which of them are running, for the log and for the native crash report.
//!
//! A job starts with [`begin`], which returns a [`Guard`]. Dropping the guard ends the job, also
//! while a panic unwinds. The running jobs are counted in static atomics, so the native crash
//! handler can read them without a lock. Start and end lines go to the log, except for the session
//! writer, which runs every 30 seconds and would only fill the log tail.
//!
//! With `RAZDOR_HEAP_CHECK=1`, on Windows every guard drop checks the process heap. A broken heap
//! ends the process on purpose, so the crash handlers report it with the job's name.

use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
#[cfg(windows)]
use std::sync::OnceLock;
use std::time::Instant;

/// The kinds of background job. The names are fixed: they appear in the log and in crash reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Job {
    /// The cloud worker's requests (`cloud::Job`).
    Cloud,
    /// The hub catalog fetch and its retries.
    Hub,
    /// A music track read on the `music-load` thread.
    Music,
    /// The session writer's flush.
    Session,
    /// A battle effect's decode, on the `battle-effects` thread.
    Effect,
}

/// How many kinds of job there are.
pub const COUNT: usize = 5;

impl Job {
    /// Every kind, in the order of the counters.
    pub const ALL: [Job; COUNT] = [Job::Cloud, Job::Hub, Job::Music, Job::Session, Job::Effect];

    /// The name of the job kind, as it appears in the log and in the crash report.
    pub fn name(self) -> &'static str {
        match self {
            Job::Cloud => "cloud",
            Job::Hub => "hub",
            Job::Music => "music",
            Job::Session => "session",
            Job::Effect => "effect",
        }
    }

    /// The slot of this kind in the counters.
    fn slot(self) -> usize {
        self as usize
    }

    /// Whether the start and end of this kind go to the log.
    fn logs(self) -> bool {
        self != Job::Session
    }
}

/// The running jobs of each kind, in the order of [`Job`].
static RUNNING: [AtomicU32; COUNT] = [const { AtomicU32::new(0) }; COUNT];

/// The number of running jobs of each kind, in the order of [`Job`]. Only atomic loads: the native
/// crash handler calls this from a signal context.
pub fn running() -> [u32; COUNT] {
    let mut out = [0; COUNT];
    for (dst, src) in out.iter_mut().zip(RUNNING.iter()) {
        *dst = src.load(SeqCst);
    }
    out
}

/// A running job. Dropping it ends the job.
pub struct Guard {
    job: Job,
    /// The kind and the detail, as the log shows them (`cloud Push`).
    label: String,
    started: Instant,
    counts: &'static [AtomicU32; COUNT],
}

/// Starts a job of `job`'s kind. `detail` says what the job works on; it must never hold a secret
/// (a key, a redeem code, a save id). An empty detail shows the kind alone.
pub fn begin(job: Job, detail: &str) -> Guard {
    begin_on(&RUNNING, job, detail)
}

/// [`begin`] with its own counters, so a test can count without the other jobs of the process.
fn begin_on(counts: &'static [AtomicU32; COUNT], job: Job, detail: &str) -> Guard {
    counts[job.slot()].fetch_add(1, SeqCst);
    let label = if detail.is_empty() { job.name().to_string() } else { format!("{} {detail}", job.name()) };
    if job.logs() {
        crate::diag!("job: {label}: start");
    }
    Guard { job, label, started: Instant::now(), counts }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.counts[self.job.slot()].fetch_sub(1, SeqCst);
        if self.job.logs() {
            let ms = self.started.elapsed().as_millis();
            crate::diag!("job: {}: end, {ms} ms", self.label);
        }
        heap_check(&self.label);
    }
}

/// Whether `RAZDOR_HEAP_CHECK` is `1`. Read once, on the first use.
#[cfg(windows)]
fn heap_check_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("RAZDOR_HEAP_CHECK").is_ok_and(|v| v == "1"))
}

/// With the heap check on, checks the process heap after a job ended. A broken heap is logged with
/// the job's name, and the process is then ended on purpose (see [`end_on_broken_heap`]).
#[cfg(windows)]
fn heap_check(label: &str) {
    if !heap_check_on() {
        return;
    }
    // SAFETY: GetProcessHeap returns the default heap of this process, which is valid while the
    // process runs. HeapValidate with a null block only checks the heap's bookkeeping and reads no
    // caller memory.
    let intact = unsafe {
        use winapi::um::heapapi::{GetProcessHeap, HeapValidate};
        HeapValidate(GetProcessHeap(), 0, std::ptr::null()) != 0
    };
    if !intact {
        crate::diag!("heap check: broken after job {label}");
        end_on_broken_heap();
    }
}

/// Elsewhere the heap check does nothing.
#[cfg(not(windows))]
fn heap_check(_label: &str) {}

/// Ends the process with an access violation, so the crash handlers write their report.
#[cfg(windows)]
fn end_on_broken_heap() {
    // SAFETY: this write to address 0 is deliberate. It faults at once, and the process ends with an
    // access violation that the crash handler reports. Nothing reads or writes memory after it.
    unsafe { std::ptr::write_volatile(std::ptr::null_mut::<u8>(), 0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    static OWN: [AtomicU32; COUNT] = [const { AtomicU32::new(0) }; COUNT];

    fn own(job: Job) -> u32 {
        OWN[job.slot()].load(SeqCst)
    }

    #[test]
    fn the_job_names_are_fixed() {
        let names: Vec<&str> = [Job::Cloud, Job::Hub, Job::Music, Job::Session, Job::Effect].iter().map(|j| j.name()).collect();
        assert_eq!(names, ["cloud", "hub", "music", "session", "effect"]);
    }

    #[test]
    fn a_guard_counts_while_it_lives_and_not_after() {
        let g = begin_on(&OWN, Job::Cloud, "Push");
        assert_eq!(own(Job::Cloud), 1);
        assert_eq!(own(Job::Music), 0);
        assert_eq!(g.label, "cloud Push");
        drop(g);
        assert_eq!(own(Job::Cloud), 0);
    }

    #[test]
    fn a_guard_ends_its_job_when_a_panic_unwinds() {
        let caught = std::panic::catch_unwind(|| {
            let _g = begin_on(&OWN, Job::Hub, "catalog");
            assert_eq!(own(Job::Hub), 1);
            panic!("the job fails");
        });
        assert!(caught.is_err());
        assert_eq!(own(Job::Hub), 0, "the count is back to zero after the panic");
    }

    #[test]
    fn two_guards_of_one_kind_count_twice() {
        let a = begin_on(&OWN, Job::Music, "menu");
        let b = begin_on(&OWN, Job::Music, "town");
        assert_eq!(own(Job::Music), 2);
        drop(a);
        assert_eq!(own(Job::Music), 1);
        drop(b);
        assert_eq!(own(Job::Music), 0);
    }

    #[test]
    fn an_empty_detail_shows_the_kind_alone_and_only_session_is_not_logged() {
        let g = begin_on(&OWN, Job::Session, "");
        assert_eq!(g.label, "session");
        assert!(!Job::Session.logs());
        assert!(Job::Cloud.logs() && Job::Hub.logs() && Job::Music.logs());
    }
}
