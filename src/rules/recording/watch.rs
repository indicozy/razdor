//! The replay's player, without a window: it opens a `.rzreplay`, starts each segment from its
//! snapshot, plays its records (`play::Player`), checks every checkpoint, and follows the
//! segments across the loads. It seeks to a day through the nearest keyframe before it, and it
//! builds the timeline's marks from the file (the days, the battles' starts, the towns taken, the
//! hero's fall and the victory: the last three at keyframe precision, as the keyframes are the
//! only states the file holds). A checkpoint that does not match stops the playback at the last
//! good place, with a [`Drift`] that names the version which recorded the replay.
//! Design: `docs/superpowers/specs/2026-11-11-replays-design.md`; the flow: `docs/flows/replays.md`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::actions::BattleAct;
use super::battle_start::BattleStart;
use super::file::{read, ReplayFile, Segment};
use super::header::ReplayHeader;
use super::hook;
use super::play::{needs_next_act, next_battle_act, Player};
use super::snapshot::{recorded_state_hash, state_hash, Snapshot};
use super::stream::{Entry, EngineInput, Input, PlayerAction};
use crate::rules::battle::{patch_globals, set_patch_globals, Battle, Outcome, Team};
use crate::rules::content::Content;
use crate::rules::game::{Event, Game};
use crate::rules::music::WORLD_THEME;
use crate::rules::save::Install;

/// The game time of one playback frame (the states do not depend on it, see `play`).
const FRAME_DT: f32 = 1.0 / 30.0;

/// What a [`ReplayPlayer::pump`] stopped at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pump {
    /// The budget is spent, or a seek is under way and reached its place: call again.
    Playing,
    /// A battle begins at the place: the caller takes it (`take_battle`), plays its actions
    /// (`next_battle_act`) and gives it back (`return_battle`).
    Battle,
    /// The file is played to its end.
    Ended,
}

/// What one budgeted entry step came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// An entry was applied.
    Applied,
    /// The budget ran out before the entry's place.
    Budget,
    /// A battle begins and is handed to the view.
    Battle,
    /// The file has no entries left.
    End,
}

/// A seek under way: the pumps play on until the game is in this day or at this place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seek {
    Day(u64),
    Place(Place),
}

/// A place in the file: a segment and how many of its entries come before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Place {
    pub seg: usize,
    pub index: usize,
}

/// What a timeline mark is.
#[derive(Clone, Debug, PartialEq)]
pub enum MarkKind {
    /// A checkpoint's day (a segment's start, or a keyframe every 10 game days).
    Day,
    /// A battle begins: the attacker, and the unit names on each side.
    Battle { attacker: Team, player: Vec<String>, enemy: Vec<String> },
    /// A town (or other building) became the player's, at the keyframe that first shows it.
    Town { name: String },
    /// The hero fell.
    HeroDown,
    /// The campaign's victory (its camps are cleared).
    Victory,
}

/// A timeline mark: its day, what it is, and the place to seek to.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub day: u64,
    pub kind: MarkKind,
    pub at: Place,
}

/// A checkpoint that does not match: the playback stopped there. `version` is the Razdor that
/// recorded the replay (the message «Запись сделана в версии {version} и дальше расходится»).
#[derive(Clone, Debug, PartialEq)]
pub struct Drift {
    pub day: u64,
    pub version: String,
    /// The place of the checkpoint that failed.
    pub at: Place,
    pub reason: String,
}

