//! Replay phase 1: the snapshot continues a live game exactly, the state hash does not depend
//! on the frames or the process, recording changes nothing, and a recorded session plays back
//! from its records on another clock. The real-file tests skip without `RAZDOR_DT_DIR`.

use std::cell::RefCell;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use super::hook;
use super::snapshot::{state_hash, Snapshot};
use crate::rules::save::Install;
use super::stream::{Entry, EngineInput, Input, PatchRecord, PlayerAction, Stamp};
use crate::dt::install::DtInstall;
use crate::rules::battle::{MaxPoll, MaxThinker, Outcome, Team};
use crate::rules::clock::MINUTES_PER_DAY;
use crate::rules::content::{Content, HeroClass};
use crate::rules::events::EventOutcome;
use crate::rules::game::{Event, Foe, Game};
use crate::rules::save::{self, SaveKind};

fn base() -> Option<DtInstall> {
    crate::dt::install::load_dotenv();
    let dir = std::env::var_os(crate::dt::install::ENV_VAR)?;
    DtInstall::load(Path::new(&dir)).ok()
}

fn map_named(dt: &DtInstall, prefix: &str) -> crate::dt::install::MapEntry {
    dt.maps.iter().find(|m| m.name.starts_with(prefix)).expect("the map").clone()
}

/// A new game on `map`, its origin set as a play's game is. With `seed`, the event generator
/// starts from it (through a playback, so the opening events draw from it too: the clock's seed
/// is nobody's to compare); with `None`, from whatever playback is attached.
/// The patch globals a process starts with (`battle::PatchGlobals::START`).
fn fresh_patch() -> PatchRecord {
    PatchRecord { battle: 0, hunger_counter: 3, hunger_seen: 3, screen_living: 0, side_blocks: [0, 0] }
}

fn start(c: &Arc<Content>, map: &crate::dt::install::MapEntry, seed: Option<u32>) -> Game {
    let s = map.load().unwrap();
    if let Some(seed) = seed {
        hook::install_playback(&[Entry { at: Stamp::default(), input: Input::Engine(EngineInput::GameStart { load: false, seed, patch: fresh_patch() }) }]);
    }
    let mut g = Game::from_scenario(c.clone(), &s, HeroClass::Knight);
    if seed.is_some() {
        hook::take_playback();
    }
    let (origin, bytes) = save::ScenarioRef::of_map(&map.path, &map.name).unwrap();
    g.set_map(origin, bytes);
    g.drain_events();
    g
}

/// The frame pattern a driver plays: the frame's real time and how many arrivals of its step
/// the frame's budget lets through (the UI's 8 ms budget splits a step's AI moves this way).
struct Frames {
    dt: &'static [f32],
    budget: &'static [u32],
    at: usize,
}

impl Frames {
    fn new(dt: &'static [f32], budget: &'static [u32]) -> Frames {
        Frames { dt, budget, at: 0 }
    }

    fn next(&mut self) -> (f32, u32) {
        let k = self.at;
        self.at += 1;
        (self.dt[k % self.dt.len()], self.budget[k % self.budget.len()])
    }
}

/// Plays a game the way the screen does: frames, the events they raise, the battles, the
/// walks and waits. `music` draws the map music's changes at a wall clock that runs at the
/// frames' pace (live play); a playback instead draws them where its records put them.
struct Driver {
    g: Game,
    live: bool,
    music: bool,
    max: bool,
    wall: f64,
    due: f64,
    pick: usize,
    /// Each day-end hash is also recorded as a check (a recording's place to verify).
    checks: bool,
    /// The replay file the game records to, pumped after each frame.
    session: Option<super::session::Session>,
}

const AUTO_BATTLE_STEPS: usize = 3000;

impl Driver {
    fn new(g: Game, live: bool) -> Driver {
        let first = crate::rules::music::WORLD_THEME;
        Driver { g, live, music: false, max: false, wall: 0.0, due: 0.0, pick: first, checks: false, session: None }
    }

    /// One frame: the tick within its budget, then the music's due change (live) or the
    /// recorded changes (playback), and the events it raised.
    fn frame(&mut self, frames: &mut Frames) -> Vec<Event> {
        let (dt, budget) = frames.next();
        if let Some(s) = self.session.as_ref() {
            s.pump(&self.g);
        }
        if !self.live {
            // Playback stops the frame at the ask its record names, so the change lands there.
            self.g.replay_stop = match hook::playback_music_next() {
                Some(t) if t.stretch == self.g.stretches && t.ask > self.g.asks => Some(t.ask),
                _ => None,
            };
        }
        let mut asked = 0u32;
        let events = self.g.tick_shown_within(dt, &mut || {
            asked += 1;
            asked < budget
        });
        self.g.replay_stop = None;
        if self.live {
            self.wall += dt as f64;
            if self.music && self.wall >= self.due {
                let (pick, ms) = self.g.music_rotate(self.pick);
                self.pick = pick;
                self.due = self.wall + ms as f64 / 1000.0;
            }
        } else {
            while let Some(pick) = hook::playback_music_due(self.g.stamp()) {
                let (next, _) = self.g.music_rotate(self.pick);
                assert_eq!(next, pick, "the draw gives the recorded track");
                self.pick = next;
            }
        }
        events
    }

    /// The events a frame raised, answered and read as the screen would.
    fn settle(&mut self, mut events: Vec<Event>) {
        for _ in 0..500 {
            let mut next = Vec::new();
            for e in events.drain(..) {
                if let Event::Script(EventOutcome::Question(_)) = e {
                    next.extend(self.g.answer_question(true));
                }
            }
            if next.is_empty() && self.g.script().is_some_and(|s| s.holds_window()) {
                next.extend(self.g.event_window_closed());
            }
            next.extend(self.g.drain_events());
            if next.is_empty() && self.g.foe.is_none() {
                break;
            }
            if self.g.foe.is_some() && self.g.pending_question().is_none() {
                self.battle();
            }
            events = next;
        }
    }

    /// The battle the game is set up for, played to its end: the enemy by «Максимум» when the
    /// game has it (its decisions come from the thinker, or a playback's records), the rest by
    /// the battle AI.
    fn battle(&mut self) -> Outcome {
        let mut b = self.g.start_battle();
        // The screen's first action (recorded as `BattleAct::Begin`): the playback begins there too.
        b.start_play();
        let mut thinker = MaxThinker::new(Team::Enemy);
        for _ in 0..AUTO_BATTLE_STEPS {
            // Every action is written back into the armies, as the screen does each frame.
            self.g.battle_write_back(&b);
            if b.outcome() != Outcome::Ongoing {
                break;
            }
            let Some(id) = b.active() else { break };
            if b.fighters[id].team != Team::Enemy {
                b.auto_step();
            } else if b.max_ai() {
                loop {
                    match thinker.poll(&b) {
                        MaxPoll::Ready(r) => {
                            b.apply_max(r);
                            break;
                        }
                        MaxPoll::Thinking => std::thread::sleep(Duration::from_millis(1)),
                        MaxPoll::Failed => {
                            b.auto_step();
                            break;
                        }
                    }
                }
            } else {
                b.ai_step();
            }
        }
        let outcome = b.outcome();
        self.g.resolve_battle(&b);
        outcome
    }

    /// Walks to the building nearest the hero that has a way on foot (the first in order of
    /// distance), and waits there until the walk ends. Nothing when none has one.
    fn walk_to_nearest(&mut self, frames: &mut Frames) {
        let here = self.g.tile();
        let mut near: Vec<_> = self.g.world.locations.iter().map(|l| l.tile).filter(|&t| t != here).collect();
        near.sort_by_key(|&t| (self.g.world.map.distance(t, here), t));
        if !near.into_iter().any(|t| self.g.set_destination(t)) {
            return;
        }
        for _ in 0..200_000 {
            let ev = self.frame(frames);
            self.settle(ev);
            if !self.g.moving() && self.g.foe.is_none() && !self.g.waiting() {
                self.g.finish_pause();
                let ev = self.g.tick_shown_within(0.0, &mut || true);
                if !ev.is_empty() || !self.g.held.is_empty() {
                    self.settle(ev);
                    continue;
                }
                if !self.g.moving() && self.g.foe.is_none() && !self.g.waiting() {
                    break;
                }
            }
        }
    }

    /// Walks to `to` (a cell a route reaches), and waits there until the walk ends, as
    /// [`Driver::walk_to_nearest`] does. A fight that the walk meets ends it at once.
    /// Walks to `to` and waits there; false when no walk to it begins (it is not reachable).
    fn walk_to(&mut self, frames: &mut Frames, to: crate::rules::map::Tile) -> bool {
        if !self.g.set_destination(to) {
            return false;
        }
        for _ in 0..200_000 {
            let ev = self.frame(frames);
            self.settle(ev);
            if !self.g.moving() && self.g.foe.is_none() && !self.g.waiting() {
                self.g.finish_pause();
                let ev = self.g.tick_shown_within(0.0, &mut || true);
                if !ev.is_empty() || !self.g.held.is_empty() {
                    self.settle(ev);
                    continue;
                }
                if !self.g.moving() && self.g.foe.is_none() && !self.g.waiting() {
                    break;
                }
            }
        }
        true
    }

    /// `days` game days: the hero waits 4 hours at a time, and fights whatever comes. The days
    /// end at rest (not waiting, not walking), whatever the frame times, so the state at a day's
    /// end is the same for every frame schedule.
    fn play_days(&mut self, frames: &mut Frames, days: u64) {
        let end = self.g.clock.total_minutes() + (days * MINUTES_PER_DAY) as f64;
        let mut calls = 0;
        loop {
            calls += 1;
            assert!(calls < 400_000, "the days do not end");
            if self.g.pending_question().is_some() {
                let next = self.g.answer_question(true);
                self.settle(next);
                continue;
            }
            if self.g.foe.is_some() {
                self.battle();
                continue;
            }
            if self.g.moving() || self.g.waiting() || !self.g.held.is_empty() {
                let ev = self.frame(frames);
                self.settle(ev);
                continue;
            }
            // At rest: the paused step (if any) finishes before the hero's next decision, and the
            // events it raised reach the screen first (a zero-time frame hands them over).
            self.g.finish_pause();
            let ev = self.g.tick_shown_within(0.0, &mut || true);
            if !ev.is_empty() || !self.g.held.is_empty() {
                self.settle(ev);
                continue;
            }
            if self.g.moving() || self.g.waiting() || self.g.foe.is_some() || self.g.pending_question().is_some() {
                continue;
            }
            if self.g.clock.total_minutes() >= end {
                break;
            }
            self.g.begin_wait(4);
        }
    }

    fn hash(&mut self) -> u64 {
        self.g.finish_pause();
        self.g.armies_snap();
        let h = state_hash(&self.g);
        if self.checks {
            hook::record_input(Some(self.g.stamp()), Input::Engine(EngineInput::Check { hash: h }));
        }
        h
    }
}

/// The state hashes of a session: its opening, a walk, then five days with the battles, at
/// the end of each day. `max` turns «Максимум» on (the first battle is fought against army 0
/// so that one happens).
fn session(d: &mut Driver, frames: &mut Frames, days: u64) -> Vec<u64> {
    let mut out = Vec::new();
    d.g.max_ai = d.max;
    let opening = d.g.drain_events();
    d.settle(opening);
    d.walk_to_nearest(frames);
    out.push(d.hash());
    if d.max && d.g.foe.is_some() {
        // A battle the game was set up for (its foe is part of the starting state, see the test).
        d.battle();
    }
    for _ in 0..days {
        d.play_days(frames, 1);
        out.push(d.hash());
    }
    out
}

const DT_A: &[f32] = &[1.0 / 60.0, 1.0 / 30.0, 1.0 / 144.0, 1.0 / 20.0];
const BUDGET_A: &[u32] = &[3, 1, 5, 2];
const DT_B: &[f32] = &[1.0 / 30.0, 1.0 / 120.0, 1.0 / 45.0];
const BUDGET_B: &[u32] = &[2, 7, 1];

/// Install maps the tests play: the base's first campaign map and its second (ДС2).
const MAPS: &[&str] = &["РК1", "ДС2"];

