//! The studio's build thread: runs a rebuild's two stages off the window's thread ([`super::build`]).
//! Jobs carry a generation number. Each job's fast stage is sent as soon as it is ready; its slow
//! stage (the checks, the story walk) runs next, unless a newer job is already queued: then the slow
//! stage is skipped and the newer job starts. The window applies a stage only when its generation is
//! newer than the last one applied ([`Gate`]).

use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use std::time::Duration;

use super::build::{self, Fast, Job, Slow};
use crate::pack::diag::Report;
use crate::pack::load::Package;
use crate::pack::reach::Site;

/// A finished stage and the generation it was asked with.
pub enum Done {
    /// The fast stage: the package, or why the folder could not be read.
    Fast(u64, Result<Box<Fast>, String>),
    /// The slow stage of a job whose fast stage was sent, and no newer job was queued.
    Slow(u64, Slow),
}

/// The stages a worker runs. The window's worker runs [`Real`]; the tests run their own.
pub trait Stages {
    fn fast(&self, job: Job) -> Result<Fast, String>;
    fn check(&self, package: &Package) -> Report;
    fn unreached(&self, package: &Package, map: &str) -> Option<Vec<Site>>;
}

/// The real stages: [`build`]'s.
pub struct Real;

impl Stages for Real {
    fn fast(&self, job: Job) -> Result<Fast, String> {
        build::run_fast(job)
    }
    fn check(&self, package: &Package) -> Report {
        build::check_stage(package)
    }
    fn unreached(&self, package: &Package, map: &str) -> Option<Vec<Site>> {
        build::unreached_stage(package, map)
    }
}

/// The worker: jobs go in, results come out, in generation order.
pub struct Worker {
    jobs: Sender<(u64, Job)>,
    results: Receiver<Done>,
}

impl Worker {
    /// Starts the thread. It ends when the worker is dropped.
    pub fn start() -> Worker {
        let (jobs, job_rx) = channel::<(u64, Job)>();
        let (result_tx, results) = channel::<Done>();
        thread::Builder::new()
            .name("studio-build".into())
            .spawn(move || serve(&job_rx, &result_tx, &Real))
            .expect("the studio's build thread starts");
        Worker { jobs, results }
    }

    /// Queues a job of generation `gen`.
    pub fn send(&self, gen: u64, job: Job) {
        // A worker whose thread ended has nothing to run the job: the result never comes, and the
        // window keeps its last good state.
        let _ = self.jobs.send((gen, job));
    }

    /// A finished stage, if one is ready.
    pub fn try_recv(&self) -> Option<Done> {
        self.results.try_recv().ok()
    }

    /// Waits up to `timeout` for a finished stage (the snapshot waits for its build).
    pub fn recv_timeout(&self, timeout: Duration) -> Option<Done> {
        self.results.recv_timeout(timeout).ok()
    }
}

/// The newest of `first` and the jobs queued behind it: only that one runs.
fn newest(jobs: &Receiver<(u64, Job)>, first: (u64, Job)) -> (u64, Job) {
    let mut cur = first;
    while let Ok(newer) = jobs.try_recv() {
        cur = newer;
    }
    cur
}

/// The worker's loop, until the jobs' channel closes or the results' receiver is gone.
pub fn serve(jobs: &Receiver<(u64, Job)>, out: &Sender<Done>, stages: &dyn Stages) {
    let mut next: Option<(u64, Job)> = None;
    loop {
        let Some(first) = next.take().or_else(|| jobs.recv().ok()) else { return };
        let (gen, job) = newest(jobs, first);
        let fast = match stages.fast(job) {
            Ok(fast) => fast,
            Err(e) => {
                if out.send(Done::Fast(gen, Err(e))).is_err() {
                    return;
                }
                continue;
            }
        };
        let package = fast.package.clone();
        let map = fast.map.clone();
        if out.send(Done::Fast(gen, Ok(Box::new(fast)))).is_err() {
            return;
        }
        // The slow stage, unless a newer job is already queued (it starts instead, after a check of
        // the queue between the checks and the story walk).
        if let Ok(newer) = jobs.try_recv() {
            next = Some(newer);
            continue;
        }
        let report = stages.check(&package);
        if let Ok(newer) = jobs.try_recv() {
            next = Some(newer);
            continue;
        }
        let unreached = map.as_deref().and_then(|m| stages.unreached(&package, m));
        let slow = Slow { map, report, unreached };
        if out.send(Done::Slow(gen, slow)).is_err() {
            return;
        }
    }
}

/// Which stages the window has applied: the newest fast stage, whether it was taken (a refused one,
/// a stale document, takes no slow stage), and the newest slow stage. A stage of an older generation
/// is never applied.
#[derive(Debug, Default)]
pub struct Gate {
    fast: u64,
    fast_taken: bool,
    slow: u64,
}