/// The player of one replay file.
pub struct ReplayPlayer {
    pub header: ReplayHeader,
    segments: Vec<Segment>,
    content: Arc<Content>,
    install: Option<PathBuf>,
    /// The map's bytes the game carried when it was recorded (a map outside the install, e.g. a
    /// Hub map): a snapshot of that map reads them when the install lacks the file.
    map: Option<Arc<[u8]>>,
    /// The timeline's marks, in file order.
    pub marks: Vec<Mark>,
    /// The game being played (none before a start, or after the file's end).
    player: Option<Player>,
    /// The segment and entry the playback is at (the next entry to play).
    seg: usize,
    idx: usize,
    /// The place of the last entry played without a mismatch.
    last_good: Place,
    /// Set once a checkpoint did not match.
    pub drift: Option<Drift>,
    /// The seek under way (`begin_seek_day`, `begin_seek_place`), if any.
    seek: Option<Seek>,
    /// A battle the pump reached and handed out (`take_battle`), not yet taken.
    pending_battle: Option<Battle>,
    /// The thread's language override before the playback call (`arm`), back at `disarm`.
    own_lang: std::cell::Cell<Option<Option<crate::i18n::Lang>>>,
    /// The read-only section of the playback call (`arm` takes it, `disarm` lets it go): nothing the
    /// playback does is recorded into the live record that may be attached to this thread.
    read_only: std::cell::RefCell<Option<hook::ReadOnly>>,
    /// Whether a mismatch heals instead of stopping the playback (see [`ReplayPlayer::set_healing`]).
    healing: bool,
    /// The mismatches healed so far, in file order (healing only; a healed mismatch is not a drift).
    pub heals: Vec<Drift>,
    /// Per segment, its battle spans (`battle_spans`): the keyframes inside one are no restart points.
    spans: Vec<Vec<(usize, usize)>>,
    /// The records a battle's span holds besides its actions (the screen's own calls, the music
    /// draws), taken with the battle's actions (`take_battle_actions`) and played when it is given back.
    battle_extras: Vec<Entry>,
}

/// The battle spans of a segment's entries: each `StartBattle` at `start` with the index of its
/// stop, the battle's `ResolveBattle` or `RetreatBattle`, or the next `StartBattle` or the entries'
/// end when it has none. A keyframe with `after` in `(start, stop]` is inside the battle (its state
/// has the battle under way, and a restored game has no battle object); `after == start` and
/// `after == stop + 1` are outside.
fn battle_spans(entries: &[Entry]) -> Vec<(usize, usize)> {
    let is_stop = |e: &Entry| matches!(e.input, Input::Player(PlayerAction::StartBattle | PlayerAction::ResolveBattle | PlayerAction::RetreatBattle));
    let mut spans = Vec::new();
    let mut i = 0;
    while i < entries.len() {
        if matches!(entries[i].input, Input::Player(PlayerAction::StartBattle)) {
            let stop = (i + 1..entries.len()).find(|&j| is_stop(&entries[j])).unwrap_or(entries.len());
            spans.push((i, stop));
            i = stop;
        } else {
            i += 1;
        }
    }
    spans
}

impl ReplayPlayer {
    /// Opens the replay file at `path`. `install` is the game's install folder: a map's snapshots
    /// read the map from it (the demo needs none). `map` is the map's bytes the game carried (see
    /// the field), if the caller has them.
    pub fn open(path: &Path, content: Arc<Content>, install: Option<&Path>, map: Option<Arc<[u8]>>) -> Result<ReplayPlayer, String> {
        Ok(ReplayPlayer::new(read(path)?, content, install, map))
    }

    /// The player of a file already read (the tests change a file before playing it).
    pub fn new(file: ReplayFile, content: Arc<Content>, install: Option<&Path>, map: Option<Arc<[u8]>>) -> ReplayPlayer {
        let spans = file.segments.iter().map(|s| battle_spans(&s.entries)).collect();
        let mut p = ReplayPlayer {
            header: file.header,
            segments: file.segments,
            spans,
            battle_extras: Vec::new(),
            content,
            install: install.map(Path::to_path_buf),
            map,
            marks: Vec::new(),
            player: None,
            seg: 0,
            idx: 0,
            last_good: Place { seg: 0, index: 0 },
            drift: None,
            seek: None,
            pending_battle: None,
            own_lang: std::cell::Cell::new(None),
            read_only: std::cell::RefCell::new(None),
            healing: false,
            heals: Vec::new(),
        };
        p.marks = p.build_marks();
        p
    }

    /// The game at the playback's place (none before the first seek or advance).
    pub fn game(&self) -> Option<&Game> {
        self.player.as_ref().map(|p| &p.game)
    }

    /// The place the playback is at: the next entry to play.
    pub fn place(&self) -> Place {
        Place { seg: self.seg, index: self.idx }
    }

    /// The place of the last entry played without a mismatch (where a drift stops the game).
    pub fn last_good(&self) -> Place {
        self.last_good
    }