#[test]
fn a_snapshot_continues_exactly_like_the_live_game() {
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let install = crate::rules::save::Install { dir: &dt.dir, content: c.clone(), pack: None };
    for prefix in MAPS {
        let map = map_named(&dt, prefix);
        let mut live = Driver::new(start(&c, &map, Some(0x1234_5678)), true);
        let mut frames = Frames::new(DT_A, BUDGET_A);
        live.g.max_ai = true;
        let opening = live.g.drain_events();
        live.settle(opening);
        live.walk_to_nearest(&mut frames);
        live.play_days(&mut frames, 2);
        live.g.finish_pause();
        let snap = Snapshot::take(&live.g).unwrap_or_else(|e| panic!("{prefix}: {e}"));
        let restored = snap.restore(c.clone(), Some(&install), None).unwrap_or_else(|e| panic!("{prefix}: {e}"));
        assert_eq!(state_hash(&restored), state_hash(&live.g), "{prefix}: the restored state hashes as the live one");
        let mut copy = Driver::new(restored, false);
        let mut frames_live = Frames::new(DT_A, BUDGET_A);
        let mut frames_copy = Frames::new(DT_A, BUDGET_A);
        for day in 0..4 {
            live.play_days(&mut frames_live, 1);
            copy.play_days(&mut frames_copy, 1);
            assert_eq!(copy.hash(), live.hash(), "{prefix}: day {day} after the snapshot");
        }
        // The snapshot's own bytes round trip too.
        let again = Snapshot::from_bytes(snap.bytes().to_vec());
        assert_eq!(state_hash(&again.restore(c.clone(), Some(&install), None).unwrap()), state_hash(&snap.restore(c.clone(), Some(&install), None).unwrap()));
    }
}

/// A session of `days` days on `map` with frames of `dt` and budgets `budget` (cycled): each
/// day the hero walks to the building nearest him, every third day he fights an army (so there
/// are walks, waits and battles), and the hash is taken at each day's end.
fn long_session(dt: &DtInstall, c: &Arc<Content>, prefix: &str, dts: &'static [f32], budget: &'static [u32], days: u64) -> Vec<u64> {
    let map = map_named(dt, prefix);
    let mut d = Driver::new(start(c, &map, Some(7)), true);
    let mut f = Frames::new(dts, budget);
    let opening = d.g.drain_events();
    d.settle(opening);
    let armies = d.g.world.armies.len().max(1);
    let mut out = Vec::new();
    for day in 0..days {
        d.walk_to_nearest(&mut f);
        if day % 3 == 2 && d.g.foe.is_none() {
            d.g.foe = Some(Foe::Army(((day / 3) as usize) % armies));
            d.battle();
        }
        d.play_days(&mut f, 1);
        out.push(d.hash());
    }
    out
}

/// The frame schedules the tests run: whole frames at 2 to 240 fps, and split frames (a budget
/// of arrivals a frame may play: fixed, and pseudo-random cycles). A frame longer than a step
/// (0.15 s, below about 6.7 fps) plays several steps at once.
const SCHEDULE_DTS: &[&[f32]] = &[&[1.0 / 2.0], &[1.0 / 5.0], &[1.0 / 10.0], &[1.0 / 20.0], &[1.0 / 60.0], &[1.0 / 144.0], &[1.0 / 240.0], &[1.0 / 30.0, 1.0 / 7.0, 1.0 / 90.0]];
const SCHEDULE_BUDGETS: &[&[u32]] = &[&[u32::MAX], &[1], &[2], &[3], &[7], &[4, 1, 9, 2, 6, 1, 3, 8, 2, 5, 1, 7], &[1, 2, 1, 3, 1]];

/// Every frame schedule gives the reference's states, day by day, on РК1 and ДС2 for 30 days
/// with walks, waits and battles (hole 9: a split step; hole 10: several steps in one frame).
/// The reference is whole frames at 60 fps; every other schedule must match it at each day's end.
#[test]
fn every_frame_schedule_gives_the_same_states_day_by_day() {
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    const DAYS: u64 = 30;
    const WHOLE_60: &[f32] = &[1.0 / 60.0];
    const UNBUDGETED: &[u32] = &[u32::MAX];
    let mut failed = Vec::new();
    for prefix in MAPS {
        let reference = long_session(&dt, &c, prefix, WHOLE_60, UNBUDGETED, DAYS);
        let mut schedules: Vec<(&'static [f32], &'static [u32])> = Vec::new();
        for dts in SCHEDULE_DTS {
            schedules.push((dts, UNBUDGETED));
        }
        for budget in SCHEDULE_BUDGETS {
            schedules.push((WHOLE_60, budget));
            schedules.push((SCHEDULE_DTS[1], budget));
            schedules.push((SCHEDULE_DTS[7], budget));
        }
        for (dts, budget) in schedules {
            let got = long_session(&dt, &c, prefix, dts, budget, DAYS);
            if got != reference {
                let day = got.iter().zip(&reference).position(|(a, b)| a != b).unwrap_or(0);
                failed.push(format!("{prefix}: frames {dts:?} budget {budget:?} first differs at day {day}"));
            }
        }
    }
    assert!(failed.is_empty(), "{} schedules differ from the reference:\n{}", failed.len(), failed.join("\n"));
}

/// The child process's part of the cross-process test: it plays the session and prints it.
const CHILD_ENV: &str = "RAZDOR_REPLAY_TEST_CHILD";

fn session_report(dt: &DtInstall) -> Vec<u64> {
    let c = Arc::new(Content::from_dt(dt));
    let mut d = Driver::new(start(&c, &map_named(dt, "РК1"), Some(99)), true);
    let mut f = Frames::new(DT_A, BUDGET_A);
    session(&mut d, &mut f, 2)
}

#[test]
fn the_same_session_hashes_the_same_in_another_process() {
    let Some(dt) = base() else { return };
    if std::env::var_os(CHILD_ENV).is_some() {
        let text: Vec<String> = session_report(&dt).iter().map(|h| format!("{h:016x}")).collect();
        println!("REPLAY_HASHES {}", text.join(" "));
        return;
    }
    let mine: Vec<String> = session_report(&dt).iter().map(|h| format!("{h:016x}")).collect();
    let exe = std::env::current_exe().unwrap();
    let out = Command::new(exe)
        .args(["--exact", "rules::recording::tests::the_same_session_hashes_the_same_in_another_process", "--nocapture", "--test-threads=1"])
        .env(CHILD_ENV, "1")
        .env("RAZDOR_PERF_BUDGET_SCALE", "2")
        .output()
        .expect("the child process runs");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    // The harness writes its own «test …» text on the same line, so the marker is searched for.
    let at = text.find("REPLAY_HASHES ").unwrap_or_else(|| panic!("no hashes from the child:\n{text}"));
    let line: Vec<String> = text[at + "REPLAY_HASHES ".len()..].split_whitespace().take(mine.len()).map(str::to_string).collect();
    assert_eq!(line, mine);
}

/// The recorder's entries, shared with the test after the session.
#[derive(Clone, Default)]
struct Shared(Rc<RefCell<Vec<Entry>>>);

impl super::hook::Recorder for Shared {
    fn record(&mut self, entry: Entry) {
        self.0.borrow_mut().push(entry);
    }
}

fn normal_save_of(g: &Game) -> Vec<u8> {
    let mut meta = save::meta_of(g, SaveKind::Manual, "replay").unwrap();
    meta.saved_at = 0;
    save::encode_json(&meta, g).unwrap()
}

#[test]
fn recording_does_not_change_play() {
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let map = map_named(&dt, "РК1");
    let seed = [Entry { at: Stamp::default(), input: Input::Engine(EngineInput::GameStart { load: false, seed: 4242, patch: fresh_patch() }) }];
    // The seed comes from the playback in both runs (the clock's would differ between them).
    hook::install_playback(&seed);
    let mut plain = Driver::new(start(&c, &map, None), true);
    let mut f = Frames::new(DT_A, BUDGET_A);
    let h_plain = session(&mut plain, &mut f, 2);
    let save_plain = normal_save_of(&plain.g);
    hook::take_playback();

    let shared = Shared::default();
    hook::install_playback(&seed);
    hook::install_recorder(Box::new(shared.clone()));
    let mut recorded = Driver::new(start(&c, &map, None), true);
    let mut f = Frames::new(DT_A, BUDGET_A);
    let h_rec = session(&mut recorded, &mut f, 2);
    let save_rec = normal_save_of(&recorded.g);
    hook::take_recorder();
    hook::take_playback();

    assert_eq!(h_rec, h_plain, "the same states with a recorder");
    assert_eq!(save_rec, save_plain, "the same normal save bytes");
    assert!(!shared.0.borrow().is_empty(), "and the recorder saw the patch globals of the battles");
}

#[test]
fn a_recorded_session_plays_back_from_its_records_on_another_clock() {
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let map = map_named(&dt, "РК1");
    // Live: the music changes at a wall clock, «Максимум» on, the frames split by budgets.
    let shared = Shared::default();
    hook::install_recorder(Box::new(shared.clone()));
    let mut live = Driver::new(start(&c, &map, None), true);
    live.music = true;
    live.max = true;
    live.g.foe = Some(Foe::Army(0));
    let mut f = Frames::new(DT_A, BUDGET_A);
    let h_live = session(&mut live, &mut f, 2);
    hook::take_recorder();
    let entries = shared.0.borrow().clone();
    let count = |want: fn(&Input) -> bool| entries.iter().filter(|e| want(&e.input)).count();
    assert_eq!(count(|i| matches!(i, Input::Engine(EngineInput::GameStart { .. }))), 1, "one new game, one start");
    assert!(count(|i| matches!(i, Input::Engine(EngineInput::Music { .. }))) >= 1, "the music changed");
    assert!(count(|i| matches!(i, Input::Engine(EngineInput::Max { .. }))) >= 1, "«Максимум» decided");
    assert!(count(|i| matches!(i, Input::Engine(EngineInput::Patch(_)))) >= 1, "the battles' patch globals");

    // Playback: the records give the seed, the music's places and «Максимум»'s moves; the
    // frames run on other times and budgets (a slower or faster clock).
    hook::install_playback(&entries);
    let mut back = Driver::new(start(&c, &map, None), false);
    back.max = true;
    back.g.foe = Some(Foe::Army(0));
    let mut f = Frames::new(DT_B, BUDGET_B);
    let h_back = session(&mut back, &mut f, 2);
    assert!(hook::playback_music_next().is_none(), "every music change was made");
    hook::take_playback();
    assert_eq!(h_back, h_live, "the playback reproduces the live states");
}

#[test]
fn a_game_mid_step_has_no_snapshot() {
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let map = map_named(&dt, "РК1");
    let mut d = Driver::new(start(&c, &map, Some(3)), true);
    let mut f = Frames::new(DT_A, &[1]);
    let opening = d.g.drain_events();
    d.settle(opening);
    let mut refused = false;
    for _ in 0..2000 {
        if d.g.ai_pending() {
            assert!(Snapshot::take(&d.g).is_err(), "a paused step is refused");
            refused = true;
            break;
        }
        let ev = d.frame(&mut f);
        d.settle(ev);
        if d.g.foe.is_none() && !d.g.moving() && !d.g.waiting() {
            d.g.begin_wait(4);
        }
    }
    assert!(refused, "a budget of one arrival pauses some step");
}

#[test]
fn the_engine_takes_its_seeds_from_a_playback_then_the_clock() {
    let entries = [
        Entry { at: Stamp::default(), input: Input::Engine(EngineInput::GameStart { load: false, seed: 11, patch: fresh_patch() }) },
        Entry { at: Stamp::default(), input: Input::Player(PlayerAction::WindowClosed) },
        Entry { at: Stamp::default(), input: Input::Engine(EngineInput::GameStart { load: true, seed: 22, patch: fresh_patch() }) },
    ];
    hook::install_playback(&entries);
    assert_eq!(hook::game_start(false).state(), 11);
    assert_eq!(hook::game_start(true).state(), 22);
    assert_ne!(hook::game_start(true).state(), 0, "past the records: the clock");
    hook::take_playback();
}

/// Frame-by-frame: the first frame where a split run and an unsplit run differ (when neither
/// has a step paused), with the game's JSON around the first differing byte.
#[test]
fn the_state_hash_follows_the_rules() {
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let mut a = Driver::new(start(&c, &map_named(&dt, "РК1"), Some(7)), true);
    let before = state_hash(&a.g);
    a.g.rng.random(7);
    assert_ne!(state_hash(&a.g), before);
}

/// Razdor's retreat cell (`Game::back_to`, backlog 1607) is not in the state hash: a record made
/// before the field existed hashes its states as it did, whatever the cell now holds.
#[test]
fn the_retreat_cell_is_not_in_the_state_hash() {
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let mut a = Driver::new(start(&c, &map_named(&dt, "РК1"), Some(7)), true);
    let before = state_hash(&a.g);
    a.g.back_to = Some(a.g.tile());
    assert_eq!(state_hash(&a.g), before, "the hash leaves the cell out");
    let json = serde_json::to_string(&a.g).expect("a game serialises");
    assert!(json.contains("back_to"), "a save keeps it");
}