impl Gate {
    /// Whether a fast stage of `gen` is newer than the last one. Then the caller says whether it took
    /// it with [`Gate::fast_taken`].
    pub fn fast_is_newer(&mut self, gen: u64) -> bool {
        if gen > self.fast {
            self.fast = gen;
            self.fast_taken = false;
            return true;
        }
        false
    }

    /// Records whether the fast stage of the last generation was taken.
    pub fn set_fast_taken(&mut self, taken: bool) {
        self.fast_taken = taken;
    }

    /// Whether a slow stage of `gen` is to be applied: newer than the last slow stage, of the newest
    /// fast stage, and that fast stage was taken.
    pub fn slow_is_newer(&mut self, gen: u64) -> bool {
        if gen > self.slow && gen == self.fast && self.fast_taken {
            self.slow = gen;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::sync::mpsc::channel;

    use super::*;
    use crate::pack::files::Files;

    fn mk_job(tag: &str) -> Job {
        Job { root: PathBuf::new(), overlays: Vec::new(), map: None, lang: tag.to_string(), install: None }
    }

    fn empty_package() -> std::sync::Arc<Package> {
        std::sync::Arc::new(Package::parse(Files::default()).0)
    }

    /// A stage run on the test thread. The fast stage of job "1" queues job 2 when `queue_second` is
    /// set. It also drops the test's own sender, so the queue closes once job 2 is taken (or at once).
    struct Scripted {
        tx: RefCell<Option<Sender<(u64, Job)>>>,
        queue_second: bool,
        events: RefCell<Vec<String>>,
    }

    impl Stages for Scripted {
        fn fast(&self, job: Job) -> Result<Fast, String> {
            self.events.borrow_mut().push(format!("fast {}", job.lang));
            if job.lang == "1" {
                let tx = self.tx.borrow_mut().take();
                if let (true, Some(tx)) = (self.queue_second, tx) {
                    tx.send((2, mk_job("2"))).unwrap();
                }
            }
            Ok(Fast { package: empty_package(), map: None, compiled: None, stale: Vec::new(), spans: None })
        }
        fn check(&self, _package: &Package) -> Report {
            self.events.borrow_mut().push("check".into());
            Report::default()
        }
        fn unreached(&self, _package: &Package, _map: &str) -> Option<Vec<Site>> {
            None
        }
    }

    /// Runs `serve` over jobs 1 (and 2 when queued by the first's fast stage); returns the results in
    /// the order they were sent, as tags.
    fn run(queue_second: bool) -> (Vec<String>, Vec<String>) {
        let (tx, rx) = channel::<(u64, Job)>();
        let (out, results) = channel::<Done>();
        let stages = Scripted { tx: RefCell::new(Some(tx.clone())), queue_second, events: RefCell::new(Vec::new()) };
        tx.send((1, mk_job("1"))).unwrap();
        drop(tx);
        serve(&rx, &out, &stages);
        drop(out);
        let tags = results
            .iter()
            .map(|d| match d {
                Done::Fast(g, Ok(_)) => format!("F{g}"),
                Done::Fast(g, Err(_)) => format!("E{g}"),
                Done::Slow(g, _) => format!("S{g}"),
            })
            .collect();
        (tags, stages.events.into_inner())
    }

    #[test]
    fn the_fast_result_is_sent_before_the_slow_stage_runs() {
        let (tags, events) = run(false);
        assert_eq!(tags, vec!["F1", "S1"], "the fast result comes first, then the slow one");
        assert_eq!(events, vec!["fast 1", "check"], "the slow stage runs after the fast one was sent");
    }

    #[test]
    fn a_newer_queued_job_skips_the_older_slow_stage() {
        let (tags, events) = run(true);
        assert_eq!(tags, vec!["F1", "F2", "S2"], "job 1's slow stage is skipped, job 2 runs both stages");
        assert_eq!(events, vec!["fast 1", "fast 2", "check"]);
    }

    #[test]
    fn results_come_in_generation_order() {
        let (tags, _) = run(true);
        let gens: Vec<u64> = tags.iter().map(|t| t[1..].parse().unwrap()).collect();
        assert!(gens.windows(2).all(|w| w[0] <= w[1]), "generations never go back: {tags:?}");
    }

    #[test]
    fn the_gate_applies_a_slow_stage_only_for_the_newest_taken_fast_stage() {
        let mut gate = Gate::default();
        assert!(gate.fast_is_newer(1));
        assert!(!gate.fast_is_newer(1), "a fast stage is applied once");
        gate.set_fast_taken(true);
        assert!(gate.slow_is_newer(1));
        assert!(!gate.slow_is_newer(1), "a slow stage is applied once");

        // A refused fast stage takes no slow stage.
        assert!(gate.fast_is_newer(2));
        gate.set_fast_taken(false);
        assert!(!gate.slow_is_newer(2));

        // A slow stage of an older generation than the newest fast stage is dropped.
        assert!(gate.fast_is_newer(3));
        gate.set_fast_taken(true);
        assert!(!gate.slow_is_newer(2));
        assert!(gate.slow_is_newer(3));
    }
}