    /// Turns healing on or off. Off (the default), a checkpoint that does not match stops the
    /// playback with a [`Drift`]. On, the mismatch is recorded in `heals` and the playback goes on from
    /// the next checkpoint of the file: its state is the recorded one (see [`ReplayPlayer::heal_from`]).
    /// A checkpoint that cannot be restored is a drift either way.
    pub fn set_healing(&mut self, on: bool) {
        self.healing = on;
    }

    /// Whether the file is played to its end.
    pub fn ended(&self) -> bool {
        self.seg >= self.segments.len()
    }

    /// The file's segments, for the tests and the marks.
    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    /// Plays the next entry. `Ok(true)` when one was played, `Ok(false)` at the file's end. A
    /// checkpoint that does not match stops the playback (`drift`) and gives its [`Drift`].
    pub fn advance(&mut self) -> Result<bool, Drift> {
        self.arm();
        let r = self.step_all();
        self.disarm();
        r
    }

    /// The game's day of the file's first checkpoint (the clock's day at the start of the replay):
    /// a day counted from the start is the game's day minus this.
    pub fn first_day(&self) -> u64 {
        self.segments.first().map_or(0, |s| s.start_day)
    }

    /// Installs the playback of the current segment for the calls that follow (the hook is per
    /// thread, and each public call takes it away again, so the replays of other players never meet).
    fn arm(&self) {
        if self.player.is_some() && self.seg < self.segments.len() {
            hook::install_playback(&self.segments[self.seg].entries);
        }
        // The rules write texts into the game in the record's language (see `ReplayHeader::language`),
        // on this thread only.
        // Nested calls (`advance` → `step_all`) keep the first one's saved language.
        if let Some(lang) = crate::i18n::Lang::from_code(&self.header.language).filter(|_| self.own_lang.get().is_none()) {
            self.own_lang.set(Some(crate::i18n::set_override(Some(lang))));
        }
        if self.read_only.borrow().is_none() {
            *self.read_only.borrow_mut() = Some(hook::read_only());
        }
    }

    /// Ends a playback call: the hook's records are taken away and the player's own language is
    /// back (see [`ReplayPlayer::arm`]).
    fn disarm(&self) {
        hook::take_playback();
        self.read_only.take();
        if let Some(own) = self.own_lang.take() {
            crate::i18n::set_override(own);
        }
    }

    /// Plays to the file's end (the whole replay), or to its first drift.
    pub fn play_to_end(&mut self) -> Result<(), Drift> {
        while self.advance()? {}
        Ok(())
    }

    /// Goes to the state of the latest checkpoint at or before `day` (the nearest keyframe, or a
    /// segment's start), then plays on until the game is in `day` or later. Returns the place it
    /// stops at (the file's end when `day` is past it).
    pub fn seek_day(&mut self, day: u64) -> Result<Place, Drift> {
        let r = self.seek_day_inner(day);
        self.disarm();
        r
    }

    /// Goes to `target` (a place a keyframe or an entry of the file names): from the latest
    /// checkpoint before it, played on to it.
    pub fn seek_place(&mut self, target: Place) -> Result<(), Drift> {
        let r = self.seek_place_inner(target);
        self.disarm();
        r
    }

    fn seek_day_inner(&mut self, day: u64) -> Result<Place, Drift> {
        let (at, bytes) = self.checkpoint_before_day(day).ok_or_else(|| self.fail(Place { seg: 0, index: 0 }, "no checkpoint".into()))?;
        self.start_at(at, &bytes)?;
        loop {
            if self.player.as_ref().is_some_and(|p| p.game.clock.day_index() >= day) {
                return Ok(self.place());
            }
            if !self.step_all()? {
                return Ok(self.place());
            }
        }
    }

    fn seek_place_inner(&mut self, target: Place) -> Result<(), Drift> {
        let (at, bytes) = self.checkpoint_before(target).ok_or_else(|| self.fail(target, "no checkpoint before the place".into()))?;
        self.start_at(at, &bytes)?;
        while self.place() < target {
            if !self.step_all()? {
                break;
            }
        }
        Ok(())
    }