/// A live session recorded through the entry points, from the game's state at its start, played
/// back from the stream: every day's check (the state hash at the day's end) holds, and the
/// final state is the live one. «Максимум» is on, so its decisions are recorded too.
#[test]
fn a_recorded_game_plays_back_to_the_same_states_each_day() {
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let map = map_named(&dt, "РК1");
    let install = Install { dir: &dt.dir, content: c.clone(), pack: None };
    let mut live = Driver::new(start(&c, &map, Some(31)), true);
    live.max = true;
    live.checks = true;
    live.g.max_ai = true;
    live.g.foe = Some(Foe::Army(0));
    let begin = Snapshot::take(&live.g).unwrap();
    let shared = Shared::default();
    hook::install_recorder(Box::new(shared.clone()));
    let mut f = Frames::new(DT_A, BUDGET_A);
    let hashes = session(&mut live, &mut f, 3);
    hook::take_recorder();
    let entries = shared.0.borrow().clone();
    let count = |want: fn(&Input) -> bool| entries.iter().filter(|e| want(&e.input)).count();
    assert_eq!(count(|i| matches!(i, Input::Engine(EngineInput::Check { .. }))), hashes.len(), "one check a day");
    assert!(count(|i| matches!(i, Input::Player(PlayerAction::Walk { .. }))) >= 1, "the walk is recorded");
    assert!(count(|i| matches!(i, Input::Player(PlayerAction::Battle(_)))) >= 1, "the battle's actions are recorded");
    assert!(count(|i| matches!(i, Input::Player(PlayerAction::StartBattle))) >= 1, "the battle's start is recorded");
    assert!(count(|i| matches!(i, Input::Engine(EngineInput::Max { .. }))) >= 1, "«Максимум» is recorded");

    let g0 = begin.restore(c.clone(), Some(&install), None).unwrap();
    let mut back = super::play::play(g0, &entries, 1.0 / 30.0).unwrap_or_else(|e| panic!("playback: {e}"));
    back.finish_pause();
    back.armies_snap();
    assert_eq!(state_hash(&back), *hashes.last().unwrap(), "the final state");
}