    /// Whether a keyframe of segment `seg` taken after its entry `after` is a restart point: not
    /// inside a battle's span (see [`battle_spans`]).
    fn restartable(&self, seg: usize, after: usize) -> bool {
        !self.spans[seg].iter().any(|&(start, stop)| start < after && after <= stop)
    }

    /// The last checkpoint (a segment's start or a keyframe) whose day is `day` or earlier.
    fn checkpoint_before_day(&self, day: u64) -> Option<(Place, Vec<u8>)> {
        let mut best = None;
        for (s, seg) in self.segments.iter().enumerate() {
            if seg.start_day <= day {
                best = Some((Place { seg: s, index: 0 }, seg.snapshot.clone()));
            }
            for k in seg.keyframes.iter().filter(|k| k.day <= day && self.restartable(s, k.after)) {
                best = Some((Place { seg: s, index: k.after }, k.snapshot.clone()));
            }
        }
        best
    }

    /// The last checkpoint at or before `target` in the file's order.
    fn checkpoint_before(&self, target: Place) -> Option<(Place, Vec<u8>)> {
        let mut best = None;
        for (s, seg) in self.segments.iter().enumerate().take(target.seg + 1) {
            let start = Place { seg: s, index: 0 };
            if start <= target {
                best = Some((start, seg.snapshot.clone()));
            }
            for k in &seg.keyframes {
                let at = Place { seg: s, index: k.after };
                if at <= target && self.restartable(s, k.after) {
                    best = Some((at, k.snapshot.clone()));
                }
            }
        }
        best
    }

    /// The music track the playback is at when it starts at `at`: the last track change the record
    /// made before that place in its segment (the world theme when there is none).
    fn music_pick_before(&self, at: Place) -> usize {
        let entries = &self.segments[at.seg].entries;
        let before = &entries[..at.index.min(entries.len())];
        before
            .iter()
            .rev()
            .find_map(|e| match e.input {
                Input::Engine(EngineInput::Music { pick }) => Some(pick as usize),
                _ => None,
            })
            .unwrap_or(WORLD_THEME)
    }

    /// Restores the game of a checkpoint at `at` and starts playing from there.
    fn start_at(&mut self, at: Place, bytes: &[u8]) -> Result<(), Drift> {
        let game = self.restore(bytes).map_err(|e| self.fail(at, e))?;
        hook::install_playback(&self.segments[at.seg].entries);
        let mut player = Player::new(game, FRAME_DT);
        player.set_music_pick(self.music_pick_before(at));
        self.player = Some(player);
        self.seg = at.seg;
        self.idx = at.index;
        self.last_good = at;
        self.drift = None;
        // A battle the view had is not under way at a new place.
        self.battle_extras.clear();
        Ok(())
    }

    /// One budgeted step of the playback: the next entry, with `left` game seconds at most. A
    /// battle's start is handed out instead of played when `watch` is set.
    fn step(&mut self, left: &mut f32, watch: bool) -> Result<Step, Drift> {
        if let Some(d) = self.drift.clone() {
            return Err(d);
        }
        loop {
            if self.seg >= self.segments.len() {
                return Ok(Step::End);
            }
            if self.player.is_none() {
                let at = Place { seg: self.seg, index: 0 };
                let bytes = self.segments[self.seg].snapshot.clone();
                let start_hash = self.segments[self.seg].start_hash;
                self.start_at(at, &bytes)?;
                let game = &self.player.as_ref().expect("a started game").game;
                let got = state_hash(game);
                // A record made before the screen's fields left the hash carries the old definition.
                if got != start_hash && recorded_state_hash(game) != start_hash {
                    let reason = format!("the segment's start restores to {got:016x}, recorded {start_hash:016x}");
                    if !self.healing {
                        return Err(self.fail(at, reason));
                    }
                    // Healed: the segment plays on from its restored state.
                    let heal = self.fail(at, reason);
                    self.heals.push(heal);
                }
            }
            if self.idx >= self.segments[self.seg].entries.len() {
                if self.seg + 1 == self.segments.len() {
                    // The file's last segment is played out: its game stays (the screen shows the end).
                    self.seg += 1;
                    return Ok(Step::End);
                }
                // A segment's end: the next segment starts from its own state (a load).
                self.player = None;
                self.seg += 1;
                hook::take_playback();
                continue;
            }
            let here = self.place();
            let entry = self.segments[self.seg].entries[self.idx].clone();
            // The battle act after this entry (a battle's start or act runs the computer's turns to it).
            let next = if needs_next_act(&entry) { next_battle_act(&self.segments[self.seg].entries[self.idx + 1..]).cloned() } else { None };
            let player = self.player.as_mut().expect("a started game");
            if watch && matches!(entry.input, Input::Player(PlayerAction::StartBattle)) {
                return match player.start_battle_for_view(&entry, left) {
                    Ok(Some(b)) => {
                        self.pending_battle = Some(b);
                        self.idx += 1;
                        self.last_good = self.place();
                        Ok(Step::Battle)
                    }
                    Ok(None) => Ok(Step::Budget),
                    Err(reason) => self.heal_from(here, reason),
                };
            }
            player.set_next_battle_act(next.as_ref());
            match player.apply_budget(&entry, left) {
                Ok(true) => {
                    self.idx += 1;
                    self.last_good = self.place();
                    return Ok(Step::Applied);
                }
                Ok(false) => return Ok(Step::Budget),
                Err(reason) => {
                    if self.check_by_keyframe(here, &entry) {
                        self.idx += 1;
                        self.last_good = self.place();
                        return Ok(Step::Applied);
                    }
                    return self.heal_from(here, reason);
                }
            }
        }
    }

    /// Whether a check that does not match is a record's check made with the definition before the
    /// screen's fields left the hash: its hash is the keyframe's state under that definition, and the
    /// playback's game (which writes those fields its own way) has the keyframe's state under the
    /// current one. The check is a keyframe's, so the keyframe's state is restored for both. False when
    /// the entry is no keyframe's check, its hash is not the old one of the state, or the states differ.
    fn check_by_keyframe(&self, here: Place, entry: &Entry) -> bool {
        let Input::Engine(EngineInput::Check { hash }) = entry.input else { return false };
        let Some(k) = self.segments[here.seg].keyframes.iter().find(|k| k.after == here.index + 1) else { return false };
        // The restore sets the patch globals: the playback's are put back after it.
        let globals = patch_globals();
        let restored = self.restore(&k.snapshot);
        set_patch_globals(globals);
        match (restored, self.player.as_ref()) {
            (Ok(restored), Some(player)) => recorded_state_hash(&restored) == hash && state_hash(&restored) == state_hash(&player.game),
            _ => false,
        }
    }

    /// The drift at `at` (the playback stops there, see [`ReplayPlayer::advance`]).
    fn stop_at(&mut self, at: Place, reason: String) -> Drift {
        let d = self.fail(at, reason);
        self.drift = Some(d.clone());
        d
    }

    /// A mismatch at `here`. Without healing it is a drift ([`ReplayPlayer::stop_at`]). With healing it is
    /// recorded in `heals`, and the playback goes on from the first checkpoint after `here` in its segment
    /// (a checkpoint's state is the recorded one, so the play goes on from the true state); the place only
    /// moves forward, so it cannot loop. Without such a checkpoint the playback goes on at the next
    /// segment's start (a load), and without one the file ends here and the game stays. A checkpoint that
    /// cannot be restored is a drift.
    fn heal_from(&mut self, here: Place, reason: String) -> Result<Step, Drift> {
        if !self.healing {
            return Err(self.stop_at(here, reason));
        }
        let heal = self.fail(here, reason);
        self.heals.push(heal);
        let seg = here.seg;
        let next = self.segments[seg].keyframes.iter().find(|k| k.after > here.index && self.restartable(seg, k.after)).map(|k| (k.after, k.snapshot.clone()));
        if let Some((after, bytes)) = next {
            return match self.start_at(Place { seg, index: after }, &bytes) {
                Ok(()) => Ok(Step::Applied),
                Err(d) => {
                    self.drift = Some(d.clone());
                    Err(d)
                }
            };
        }
        if seg + 1 < self.segments.len() {
            self.player = None;
            self.seg = seg + 1;
            self.idx = 0;
            hook::take_playback();
            return Ok(Step::Applied);
        }
        // No later checkpoint and no next segment: the file ends here, and the game stays.
        self.seg = self.segments.len();
        hook::take_playback();
        Ok(Step::End)
    }