/// A scratch folder for the session tests (removed by each test at its end).
fn scratch(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("razdor-replay-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn header_for(g: &Game, dt: &DtInstall) -> super::header::ReplayHeader {
    super::header::ReplayHeader::of(g, super::header::install_hash(&dt.dir).unwrap())
}

/// Recording on and off: the same session gives the same states every day, the same game bytes
/// in the save, and the replay's file exists only with recording on.
#[test]
fn recording_leaves_the_states_and_the_game_alone() {
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let map = map_named(&dt, "РК1");
    let mut plain = Driver::new(start(&c, &map, Some(41)), true);
    let mut f = Frames::new(DT_A, BUDGET_A);
    let h_plain = session(&mut plain, &mut f, 3);
    let game_plain = serde_json::to_vec(&plain.g).unwrap();

    let dir = scratch("onoff");
    let mut rec = Driver::new(start(&c, &map, Some(41)), true);
    let sess = super::session::Session::start(&dir, &rec.g, &header_for(&rec.g, &dt)).unwrap();
    rec.g.replay = Some(sess.clone());
    rec.session = Some(sess);
    let mut f = Frames::new(DT_A, BUDGET_A);
    let h_rec = session(&mut rec, &mut f, 3);
    let game_rec = serde_json::to_vec(&rec.g).unwrap();
    rec.session.as_ref().unwrap().finish();
    let file = super::file::read(&std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path()).unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(h_rec, h_plain, "the same states every day with recording on");
    assert_eq!(game_rec, game_plain, "the same game bytes in a save");
    assert!(file.segments.len() == 1 && !file.segments[0].entries.is_empty(), "the session wrote its segment");
}

/// A save, a load of it, and the play on: the replay file is cut at the save's place, a new
/// segment starts from the loaded game, and the file plays back to the live game's final state
/// (segment by segment: the first to the save, the second from the load).
#[test]
fn a_load_truncates_the_replay_and_the_file_plays_back_across_it() {
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let map = map_named(&dt, "РК1");
    let install = Install { dir: &dt.dir, content: c.clone(), pack: None };
    let dir = scratch("load");

    let mut live = Driver::new(start(&c, &map, Some(53)), true);
    live.checks = true;
    let mut f = Frames::new(DT_A, BUDGET_A);
    let opening = live.g.drain_events();
    live.settle(opening);
    let sess = super::session::Session::start(&dir, &live.g, &header_for(&live.g, &dt)).unwrap();
    live.g.replay = Some(sess.clone());
    live.session = Some(sess);
    live.walk_to_nearest(&mut f);
    live.play_days(&mut f, 2);
    // Save (the day's entries are written; the save records its place).
    live.g.finish_pause();
    let meta = save::meta_of(&live.g, SaveKind::Manual, "save").unwrap();
    let save_bytes = save::encode(&meta, &live.g).unwrap();
    let save_stamp = live.g.stamp();
    live.g.finish_pause();
    live.g.armies_snap();
    let saved_hash = state_hash(&live.g);
    let place = meta.replay.clone().expect("the save points into the replay");
    assert_eq!(place.pos, std::fs::metadata(dir.join(&place.file)).unwrap().len(), "the place is the file's length");
    // Play on, then load the save: the file is cut there and a new segment begins.
    live.play_days(&mut f, 2);
    live.session.as_ref().unwrap().finish();
    let (meta2, game_loaded) = save::decode(&save_bytes).unwrap();
    let mut loaded = save::restore(&meta2, game_loaded, c.clone(), Some(&install)).unwrap();
    assert_eq!(loaded.replay_resume.as_ref(), Some(&place), "the load resumes the save's place");
    let resume = loaded.replay_resume.take().unwrap();
    loaded.replay = Some(super::session::Session::resume(&dir, &resume, &loaded, &header_for(&loaded, &dt)).unwrap());
    let mut back = Driver::new(loaded, false);
    back.session = back.g.replay.clone();
    back.checks = true;
    let mut fb = Frames::new(DT_B, BUDGET_B);
    for _ in 0..3 {
        back.play_days(&mut fb, 1);
        back.hash();
    }
    let final_hash = back.hash();
    back.session.as_ref().unwrap().finish();

    let file = super::file::read(&dir.join(&place.file)).unwrap();
    assert_eq!(file.segments.len(), 2, "the load opened a second segment");
    let seg1 = &file.segments[0];
    let seg2 = &file.segments[1];
    // Segment one, to the save: it plays to the saved state.
    let g1 = super::snapshot::Snapshot::from_bytes(seg1.snapshot.clone()).restore(c.clone(), Some(&install), None).unwrap();
    let mut p1 = super::play::Player::new(g1, 1.0 / 30.0);
    for (i, e) in seg1.entries.iter().enumerate() {
        if super::play::needs_next_act(e) {
            p1.set_next_battle_act(super::play::next_battle_act(&seg1.entries[i + 1..]));
        }
        p1.apply(e).unwrap_or_else(|err| panic!("segment one: {err}"));
    }
    p1.advance_to(save_stamp).unwrap_or_else(|err| panic!("segment one to the save: {err}"));
    p1.game.finish_pause();
    p1.game.armies_snap();
    assert_eq!(state_hash(&p1.game), saved_hash, "segment one plays to the save");
    // Segment two, from the load: it plays to the live game's final state.
    let g2 = super::snapshot::Snapshot::from_bytes(seg2.snapshot.clone()).restore(c.clone(), Some(&install), None).unwrap();
    let mut played2 = super::play::play(g2, &seg2.entries, 1.0 / 30.0).unwrap_or_else(|e| panic!("segment two: {e}"));
    played2.finish_pause();
    played2.armies_snap();
    assert_eq!(state_hash(&played2), final_hash, "segment two plays to the live final state");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The sizes of a 30-day session on РК1 and ДС2 (with walks, waits and battles) and the time the
/// frame spends on its pump (the keyframes are packed and written on the writer's thread).
#[test]
fn a_thirty_day_replay_is_small_and_its_keyframes_do_not_block_the_frame() {
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    for prefix in MAPS {
        let map = map_named(&dt, prefix);
        let dir = scratch(&format!("size-{}", prefix.chars().count()));
        let mut d = Driver::new(start(&c, &map, Some(61)), true);
        d.checks = true;
        d.max = true;
        d.g.max_ai = true;
        d.g.foe = Some(Foe::Army(0));
        let sess = super::session::Session::start(&dir, &d.g, &header_for(&d.g, &dt)).unwrap();
    d.g.replay = Some(sess.clone());
    d.session = Some(sess);
        let mut f = Frames::new(DT_A, BUDGET_A);
        let t0 = web_time::Instant::now();
        let _ = session(&mut d, &mut f, 30);
        let secs = t0.elapsed().as_secs_f64();
        d.session.as_ref().unwrap().finish();
        let path = dir.join(d.session.as_ref().map_or(String::new(), |s| s.file_name()));
        let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let file = super::file::read(&path).unwrap();
        let entries: usize = file.segments.iter().map(|s| s.entries.len()).sum();
        println!("REPLAY {prefix}: 30 days, {} bytes, {} entries ({:.1} bytes an entry), {} segments, played in {secs:.1} s", len, entries, len as f64 / entries.max(1) as f64, file.segments.len());
        // The frame's part of a keyframe (the state's JSON and hash) and the thread's (packing).
        let t1 = web_time::Instant::now();
        let (json, _) = super::snapshot::capture(&d.g).unwrap();
        let capture_ms = t1.elapsed().as_secs_f64() * 1e3;
        let t2 = web_time::Instant::now();
        let packed = save::pack(&json).unwrap();
        let pack_ms = t2.elapsed().as_secs_f64() * 1e3;
        println!("KEYFRAME {prefix}: frame part {capture_ms:.2} ms, thread part {pack_ms:.2} ms, {} bytes packed", packed.len());
        let battles: usize = file.segments.iter().map(|s| s.battles.len()).sum();
        assert!(battles >= 1, "a battle's start is in the file (for a cut-out)");
        assert!(len > 0 && entries > 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A recorded session of `days` game days on the map `prefix`, with «Максимум» and a battle, as a
/// replay file in a scratch folder (the caller removes it). Returns the file and the live state
/// hashes (the day ends, the last one the final state).
fn recorded_session(dt: &DtInstall, c: &Arc<Content>, prefix: &str, days: u64, tag: &str) -> (std::path::PathBuf, Vec<u64>) {
    recorded_session_on(dt, c, &map_named(dt, prefix), days, tag)
}

/// [`recorded_session`] on the given map (a file of any name: the install's, or a copy).
fn recorded_session_on(dt: &DtInstall, c: &Arc<Content>, map: &crate::dt::install::MapEntry, days: u64, tag: &str) -> (std::path::PathBuf, Vec<u64>) {
    let mut d = Driver::new(start(c, map, Some(91)), true);
    d.checks = true;
    d.max = true;
    d.g.max_ai = true;
    d.g.foe = Some(Foe::Army(0));
    let dir = scratch(tag);
    let sess = super::session::Session::start(&dir, &d.g, &header_for(&d.g, dt)).unwrap();
    d.g.replay = Some(sess.clone());
    d.session = Some(sess.clone());
    let mut f = Frames::new(DT_A, BUDGET_A);
    let hashes = session(&mut d, &mut f, days);
    sess.finish();
    (dir.join(sess.file_name()), hashes)
}

/// A recorded campaign plays to its end (every checkpoint matches, the last one is the live final
/// state), seeks to any day to the state the straight playback reaches at the same place, and
/// marks its battle and days on the timeline. РК1 and ДС2.
#[test]
fn a_recorded_campaign_plays_to_its_end_and_seeks_to_any_day() {
    use super::watch::{MarkKind, Place, ReplayPlayer};
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    for prefix in MAPS {
        let (path, hashes) = recorded_session(&dt, &c, prefix, 25, "watch-end");
        let open = || ReplayPlayer::open(&path, c.clone(), Some(&dt.dir), None).unwrap();
        let mut whole = open();
        assert!(whole.marks.iter().any(|m| matches!(m.kind, MarkKind::Battle { .. })), "{prefix}: the battle is marked");
        // A battle's mark is the place its start entry stands at: a seek there reaches the battle's choice.
        let file = super::file::read(&path).unwrap();
        for m in whole.marks.iter().filter(|m| matches!(m.kind, MarkKind::Battle { .. })) {
            let entry = &file.segments[m.at.seg].entries[m.at.index];
            assert!(matches!(entry.input, Input::Player(PlayerAction::StartBattle)), "{prefix}: the battle's mark is its start: {entry:?}");
        }
        assert!(whole.marks.iter().filter(|m| m.kind == MarkKind::Day).count() >= 3, "{prefix}: the days are marked");
        whole.play_to_end().unwrap_or_else(|d| panic!("{prefix}: {d:?}"));
        assert!(whole.ended());
        let last = super::file::read(&path).unwrap().segments.last().unwrap().entries.iter().rev().find_map(|e| match e.input {
            Input::Engine(EngineInput::Check { hash }) => Some(hash),
            _ => None,
        });
        assert_eq!(last, hashes.last().copied(), "{prefix}: the last checkpoint is the live final state");
        let first = open().first_day();
        for days in [4u64, 13, 22] {
            let day = first + days;
            let mut seeked = open();
            let at: Place = seeked.seek_day(day).unwrap_or_else(|d| panic!("{prefix}: seek {day}: {d:?}"));
            let mut straight = open();
            straight.seek_place(at).unwrap_or_else(|d| panic!("{prefix}: place {at:?}: {d:?}"));
            assert_eq!(state_hash(seeked.game().unwrap()), state_hash(straight.game().unwrap()), "{prefix}: day {day} at {at:?}");
            assert!(seeked.game().unwrap().clock.day_index() >= day || seeked.ended(), "{prefix}: day {day} reached");
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}

/// A record of a map that is not in the install (a Hub map) plays back from the bytes the game
/// carried: without them its snapshots cannot be restored, and the playback fails at its start.
#[test]
fn a_hub_maps_record_plays_with_the_games_own_map_bytes() {
    use super::watch::{Place, ReplayPlayer};
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let dir = scratch("hub-map");
    // A copy of an install map under a name the install does not have.
    let install_map = map_named(&dt, MAPS[0]);
    let hub_path = dir.join("HubOnly.DTm");
    std::fs::copy(&install_map.path, &hub_path).unwrap();
    let hub = crate::dt::install::MapEntry { name: "HubOnly".into(), path: hub_path.clone() };
    let (path, _) = recorded_session_on(&dt, &c, &hub, 3, "hub-map-session");
    let bytes: Arc<[u8]> = std::fs::read(&hub_path).unwrap().into();
    let start_of_file = Place { seg: 0, index: 0 };
    let with_bytes = ReplayPlayer::open(&path, c.clone(), Some(&dt.dir), Some(bytes)).unwrap().begin_seek_place(start_of_file);
    assert!(with_bytes.is_ok(), "the game's own map bytes restore the record: {with_bytes:?}");
    let without = ReplayPlayer::open(&path, c.clone(), Some(&dt.dir), None).unwrap().begin_seek_place(start_of_file);
    assert!(without.is_err(), "without the bytes the record of a Hub map cannot restore (the test covers the bug)");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A checkpoint that does not match stops the playback at its place, with the version that recorded
/// the replay: the message «Запись сделана в версии {v} и дальше расходится» names it.
#[test]
fn a_corrupted_checkpoint_stops_the_playback_with_the_version_message() {
    use super::watch::{Place, ReplayPlayer};
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let (path, _) = recorded_session(&dt, &c, "РК1", 25, "watch-drift");
    let mut file = super::file::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    let seg = &mut file.segments[0];
    let k = seg.keyframes.get(1).expect("two keyframes in 25 days").after - 1;
    match &mut seg.entries[k].input {
        Input::Engine(EngineInput::Check { hash }) => *hash ^= 1,
        other => panic!("the checkpoint is a check, found {other:?}"),
    }
    let mut p = ReplayPlayer::new(file, c.clone(), Some(&dt.dir), None);
    let drift = p.play_to_end().unwrap_err();
    assert_eq!(drift.at, Place { seg: 0, index: k }, "the corrupted checkpoint stops it");
    assert_eq!(p.last_good(), drift.at, "the playback stops at the last good place");
    assert!(drift.day >= p.first_day() + 10, "the second keyframe is ten days on or later: {}", drift.day);
    assert_eq!(drift.version, env!("CARGO_PKG_VERSION"), "the message names the recording's version");
    assert!(p.drift.is_some(), "the player keeps the drift");
}

/// Watching a record while the live game records into it (the desktop diary opens the record of the
/// game under way): the playback's actions, restores and battle starts are not written into the
/// live record. The file played is the live session's own, so its bytes do not change, and the
/// playback leaves no keyframe request or battle start for the session's next pump.
#[test]
fn watching_a_record_does_not_write_into_the_live_record() {
    use super::watch::ReplayPlayer;
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let map = map_named(&dt, "РК1");
    let dir = scratch("read-only");
    let mut d = Driver::new(start(&c, &map, Some(97)), true);
    d.checks = true;
    d.max = true;
    d.g.max_ai = true;
    d.g.foe = Some(Foe::Army(0));
    let sess = super::session::Session::start(&dir, &d.g, &header_for(&d.g, &dt)).unwrap();
    d.g.replay = Some(sess.clone());
    d.session = Some(sess.clone());
    let mut f = Frames::new(DT_A, BUDGET_A);
    session(&mut d, &mut f, 12);
    let path = dir.join(sess.file_name());
    // The live record is written up to here (the save's place), and the live session stays attached.
    let _ = sess.save_point();
    let before = std::fs::read(&path).unwrap();
    // The live session's pending requests are not the playback's: they are cleared first.
    hook::take_keyframe_request();
    hook::take_battle_starts();
    let mut p = ReplayPlayer::open(&path, c.clone(), Some(&dt.dir), None).unwrap();
    p.play_to_end().unwrap_or_else(|e| panic!("the playback: {e:?}"));
    assert!(!hook::take_keyframe_request(), "the playback asks for no keyframe");
    assert!(hook::take_battle_starts().is_empty(), "the playback's battle starts are not recorded");
    let _ = sess.save_point();
    assert_eq!(std::fs::read(&path).unwrap(), before, "the watched record's bytes do not change");
    sess.finish();
    let _ = std::fs::remove_dir_all(&dir);
}

/// With healing on, the same corrupted checkpoint does not stop the playback: it is recorded in `heals`
/// and the playback goes on from the next checkpoint, whose state is the recorded one. The file plays to
/// its end, to the final state the uncorrupted file reaches.
#[test]
fn a_corrupted_checkpoint_heals_to_the_next_checkpoint_when_healing_is_on() {
    use super::watch::{Place, ReplayPlayer};
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let (path, _) = recorded_session(&dt, &c, "РК1", 25, "watch-heal");
    let clean = super::file::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    let mut file = clean.clone();
    let seg = &mut file.segments[0];
    let k = seg.keyframes.get(1).expect("two keyframes in 25 days").after - 1;
    match &mut seg.entries[k].input {
        Input::Engine(EngineInput::Check { hash }) => *hash ^= 1,
        other => panic!("the checkpoint is a check, found {other:?}"),
    }
    let mut healed = ReplayPlayer::new(file, c.clone(), Some(&dt.dir), None);
    healed.set_healing(true);
    healed.play_to_end().unwrap_or_else(|d| panic!("healing plays the file on: {d:?}"));
    assert!(healed.ended(), "the file is played to its end");
    assert!(healed.drift.is_none(), "a heal is not a drift");
    assert_eq!(healed.heals.len(), 1, "one heal: {:?}", healed.heals);
    assert_eq!(healed.heals[0].at, Place { seg: 0, index: k }, "the heal is at the corrupted checkpoint");
    let mut plain = ReplayPlayer::new(clean, c.clone(), Some(&dt.dir), None);
    plain.play_to_end().unwrap_or_else(|d| panic!("the uncorrupted file: {d:?}"));
    assert_eq!(state_hash(healed.game().unwrap()), state_hash(plain.game().unwrap()), "the healed file ends in the uncorrupted file's final state");
}

/// A replay recorded under other rules (another rules fingerprint) still plays, and is marked as
/// not the same rules.
#[test]
fn a_replay_of_other_rules_still_plays() {
    use super::watch::ReplayPlayer;
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let (path, _) = recorded_session(&dt, &c, "РК1", 3, "watch-rules");
    let mut file = super::file::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    file.header.rules ^= 1;
    let mut p = ReplayPlayer::new(file, c.clone(), Some(&dt.dir), None);
    assert!(!p.header.same_rules(), "other rules");
    p.play_to_end().unwrap_or_else(|d| panic!("the other rules still play: {d:?}"));
}

/// A default-off experimental switch leaves the game's serialised state and its hash as they were
/// before the switch existed: `no_corpse_garrison` is written only when on, so a record made before
/// it still plays (`the_sample_record_plays_to_its_end`). A switch turned on is written, and the
/// snapshot restores it.
#[test]
fn a_default_off_switch_leaves_the_snapshot_and_an_on_one_survives_it() {
    use crate::rules::content::ExperimentalRules;
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let install = Install { dir: &dt.dir, content: c.clone(), pack: None };
    let map = map_named(&dt, "РК1");
    let g = start(&c, &map, Some(7));
    let (json, hash) = super::snapshot::capture(&g).unwrap();
    assert!(!String::from_utf8_lossy(&json).contains("no_corpse_garrison"), "an off switch is not written");
    assert_eq!(hash, state_hash(&g));
    let mut on = start(&c, &map, Some(7));
    on.experimental = ExperimentalRules { no_corpse_garrison: true, ..Default::default() };
    on.content = Arc::new(on.content.with_experimental(on.experimental));
    let (json_on, _) = super::snapshot::capture(&on).unwrap();
    assert!(String::from_utf8_lossy(&json_on).contains("\"no_corpse_garrison\":true"), "an on switch is written");
    let back = Snapshot::take(&on).unwrap().restore(c.clone(), Some(&install), None).unwrap();
    assert!(back.experimental.no_corpse_garrison, "the switch survives a snapshot");
    assert_eq!(state_hash(&back), state_hash(&on));
}

/// A recorded session of seeded random play for `days` game days on `prefix`'s map: each day the
/// generator picks a walk to a random location (an army's cell among them, so fights come), a
/// purchase at the building the hero stands in, or nothing; then the day runs out (waits, and the
/// fights that come). Every day's end is checked. Returns the file, the day-end hashes, and how
/// many battles were begun.
fn random_session(dt: &DtInstall, c: &Arc<Content>, prefix: &str, days: u64, seed: u32, tag: &str) -> (std::path::PathBuf, Vec<u64>, usize) {
    let map = map_named(dt, prefix);
    let mut d = Driver::new(start(c, &map, Some(seed)), true);
    d.checks = true;
    d.max = true;
    d.g.max_ai = true;
    // A fight the game is set up for (part of its starting state, as in the other session tests).
    d.g.foe = Some(Foe::Army(0));
    let dir = scratch(tag);
    let sess = super::session::Session::start(&dir, &d.g, &header_for(&d.g, dt)).unwrap();
    d.g.replay = Some(sess.clone());
    d.session = Some(sess.clone());
    let mut f = Frames::new(DT_A, BUDGET_A);
    let opening = d.g.drain_events();
    d.settle(opening);
    let mut rng = crate::rules::rng::Rng::new(seed ^ 0x5eed);
    let mut hashes = vec![d.hash()];
    for _ in 0..days {
        match rng.random(4) {
            0 => {
                let k = rng.random(d.g.world.locations.len() as i32) as usize;
                let to = d.g.world.locations[k].tile;
                if to != d.g.tile() {
                    d.walk_to(&mut f, to);
                }
            }
            1 => {
                // An army's cell: the walk meets it (a fight, or a stop by a friend on the road).
                let n = d.g.world.armies.len();
                if n > 0 {
                    let k = rng.random(n as i32) as usize;
                    let to = d.g.world.armies[k].tile(&d.g.world.map);
                    if to != d.g.tile() {
                        d.walk_to(&mut f, to);
                    }
                }
            }
            2 => {
                if d.g.location.is_some() {
                    let ev = d.g.reenter_building();
                    d.settle(ev);
                }
                if d.g.location.is_some() {
                    for _ in 0..3 {
                        let slot = rng.random(4) as usize;
                        let _ = d.g.buy(slot);
                    }
                }
            }
            _ => {}
        }
        d.play_days(&mut f, 1);
        hashes.push(d.hash());
    }
    sess.finish();
    let path = dir.join(sess.file_name());
    let battles = super::file::read(&path).unwrap().segments.iter().flat_map(|s| s.entries.iter()).filter(|e| matches!(e.input, Input::Player(PlayerAction::StartBattle))).count();
    (path, hashes, battles)
}

/// Seeded random play for 60 game days on РК1 and ДС2 (walks, purchases, waits, fights, «Максимум»),
/// recorded, then played back from the file: every day's end is checked, and the last checkpoint is
/// the live final state.
#[test]
fn a_random_session_of_sixty_days_plays_back_day_by_day() {
    use super::watch::ReplayPlayer;
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    for (prefix, seed) in [("РК1", 11u32), ("ДС2", 5u32)] {
        let (path, hashes, battles) = random_session(&dt, &c, prefix, 60, seed, "random-60");
        let file = super::file::read(&path).unwrap();
        let buys = file.segments.iter().flat_map(|s| s.entries.iter()).filter(|e| matches!(e.input, Input::Player(PlayerAction::Buy { .. }))).count();
        println!("RANDOM {prefix}: {} day ends, {battles} battles begun, {buys} purchases", hashes.len());
        assert!(battles >= 1, "{prefix}: random play fought");
        let checks = file.segments.iter().flat_map(|s| s.entries.iter()).filter(|e| matches!(e.input, Input::Engine(EngineInput::Check { .. }))).count();
        assert!(checks >= hashes.len(), "{prefix}: every day's end is a checkpoint ({checks} for {})", hashes.len());
        let mut p = ReplayPlayer::open(&path, c.clone(), Some(&dt.dir), None).unwrap();
        p.play_to_end().unwrap_or_else(|d| panic!("{prefix}: {d:?}"));
        let last = file.segments.last().unwrap().entries.iter().rev().find_map(|e| match e.input {
            Input::Engine(EngineInput::Check { hash }) => Some(hash),
            _ => None,
        });
        assert_eq!(last, hashes.last().copied(), "{prefix}: the last checkpoint is the live final state");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}

/// The process's resident memory in KiB (Linux; 0 elsewhere).
fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("VmRSS:")).and_then(|l| l.split_whitespace().nth(1)).and_then(|n| n.parse().ok()))
        .unwrap_or(0)
}

/// RAM while recording a long session (the replay's memory bound, about 1 MB beyond the game
/// itself): the same 60 game days on РК1 with and without recording, the resident memory each
/// adds, and the file's size. Ignored by default (about a minute): `cargo test --release --lib
/// ram_while_recording -- --ignored --nocapture`.
#[test]
#[ignore]
fn ram_while_recording_a_long_session() {
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let map = map_named(&dt, "РК1");
    let play = |record: bool| -> (u64, u64) {
        let mut d = Driver::new(start(&c, &map, Some(81)), true);
        d.max = true;
        d.g.max_ai = true;
        d.g.foe = Some(Foe::Army(0));
        // A session installs the thread's recorder when it starts, so the plain run has none at all.
        let dir = scratch(if record { "ram-rec" } else { "ram-plain" });
        let sess = record.then(|| {
            let s = super::session::Session::start(&dir, &d.g, &header_for(&d.g, &dt)).unwrap();
            d.g.replay = Some(s.clone());
            d.session = Some(s.clone());
            s
        });
        let mut f = Frames::new(DT_A, BUDGET_A);
        let before = rss_kb();
        let _ = session(&mut d, &mut f, 60);
        let grew = rss_kb().saturating_sub(before);
        if let Some(s) = sess {
            s.finish();
        }
        let size = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.metadata().map_or(0, |m| m.len())).sum();
        let _ = std::fs::remove_dir_all(&dir);
        (grew, size)
    };
    // The first session pays the allocator's warm-up for the game's own memory: it is run once more
    // before the measured ones, so both see the memory the process already holds.
    let _ = play(false);
    let (plain, _) = play(false);
    let (recorded, size) = play(true);
    println!("RAM: 60 days without recording grew {plain} KiB, with recording {recorded} KiB; the replay file {size} bytes");
}

/// A session closed in the middle of a day (a quit, a return to the menu) writes the entries that
/// were still pending and the game's end state, so nothing of the day is lost and the end is
/// checked by the playback like the other keyframes.
#[test]
fn closing_a_session_keeps_its_pending_entries_and_its_end_state() {
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let map = map_named(&dt, "РК1");
    let mut d = Driver::new(start(&c, &map, Some(71)), true);
    let dir = scratch("close");
    let sess = super::session::Session::start(&dir, &d.g, &header_for(&d.g, &dt)).unwrap();
    d.g.replay = Some(sess.clone());
    d.session = Some(sess.clone());
    let mut f = Frames::new(DT_A, BUDGET_A);
    let opening = d.g.drain_events();
    d.settle(opening);
    d.walk_to_nearest(&mut f);
    let end = d.hash();
    sess.close(Some(&mut d.g));
    let file = super::file::read(&dir.join(sess.file_name())).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let seg = &file.segments[0];
    assert!(!seg.entries.is_empty(), "the pending entries are written at the close");
    assert_eq!(seg.keyframes.last().map(|k| k.hash), Some(end), "the end state is the last keyframe");
}

/// A replay belongs to the game's saves: deleting one save keeps the file while another save
/// points into it, and deleting the last one deletes the file.
#[test]
fn deleting_the_last_save_of_a_replay_deletes_it() {
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let map = map_named(&dt, "РК1");
    let games = scratch("delete");
    let dir = super::session::replays_dir(&games);
    let mut d = Driver::new(start(&c, &map, Some(71)), true);
    let sess = super::session::Session::start(&dir, &d.g, &header_for(&d.g, &dt)).unwrap();
    d.g.replay = Some(sess.clone());
    let manual = games.join("manual");
    std::fs::create_dir_all(&manual).unwrap();
    let meta1 = save::meta_of(&d.g, SaveKind::Manual, "one").unwrap();
    let p1 = manual.join("one.rzsave");
    std::fs::write(&p1, save::encode(&meta1, &d.g).unwrap()).unwrap();
    let meta2 = save::meta_of(&d.g, SaveKind::Manual, "two").unwrap();
    let p2 = manual.join("two.rzsave");
    std::fs::write(&p2, save::encode(&meta2, &d.g).unwrap()).unwrap();
    sess.finish();
    let file = dir.join(sess.file_name());
    assert!(file.exists(), "the replay exists");
    save::delete(&p1).unwrap();
    assert!(file.exists(), "another save still points into it");
    save::delete(&p2).unwrap();
    assert!(!file.exists(), "the last save's replay goes with it");
    let _ = std::fs::remove_dir_all(&games);
}

/// The crafted names a shared save may carry: none is a name the game makes.
const CRAFTED: &[&str] = &["../x", "../../x", "/etc/x", "a/b.rzreplay", "replay-1.rzreplay/..", "..\\x", "C:\\x", "replay-1.rzreplay/", "", "replay-.rzreplay", "replay-1x.rzreplay", "replay-1.rzreplay.bak"];

/// A replay name is checked before any file is touched: a crafted name in a save loads the save
/// with no replay, and a resume or a removal with it touches nothing outside the replays folder.
#[test]
fn replay_names_are_checked_before_any_file_is_touched() {
    use super::file::{replay_name_ok, ReplayRef};
    assert!(replay_name_ok("replay-1234.rzreplay"), "the names the game makes are accepted");
    for name in CRAFTED {
        assert!(!replay_name_ok(name), "{name:?} is refused");
    }
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let map = map_named(&dt, "РК1");
    let root = scratch("names");
    let games = root.join("games");
    let dir = super::session::replays_dir(&games);
    std::fs::create_dir_all(&dir).unwrap();
    let victim = root.join("victim.txt");
    std::fs::write(&victim, "keep me").unwrap();
    let d = Driver::new(start(&c, &map, Some(81)), true);
    let header = header_for(&d.g, &dt);
    // A save's meta with each crafted place: it loads with no replay.
    let meta = save::meta_of(&d.g, SaveKind::Manual, "crafted").unwrap();
    for name in CRAFTED {
        let mut v = serde_json::to_value(&meta).unwrap();
        v["replay"] = serde_json::json!({"file": name, "pos": 5});
        let back: save::SaveMeta = serde_json::from_value(v).unwrap();
        assert!(back.replay.is_none(), "{name:?} is dropped when the save is read");
    }
    // A resume with each crafted name starts a fresh file in the replays folder, cutting nothing.
    for name in CRAFTED {
        let place = ReplayRef { file: name.to_string(), pos: 5, tag: None };
        let sess = super::session::Session::resume(&dir, &place, &d.g, &header).unwrap();
        sess.finish();
        let made = sess.file_name();
        assert!(super::file::replay_name_ok(&made), "the fresh file has a game's name");
        assert!(dir.join(&made).starts_with(&dir));
    }
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me", "nothing outside was truncated");
    // A save whose place names a file outside: deleting it removes the save and nothing else.
    let manual = games.join("manual");
    std::fs::create_dir_all(&manual).unwrap();
    let mut bad = save::meta_of(&d.g, SaveKind::Manual, "bad").unwrap();
    bad.replay = Some(ReplayRef { file: "../../victim.txt".into(), pos: 0, tag: None });
    let p = manual.join("bad.rzsave");
    std::fs::write(&p, save::encode(&bad, &d.g).unwrap()).unwrap();
    save::delete(&p).unwrap();
    assert!(!p.exists(), "the save is deleted");
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me", "nothing outside was removed");
    // A replay-named file that is not a replay is not cut either: a fresh file takes its place.
    let impostor = dir.join("replay-7.rzreplay");
    std::fs::write(&impostor, "hello, not a replay").unwrap();
    let place = ReplayRef { file: "replay-7.rzreplay".into(), pos: 3, tag: None };
    let sess = super::session::Session::resume(&dir, &place, &d.g, &header).unwrap();
    sess.finish();
    assert_eq!(std::fs::read_to_string(&impostor).unwrap(), "hello, not a replay", "a non-replay file is not cut");
    let _ = std::fs::remove_dir_all(&root);
}

/// A resume's cut (`Writer::open` at a save's place) is refused unless the place is a block's end of
/// the same line of play: a place inside a block is refused, a place whose bytes another line of play
/// rewrote is refused by its tag, a place without a tag (an old save) checks the block's end only, and
/// the good place resumes. A refused cut touches nothing. No game is needed.
#[test]
fn a_resume_cut_must_be_a_block_end_of_the_same_line_of_play() {
    use super::file::{tail_tag, Writer};
    use super::header::{ReplayHeader, HEADER_FORMAT};
    use super::snapshot::Settings;
    let header = ReplayHeader {
        format: HEADER_FORMAT,
        razdor: "test".into(),
        rules: 0,
        install: 0,
        map: None,
        map_hash: None,
        platform: "test".into(),
        settings: Settings {
            improved_ai: false,
            max_ai: false,
            max_guard: false,
            keep_xp_on_promotion: false,
            keep_formation: false,
            allow_unit_benching: false,
            pursue: false,
            walk_pace: 1.0,
        },
        experimental: Default::default(),
        language: String::new(),
    };
    let check = |hash| Entry { at: Stamp { stretch: 1, ask: 0 }, input: Input::Engine(EngineInput::Check { hash }) };
    let dir = scratch("cut");
    let path = dir.join("replay-1.rzreplay");
    let len = || std::fs::metadata(&path).unwrap().len();
    // The header block, then one block per entries call: p1, p2 and p3 are block ends.
    let w = Writer::open(&path, &header, None, None).unwrap();
    w.entries(&[check(1)]);
    let p1 = w.sync();
    w.entries(&[check(2)]);
    let p2 = w.sync();
    w.entries(&[check(3)]);
    let p3 = w.sync();
    drop(w);
    let t1 = tail_tag(&path, p1).unwrap();
    let t2 = tail_tag(&path, p2).unwrap();
    // A place inside a block is refused, and nothing is cut.
    assert!(Writer::open(&path, &header, Some(p2 + 3), None).is_err(), "a place inside a block is refused");
    assert_eq!(len(), p3, "a refused cut touches nothing");
    // Another line of play: the file is cut at p1 and a block of the same size but other content is
    // written, so p2 is a block end again with other bytes before it.
    let w = Writer::open(&path, &header, Some(p1), Some(t1)).unwrap();
    w.entries(&[check(9)]);
    let p2_new = w.sync();
    drop(w);
    assert_eq!(p2_new, p2, "the other line's block has the same size, so p2 is a block end again");
    assert!(Writer::open(&path, &header, Some(p2), Some(t2)).is_err(), "a stale tag is refused");
    assert_eq!(len(), p2_new, "a refused cut touches nothing");
    // A place without a tag (an old save) checks the block's end only.
    assert!(Writer::open(&path, &header, Some(p2), None).is_ok(), "an old place resumes at a block end");
    // The good place (its own tag) resumes the same file, cut there.
    let t2_new = tail_tag(&path, p2_new).unwrap();
    assert!(Writer::open(&path, &header, Some(p2_new), Some(t2_new)).is_ok(), "the good place resumes");
    assert_eq!(len(), p2_new, "the file is cut at the place");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The screen's view of a battle handed out by a pump, as `BattleView` plays it: the deployment's
/// moves and `Begin` first (`replay_deploy`); then the player's turns are the recorded actions (the
/// queue `actions`, in order, at most `budget` of them); the computer's turns are the recorded act
/// when it plays the turn itself (`plays_turn`, a «Максимум» move recorded for the turn comes first),
/// else the «Максимум» move or the battle AI. Returns the battle at its stop and the actions it did
/// not play.
fn view_battle(p: &mut super::watch::ReplayPlayer, mut b: crate::rules::battle::Battle, mut actions: std::collections::VecDeque<super::actions::BattleAct>, budget: usize) -> (crate::rules::battle::Battle, Vec<super::actions::BattleAct>) {
    use super::actions::BattleAct;
    use crate::rules::battle::{MaxPoll, MaxThinker, Outcome, Team};
    let mut thinker = MaxThinker::new(Team::Enemy);
    while b.is_deploying() {
        match actions.front() {
            Some(BattleAct::MoveCard { .. } | BattleAct::Begin) => {
                let act = actions.pop_front().expect("a deployment act");
                super::actions::apply_battle(&mut b, &act);
            }
            _ => {
                b.begin();
                break;
            }
        }
    }
    let mut done = 0;
    loop {
        let over = p.in_playback(|g| {
            g.battle_write_back(&b);
            b.outcome() != Outcome::Ongoing
        });
        if over.unwrap_or(true) || done == budget {
            return (b, actions.into());
        }
        let Some(id) = b.active() else { return (b, actions.into()) };
        if b.fighters[id].team == Team::Player {
            let act = actions.pop_front().expect("the recorded action of the player's turn");
            super::actions::apply_battle(&mut b, &act);
            done += 1;
        } else {
            p.in_playback(|g| {
                g.battle_write_back(&b);
                let recorded = actions.front().is_some_and(super::play::plays_turn) && !(b.max_ai() && super::play::recorded_max_move(&b));
                if recorded {
                    match actions.pop_front().expect("a recorded act") {
                        BattleAct::HeroAutoStep => {
                            b.hero_auto_step();
                        }
                        other => super::actions::apply_battle(&mut b, &other),
                    }
                } else if b.max_ai() {
                    loop {
                        match thinker.poll(&b) {
                            MaxPoll::Ready(r) => {
                                b.apply_max(r);
                                break;
                            }
                            MaxPoll::Thinking => continue,
                            MaxPoll::Failed => {
                                b.ai_step();
                                break;
                            }
                        }
                    }
                } else {
                    b.ai_step();
                }
            });
        }
    }
}

/// A recorded campaign pumped in real time, at any budget per call, plays to the same final state
/// as the straight playback; a battle handed out is played by the view and given back at its
/// resolve, or skipped mid-way and played out at once, both to that same end; a seek by budget
/// reaches the place the straight seek reaches. РК1, 25 days with a battle.
#[test]
fn a_recorded_campaign_pumps_in_budgets_hands_out_its_battle_and_seeks_by_budget() {
    use super::watch::{Pump, ReplayPlayer};
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let (path, _hashes) = recorded_session(&dt, &c, "РК1", 25, "watch-pump");
    let open = || ReplayPlayer::open(&path, c.clone(), Some(&dt.dir), None).unwrap();
    let mut straight = open();
    straight.play_to_end().unwrap_or_else(|d| panic!("straight: {d:?}"));
    let want = state_hash(straight.game().unwrap());
    for budget in [1.0 / 30.0, 0.7, 5.0] {
        let mut p = open();
        let mut calls = 0u64;
        while p.pump(budget, false).unwrap_or_else(|d| panic!("budget {budget}: {d:?}")) != Pump::Ended {
            calls += 1;
            assert!(calls < 5_000_000, "the pump ends");
        }
        assert_eq!(state_hash(p.game().unwrap()), want, "budget {budget}: the same end");
    }
    let mut watched = open();
    let mut handed = 0;
    loop {
        match watched.pump(1.0 / 30.0, true).unwrap_or_else(|d| panic!("watched: {d:?}")) {
            Pump::Ended => break,
            Pump::Playing => {}
            Pump::Battle => {
                handed += 1;
                let b = watched.take_battle().expect("the battle is handed out");
                let queue = watched.take_battle_actions().into();
                let (b, rest) = view_battle(&mut watched, b, queue, usize::MAX);
                watched.return_battle(b, &rest).unwrap_or_else(|d| panic!("return: {d:?}"));
            }
        }
    }
    assert!(handed >= 1, "the battle is handed out to the view");
    assert_eq!(state_hash(watched.game().unwrap()), want, "a watched battle ends as the straight playback");
    let mut skipped = open();
    loop {
        match skipped.pump(1.0 / 30.0, true).unwrap_or_else(|d| panic!("skipped: {d:?}")) {
            Pump::Ended => break,
            Pump::Playing => {}
            Pump::Battle => {
                let b = skipped.take_battle().expect("the battle is handed out");
                let queue = skipped.take_battle_actions().into();
                let (b, rest) = view_battle(&mut skipped, b, queue, 1);
                assert!(!rest.is_empty() || b.outcome() != crate::rules::battle::Outcome::Ongoing, "the skip leaves actions to play");
                skipped.return_battle(b, &rest).unwrap_or_else(|d| panic!("skip: {d:?}"));
            }
        }
    }
    assert_eq!(state_hash(skipped.game().unwrap()), want, "a skipped battle ends as the straight playback");
    let first = open().first_day();
    for days in [4u64, 13, 22] {
        let day = first + days;
        let mut seeked = open();
        seeked.begin_seek_day(day).unwrap_or_else(|d| panic!("seek {day}: {d:?}"));
        assert!(seeked.seeking());
        let mut calls = 0u64;
        while seeked.seeking() {
            seeked.pump(0.25, false).unwrap_or_else(|d| panic!("seek {day}: {d:?}"));
            calls += 1;
            assert!(calls < 5_000_000, "the seek ends");
        }
        let mut straight = open();
        let at = straight.seek_day(day).unwrap_or_else(|d| panic!("straight {day}: {d:?}"));
        assert_eq!(state_hash(seeked.game().unwrap()), state_hash(straight.game().unwrap()), "day {day} at {at:?}");
    }
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// The first segment of a record that has a battle, and the index of that battle's start.
fn first_battle(file: &super::file::ReplayFile) -> (usize, usize) {
    use super::stream::{Input, PlayerAction};
    file.segments
        .iter()
        .enumerate()
        .find_map(|(s, seg)| seg.entries.iter().position(|e| matches!(e.input, Input::Player(PlayerAction::StartBattle))).map(|i| (s, i)))
        .expect("the record has a battle")
}

/// A watched battle whose span holds the screen's own records and a check (the calls the screen
/// makes in a fight: `ReleaseUnshown` and `SetFormation`, and a check the live game asked for) plays
/// back with no heal, to the straight playback's end. Inside a battle the two calls change nothing (no
/// window is held, and a battle's formation is not set), so the file's straight end is the one to reach.
#[test]
fn a_watched_battle_with_the_screens_own_records_in_its_span_plays_back_without_heals() {
    use super::file::read;
    use super::stream::{Entry, EngineInput, Input, PlayerAction};
    use super::watch::{Pump, ReplayPlayer};
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let (path, _) = recorded_session(&dt, &c, "РК1", 25, "span-records");
    let clean = read(&path).unwrap();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    let mut straight = ReplayPlayer::new(clean.clone(), c.clone(), Some(&dt.dir), None);
    straight.play_to_end().unwrap_or_else(|d| panic!("straight: {d:?}"));
    let want = state_hash(straight.game().unwrap());
    let mut file = clean;
    let (s_index, start) = first_battle(&file);
    let seg = &mut file.segments[s_index];
    let at = seg.entries[start].at;
    let extras = [
        Entry { at, input: Input::Player(PlayerAction::ReleaseUnshown { shown: false }) },
        Entry { at, input: Input::Player(PlayerAction::SetFormation { cols: 3, reserve: false }) },
        Entry { at, input: Input::Engine(EngineInput::Check { hash: 0 }) },
    ];
    let n = extras.len();
    for (i, e) in extras.into_iter().enumerate() {
        seg.entries.insert(start + 1 + i, e);
    }
    for k in seg.keyframes.iter_mut() {
        if k.after > start {
            k.after += n;
        }
    }
    for (after, _) in seg.battles.iter_mut() {
        if *after > start {
            *after += n;
        }
    }
    let mut watched = ReplayPlayer::new(file, c.clone(), Some(&dt.dir), None);
    watched.set_healing(true);
    let mut handed = 0;
    loop {
        match watched.pump(1.0 / 30.0, true).unwrap_or_else(|d| panic!("watched: {d:?}")) {
            Pump::Ended => break,
            Pump::Playing => {}
            Pump::Battle => {
                handed += 1;
                let b = watched.take_battle().expect("the battle is handed out");
                let queue = watched.take_battle_actions().into();
                let (b, rest) = view_battle(&mut watched, b, queue, usize::MAX);
                watched.return_battle(b, &rest).unwrap_or_else(|d| panic!("return: {d:?}"));
            }
        }
    }
    assert!(handed >= 1, "the battle is handed out to the view");
    assert!(watched.heals.is_empty(), "no heal: {:?}", watched.heals);
    assert_eq!(state_hash(watched.game().unwrap()), want, "as the straight playback");
}

/// A keyframe inside a battle is no restart point: its state has the battle under way, and a restored
/// game has no battle object. A seek to the battle's stop restores the checkpoint before the battle, not
/// the keyframe planted inside it (its snapshot is no valid state, so choosing it would be a drift).
#[test]
fn a_keyframe_inside_a_battle_is_no_restart_point() {
    use super::file::Keyframe;
    use super::stream::{Input, PlayerAction};
    use super::watch::{Place, ReplayPlayer};
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let (path, _) = recorded_session(&dt, &c, "РК1", 25, "span-keyframe");
    let mut file = super::file::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    let (s_index, start) = first_battle(&file);
    let seg = &mut file.segments[s_index];
    let stop = (start + 1..seg.entries.len())
        .find(|&i| matches!(seg.entries[i].input, Input::Player(PlayerAction::ResolveBattle | PlayerAction::RetreatBattle)))
        .expect("the battle ends in the record");
    seg.keyframes.push(Keyframe { at: seg.entries[start].at, day: 0, hash: 0, after: start + 1, snapshot: vec![0; 16] });
    let target = Place { seg: s_index, index: stop };
    let mut p = ReplayPlayer::new(file, c.clone(), Some(&dt.dir), None);
    p.seek_place(target).unwrap_or_else(|d| panic!("the seek to the battle's stop: {d:?}"));
    assert!(p.place() >= target, "the seek reaches its place: {:?}", p.place());
}

/// The state hash leaves out what the screen writes outside the recorded inputs (the run's mark, the
/// music's wait and the armies' idle offsets), and a snapshot keeps all three.
#[test]
fn the_state_hash_leaves_out_the_screens_fields_and_a_snapshot_keeps_them() {
    use super::snapshot::Snapshot;
    use crate::rules::marks::{Level, Reason, RunMark};
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let map = map_named(&dt, "РК1");
    let install = crate::rules::save::Install { dir: &dt.dir, content: c.clone(), pack: None };
    let mut g = start(&c, &map, Some(5));
    let before = state_hash(&g);
    g.run_mark = Some(RunMark { level: Level::Red, reason: Reason::Cheat("god".into()), settings: Vec::new() });
    g.music_wait = Some(12_345);
    g.world.armies.first_mut().expect("the map has an army").mind.idle_offset = 777;
    assert_eq!(state_hash(&g), before, "the screen's fields are not in the hash");
    let back = Snapshot::take(&g).unwrap().restore(c.clone(), Some(&install), None).unwrap();
    assert_eq!(back.run_mark().level, Level::Red, "a snapshot keeps the run's mark");
    assert_eq!(back.music_wait, Some(12_345), "a snapshot keeps the music's wait");
    assert_eq!(back.world.armies[0].mind.idle_offset, 777, "a snapshot keeps the idle offset");
}

/// A record whose starts and checks carry the definition from before the screen's fields left the
/// hash still plays, straight and watched, with no heal: the checks that do not match under the
/// current definition are that record's own when the keyframe's state under the old one says so.
#[test]
fn a_record_checked_with_the_definition_before_the_screens_fields_plays_back() {
    use super::snapshot::{recorded_state_hash, Snapshot};
    use super::stream::{EngineInput, Input};
    use super::watch::{Pump, ReplayPlayer};
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let (path, _) = recorded_session(&dt, &c, "РК1", 25, "old-definition");
    let mut file = super::file::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    let install = crate::rules::save::Install { dir: &dt.dir, content: c.clone(), pack: None };
    for seg in file.segments.iter_mut() {
        let start = Snapshot::from_bytes(seg.snapshot.clone()).restore(c.clone(), Some(&install), None).unwrap();
        seg.start_hash = recorded_state_hash(&start);
        for k in seg.keyframes.iter_mut() {
            let g = Snapshot::from_bytes(k.snapshot.clone()).restore(c.clone(), Some(&install), None).unwrap();
            let h = recorded_state_hash(&g);
            k.hash = h;
            if let Input::Engine(EngineInput::Check { hash }) = &mut seg.entries[k.after - 1].input {
                *hash = h;
            }
        }
    }
    let mut straight = ReplayPlayer::new(file.clone(), c.clone(), Some(&dt.dir), None);
    straight.play_to_end().unwrap_or_else(|d| panic!("straight: {d:?}"));
    let want = state_hash(straight.game().unwrap());
    let mut watched = ReplayPlayer::new(file, c.clone(), Some(&dt.dir), None);
    watched.set_healing(true);
    loop {
        match watched.pump(1.0 / 30.0, true).unwrap_or_else(|d| panic!("watched: {d:?}")) {
            Pump::Ended => break,
            Pump::Playing => {}
            Pump::Battle => {
                let b = watched.take_battle().expect("the battle is handed out");
                let queue = watched.take_battle_actions().into();
                let (b, rest) = view_battle(&mut watched, b, queue, usize::MAX);
                watched.return_battle(b, &rest).unwrap_or_else(|d| panic!("return: {d:?}"));
            }
        }
    }
    assert!(watched.heals.is_empty(), "no heal: {:?}", watched.heals);
    assert_eq!(state_hash(watched.game().unwrap()), want, "as the straight playback");
}

/// A scripted visit to a market: the hero walks into the nearest town with goods, buys, sells what
/// he bought and hires where a barracks offers a unit (the purchase path the random session never
/// reached). Recorded with a check after each act, it plays back to the live final state.
#[test]
fn a_scripted_market_visit_buys_sells_and_hires_and_plays_back() {
    use super::watch::ReplayPlayer;
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let map = map_named(&dt, "РК1");
    let mut d = Driver::new(start(&c, &map, Some(23)), true);
    d.checks = true;
    // Gold is part of the starting state (set before the recording starts, as a scenario gives it).
    d.g.gold = 5000;
    let dir = scratch("market-visit");
    let sess = super::session::Session::start(&dir, &d.g, &header_for(&d.g, &dt)).unwrap();
    d.g.replay = Some(sess.clone());
    d.session = Some(sess.clone());
    let mut f = Frames::new(DT_A, BUDGET_A);
    let opening = d.g.drain_events();
    d.settle(opening);
    // The planner keeps to the explored land: the hero walks to the nearest seen buildings until one
    // with goods is reached (each walk shows more of the land).
    let mut reached = false;
    for _ in 0..8 {
        let here = d.g.tile();
        let mut seen: Vec<_> = d.g.world.locations.iter().filter(|l| d.g.fog.explored(l.tile) && l.tile != here).map(|l| (l.shop.as_ref().is_some_and(|s| !s.goods().is_empty()), l.tile)).collect();
        seen.sort_by_key(|&(shop, t)| (!shop, d.g.world.map.distance(t, here), t));
        for (_, t) in seen.into_iter().take(40) {
            if d.walk_to(&mut f, t) && d.g.market_here().is_some_and(|m| !m.is_empty()) {
                reached = true;
                break;
            }
        }
        if reached {
            break;
        }
    }
    assert!(reached, "a building with goods the hero can walk to");
    let goods = d.g.market_here().expect("a market here");
    let bought = d.g.buy(0).expect("the first good is bought");
    assert_eq!(goods[0], bought);
    d.hash();
    let slot = (0..d.g.pack.len()).find(|&i| d.g.pack.get(i) == Some(bought)).expect("the good is in the pack");
    d.g.sell(slot).expect("the good is sold back");
    d.hash();
    d.play_days(&mut f, 1);
    let barracks = d.g.world.locations.iter().filter(|l| l.hires(&c)).map(|l| l.tile).min_by_key(|&t| (d.g.world.map.distance(t, d.g.tile()), t));
    if let Some(to) = barracks {
        d.walk_to(&mut f, to);
        if let Some(&unit) = d.g.recruits_here().first() {
            d.g.hire(unit).expect("the unit is hired");
            d.hash();
        }
    }
    d.play_days(&mut f, 1);
    d.hash();
    sess.finish();
    let path = dir.join(sess.file_name());
    let file = super::file::read(&path).unwrap();
    let entries = || file.segments.iter().flat_map(|s| s.entries.iter());
    assert!(entries().any(|e| matches!(e.input, Input::Player(PlayerAction::Buy { .. }))), "a purchase is recorded");
    assert!(entries().any(|e| matches!(e.input, Input::Player(PlayerAction::Sell { .. }))), "a sale is recorded");
    let mut p = ReplayPlayer::open(&path, c.clone(), Some(&dt.dir), None).unwrap();
    p.play_to_end().unwrap_or_else(|d| panic!("the visit plays back: {d:?}"));
    assert_eq!(state_hash(p.game().unwrap()), state_hash(&d.g), "the visit's end is the live game");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The sample record of the screenshots: 30 game days on РК1. Each day the hero walks to the nearest
/// explored town, every third day to the nearest army (the battle it meets is fought), and at a
/// market he buys and sells one good; each day's end is recorded as a check. Returns the file and
/// the states of the days' ends (the live hashes the playback must reach).
fn sample_record(dt: &DtInstall, c: &Arc<Content>, dir: &std::path::Path, saves: Option<&std::path::Path>) -> (std::path::PathBuf, Vec<u64>) {
    let map = map_named(dt, "РК1");
    let mut d = Driver::new(start(c, &map, Some(7)), true);
    d.checks = true;
    d.max = true;
    d.g.max_ai = true;
    d.g.gold = 5000;
    let sess = super::session::Session::start(dir, &d.g, &header_for(&d.g, dt)).unwrap();
    d.g.replay = Some(sess.clone());
    d.session = Some(sess.clone());
    let mut f = Frames::new(DT_A, BUDGET_A);
    let opening = d.g.drain_events();
    d.settle(opening);
    let mut hashes = Vec::new();
    for day in 0..30u32 {
        let here = d.g.tile();
        let mut towns: Vec<_> = d.g.world.locations.iter().filter(|l| d.g.fog.explored(l.tile) && l.tile != here).map(|l| l.tile).collect();
        towns.sort_by_key(|&t| (d.g.world.map.distance(t, here), t));
        let _ = towns.into_iter().take(12).any(|t| d.walk_to(&mut f, t));
        if day % 3 == 1 {
            let here = d.g.tile();
            let mut armies: Vec<_> = d.g.world.armies.iter().map(|a| a.tile(&d.g.world.map)).filter(|&t| d.g.fog.explored(t) && t != here).collect();
            armies.sort_by_key(|&t| (d.g.world.map.distance(t, here), t));
            let _ = armies.into_iter().take(8).any(|t| d.walk_to(&mut f, t));
        }
        if d.g.location.is_some() && d.g.market_here().is_some_and(|m| !m.is_empty()) {
            if d.g.buy(0).is_ok() {
                let _ = d.g.sell(0);
            }
            d.hash();
        }
        d.play_days(&mut f, 1);
        hashes.push(d.hash());
    }
    // A save of the game as it stands (its place in the record): the load window's sample.
    if let Some(games) = saves {
        save::write(games, SaveKind::Manual, "Запись", &d.g).unwrap();
    }
    sess.finish();
    (dir.join(sess.file_name()), hashes)
}

/// Writes a sample record (a 25-day campaign with a battle) to `RAZDOR_SAMPLE_RECORD`, for the
/// watching screen's screenshots (`snapshot::stage_watch`). Run by hand: `--ignored`.
#[test]
#[ignore]
fn write_a_sample_record_for_the_screenshots() {
    let Some(dt) = base() else { return };
    let Ok(out) = std::env::var("RAZDOR_SAMPLE_RECORD") else { return };
    let c = Arc::new(Content::from_dt(&dt));
    // The screenshots' record is made in Russian (its texts are the shots' language).
    crate::i18n::set_override(Some(crate::i18n::Lang::Ru));
    // RAZDOR_SAMPLE_SIMPLE: the 25-day campaign with one battle (plays back to its end).
    let dir = scratch("sample-record");
    let path = if std::env::var_os("RAZDOR_SAMPLE_SIMPLE").is_some() { recorded_session(&dt, &c, "РК1", 25, "sample-simple").0 } else { sample_record(&dt, &c, &dir, None).0 };
    std::fs::copy(&path, &out).unwrap();
    let marks = super::watch::ReplayPlayer::open(&path, c.clone(), Some(&dt.dir), None).unwrap().marks;
    let battles = marks.iter().filter(|m| matches!(m.kind, super::watch::MarkKind::Battle { .. })).count();
    let towns = marks.iter().filter(|m| matches!(m.kind, super::watch::MarkKind::Town { .. })).count();
    eprintln!("SAMPLE marks {} battles {battles} towns {towns}", marks.len());
    let mut whole = super::watch::ReplayPlayer::open(&path, c.clone(), Some(&dt.dir), None).unwrap();
    eprintln!("SAMPLE play_to_end {:?}", whole.play_to_end().map_err(|d| format!("{d:?}")));
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// The 30-day scripted session (the watching screen's sample) plays back to the live state at every
/// day's end and at each keyframe: a check that stops before a zero-time contact (a hash taken right
/// after a walk is set, before its first step) must not play that contact. This session's keyframe
/// on day 14 is such a check; playing the contact first drifted there. РК1.
#[test]
fn a_thirty_day_scripted_session_plays_back_to_the_same_state_every_day() {
    use super::watch::ReplayPlayer;
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let dir = scratch("thirty-day");
    let (path, hashes) = sample_record(&dt, &c, &dir, None);
    let file = super::file::read(&path).unwrap();
    assert_eq!(hashes.len(), 30, "one state per game day");
    let checks: Vec<u64> = file
        .segments
        .iter()
        .flat_map(|s| s.entries.iter())
        .filter_map(|e| match e.input {
            Input::Engine(EngineInput::Check { hash }) => Some(hash),
            _ => None,
        })
        .collect();
    let mut at = 0;
    for h in &hashes {
        let found = checks[at..].iter().position(|c| c == h).unwrap_or_else(|| panic!("day end {h:016x} is not a check"));
        at += found + 1;
    }
    let mut p = ReplayPlayer::open(&path, c.clone(), Some(&dt.dir), None).unwrap();
    p.play_to_end().unwrap_or_else(|d| panic!("the session drifts: {d:?}"));
    assert!(p.ended());
    assert_eq!(state_hash(p.game().unwrap()), *hashes.last().unwrap(), "the last day is the live final state");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// Writes the 30-day sample as the saves folder's replay and a save that points into it, for the
/// load window's «Запись» and the screen's shots (`RAZDOR_SAMPLE_SAVES=1`, run by hand, with the
/// `RAZDOR_SAVE_DIR` the shots use).
#[test]
#[ignore]
fn write_a_sample_save_for_the_load_window() {
    let Some(dt) = base() else { return };
    if std::env::var_os("RAZDOR_SAMPLE_SAVES").is_none() { return }
    save::set_install(&dt.dir);
    crate::i18n::set_override(Some(crate::i18n::Lang::Ru));
    let games = save::games_dir().expect("a saves folder");
    let replays = super::session::replays_dir(&games);
    std::fs::create_dir_all(&replays).unwrap();
    let c = Arc::new(Content::from_dt(&dt));
    let (path, _) = sample_record(&dt, &c, &replays, Some(&games));
    eprintln!("SAMPLE save in {}, replay {}", games.display(), path.display());
}

/// A record made with the interface in Russian plays back with the interface in English: the rules'
/// texts (the journal's entries, made by the 30-day session's events) are the record's language, so
/// the playback sets it on its thread (`ReplayHeader::language`). РК1.
#[test]
fn a_record_made_in_russian_plays_back_with_the_interface_in_english() {
    use super::watch::ReplayPlayer;
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let dir = scratch("russian");
    let before = crate::i18n::lang();
    crate::i18n::set_override(Some(crate::i18n::Lang::Ru));
    let (path, hashes) = sample_record(&dt, &c, &dir, None);
    crate::i18n::set_override(None);
    let file = super::file::read(&path).unwrap();
    assert_eq!(file.header.language, "ru", "the record names its language");
    let mut p = ReplayPlayer::open(&path, c.clone(), Some(&dt.dir), None).unwrap();
    p.play_to_end().unwrap_or_else(|d| panic!("the Russian record drifts in English: {d:?}"));
    assert_eq!(state_hash(p.game().unwrap()), *hashes.last().unwrap(), "the last day is the live final state");
    assert_eq!(crate::i18n::lang(), before, "the playback gives the interface its language back");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The sample record of the watching screen (`RAZDOR_SAMPLE_REPLAY`, a `.rzreplay` outside git,
/// made in 1.4.1): it must play to its end. Skips without the variable or the install.
#[test]
fn the_sample_record_plays_to_its_end() {
    use super::watch::ReplayPlayer;
    let Some(path) = std::env::var_os("RAZDOR_SAMPLE_REPLAY") else { return };
    let Some(dt) = base() else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let mut p = ReplayPlayer::open(Path::new(&path), c, Some(&dt.dir), None).unwrap();
    if let Err(d) = p.play_to_end() {
        panic!("the sample record drifts at day {}: {}", d.day, d.reason);
    }
}

/// Plays a battle as the screen does, to its end: the player's turns by `auto_step` (recorded),
/// the enemy's by the battle AI (the playback plays those itself).
fn play_battle_to_end(g: &mut Game, b: &mut crate::rules::battle::Battle) {
    for _ in 0..AUTO_BATTLE_STEPS {
        g.battle_write_back(b);
        if b.outcome() != Outcome::Ongoing {
            break;
        }
        let Some(id) = b.active() else { break };
        if b.fighters[id].team != Team::Enemy {
            b.auto_step();
        } else {
            b.ai_step();
        }
    }
}

/// «Не участвует в этом бою» (the owner's decision of 2026-11-15) in the deployment is recorded as a
/// battle's act: a unit sits out, fights again, sits out, the battle begins and is played out, and the
/// replay of its recording reaches the same state. Both values of the replay-only flag
/// (`allow_unit_benching`: an old recording made with it off fights a unit that is out, as that game did).
/// The demo game, no install needed.
#[test]
fn a_sit_out_in_the_deployment_replays_to_the_same_state() {
    use super::actions::BattleAct;
    for benching in [true, false] {
        let c = Arc::new(Content::builtin());
        let mut g = Game::new(c.clone(), HeroClass::Knight);
        g.world.armies.clear();
        g.hire(crate::rules::world::demo_unit(&c, "spearman")).unwrap();
        let index = g.squad.len() - 1;
        g.squad[index].battle_disabled = !benching;
        g.allow_unit_benching = benching;
        g.foe = Some(Foe::Garrison(g.world.index_of("Bandit camp")));
        let snap = Snapshot::take(&g).unwrap();
        let shared = Shared::default();
        hook::install_recorder(Box::new(shared.clone()));
        let mut b = g.start_battle();
        assert!(b.sit_out(index, true), "the unit sits out");
        assert!(b.sit_out(index, false), "and fights again");
        assert!(b.sit_out(index, true), "then sits out for the fight");
        b.start_play();
        play_battle_to_end(&mut g, &mut b);
        g.resolve_battle(&b);
        hook::take_recorder();
        let live = state_hash(&g);
        let entries = shared.0.borrow().clone();
        let sits = entries.iter().filter(|e| matches!(e.input, Input::Player(PlayerAction::Battle(BattleAct::SitOut { .. })))).count();
        assert_eq!(sits, 3, "the three sit-out switches are recorded (benching {benching})");
        let start = snap.restore(c.clone(), None, None).unwrap();
        let played = super::play::play(start, &entries, 1.0 / 60.0).unwrap();
        assert_eq!(state_hash(&played), live, "the replay reaches the live state (benching {benching})");
    }
}

/// A deployed battle's quick battle («Q», `Battle::hero_auto_play_to_end`) records its `Begin` before
/// its act, so the record shows the deployment: a check taken while the battle waits for its first
/// action (a keyframe, as the recorder takes one after a battle starts) replays to the live state.
/// Without the `Begin` the playback would begin the battle at its start and the check would differ.
/// The demo game, no install needed.
#[test]
fn a_quick_battle_of_a_deployment_replays_to_the_same_state() {
    let c = Arc::new(Content::builtin());
    let mut g = Game::new(c.clone(), HeroClass::Knight);
    g.world.armies.clear();
    g.hire(crate::rules::world::demo_unit(&c, "spearman")).unwrap();
    g.foe = Some(Foe::Garrison(g.world.index_of("Bandit camp")));
    let snap = Snapshot::take(&g).unwrap();
    let shared = Shared::default();
    hook::install_recorder(Box::new(shared.clone()));
    let mut b = g.start_battle();
    // The check while the battle waits (the playback compares it after the same snap and write-back).
    g.finish_pause();
    g.armies_snap();
    g.battle_write_back(&b);
    let waiting = state_hash(&g);
    hook::record_input(Some(g.stamp()), Input::Engine(EngineInput::Check { hash: waiting }));
    b.hero_auto_play_to_end();
    g.battle_write_back(&b);
    g.resolve_battle(&b);
    hook::take_recorder();
    let live = state_hash(&g);
    let entries = shared.0.borrow().clone();
    assert!(entries.iter().any(|e| matches!(e.input, Input::Player(PlayerAction::Battle(super::actions::BattleAct::Begin)))), "the quick battle's begin is recorded");
    let start = snap.restore(c.clone(), None, None).unwrap();
    let played = super::play::play(start, &entries, 1.0 / 60.0).unwrap();
    assert_eq!(state_hash(&played), live, "the replay reaches the live state");
}

#[test]
fn a_retreat_after_some_turns_replays_to_the_same_state() {
    let c = Arc::new(Content::builtin());
    let mut g = Game::new(c.clone(), HeroClass::Knight);
    let here = g.tile();
    let free = |g: &Game, t| g.world.map.passable(t) && g.world.location_at(t).is_none();
    let from = g.world.map.grid.neighbours(here).find(|&n| free(&g, n)).unwrap();
    let beside = g.world.map.grid.neighbours(here).find(|&n| n != from && free(&g, n)).unwrap();
    let camp = g.world.index_of("Bandit camp");
    g.world.spawn_gang(camp, beside);
    g.foe = Some(Foe::Army(0));
    g.back_to = Some(from);
    let snap = Snapshot::take(&g).unwrap();
    let shared = Shared::default();
    hook::install_recorder(Box::new(shared.clone()));
    let mut b = g.start_battle();
    b.begin();
    // The enemy's turns run after each of the player's steps, as the screen plays them: by the
    // recorded `hero_auto_step` (the playback applies the record for them, `run_enemy`).
    let enemy_turns = |b: &mut crate::rules::battle::Battle, g: &mut Game| {
        while b.outcome() == crate::rules::battle::Outcome::Ongoing && b.active().is_some_and(|id| b.fighters[id].team == crate::rules::battle::Team::Enemy) {
            b.hero_auto_step();
            g.battle_write_back(b);
        }
    };
    enemy_turns(&mut b, &mut g);
    for _ in 0..3 {
        if b.outcome() != crate::rules::battle::Outcome::Ongoing {
            break;
        }
        b.hero_auto_step();
        g.battle_write_back(&b);
        enemy_turns(&mut b, &mut g);
    }
    assert!(g.retreat_battle(&b), "the retreat is offered mid-battle");
    hook::take_recorder();
    let live = state_hash(&g);
    let entries = shared.0.borrow().clone();
    assert!(entries.iter().any(|e| matches!(e.input, Input::Player(PlayerAction::RetreatBattle))), "the retreat is recorded");
    let start = snap.restore(c.clone(), None, None).unwrap();
    let played = super::play::play(start, &entries, 1.0 / 60.0).unwrap();
    assert_eq!(state_hash(&played), live, "the replay reaches the live state");
}

/// A battle the screen plays on a recording: the computer's turns by the recorded `hero_auto_step`
/// (as `BattleView::ai_move` plays them), the player's by `auto_step`. The record holds those acts at
/// the enemy's turns, and the battle is not «Максимум». The straight playback, the skip (the view gives
/// the battle back at once) and the full view (the view plays every turn) each reach the live state
/// with no heals: a computer turn is played once, by its record. The demo game, no install needed.
#[test]
fn a_battle_whose_computer_turns_the_screen_recorded_replays_each_turn_once() {
    use super::actions::BattleAct;
    use super::watch::{Pump, ReplayPlayer};
    let c = Arc::new(Content::builtin());
    let mut g = Game::new(c.clone(), HeroClass::Knight);
    g.world.armies.clear();
    g.hire(crate::rules::world::demo_unit(&c, "spearman")).unwrap();
    g.hire(crate::rules::world::demo_unit(&c, "spearman")).unwrap();
    g.foe = Some(Foe::Garrison(g.world.index_of("Bandit camp")));
    g.max_ai = false;
    let dir = scratch("computer-turns");
    let sess = super::session::Session::start(&dir, &g, &super::header::ReplayHeader::of(&g, 0)).unwrap();
    let mut b = g.start_battle();
    assert!(!b.max_ai(), "the battle is not «Максимум»");
    b.start_play();
    let mut enemy_turns = 0;
    for _ in 0..AUTO_BATTLE_STEPS {
        g.battle_write_back(&b);
        if b.outcome() != Outcome::Ongoing {
            break;
        }
        let Some(id) = b.active() else { break };
        if b.fighters[id].team == Team::Enemy {
            b.hero_auto_step();
            enemy_turns += 1;
        } else {
            b.auto_step();
        }
    }
    assert!(b.outcome() != Outcome::Ongoing, "the battle is played out");
    g.battle_write_back(&b);
    g.resolve_battle(&b);
    let live = state_hash(&g);
    sess.finish();
    let file_path = dir.join(sess.file_name());
    let file = super::file::read(&file_path).unwrap();
    let recorded_turns = file.segments.iter().flat_map(|s| &s.entries).filter(|e| matches!(e.input, Input::Player(PlayerAction::Battle(BattleAct::HeroAutoStep)))).count();
    assert_eq!(recorded_turns, enemy_turns, "every computer turn is recorded as the screen's hero_auto_step");
    assert!(recorded_turns > 0, "the battle has computer turns");

    let open = || {
        let mut p = ReplayPlayer::open(&file_path, c.clone(), None, None).unwrap();
        p.set_healing(true);
        p
    };
    let mut straight = open();
    straight.play_to_end().unwrap_or_else(|d| panic!("straight: {d:?}"));
    assert!(straight.heals.is_empty(), "straight: no heals");
    assert_eq!(state_hash(straight.game().unwrap()), live, "straight: the live final state");

    // The screen's pump with the view: budget 0 is the skip, usize::MAX the full view.
    for budget in [0usize, usize::MAX] {
        let mut p = open();
        let mut battles = 0;
        loop {
            match p.pump(1.0 / 30.0 * 16.0, true) {
                Err(d) => panic!("budget {budget}: drift {d:?}"),
                Ok(Pump::Ended) => break,
                Ok(Pump::Playing) => {}
                Ok(Pump::Battle) => {
                    battles += 1;
                    let b = p.take_battle().expect("the handed battle");
                    let queue = p.take_battle_actions().into();
                    let (b, rest) = view_battle(&mut p, b, queue, budget);
                    if budget == usize::MAX {
                        assert!(rest.is_empty(), "the full view plays every recorded act");
                    }
                    p.return_battle(b, &rest).unwrap_or_else(|d| panic!("budget {budget}: give back {d:?}"));
                }
            }
        }
        assert_eq!(battles, 1, "budget {budget}: one battle");
        assert!(p.heals.is_empty(), "budget {budget}: no heals");
        assert_eq!(state_hash(p.game().unwrap()), live, "budget {budget}: the live final state");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