    /// Plays one step with no budget: a checkpoint that does not match is a drift.
    fn step_all(&mut self) -> Result<bool, Drift> {
        let mut left = f32::INFINITY;
        self.arm();
        let r = self.step(&mut left, false);
        self.disarm();
        match r? {
            Step::Applied => Ok(true),
            Step::End => Ok(false),
            Step::Budget | Step::Battle => unreachable!("an unbudgeted step plays its entry"),
        }
    }

    /// Plays the file on in real time: up to `budget` game seconds (the screen's frame times
    /// times its speed), stopping at the budget's end, at a battle's start (when `watch_battles`
    /// and no seek is under way: the battle is handed out, see [`ReplayPlayer::take_battle`]), or
    /// at the file's end. A seek under way ([`ReplayPlayer::begin_seek_day`]) is played on the same
    /// way and ends when its place is reached. A drift stops it with `Err`.
    pub fn pump(&mut self, budget: f32, watch_battles: bool) -> Result<Pump, Drift> {
        let mut left = budget;
        loop {
            if let Some(seek) = self.seek {
                if self.seek_reached(seek) {
                    self.seek = None;
                    return Ok(Pump::Playing);
                }
            }
            if left <= 0.0 {
                return Ok(Pump::Playing);
            }
            self.arm();
            let watch = watch_battles && self.seek.is_none();
            let r = self.step(&mut left, watch);
            self.disarm();
            match r? {
                Step::Applied => {}
                Step::Budget => return Ok(Pump::Playing),
                Step::Battle => return Ok(Pump::Battle),
                Step::End => {
                    self.seek = None;
                    return Ok(Pump::Ended);
                }
            }
        }
    }

    /// Whether a seek has reached its day or its place.
    fn seek_reached(&self, seek: Seek) -> bool {
        match seek {
            Seek::Day(day) => self.player.as_ref().is_some_and(|p| p.game.clock.day_index() >= day),
            Seek::Place(place) => self.place() >= place,
        }
    }

    /// Starts a seek to `day` on the timeline: the game is restored from the checkpoint before it
    /// (nothing plays yet), and [`ReplayPlayer::pump`] plays on to the day.
    pub fn begin_seek_day(&mut self, day: u64) -> Result<(), Drift> {
        let (at, bytes) = self.checkpoint_before_day(day).ok_or_else(|| self.fail(Place { seg: 0, index: 0 }, "no checkpoint".into()))?;
        self.begin_seek(at, &bytes, Seek::Day(day))
    }

    /// Starts a seek to a place of the file (a mark's place): see [`ReplayPlayer::begin_seek_day`].
    pub fn begin_seek_place(&mut self, target: Place) -> Result<(), Drift> {
        let (at, bytes) = self.checkpoint_before(target).ok_or_else(|| self.fail(target, "no checkpoint before the place".into()))?;
        self.begin_seek(at, &bytes, Seek::Place(target))
    }

    fn begin_seek(&mut self, at: Place, bytes: &[u8], seek: Seek) -> Result<(), Drift> {
        let r = self.start_at(at, bytes);
        self.disarm();
        r?;
        // A seek its checkpoint already reaches is no seek: the next pump plays from there, as any play.
        self.seek = (!self.seek_reached(seek)).then_some(seek);
        Ok(())
    }

    /// Whether a seek is under way (the screen shows «Перемотка…»).
    pub fn seeking(&self) -> bool {
        self.seek.is_some()
    }

    /// The game as the playback stands (none before the first seek or pump).
    pub fn game_mut(&mut self) -> Option<&mut Game> {
        self.player.as_mut().map(|p| &mut p.game)
    }

    /// Runs `f` on the game with the file's records installed for the call (a battle's view plays
    /// its own enemy turns, and its «Максимум» moves come from the records). None before a start.
    pub fn in_playback<R>(&mut self, f: impl FnOnce(&mut Game) -> R) -> Option<R> {
        self.arm();
        let r = self.player.as_mut().map(|p| f(&mut p.game));
        self.disarm();
        r
    }

    /// The events the playback raised since the last call (windows, messages, the day's report).
    pub fn take_events(&mut self) -> Vec<Event> {
        self.player.as_mut().map(Player::take_events).unwrap_or_default()
    }

    /// The battle a pump handed out (`Pump::Battle`), once. The view plays it: the battle is
    /// begun by the view, and its actions come from [`ReplayPlayer::next_battle_act`].
    pub fn take_battle(&mut self) -> Option<Battle> {
        self.pending_battle.take()
    }

    /// The recorded actions of the battle under way, from the place to its stop (`battle_stop`): the
    /// view applies them on the player's turns. Inside the span the «Максимум» moves and the patch
    /// globals (found by their key) and the checks (a look, not an action) are not in the list;
    /// every other record of the span (the screen's own calls, the music draws) is kept and played
    /// when the battle is given back. The place is left at the stop, which `return_battle` consumes.
    pub fn take_battle_actions(&mut self) -> Vec<BattleAct> {
        self.battle_extras.clear();
        let stop = self.battle_stop();
        let mut out = Vec::new();
        if let Some(seg) = self.segments.get(self.seg) {
            for e in &seg.entries[self.idx.min(seg.entries.len())..stop] {
                match &e.input {
                    Input::Player(PlayerAction::Battle(act)) => out.push(act.clone()),
                    Input::Engine(EngineInput::Max { .. } | EngineInput::Patch(_) | EngineInput::Check { .. }) => {}
                    _ => self.battle_extras.push(e.clone()),
                }
            }
        }
        self.idx = stop;
        out
    }

    /// The index of the battle under way's stop at or after the place: its resolve or its retreat,
    /// or the next battle's start, or the segment's end when the record does not end the battle.
    fn battle_stop(&self) -> usize {
        let Some(seg) = self.segments.get(self.seg) else { return 0 };
        (self.idx..seg.entries.len())
            .find(|&i| matches!(seg.entries[i].input, Input::Player(PlayerAction::StartBattle | PlayerAction::ResolveBattle | PlayerAction::RetreatBattle)))
            .unwrap_or(seg.entries.len())
    }

    /// Whether the battle under way has no more actions: its resolve (or retreat) is the next entry.
    pub fn battle_resolves_next(&self) -> bool {
        let Some(seg) = self.segments.get(self.seg) else { return false };
        let stop = self.battle_stop();
        stop < seg.entries.len()
            && matches!(seg.entries[stop].input, Input::Player(PlayerAction::ResolveBattle | PlayerAction::RetreatBattle))
            && !(self.idx..stop).any(|i| matches!(seg.entries[i].input, Input::Player(PlayerAction::Battle(_))))
    }

    /// Gives a battle back: `b` is the view's battle, to the end of its actions or stopped
    /// (skipped) at any point. At the battle's stop it is ended here: resolved, or dropped by the
    /// retreat the record made. Otherwise the rest of the battle is played from its state at once,
    /// as the stream plays it. The records the span held besides its actions are played first. A
    /// battle that ended before its recorded actions did is a drift.
    pub fn return_battle(&mut self, b: Battle, rest: &[BattleAct]) -> Result<(), Drift> {
        let here = self.place();
        let retreat = match self.segments.get(self.seg).and_then(|s| s.entries.get(self.idx)).map(|e| &e.input) {
            Some(Input::Player(PlayerAction::ResolveBattle)) => false,
            Some(Input::Player(PlayerAction::RetreatBattle)) => true,
            _ => return self.heal_from(here, "the battle's resolve is not at its place".into()).map(|_| ()),
        };
        let extras = std::mem::take(&mut self.battle_extras);
        if !rest.is_empty() && b.outcome() != Outcome::Ongoing {
            return self.heal_from(here, "the battle ended before its recorded actions".into()).map(|_| ());
        }
        self.arm();
        let r = match self.player.as_mut() {
            Some(p) => extras.iter().try_for_each(|e| p.apply(e)).and_then(|()| {
                if retreat {
                    p.return_retreat(b, rest)
                } else {
                    p.return_battle(b, rest)
                }
            }),
            None => Err("no game to give the battle back to".into()),
        };
        self.disarm();
        if let Err(reason) = r {
            return self.heal_from(here, reason).map(|_| ());
        }
        self.idx += 1;
        self.last_good = self.place();
        Ok(())
    }

    /// The last day the marks show (the file's end on the timeline), or the first day when none.
    pub fn last_day(&self) -> u64 {
        self.marks.iter().map(|m| m.day).max().unwrap_or_else(|| self.first_day())
    }

    fn fail(&self, at: Place, reason: String) -> Drift {
        let day = self.player.as_ref().map_or(0, |p| p.game.clock.day_index());
        Drift { day, version: self.header.razdor.clone(), at, reason }
    }

    /// A checkpoint's game, restored from its packed snapshot (a map from the install).
    fn restore(&self, bytes: &[u8]) -> Result<Game, String> {
        // A restore is not a player's action, and it is not recorded either (the seeks and the marks restore
        // outside any playback call).
        let _read_only = hook::read_only();
        let install = self.install.as_deref().map(|dir| Install { dir, content: self.content.clone(), pack: None });
        Snapshot::from_bytes(bytes.to_vec()).restore(self.content.clone(), install.as_ref(), self.map.as_deref())
    }

    /// The timeline's marks: one pass over the checkpoints, restoring each. Battles come from the
    /// file's battle blocks, the rest from the states of the keyframes.
    fn build_marks(&self) -> Vec<Mark> {
        // The restores below overwrite the thread's patch globals: the caller's are put back.
        let globals = patch_globals();
        let mut marks = Vec::new();
        let mut owned: BTreeSet<u16> = BTreeSet::new();
        let mut hero_down = false;
        let mut victory = false;
        let mut first = true;
        for (s, seg) in self.segments.iter().enumerate() {
            let mut points: Vec<(Place, u64, &[u8])> = vec![(Place { seg: s, index: 0 }, seg.start_day, seg.snapshot.as_slice())];
            points.extend(seg.keyframes.iter().map(|k| (Place { seg: s, index: k.after }, k.day, k.snapshot.as_slice())));
            for (at, day, bytes) in points {
                marks.push(Mark { day, kind: MarkKind::Day, at });
                let Ok(g) = self.restore(bytes) else { continue };
                let now_owned: BTreeSet<u16> = g.world.locations.iter().filter(|l| l.owned()).map(|l| l.id).collect();
                if !first {
                    for loc in g.world.locations.iter().filter(|l| l.owned() && !owned.contains(&l.id)) {
                        marks.push(Mark { day, kind: MarkKind::Town { name: loc.name.clone() }, at });
                    }
                    // The hero's fall is the army's: no unit of his is left (the defeat, `Game::army_fallen`).
                    if !hero_down && g.army_fallen() {
                        hero_down = true;
                        marks.push(Mark { day, kind: MarkKind::HeroDown, at });
                    }
                    if !victory && g.won() {
                        victory = true;
                        marks.push(Mark { day, kind: MarkKind::Victory, at });
                    }
                }
                owned = now_owned;
                first = false;
            }
            // A battle's mark is its start's entry, the place a seek stops before the battle begins (the
            // battles of a segment are in the order of its start entries).
            let starts: Vec<usize> = seg.entries.iter().enumerate().filter(|(_, e)| matches!(e.input, Input::Player(PlayerAction::StartBattle))).map(|(i, _)| i).collect();
            for (k, (after, start)) in seg.battles.iter().enumerate() {
                let index = starts.get(k).copied().unwrap_or(*after);
                marks.push(Mark { day: start.day, kind: battle_mark(start, &self.content), at: Place { seg: s, index } });
            }
        }
        set_patch_globals(globals);
        marks.sort_by_key(|m| m.at);
        marks
    }
}

/// The battle mark of a battle's start: its attacker and the unit names of both sides.
fn battle_mark(start: &BattleStart, content: &Content) -> MarkKind {
    let name = |def| content.try_unit(def).map_or_else(|| "?".to_string(), |d| d.name.clone());
    MarkKind::Battle {
        attacker: start.attacker,
        player: start.player.iter().map(|(_, u)| name(u.def)).collect(),
        enemy: start.enemy.iter().map(|u| name(u.def)).collect(),
    }
}
