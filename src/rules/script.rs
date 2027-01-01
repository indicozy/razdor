//! The scenario's event engine in the running game: [`Game`] as the engine's [`EventWorld`],
//! and the moments the engine runs (mechanics.md §8.1).
//!
//! The engine runs at the start of a scenario, whenever game time passes (every slice of a
//! walk, a wait, a heal, a delay), when the hero steps into a building or onto an event
//! point, after a battle, when the player answers a question and when he pays for a rumour.
//! What it did comes back as [`Event::Script`] outcomes; the UI shows them (texts are read
//! from the scenario at runtime, never stored).
//!
//! Choices where the sources are silent are marked *(guess)* and listed in mechanics.md §8.1.

use super::content::{HeroClass, ItemId, UnitId, WageKind};
use super::formation::{Row, Slot};
use super::events::{find_unit, ArmyId, EventEngine, EventId, EventOutcome, EventWorld, Holder, Place, UnitRecord};
use super::units::{SpellSlot, SPELL_SLOTS};
use super::game::{arranged, troop_unit, unit_into_troop, Event, Foe, Game};
use super::town::ServiceError;
use super::units::Unit;
use super::ai::troop_max_hp;
use super::world::{place_troops, Army, EventInfo, LocationKind, Owner, Troop};
use crate::dt::data::Build;
use crate::dt::dtm::EventKind;

/// Radius revealed around an army an event shows: 6 half-cells (world.md §3, 0x4ab6c3).
const SHOW_ARMY_RADIUS: i32 = 3;

/// How the scenario ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptEnd {
    Victory(EventId),
    Defeat(EventId),
}

/// A line of a main hall's list (0x4beaac): the building's quests and rumours that pass
/// their check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HallEntry {
    /// A rumour on offer. Hearing it is free; any price is the rumour event's own (its gold
    /// condition and result).
    Rumour(EventId),
    /// A quest on offer: taking it opens its dialog.
    Quest(EventId),
}

impl Event {
    /// Something the player should read before time goes on: a message, a question or the end
    /// of the scenario.
    pub fn needs_reading(&self) -> bool {
        match self {
            Event::Script(EventOutcome::Fired { message, .. }) => *message,
            Event::Script(EventOutcome::Declined(_) | EventOutcome::LoopGuard | EventOutcome::ChainCut(_) | EventOutcome::ItemsLost { .. } | EventOutcome::MeetingArmy { .. }) => false,
            // A quest line never stops the walk on its own: the line is on the event's window,
            // and a silent event that closes a quest finishes at once with no window (0x4a7a40,
            // the line written on the window at 0x4a8e12). The window's `Fired { message: true }`
            // or `Question` is what stops it.
            Event::Script(EventOutcome::QuestAdded(_) | EventOutcome::QuestCompleted { .. }) => false,
            Event::Script(_) => true,
            // An event's spell stops the walk on its cell (0x4ab1ec clears the route).
            Event::EventSpell { .. } => true,
            _ => false,
        }
    }
}

impl Game {
    /// The scenario's event engine, if the game has one (not in the demo).
    pub fn script(&self) -> Option<&EventEngine> {
        self.script.as_deref()
    }

    /// The leader of the army of the last contact, for picture 202 (0x4a8ae8): the unit in the
    /// army's first slot, when the army is still in the world (or inactive) and the unit exists.
    pub fn last_met_leader(&self) -> Option<UnitId> {
        let army = self.script()?.last_met()?;
        let a = self.world.armies.iter().chain(&self.world.inactive).find(|a| a.id == army)?;
        let unit = a.leader()?;
        self.content.try_unit(unit).map(|_| unit)
    }

    /// Victory or defeat by a scenario event.
    pub fn script_end(&self) -> Option<ScriptEnd> {
        match self.script()?.ended()? {
            EventOutcome::Victory(id) => Some(ScriptEnd::Victory(*id)),
            EventOutcome::Defeat(id) => Some(ScriptEnd::Defeat(*id)),
            _ => None,
        }
    }

    /// Events that happened outside a tick or a wait (see [`Game::pending`]).
    pub fn drain_events(&mut self) -> Vec<Event> {
        // Taking them is a change of the state (the hash holds them), so a drain of events is a
        // recorded action; the screen's drains with nothing to take change nothing and are not.
        if self.pending.is_empty() {
            return Vec::new();
        }
        let _rec = crate::rules::recording::actions::scope(self, || crate::rules::recording::actions::PlayerAction::DrainEvents);
        std::mem::take(&mut self.pending)
    }

    /// Runs the event engine once. Returns its outcomes, then what its effects caused (noon
    /// reports during a delay, a battle).
    pub(crate) fn run_script(&mut self) -> Vec<Event> {
        // The army has fallen: the game is lost, and the original runs no map event after it
        // (events.md §11, 0x4c527d after a battle, 0x4906eb after other damage). A battle's end
        // settles the army before its scan, so this is the scan that would run after a defeat.
        if self.army_fallen() {
            return Vec::new();
        }
        let _engine = crate::rules::recording::hook::engine_scope();
        let Some(mut engine) = self.script.take() else { return Vec::new() };
        let out = engine.tick(self);
        self.script = Some(engine);
        // A check that fires nothing goes idle, which drops the wish for a check at the
        // building window's close (0x4ac3a6).
        if !out.iter().any(|o| matches!(o, EventOutcome::Fired { .. } | EventOutcome::Question(_))) {
            self.scan_on_close = false;
        }
        self.script_events(out)
    }

    /// A window over the map was closed (not by opening another one, 0x4b8d28(0)): after a
    /// heal, a raise or a trade in the building window the events are checked now
    /// (0x4b8f63), so one those changes allow opens as the window closes, not at the next
    /// step.
    pub fn window_closed(&mut self) -> Vec<Event> {
        let _rec = crate::rules::recording::actions::scope(self, || crate::rules::recording::actions::PlayerAction::MapWindowClosed);
        if !self.scan_on_close {
            return Vec::new();
        }
        self.run_script()
    }

    fn script_events(&mut self, out: Vec<EventOutcome>) -> Vec<Event> {
        self.chronicle_outcomes(&out);
        self.record_outcomes(&out);
        // An event that took effect ends with the army recomputed and the hero's pairs with
        // the AI's armies marked to be rescored (0x4ab1ec → 0x497240(0, 1)).
        if out.iter().any(|o| matches!(o, EventOutcome::Fired { .. })) {
            self.mark_dirty(super::ai::HERO);
            self.recount_hero();
        }
        let mut events: Vec<Event> = out.into_iter().map(Event::Script).collect();
        let effects = std::mem::take(&mut self.effect_events);
        // A battle an event started: against the army as it stands after all the effects.
        let mut battle = false;
        for e in effects {
            match e {
                Event::Encounter(_) => battle = true,
                e => events.push(e),
            }
        }
        if battle {
            if let Some(Foe::Army(i)) = self.foe {
                events.push(Event::Encounter(i));
            }
        }
        events
    }

    /// The player's answer to the question waiting in the engine; then the events run on.
    /// Returns what followed.
    pub fn answer_question(&mut self, yes: bool) -> Vec<Event> {
        let _rec = crate::rules::recording::actions::scope(self, || crate::rules::recording::actions::PlayerAction::Answer { yes });
        // A paused step (`tick_within`'s budget) finishes before the action reads the world,
        // as the screen does on a press: an action never sees a half-played step.
        self.finish_pause();
        if let Some(id) = self.pending_question() {
            self.chronicle_answer(id, yes);
        }
        let Some(mut engine) = self.script.take() else { return Vec::new() };
        let out = engine.answer(self, yes);
        self.script = Some(engine);
        self.script_events(out)
    }

    /// Razdor's cheat `event N` ([`EventEngine::force`]): fires event `id` now, its conditions
    /// ignored; then the events run on. Returns what followed.
    pub fn force_event(&mut self, id: EventId) -> Vec<Event> {
        let _rec = crate::rules::recording::actions::scope(self, || crate::rules::recording::actions::PlayerAction::ForceEvent { id });
        let Some(mut engine) = self.script.take() else { return Vec::new() };
        let out = engine.force(self, id);
        self.script = Some(engine);
        self.script_events(out)
    }

    /// A scenario event's window was closed (its OK): the event's finish (its battle, delay and
    /// level-ups are effects of the world, not outcomes), then the events after it, which the
    /// original scans only now (0x4c206c → 0x4ab1ec → the chain or a new scan), run.
    pub fn event_window_closed(&mut self) -> Vec<Event> {
        let _rec = crate::rules::recording::actions::scope(self, || crate::rules::recording::actions::PlayerAction::WindowClosed);
        // A paused step (`tick_within`'s budget) finishes before the action reads the world,
        // as the screen does on a press: an action never sees a half-played step.
        self.finish_pause();
        let Some(mut engine) = self.script.take() else { return Vec::new() };
        let out = engine.window_closed(self);
        self.script = Some(engine);
        self.script_events(out)
    }

    /// The interface shows no scenario event's window (`shown` false) though the engine waits
    /// for one to be closed, and no event waits to be drained or for its step to play
    /// ([`Game::tick_shown`]): the scan goes on as if it had been closed (a safety net for an
    /// outcome the screen did not turn into a window).
    pub fn release_unshown_window(&mut self, shown: bool) -> Vec<Event> {
        let _rec = crate::rules::recording::actions::scope(self, || crate::rules::recording::actions::PlayerAction::ReleaseUnshown { shown });
        if shown || !self.pending.is_empty() || !self.held.is_empty() || !self.script.as_ref().is_some_and(|s| s.holds_window()) {
            return Vec::new();
        }
        self.event_window_closed()
    }

    /// The question waiting for an answer, if any.
    pub fn pending_question(&self) -> Option<EventId> {
        self.script()?.pending_question()
    }

    /// The event whose message window is shown and waits for its OK, if any (a loaded game
    /// shows it again).
    pub fn event_window(&self) -> Option<EventId> {
        self.script()?.shown_window()
    }

    /// The main hall's list here (0x4beaac): the building's quests and rumours that pass
    /// their check, in its list order.
    pub fn hall_entries(&self) -> Vec<HallEntry> {
        let Some(engine) = self.script() else { return Vec::new() };
        let quest = |id: EventId| self.world.events.get(id as usize - 1).is_some_and(|e: &EventInfo| e.kind == Some(EventKind::Quest));
        engine.hall(self).into_iter().map(|id| if quest(id) { HallEntry::Quest(id) } else { HallEntry::Rumour(id) }).collect()
    }

    /// The ids of the main hall's list here.
    pub fn hall_here(&self) -> Vec<EventId> {
        self.script().map_or_else(Vec::new, |e| e.hall(self))
    }

    /// Takes entry `id` of this main hall (0x4bb798): its dialog opens at once, without a new
    /// check (its question first if it asks one), then the events run on. There is no flat
    /// price: a rumour that costs something says so in its own event (a gold condition and a
    /// negative gold result), as the original's rumours do.
    pub fn take_hall_entry(&mut self, id: EventId) -> Result<Vec<Event>, ServiceError> {
        let _rec = crate::rules::recording::actions::scope(self, || crate::rules::recording::actions::PlayerAction::TakeHall { id });
        if !self.hall_here().contains(&id) || self.pending_question().is_some() {
            return Err(ServiceError::NotHere);
        }
        let Some(mut engine) = self.script.take() else { return Ok(Vec::new()) };
        let out = engine.take(self, id);
        self.script = Some(engine);
        Ok(self.script_events(out))
    }

    /// An army that met the hero (`Met` or `Encounter` from [`Game::ai_contact`]): the
    /// meeting is recorded and the events run with it as the met army (0x4ade3c). An attack
    /// opens the battle only if none of them fired and the army is still there and hostile.
    /// Returns whether an event fired (only then does a greeting stop his walk).
    pub(crate) fn meet(&mut self, e: Event, events: &mut Vec<Event>) -> bool {
        self.meet_as(e, events, false)
    }

    /// The hero stepped onto army `e`'s cell (world.md §4.2 e, 0x4ad94c): the events run with
    /// it as the met army; the battle opens only if none of them fired (an army ill-disposed
    /// to him, attitude 0 included). If one fired, the army forgets him for now: its talk
    /// counter is −500 and it plans again.
    pub(crate) fn engage(&mut self, e: Event, events: &mut Vec<Event>) {
        self.meet_as(e, events, true);
    }

    fn meet_as(&mut self, e: Event, events: &mut Vec<Event>, on_step: bool) -> bool {
        let (Event::Met(i) | Event::Encounter(i)) = e else {
            events.push(e);
            return false;
        };
        let id = self.world.armies[i].id;
        // No scan once the army has fallen (events.md §11, as in `run_script`).
        // Razdor package triggers (S3-H); nothing without a story: the guard is R's then.
        if id == 0 || (self.script.is_none() && self.story.is_none()) || self.army_fallen() {
            events.push(e);
            return false;
        }
        self.met_armies.insert(id);
        let mut after = match self.script.take() {
            Some(mut engine) => {
                let out = engine.meet(self, id);
                self.script = Some(engine);
                self.script_events(out)
            }
            None => Vec::new(),
        };
        // Razdor package triggers (S3-H); nothing without a story. The package's meeting
        // triggers (`hero_meets_army`) run after the scenario's events; a trigger that fired
        // counts as an event that fired.
        let (story, story_fired) = self.story_meet(id);
        after.extend(story);
        let now = self.world.armies.iter().position(|a| a.id == id);
        // The scan counts as having fired only when it stops on an event's window (a message
        // or a question; 0x4abfbc returns 1 then): silent events fire, finish and the scan
        // goes on, and when it runs out it returns 0 (0x4a7b80 clears the silent-run flag
        // 0x674966 on each event that does not pass), so the battle opens all the same.
        // РК4's «- Колдуны мертвы» fires silently on every scan once the warlocks are beaten.
        let mut fired = after.iter().any(super::game::fires) || story_fired;
        // The noon (0x4abfbc): when no event opens a window in this scan, no spell is being read
        // and the noon is due, the noon report is the scan's event. It is paid here (`pay_noon`)
        // and the battle does not open; a meeting event that fires wins, and the noon waits for
        // the next scan. Traced under Wine 2026-11-26 (Проклятое озеро, army 17): the contact
        // at noon gives the report, not the battle. The original's contact scan 0x4abfbc is
        // reached from both contacts, the hero's step (0x4ad94c) and an army's arrival (0x4ade3c).
        let scan_starts_battle = after.iter().any(|e| matches!(e, Event::Encounter(_)));        if let Some(day) = self.due_noon() {
            if fired {
                if self.noon_due.is_none() {
                    self.noon_due = Some(day);
                }
            } else if self.reading.is_none() && !scan_starts_battle {
                self.pay_noon_report(day, events);
                fired = true;
            }
        }
        // A step's `Encounter` is already decided by `Game::hero_step` (hostile, clicked, or any
        // army with the option off), so it fights; an attack fights only a hostile army.
        let fights = |a: &Army| on_step || a.hostile();
        match e {
            // A battle the events started instead comes with `after`.
            Event::Encounter(_) if after.iter().any(|e| matches!(e, Event::Encounter(_))) => {}
            // An event fired: no battle (0x4ad94c, 0x4ade3c). Stepped onto, the army also
            // forgets him for now; an attacker does not.
            Event::Encounter(_) if fired => {
                self.foe = None;
                if let Some(j) = now.filter(|_| on_step) {
                    let a = &mut self.world.armies[j];
                    a.talk = super::game::TALKED;
                    a.path.clear();
                }
            }
            Event::Encounter(_) => match now.filter(|&j| fights(&self.world.armies[j])) {
                Some(j) => {
                    self.foe = Some(Foe::Army(j));
                    events.push(Event::Encounter(j));
                }
                None => self.foe = None,
            },
            _ => events.extend(now.map(Event::Met)),
        }
        events.extend(after);
        fired
    }

    /// Removes active army `i` from the map, keeping the pending foe pointing at the right army.
    fn take_army(&mut self, i: usize) -> Army {
        match self.foe {
            Some(Foe::Army(j)) if j == i => self.foe = None,
            Some(Foe::Army(j)) if j > i => self.foe = Some(Foe::Army(j - 1)),
            _ => {}
        }
        self.world.armies.remove(i)
    }

    fn army_index(&self, id: ArmyId) -> Option<usize> {
        self.world.armies.iter().position(|a| a.id == id)
    }

    /// An army by id, on the map or waiting.
    fn army_mut(&mut self, id: ArmyId) -> Option<&mut Army> {
        let w = &mut self.world;
        w.armies.iter_mut().chain(w.inactive.iter_mut()).find(|a| a.id == id)
    }

    /// An army's record by id wherever it is, a beaten one waiting for its respawn too: the
    /// beta's functions 27 (0x48b5a56), 28 and 33 write it without asking whether it is there.
    fn army_record_mut(&mut self, id: ArmyId) -> Option<&mut Army> {
        let w = &mut self.world;
        w.armies.iter_mut().chain(w.inactive.iter_mut()).chain(w.respawns.iter_mut().map(|r| &mut r.army)).find(|a| a.id == id)
    }

    /// Every army record: on the map, waiting, and beaten waiting for a respawn.
    fn army_records(&self) -> impl Iterator<Item = &Army> {
        let w = &self.world;
        w.armies.iter().chain(w.inactive.iter()).chain(w.respawns.iter().map(|r| &r.army))
    }

    /// Brings a waiting army onto the map. Returns its index. A ship comes onto the water
    /// (`rules::ships`); a land army with no land near its post stays out.
    /// Razdor package feature, not DT: a DT battle with the army, opened as a meeting
    /// (`Event::Encounter`). A package's `start_battle` with `lua:` rules is refused at compile time.
    pub(crate) fn start_story_battle(&mut self, army: ArmyId) {
        if let Some(i) = self.activate(army) {
            self.path.clear();
            self.foe = Some(Foe::Army(i));
            self.effect_events.push(Event::Encounter(i));
        }
    }

    fn activate(&mut self, id: ArmyId) -> Option<usize> {
        if let Some(i) = self.army_index(id) {
            return Some(i);
        }
        // A waiting army, or a beaten one waiting for its respawn: 0x4969b8 brings back any
        // army off the map, clearing its destroyed and "beaten by" marks.
        let (mut a, respawning) = match self.world.inactive.iter().position(|a| a.id == id) {
            Some(k) => (self.world.inactive[k].clone(), None),
            None => {
                let k = self.world.respawns.iter().position(|r| r.army.id == id)?;
                (self.world.respawns[k].army.clone(), Some(k))
            }
        };
        // The ship-summoning marker (leader 0xFE): 0x4969b8 calls only Ship_Place (0x496ec4), which
        // moves the single ship to the army's own cell with no terrain test and leaves the
        // army off the map, so it can be summoned again. The old cell keeps its ship code in the
        // original; Razdor keeps one ship record, so a second summon just moves it. A hero who
        // is aboard keeps sailing (the exe moves the parked-ship record only; unknown here).
        // Razdor's narrowest guard for the guide's "several ships" (pp. 205-206, OPEN_QUESTIONS G9).
        if respawning.is_none() && a.ship_marker {
            if !self.aboard() {
                self.ship = Some(super::ships::Ship { tile: a.post, aboard: false });
            }
            return None;
        }
        let tile = self.world.placement(&a)?;
        match respawning {
            Some(k) => {
                self.world.respawns.remove(k);
                self.beaten_armies.remove(&id);
                self.ai_beaten.remove(&id);
            }
            None => {
                let k = self.world.inactive.iter().position(|a| a.id == id)?;
                self.world.inactive.remove(k);
            }
        }
        a.pos = self.world.map.center(tile);
        a.path.clear();
        a.chasing = false;
        // 0x4969b8 enters the cell, then puts the army through a battle side and back, so it
        // stands as the auto-arrange puts it with the building's defence.
        let here = self.world.location_covering(tile);
        let defence = here.map_or(0, |l| self.world.locations[l].garrison_defence);
        super::game::arrange_troops(&self.content, &mut a.troops, defence);
        if !super::ai::managed(&a) {
            self.world.armies.push(a);
            return Some(self.world.armies.len() - 1);
        }
        // The AI's record as 0x4969b8 sets it: every unit alive (the wounded keep their hit
        // points) and paid now, no path, standing in the building under it with its defence;
        // its home under it is its own again. It takes its place among the armies in their
        // order, its pairs are to be rescored and it draws four wander points.
        let now = self.clock.total_minutes() as u64;
        for t in a.troops.iter_mut() {
            if !t.alive() {
                t.hurt = 0;
            }
            t.died_at = None;
            t.kept_death = None;
            t.unpaid = false;
            t.last_paid = now;
        }
        a.mind.walked = 0;
        a.mind.no_path = true;
        a.mind.free_step = true;
        a.mind.standing = here;
        if let Some(l) = here {
            a.mind.defence = self.world.locations[l].garrison_defence;
            if a.home == Some(l) {
                let loc = &mut self.world.locations[l];
                loc.owner = super::world::Owner::Army(a.id);
                loc.take_sides(a.faction, a.ai.relations);
            }
        }
        let uid = a.uid;
        self.insert_army(a);
        self.mark_dirty(uid);
        let i = self.army_index(id)?;
        self.ai_wander(i);
        Some(i)
    }

    /// A text of the scenario with its escape filled in: every `#HERONAME` becomes the hero's
    /// name ([`Game::hero_name`]), case-sensitive (0x4aa3de). There is no other escape.
    pub fn fill_text(&self, s: &str) -> String {
        s.replace("#HERONAME", &self.hero_name()).replace('\r', "")
    }

    /// The name the original shows for member `i` of the hero's army (0x49747c, and the
    /// card's header 0x492f24): the hero is his class and his name, «(нет имени)» when he
    /// has none (`[NewHero] PrivateHeroName`, what the new-hero window starts with); a named
    /// character his own name; any other unit its class.
    pub fn squad_label(&self, i: usize) -> String {
        let Some(u) = self.squad.get(i) else { return String::new() };
        if i == 0 && u.named == 0 {
            let name = self.hero_name.as_deref().map(str::trim).filter(|n| !n.is_empty()).map_or_else(|| crate::i18n::tr("(no name)").to_string(), str::to_string);
            return format!("{} {name}", u.name(&self.content));
        }
        self.unit_label(u)
    }

    /// The name shown for unit `u`: a named character's own name, else its class.
    pub fn unit_label(&self, u: &Unit) -> String {
        let named = (u.named as usize).checked_sub(1).and_then(|k| self.world.named_characters.get(k));
        match named {
            Some(n) if !n.is_empty() => n.clone(),
            _ => u.name(&self.content).to_string(),
        }
    }

    /// Reveals the cells within `radius` of `at` (lanterns, a shown army) in the fog of war,
    /// and records it in [`Game::pending_reveals`], and the cells it uncovered in
    /// [`Game::shown`] for the map to show.
    pub fn reveal_area(&mut self, at: (i32, i32), radius: i32) {
        let r = radius.max(1);
        self.pending_reveals.push((at.0, at.1, r));
        // Every cell the reveal can reach: the fog's own shape lies within r + 1.
        let reach = r + 1;
        let square = |fog: &crate::rules::fog::Fog| -> Vec<(i32, i32)> {
            let (x0, x1) = ((at.0 - reach).max(0), (at.0 + reach).min(fog.w - 1));
            let (y0, y1) = ((at.1 - reach).max(0), (at.1 + reach).min(fog.h - 1));
            (y0..=y1).flat_map(|y| (x0..=x1).map(move |x| (x, y))).collect()
        };
        let dark: Vec<(i32, i32)> = if self.fog.enabled { square(&self.fog).into_iter().filter(|&t| !self.fog.explored(t)).collect() } else { Vec::new() };
        self.reveal(at.0, at.1, r);
        let cells: Vec<(i32, i32)> = dark.into_iter().filter(|&t| self.fog.explored(t)).collect();
        self.shown.push(super::game::Shown { at, cells, radius: r, event: None });
    }

    /// The battle music the beta's function 25 set for the battle now starting (0x48b2d78), as
    /// (file, volume percent), file −1 the game's own battle theme: the entry of the foe's own
    /// key (1000 + the army's id, − the building's id), else the key 5, else the key 4. The key
    /// 5 is used up when it is the one picked (0x48b51be), and only then; the next best entry
    /// follows it, for when its file is missing (0x48b50af). Empty: the game's own music.
    pub(super) fn pick_battle_music(&mut self) -> Vec<(i16, i16)> {
        let own = match self.foe {
            // The key is a word: an army id past 31767 overflows it, and counts as no entry.
            Some(Foe::Army(i)) => self.world.armies.get(i).and_then(|a| i16::try_from(1000 + a.id as u32).ok()),
            Some(Foe::Garrison(l)) => self.world.locations.get(l).and_then(|b| i16::try_from(b.id).ok()).map(|id| -id),
            None => None,
        };
        let entry = |g: &Game, key: i16| g.battle_music.iter().find(|(k, _, _)| *k == key).map(|&(_, file, volume)| (file, volume));
        if let Some(track) = own.and_then(|key| entry(self, key)) {
            return vec![track];
        }
        let next = entry(self, 5);
        self.battle_music.retain(|(k, _, _)| *k != 5);
        next.into_iter().chain(entry(self, 4)).collect()
    }

    /// The beta's function 32 (0x48b5d84): the building |x| changes its goods, spells, prices
    /// and hiring by g and m; the event's give-item and learn-spell lists go with it, the ids
    /// the install does not have dropped. No such building or a ruin: nothing; g below 0,
    /// 11..=1000 or above 1999: nothing. The event gives nothing to the hero or an army.
    ///
    /// g 0..=7 edits the market (the [`MARKET_PLACES`] places of the [`Shop`], each good with
    /// its "placed by an event" mark):
    /// - 0 adds: each good to its first free place, over the last unmarked good when none is
    ///   free, dropped when there is none; each spell when it is not already taught and fewer
    ///   than six stand there;
    /// - 1 removes the listed goods (marked or not, every copy) and spells;
    /// - 2 clears all goods when the event has any and all spells when it has any, then adds
    ///   as 0;
    /// - 3 clears the goods unless m == 2 and the spells unless m == 1;
    /// - 4 sets the random places to m clamped to 0..=12; m <= 0 also removes every unmarked
    ///   good;
    /// - 5 and 6 set the lowest and the highest price to max(m, 0);
    /// - 7 restocks at once.
    ///
    /// After 0..=7 the highest price of a shop with random places becomes the install's own
    /// default ([`Content::dearest_item`], what [`Shop::from_map`] takes when it is 0) when it
    /// is 0; a shop with random places restocks at once on 4 and 7 and when the building had
    /// no market yet; the shop stands exactly while a good or a random place stands (created
    /// or removed).
    ///
    /// g 8 and 9 save the building's trade rules on the Game: m == 0 removes every rule of
    /// that kind for the building, else the rule (building, g, m) joins the list and several
    /// add up; only m 1..=10 (the item kinds of tags.rs, in their order) has effect at a
    /// restock, where a rule 8 replaces the «only» tag's kinds and numbers and the rule 9
    /// kinds join the forbidden ones.
    ///
    /// g 10 clears the hiring; 1001..=1999 edits one of the six slots (unit kind, count now,
    /// refill to): the kind is g − 1000, no such unit: nothing; m == 0 removes the kind, else
    /// the count is min(|m|, 99) and the refill min(m, 99) when m > 0 and 0 when m < 0 — an
    /// existing slot of the kind is rewritten, else the first free one, none free: nothing. A
    /// unit of no ordinary Nature sets the building's "all types of troops". Empty slots
    /// close up, the order stays.
    pub(crate) fn edit_building(&mut self, x: i16, g: i16, m: i16, items: &[u16], spells: &[u16]) {
        if x == 0 {
            return;
        }
        let id = x.unsigned_abs();
        let Some(l) = self.world.locations.iter().position(|b| b.id == id) else { return };
        if self.world.locations[l].kind == super::world::LocationKind::Ruins {
            return;
        }
        if g < 0 || (11..=1000).contains(&g) || g > 1999 {
            return;
        }
        let c = self.content.clone();
        // The ids the install does not have are dropped.
        let items: Vec<ItemId> = items.iter().map(|&i| ItemId(i as u32)).filter(|&i| c.try_item(i).is_some()).collect();
        let spells: Vec<u16> = spells.iter().copied().filter(|&s| c.spell(u32::from(s)).is_some()).collect();
        match g {
            0..=7 => self.edit_market(l, g, m, &items, &spells),
            8 | 9 => {
                if m == 0 {
                    self.building_rules.retain(|&(b, gg, _)| b != id || gg != g);
                } else if !self.building_rules.contains(&(id, g, m)) {
                    self.building_rules.push((id, g, m));
                }
            }
            10 => {
                self.world.locations[l].recruits.clear();
                self.world.locations[l].recruits_edited = true;
            }
            1001..=1999 => self.edit_hiring(l, g, m, &c),
            _ => {}
        }
    }

    /// The market edit of the beta's function 32 (0x48b5d84), g 0..=7 (see
    /// [`Game::edit_building`]).
    fn edit_market(&mut self, l: usize, g: i16, m: i16, items: &[ItemId], spells: &[u16]) {
        use super::world::{Good, MARKET_PLACES, Shop};
        let had_shop = self.world.locations[l].shop.is_some();
        let mut shop = self.world.locations[l].shop.take().unwrap_or_else(|| Shop { places: vec![None; MARKET_PLACES], random: 0, price: (0, 0), timer: 1 });
        match g {
            0 | 2 => {
                // 2 clears first: all goods when the event has any, all spells when it has any.
                if g == 2 {
                    if !items.is_empty() {
                        shop.places.iter_mut().for_each(|p| *p = None);
                    }
                    if !spells.is_empty() {
                        self.world.locations[l].spells.clear();
                    }
                }
                // Each good to its first free place, over the last unmarked good when none
                // is free, dropped when there is none.
                for &item in items {
                    let place = shop.places.iter().position(|p| p.is_none()).or_else(|| shop.places.iter().rposition(|p| p.is_some_and(|g| !g.fixed)));
                    if let Some(k) = place {
                        shop.places[k] = Some(Good { item, fixed: true });
                    }
                }
                // Each spell when it is not already taught and fewer than six stand there.
                for &s in spells {
                    let list = &mut self.world.locations[l].spells;
                    if !list.contains(&s) && list.len() < 6 {
                        list.push(s);
                    }
                }
            }
            1 => {
                // The listed goods go, marked or not, every copy; the listed spells too.
                for &item in items {
                    shop.places.iter_mut().filter(|p| p.is_some_and(|g| g.item == item)).for_each(|p| *p = None);
                }
                self.world.locations[l].spells.retain(|s| !spells.contains(s));
            }
            3 => {
                if m != 2 {
                    shop.places.iter_mut().for_each(|p| *p = None);
                }
                if m != 1 {
                    self.world.locations[l].spells.clear();
                }
            }
            4 => {
                shop.random = m.clamp(0, MARKET_PLACES as i16) as usize;
                if m <= 0 {
                    shop.places.iter_mut().filter(|p| p.is_some_and(|g| !g.fixed)).for_each(|p| *p = None);
                }
            }
            5 => shop.price.0 = m.max(0) as i32,
            6 => shop.price.1 = m.max(0) as i32,
            7 => {}
            _ => {}
        }
        // A shop with random places takes the install's own default for a highest price of 0.
        if shop.random > 0 && shop.price.1 == 0 {
            shop.price.1 = self.content.dearest_item();
        }
        // The restock at once: on 4 and 7 and when the building had no market yet.
        let restock = shop.random > 0 && (g == 4 || g == 7 || !had_shop);
        if restock {
            shop.timer = 1;
        }
        self.world.locations[l].shop = Some(shop);
        if restock {
            self.restock_market(l);
        }
        // The market stands exactly while a good or a random place stands.
        let open = self.world.locations[l].shop.as_ref().is_some_and(|s| s.places.iter().any(|p| p.is_some()) || s.random > 0);
        if !open {
            self.world.locations[l].shop = None;
        }
    }

    /// One hiring slot edit of the beta's function 32 (0x48b5d84), g 1001..=1999 (see
    /// [`Game::edit_building`]).
    fn edit_hiring(&mut self, l: usize, g: i16, m: i16, c: &super::content::Content) {
        use super::world::Recruit;
        let kind = UnitId((g - 1000) as u32);
        if c.try_unit(kind).is_none() {
            return;
        }
        let loc = &mut self.world.locations[l];
        if m == 0 {
            loc.recruits.retain(|r| r.unit != kind);
        } else {
            let now = m.unsigned_abs().min(99) as i32;
            let refill = if m > 0 { now } else { 0 };
            match loc.recruits.iter_mut().find(|r| r.unit == kind) {
                Some(r) => {
                    r.stock = Some(now);
                    r.max = refill;
                }
                None => {
                    if loc.recruits.len() < 6 {
                        loc.recruits.push(Recruit { unit: kind, stock: Some(now), max: refill, progress: 0, slot: 0 });
                    }
                }
            }
            // A unit of no ordinary Nature: the building takes "all types of troops".
            use crate::dt::data::Nature;
            if !c.try_unit(kind).is_some_and(|d| matches!(d.nature, Nature::Normal | Nature::People)) {
                loc.recruit_all_types = true;
            }
        }
        // Empty slots close up, the order stays.
        loc.recruits_edited = true;
        for (k, r) in loc.recruits.iter_mut().enumerate() {
            r.slot = k as u8;
        }
    }

    /// The armies' cached attitudes recomputed from the player's row: the load derives them
    /// and the opcodes that change the row keep them (Razdor-only cache; the exe has none).
    fn refresh_army_attitudes(&mut self) {
        let relations = self.world.relations;
        let armies = self.world.armies.iter_mut().chain(self.world.inactive.iter_mut()).chain(self.world.respawns.iter_mut().map(|r| &mut r.army));
        for a in armies {
            a.attitude = army_attitude(&relations, a);
        }
    }
}

impl EventWorld for Game {
    fn build(&self) -> Build {
        self.content.options.build
    }

    fn now(&self) -> u64 {
        self.clock.total_minutes() as u64
    }

    fn hero_archetype(&self) -> u8 {
        self.archetype
    }

    /// The original compares its 0-based level: a level condition of 2 means our level 3.
    fn hero_level(&self) -> i64 {
        self.hero().level as i64 - 1
    }

    fn gold(&self) -> i64 {
        self.gold as i64
    }

    fn mana(&self) -> i64 {
        self.mana as i64
    }

    fn hero_hp(&self) -> i64 {
        self.hero().hp as i64
    }

    /// Every unit record of the army, the hero and the dead included.
    fn squad_count(&self) -> i64 {
        self.squad.len() as i64
    }

    /// The army strength (army +0x1648, 0x4a182b): the tactical cost of every unit record,
    /// with its items and the defence of the building the army stands in (experience.md §1).
    /// The original adds a unit's value before it tests its HP, so the dead count too.
    fn army_strength(&self) -> i64 {
        let bd = self.hero_building_defence();
        self.squad.iter().map(|u| u.tactical(&self.content, bd) as i64).sum()
    }

    /// Whether it is the player's, and its faction (a captured building takes faction 1).
    fn building_state(&self, building: u16) -> Option<(bool, u8)> {
        let l = self.world.locations.iter().find(|l| l.id == building)?;
        Some((l.owner == super::world::Owner::Player, l.faction))
    }

    fn player_units(&self) -> Vec<UnitRecord> {
        self.squad
            .iter()
            .map(|u| UnitRecord { unit: u.def.0, named: u.named, hp: u.hp, from_event: u.wage_kind == WageKind::Event })
            .collect()
    }

    /// Every army of the faction, on the map, waiting or beaten (the original walks all its
    /// army records). A named character leads his army: he is its first unit.
    fn faction_units(&self, faction: u8) -> Vec<Vec<UnitRecord>> {
        self.army_records().filter(|a| a.faction == faction).map(army_units).collect()
    }

    fn player_items(&self) -> (Vec<u16>, Vec<u16>) {
        let id = |i: &ItemId| u16::try_from(i.0).ok();
        let worn = self.squad.iter().flat_map(|u| u.items.iter().flatten()).filter_map(id).collect();
        (self.pack.iter().filter_map(|i| id(&i)).collect(), worn)
    }

    fn faction_worn_items(&self, faction: u8) -> Vec<u16> {
        let armies = self.army_records().filter(|a| a.faction == faction);
        armies.flat_map(|a| a.troops.iter().flat_map(|t| t.worn.iter().flatten())).filter_map(|i| u16::try_from(i.0).ok()).collect()
    }

    fn player_defeated(&self, army: ArmyId) -> bool {
        self.beaten_armies.contains(&army)
    }

    /// Beaten by the player or by an AI army (`rules::ai` records AI battles).
    fn army_beaten(&self, army: ArmyId) -> bool {
        self.army_beaten_by_anyone(army)
    }

    fn army_active(&self, army: ArmyId) -> bool {
        self.army_index(army).is_some()
    }

    /// Waiting off the map; a beaten army waiting for its respawn is destroyed, so it is
    /// neither active nor inactive.
    fn army_inactive(&self, army: ArmyId) -> bool {
        self.world.inactive.iter().any(|a| a.id == army)
    }

    /// Its current building is its home (0x4a7b80: army +0x3788 = +0x16b3); an army with
    /// no home passes. An army Razdor no longer keeps passes too *(guess)*.
    fn army_at_home(&self, army: ArmyId) -> bool {
        self.army_records().find(|a| a.id == army).is_none_or(|a| a.home.is_none() || a.mind.standing == a.home)
    }

    /// Every record the game keeps: on the map, waiting, or beaten waiting for its respawn.
    fn has_army(&self, army: ArmyId) -> bool {
        self.army_records().any(|a| a.id == army)
    }

    fn place(&self) -> Option<Place> {
        if let Some(l) = self.location {
            let id = self.world.locations[l].id;
            if id != 0 {
                return Some(Place::Building(id));
            }
        }
        if let Some(b) = self.bridge_stood_on {
            return Some(Place::Building(self.world.locations[b].id));
        }
        self.point()
    }

    /// The event point under him (the one the scan reads, 0x4abfbc), none while the scan reads
    /// no point (`point_zeroed`). A cell holds one point id: the last point on it in file order
    /// wins, as Map_Load (0x4b2504) writes index+1 into the cell for each point in turn with no
    /// guard, so the earlier points on that cell are never read (as in the original).
    fn point(&self) -> Option<Place> {
        if self.point_zeroed {
            return None;
        }
        let t = self.tile();
        self.world.points.iter().rev().find(|p| p.tile == t).map(|p| Place::Point(p.id))
    }

    /// Event XP goes to the hero alone, as it is: no modifier, no cap; a negative amount
    /// does nothing (experience.md §5).
    fn add_experience(&mut self, xp: i64) {
        self.unit_gains(0, xp);
    }

    /// The event's gold is added, the total held at 0 and above (0x4ab1be): a rumour that
    /// costs more than the player has leaves him at 0. Mana alike.
    fn add_gold(&mut self, gold: i64) {
        self.gold = (self.gold as i64 + gold).clamp(0, i32::MAX as i64) as i32;
    }

    fn add_mana(&mut self, mana: i64) {
        self.mana = (self.mana as i64 + mana).clamp(0, i32::MAX as i64) as i32;
    }

    /// A unit joins (0x4a8fe5) at level 1, unhurt, as an event's unit (no wage), paid as of
    /// now. A full army first dismisses its weakest unit after the hero: the lowest level
    /// value ([`experience::level_value`]), the first of a tie, its worn items to the pack.
    /// Taken from `from_army`, the army's unit (the same search as a removal) brings its whole
    /// record and leaves that army; an army left empty goes off the map.
    fn add_unit(&mut self, unit: u16, named: u16, from_army: Option<ArmyId>) {
        let id = UnitId(unit as u32);
        if self.content.try_unit(id).is_none() {
            return;
        }
        let c = self.content.clone();
        if self.squad.len() >= self.max_squad() {
            let value = |u: &Unit| super::experience::level_value(&c, u.def, &u.base_stats(&c));
            let mut weakest = 1;
            for k in 2..self.squad.len() {
                if value(&self.squad[k]) < value(&self.squad[weakest]) {
                    weakest = k;
                }
            }
            if weakest < self.squad.len() {
                let u = self.squad.remove(weakest);
                for item in u.items.iter().flatten() {
                    self.pack.add(*item);
                }
            }
        }
        let taken: Vec<_> = self.squad.iter().map(|u| u.slot).collect();
        let Some(slot) = self.content.formation.new_unit_slot(&taken) else { return };
        let now = self.clock.total_minutes() as u64;
        let mut u = troop_unit(&c, &Troop::new(id, 1, slot));
        u.named = named;
        u.from_event = true;
        // Kind 3: an event's unit draws no wage.
        u.wage_kind = WageKind::Event;
        u.last_paid = now;
        u.heal_full(&c);
        let mut emptied = None;
        if let Some(a) = from_army.and_then(|a| self.army_mut(a)) {
            let found = find_unit(&army_units(a), unit, named, 0);
            if let Some(k) = found {
                let t = a.troops.remove(k);
                // The whole record: level, XP, wounds, items, name, personal items and kind.
                u = troop_unit(&c, &t);
                u.slot = slot;
                u.wage_kind = t.kind;
                u.from_event = t.kind == WageKind::Event;
                if a.troops.is_empty() {
                    emptied = Some(a.id);
                }
            }
        }
        // Razdor's «Расстановка новых юнитов» (experimental, off by default): the joiner takes
        // a cell by its strength and role and no unit moves. Razdor's deviation from the
        // original, which puts every joiner on the first free cell (0x495ce0; auto-arrange
        // 483b3c). Off, the cell above stands.
        if self.experimental.arrange_new_units {
            if let Some(s) = self.arranged_join_slot(&u, &taken) {
                u.slot = s;
            }
        }
        self.squad.push(u);
        // «Автоматическая прокачка» (Razdor's): a unit that joins with an open promotion (taken
        // from an army at a level above 1) takes it at once.
        let joined = self.squad.len() - 1;
        self.auto_promote_unit(joined);
        if let Some(a) = emptied {
            self.deactivate_army(a);
        }
    }

    /// Whether the squad is the hero alone (squad[0]), no corpse beside him; read before a
    /// joining event adds units. A corpse keeps its cell, and the auto-arrange below seats only
    /// the living, so a squad with corpses takes the per-unit placement instead.
    fn hero_alone(&self) -> bool {
        self.squad.len() == 1
    }

    /// Razdor's `arrange_new_units` after a lone hero's event joins: auto-arrange the whole
    /// living squad (as at load, 483b3c), then each weak unit but the hero goes to a free
    /// reserve cell. Off, or no joiner (the squad is still the hero alone): nothing moves.
    fn arrange_joined(&mut self, alone: bool) {
        if !alone || self.squad.len() < 2 || !self.experimental.arrange_new_units {
            return;
        }
        let player: Vec<(usize, &Unit)> = self.squad.iter().enumerate().filter(|(_, u)| u.alive()).collect();
        for (i, s) in arranged(&self.content, &player, 0) {
            self.squad[i].slot = s;
        }
        let strengths: Vec<i64> = self.squad.iter().filter(|u| u.alive()).map(|u| self.strength_of(u)).collect();
        for k in 1..self.squad.len() {
            if !self.squad[k].alive() || !is_weak(self.strength_of(&self.squad[k]), &strengths) {
                continue;
            }
            let taken: Vec<Slot> = self.squad.iter().enumerate().filter(|(j, _)| *j != k).map(|(_, u)| u.slot).collect();
            if let Some(slot) = self.content.formation.free_in_row(&taken, Row::Reserve) {
                self.squad[k].slot = slot;
            }
        }
    }

    /// The unit leaves the army. The original's removal (0x496310) deletes the unit's record
    /// (the records below it shift up over it, 0x1db bytes each, worn items at +0xcd), and the
    /// units-removed loop of 0x4a8e66 and 0x4a8fe5 (slots 105–108) writes nothing to the pack
    /// when no army is given (byte 136 = 0). So a unit sent to an army that exists goes with
    /// the whole record, worn items included. A unit that just leaves (`to_army` None, or an
    /// army that does not exist) takes its worn items, personal ones too, with the record: they
    /// are gone, and the unit cannot come back wearing them (no record is kept). This was a
    /// Razdor deviation (1492, the owner's 2026-11-03 choice), cancelled by the owner (1531).
    /// Sent to an army, the record is appended, over the last one of a full army; when the
    /// slot names a character (`lead`), it becomes the army's leader instead, the others
    /// moving down (the last of a full army is lost). The original decides by the slot's
    /// name, not the unit's: an unnamed unit picked by type 255 under a named slot also leads.
    fn remove_unit(&mut self, index: usize, lead: bool, to_army: Option<ArmyId>) {
        if index == 0 || index >= self.squad.len() {
            return;
        }
        let u = self.squad.remove(index);
        // A `to_army` that is not there counts as no army: the unit and its items are dropped.
        let to_army = to_army.filter(|&a| self.army_mut(a).is_some());
        let c = self.content.clone();
        let now = self.clock.total_minutes() as u64;
        if let Some(a) = to_army.and_then(|a| self.army_mut(a)) {
            let cap = c.formation.capacity();
            // The whole record: level, XP, worn items, pay, kind, name and personal items.
            let mut t = super::game::troop_of_unit(&c, &u, now);
            let full = a.troops.len() >= cap;
            if !lead {
                match a.troops.last_mut() {
                    Some(last) if full => {
                        t.slot = last.slot;
                        *last = t;
                    }
                    _ => {
                        let taken: Vec<_> = a.troops.iter().map(|t| t.slot).collect();
                        let Some(slot) = c.formation.new_unit_slot(&taken) else { return };
                        t.slot = slot;
                        a.troops.push(t);
                    }
                }
            } else {
                if full {
                    let lost = a.troops.pop().map(|t| t.slot);
                    t.slot = lost.unwrap_or(t.slot);
                } else {
                    let taken: Vec<_> = a.troops.iter().map(|t| t.slot).collect();
                    let Some(slot) = c.formation.new_unit_slot(&taken) else { return };
                    t.slot = slot;
                }
                a.troops.insert(0, t);
            }
        }
    }

    fn give_item(&mut self, artifact: u16) {
        let item = ItemId(artifact as u32);
        if self.content.try_item(item).is_some() && self.pack.add(item) {
            self.chronicle_artefact(item, false);
        }
    }

    /// From the pack, else from whoever wears it; false when nobody holds it.
    fn take_item(&mut self, artifact: u16) -> bool {
        let item = ItemId(artifact as u32);
        if self.pack.remove_first(item) {
            return true;
        }
        let c = self.content.clone();
        for u in &mut self.squad {
            if let Some(slot) = u.items.iter().position(|s| *s == Some(item)) {
                crate::rules::items::take_off(&c, u, slot);
                return true;
            }
        }
        false
    }

    /// Appends the spell to the book unless it is there (0x49c144). There is no limit, and
    /// Razdor's choice (the owner's, 2026-10-22) casts and pages the spells past the 15th
    /// too; the original's magic window never shows them.
    fn learn_spell(&mut self, spell: u16) {
        if spell != 0 && !self.spells.contains(&spell) {
            self.spells.push(spell);
            self.chronicle_spell(spell as u32);
        }
    }

    /// The spell takes effect on the player's army at once and for free, whatever its
    /// target ([`Game::apply_spell_to_army_ext`]); its number is held to the number of
    /// spells (0x4ab1ec). While the hero reads a spell it waits in the queue behind his
    /// (and turns his onto his own army: [`Game::end_reading`]).
    fn apply_spell(&mut self, spell: u16) {
        let id = (spell as u32).min(self.content.spells.len() as u32);
        if self.reading.is_some() {
            self.queued_casts.push(id);
        } else if let Some(def) = self.spell(id).cloned() {
            self.apply_spell_to_army_ext(&def, true);
            self.effect_events.push(Event::EventSpell { spell: id });
        }
    }

    fn activate_army(&mut self, army: ArmyId) {
        self.activate(army);
    }

    fn deactivate_army(&mut self, army: ArmyId) {
        // The ship-summoning marker (0x496900 → Ship_Remove 0x49704c): its ship goes.
        if self.world.inactive.iter().any(|a| a.id == army && a.ship_marker) {
            self.ship = None;
            self.ship_removed();
            return;
        }
        if let Some(i) = self.army_index(army) {
            let mut a = self.take_army(i);
            a.path.clear();
            a.chasing = false;
            self.world.inactive.push(a);
        } else if let Some(k) = self.world.respawns.iter().position(|r| r.army.id == army) {
            // A beaten army waiting for its respawn is no longer destroyed (0x496900): it
            // never comes back by itself, only an activation brings it (its "beaten by"
            // mark stays).
            let a = self.world.respawns.remove(k).army;
            self.world.inactive.push(a);
        }
    }

    /// The army's record's current cell, for any army (0x4ab51b reads its +0x1724/+0x1728
    /// with no alive or active test): on the map, waiting, or beaten and waiting for its
    /// respawn. A dead army shows the cell where it died; an inactive one its last cell (its
    /// file cell if it never moved).
    fn show_army(&mut self, army: ArmyId) {
        let at = self.army_records().find(|a| a.id == army).map(|a| a.tile(&self.world.map));
        if let Some(t) = at {
            self.reveal_area(t, SHOW_ARMY_RADIUS);
        }
    }

    /// The army is moved next to the hero (world.md §4.4, 0x4980d8): of his 8 neighbours,
    /// in the original's direction order, the one with the lowest score, its cost on the LAND
    /// map (the SHIP map when he is at sea; blocked 100 000) + 50 000 on a building's cell +
    /// 100 000 when someone stands there, the first lowest winning. Only a free, open cell
    /// (below 100 000) is used: the army's position and home cell (its post) move there. A
    /// waiting army is not brought onto the map.
    fn move_army_to_hero(&mut self, army: ArmyId) {
        const BLOCKED: i64 = 100_000;
        let here = self.tile();
        let w = &self.world;
        let map = &w.map;
        let at_sea = self.aboard();
        let parked = self.parked_ship();
        let occupied = |t: super::map::Tile| t == here || parked == Some(t) || w.armies.iter().any(|a| a.tile(map) == t);
        let mut best: Option<(i64, super::map::Tile)> = None;
        for (dx, dy) in super::map::DIRECTIONS {
            let t = (here.0 + dx, here.1 + dy);
            if !map.in_bounds(t) {
                continue;
            }
            let cost = if at_sea { map.water_cost(t) } else { map.cost(t) };
            let score = cost.map_or(BLOCKED, i64::from) + if w.location_covering(t).is_some() { 50_000 } else { 0 } + if occupied(t) { BLOCKED } else { 0 };
            if best.is_none_or(|(b, _)| score < b) {
                best = Some((score, t));
            }
        }
        let Some((_, t)) = best.filter(|&(score, _)| score < BLOCKED) else { return };
        let pos = map.center(t);
        if let Some(a) = self.army_mut(army) {
            // The patrol box stays where it was.
            a.box_centre = Some(a.patrol_centre());
            a.pos = pos;
            a.post = t;
            a.path.clear();
        }
    }

    fn light_lantern(&mut self, point: u16) {
        // A lantern without a radius reveals nothing (world.md §3, 0x4ab762).
        if let Some(p) = self.world.points.iter().find(|p| p.id == point && p.radius > 0).copied() {
            self.reveal_area(p.tile, p.radius);
        }
    }

    fn shown_by(&mut self, event: EventId) {
        for s in self.shown.iter_mut().filter(|s| s.event.is_none()) {
            s.event = Some(event);
        }
    }

    /// radius := max(0, radius + delta), and the patrol box is recomputed around the army's
    /// home cell (0x4ab51b): a box an event left behind (move to the hero) follows it again.
    fn change_patrol(&mut self, army: ArmyId, delta: i8) {
        if let Some(a) = self.army_mut(army) {
            a.patrol_radius = (a.patrol_radius + delta as i32).max(0);
            a.patrols = a.patrol_radius > 0;
            a.box_centre = None;
        }
    }

    /// The hero becomes unit type `unit`, keeping level, XP and items. The unit's own stats and
    /// bonuses come with the new type; the values the game ties to the START class do not change
    /// (sight, speed and the archmage's cast divisor, `Game::start_class`; the Ranger's noon heal,
    /// `Game::ranger_heal`, 0x68dccc). So an archmage or a ranger keeps his start class's values
    /// whatever unit he becomes. His HP follows the same rule as opcode 7
    /// (`retype_unit`): the original's event 16 (events.md, "New hero class") writes only the
    /// unit's type, so an unhurt hero stays unhurt at the new maximum (an unhurt unit's HP is
    /// −1, magic-items.md §4.1) and a wounded one keeps its HP number. His map figure is not
    /// touched: it is set once at the start (`hero_figure`, c0134a0).
    fn set_hero_class(&mut self, unit: u16) {
        let id = UnitId(unit as u32);
        if self.content.try_unit(id).is_none() {
            return;
        }
        self.retype_unit(Holder::Player, 0, id);
    }

    /// A battle with the army (brought onto the map if waiting); the UI opens it.
    fn start_battle(&mut self, army: ArmyId) {
        if let Some(i) = self.activate(army) {
            self.path.clear();
            self.foe = Some(Foe::Army(i));
            // A scripted battle is forced: no retreat (`Game::can_retreat`).
            self.back_to = None;
            self.effect_events.push(Event::Encounter(i));
        }
    }

    /// Time passes for the player alone: the world goes on (armies, noon reports).
    fn delay_player(&mut self, minutes: u64) {
        let mut events = Vec::new();
        self.path.clear();
        self.pass_time(minutes as f32, &mut events);
        self.effect_events.extend(events);
    }

    // --- Community Update extensions (events.md §15) -------------------------------------------

    /// The player's unit wears exactly these items; what it wore goes to the pack. AI units
    /// carry no items of their own in Razdor: for an army the items join its items (the
    /// loot) without changing its fight; a garrison takes none *(recorded, not simulated)*.
    fn equip_unit(&mut self, holder: Holder, unit: u8, items: [u16; 4]) {
        let c = self.content.clone();
        let valid = |i: u16| (i != 0).then_some(ItemId(i as u32)).filter(|&id| c.try_item(id).is_some());
        match holder {
            Holder::Player => {
                let Some(u) = self.squad.get_mut(unit as usize) else { return };
                let old: Vec<ItemId> = u.items.iter().flatten().copied().collect();
                let before = u.max_hp(&c);
                for (k, slot) in u.items.iter_mut().enumerate() {
                    *slot = items.get(k).copied().and_then(valid);
                }
                // Rebuilt: its HP follows its maximum.
                u.follow_max(&c, before);
                for item in old {
                    self.pack.add(item);
                }
            }
            Holder::Army(a) => {
                if let Some(a) = self.army_mut(a) {
                    a.items.extend(items.iter().copied().filter_map(valid));
                }
            }
            Holder::Building(_) => {}
        }
    }

    /// The unit keeps its level (and, in the player's army, its XP, items and HP fraction).
    /// Community opcode 7 writes only the unit's type (`unit +0 = +0x59`, fragments
    /// c27877–c28043): its HP is not touched, so an unhurt unit stays unhurt at the new
    /// type's maximum, and a wounded one keeps its HP number ([`hp_after_type_change`]).
    fn replace_unit(&mut self, holder: Holder, unit: u8, with: u16) {
        let id = UnitId(with as u32);
        if self.content.try_unit(id).is_none() {
            return;
        }
        self.retype_unit(holder, unit, id);
    }

    /// The army walks at the new speed; the Community patch writes the hero's speed too
    /// (world.md §2.1, 0xc279e6), which his steps then use instead of his class's
    /// *(guess: the same `max(1, 5 − correction)`, without the loader's archmage rule)*.
    fn set_army_speed(&mut self, holder: Holder, correction: i8) {
        match holder {
            Holder::Army(a) => {
                if let Some(a) = self.army_mut(a) {
                    a.speed = Army::speed_for(correction, a.troops.first().map_or(0, |t| t.unit.0));
                }
            }
            Holder::Player => self.speed_set = Some(Army::speed_for(correction, 0)),
            _ => {}
        }
    }

    /// Opcode 9 (0xc27862): the faction byte only (army +0x16AB, building +0x151). The owner
    /// and the attitudes stay. An army's cached attitude is worked out again for its new
    /// faction, as loading derives it: the player's row towards the faction, combined with the
    /// army's own attitude to the player (`relation`, 0x4a0868).
    fn set_faction(&mut self, holder: Holder, group: u8) {
        let relations = self.world.relations;
        match holder {
            Holder::Army(a) => {
                if let Some(a) = self.army_mut(a) {
                    a.faction = group;
                    a.attitude = army_attitude(&relations, a);
                }
            }
            Holder::Building(b) => {
                if let Some(l) = self.world.locations.iter_mut().find(|l| l.id == b) {
                    l.faction = group;
                }
            }
            // Holder 0 (the hero's record) gets the faction byte too in the original; it is copied
            // into the buildings he captures later. Razdor keeps no hero faction and its captures do
            // not copy one: not done, unknown (OPEN_QUESTIONS).
            Holder::Player => {}
        }
    }

    /// The beta's function 9 with mana 1 (beta fix97: 0x48b56b5, the row write 0x48b7898): the
    /// group and the scenario's header row for it. The row comes from the header's own table
    /// — the live one opcode 10 may have changed — an all-zero table taking the editor's
    /// default. The army's row (+0x16af) and its cached attitude, the building's (+0x152) and
    /// its attitude, and the player's own row with the armies' caches after it.
    fn set_faction_row(&mut self, holder: Holder, group: u8) {
        let header = self.world.header_relations;
        let table = if header.iter().flatten().all(|&v| v == 0) { crate::editor::defaults::DEFAULT_RELATIONS } else { header };
        let row = table[(group - 1) as usize];
        let relations = self.world.relations;
        match holder {
            Holder::Army(a) => {
                if let Some(a) = self.army_mut(a) {
                    a.faction = group;
                    a.ai.relations = row;
                    a.attitude = army_attitude(&relations, a);
                }
            }
            Holder::Building(b) => {
                if let Some(l) = self.world.locations.iter_mut().find(|l| l.id == b) {
                    l.faction = group;
                    l.relations = row;
                    l.attitude = l.relations[0];
                }
            }
            // Holder 0 (the hero's record) keeps no faction, as in [`EventWorld::set_faction`];
            // the player's row becomes the header's row for the group.
            Holder::Player => {
                self.world.relations[0] = row;
                self.refresh_army_attitudes();
            }
        }
    }

    /// Opcode 10 (0xc27862): byte `index` of the army's attitudes (+0x16AF+index) or the
    /// building's (+0x152+index), for any row. Row 0 is the attitude to the player: the
    /// army's cached attitude and a building's `attitude` follow it, as loading derives them.
    fn set_relation(&mut self, holder: Holder, index: u8, value: i8) {
        let i = index as usize;
        if i >= 4 {
            return;
        }
        let relations = self.world.relations;
        match holder {
            Holder::Army(a) => {
                if let Some(a) = self.army_mut(a) {
                    a.ai.relations[i] = value;
                    a.attitude = army_attitude(&relations, a);
                }
            }
            Holder::Building(b) => {
                if let Some(l) = self.world.locations.iter_mut().find(|l| l.id == b) {
                    l.relations[i] = value;
                    l.attitude = l.relations[0];
                }
            }
            // Holder 0 is the hero's own record (0x75a940): its row is the scenario's first row,
            // the one every army's cached attitude is worked out from. Those caches are
            // recomputed here (Razdor-only cache; the exe has none).
            Holder::Player => {
                self.world.relations[0][i] = value;
                self.refresh_army_attitudes();
            }
        }
    }

    /// Opcode 11: slot k of the unit (or of every unit) holds spell k "for good" — until
    /// [`Game::opcode_spell_end`], an absolute time (0xEEEEEE) — or is emptied for a 0.
    /// Garrisons take them too. On the beta the four slots are emptied first and an instant
    /// pick acts ([`instant_acts`]).
    fn set_spells(&mut self, holder: Holder, unit: Option<u8>, spells: &[u16]) {
        let c = self.content.clone();
        let now = self.clock.total_minutes() as u64;
        let end = self.opcode_spell_end();
        let pick = |k: usize| unit.is_none_or(|n| n as usize == k);
        if self.build().has_beta_features() {
            // A garrison's unit or one of an army off the map keeps one hit point.
            let keeps = match holder {
                Holder::Building(_) => true,
                Holder::Army(a) => self.army_index(a).is_none(),
                Holder::Player => false,
            };
            let one = |u: &mut Unit, first: bool| -> bool {
                let mut max = u.max_hp(&c);
                u.spells = [None; SPELL_SLOTS];
                let mut hit = false;
                for k in 0..SPELL_SLOTS {
                    let Some(s) = spells.get(k).copied().filter(|&s| s != 0) else { continue };
                    if instant_spell(&c, s) {
                        hit |= instant_acts(&c, u, s, &mut max, end, now, first, keeps);
                    } else {
                        u.spells[k] = Some(SpellSlot { spell: s as u32, until: end });
                    }
                }
                u.follow_max(&c, max);
                hit
            };
            let mut acted = false;
            let mut first = true;
            if holder == Holder::Player {
                for (_, u) in self.squad.iter_mut().enumerate().filter(|(k, _)| pick(*k)) {
                    acted |= one(u, first);
                    first = false;
                }
            } else {
                let Some(troops) = self.troops_of(holder) else { return };
                for (_, t) in troops.iter_mut().enumerate().filter(|(k, _)| pick(*k)) {
                    let mut u = troop_unit(&c, t);
                    acted |= one(&mut u, first);
                    first = false;
                    unit_into_troop(&c, t, &u, now);
                }
            }
            // Only when a spell acted the dead are settled (0x4c50ec).
            if acted {
                self.settle_dead(holder, now);
            }
            return;
        }
        if holder == Holder::Player {
            for (_, u) in self.squad.iter_mut().enumerate().filter(|(k, _)| pick(*k)) {
                let before = u.max_hp(&c);
                for (k, slot) in u.spells.iter_mut().enumerate() {
                    match spells.get(k).copied() {
                        None | Some(0) => *slot = None,
                        Some(s) => *slot = Some(SpellSlot { spell: s as u32, until: end }),
                    }
                }
                u.follow_max(&c, before);
            }
            return;
        }
        let Some(troops) = self.troops_of(holder) else { return };
        for (_, t) in troops.iter_mut().enumerate().filter(|(k, _)| pick(*k)) {
            let mut u = troop_unit(&c, t);
            let before = u.max_hp(&c);
            for (k, slot) in u.spells.iter_mut().enumerate() {
                match spells.get(k).copied() {
                    None | Some(0) => *slot = None,
                    Some(s) => *slot = Some(SpellSlot { spell: s as u32, until: end }),
                }
            }
            u.follow_max(&c, before);
            unit_into_troop(&c, t, &u, now);
        }
    }

    /// Opcode 12: the unit takes the named character `named` (its flag) and, when the class is
    /// set, that character's type. The original writes the named byte (+0x14, events.md
    /// opcode 12); the type change is the opcode-7 write, so its HP follows the same rule
    /// (`retype_unit`, 0xc27877–c28043). *(guess: the original's type write for opcode 12 is
    /// not yet traced to its own address; see docs/OPEN_QUESTIONS.md.)*
    fn set_named_unit(&mut self, holder: Holder, unit: u8, named: u16, class: u16) {
        let class = Some(UnitId(class as u32)).filter(|&id| class != 0 && self.content.try_unit(id).is_some());
        match holder {
            Holder::Player => {
                if let Some(u) = self.squad.get_mut(unit as usize) {
                    u.named = named;
                }
            }
            Holder::Army(a) => {
                if let Some(t) = self.army_mut(a).and_then(|a| a.troops.get_mut(unit as usize)) {
                    t.named = named;
                }
            }
            Holder::Building(_) => {}
        }
        // The class change keeps the HP as opcode 7 does (see `retype_unit`); a garrison
        // troop of a building takes the type too.
        if let Some(id) = class {
            self.retype_unit(holder, unit, id);
        }
    }

    /// Opcode 13: the unit (or every unit, the dead too, as the original walks all the
    /// records) gains the XP as it is; an AI troop banks it towards its levels like the
    /// player's units (experience.md §5). On the beta a negative XP only takes the mana off
    /// the unit's experience, the level staying, and it may go below zero (0xc27f3c,
    /// 0xc27fc3).
    fn give_unit_xp(&mut self, holder: Holder, unit: Option<u8>, xp: i64) {
        if self.build().has_beta_features() && xp < 0 {
            self.take_unit_xp(holder, unit, xp, false);
            return;
        }
        let c = self.content.clone();
        if holder == Holder::Player {
            for k in 0..self.squad.len() {
                if unit.is_none_or(|n| n as usize == k) {
                    self.unit_gains(k, xp);
                }
            }
            return;
        }
        let xp = xp.clamp(0, i32::MAX as i64) as i32;
        let Some(troops) = self.troops_of(holder) else { return };
        for (k, t) in troops.iter_mut().enumerate() {
            if unit.is_none_or(|n| n as usize == k) {
                super::ai::troop_gain_xp(&c, t, xp);
            }
        }
    }

    /// Opcode 13 on the beta with levels (0x48b2f2b): a negative XP takes the mana off the
    /// unit's experience and, while it stays below zero above level 1, levels drop one at a
    /// time, each giving back what the lower level needs to rise (0xc27fc3..0xc27fe7). Mana
    /// of 0 and above is as [`EventWorld::give_unit_xp`].
    fn give_unit_xp_with_levels(&mut self, holder: Holder, unit: Option<u8>, xp: i64) {
        if self.build().has_beta_features() && xp < 0 {
            self.take_unit_xp(holder, unit, xp, true);
        } else {
            self.give_unit_xp(holder, unit, xp);
        }
    }

    /// Opcode 14: the unit (or every unit) holds each of the spells in one of its slots.
    /// The beta's `mode` (0x47a800e) says what the holds mean across the looked-at units:
    /// 0 every one holds every spell, 1 none holds any, 2 one holds one, 3 one lacks one;
    /// there a unit slot past the holder's count fails the check.
    fn has_spells(&self, holder: Holder, unit: Option<i32>, mode: u8, spells: &[u16]) -> bool {
        let holds = |slots: &[Option<SpellSlot>; SPELL_SLOTS]| match mode {
            1 => !spells.iter().any(|&s| slots.iter().flatten().any(|x| x.spell == s as u32)),
            2 => spells.iter().any(|&s| slots.iter().flatten().any(|x| x.spell == s as u32)),
            3 => !spells.iter().all(|&s| slots.iter().flatten().any(|x| x.spell == s as u32)),
            _ => spells.iter().all(|&s| slots.iter().flatten().any(|x| x.spell == s as u32)),
        };
        let pick = |k: usize| unit.is_none_or(|n| n == k as i32);
        // The beta fails a unit slot past the holder's count (0x47a800e).
        let past = |len: usize| self.build().has_beta_features() && unit.is_some_and(|n| n < 0 || n as usize >= len);
        // Modes 2 and 3 pass with one looked-at unit, 0 and 1 need every one (0x47a800e).
        let one = matches!(mode, 2 | 3);
        let w = &self.world;
        let troops = match holder {
            Holder::Player => {
                if past(self.squad.len()) {
                    return false;
                }
                let mut looked = self.squad.iter().enumerate().filter(|(k, _)| pick(*k)).map(|(_, u)| holds(&u.spells));
                return if one { looked.any(|x| x) } else { looked.all(|x| x) };
            }
            Holder::Army(a) => w.armies.iter().chain(w.inactive.iter()).find(|x| x.id == a).map(|x| &x.troops),
            Holder::Building(b) => w.locations.iter().find(|l| l.id == b).map(|l| &l.garrison),
        };
        if troops.is_some_and(|t| past(t.len())) {
            return false;
        }
        troops.is_some_and(|t| {
            let mut looked = t.iter().enumerate().filter(|(k, _)| pick(*k)).map(|(_, u)| holds(&u.spells));
            if one { looked.any(|x| x) } else { looked.all(|x| x) }
        })
    }

    /// Whether a single unit of a holder holds the spell in one of its slots (the beta's
    /// opcode 14 with gold at least 1000 checks the pairs of its picked slots, beta fix97:
    /// 0x48b24a6).
    fn unit_holds_spell(&self, holder: Holder, unit: u8, spell: u16) -> bool {
        let holds = |slots: &[Option<SpellSlot>; SPELL_SLOTS]| slots.iter().flatten().any(|x| x.spell == spell as u32);
        match holder {
            Holder::Player => self.squad.get(unit as usize).is_some_and(|u| holds(&u.spells)),
            Holder::Army(a) => self
                .world
                .armies
                .iter()
                .chain(self.world.inactive.iter())
                .find(|x| x.id == a)
                .and_then(|x| x.troops.get(unit as usize))
                .is_some_and(|t| holds(&t.spells)),
            Holder::Building(b) => self
                .world
                .locations
                .iter()
                .find(|l| l.id == b)
                .and_then(|l| l.garrison.get(unit as usize))
                .is_some_and(|t| holds(&t.spells)),
        }
    }

    fn forget_spell(&mut self, spell: u16) {
        self.spells.retain(|&s| s != spell);
    }

    /// Community opcode 17 (0xc28650): the army's figure on the map (army +0x169d, c28662, not
    /// the editor's byte 5). On the player it is the hero's figure, which his unit type does
    /// not change (opcode 7 never writes it).
    fn set_army_model(&mut self, holder: Holder, model: u8) {
        match holder {
            Holder::Army(a) => {
                if let Some(a) = self.army_mut(a) {
                    a.figure = model;
                }
            }
            Holder::Player => self.hero_figure = Some(model),
            Holder::Building(_) => {}
        }
    }

    fn random(&mut self, lo: i64, hi: i64) -> i64 {
        self.event_rng.range(lo.clamp(i32::MIN as i64, i32::MAX as i64) as i32, hi.clamp(i32::MIN as i64, i32::MAX as i64) as i32) as i64
    }

    /// The army's post moves to the cell and, on the map, it sets off there (its patrol
    /// then goes on around it) *(guess)*.
    fn set_army_target(&mut self, army: ArmyId, x: i32, y: i32) {
        let to = (x, y);
        if let Some(i) = self.army_index(army) {
            let w = &self.world;
            let here = w.armies[i].tile(&w.map);
            let path = if w.map.passable(to) { super::ai::army_path(w, here, to, AI_TARGET_NODES) } else { Vec::new() };
            let a = &mut self.world.armies[i];
            a.post = to;
            a.chasing = false;
            a.path = path;
        } else if let Some(a) = self.army_mut(army) {
            a.post = to;
        }
    }

    fn army_at(&self, army: ArmyId, x: i32, y: i32) -> bool {
        self.army_index(army).is_some_and(|i| self.world.armies[i].tile(&self.world.map) == (x, y))
    }

    /// To the cell, or the nearest passable one within 8 cells (else he stays); the walk
    /// stops and the hero looks around.
    fn teleport_player(&mut self, x: i32, y: i32) {
        let map = &self.world.map;
        let to = if map.passable((x, y)) { Some((x, y)) } else { map.nearest_passable((x, y), 8) };
        let Some(t) = to else { return };
        self.pos = map.center(t);
        self.path.clear();
        self.goal = None;
        self.location = None;
        self.bridge_stood_on = None;
        // His next step is priced on his new cell (0x497c68, from the Community's 0xc27862).
        let cost = if self.aboard() { self.world.mixed_cost(t) } else { self.world.map.cost(t).unwrap_or(0) };
        self.step_base = Some(u32::from(cost) * self.hero_speed());
        self.look_around();
    }

    /// The units of a holder as the beta's selectors see them (beta fix97: 0x48b6b31): the
    /// player's army, an army's troops or a garrison, in joining order, the leader first.
    fn army_numbered(&self, army: ArmyId) -> bool {
        (1..=self.world.army_leaders.len()).contains(&(army as usize))
    }

    fn holder_units(&self, holder: Holder) -> Vec<UnitRecord> {
        match holder {
            Holder::Player => self.player_units(),
            Holder::Army(a) => self.army_records().find(|x| x.id == a).map(|a| troop_units(&a.troops)).unwrap_or_default(),
            Holder::Building(b) => self.world.locations.iter().find(|l| l.id == b).map(|l| troop_units(&l.garrison)).unwrap_or_default(),
        }
    }

    /// The beta's opcode 6 modes (beta fix97: 0x48b5570): mode 2 puts every non-zero pick
    /// into the four item cells (an empty pick leaves the old item) and locks them all, 3
    /// unlocks them all with the items staying, 11–14 put the pick mode − 11 into the cell
    /// mode − 11 (an empty pick leaves the old item) and lock that cell either way, and 21–24
    /// unlock the cell mode − 21. A troop keeps its recorded wounds as they are.
    fn lock_items(&mut self, holder: Holder, unit: Option<u8>, mode: u8, items: [u16; 4]) {
        let c = self.content.clone();
        let valid = |i: u16| (i != 0).then_some(ItemId(i as u32)).filter(|&id| c.try_item(id).is_some());
        let pick = |k: usize| unit.is_none_or(|n| n as usize == k);
        // The mode's work on one unit's cells and lock byte; true when the items changed.
        let work = |cells: &mut [Option<ItemId>; crate::rules::items::MAX_SLOTS], locked: &mut u8| match mode {
            2 => {
                for (cell, i) in cells.iter_mut().zip(items) {
                    *cell = valid(i).or(*cell);
                }
                *locked |= 0b1111;
                true
            }
            3 => {
                *locked &= !0b1111;
                false
            }
            11..=14 => {
                let k = (mode - 11) as usize;
                cells[k] = valid(items[k]).or(cells[k]);
                *locked |= 1 << (mode - 11);
                true
            }
            21..=24 => {
                *locked &= !(1 << (mode - 21));
                false
            }
            _ => false,
        };
        if holder == Holder::Player {
            for (_, u) in self.squad.iter_mut().enumerate().filter(|(k, _)| pick(*k)) {
                let before = u.max_hp(&c);
                if work(&mut u.items, &mut u.locked) {
                    // Rebuilt: its HP follows its maximum, as opcode 6's equip does.
                    u.follow_max(&c, before);
                }
            }
            return;
        }
        let Some(troops) = self.troops_of(holder) else { return };
        for (_, t) in troops.iter_mut().enumerate().filter(|(k, _)| pick(*k)) {
            work(&mut t.worn, &mut t.locked);
        }
    }

    /// The beta's opcode 11 modes (beta fix97: 0x48b5758): `unit` the slot (None: every slot
    /// of the first 12), mode 1 adds every pick for good, 2 removes every pick, and a
    /// negative −N adds it until N hours of game time later ([`unit_spell_slots`]). An
    /// instant pick acts at once instead (beta fix97: 0x48b2702): a lasting one first takes
    /// a slot as mode 1 does, then the instant part runs (0x48b2786); mode 2 only removes.
    fn unit_spells(&mut self, holder: Holder, unit: Option<u8>, mode: i64, spells: &[u16]) {
        let c = self.content.clone();
        let now = self.clock.total_minutes() as u64;
        let end = self.opcode_spell_end();
        let until = mode_end(mode, now, end);
        // A garrison's unit or one of an army off the map keeps one hit point.
        let keeps = match holder {
            Holder::Building(_) => true,
            Holder::Army(a) => self.army_index(a).is_none(),
            Holder::Player => false,
        };
        // The picks one after another (mode 2 only removes them, the instant ones too).
        let one = |u: &mut Unit, first: bool| -> bool {
            let mut max = u.max_hp(&c);
            let mut hit = false;
            if mode == 2 {
                unit_spell_slots(&mut u.spells, mode, spells, now, end);
            } else {
                for &s in spells {
                    if instant_spell(&c, s) {
                        hit |= instant_acts(&c, u, s, &mut max, until, now, first, keeps);
                    } else {
                        unit_spell_slots(&mut u.spells, mode, &[s], now, end);
                    }
                }
            }
            u.follow_max(&c, max);
            hit
        };
        let pick = |k: usize| unit.is_none_or(|n| n as usize == k);
        let mut acted = false;
        let mut first = true;
        if holder == Holder::Player {
            for (_, u) in self.squad.iter_mut().enumerate().filter(|(k, _)| pick(*k)) {
                acted |= one(u, first);
                first = false;
            }
        } else {
            let Some(troops) = self.troops_of(holder) else { return };
            for (_, t) in troops.iter_mut().enumerate().filter(|(k, _)| pick(*k)) {
                let mut u = troop_unit(&c, t);
                acted |= one(&mut u, first);
                unit_into_troop(&c, t, &u, now);
                first = false;
            }
        }
        // Only when a spell acted the dead are settled (0x4c50ec).
        if acted {
            self.settle_dead(holder, now);
        }
    }

    /// The beta's opcode 20 (beta fix97: 0x48b3203): the army moves to the cell — the column
    /// the XP, the row the gold — clamped to the map. A defeated or removed army stays; an
    /// army not active yet only changes its start and its position; an active one goes to
    /// the first free cell of the rings 0..=4 around the place, each ring whole and row by
    /// row from the top left (the order of `nearest_passable`): free when the cell is on the
    /// map, not the player's, carries no army, hero or parked ship, and the army's own cost
    /// map — the ship map when it sails (0x4a2044), the land map otherwise — is not 0 there
    /// (beta fix97: 0x48b3133). When no cell is free that way the rings run again without
    /// the terrain; when still nothing is free the army stays. When the place IS its cell
    /// nothing happens at all (beta fix97: 0x48b32a8), and its own old cell counts as taken
    /// by itself until a cell was found (beta fix97: 0x48b3406). Its units' HP is kept, its
    /// patrol centre moves along and its route is dropped.
    fn move_army_to(&mut self, army: ArmyId, x: i32, y: i32) {
        if self.army_beaten_by_anyone(army) {
            return;
        }
        let (w, h) = (self.world.map.w, self.world.map.h);
        if w <= 0 || h <= 0 {
            return;
        }
        let to = (x.clamp(0, w - 1), y.clamp(0, h - 1));
        match self.army_index(army) {
            Some(i) => {
                let map = &self.world.map;
                let here = self.world.armies[i].tile(map);
                if to == here {
                    // The place IS its cell: nothing happens, the route too (beta fix97: 0x48b32a8).
                    return;
                }
                // The free-cell test (beta fix97: 0x48b3133): the cell on the map, not the
                // player's — the hero's, which is also an occupant — and carrying no army,
                // hero or parked ship; the first pass also asks the army's own cost map. Its
                // own old cell stands in `world.armies`, so it counts as taken by itself
                // until a cell was found (beta fix97: 0x48b3406).
                let hero = self.tile();
                let parked = self.parked_ship();
                let taken = |t: super::map::Tile| t == hero || parked == Some(t) || self.world.armies.iter().any(|a| a.tile(map) == t);
                let sails = self.world.armies[i].sails();
                let walkable = |t: super::map::Tile| if sails { map.water_cost(t).is_some() } else { map.cost(t).is_some() };
                // The rings 0..=4 around the place, each whole and row by row from the top
                // left: the order of `nearest_passable`.
                let g = map.grid;
                let cells: Vec<super::map::Tile> = (0..=4)
                    .flat_map(|r| g.disk(to, r).into_iter().filter(move |&n| g.distance(to, n) == r))
                    .collect();
                let Some(t) = cells
                    .iter()
                    .copied()
                    .find(|&t| map.in_bounds(t) && !taken(t) && walkable(t))
                    .or_else(|| cells.iter().copied().find(|&t| map.in_bounds(t) && !taken(t)))
                else {
                    // No cell free in either pass: the army stays where it is.
                    return;
                };
                let pos = map.center(t);
                let a = &mut self.world.armies[i];
                a.pos = pos;
                a.post = t;
                a.box_centre = None;
                a.path.clear();
            }
            None => {
                let pos = self.world.map.center(to);
                if let Some(a) = self.army_mut(army) {
                    a.post = to;
                    a.pos = pos;
                }
            }
        }
    }

    /// The beta's opcode 23 (beta fix97: 0x47a2633): the unit(s)' hit points move by the
    /// mana percent of their maximum ([`hp_percent_change`], [`hp_after_change`]). Afterwards
    /// the dead are settled as after a battle, and an army on the map with nobody left is
    /// removed the way a beaten one is.
    fn change_unit_hp(&mut self, holder: Holder, unit: Option<u8>, mana: i64) {
        if mana == 0 {
            return;
        }
        let c = self.content.clone();
        let now = self.clock.total_minutes() as u64;
        let pick = |k: usize| unit.is_none_or(|n| n as usize == k);
        if holder == Holder::Player {
            // The leader keeps one hit point while another unit of the army lives.
            let leader_keeps = self.squad.iter().skip(1).any(|x| x.alive());
            for (k, u) in self.squad.iter_mut().enumerate().filter(|(k, _)| pick(*k)) {
                let max = u.max_hp(&c);
                let old = u.hp;
                u.hp = hp_after_change(old, hp_percent_change(max, mana), max, k == 0 && leader_keeps);
                if old <= 0 && u.hp > 0 {
                    // Raised above zero, it lives again.
                    u.died_at = None;
                }
            }
            // The dead are settled as after a battle (0x4c50ec).
            self.settle_dead(holder, now);
            return;
        }
        // A garrison's unit or one of an army off the map keeps one hit point.
        let keeps = match holder {
            Holder::Building(_) => true,
            Holder::Army(a) => self.army_index(a).is_none(),
            Holder::Player => false,
        };
        let Some(troops) = self.troops_of(holder) else { return };
        for (_, t) in troops.iter_mut().enumerate().filter(|(k, _)| pick(*k)) {
            let mut u = troop_unit(&c, t);
            let max = u.max_hp(&c);
            let old = u.hp;
            u.hp = hp_after_change(old, hp_percent_change(max, mana), max, keeps);
            unit_into_troop(&c, t, &u, now);
        }
        // An army on the map with nobody left is removed as a beaten one.
        self.settle_dead(holder, now);
    }

    /// The beta's function 22 (0x47a261c): the defeat switch — m == 0 of opcode 22 switches
    /// the defeat off, any other m on again.
    fn set_defeat_off(&mut self, on: bool) {
        self.defeat_off = on;
    }

    /// The beta's function 28 (0x48b5b3d): the building |x| changes its owner. x == 0 or no
    /// such building: nothing; g == −1 the building goes to no owner, its faction neutral;
    /// g == 0 the player; g ≥ 1 that army's owner with its faction (an army that exists; an
    /// AI army without a home taking the building as its home); below −1 or no such army:
    /// nothing.
    fn set_building_owner(&mut self, x: i16, g: i16) {
        if x == 0 {
            return;
        }
        let id = x.unsigned_abs();
        let Some(l) = self.world.locations.iter().position(|b| b.id == id) else { return };
        match g {
            -1 => {
                let loc = &mut self.world.locations[l];
                loc.owner = super::world::Owner::Neutral;
                loc.take_sides(3, [0; 4]);
            }
            0 => self.world.give_to_player(l),
            1..=i16::MAX => {
                let Some(a) = self.army_records().find(|a| a.id == g as u16) else { return };
                let (aid, faction, relations) = (a.id, a.faction, a.ai.relations);
                let loc = &mut self.world.locations[l];
                loc.take_sides(faction, relations);
                loc.owner = super::world::Owner::Army(aid);
                loc.cleared = false;
                if let Some(a) = self.army_record_mut(aid).filter(|a| a.home.is_none()) {
                    a.home = Some(l);
                }
            }
            _ => {}
        }
    }

    /// The beta's function 29 (0x48b62d1): x == 0 marks the player, x ≥ 1 an army that
    /// exists; g > 0 sets the mark "serves without pay", g == 0 clears it.
    fn set_free_pay(&mut self, x: i16, on: bool) {
        match x {
            0 => self.free_pay = on,
            1..=i16::MAX => {
                if let Some(a) = self.army_record_mut(x as u16) {
                    a.free_pay = on;
                }
            }
            _ => {}
        }
    }

    /// The beta's function 31 (0x48b5bf1): the reward rule (target x, kind g, value m),
    /// g == 1..=4, replaces the rule of the same x and g.
    fn set_reward_rule(&mut self, x: i16, g: i16, m: i16) {
        match self.reward_rules.iter_mut().find(|(tx, tg, _)| *tx == x && *tg == g) {
            Some((_, _, vm)) => *vm = m,
            None => self.reward_rules.push((x, g, m)),
        }
    }

    /// The beta's function 31 (0x48b2b4b): g == 0 with m == −1 removes the rules — x == 0
    /// removes all of them, else the rules of that x.
    fn clear_reward_rules(&mut self, x: i16) {
        if x == 0 {
            self.reward_rules.clear();
        } else {
            self.reward_rules.retain(|(tx, _, _)| *tx != x);
        }
    }

    /// The beta's function 32 (0x48b5d84): see [`Game::edit_building`].
    fn edit_building(&mut self, x: i16, g: i16, m: i16, items: &[u16], spells: &[u16]) {
        self.edit_building(x, g, m, items, spells);
    }

    /// The beta's function 27 (0x48b5a56): the hero's hold — `Game::hero_held`: a held hero
    /// takes no walk step (`Game::begin_walk` refuses every way a walk begins) until freed.
    fn set_hero_hold(&mut self, hold: bool) {
        self.hero_held = hold;
    }

    /// The beta's function 27 (0x48b5a56): the army's patrol — a radius below 0 switches it
    /// off; any other one switches it on at that radius (0: it stands still but stays
    /// attackable) around its centre, the post (the scenario start place, moved along by
    /// function 20) when `from_start` (m == 1) or the army is not active yet, else the cell
    /// it stands on now. Its present goal and route are dropped. The post is left as it is:
    /// a centre that differs from it goes to `box_centre` (`Army::patrol_centre`).
    fn set_army_patrol(&mut self, army: ArmyId, radius: i32, from_start: bool) {
        // The cell it stands on, read before `army_mut` borrows the world.
        let here = self.army_index(army).map(|i| self.world.armies[i].tile(&self.world.map));
        let Some(a) = self.army_record_mut(army) else { return };
        if radius < 0 {
            a.patrols = false;
        } else {
            let centre = if from_start { a.post } else { here.unwrap_or(a.post) };
            a.patrols = true;
            a.patrol_radius = radius;
            a.box_centre = (centre != a.post).then_some(centre);
        }
        a.mind.goal = None;
        a.path.clear();
    }

    /// The beta's function 33 (0x48b5c92): the target's text changes — an army x ≥ 1 (one
    /// that exists), a building x < 0 (its id is |x|); g == 0 the name, 1 the army leader or
    /// the building owner's name, 2 the description. x == 0, no such army or building,
    /// another g: nothing.
    /// The new texts are saved as overrides beside the scenario's texts and put back after a
    /// load (`World::restore_statics`).
    fn set_object_text(&mut self, x: i16, g: i16, text: &str) {
        if x > 0 {
            // An x past 255 names an army only when the world keeps it; the lookup is the gate.
            let id = x as u16;
            // The buildings' tooltips name an army's leader from the table beside the armies.
            let leader_at = (id as usize).checked_sub(1).filter(|&k| k < self.world.army_leaders.len());
            if let Some(a) = self.army_record_mut(id) {
                match g {
                    0 => {
                        a.name = text.to_string();
                        a.name_set = Some(text.to_string());
                    }
                    1 => {
                        a.leader_name = text.to_string();
                        a.leader_set = Some(text.to_string());
                        if let Some(k) = leader_at {
                            self.world.army_leaders[k] = text.to_string();
                        }
                    }
                    2 => {
                        a.description = text.to_string();
                        a.description_set = Some(text.to_string());
                    }
                    _ => {}
                }
            }
            return;
        }
        if x < 0 {
            let id = x.unsigned_abs();
            let Some(l) = self.world.locations.iter().position(|b| b.id == id) else { return };
            let loc = &mut self.world.locations[l];
            match g {
                0 => {
                    loc.name = text.to_string();
                    loc.name_set = Some(text.to_string());
                }
                1 => {
                    loc.owner_name = text.to_string();
                    loc.owner_set = Some(text.to_string());
                }
                2 => {
                    loc.description = text.to_string();
                    loc.description_set = Some(text.to_string());
                }
                _ => {}
            }
        }
    }

    /// The beta's function 24 (0x47a2aa0, 0x47a2d17): the event's spell shows on the map —
    /// the interface flies the camera to the target's cell, plays the spell's animation
    /// there with its sound, and (unless the gold says the camera stays) flies it back to
    /// the hero. The spell itself acts only on a hero or an army and only at mana 0, as a
    /// world spell landing on it ([`Game::apply_event_spell`], no mana, no reach, no
    /// friend/foe check); an army the spell empties leaves the map beaten, as function 23's
    /// does. The cast byte 0, an army off the map and no such building show nothing.
    fn show_spell(&mut self, spell: u16, x: i16, g: i16, m: i16) {
        // Only a spell the game knows shows (0x47a2aa0: 1 to their count).
        let Some(def) = self.spell(spell as u32).cloned() else { return };
        // The target's cell and the army it may act on (an index into `world.armies`).
        let (at, aim) = match x {
            0 => (self.tile(), None),
            // 1..=255 is the army the file always could name; past it, an army only when the
            // world keeps it, and any other x falls to the building branch as before.
            v if v > 0 && (v <= 255 || self.has_army(v as u16)) => match self.army_index(v as u16) {
                Some(i) => (self.world.armies[i].tile(&self.world.map), Some(i)),
                None => return,
            },
            _ => {
                let id = x.unsigned_abs();
                match self.world.locations.iter().position(|b| b.id == id) {
                    Some(l) => {
                        let (anchor, size) = (self.world.locations[l].anchor, self.world.locations[l].size);
                        ((anchor.0 - size.0 + 1, anchor.1 - size.1 + 1), None)
                    }
                    None => return,
                }
            }
        };
        // The cells around an army or a building open as `show_army` opens them; the hero's
        // own cell stays as it is.
        if x != 0 {
            self.reveal_area(at, SHOW_ARMY_RADIUS);
        }
        // The spell acts on a hero or an army and only at mana 0.
        let mut acts = false;
        if m == 0 {
            match (aim, x) {
                (None, 0) => {
                    // Cast by an event (0x47a2d3a sets 0x68eca4 = 1): the longer duration.
                    self.apply_spell_to_army_ext(&def, true);
                    acts = true;
                }
                (Some(i), _) => {
                    self.apply_event_spell(&def, i);
                    acts = true;
                }
                _ => {}
            }
        }
        self.effect_events.push(Event::EventShowSpell { spell: spell as u32, at, stays: g != 0, acts });
    }

    /// The beta's function 25 (0x48b59c0, 0x48a90b9): the sounds and music. The keys 4, 5,
    /// 1000 + n and −n set the battle music: x 1..=255 or −1 replaces the entry of the same
    /// key with (file, volume), any other x removes it; the interface picks the winner at
    /// every battle's start ([`Game::battle_tracks`]). Any other gold is a sound of its
    /// own: x <= 0 stops the function's sounds (the looped and the single), x past 255 does
    /// nothing, else map file x plays in mode gold (0..=3, any other 0) at volume mana
    /// (below 1 or above 100: 100).
    fn set_sounds(&mut self, x: i16, g: i16, m: i16) {
        if g == 4 || g == 5 || !(0..=1000).contains(&g) {
            if x == -1 || (1..=255).contains(&x) {
                let volume = if m <= 0 || m > 100 { 100 } else { m };
                match self.battle_music.iter_mut().find(|(k, _, _)| *k == g) {
                    Some((_, fx, vm)) => {
                        *fx = x;
                        *vm = volume;
                    }
                    None => self.battle_music.push((g, x, volume)),
                }
            } else {
                self.battle_music.retain(|(k, _, _)| *k != g);
            }
            return;
        }
        let mode = if g <= 3 { g as u8 } else { 0 };
        let volume = (if m <= 0 || m > 100 { 100 } else { m }) as u8;
        if x <= 0 {
            self.effect_events.push(Event::EventSound { file: None, mode, volume });
        } else if x <= 255 {
            self.effect_events.push(Event::EventSound { file: Some(x as u32), mode, volume });
        }
    }

    /// The beta's function 26 (0x48a97b4): the GIF over the map. The file x (1..=255), the
    /// whole screen when the gold was 1, the plays the mana (at least 1); the map's time
    /// stands still until it ends. The request goes to the interface as an event.
    fn play_gif(&mut self, file: u8, full: bool, plays: u16) {
        self.effect_events.push(Event::EventGif { file, full, plays });
    }

    /// The beta's map function 30 (beta fix97: 0x48b6304; the kind change 0x48b2fb2): the
    /// building |x|, none such nothing. m 101..=115 without 113 and 114 the new kind m − 100
    /// and the picture kind with it; a bridge (13, 14) never changes its kind, nothing at all.
    /// m 0..=15: no kind change (a bridge too), the picture kind m (0: the present one). Any other m: nothing.
    /// g == 0 with a kind change only the kind; otherwise g must be 1..=256 and the picture
    /// (picture kind, g − 1) in the table, else nothing at all and the kind stays too. g == 0
    /// without a kind change: nothing. A kind change gives a town, castle, fort or ruin without
    /// a garrison record yet the scenario's garrison and takes a ruin's owner away (goods,
    /// hiring, spells, income, name and attitude stay). The picture's size follows the table,
    /// clamped to the anchor; the footprint's changed cells free and take their tiles
    /// ([`World::resize_footprint`]), the armies and the hero on them moving to the nearest
    /// free tile as function 20 moves it (the rings 1..=13), and the AI armies within 25
    /// columns and 25 rows of the anchor deciding anew.
    fn change_building(&mut self, x: i16, g: i16, m: i16) {
        let id = x.unsigned_abs();
        let Some(l) = self.world.locations.iter().position(|b| b.id == id) else { return };
        let (new_kind, pk) = match m {
            // A bridge never changes its kind: nothing at all (0x48b633d). Its picture can change.
            101..=115 if self.world.locations[l].kind.is_bridge() => return,
            101..=115 if m != 113 && m != 114 => match crate::dt::dtm::BuildingType::from_code((m - 100) as u8) {
                Some(t) => (Some(LocationKind::from_building(t)), (m - 100) as u8),
                None => return,
            },
            0..=15 => (None, if m == 0 { self.world.locations[l].picture.0 } else { m as u8 }),
            _ => return,
        };
        // The picture is validated before the kind change: one the table does not hold leaves
        // the kind as it is too.
        let picture = if g == 0 {
            if new_kind.is_none() {
                return;
            }
            None
        } else {
            if !(1..=256).contains(&g) {
                return;
            }
            let variant = (g - 1) as u8;
            match self.content.picture_sizes.get(&(pk, variant)) {
                Some(&(w, h)) => Some((variant, w, h)),
                None => return,
            }
        };
        // The kind change (beta fix97: 0x48b2fb2); the same kind: nothing of it.
        if let Some(kind) = new_kind.filter(|&k| k != self.world.locations[l].kind) {
            let loc = &mut self.world.locations[l];
            loc.kind = kind;
            loc.changed = true;
            self.world.buildings_rev += 1;
            let loc = &mut self.world.locations[l];
            if !loc.garrison_record && kind.garrisoned() {
                // The garrison from the scenario's slots, as the map load makes it. Once made, the
                // record stays, also when its units are dead (+0x156, 0x48b2fec).
                loc.garrison_record = true;
                let (mut garrison, dropped) = place_troops(&self.content, &[], &loc.garrison_slots);
                self.world.dropped_units += dropped;
                let paid = self.world.start.total_minutes() as u64;
                garrison.iter_mut().for_each(|t| t.last_paid = paid);
                loc.garrison = garrison;
            }
            if kind == LocationKind::Ruins {
                // The owner goes as the function 28's gold −1 takes it.
                loc.owner = Owner::Neutral;
                loc.take_sides(3, [0; 4]);
            }
        }
        // The picture and its size, clamped to the anchor (the bottom right stays).
        let Some((variant, w, h)) = picture else { return };
        let anchor = self.world.locations[l].anchor;
        self.world.locations[l].picture = (pk, variant);
        self.world.buildings_rev += 1;
        let old_size = self.world.locations[l].size;
        let new_size = (w.min(anchor.0 + 1).max(1), h.min(anchor.1 + 1).max(1));
        if old_size == new_size {
            return;
        }
        self.world.locations[l].changed = true;
        let changed = self.world.resize_footprint(l, old_size, new_size);
        // An army on a changed cell goes to the nearest free tile, the rings 1..=13 around it
        // each taken row by row from the top left; none free leaves it.
        let moved: Vec<usize> = (0..self.world.armies.len()).filter(|&i| changed.contains(&self.world.armies[i].tile(&self.world.map))).take(12).collect();
        for i in moved {
            let t = self.world.armies[i].tile(&self.world.map);
            let grid = self.world.map.grid;
            let Some(to) = (1..=13).find_map(|r| {
                grid.disk(t, r)
                    .into_iter()
                    .filter(|&n| grid.distance(t, n) == r)
                    .find(|&n| self.world.map.passable(n) && self.world.location_covering(n).is_none())
            }) else {
                continue;
            };
            let a = &mut self.world.armies[i];
            a.pos = self.world.map.center(to);
            a.post = to;
            a.box_centre = None;
            a.path.clear();
        }
        // The hero on a changed cell the same way, the armies' tiles not free; it is priced
        // after their moves, as [`Game::teleport_player`] prices a step.
        let pt = self.tile();
        if changed.contains(&pt) {
            let grid = self.world.map.grid;
            let to = (1..=13).find_map(|r| {
                grid.disk(pt, r)
                    .into_iter()
                    .filter(|&n| grid.distance(pt, n) == r)
                    .find(|&n| {
                        self.world.map.passable(n)
                            && self.world.location_covering(n).is_none()
                            && !self.world.armies.iter().any(|a| a.tile(&self.world.map) == n)
                    })
            });
            if let Some(to) = to {
                self.pos = self.world.map.center(to);
                self.path.clear();
                self.goal = None;
                self.location = None;
                self.bridge_stood_on = None;
                let cost = if self.aboard() { self.world.mixed_cost(to) } else { self.world.map.cost(to).unwrap_or(0) };
                self.step_base = Some(u32::from(cost) * self.hero_speed());
                self.look_around();
            }
        }
        // The AI armies near the anchor drop their routes and decide anew.
        for a in &mut self.world.armies {
            if super::ai::managed(a) {
                let t = a.tile(&self.world.map);
                if (t.0 - anchor.0).abs() <= 25 && (t.1 - anchor.1).abs() <= 25 {
                    a.path.clear();
                    a.mind.countdown = 0;
                }
            }
        }
    }

    /// The map's size in cells, for the clamping of opcode 20 (0xc28807).
    fn map_size(&self) -> Option<(i32, i32)> {
        Some((self.world.map.w, self.world.map.h))
    }
}

/// The units of an army's or a garrison's troops as the event engine sees them, each with
/// its own name; a dead unit has no hit points.
fn troop_units(troops: &[Troop]) -> Vec<UnitRecord> {
    troops
        .iter()
        .map(|t| UnitRecord {
            unit: t.unit.0,
            named: t.named,
            hp: if t.alive() { 1 } else { 0 },
            from_event: t.kind == WageKind::Event,
        })
        .collect()
}

/// An AI army's units as the event engine sees them.
fn army_units(a: &Army) -> Vec<UnitRecord> {
    troop_units(&a.troops)
}

/// An army's cached attitude towards the player (0x4a0868): the player's row towards its
/// faction, combined with the army's own attitude to the player ([`relation`]).
fn army_attitude(relations: &[[i8; 4]; 4], a: &Army) -> i8 {
    super::world::relation(super::world::player_attitude_to(relations, a.faction), a.own_attitude())
}

/// One unit's spell slots under the beta's opcode 11 modes (beta fix97: 0x48b5758): mode 1
/// adds every pick for good (`end`), mode 2 removes every pick, and a negative −N adds it
/// until N hours of game time later — the original's N*6000 clock units are one hour, so
/// N × [`MINUTES_PER_HOUR`] game minutes. Adding expires the timed-out slots first; a spell
/// already held keeps its later end; a new one takes the first free slot, and none free
/// leaves it out.
fn unit_spell_slots(slots: &mut [Option<SpellSlot>; SPELL_SLOTS], mode: i64, spells: &[u16], now: u64, end: u64) {
    if mode == 2 {
        for slot in slots.iter_mut() {
            if slot.is_some_and(|s| spells.contains(&(s.spell as u16))) {
                *slot = None;
            }
        }
        return;
    }
    let until = mode_end(mode, now, end);
    for &s in spells.iter().filter(|&&s| s != 0) {
        add_spell(slots, s, now, until);
    }
}

/// When a spell opcode 11 adds ends: −N is N hours from now, else `end` ("for good").
fn mode_end(mode: i64, now: u64, end: u64) -> u64 {
    if mode < 0 {
        now + (-mode as u64) * super::clock::MINUTES_PER_HOUR
    } else {
        end
    }
}

/// Adds the spell to a unit's slots until `until` (the beta: 0x48b2695): the timed-out slots are
/// freed, a spell already held keeps its later end, a new one takes the first free slot. False
/// when there is none.
fn add_spell(slots: &mut [Option<SpellSlot>; SPELL_SLOTS], s: u16, now: u64, until: u64) -> bool {
    for slot in slots.iter_mut() {
        if slot.is_some_and(|s| s.until <= now) {
            *slot = None;
        }
    }
    if let Some(held) = slots.iter_mut().flatten().find(|x| x.spell == s as u32) {
        held.until = held.until.max(until);
        return true;
    }
    let Some(free) = slots.iter_mut().find(|slot| slot.is_none()) else { return false };
    *free = Some(SpellSlot { spell: s as u32, until });
    true
}

/// Whether an opcode 11 spell acts at once (beta fix97: 0x48b2702): a `DeltaFixedHits`, a
/// `DeltaPercentHits` or a `p-LifeLose` that is present and not zero. An unknown spell is not
/// instant (it is added as a lasting one, as before).
fn instant_spell(c: &super::content::Content, s: u16) -> bool {
    c.spell(s as u32).is_some_and(|d| {
        d.delta_fixed_hits.is_some_and(|v| v != 0) || d.delta_percent_hits.is_some_and(|v| v != 0) || d.life_lose_percent.is_some_and(|v| v != 0)
    })
}

/// Whether an opcode 11 spell lasts (beta fix97: 0x48b2746): a duration value in `add` or
/// `percent` that is not zero, or a `Bonus` key — `SpellDef` keeps no bonus field, so the
/// parser leaves it in `extra`.
fn lasting_spell(c: &super::content::Content, s: u16) -> bool {
    c.spell(s as u32).is_some_and(|d| d.add.values().any(|&v| v != 0) || d.percent.values().any(|&v| v != 0) || d.extra.contains_key("Bonus"))
}

/// An instant pick of opcode 11 acts on one unit (the beta: 0x48b58d7). A `p-LifeLose` spell
/// acts on the `first` unit handled only. One that lasts too is first added until `until`
/// (0x48b2695), and with no slot free nothing at all happens. Then the unit is rebuilt (0x4908a8,
/// called by 0x48b2786), so the instant part counts from its present maximum; `max` is the
/// maximum its HP was last brought to. A garrison's unit or one of an army off the map (`keeps`)
/// keeps one hit point. Returns whether the spell acted.
#[allow(clippy::too_many_arguments)]
fn instant_acts(c: &super::content::Content, u: &mut Unit, s: u16, max: &mut i32, until: u64, now: u64, first: bool, keeps: bool) -> bool {
    let Some(d) = c.spell(s as u32) else { return false };
    if !first && d.life_lose_percent.is_some_and(|l| l != 0) {
        return false;
    }
    if lasting_spell(c, s) && !add_spell(&mut u.spells, s, now, until) {
        return false;
    }
    u.follow_max(c, *max);
    *max = u.max_hp(c);
    if u.hp > 0 {
        super::magic::instant_part(d, u, *max, now);
        if u.hp <= 0 && keeps {
            u.hp = 1;
            u.died_at = None;
        }
    }
    true
}

/// The hit-point move of the beta's opcode 23 (0x47a2633): the mana percent of the maximum,
/// rounded toward zero — `(max × mana + 50 × sign) / 100` — and a zero move becomes one
/// point in the mana's direction.
fn hp_percent_change(max: i32, mana: i64) -> i64 {
    let sign = mana.signum();
    let v = (max as i64 * mana + 50 * sign) / 100;
    if v == 0 {
        sign
    } else {
        v
    }
}

/// The new hit points of a unit at `old` after a move of `change` (the beta's opcode 23,
/// 0x47a2633): at or above the maximum it is full; at or below zero a corpse stays one,
/// `keeps_one` (the leader while another unit of the army lives; a garrison's or an off-map
/// army's unit) keeps one, and otherwise it dies.
fn hp_after_change(old: i32, change: i64, max: i32, keeps_one: bool) -> i32 {
    let new = old as i64 + change;
    if new >= max as i64 {
        max
    } else if new <= 0 {
        if old <= 0 || !keeps_one {
            0
        } else {
            1
        }
    } else {
        new as i32
    }
}

/// Search limit of the path to an AI army's scripted target.
const AI_TARGET_NODES: usize = 4000;

/// The HP a unit has after its type changes to one of maximum `new_max` (opcode 7 keeps the HP
/// number, 0xc27877–c28043). Unhurt (`hp` at its `old_max`) stays unhurt at the new maximum;
/// a wounded unit keeps its HP number, which at or above the new maximum counts as unhurt
/// (never above it). At least 1 HP.
fn hp_after_type_change(hp: i32, old_max: i32, new_max: i32) -> i32 {
    if hp >= old_max {
        new_max
    } else {
        hp.min(new_max).max(1)
    }
}

/// What the next map of a campaign starts with ([`Game::next_map`]): the hand-over of the
/// original (0x4b5b64). It holds all the old map could hand over; the **next** map's header
/// bytes choose what is taken ([`Game::apply_carry_over`], events.md §12). A field is `None`
/// in a hand-over saved before that (which read the old map's bytes).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NextMap {
    #[serde(default = "super::content::ExperimentalRules::before_the_rules_were_saved")]
    pub experimental: super::content::ExperimentalRules,
    /// The map to load: the scenario's next-map name; after an opcode 15 branch its leading
    /// "number-variant" (or the whole name) is the chosen `N-V` *(guess: the guide names maps
    /// "N-V …" and gives the next map as "0-0")*.
    pub name: String,
    pub branch: Option<(i16, i16)>,
    /// Header byte 0: the gold, which the next map's gold is set to.
    pub gold: Option<i32>,
    /// Gods' favour: the mana, byte 1 of the carry-over group (the next map's header bytes
    /// 0x110..0x116, saves-data.md §6; the gold is byte 0), set alike. Settled in
    /// docs/OPEN_QUESTIONS.md ("Mana carry-over is the header's byte 1").
    pub mana: Option<i32>,
    /// Fame carries over (no code reads it).
    pub fame: bool,
    /// The hero's whole unit record, which always replaces the next map's hero: type (an
    /// event-changed class stays), level, XP, HP (wounds stay), items, drain. Its spell slots
    /// are emptied.
    pub hero: Unit,
    /// Byte 3: on, the hero keeps his level and XP and his spell book replaces the next
    /// map's; off, he starts at level 1 with no XP and the next map's book.
    pub spells: Option<Vec<u16>>,
    /// Byte 4: the hero keeps his four worn items; off, his slots are emptied.
    pub hero_items: bool,
    /// Byte 5: the pack, which replaces the next map's.
    pub inventory: Option<crate::rules::pack::Pack>,
    /// Byte 6: the army after the hero, which replaces the next map's (its preset troops are
    /// lost); the dead are dropped there. Every unit's spell slots are emptied.
    pub army: Option<Vec<Unit>>,
    /// The flag string: it always carries over, as the next map's loading does not touch it
    /// (and the restart snapshot keeps it, 4b5ef8, 4b5ff8).
    pub flags: String,
    /// The hero's class (his preset on the next map) and name.
    pub class: HeroClass,
    pub hero_name: Option<String>,
    /// The hero's map figure ([`Game::hero_figure`]); `None`: his start class's.
    #[serde(default)]
    pub figure: Option<u8>,
    /// The journal's history (`rules::journal`, a Razdor extra), always carried: the next map
    /// is its next chapter. The quest journal itself is not (0x4b2204).
    pub journal: crate::rules::journal::History,
    /// The chronicle (`rules::chronicle`), carried the same way: the next map is its next chapter.
    #[serde(default)]
    pub chronicle: crate::rules::chronicle::Chronicle,
}

/// The name of branch (map, variant) for a next-map name such as "0-0 …".
pub fn branch_name(next: &str, (map, variant): (i16, i16)) -> String {
    let t = next.trim();
    let digits = |s: &str| s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let a = digits(t);
    if a > 0 && t[a..].starts_with('-') {
        let rest = &t[a + 1..];
        let b = digits(rest);
        if b > 0 {
            return format!("{map}-{variant}{}", &rest[b..]);
        }
    }
    format!("{map}-{variant}")
}

impl Game {
    /// After a scenario victory, the next campaign map (named by the scenario, or chosen by
    /// an opcode 15 branch) and what carries over to it (header 0x110). `None` before a
    /// victory or when the scenario names no next map.
    pub fn next_map(&self) -> Option<NextMap> {
        let engine = self.script()?;
        if !matches!(self.script_end(), Some(ScriptEnd::Victory(_))) {
            return None;
        }
        let branch = engine.campaign_branch();
        let name = match branch {
            Some(b) => branch_name(engine.next_map_name(), b),
            None if engine.next_map_name().trim().is_empty() => return None,
            None => engine.next_map_name().trim().to_string(),
        };
        Some(self.hand_over(name, branch))
    }

    /// All this game hands over to map `name`: the next map's header chooses what it takes.
    fn hand_over(&self, name: String, branch: Option<(i16, i16)>) -> NextMap {
        // Every unit of the army loses its lasting spells at the hand-over.
        let unspelled = |u: &Unit| Unit { spells: [None; SPELL_SLOTS], ..u.clone() };
        NextMap {
            experimental: self.experimental,
            name,
            branch,
            gold: Some(self.gold),
            mana: Some(self.mana),
            fame: true,
            hero: unspelled(self.hero()),
            spells: Some(self.spells.clone()),
            hero_items: true,
            inventory: Some(self.pack.clone()),
            army: Some(self.squad.iter().skip(1).map(unspelled).collect()),
            flags: self.script().map(|e| e.flag_string()).unwrap_or_default(),
            class: match self.archetype {
                2 => HeroClass::Archmage,
                3 => HeroClass::Ranger,
                _ => HeroClass::Knight,
            },
            hero_name: self.hero_name.clone(),
            figure: self.hero_figure,
            journal: self.journal.clone(),
            chronicle: self.chronicle.with_texts(|id, asked| super::chronicle_text::event_text(self, id, asked)),
        }
    }

    /// The next map of a campaign, started with what the last one carries over
    /// ([`Game::apply_carry_over`]) before its opening events run: they may look for the
    /// carried army (РК2 checks the herald at once) or the last map's flags.
    pub fn from_campaign(content: std::sync::Arc<crate::rules::content::Content>, scenario: &crate::dt::dtm::Scenario, prev: &NextMap) -> Game {
        let content = std::sync::Arc::new(content.with_experimental(prev.experimental));
        let mut g = Game::unstarted(content, scenario, prev.class);
        g.apply_carry_over(prev);
        g.carried = Some(Box::new(prev.clone()));
        g.start_script();
        g
    }

    /// "Рестарт" (0x4b5ff8): the map of this game loaded again and its restart snapshot put
    /// back: the class, the hero's army, gold, mana, book, pack and flags as the map began.
    /// On a campaign map that is what the previous map carried over, not the map's own
    /// preset; on a map started as a new game, the preset of the class it started with.
    pub fn restart(&self, content: std::sync::Arc<crate::rules::content::Content>, scenario: &crate::dt::dtm::Scenario) -> Game {
        let content = std::sync::Arc::new(content.with_experimental(self.experimental));
        let mut g = match &self.carried {
            Some(prev) => Game::from_campaign(content, scenario, prev),
            None => {
                let mut g = Game::from_scenario(content, scenario, self.start_class());
                g.hero_name.clone_from(&self.hero_name);
                g
            }
        };
        g.origin.clone_from(&self.origin);
        g.campaign.clone_from(&self.campaign);
        g.map_bytes.clone_from(&self.map_bytes);
        g
    }

    /// Squad member `k` gains `xp` outside battle; a new level is reported on the map.
    fn unit_gains(&mut self, k: usize, xp: i64) {
        let c = self.content.clone();
        let Some(u) = self.squad.get_mut(k) else { return };
        if u.gain_xp(&c, xp.clamp(0, i32::MAX as i64) as i32) > 0 {
            let level = u.level;
            self.effect_events.push(Event::LevelUp(k, level));
            self.chronicle_level_up(k, level);
            self.auto_promote_unit(k);
        }
    }

    /// The beta's opcode 13 negative mana on the units (0xc27fc3): the XP takes it off and
    /// may go below zero. With levels, while the XP stays below zero and the unit is above
    /// level 1, the level drops one at a time and the need of the new lower level to rise
    /// goes back into the XP (0xc27fc3..0xc27fe7). Level 1 here is the exe's level 0: the
    /// map file and the unit record number the first level 0 (+0x10, difftest's state) and
    /// the load lifts it to 1 (`troop_unit_stats`). A need of 0 or less gives nothing back, the
    /// level is lost all the same (0xc27fe2). The stats follow the new level only where it
    /// changed.
    fn take_unit_xp(&mut self, holder: Holder, unit: Option<u8>, taken: i64, levels: bool) {
        let c = self.content.clone();
        let pick = |k: usize| unit.is_none_or(|n| n as usize == k);
        // The sum, kept within the record's range.
        let sum = |xp: i32| (xp as i64 + taken).clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        if holder == Holder::Player {
            for (_, u) in self.squad.iter_mut().enumerate().filter(|(k, _)| pick(*k)) {
                let (before, was) = (u.max_hp(&c), u.level);
                u.xp = sum(u.xp);
                if levels {
                    while u.xp < 0 && u.level > 1 {
                        u.level -= 1;
                        u.xp = u.xp.saturating_add(c.xp_to_next(u.def, u.level).max(0));
                    }
                }
                if u.level != was {
                    u.follow_max(&c, before);
                }
            }
        } else if let Some(troops) = self.troops_of(holder) {
            for (_, t) in troops.iter_mut().enumerate().filter(|(k, _)| pick(*k)) {
                let (before, was) = (super::ai::troop_hp(&c, t), t.level);
                t.xp = sum(t.xp);
                if levels {
                    while t.xp < 0 && t.level > 1 {
                        t.level -= 1;
                        t.xp = t.xp.saturating_add(c.xp_to_next(t.unit, t.level).max(0));
                    }
                }
                // The troop's rebuild as a gain's is (ai.rs keeps `follow_rebuild` private).
                if t.level != was && t.alive() {
                    let new_max = troop_max_hp(&c, t);
                    let hp = crate::rules::units::follow_max(before.0, &mut t.carry, before.1, new_max);
                    t.hurt = (new_max - hp).max(0);
                }
            }
        }
    }

    /// Starts this (next) campaign map with what `prev` carries over (0x4b5b64): the old
    /// hero's whole record replaces the new hero; then, by the header bytes, the gold and mana
    /// are set to the old amounts; without byte 3 the hero is back to level 1 with no XP
    /// (with it his book replaces this map's); without byte 4 his worn slots are emptied; the
    /// old pack and the old army replace this map's (the army paid as of now, its dead
    /// dropped). The flags always carry over.
    pub fn apply_carry_over(&mut self, prev: &NextMap) {
        self.experimental = prev.experimental;
        self.content = std::sync::Arc::new(self.content.with_experimental(prev.experimental));
        let c = self.content.clone();
        let now = self.clock.total_minutes() as u64;
        // This (the next) map's header bytes say what is taken (0x4b5b64 reads the map it
        // has just loaded): РК4 takes neither the pack nor the army of РК3.
        let carry = self.script.as_ref().map_or([1; 7], |e| e.carry_over()).map(|b| b != 0);
        let gold = prev.gold.filter(|_| carry[0]);
        let mana = prev.mana.filter(|_| carry[1]);
        let spells = prev.spells.as_ref().filter(|_| carry[3]);
        let hero_items = prev.hero_items && carry[4];
        let inventory = prev.inventory.as_ref().filter(|_| carry[5]);
        let army = prev.army.as_ref().filter(|_| carry[6]);
        if let Some(engine) = self.script.as_mut() {
            engine.set_flag_string(&prev.flags);
        }
        if prev.hero_name.is_some() {
            self.hero_name = prev.hero_name.clone();
        }
        // The hero's figure goes with his record *(guess: the original copies the whole record,
        // figure byte included)*.
        self.hero_figure = prev.figure;
        self.journal = prev.journal.clone();
        self.journal.next_chapter();
        let title = self.world.title.clone();
        self.journal.name_chapter(&title);
        self.chronicle = prev.chronicle.clone();
        self.chronicle.next_chapter(&title, now);
        let slot = self.squad[0].slot;
        let mut hero = prev.hero.clone();
        if c.try_unit(hero.def).is_none() {
            hero.def = self.squad[0].def;
        }
        // With the old army he keeps his place among it; else he leads this map's preset.
        if army.is_none() {
            hero.slot = slot;
        }
        self.squad[0] = hero;
        if let Some(g) = gold {
            self.gold = g;
        }
        if let Some(m) = mana {
            self.mana = m;
        }
        match spells {
            Some(book) => self.spells = book.clone(),
            None => (self.squad[0].level, self.squad[0].xp) = (1, 0),
        }
        if !hero_items {
            self.squad[0].items = [None; crate::rules::items::MAX_SLOTS];
        }
        if let Some(pack) = inventory {
            self.pack = pack.clone();
        }
        if let Some(army) = army {
            self.squad.truncate(1);
            for u in army.iter().filter(|u| u.alive()) {
                let mut u = u.clone();
                u.unpaid = false;
                u.last_paid = now;
                self.squad.push(u);
            }
        }
        // His wounds stay; HP above what his record now gives him (back at level 1, his
        // items gone) is cut to it *(guess: the hand-over is not traced for it)*.
        let max = self.squad[0].max_hp(&c);
        self.squad[0].hp = self.squad[0].hp.min(max);
        // «Автоматическая прокачка» (Razdor's): the carried-over units that are ready for a
        // promotion take it at once, before the map's opening events run.
        self.auto_promote_squad();
    }

    /// The troops of an AI army (on the map or waiting) or of a building's garrison.
    /// The unit's type becomes `id` and its HP follows [`hp_after_type_change`] (opcode 7's
    /// rule). Shared by opcode 7 and opcode 12 (the named character's type): both write only
    /// the unit's type, never its HP (events.md, opcodes 7 and 12).
    fn retype_unit(&mut self, holder: Holder, unit: u8, id: UnitId) {
        let c = self.content.clone();
        if holder == Holder::Player {
            if let Some(u) = self.squad.get_mut(unit as usize) {
                let old_max = u.max_hp(&c);
                u.def = id;
                if u.alive() {
                    u.hp = hp_after_type_change(u.hp, old_max, u.max_hp(&c));
                }
            }
        } else if let Some(t) = self.troops_of(holder).and_then(|t| t.get_mut(unit as usize)) {
            // A troop records the HP it lacks (`hurt`), so its HP is its maximum minus that.
            let old_max = troop_max_hp(&c, t);
            let hp = old_max - t.hurt;
            t.unit = id;
            if t.alive() {
                let new_max = troop_max_hp(&c, t);
                t.hurt = new_max - hp_after_type_change(hp, old_max, new_max);
            }
        }
    }

    fn troops_of(&mut self, holder: Holder) -> Option<&mut Vec<Troop>> {
        match holder {
            Holder::Army(a) => self.army_mut(a).map(|a| &mut a.troops),
            Holder::Building(b) => self.world.locations.iter_mut().find(|l| l.id == b).map(|l| &mut l.garrison),
            Holder::Player => None,
        }
    }

    /// Settles the dead as after a battle (0x4c50ec): the player's dead lose their spells and
    /// their death is recorded — the leader's is not (his fall is the game's end); an army on
    /// the map with nobody left is removed as a beaten one. A garrison's dead stay.
    fn settle_dead(&mut self, holder: Holder, now: u64) {
        match holder {
            Holder::Player => {
                for u in self.squad.iter_mut().filter(|u| !u.alive()) {
                    u.spells = Default::default();
                }
                for u in self.squad.iter_mut().skip(1) {
                    if u.hp <= 0 && u.died_at.is_none() {
                        u.hp = 0;
                        u.died_at = Some(now);
                        u.unpaid = false;
                    }
                }
            }
            Holder::Army(a) => {
                if let Some(i) = self.army_index(a) {
                    let troops = &self.world.armies[i].troops;
                    if !troops.is_empty() && troops.iter().all(|t| !t.alive()) {
                        self.army_beaten(i, super::ai::Beaten::ByPlayer);
                    }
                }
            }
            Holder::Building(_) => {}
        }
    }
}

impl Game {
    /// The unit's strength for the placement: its tactical strength with no building defence.
    fn strength_of(&self, u: &Unit) -> i64 {
        super::experience::tactical(&self.content, u.def, &u.stats(&self.content), 0) as i64
    }

    /// Where a joining unit goes under `arrange_new_units`, or None (the caller keeps the
    /// original's cell). It never moves an existing unit. A weak unit (strength under half
    /// the median of the living squad, itself included) takes a reserve cell first; then a
    /// warrior takes the front, else the back, and each falls back to the reserve, then the
    /// other fighting row.
    fn arranged_join_slot(&self, u: &Unit, taken: &[Slot]) -> Option<Slot> {
        let stats = u.stats(&self.content);
        let s = self.strength_of(u);
        let mut strengths: Vec<i64> = self.squad.iter().filter(|x| x.alive()).map(|x| self.strength_of(x)).collect();
        strengths.push(s);
        let mut order = Vec::with_capacity(4);
        if is_weak(s, &strengths) {
            order.push(Row::Reserve);
        }
        if super::battle::is_warrior(&stats) {
            order.extend([Row::Front, Row::Reserve, Row::Back]);
        } else {
            order.extend([Row::Back, Row::Reserve, Row::Front]);
        }
        order.into_iter().find_map(|row| self.content.formation.free_in_row(taken, row))
    }
}

/// True when `s` is under half the median of `strengths` (the mean of the two middle values
/// of an even count), in whole numbers: `4 * s < low + high` of the sorted middle pair.
fn is_weak(s: i64, strengths: &[i64]) -> bool {
    let mut v = strengths.to_vec();
    v.sort_unstable();
    let n = v.len();
    if n == 0 {
        return false;
    }
    4 * s < v[(n - 1) / 2] + v[n / 2]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::events::Answer;
    use crate::dt::dtm::{BuildingType, Event as DtEvent, Scenario, Surface};
    use crate::rules::content::HeroClass;
    use crate::rules::ships::Ship;
    use crate::rules::world::testkit::*;
    use std::sync::Arc;

    const DAY: u16 = 1440;

    /// A once-event of `kind`, open all day every day.
    /// The opening events drained and every window read (OK), the scan going on after each.
    fn read(g: &mut Game) -> Vec<Event> {
        let mut events = g.drain_events();
        while g.script().is_some_and(|s| s.holds_window()) {
            events.extend(g.event_window_closed());
        }
        events
    }

    fn ev(kind: EventKind) -> DtEvent {
        DtEvent { kind: kind as u8, repeat: DAY, duration: DAY, once: 1, message: "m".into(), title: "t".into(), ..DtEvent::default() }
    }

    fn world(events: Vec<DtEvent>) -> Scenario {
        let mut s = scenario(16, 12);
        s.header.heroes[0] = hero(2, 2, 100, &[troop(4, 0, 1)]);
        s.events = events;
        s
    }

    fn point(id: u8, x: u16, y: u16, radius: u8) -> crate::dt::dtm::Point {
        crate::dt::dtm::Point {
            x,
            y,
            id,
            model: 9,
            serial: id as u16,
            event_slots: [0; 10],
            priorities: [0; 4],
            active_duration: 0,
            radius,
            event_count: 0,
            active: 0,
            unknown_41: [0; 58],
        }
    }

    fn start(s: &Scenario) -> Game {
        Game::from_scenario(Arc::new(content()), s, HeroClass::Knight)
    }

    /// A game on `build`'s rules: the content's options set to it, as the install's exe decides.
    fn start_on(build: Build, s: &Scenario) -> Game {
        let mut c = content();
        c.options.build = build;
        c.options.drain_rule = build.drain_rule();
        Game::from_scenario(Arc::new(c), s, HeroClass::Knight)
    }

    /// A 10×10 grass map with the knight at (2, 2) and two militia, for the chronicle's tests.
    fn chronicle_map() -> Scenario {
        let mut s = crate::rules::world::testkit::scenario(10, 10);
        s.header.heroes[0] = crate::rules::world::testkit::hero(2, 2, 1000, &[crate::rules::world::testkit::troop(4, 0, 2)]);
        s
    }

    fn fired(events: &[Event]) -> Vec<EventId> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Script(EventOutcome::Fired { event, .. }) => Some(*event),
                _ => None,
            })
            .collect()
    }

    fn walk(g: &mut Game) -> Vec<Event> {
        let mut events = Vec::new();
        for _ in 0..10_000 {
            if !g.moving() {
                break;
            }
            events.extend(g.tick(0.05));
        }
        events
    }

    #[test]
    fn an_event_casts_its_spell_on_the_army_through_the_world_spell_path() {
        use crate::rules::content::{testkit as ck, Content, Stat, StatMods};
        let mut e = ev(EventKind::Global);
        e.results.cast_spell = 1;
        let s = world(vec![e]);
        let base = content();
        // Spell 1: +10 hits at once, +2 initiative for 5 hours.
        let spell = crate::rules::content::SpellDef { time_work: Some(5), add: StatMods::from([(Stat::Initiative, 2)]), ..ck::spell(1, 0) };
        let c = Content::new(base.units.clone(), base.items.clone(), vec![spell], base.options.clone(), base.formation);
        let mut g = Game::from_scenario(Arc::new(c), &s, HeroClass::Knight);
        let now = g.clock.total_minutes() as u64;
        // The spell is cast at the window's OK (0x4ab1ec), so the window is read first.
        assert_eq!(fired(&read(&mut g)), vec![1]);
        // An event's spell lasts TimeWork × 10 (5 h → 50 h).
        assert_eq!(g.active_spells(), vec![SpellSlot { spell: 1, until: now + 50 * 60 }]);
        let plain = crate::rules::units::Stats::of_level(&g.content, g.squad[1].def, g.squad[1].level)[Stat::Initiative];
        assert_eq!(g.squad[1].stats(&g.content)[Stat::Initiative], plain + 2);
        g.wait(5);
        assert_eq!(g.active_spells().len(), 1, "longer than a cast of it");
        g.wait(45);
        assert!(g.active_spells().is_empty());
    }

    #[test]
    fn army_strength_counts_the_dead_as_the_original() {
        let s = world(vec![]);
        let mut g = start(&s);
        let c = g.content.clone();
        let all: i64 = g.squad.iter().map(|u| u.tactical(&c, 0) as i64).sum();
        assert_eq!(g.army_strength(), all);
        // A dead unit's value is added before its HP is tested (0x4a182b).
        g.squad[1].hp = 0;
        assert_eq!(g.army_strength(), all);
    }

    #[test]
    fn opening_events_change_the_game() {
        let mut e = ev(EventKind::Global);
        let r = &mut e.results;
        (r.gold, r.mana, r.experience) = (50, 7, 10);
        r.units_add = [5, 0, 0, 0];
        r.artifacts_add = [7, 0, 0, 0];
        r.activate_armies = [3, 0];
        r.spells_learned = [4, 0, 0, 0];
        let mut s = world(vec![e]);
        let mut sleeper = army(3, 10, 8, -2, &[troop(4, 0, 2)]);
        sleeper.inactive = 1;
        s.armies = vec![sleeper];
        let mut g = start(&s);
        let events = g.drain_events();
        assert_eq!(fired(&events), vec![1]);
        assert!(events.iter().any(Event::needs_reading));
        // The dialog-time results (units, artefacts, spells) are there when the window opens; the
        // gold, the mana and the army's activation wait for its OK (0x4ab1ec).
        assert_eq!((g.gold, g.mana), (100, 0));
        assert_eq!(g.squad.len(), 3, "hero, the preset's unit and the one the event adds");
        assert!(g.squad[2].from_event && g.squad[2].def == UnitId(5));
        assert_eq!(g.pack, vec![ItemId(7)]);
        assert_eq!(g.spells, vec![4]);
        assert!(g.world.inactive.iter().any(|a| a.id == 3));
        read(&mut g);
        assert_eq!((g.gold, g.mana), (150, 7));
        assert!(g.world.armies.iter().any(|a| a.id == 3) && g.world.inactive.is_empty());
        assert!(g.drain_events().is_empty());
    }

    #[test]
    fn an_activated_army_comes_in_its_place_alive_paid_and_with_wander_points() {
        // 0x4969b8: its units revived and paid, no path, its home under it its own, its pairs
        // dirty, four wander points drawn; it acts in its index order among the armies.
        let mut s = world(Vec::new());
        let mut home = building(BuildingType::Village, 10, 8, (1, 1));
        home.faction = 2;
        s.buildings = vec![home];
        let mut sleeper = army(3, 10, 8, -2, &[troop(4, 0, 2)]);
        sleeper.inactive = 1;
        sleeper.home_building = 1;
        s.armies = vec![army(1, 2, 9, 0, &[troop(4, 0, 1)]), sleeper, army(5, 14, 2, 0, &[troop(4, 0, 1)])];
        let mut g = start(&s);
        read(&mut g);
        let k = g.world.inactive.iter().position(|a| a.id == 3).unwrap();
        g.world.inactive[k].troops[0].died_at = Some(1);
        g.world.inactive[k].troops[0].hurt = 5;
        g.world.inactive[k].troops[1].unpaid = true;
        g.world.armies[0].mind.clean.insert(3);
        let draws = g.rng.clone();
        EventWorld::activate_army(&mut g, 3);
        assert_eq!(g.world.armies.iter().map(|a| a.id).collect::<Vec<_>>(), [1, 3, 5]);
        let a = &g.world.armies[1];
        assert!(a.troops.iter().all(|t| t.alive() && t.hurt == 0 && !t.unpaid));
        assert!(a.mind.no_path && a.mind.free_step && a.mind.standing == Some(0), "no path, its first step free");
        assert_ne!(a.mind.wander, [(0, 0); 4]);
        assert_ne!(g.rng.state(), draws.state(), "the wander points drawn");
        assert!(!g.world.armies[0].mind.clean.contains(&3), "its pairs dirty");
        assert_eq!(g.world.locations[0].owner, crate::rules::world::Owner::Army(3));
    }

    /// Picture 202 (0x4a8ae8, 0x68dc90): the leader of the army of the last contact. The later
    /// contact replaces it; the army's first unit is the leader.
    #[test]
    fn picture_202_is_the_leader_of_the_last_met_army() {
        let mut s = world(Vec::new());
        s.armies = vec![army(3, 10, 8, -2, &[troop(4, 0, 2)]), army(5, 14, 2, 0, &[troop(5, 0, 2)])];
        let mut g = start(&s);
        assert_eq!(g.last_met_leader(), None, "no contact yet");
        g.meet_as(Event::Met(0), &mut Vec::new(), false);
        assert_eq!(g.last_met_leader(), Some(UnitId(4)));
        g.meet_as(Event::Met(1), &mut Vec::new(), false);
        assert_eq!(g.last_met_leader(), Some(UnitId(5)), "the newer contact");
    }

    #[test]
    fn an_event_brings_back_a_beaten_army_and_stops_one_from_respawning() {
        // 0x4969b8 brings back any army off the map, a destroyed one too (its marks cleared);
        // 0x496900 on a destroyed army clears that flag, so it never respawns by itself.
        let mut s = world(Vec::new());
        s.armies = vec![army(3, 10, 8, -2, &[troop(4, 0, 2)])];
        let mut g = start(&s);
        Game::army_beaten(&mut g, 0, crate::rules::ai::Beaten::ByAi);
        assert!(EventWorld::army_beaten(&g, 3) && g.world.armies.is_empty(), "no home: it stays destroyed");
        EventWorld::activate_army(&mut g, 3);
        assert!(g.world.armies.iter().any(|a| a.id == 3) && g.world.respawns.is_empty());
        assert!(!EventWorld::army_beaten(&g, 3), "its mark cleared");
        Game::army_beaten(&mut g, 0, crate::rules::ai::Beaten::ByPlayer);
        g.world.respawns[0].due = 0.0;
        EventWorld::deactivate_army(&mut g, 3);
        assert!(g.world.respawns.is_empty() && g.world.inactive.iter().any(|a| a.id == 3));
        assert!(EventWorld::player_defeated(&g, 3), "the mark stays");
    }

    #[test]
    fn an_events_spell_lands_after_its_other_results() {
        // 0x4ab1ec queues the spell with the results and casts it in the event's finish: the
        // unit the event adds holds it too.
        use crate::rules::content::{testkit as ck, Content};
        let mut e = ev(EventKind::Global);
        e.results.cast_spell = 1;
        e.results.units_add[0] = 4;
        let s = world(vec![e]);
        let base = content();
        let spell = crate::rules::content::SpellDef { time_work: Some(5), ..ck::spell(1, 0) };
        let c = Content::new(base.units.clone(), base.items.clone(), vec![spell], base.options.clone(), base.formation);
        let mut g = Game::from_scenario(Arc::new(c), &s, HeroClass::Knight);
        assert_eq!(fired(&g.drain_events()), vec![1]);
        // The spell is cast at the window's OK; the unit joined when the window opened.
        read(&mut g);
        let added = g.squad.last().unwrap();
        assert!(added.from_event && added.spells[0].is_some_and(|x| x.spell == 1), "{:?}", added.spells);
    }

    #[test]
    fn an_event_that_fires_during_a_cast_lands_the_spell_at_once() {
        // 0x4ae4f2: an event fired by the scan of a casting step pops the wait off the
        // queue, and the spell lands at once: after 1 h here, not after the 4 h of its cast.
        use crate::rules::content::{testkit as ck, Content, SpellDef};
        use crate::rules::magic::{CastOutcome, CastTarget};
        let mut e = ev(EventKind::Global);
        e.start_time = 624_354_300 + 60;
        let s = world(vec![e]);
        let base = content();
        let heal = SpellDef { time_cast: Some(4), cost_mana: 10, delta_fixed_hits: Some(10), ..ck::spell(1, 0) };
        let c = Content::new(base.units.clone(), base.items.clone(), vec![heal], base.options.clone(), base.formation);
        let mut g = Game::from_scenario(Arc::new(c), &s, HeroClass::Knight);
        read(&mut g);
        (g.mana, g.spells) = (100, vec![1]);
        g.squad[1].hp = 5;
        let t0 = g.clock.total_minutes();
        let cast = g.cast(1, CastTarget::Own).unwrap();
        assert_eq!(fired(&cast.events), vec![1]);
        assert_eq!(cast.outcome, CastOutcome::Done { hits: 10, killed: 0, destroyed: false });
        assert_eq!((g.clock.total_minutes() - t0, g.mana, g.squad[1].hp), (60.0, 90, 15));
    }

    #[test]
    fn a_silent_event_during_a_cast_leaves_the_reading_to_its_end() {
        // 0x4abfbc, 0x4a7b80: a silent event (no message, no window) fires and finishes inside
        // the scan, which goes on and returns 0; only a window ends the casting wait
        // (0x4ae4e9–0x4ae4f0). So the 4 h spell lands after all of them, not after 1 h.
        use crate::rules::content::{testkit as ck, Content, SpellDef};
        use crate::rules::magic::{CastOutcome, CastTarget};
        let mut e = ev(EventKind::Global);
        e.start_time = 624_354_300 + 60;
        e.message = String::new();
        let s = world(vec![e]);
        let base = content();
        let heal = SpellDef { time_cast: Some(4), cost_mana: 10, delta_fixed_hits: Some(10), ..ck::spell(1, 0) };
        let c = Content::new(base.units.clone(), base.items.clone(), vec![heal], base.options.clone(), base.formation);
        let mut g = Game::from_scenario(Arc::new(c), &s, HeroClass::Knight);
        read(&mut g);
        (g.mana, g.spells) = (100, vec![1]);
        g.squad[1].hp = 5;
        let t0 = g.clock.total_minutes();
        let cast = g.cast(1, CastTarget::Own).unwrap();
        assert_eq!(fired(&cast.events), vec![1]);
        assert_eq!(cast.outcome, CastOutcome::Done { hits: 10, killed: 0, destroyed: false });
        assert_eq!((g.clock.total_minutes() - t0, g.mana, g.squad[1].hp), (240.0, 90, 15));
    }

    #[test]
    fn a_silent_event_during_a_real_time_cast_leaves_the_reading_to_its_end() {
        // The same through the UI's path (`begin_cast` then `tick`, as the wait ticks play):
        // the silent event fires on a tick and the reading goes on to its 4 h end (0x4ae4e9).
        use crate::rules::content::{testkit as ck, Content, SpellDef};
        use crate::rules::magic::{CastOutcome, CastTarget};
        let mut e = ev(EventKind::Global);
        e.start_time = 624_354_300 + 60;
        e.message = String::new();
        let s = world(vec![e]);
        let base = content();
        let heal = SpellDef { time_cast: Some(4), cost_mana: 10, delta_fixed_hits: Some(10), ..ck::spell(1, 0) };
        let c = Content::new(base.units.clone(), base.items.clone(), vec![heal], base.options.clone(), base.formation);
        let mut g = Game::from_scenario(Arc::new(c), &s, HeroClass::Knight);
        read(&mut g);
        (g.mana, g.spells) = (100, vec![1]);
        g.squad[1].hp = 5;
        let t0 = g.clock.total_minutes();
        assert_eq!(g.begin_cast(1, CastTarget::Own), Ok(None));
        let mut events = Vec::new();
        for _ in 0..10_000 {
            events.extend(g.tick(0.05));
            if g.reading().is_none() {
                break;
            }
        }
        assert!(g.reading().is_none(), "the reading ends");
        assert_eq!(fired(&events), vec![1], "the silent event fired during the reading");
        let done = CastOutcome::Done { hits: 10, killed: 0, destroyed: false };
        assert!(events.contains(&Event::SpellCast { spell: 1, target: CastTarget::Own, outcome: done }), "{events:?}");
        assert_eq!((g.clock.total_minutes() - t0, g.mana, g.squad[1].hp), (240.0, 90, 15));
    }

    #[test]
    fn a_window_event_during_a_real_time_cast_lands_the_spell_at_once() {
        // The same through the UI's path (`begin_cast` then `tick`, as the wait ticks play):
        // an event that opens its window during the reading ends the wait, and the spell lands
        // at once, after 1 h here, not after its 4 h (0x4ae4e9–0x4ae4f0, 0x4ae4f2).
        use crate::rules::content::{testkit as ck, Content, SpellDef};
        use crate::rules::magic::{CastOutcome, CastTarget};
        let mut e = ev(EventKind::Global);
        e.start_time = 624_354_300 + 60;
        let s = world(vec![e]);
        let base = content();
        let heal = SpellDef { time_cast: Some(4), cost_mana: 10, delta_fixed_hits: Some(10), ..ck::spell(1, 0) };
        let c = Content::new(base.units.clone(), base.items.clone(), vec![heal], base.options.clone(), base.formation);
        let mut g = Game::from_scenario(Arc::new(c), &s, HeroClass::Knight);
        read(&mut g);
        (g.mana, g.spells) = (100, vec![1]);
        g.squad[1].hp = 5;
        let t0 = g.clock.total_minutes();
        assert_eq!(g.begin_cast(1, CastTarget::Own), Ok(None));
        let mut events = Vec::new();
        for _ in 0..10_000 {
            events.extend(g.tick(0.05));
            if g.reading().is_none() {
                break;
            }
        }
        assert!(g.reading().is_none(), "the reading ends");
        assert_eq!(fired(&events), vec![1], "the window event fired during the reading");
        let done = CastOutcome::Done { hits: 10, killed: 0, destroyed: false };
        assert!(events.contains(&Event::SpellCast { spell: 1, target: CastTarget::Own, outcome: done }), "{events:?}");
        assert_eq!((g.clock.total_minutes() - t0, g.mana, g.squad[1].hp), (60.0, 90, 15));
    }

    #[test]
    fn an_event_teaches_spells_past_the_15th() {
        // 0x49c144 has no limit; the 16th is known and castable in Razdor (`rules::magic`).
        use crate::rules::events::EventWorld;
        let mut g = start(&world(vec![]));
        g.spells = (20..35).collect();
        EventWorld::learn_spell(&mut g, 3);
        assert_eq!(g.spells.len(), 16);
        EventWorld::learn_spell(&mut g, 3);
        assert_eq!(g.spells.len(), 16, "known: not added twice");
    }

    #[test]
    fn events_take_units_and_items_and_armies_away() {
        let mut give = ev(EventKind::Global);
        (give.results.units_add, give.results.units_add_named) = ([5, 4, 0, 0], [1, 0, 0, 0]);
        give.results.artifacts_add = [7, 0, 0, 0];
        let mut take = ev(EventKind::Global);
        take.start_time = 624_354_300 + 60;
        // 0xFE: the last unnamed event unit (not the Aide); then the Aide by his name.
        (take.results.units_remove, take.results.units_remove_named) = ([0xFE, 9, 0, 0], [0, 1, 0, 0]);
        take.results.removed_units_to_army = 2;
        take.results.artifacts_remove = [7, 0, 0, 0];
        take.results.deactivate_army = 2;
        let mut s = world(vec![give, take]);
        s.named_characters = vec![crate::dt::dtm::NamedCharacter { unit: 5, name: "Aide".into() }];
        s.armies = vec![army(2, 12, 10, 1, &[troop(4, 0, 1)])];
        let mut g = start(&s);
        read(&mut g);
        assert_eq!(g.unit_label(&g.squad[2]), "Aide");
        assert_eq!(g.squad.len(), 4);
        g.wait(1);
        assert_eq!(g.squad.len(), 2, "the units the event added leave again");
        assert!(g.pack.is_empty());
        // The army is deactivated at the window's OK.
        assert!(!g.world.armies.is_empty());
        read(&mut g);
        assert!(g.world.armies.is_empty());
        let a = &g.world.inactive[0];
        assert_eq!((a.id, a.troops[0].named), (2, 1), "it joined army 2, now waiting");
        assert_eq!(a.troops.iter().map(|t| t.unit).collect::<Vec<_>>(), [UnitId(5), UnitId(4), UnitId(4)], "the named one leads it");
        let faction = a.faction;
        let units = g.faction_units(faction);
        assert!(units.iter().any(|u| u[0].named == 1), "the character is with the faction's army: {units:?}");
    }

    /// A unit removed with no army to go to loses its worn items with its record: the pack
    /// gains none (0x496310; the units-removed loop of 0x4a8e66 and 0x4a8fe5 has no pack write
    /// when no army is given). Given to an army, it keeps its whole record and leads that army
    /// when the slot names a character, even an unnamed unit (type 255 under a named slot).
    #[test]
    fn a_removed_unit_with_no_army_takes_its_worn_items_with_it_and_leads_by_the_slot_name() {
        let mut s = world(vec![]);
        s.armies = vec![army(2, 12, 10, 1, &[troop(4, 0, 1)])];
        let mut g = start(&s);
        read(&mut g);
        g.squad[1].items[0] = Some(ItemId(7));
        g.squad[1].items[1] = Some(ItemId(8));
        g.squad[1].personal = 0;
        EventWorld::remove_unit(&mut g, 1, false, None);
        assert_eq!(g.pack.count(), 0, "the worn items leave with the record; the pack gains none (0x496310)");
        assert!(!g.pack.contains(ItemId(7)) && !g.pack.contains(ItemId(8)));
        let c = g.content.clone();
        let taken: Vec<_> = g.squad.iter().map(|u| u.slot).collect();
        let mut u = Unit::new(&c, UnitId(5), c.formation.new_unit_slot(&taken).unwrap());
        u.named = 0;
        g.squad.push(u);
        let last = g.squad.len() - 1;
        EventWorld::remove_unit(&mut g, last, true, Some(2));
        let a = g.world.armies.iter().find(|a| a.id == 2).unwrap();
        assert_eq!(a.troops.iter().map(|t| t.unit).collect::<Vec<_>>(), [UnitId(5), UnitId(4)], "it leads");

        // A personal item leaves with its unit, to army 2: the troop keeps it, the pack does not get it.
        let c = g.content.clone();
        let taken: Vec<_> = g.squad.iter().map(|u| u.slot).collect();
        let mut p = Unit::new(&c, UnitId(5), c.formation.new_unit_slot(&taken).unwrap());
        p.personal = 1;
        p.items[0] = Some(ItemId(9));
        g.squad.push(p);
        let last = g.squad.len() - 1;
        EventWorld::remove_unit(&mut g, last, false, Some(2));
        assert!(!g.pack.contains(ItemId(9)), "a personal item does not go to the pack");
        let a = g.world.armies.iter().find(|a| a.id == 2).unwrap();
        assert!(a.troops.iter().any(|t| t.unit == UnitId(5) && t.worn.contains(&Some(ItemId(9)))), "the personal item travels with its record");
    }

    /// A unit sent to an army that exists keeps its worn items with its record (0x496310); one
    /// that just leaves takes them with it (no pack write, as the original). A `to_army` that is
    /// not there counts as no army.
    #[test]
    fn a_unit_sent_to_an_army_keeps_its_worn_items_and_one_that_leaves_takes_them_with_it() {
        let mut s = world(vec![]);
        s.armies = vec![army(2, 12, 10, 1, &[troop(4, 0, 1)])];
        let mut g = start(&s);
        read(&mut g);
        let c = g.content.clone();
        // A unit of type 5 with `item` worn; returns its index in the squad.
        let add = |g: &mut Game, item: u32| {
            let taken: Vec<_> = g.squad.iter().map(|u| u.slot).collect();
            let mut u = Unit::new(&c, UnitId(5), c.formation.new_unit_slot(&taken).unwrap());
            u.personal = 0;
            u.items[0] = Some(ItemId(item));
            g.squad.push(u);
            g.squad.len() - 1
        };

        let sent = add(&mut g, 7);
        EventWorld::remove_unit(&mut g, sent, false, Some(2));
        assert!(!g.pack.contains(ItemId(7)), "sent to an army, the item stays with its unit");
        let a = g.world.armies.iter().find(|a| a.id == 2).unwrap();
        assert!(a.troops.iter().any(|t| t.unit == UnitId(5) && t.worn.contains(&Some(ItemId(7)))), "the troop keeps the item: {:?}", a.troops);

        let left = add(&mut g, 8);
        EventWorld::remove_unit(&mut g, left, false, None);
        assert!(!g.pack.contains(ItemId(8)), "with no army to go to, the item leaves with its record (0x496310)");

        let gone = add(&mut g, 9);
        EventWorld::remove_unit(&mut g, gone, false, Some(77));
        assert!(!g.pack.contains(ItemId(9)), "an army that does not exist counts as no army");
    }

    /// A named unit that leaves with no army is gone with its worn items: the original keeps no
    /// record of it (0x496310 deletes it), so a unit added back later by an event (0x4a8fe5, a
    /// fresh unit, wage kind 3) comes back bare, and the pack never gained the items.
    #[test]
    fn a_named_unit_that_leaves_with_no_army_does_not_come_back_wearing_its_items() {
        let mut s = world(vec![]);
        s.armies = vec![army(2, 12, 10, 1, &[troop(4, 0, 1)])];
        let mut g = start(&s);
        read(&mut g);
        let c = g.content.clone();
        let taken: Vec<_> = g.squad.iter().map(|u| u.slot).collect();
        let mut u = Unit::new(&c, UnitId(5), c.formation.new_unit_slot(&taken).unwrap());
        u.named = 1;
        u.items[0] = Some(ItemId(7));
        g.squad.push(u);
        let last = g.squad.len() - 1;
        EventWorld::remove_unit(&mut g, last, false, None);
        assert_eq!(g.pack.count(), 0, "the sword is not in the pack");

        EventWorld::add_unit(&mut g, 5, 1, None);
        let back = g.squad.last().unwrap();
        assert_eq!((back.def, back.named), (UnitId(5), 1), "the character is added back");
        assert!(back.items.iter().all(|w| w.is_none()), "with no record, it wears nothing: {:?}", back.items);
        assert_eq!(g.pack.count(), 0);
    }

    /// A full army (0x4a8fe5): the unit with the lowest level value after the hero is
    /// dismissed (its items to the pack), the first of a tie; then the event's unit joins.
    /// Taken from an army, the unit brings its whole record and an emptied army leaves.
    #[test]
    fn a_unit_joining_a_full_army_dismisses_the_weakest() {
        let mut join = ev(EventKind::Global);
        join.results.units_add = [5, 0, 0, 0];
        let mut s = world(vec![join]);
        s.armies = vec![army(2, 12, 10, 1, &[troop(5, 0, 1)])];
        let mut g = start(&world(vec![]));
        let c = g.content.clone();
        while g.squad.len() < g.max_squad() {
            let taken: Vec<_> = g.squad.iter().map(|u| u.slot).collect();
            let slot = c.formation.new_unit_slot(&taken).unwrap();
            g.squad.push(Unit::new(&c, UnitId(1), slot));
        }
        // Warriors of type 1; two weaker ones of type 4.
        g.squad[1].def = UnitId(1);
        let weak = 4;
        (g.squad[weak].def, g.squad[weak + 1].def) = (UnitId(4), UnitId(4));
        g.squad[weak].items[0] = Some(ItemId(7));
        let kept = g.squad[weak + 1].clone();
        EventWorld::add_unit(&mut g, 5, 0, None);
        assert_eq!(g.squad.len(), g.max_squad());
        assert_eq!(g.squad[weak].slot, kept.slot, "the first of the two weakest left");
        assert_eq!(g.pack, vec![ItemId(7)]);
        assert_eq!((g.squad.last().unwrap().def, g.squad.last().unwrap().level), (UnitId(5), 1));

        let mut g = start(&s);
        read(&mut g);
        let k = g.world.armies.iter().position(|a| a.id == 2).unwrap();
        (g.world.armies[k].troops[0].level, g.world.armies[k].troops[0].xp) = (3, 9);
        EventWorld::add_unit(&mut g, 5, 0, Some(2));
        let u = g.squad.last().unwrap();
        assert_eq!((u.def, u.level, u.xp), (UnitId(5), 3, 9), "the army's unit, its whole record");
        assert!(g.world.armies.iter().all(|a| a.id != 2) && g.world.inactive.iter().any(|a| a.id == 2), "emptied: off the map");
    }

    /// «Автоматическая прокачка» (Razdor's): a unit that joins from an army with an open
    /// promotion (level 2) takes it at once with the rule on; off, it waits for the player.
    #[test]
    fn auto_promotion_takes_an_open_option_when_a_unit_joins_with_it() {
        use crate::rules::content::{testkit as ck, ExperimentalRules, Upgrade, UnitDef};
        let promoted = UnitDef {
            upgrades: vec![Upgrade { target_name: "shooter5".into(), target: Some(5), level: 2, slot: 2 }],
            ..ck::warrior(4, 10, 2)
        };
        let base = Arc::new(ck::content(vec![ck::warrior(1, 20, 5), ck::shooter(5, 8), promoted], vec![]));
        let mut s = world(vec![]);
        s.armies = vec![army(2, 12, 10, 1, &[troop(4, 1, 1)])];
        for (on, expect) in [(false, (UnitId(4), 2)), (true, (UnitId(5), 1))] {
            let c = Arc::new(base.with_experimental(ExperimentalRules { auto_promotion: on, ..Default::default() }));
            let mut g = Game::from_scenario(c, &s, HeroClass::Knight);
            EventWorld::add_unit(&mut g, 4, 0, Some(2));
            let u = g.squad.last().unwrap();
            assert_eq!((u.def, u.level), expect, "auto promotion {on}");
        }
    }

    /// «Автоматическая прокачка» (Razdor's): the squad a campaign map carries over takes its open
    /// promotions when the map starts (`apply_carry_over`); off, they wait.
    #[test]
    fn auto_promotion_takes_an_open_option_of_the_carried_squad() {
        use crate::rules::content::{testkit as ck, ExperimentalRules, Upgrade, UnitDef};
        let promoted = UnitDef {
            upgrades: vec![Upgrade { target_name: "shooter5".into(), target: Some(5), level: 2, slot: 2 }],
            ..ck::warrior(4, 10, 2)
        };
        let base = Arc::new(ck::content(vec![ck::warrior(1, 20, 5), ck::shooter(5, 8), promoted], vec![]));
        // The next map's header takes the army of the last map (its carry-over bytes).
        let mut s = world(vec![]);
        s.header.carry_over = [1; 7];
        // The previous map: the preset's unit 4 gains enough XP for level 2 (open), then is handed over.
        // The flags travel with the squad (`apply_carry_over` takes the previous map's), so the
        // previous map is played under the same rule as the next one.
        for (on, expect) in [(false, (UnitId(4), 2)), (true, (UnitId(5), 1))] {
            let c = Arc::new(base.with_experimental(ExperimentalRules { auto_promotion: on, ..Default::default() }));
            let mut prev = Game::from_scenario(c.clone(), &s, HeroClass::Knight);
            prev.squad[1].gain_xp(&c, 60);
            assert_eq!(prev.squad[1].level, 2);
            let next = prev.hand_over("next".into(), None);
            let mut fresh = Game::from_scenario(c, &s, HeroClass::Knight);
            fresh.apply_carry_over(&next);
            // The carried unit is the first after the hero (the first unit is the hero, not its kind).
            let u = &fresh.squad[1];
            assert_eq!((u.def, u.level), expect, "auto promotion {on}");
        }
    }

    #[test]
    fn event_gold_stops_at_0_and_the_world_answers_the_conditions() {
        let mut g = start(&world(vec![]));
        EventWorld::add_gold(&mut g, -700);
        assert_eq!(g.gold, 0, "a rumour dearer than his purse leaves him at 0 (0x4ab1be)");
        g.squad[1].hp = 0;
        assert_eq!(EventWorld::squad_count(&g), 2, "the dead count");
        g.squad[0].hp = 1;
        assert_eq!(EventWorld::hero_hp(&g), 1);
    }

    /// Army conditions: inactive is off the map and not destroyed; at home is standing in
    /// the home building (no home passes).
    #[test]
    fn army_conditions_read_the_army_record() {
        let mut s = world(Vec::new());
        s.buildings = vec![building(BuildingType::Village, 10, 8, (1, 1))];
        let mut homed = army(3, 10, 8, -2, &[troop(4, 0, 2)]);
        homed.home_building = 1;
        s.armies = vec![homed, army(4, 14, 2, -2, &[troop(4, 0, 1)])];
        let mut g = start(&s);
        read(&mut g);
        assert!(EventWorld::army_at_home(&g, 4), "no home");
        let k = g.world.armies.iter().position(|a| a.id == 3).unwrap();
        g.world.armies[k].mind.standing = Some(0);
        assert!(EventWorld::army_at_home(&g, 3));
        g.world.armies[k].mind.standing = None;
        assert!(!EventWorld::army_at_home(&g, 3));
        EventWorld::deactivate_army(&mut g, 4);
        assert!(EventWorld::army_inactive(&g, 4) && !EventWorld::army_active(&g, 4));
        let k = g.world.armies.iter().position(|a| a.id == 3).unwrap();
        Game::army_beaten(&mut g, k, crate::rules::ai::Beaten::ByPlayer);
        assert!(!EventWorld::army_inactive(&g, 3) && !EventWorld::army_active(&g, 3), "destroyed: neither");
    }

    #[test]
    fn the_hero_keeps_his_starting_class_whatever_unit_he_becomes() {
        // World.md §2.1 (0x4b4300): sight, speed and the cast divisor are set from the class
        // at the start; an event that changes his unit does not change them. A Community
        // speed event (0xc279e6) sets his speed itself.
        use crate::rules::events::EventWorld as _;
        let mut g = start(&world(vec![]));
        assert_eq!((g.hero_speed(), g.sight_radius()), (5, 9));
        g.set_hero_class(3);
        assert_eq!(g.hero_class(), Some(HeroClass::Ranger), "his unit is the ranger's now");
        assert_eq!((g.start_class(), g.hero_speed(), g.sight_radius()), (HeroClass::Knight, 5, 9));
        assert_eq!(g.step_time((2, 2), (3, 2)), 25.0);
        g.set_army_speed(Holder::Player, -3);
        assert_eq!((g.hero_speed(), g.step_time((2, 2), (3, 2))), (8, 40.0));
    }

    #[test]
    fn new_hero_class_follows_the_opcode_7_hp_rule() {
        // Event 16 (events.md, "New hero class") writes only the hero's unit type, like opcode
        // 7: an unhurt Knight 80/80 becomes a 120-maximum unit at 120/120, and a wounded 50/80
        // keeps 50 of 120. The map figure stays the start class's (c0134a0).
        use crate::rules::content::Content;
        use crate::rules::events::EventWorld as _;
        let base = content();
        let with_big_unit = || {
            let mut units = base.units.clone();
            // The Knight (unit 1) at 80, the new class (unit 5) at 120.
            units.iter_mut().find(|u| u.id == 1).unwrap().hits = 80;
            units.iter_mut().find(|u| u.id == 5).unwrap().hits = 120;
            Arc::new(Content::new(units, base.items.clone(), vec![], base.options.clone(), base.formation))
        };
        let mut g = Game::from_scenario(with_big_unit(), &world(vec![]), HeroClass::Knight);
        let c = g.content.clone();
        assert_eq!((g.squad[0].hp, g.squad[0].max_hp(&c)), (80, 80), "the Knight starts unhurt");
        let figure = g.hero_figure();
        g.set_hero_class(5);
        assert_eq!(g.squad[0].def, UnitId(5));
        assert_eq!(g.squad[0].max_hp(&c), 120);
        assert_eq!(g.squad[0].hp, 120, "unhurt before, unhurt after: 120/120");
        assert_eq!(g.hero_figure(), figure, "the figure is untouched");

        let mut g = Game::from_scenario(with_big_unit(), &world(vec![]), HeroClass::Knight);
        g.squad[0].hp = 50;
        g.set_hero_class(5);
        assert_eq!(g.squad[0].max_hp(&c), 120);
        assert_eq!(g.squad[0].hp, 50, "a wounded hero keeps his HP number: 50/120");
    }

    #[test]
    fn the_hero_keeps_his_figure_when_his_unit_becomes_another() {
        // The hero's figure is his army record's (0x75bfdd + 0x3827·0), written at the start
        // from his class (0x4b43db); opcode 7 never writes it (0xc27877–c28043), opcode 17 on
        // the player does (0xc28650).
        use crate::rules::events::EventWorld as _;
        let mut g = start(&world(vec![]));
        assert_eq!(g.hero_figure(), 1, "a knight's figure");
        g.replace_unit(Holder::Player, 0, 3);
        assert_eq!(g.hero_class(), Some(HeroClass::Ranger), "his unit is another now");
        assert_eq!(g.hero_figure(), 1, "the figure stays the start class's");
        g.set_army_model(Holder::Player, 3);
        assert_eq!(g.hero_figure(), 3);
        // The figure carries over to the next map with his record.
        let next = g.hand_over("next".into(), None);
        let mut fresh = start(&world(vec![]));
        fresh.apply_carry_over(&next);
        assert_eq!(fresh.hero_figure(), 3);
    }

    #[test]
    fn opcode_7_keeps_the_hp_number_and_an_unhurt_unit_stays_unhurt() {
        // Community opcode 7 writes only the unit's type (unit +0 = +0x59, c27877–c28043): the
        // HP is not touched, so an unhurt unit stays unhurt at the new maximum (-1 in the
        // original, mechanics magic-items §4.1) and a wounded one keeps its HP number.
        use crate::rules::events::EventWorld as _;
        let mut g = start(&world(vec![]));
        let c = g.content.clone();
        let old = g.squad[0].max_hp(&c);
        g.squad[0].hp = old;
        g.replace_unit(Holder::Player, 0, 3);
        assert_eq!(g.squad[0].hp, g.squad[0].max_hp(&c), "unhurt before, unhurt after");
        g.squad[0].hp = 50;
        g.replace_unit(Holder::Player, 0, 2);
        let new = g.squad[0].max_hp(&c);
        assert_eq!(g.squad[0].hp, 50.min(new), "the wounded keep their number, never above the maximum");
    }

    #[test]
    fn opcode_12_class_change_keeps_the_hp_rule_of_opcode_7() {
        // Opcode 12 writes the named character's type (its class) with the same HP rule as
        // opcode 7 (`retype_unit`): an unhurt unit stays unhurt at the new maximum, a wounded
        // one keeps its HP number. The hero, an army troop and a garrison troop alike.
        use crate::rules::content::Content;
        use crate::rules::events::EventWorld as _;
        use crate::rules::world::testkit::troop;
        let base = content();
        // Unit 5 is the class's type, given a larger maximum than the hero's (unit 1).
        let mut units = base.units.clone();
        units.iter_mut().find(|u| u.id == 5).unwrap().hits = 120;
        let c = Content::new(units, base.items.clone(), vec![], base.options.clone(), base.formation);
        let mut g = Game::from_scenario(Arc::new(c), &world(vec![]), HeroClass::Knight);
        let c = g.content.clone();
        let old = g.squad[0].max_hp(&c);
        g.squad[0].hp = old;
        g.set_named_unit(Holder::Player, 0, 1, 5);
        assert_eq!(g.squad[0].def, UnitId(5), "the class is the hero's type now");
        assert_ne!(old, g.squad[0].max_hp(&c), "the new type has another maximum");
        assert_eq!(g.squad[0].hp, g.squad[0].max_hp(&c), "unhurt before, unhurt after");
        g.squad[0].def = UnitId(1);
        let wounded = (g.squad[0].max_hp(&c) / 2).max(1);
        g.squad[0].hp = wounded;
        g.set_named_unit(Holder::Player, 0, 1, 5);
        assert_eq!(g.squad[0].hp, wounded.min(g.squad[0].max_hp(&c)), "the wounded keep their number");

        // An army troop: unhurt stays unhurt, a wounded one keeps its HP number.
        let mut s = world(vec![]);
        s.armies = vec![army(3, 10, 8, -2, &[troop(4, 0, 2)])];
        s.buildings = vec![building(BuildingType::Town, 2, 2, (1, 1))];
        let mut g = start(&s);
        let c = g.content.clone();
        let a = g.world.armies.iter().position(|a| a.id == 3).unwrap();
        g.world.armies[a].troops[0].hurt = 0;
        g.set_named_unit(Holder::Army(3), 0, 1, 3);
        assert_eq!(g.world.armies[a].troops[0].unit, UnitId(3));
        assert_eq!(g.world.armies[a].troops[0].hurt, 0, "unhurt stays unhurt");
        g.world.armies[a].troops[0].hurt = 10;
        let t = &g.world.armies[a].troops[0];
        let hp = crate::rules::ai::troop_max_hp(&c, t) - t.hurt;
        g.set_named_unit(Holder::Army(3), 0, 1, 2);
        let t = &g.world.armies[a].troops[0];
        let max = crate::rules::ai::troop_max_hp(&c, t);
        assert_eq!(max - t.hurt, hp.min(max).max(1), "the HP number is kept, never above the maximum");

        // A garrison troop of a building takes the same rule.
        let garrison_troop = g.world.armies[a].troops[0];
        let bid = g.world.locations[0].id;
        let loc = &mut g.world.locations[0];
        loc.garrison = vec![garrison_troop];
        loc.garrison[0].hurt = 0;
        g.set_named_unit(Holder::Building(bid), 0, 1, 3);
        let loc = g.world.locations.iter().find(|l| l.id == bid).unwrap();
        assert_eq!(loc.garrison[0].unit, UnitId(3));
        assert_eq!(loc.garrison[0].hurt, 0, "unhurt garrison troop stays unhurt");
    }

    #[test]
    fn the_hp_after_a_type_change_is_the_number_kept_or_unhurt() {
        // An 80/80 Knight becomes a 120 maximum: full. A wounded 50/80 keeps 50 of 120.
        assert_eq!(hp_after_type_change(80, 80, 120), 120);
        assert_eq!(hp_after_type_change(50, 80, 120), 50);
        // At or above the new maximum a wounded unit counts as unhurt; never above it.
        assert_eq!(hp_after_type_change(70, 80, 60), 60);
        assert_eq!(hp_after_type_change(90, 80, 60), 60, "above its old maximum: unhurt");
        assert_eq!(hp_after_type_change(50, 80, 30), 30);
        assert_eq!(hp_after_type_change(1, 80, 0), 1, "at least 1 HP");
    }

    #[test]
    fn a_troops_wounds_follow_the_type_change_as_the_hero_s() {
        // A troop records the HP it lacks (`hurt`): unhurt stays unhurt, a wounded one keeps
        // its HP number.
        use crate::rules::events::EventWorld as _;
        let mut s = world(vec![]);
        s.armies = vec![army(3, 10, 8, -2, &[troop(4, 0, 2)])];
        let mut g = start(&s);
        let c = g.content.clone();
        let a = g.world.armies.iter().position(|a| a.id == 3).unwrap();
        g.world.armies[a].troops[0].hurt = 0;
        g.replace_unit(Holder::Army(3), 0, 3);
        assert_eq!(g.world.armies[a].troops[0].hurt, 0, "unhurt stays unhurt");
        g.world.armies[a].troops[0].hurt = 10;
        let t = &g.world.armies[a].troops[0];
        let hp = crate::rules::ai::troop_max_hp(&c, t) - t.hurt;
        g.replace_unit(Holder::Army(3), 0, 4);
        let t = &g.world.armies[a].troops[0];
        let max = crate::rules::ai::troop_max_hp(&c, t);
        assert_eq!(max - t.hurt, hp.min(max).max(1), "the HP number is kept, never above the maximum");
    }

    #[test]
    fn a_local_event_fires_on_entering_its_building() {
        let mut e = ev(EventKind::Local);
        e.results.gold = 25;
        let mut s = world(vec![e]);
        s.header.heroes[0] = hero(2, 2, 100, &[]); // no wages on the way
        let mut town = building(BuildingType::Town, 9, 2, (1, 1));
        town.event_slots[0] = 1;
        town.event_count = 1;
        s.buildings = vec![town];
        let mut g = start(&s);
        assert!(fired(&g.drain_events()).is_empty(), "not at the start: the hero is elsewhere");
        assert!(g.set_destination((9, 2)));
        let events = walk(&mut g);
        assert_eq!(fired(&events), vec![1]);
        assert_eq!(g.gold, 100, "the gold waits for the window's OK");
        // Its window open, the town is entered only once it is read (0x4ed42c).
        assert!(!events.contains(&Event::Arrived(0)));
        read(&mut g);
        assert_eq!(g.gold, 125);
        assert_eq!(g.enter_waiting_building(), vec![Event::Arrived(0)]);
        assert!(g.enter_waiting_building().is_empty(), "once");
    }

    #[test]
    fn a_building_whose_event_ends_the_game_is_not_entered_after_its_window() {
        // Другой берег «Отец умер» (a player's report): the building's local event is the map's
        // defeat event. The walk stops on the cell with its window open; once the window is read
        // the game is over, so the building he walked into is never entered (events.md §11: the
        // game returns to the main menu, no window of a building opens after it).
        let e = ev(EventKind::Local);
        let mut s = world(vec![e]);
        s.header.heroes[0] = hero(2, 2, 100, &[]);
        s.header.defeat_event = 1;
        let mut town = building(BuildingType::Town, 9, 2, (1, 1));
        town.event_slots[0] = 1;
        town.event_count = 1;
        s.buildings = vec![town];
        let mut g = start(&s);
        assert!(g.set_destination((9, 2)));
        let events = walk(&mut g);
        assert_eq!(fired(&events), vec![1]);
        assert_eq!(g.script_end(), None, "the defeat is decided at the window's OK (0x4ab1ec)");
        assert!(g.waiting_entry.is_some(), "the building waits for its window to be read");
        // The window's OK, as the interface makes it.
        let after = read(&mut g);
        assert_eq!(g.script_end(), Some(ScriptEnd::Defeat(1)));
        assert!(!after.contains(&Event::Arrived(0)), "{after:?}");
        assert!(g.enter_waiting_building().is_empty(), "the game is over: no building is entered");
        assert_eq!(g.waiting_entry, None, "the waiting building is dropped");
    }

    /// The noon report of the step before is read while the arrival's question is still held
    /// for the step's animation (`tick_shown`): the building waits for the question, it is not
    /// entered when the report closes (world.md §7.2: entered only once the window is read).
    /// Before the fix the building opened, and the hall refused with the question unread.
    #[test]
    fn a_building_does_not_open_while_its_question_at_noon_is_still_held() {
        use crate::rules::clock::Clock;
        let mut local = ev(EventKind::Local);
        local.conditions.confirm_question = 1;
        local.question = "q".into();
        local.message = String::new();
        let mut s = world(vec![local]);
        let mut tavern = building(BuildingType::Tavern, 9, 2, (2, 2));
        tavern.event_slots[0] = 1;
        tavern.event_count = 1;
        s.buildings = vec![tavern];
        let mut g = start(&s);
        read(&mut g);
        // Just before the noon of the day after the start: the first footprint cell's step
        // brings the noon report, the step onto the last cell brings the question.
        let day = g.clock.total_minutes() as u64 / 1440 + 1;
        g.clock = Clock::at_minutes(day * 1440 + 11 * 60 + 55);
        assert!(g.set_destination((9, 2)));
        let mut shown = Vec::new();
        let mut question = false;
        let mut report_closed = false;
        for _ in 0..20_000 {
            if !g.moving() && !g.holds_events() {
                break;
            }
            // He has arrived, the report is on screen and the question is still held: the
            // player closes the report, and the UI asks for the building to be entered.
            if !report_closed && !g.moving() && g.holds_events() && shown.iter().any(|e| matches!(e, Event::NewDay(_))) {
                report_closed = true;
                assert!(g.enter_waiting_building().is_empty(), "the building waits for the held question");
            }
            let batch = g.tick_shown(0.016);
            question |= batch.contains(&Event::Script(EventOutcome::Question(1)));
            shown.extend(batch);
            if question && !g.holds_events() {
                break;
            }
        }
        assert!(report_closed, "the report came with the arrival: {shown:?}");
        assert!(shown.iter().any(|e| matches!(e, Event::NewDay(_))), "the noon report came: {shown:?}");
        assert!(question, "the question is shown: {shown:?}");
        assert_eq!(g.pending_question(), Some(1));
        assert!(!shown.contains(&Event::Arrived(0)), "not entered before the question is answered");
        assert!(g.enter_waiting_building().is_empty(), "still waiting for the answer");
        let events = g.answer_question(true);
        assert_eq!(fired(&events), vec![1]);
        assert!(
            g.chronicle.entries().any(|e| e.kind == crate::rules::chronicle::EntryKind::Text { text: crate::rules::chronicle::TextRef::Event(1), answer: Some(true) }),
            "the question's answer is in the chronicle"
        );
        assert_eq!(g.enter_waiting_building(), vec![Event::Arrived(0)], "entered once the question is read");
    }

    #[test]
    fn a_village_entered_as_an_event_opens_waits_for_it_to_be_read() {
        // 0x4ae6dc: the arrival's event scan opens the event's window; the village he
        // clicked waits (0x4ed42c) and is entered when the window is read (0x4bbc84): only
        // then the offer rolls and the tribute.
        let e = ev(EventKind::Local);
        let mut s = world(vec![e]);
        s.header.heroes[0] = hero(2, 2, 100, &[]);
        let mut v = building(BuildingType::Village, 9, 2, (1, 1));
        (v.gold_per_day, v.gold_max, v.relations) = (25, 60, [1, 0, 0, 0]);
        v.event_slots[0] = 1;
        v.event_count = 1;
        s.buildings = vec![v];
        let mut g = start(&s);
        read(&mut g);
        assert!(g.set_destination((9, 2)));
        crate::rules::rng::trace::start();
        let events = walk(&mut g);
        let rolls = |d: &[crate::rules::rng::trace::Draw]| d.iter().filter(|d| d.site.file().ends_with("economy.rs")).count();
        assert_eq!(fired(&events), vec![1]);
        assert!(!events.iter().any(|e| matches!(e, Event::Arrived(_) | Event::Tribute { .. })), "{events:?}");
        assert_eq!((g.gold, rolls(&crate::rules::rng::trace::take())), (100, 0), "no tribute, no offer rolls yet");
        let entered = g.enter_waiting_building();
        let draws = crate::rules::rng::trace::take();
        crate::rules::rng::trace::stop();
        assert_eq!(entered.first(), Some(&Event::Arrived(0)));
        assert!(rolls(&draws) > 0, "the offer rolls now");
        assert!(g.village_offer().is_some() || g.gold == 125, "the offer, or the tribute");
    }

    #[test]
    fn a_point_event_stops_the_walk_to_be_read() {
        let e = ev(EventKind::Local);
        let mut s = world(vec![e]);
        let mut p = point(4, 6, 2, 0);
        p.event_slots[0] = 1;
        p.event_count = 1;
        s.points = vec![p];
        let mut g = start(&s);
        read(&mut g);
        assert!(g.set_destination((11, 2)));
        let events = walk(&mut g);
        assert_eq!(fired(&events), vec![1]);
        assert_eq!(g.tile(), (6, 2), "stopped on the point");
        assert!(!g.moving());
    }

    #[test]
    fn stacked_points_the_last_one_on_the_cell_is_read() {
        // Map_Load (0x4b2504) writes index+1 into the cell's +6 field for each point in file
        // order, unconditionally: with two points on one cell the later one in file order is
        // the id the step notes (0x4aed35) and the event scan reads (0x4abfbc). Coven Time
        // (a community map): points 19 then 40 on (34, 25); point 40 is read.
        let mut s = scenario(40, 30);
        s.header.heroes[0] = hero(2, 2, 100, &[troop(4, 0, 1)]);
        s.points = vec![point(19, 34, 25, 0), point(40, 34, 25, 0)];
        let mut g = start(&s);
        g.pos = g.world.map.center((34, 25));
        assert_eq!(g.point(), Some(Place::Point(40)));
    }

    /// Coven Time (a community map, never in git): the map file and the install come from
    /// `RAZDOR_COVEN_MAP` and `RAZDOR_DT_DIR`; skipped without them. Points 19 and 40 share
    /// cell (34, 25) and the hero there reads point 40 (the last in file order, 0x4b2504).
    #[test]
    fn coven_time_stacked_points_read_point_40() {
        let (Some(map), Some(dir)) = (std::env::var_os("RAZDOR_COVEN_MAP"), std::env::var_os(crate::dt::install::ENV_VAR)) else { return };
        let s = crate::dt::dtm::Scenario::load(std::path::Path::new(&map)).expect("map loads");
        let stacked: Vec<u8> = s.points.iter().filter(|p| (p.x, p.y) == (34, 25)).map(|p| p.id).collect();
        assert_eq!(stacked, vec![19, 40], "file order of the points on (34, 25)");
        let install = crate::dt::install::DtInstall::load(std::path::Path::new(&dir)).expect("install loads");
        let content = Arc::new(crate::rules::content::Content::from_dt(&install));
        let mut g = Game::from_scenario(content, &s, HeroClass::Knight);
        g.pos = g.world.map.center((34, 25));
        assert_eq!(g.point(), Some(Place::Point(40)));
    }

    #[test]
    fn a_question_is_answered_through_the_game() {
        let mut ask = ev(EventKind::Global);
        ask.conditions.confirm_question = 1;
        ask.question = "q".into();
        ask.results.gold = -40;
        ask.results.artifacts_add = [9, 0, 0, 0];
        let mut s = world(vec![ask.clone()]);
        s.armies = vec![army(1, 14, 10, 0, &[troop(4, 0, 1)])];
        let mut g = start(&s);
        assert_eq!(g.drain_events(), vec![Event::Script(EventOutcome::Question(1))]);
        assert_eq!(g.pending_question(), Some(1));
        g.world.armies[0].mind.clean.insert(crate::rules::ai::HERO);
        let events = g.answer_question(true);
        assert_eq!(fired(&events), vec![1]);
        // The artefact is given when the window opens; the gold changes at its OK.
        assert_eq!((g.gold, g.pack.items()), (100, vec![ItemId(9)]));
        read(&mut g);
        assert_eq!(g.gold, 60);
        assert_eq!(g.pending_question(), None);
        // The event took effect: the AI rescores the hero (0x4ab1ec → 0x497240(0, 1)).
        assert!(!g.world.armies[0].mind.clean.contains(&crate::rules::ai::HERO));

        let mut g = start(&s);
        read(&mut g);
        g.world.armies[0].mind.clean.insert(crate::rules::ai::HERO);
        let events = g.answer_question(false);
        assert!(g.world.armies[0].mind.clean.contains(&crate::rules::ai::HERO), "declined: no effect");
        assert_eq!(events, vec![Event::Script(EventOutcome::Declined(1))]);
        assert_eq!(g.gold, 100);
        assert_eq!(g.script().unwrap().happened(1), Some(Answer::No));
    }

    #[test]
    fn hearing_a_rumour_is_free_its_event_sets_any_cost() {
        let mut rumour = ev(EventKind::Rumour);
        rumour.results.mana = 3;
        rumour.results.gold = -4; // the rumour's own price, from its event
        let mut quest = ev(EventKind::Quest);
        quest.title = "q%+Q".into();
        quest.flags = crate::dt::dtm::FlagScript::from_title(&quest.title);
        let mut s = world(vec![rumour, quest]);
        s.header.heroes[0] = hero(9, 3, 15, &[]);
        let mut town = building(BuildingType::Town, 9, 2, (1, 1));
        town.event_slots[..2].copy_from_slice(&[1, 2]);
        town.event_count = 2;
        s.buildings = vec![town];
        let mut g = start(&s);
        g.set_destination((9, 2));
        walk(&mut g);
        assert_eq!(g.location, Some(0));
        assert_eq!(g.hall_entries(), vec![HallEntry::Rumour(1), HallEntry::Quest(2)], "the quest waits in the hall");
        let events = g.take_hall_entry(1).unwrap();
        assert_eq!(fired(&events), vec![1]);
        assert_eq!(g.gold, 15, "the event's gold waits for its window's OK");
        read(&mut g);
        assert_eq!((g.gold, g.mana), (11, 3), "no flat price: only the event's own -4 gold");
        assert_eq!(g.take_hall_entry(1), Err(ServiceError::NotHere), "heard");
        assert_eq!(g.hall_entries(), vec![HallEntry::Quest(2)]);
    }

    #[test]
    fn quest_lines_never_stop_a_walk_on_their_own() {
        assert!(!Event::Script(EventOutcome::QuestAdded(1)).needs_reading());
        assert!(!Event::Script(EventOutcome::QuestCompleted { quest: 1, by: 2 }).needs_reading());
        assert!(Event::Script(EventOutcome::Fired { event: 2, message: true }).needs_reading(), "the event's own window still does");
    }

    /// Miguel's death on «Другой берег» (event 22): a silent event that closes a quest, repeats
    /// on every scan and keeps passing. The original finishes it at once with no window
    /// (0x4a7a40), so the walks go on, and the diary lists the completion once.
    #[test]
    fn a_silent_event_closing_a_quest_again_neither_stops_the_walk_nor_repeats_the_diary_entry() {
        use crate::rules::journal::{EntryKind, Tab};
        let mut quest = ev(EventKind::Quest);
        (quest.title, quest.message) = ("The mill".into(), "Free the mill, #HERONAME.".into());
        // Closes once the quest was given (happened yes), and fires again on every scan.
        let mut closing = ev(EventKind::Global);
        closing.message = String::new();
        closing.once = 0;
        closing.results.completes_quest = 1;
        (closing.conditions.happened_yes_check, closing.conditions.happened_yes) = (1, [1, 0]);
        let mut s = world(vec![quest, closing]);
        let mut town = building(BuildingType::Town, 9, 2, (1, 1));
        town.event_slots[0] = 1;
        town.event_count = 1;
        s.buildings = vec![town];
        let mut g = start(&s);
        read(&mut g);
        assert!(g.set_destination((9, 2)));
        walk(&mut g);
        g.take_hall_entry(1).unwrap();
        read(&mut g);
        let mut walked = Vec::new();
        for t in [(9, 3), (8, 3), (7, 3), (7, 2)] {
            assert!(g.set_destination(t), "a route to {t:?}");
            let events = walk(&mut g);
            assert!(!events.iter().any(Event::needs_reading), "the silent closing event stops no walk (to {t:?}): {events:?}");
            walked.extend(events);
            assert_eq!(g.tile(), t, "the walk reaches {t:?}");
        }
        assert!(g.script().unwrap().times_fired(2) >= 2, "the closing event fired again on the walk's scans");
        assert!(walked.iter().any(|e| matches!(e, Event::Script(EventOutcome::QuestCompleted { quest: 1, by: 2 }))));
        let completions = g.journal.entries.iter().filter(|e| e.kind == EntryKind::Completed && e.event == 1).count();
        assert_eq!(completions, 1, "one diary entry for the completion, however often it closes again");
        assert!(g.journal_rows(Tab::Active).is_empty());
    }

    #[test]
    fn the_journal_history_records_quests_rumours_and_messages_with_dates() {
        use crate::rules::journal::{EntryKind, Tab};
        let mut rumour = ev(EventKind::Rumour);
        (rumour.title, rumour.message) = ("Word in the inn".into(), "The mill is haunted.".into());
        let mut quest = ev(EventKind::Quest);
        (quest.title, quest.message) = ("The mill".into(), "Free the mill, #HERONAME.".into());
        quest.results.chained_event = 3;
        let mut done = ev(EventKind::Global);
        (done.title, done.message) = ("Freed".into(), "The miller thanks you.".into());
        done.results.completes_quest = 2;
        done.subordinate = 1; // only through the quest's chain
        let mut silent = ev(EventKind::Global);
        silent.message = String::new();
        let mut hello = ev(EventKind::Global);
        (hello.title, hello.message) = ("Dawn".into(), "Hello, #HERONAME.".into());
        let mut s = world(vec![rumour, quest, done, silent, hello]);
        s.header.heroes[0] = hero(9, 3, 15, &[]);
        let mut town = building(BuildingType::Town, 9, 2, (1, 1));
        town.event_slots[..2].copy_from_slice(&[1, 2]);
        town.event_count = 2;
        s.buildings = vec![town];
        let mut g = start(&s);
        read(&mut g);
        g.set_hero_name("Ivan");
        let opened = g.clock.total_minutes() as u64;
        let messages = g.journal_rows(Tab::Messages);
        assert!(messages.iter().any(|r| r.title == "Dawn" && r.text == "Hello, Ivan."), "the opening message, the name filled in when shown: {messages:?}");
        assert!(g.journal.entries.iter().all(|e| e.event != 4), "a silent event is not recorded");
        assert!(messages.iter().all(|r| r.date.is_some_and(|d| d.total_minutes() as u64 == opened)));

        g.set_destination((9, 2));
        walk(&mut g);
        assert!(g.journal.find(EntryKind::Quest, 2).is_none(), "a building's quest is taken in its hall");
        g.take_hall_entry(2).unwrap();
        read(&mut g);
        let arrived = g.clock.total_minutes() as u64;
        assert!(arrived > opened);
        assert_eq!(g.journal.find(EntryKind::Quest, 2).map(|e| (e.minutes, e.title.as_str())), Some((arrived, "The mill")));
        assert_eq!(g.journal.find(EntryKind::Completed, 2).map(|e| e.minutes), Some(arrived), "the chained event completed it");
        assert!(g.journal_rows(Tab::Active).is_empty());
        let completed = g.journal_rows(Tab::Completed);
        assert_eq!(completed.len(), 1);
        assert_eq!((completed[0].title.as_str(), completed[0].text.as_str()), ("The mill", "Free the mill, Ivan."));
        assert_eq!(g.journal_rows(Tab::Messages)[0].title, "Freed", "newest first");

        g.take_hall_entry(1).unwrap();
        let rumours = g.journal_rows(Tab::Rumours);
        assert_eq!(rumours.len(), 1);
        assert_eq!((rumours[0].title.as_str(), rumours[0].text.as_str()), ("Word in the inn", "The mill is haunted."));
        assert!(g.journal_rows(Tab::Messages).iter().all(|r| r.title != "The mill"), "a quest is not a message too");
    }

    #[test]
    fn active_quests_come_from_the_engine_even_without_history() {
        use crate::rules::journal::Tab;
        let mut quest = ev(EventKind::Quest);
        (quest.title, quest.message) = ("Old quest".into(), "From an old save.".into());
        let mut s = world(vec![quest]);
        s.header.heroes[0] = hero(9, 3, 15, &[]);
        let mut town = building(BuildingType::Town, 9, 2, (1, 1));
        town.event_slots[0] = 1;
        town.event_count = 1;
        s.buildings = vec![town];
        let mut g = start(&s);
        g.set_destination((9, 2));
        walk(&mut g);
        g.take_hall_entry(1).unwrap();
        read(&mut g);
        assert_eq!(g.journal_rows(Tab::Active).len(), 1);
        g.journal = Default::default(); // a save from before the history
        let rows = g.journal_rows(Tab::Active);
        assert_eq!((rows[0].title.as_str(), rows[0].text.as_str(), rows[0].date), ("Old quest", "From an old save.", None));
    }

    #[test]
    fn the_history_carries_over_to_the_next_map_as_a_new_chapter() {
        let mut g = start(&world(vec![]));
        g.journal.record(crate::rules::journal::EntryKind::Message, 1, 0, "t", "x");
        let next = NextMap {
            experimental: Default::default(),
            name: "Road".into(),
            branch: None,
            gold: None,
            mana: None,
            fame: false,
            hero: g.squad[0].clone(),
            spells: None,
            hero_items: false,
            inventory: None,
            army: None,
            flags: String::new(),
            class: HeroClass::Knight,
            hero_name: None,
            figure: None,
            journal: g.journal.clone(),
            chronicle: g.chronicle.clone(),
        };
        let mut fresh = start(&world(vec![]));
        fresh.apply_carry_over(&next);
        assert_eq!(fresh.journal.entries.len(), 1);
        assert_eq!(fresh.journal.chapter, 1);
    }

    #[test]
    fn a_free_rumour_needs_no_gold() {
        let mut s = world(vec![ev(EventKind::Rumour)]);
        s.header.heroes[0] = hero(9, 3, 0, &[]);
        let mut town = building(BuildingType::Town, 9, 2, (1, 1));
        town.event_slots[0] = 1;
        town.event_count = 1;
        s.buildings = vec![town];
        let mut g = start(&s);
        g.set_destination((9, 2));
        walk(&mut g);
        assert_eq!(g.gold, 0);
        let events = g.take_hall_entry(1).unwrap();
        assert_eq!(fired(&events), vec![1]);
        assert_eq!(g.gold, 0);
    }

    #[test]
    fn experimental_rules_carry_to_next_map_and_restart() {
        let scenario = world(vec![]);
        let mut game = start(&scenario);
        let rules = super::super::content::ExperimentalRules { simultaneous_bonuses: true, unlimited_items: true, two_potions: true, six_cells: false, free_units: false, auto_promotion: false, undying_units: false, fast_ai: false, bless_once: true, undead_poison_immune: false, unlimited_spells: false, merchant_item: true, rear_service_flat: false, building_store: false, death_curse_counter: false, no_corpse_garrison: false, strict_initiative: false, arrange_new_units: false, keep_xp: false, inherited: 0 };
        game.experimental = rules;
        game.content = std::sync::Arc::new(game.content.with_experimental(rules));
        let next = game.hand_over("Road".into(), None);
        assert_eq!(next.experimental, rules);
        let ordinary = std::sync::Arc::new(game.content.with_experimental(Default::default()));
        let carried = Game::from_campaign(ordinary.clone(), &scenario, &next);
        assert_eq!(carried.experimental, rules);
        assert_eq!(carried.content.experimental, rules);
        let restarted = carried.restart(ordinary, &scenario);
        assert_eq!(restarted.experimental, rules);
        assert_eq!(restarted.content.experimental, rules);
    }

    #[test]
    fn benched_living_characters_still_satisfy_quest_presence_and_death_checks() {
        let mut present = ev(EventKind::Global);
        present.conditions.units_check = 1;
        (present.conditions.units, present.conditions.units_named, present.conditions.units_owner) = ([4, 0, 0], [1, 0, 0], [1, 0, 0]);
        let mut absent = ev(EventKind::Global);
        absent.conditions.units_check = 1;
        (absent.conditions.units, absent.conditions.units_named, absent.conditions.units_owner) = ([4, 0, 0], [1, 0, 0], [6, 0, 0]);
        let mut scenario = world(vec![present, absent]);
        scenario.header.heroes[0] = hero(2, 2, 100, &[troop(4, 0, 1)]);
        scenario.named_characters = vec![crate::dt::dtm::NamedCharacter { unit: 4, name:"Herald".into() }];
        scenario.header.defeat_event = 2;
        let mut g = Game::unstarted(Arc::new(content()), &scenario, HeroClass::Knight);
        g.squad[1].named = 1;
        g.allow_unit_benching = true;
        assert!(g.set_unit_battle_disabled(1, true));
        g.start_script();
        let fired = fired(&g.drain_events());
        assert!(fired.contains(&1), "the living benched character is still present");
        assert!(!fired.contains(&2), "benching is not death or absence");
        assert_eq!(g.script_end(), None);
    }

    #[test]
    fn victory_and_defeat_events_end_the_game() {
        let mut win = ev(EventKind::Global);
        (win.conditions.defeated_check, win.conditions.defeated_armies) = (1, [2, 0]);
        let mut s = world(vec![win]);
        s.header.victory_event = 1;
        s.armies = vec![army(2, 3, 2, -2, &[troop(4, 0, 1)])];
        let mut g = start(&s);
        read(&mut g);
        assert_eq!(g.script_end(), None);
        // He walks into the hostile army next door; the player wins.
        assert!(g.set_destination((3, 2)));
        let events = walk(&mut g);
        assert!(matches!(events.last(), Some(Event::Encounter(0))), "{events:?}");
        let mut b = g.start_battle();
        for f in b.fighters.iter_mut().filter(|f| f.team == crate::rules::battle::Team::Enemy) {
            f.hp = 0;
        }
        assert!(matches!(g.resolve_battle(&b), crate::rules::game::BattleResult::Victory { .. }));
        let events = read(&mut g);
        assert!(events.contains(&Event::Script(EventOutcome::Victory(1))));
        assert_eq!(g.script_end(), Some(ScriptEnd::Victory(1)));

        let mut lose = ev(EventKind::Global);
        lose.start_time = 624_354_300 + 120;
        let mut s = world(vec![lose]);
        s.header.defeat_event = 1;
        let mut g = start(&s);
        g.wait(4);
        assert_eq!(g.script_end(), None, "the defeat is decided at the window's OK");
        read(&mut g);
        assert_eq!(g.script_end(), Some(ScriptEnd::Defeat(1)));
    }

    #[test]
    fn an_event_can_start_a_battle_and_delay_the_player() {
        let mut e = ev(EventKind::Global);
        e.results.start_battle_with = 5;
        e.results.delay_hours = 15;
        let mut s = world(vec![e]);
        // 22:00: the delay runs into the next day's noon, the hero's first.
        s.header.start_time = 624_354_300 - 11 * 60;
        let mut sleeper = army(5, 12, 10, -2, &[troop(4, 0, 1)]);
        sleeper.inactive = 1;
        s.armies = vec![sleeper];
        let mut g = start(&s);
        // The battle and the delay are the window's OK's (0x4ab1ec), so the window is read first.
        let events = read(&mut g);
        assert!(events.iter().any(|e| matches!(e, Event::NewDay(_))), "the delay crosses noon: {events:?}");
        assert_eq!(events.last(), Some(&Event::Encounter(0)));
        assert_eq!(g.foe, Some(Foe::Army(0)));
        assert_eq!(g.world.armies[0].id, 5);
    }

    /// Show army (0x4ab51b, the view's scroll 0x4af96c, the reveal 0x4af83c): the army record's
    /// current cell, for any army. A dead army shows the cell it died on; an inactive one its
    /// file cell. The radius is the one a shown army always had here.
    #[test]
    fn show_army_reveals_the_record_of_a_dead_or_inactive_army() {
        use crate::rules::ai::Beaten;
        let mut s = world(vec![]);
        s.armies = vec![army(2, 4, 3, -2, &[troop(4, 0, 1)])];
        let mut g = start(&s);
        let i = g.world.armies.iter().position(|a| a.id == 2).expect("on the map");
        g.world.armies[i].pos = g.world.map.center((9, 7));
        Game::army_beaten(&mut g, i, Beaten::ByPlayer);
        assert!(g.world.armies.is_empty(), "beaten: off the map");
        g.shown.clear();
        g.pending_reveals.clear();
        EventWorld::show_army(&mut g, 2);
        assert_eq!(g.pending_reveals, vec![(9, 7, SHOW_ARMY_RADIUS)], "the death cell");
        assert_eq!(g.shown.last().map(|s| s.at), Some((9, 7)));

        let mut sleeper = army(5, 12, 10, -2, &[troop(4, 0, 1)]);
        sleeper.inactive = 1;
        s.armies = vec![sleeper];
        let mut g = start(&s);
        g.pending_reveals.clear();
        EventWorld::show_army(&mut g, 5);
        assert_eq!(g.pending_reveals, vec![(12, 10, SHOW_ARMY_RADIUS)], "the file cell of the inactive army");
    }

    #[test]
    fn a_shown_place_lists_only_the_cells_it_uncovered() {
        let mut g = start(&world(vec![]));
        g.fog = crate::rules::fog::Fog::new(g.fog.w, g.fog.h);
        g.fog.reveal(10, 4, 1);
        g.shown.clear();
        g.reveal_area((10, 4), 3);
        let first = g.shown.pop().unwrap();
        assert_eq!(first.at, (10, 4));
        assert!(!first.cells.is_empty() && first.cells.iter().all(|&t| g.fog.explored(t)));
        assert!(!first.cells.contains(&(10, 4)), "the cell already seen is not faded in again");
        g.reveal_area((10, 4), 3);
        assert!(g.shown.pop().unwrap().cells.is_empty(), "nothing new the second time");
    }

    #[test]
    fn lanterns_are_recorded_for_the_fog() {
        let mut e = ev(EventKind::Global);
        e.results.light_lanterns = [7, 0, 0, 0];
        let mut s = world(vec![e]);
        s.points = vec![point(7, 10, 4, 6)];
        let mut g = start(&s);
        read(&mut g);
        assert_eq!(g.pending_reveals, vec![(10, 4, 6)]);
        let shown = g.shown.last().expect("the lantern is shown on the map");
        assert_eq!(shown.at, (10, 4));
        assert!(shown.cells.iter().all(|&t| g.fog.explored(t)), "only cells it uncovered, all lit now");
        assert!(!g.fog.enabled || g.fog.explored((10, 4)), "the lantern lights the fog");
    }

    #[test]
    fn an_event_on_stepping_onto_an_army_takes_the_place_of_the_battle() {
        // World.md §4.2 e (0x4ad94c): the events run with the army met; if one fires, no
        // battle, and the army's talk counter towards him drops to −500.
        let mut talk = ev(EventKind::Global);
        talk.conditions.meet_army = 2;
        let mut s = world(vec![talk]);
        let mut guard = army(2, 6, 2, -2, &[troop(4, 0, 1)]);
        (guard.patrols, guard.patrol_radius) = (1, 0);
        s.armies = vec![guard];
        let mut g = start(&s);
        read(&mut g);
        assert!(g.set_destination((6, 2)));
        let events = walk(&mut g);
        assert_eq!(fired(&events), vec![1]);
        assert!(!events.iter().any(|e| matches!(e, Event::Encounter(_))), "{events:?}");
        assert_eq!((g.foe, g.tile(), g.world.armies[0].talk), (None, (5, 2), -500));
        // Without an event: the battle.
        let mut s = world(vec![]);
        s.armies = vec![army(2, 6, 2, -2, &[troop(4, 0, 1)])];
        s.armies[0].patrols = 1;
        let mut g = start(&s);
        g.world.armies[0].patrol_radius = 0;
        assert!(g.set_destination((6, 2)));
        let events = walk(&mut g);
        assert_eq!(events.last(), Some(&Event::Encounter(0)));
        assert_eq!(g.foe, Some(Foe::Army(0)));
    }

    #[test]
    fn a_silent_event_firing_as_he_steps_onto_an_army_does_not_stop_the_battle() {
        // 0x4abfbc returns 1 only when the scan stops on an event's window: a silent event
        // fires, finishes and the scan goes on to return 0, and the battle opens (0x4ad94c).
        // РК4 (a player's report): «- Колдуны мертвы», repeating, without a message, fires on
        // every scan once the warlocks are beaten, and «Корабль Бэкрока» could not be fought.
        for attitude in [0, -2] {
            let mut silent = ev(EventKind::Global);
            (silent.once, silent.message) = (0, String::new());
            let mut s = world(vec![silent]);
            let mut guard = army(2, 6, 2, attitude, &[troop(4, 0, 1)]);
            (guard.patrols, guard.patrol_radius) = (1, 0);
            s.armies = vec![guard];
            let mut g = start(&s);
            read(&mut g);
            assert!(g.set_destination((6, 2)));
            let events = walk(&mut g);
            assert!(fired(&events).contains(&1), "it fires on the steps and at the meeting: {events:?}");
            assert!(events.contains(&Event::Encounter(0)), "{events:?}");
            assert_eq!((g.foe, g.tile()), (Some(Foe::Army(0)), (5, 2)));
            assert_ne!(g.world.armies[0].talk, super::super::game::TALKED);
        }
    }

    #[test]
    fn an_army_with_a_meeting_waiting_next_to_the_hero_closes_his_route() {
        // World.md §1.3 (0x4cc601): an army a meeting event waits for closes its cell when it
        // stands next to the hero (any of the 8 neighbours), unless it is the army clicked;
        // further away, or without the event, it is walked through like any moving army.
        let mut talk = ev(EventKind::Global);
        talk.conditions.meet_army = 2;
        let routes = |events: Vec<DtEvent>, at: (u16, u16), to: (i32, i32)| {
            let mut s = world(events);
            let mut friend = army(2, at.0, at.1, 1, &[troop(4, 0, 1)]);
            (friend.patrols, friend.patrol_radius) = (1, 5);
            s.armies = vec![friend];
            let mut g = start(&s);
            read(&mut g);
            g.fog = crate::rules::fog::Fog::disabled(16, 12);
            (g.route_to(to), g.route_to(g.world.armies[0].tile(&g.world.map)))
        };
        let (route, clicked) = routes(vec![talk.clone()], (3, 2), (4, 2));
        assert!(!route.is_empty() && !route.contains(&(3, 2)), "{route:?}");
        assert_eq!(clicked, vec![(3, 2)], "the army clicked stays open");
        let (route, _) = routes(vec![talk.clone()], (3, 3), (4, 4));
        assert!(!route.contains(&(3, 3)), "a diagonal neighbour too: {route:?}");
        let (route, _) = routes(vec![talk], (4, 2), (6, 2));
        assert!(route.contains(&(4, 2)), "two cells away: {route:?}");
        let (route, _) = routes(vec![], (3, 2), (4, 2));
        assert_eq!(route, vec![(3, 2), (4, 2)], "no meeting waits for it");
    }
    /// The hero walks from (2, 2) to (8, 4) while army 2 (`attitude`) steps from (5, 2) to
    /// (4, 2), next to him after his first step, to (3, 3); an event fires on meeting it.
    fn walk_past_army_with_event(attitude: i8) -> (Game, Vec<Event>) {
        let mut talk = ev(EventKind::Global);
        talk.conditions.meet_army = 2;
        let mut s = world(vec![talk]);
        s.armies = vec![army(2, 5, 2, attitude, &[troop(4, 0, 1)])];
        let mut g = start(&s);
        read(&mut g);
        let a = &mut g.world.armies[0];
        a.mind.scripted = true;
        a.path = vec![(4, 2)];
        // A hostile one's cached battle score says it wins.
        a.mind.scores.insert(super::super::ai::HERO, 1);
        assert!(g.set_destination((8, 4)));
        let events = walk(&mut g);
        (g, events)
    }

    #[test]
    fn a_meeting_at_noon_gives_the_meeting_and_the_noon_waits() {
        // 0x4abfbc: the scan takes the noon only when no event fired in it; the meeting event
        // fires first, so the noon stays due for the next scan (traced under Wine 2026-11-26).
        let mut talk = ev(EventKind::Global);
        talk.conditions.meet_army = 2;
        let mut s = world(vec![talk]);
        s.armies = vec![army(2, 3, 2, 1, &[troop(4, 0, 1)])];
        let mut g = start(&s);
        read(&mut g);
        let day = g.clock.day_index();
        g.noon_due = Some(day);
        let gold = g.gold;
        let mut events = Vec::new();
        assert!(g.meet(Event::Met(0), &mut events), "{events:?}");
        assert_eq!(fired(&events), vec![1], "{events:?}");
        assert!(!events.iter().any(|e| matches!(e, Event::NewDay(_))), "{events:?}");
        assert_eq!((g.gold, g.noon_due), (gold, Some(day)), "the noon waits");
    }

    #[test]
    fn a_greeting_whose_event_fires_stops_the_walk() {
        // 0x4ade3c: the greeting runs the events with the army met; one fired, he stops.
        let (g, events) = walk_past_army_with_event(1);
        assert_eq!(fired(&events), vec![1]);
        assert_eq!((g.tile(), g.moving(), g.world.armies[0].talk), ((3, 3), false, -500));
    }

    #[test]
    fn the_minimap_meeting_mark_holds_until_the_event_display_is_idle() {
        // 0x4a801a sets the "meeting event waiting" mark and 0x4abf44 recomputes it only when
        // the event scan is idle, after the dialogs (0x49e3c9 draws the army ally-coloured
        // while it is set). Once the meeting's event has run, the live answer is no longer
        // "waiting", but the minimap's mark holds while the display is busy and is recomputed
        // on the first idle refresh.
        let mut talk = ev(EventKind::Global);
        talk.conditions.meet_army = 2;
        let mut s = world(vec![talk]);
        s.armies = vec![army(2, 5, 2, 1, &[troop(4, 0, 1)])];
        let mut g = start(&s);
        read(&mut g);
        g.refresh_meeting_marks();
        assert!(g.meeting_marked(2), "the event waits for the meeting");
        let a = &mut g.world.armies[0];
        a.mind.scripted = true;
        a.path = vec![(4, 2)];
        a.mind.scores.insert(super::super::ai::HERO, 1);
        assert!(g.set_destination((8, 4)));
        let events = walk(&mut g);
        assert_eq!(fired(&events), vec![1]);
        assert!(g.event_display_busy(), "its window is on screen");
        assert!(g.meeting_marked(2), "the mark holds while the dialog shows");
        read(&mut g);
        assert!(!g.script().is_some_and(|e| e.meeting_waiting(&g, 2)), "the event has run at its OK");
        assert!(!g.event_display_busy(), "the dialog is done");
        assert!(g.meeting_marked(2), "still the mark until the idle refresh");
        g.refresh_meeting_marks();
        assert!(!g.meeting_marked(2), "recomputed at the idle refresh (0x4abf44)");
    }

    /// G1: a message event at the start opens its window, which the interface shows again after
    /// a load (`event_window`); its gold changes at the OK, and the window is then closed.
    #[test]
    fn the_open_window_is_named_for_the_interface_until_its_ok() {
        let mut m = ev(EventKind::Global);
        m.results.gold = 5;
        let mut g = start(&world(vec![m]));
        assert_eq!(g.event_window(), Some(1));
        assert_eq!(g.gold, 100);
        read(&mut g);
        assert_eq!(g.event_window(), None);
        assert_eq!(g.gold, 105);
    }

    #[test]
    fn a_victory_met_on_a_step_ends_the_scenario_at_its_windows_ok() {
        // Обучающий1 ends with victory event 21, "meet army 11" (the royal herald walking up).
        // The victory is decided at the window's OK (0x4ab1ec, events.md §7.2 step 20), so the
        // step's events, the window among them, reach the screen (`tick_shown`) while the
        // scenario is still running; the end comes when the window is read (events.md §11).
        let mut win = ev(EventKind::Global);
        win.conditions.meet_army = 2;
        let mut s = world(vec![win]);
        s.header.victory_event = 1;
        s.armies = vec![army(2, 5, 2, 1, &[troop(4, 0, 1)])];
        let mut g = start(&s);
        read(&mut g);
        let a = &mut g.world.armies[0];
        a.mind.scripted = true;
        a.path = vec![(4, 2)];
        assert!(g.set_destination((8, 4)));
        for _ in 0..10_000 {
            let events = g.tick_shown(0.01);
            if fired(&events).contains(&1) {
                assert!(events.contains(&Event::Script(EventOutcome::Fired { event: 1, message: true })), "{events:?}");
                assert!(!g.holds_events());
                assert_eq!(g.script_end(), None, "the end waits for the window's OK");
                read(&mut g);
                assert_eq!(g.script_end(), Some(ScriptEnd::Victory(1)));
                return;
            }
        }
        panic!("no meeting");
    }

    #[test]
    fn an_attack_whose_event_fires_brings_no_battle() {
        // 0x4ade3c: an AI attack runs the events with the attacker first; the battle opens
        // only if none fired. Unlike an army stepped onto, it keeps its talk counter.
        let (g, events) = walk_past_army_with_event(-2);
        assert_eq!(fired(&events), vec![1]);
        assert!(!events.iter().any(|e| matches!(e, Event::Encounter(_))), "{events:?}");
        assert_eq!((g.foe, g.tile(), g.moving()), (None, (3, 3), false));
        assert_ne!(g.world.armies[0].talk, super::super::game::TALKED);
    }

    #[test]
    fn an_attack_from_a_point_cell_scans_no_point() {
        // 0x4ae72c zeroes the noted point at the start of each walk frame, before the step's
        // contact check (0x4ae776): an attack on an army next to him scans no point, so the
        // repeatable event of the cell he stands on does not open and the battle starts.
        // Report 1375 (the ghost's message looped on every attack from the grave).
        let mut e = ev(EventKind::Local);
        e.message = "m".into();
        let mut s = world(vec![e]);
        let mut p = point(1, 3, 3, 0);
        p.event_slots[0] = 1;
        s.points = vec![p];
        s.armies = vec![army(2, 4, 3, -2, &[troop(4, 0, 1)])];
        let mut g = start(&s);
        read(&mut g);
        g.pos = g.world.map.center((3, 3));
        assert!(g.set_destination((4, 3)));
        let events = walk(&mut g);
        assert!(fired(&events).is_empty(), "{events:?}");
        assert!(g.foe.is_some(), "the battle opens");
    }

    #[test]
    fn a_lantern_without_a_radius_reveals_nothing() {
        // World.md §3: both lantern loops test radius > 0 (0x4ab762, 0x4b5a32).
        let mut e = ev(EventKind::Global);
        e.results.light_lanterns = [7, 0, 0, 0];
        let mut s = world(vec![e]);
        s.points = vec![point(7, 13, 9, 0)];
        let g = start(&s);
        assert!(g.pending_reveals.is_empty() && g.shown.is_empty());
        assert!(!g.fog.explored((13, 9)));
    }

    #[test]
    fn an_army_moved_to_the_hero_takes_the_cheapest_free_neighbour() {
        // World.md §4.4 (0x4980d8): the hero at (2, 2); score = cost + 50 000 on a building +
        // 100 000 when taken; the first lowest in direction order (NW, N, NE, E, SE, S, SW, W).
        use crate::rules::events::EventWorld as _;
        let mut s = world(vec![]);
        // Road to the south-east (3) is the cheapest; a village on the road east is dearer.
        set(&mut s, 3, 3, crate::dt::dtm::Surface::Road);
        set(&mut s, 3, 2, crate::dt::dtm::Surface::Road);
        s.buildings = vec![building(BuildingType::Village, 3, 2, (1, 1))];
        s.armies = vec![army(2, 12, 10, 1, &[troop(4, 0, 1)]), army(3, 14, 2, 1, &[troop(4, 0, 1)])];
        s.armies[1].inactive = 1;
        let mut g = start(&s);
        g.move_army_to_hero(2);
        let a = &g.world.armies[0];
        assert_eq!((a.tile(&g.world.map), a.post), ((3, 3), (3, 3)), "the road cell, home moved too");
        assert_eq!(a.patrol_centre(), (12, 10), "the patrol box is not recomputed");
        // Taken now: the next one goes to the first grass neighbour, NW, though it waits off
        // the map (it stays there).
        g.move_army_to_hero(3);
        let w = &g.world.inactive[0];
        assert_eq!((w.tile(&g.world.map), w.post), ((1, 1), (1, 1)));
        assert!(g.world.armies.iter().all(|a| a.id != 3), "not brought onto the map");
    }

    // --- Community Update opcodes ---------------------------------------------------------------

    /// A Community opcode event: "no meeting", patrol value `code`, resources (XP, gold, mana).
    fn op(code: i8, x: i16, g: i16, m: i16) -> DtEvent {
        let mut e = ev(EventKind::Global);
        e.message.clear();
        (e.results.no_meeting, e.results.patrol_delta) = (1, code);
        (e.results.experience, e.results.gold, e.results.mana) = (x, g, m);
        e
    }

    #[test]
    fn community_opcodes_change_the_players_army() {
        let mut learn = ev(EventKind::Global);
        learn.results.spells_learned = [4, 6, 0, 0];
        let mut equip = op(6, 0, 1, 0);
        equip.results.artifacts_add = [7, 0, 0, 0];
        let mut lasting = op(11, 0, -1, 0);
        lasting.results.spells_learned = [1, 0, 0, 0];
        let mut forget = op(16, 0, 0, 0);
        forget.results.spells_learned = [4, 0, 0, 0];
        let mut s = world(vec![learn, equip, op(7, 0, 1, 3), op(13, 0, -1, 10), lasting, forget, op(20, 10, 5, 0)]);
        s.named_characters = vec![crate::dt::dtm::NamedCharacter { unit: 5, name: "Aide".into() }];
        s.events.push(op(12, 0, 1, 1));
        let mut g = start(&s);
        read(&mut g);
        assert_eq!(g.squad[1].items[0], Some(ItemId(7)));
        assert_eq!(g.pack, Vec::<ItemId>::new(), "the item is worn, not given");
        assert_eq!((g.squad[1].def, g.squad[1].named), (UnitId(5), 1), "replaced by type 3, then named character 1 of type 5");
        assert_eq!((g.squad[0].xp, g.squad[1].xp), (10, 10));
        assert_eq!(g.spells, vec![6]);
        // Opcode 11's "permanent" spells end 0xEEEEEE hundredths of a minute after the start.
        let end = g.map_start() + crate::rules::magic::OPCODE_SPELL_END;
        assert_eq!(g.active_spells(), vec![SpellSlot { spell: 1, until: end }]);
        assert!(g.squad.iter().all(|u| u.spells == [Some(SpellSlot { spell: 1, until: end }), None, None, None]), "every unit");
        assert!(g.has_spells(Holder::Player, None, 0, &[1]) && !g.has_spells(Holder::Player, None, 0, &[1, 2]));
        assert_eq!(g.tile(), (10, 5));
        assert_eq!(g.gold, 100, "the resources are arguments");
    }

    #[test]
    fn community_opcodes_change_ai_armies_and_buildings() {
        let mut lasting = op(11, 2, -1, 0);
        lasting.results.spells_learned = [3, 0, 0, 0];
        let events = vec![
            op(7, 2, 0, 5),
            op(8, 2, 8, 0),
            op(9, 2, 4, 0),
            op(10, 2, 0, 2),
            lasting,
            op(12, 2, 1, 1),
            op(13, -1, -1, 1000),
            op(17, 2, 12, 0),
            op(19, 2, 14, 10),
            op(9, -1, 1, 0),
        ];
        let mut s = world(events);
        s.named_characters = vec![crate::dt::dtm::NamedCharacter { unit: 3, name: "Aide".into() }];
        // Two troops (unit ids 1–3 in a triple are skipped at load).
        s.armies = vec![army(2, 12, 10, 1, &[troop(4, 0, 2)])];
        let mut fort = building(BuildingType::Fort, 9, 2, (1, 1));
        fort.garrison[0] = troop(4, 0, 1);
        s.buildings = vec![fort];
        let mut g = start(&s);
        read(&mut g);
        let a = g.world.armies.iter().find(|a| a.id == 2).unwrap();
        assert_eq!(a.troops.iter().map(|t| t.unit).collect::<Vec<_>>(), vec![UnitId(5), UnitId(3)]);
        assert_eq!(a.speed, Army::speed_for(-3, 5), "5 − (−3) = 8");
        // Its own attitude becomes 2, but the relation (world::relation) is the player's −2
        // towards the enemy group, as in the original.
        assert_eq!((a.faction, a.attitude), (4, -2), "enemy group: hostile whatever its own attitude");
        let end = g.map_start() + crate::rules::magic::OPCODE_SPELL_END;
        assert!(a.troops.iter().all(|t| t.spells[0] == Some(SpellSlot { spell: 3, until: end })), "every unit of it");
        assert_eq!((a.troops[1].named, a.figure), (1, 12), "unit 1 of the army is named, as its class changed");
        assert_eq!(a.post, (14, 10));
        assert!(!a.path.is_empty(), "it sets off");
        assert!(g.has_spells(Holder::Army(2), None, 0, &[3]));
        assert!(g.army_at(2, 12, 10) && !g.army_at(2, 14, 10));
        let l = &g.world.locations[0];
        let mut level = 1;
        let mut left = 1000;
        while left >= g.content.xp_to_next(UnitId(4), level) {
            left -= g.content.xp_to_next(UnitId(4), level);
            level += 1;
        }
        assert_eq!(l.garrison[0].level, level);
        assert_eq!(l.garrison[0].xp, left, "an AI troop keeps what is left towards the next level");
        assert!(level > 1);
        assert_eq!((l.faction, l.owner), (1, crate::rules::world::Owner::Neutral), "opcode 9 sets the faction byte only: the fort does not join the player");
    }

    /// Opcode 10 writes byte i of the army's attitudes (+0x16AF+i) for any row, and the AI's
    /// relations read the bytes live: byte 2 is `attitude_of(.., 3)` (the row's third byte;
    /// the events' group 2 neighbour), the cached attitude to the player stays on byte 0.
    #[test]
    fn opcode_10_writes_any_attitude_byte_of_an_army_and_the_ai_follows() {
        // The map's start already runs its events, so the "before" army is a game without them.
        let mut plain = world(vec![]);
        plain.armies = vec![army(2, 12, 10, 1, &[troop(4, 0, 1)])];
        let before = start(&plain).world.armies.iter().find(|a| a.id == 2).unwrap().clone();
        assert_eq!(before.ai.relations, [1, 0, 0, 0]);
        let mut s = world(vec![op(10, 2, 2, -2)]);
        s.armies = vec![army(2, 12, 10, 1, &[troop(4, 0, 1)])];
        let g = start(&s);
        let a = g.world.armies.iter().find(|a| a.id == 2).unwrap();
        assert_eq!(a.ai.relations, [1, 0, -2, 0], "byte 2 is written, the others are kept");
        assert_eq!(a.attitude, before.attitude, "the cached attitude to the player reads byte 0 only");
        assert_eq!(crate::rules::ai::attitude_of(&a.ai.relations, 3), -2);
        // The AI relation to a faction-3 side (byte 2 of the other row is 2) follows the new byte.
        let other = [0, 0, 2, 0];
        let relation = |atts: &[i8; 4]| crate::rules::ai::relation_between((a.faction, atts), (3, &other));
        assert_eq!(relation(&before.ai.relations), 1, "(0 + 2) div 2 before");
        assert_eq!(relation(&a.ai.relations), -2, "a negative side's attitude decides after the event");
    }

    /// Opcode 10 on a building writes its row (+0x152+i); index 0 is also its attitude to the
    /// player.
    #[test]
    fn opcode_10_writes_a_building_row_and_its_player_attitude_with_index_0() {
        let events = vec![op(10, -1, 2, -5), op(10, -1, 0, -3)];
        let mut s = world(events);
        let mut fort = building(BuildingType::Fort, 9, 2, (1, 1));
        fort.relations = [1, 0, 0, 0];
        s.buildings = vec![fort];
        let mut g = start(&s);
        read(&mut g);
        let l = &g.world.locations[0];
        assert_eq!(l.relations, [-3, 0, -5, 0], "index 2 written unclamped (-5), index 0 too");
        assert_eq!(l.attitude, -3, "its attitude to the player is its row's byte 0");
    }

    /// Opcode 10 on holder 0 (the hero's record) writes the hero's row, which every army's
    /// cached attitude is worked out from; the caches follow it.
    #[test]
    fn opcode_10_on_the_hero_writes_his_row_and_the_armies_follow() {
        let mut plain = world(vec![]);
        let mut hunter = army(2, 12, 10, 1, &[troop(4, 0, 1)]);
        hunter.faction = 2;
        plain.armies = vec![hunter.clone()];
        let before = start(&plain).world.armies.iter().find(|a| a.id == 2).unwrap().clone();
        let mut s = world(vec![op(10, 0, 1, 2)]);
        s.armies = vec![hunter];
        let mut g = start(&s);
        read(&mut g);
        assert_eq!(g.world.relations[0][1], 2, "the hero's attitude to faction 2 is written");
        let a = g.world.armies.iter().find(|a| a.id == 2).unwrap();
        assert_eq!(a.ai.relations, before.ai.relations, "the army's own row is not touched");
        assert_eq!(a.attitude, crate::rules::world::relation(crate::rules::world::player_attitude_to(&g.world.relations, 2), 1));
    }

    /// Opcode 9 sets the faction byte only: the owner and the attitudes stay as they are.
    #[test]
    fn opcode_9_changes_only_the_faction() {
        let mut s = world(vec![op(9, 2, 2, 0), op(9, -1, 4, 0)]);
        s.armies = vec![army(2, 12, 10, 1, &[troop(4, 0, 1)])];
        let mut fort = building(BuildingType::Fort, 9, 2, (1, 1));
        fort.relations = [2, 1, 0, 0];
        s.buildings = vec![fort];
        let mut plain = world(vec![]);
        plain.armies = vec![army(2, 12, 10, 1, &[troop(4, 0, 1)])];
        let mut plain_fort = building(BuildingType::Fort, 9, 2, (1, 1));
        plain_fort.relations = [2, 1, 0, 0];
        plain.buildings = vec![plain_fort];
        let plain = start(&plain);
        let a0 = plain.world.armies.iter().find(|a| a.id == 2).unwrap().clone();
        let l0 = plain.world.locations[0].clone();
        let mut g = start(&s);
        read(&mut g);
        let a = g.world.armies.iter().find(|a| a.id == 2).unwrap();
        assert_eq!(a.faction, 2);
        assert_eq!((a.ai.relations, a.attitude), (a0.ai.relations, crate::rules::world::relation(crate::rules::world::player_attitude_to(&g.world.relations, 2), 1)));
        let l = &g.world.locations[0];
        assert_eq!((l.faction, l.owner, l.attitude, l.relations), (4, crate::rules::world::Owner::Neutral, l0.attitude, l0.relations));
    }

    /// The beta's function 9 with mana 1 (beta fix97: 0x48b56b5): the group and the scenario's
    /// header row for it. An army takes the header's row for the group as its attitudes and its
    /// cached attitude follows; a building its row and its attitude; the player his row, with
    /// the armies' caches after it.
    #[test]
    fn beta_function_9_with_mana_1_writes_the_group_and_the_header_row() {
        // The army: faction 4, own attitude −2 (attitude −2). Group 2: the faction, the
        // header's row for it and the cached attitude (2 + 2) / 2 = 2.
        let mut s = world(vec![op(9, 2, 2, 1)]);
        s.armies = vec![army(2, 12, 10, -2, &[troop(4, 0, 1)])];
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        let a = g.world.armies.iter().find(|a| a.id == 2).unwrap();
        assert_eq!((a.faction, a.ai.relations, a.attitude), (2, [2, 3, 1, -2], 2));
        // The building: its row becomes the header's row for group 4, its attitude the row's
        // first byte.
        let mut s = world(vec![op(9, -1, 4, 1)]);
        s.buildings = vec![building(BuildingType::Fort, 9, 2, (1, 1))];
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        let l = &g.world.locations[0];
        assert_eq!((l.faction, l.relations, l.attitude), (4, [-2, -2, 1, 3], -2));
        // The player: his row becomes the header's row for group 3 and the armies' caches
        // follow. The faction-3 army with own attitude 1: its attitude 1 → 2.
        let mut s = world(vec![op(9, 0, 3, 1)]);
        s.armies = vec![army(2, 12, 10, 1, &[troop(4, 0, 1)])];
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        assert_eq!(g.world.relations[0], [1, 1, 3, 1], "the header's row for group 3");
        let a = g.world.armies.iter().find(|a| a.id == 2).unwrap();
        assert_eq!((a.faction, a.ai.relations, a.attitude), (3, [1, 0, 0, 0], 2), "the cached attitude follows the player's row");
    }

    /// The beta's function 9 with mana 1: gold 0 and 5 name no group (1–4 only), and a holder
    /// the scenario has no army or building for changes nothing.
    #[test]
    fn beta_function_9_drops_a_bad_group_and_a_holder_that_is_not_there() {
        let events = vec![op(9, 2, 0, 1), op(9, 2, 5, 1), op(9, 9, 2, 1), op(9, -9, 3, 1)];
        let mut s = world(events);
        s.armies = vec![army(2, 12, 10, -2, &[troop(4, 0, 1)])];
        s.buildings = vec![building(BuildingType::Fort, 9, 2, (1, 1))];
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        let a = g.world.armies.iter().find(|a| a.id == 2).unwrap();
        assert_eq!((a.faction, a.ai.relations, a.attitude), (4, [-2, 0, 0, 0], -2), "gold 0 and 5 name no group, army 9 is not there");
        let l = &g.world.locations[0];
        assert_eq!((l.faction, l.relations), (0, [0; 4]), "building 9 is not there");
    }

    /// The beta's function 9 with mana 1: an all-zero header table takes the editor's default,
    /// so the group still gets a row (the default's group-2 row, not zeros).
    #[test]
    fn beta_function_9_takes_the_default_table_when_the_header_is_all_zero() {
        let mut s = world(vec![op(9, 2, 2, 1)]);
        s.header.relations = [[0; 4]; 4];
        s.armies = vec![army(2, 12, 10, -2, &[troop(4, 0, 1)])];
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        let a = g.world.armies.iter().find(|a| a.id == 2).unwrap();
        assert_eq!((a.faction, a.ai.relations), (2, [2, 3, 1, -2]), "the default table's group-2 row");
    }

    /// The beta's function 9 with mana 1 reads the header's own table: after opcode 10 changed
    /// the player's live row, the group still writes the header's row for it.
    #[test]
    fn beta_function_9_uses_the_header_table_after_opcode_10_changed_the_players_row() {
        let s = world(vec![op(10, 0, 1, -3), op(9, 0, 3, 1)]);
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        assert_eq!(g.world.relations[0], [1, 1, 3, 1], "the header's row for group 3, not the changed one");
    }

    /// The beta's function 9 with any mana but 1, and on 1.2 with mana 1: the group alone, the
    /// header row untouched (beta fix97: 0x48b56b5 gates the row on mana 1).
    #[test]
    fn beta_function_9_with_other_mana_and_on_12_changes_the_group_only() {
        for (build, mana) in [(Build::CommunityBeta121, 0), (Build::CommunityBeta121, 2), (Build::Community12, 1)] {
            let mut s = world(vec![op(9, 2, 2, mana)]);
            s.armies = vec![army(2, 12, 10, -2, &[troop(4, 0, 1)])];
            let g = fire(build, &s, |_| {});
            let a = g.world.armies.iter().find(|a| a.id == 2).unwrap();
            assert_eq!((a.faction, a.ai.relations), (2, [-2, 0, 0, 0]), "{build:?} mana {mana}: the group only");
        }
    }

    /// The header table the beta's function 9 writes from survives a save and load: skipped in
    /// the save, the fresh world brings it back, so the scenario's own rows stay.
    #[test]
    fn beta_function_9_header_table_survives_a_save() {
        let mut s = world(vec![op(9, 0, 3, 1)]);
        s.header.relations = [[1, 1, 2, 3], [0, 1, 0, 2], [2, 0, 1, 0], [3, 2, 0, 1]];
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        // The header's row for group 3 is [2, 0, 1, 0]: the live row takes it.
        assert_eq!(g.world.relations[0], [2, 0, 1, 0]);
        assert_eq!(g.world.header_relations, s.header.relations);
        // The save and the load: the header's table is not saved, the fresh world brings it
        // back, the live row stays the save's.
        let json = serde_json::to_string(&g).unwrap();
        let mut h: Game = serde_json::from_str(&json).unwrap();
        h.content = g.content.clone();
        h.world.restore_statics(crate::rules::world::World::from_scenario(&s, &g.content)).unwrap();
        assert_eq!(h.world.header_relations, s.header.relations, "the scenario's table is back");
        assert_eq!(h.world.relations[0], [2, 0, 1, 0], "the live row is the save's");
    }

    /// A ship-summoning marker: a waiting army with leader 0xFE (0x4969b8 → Ship_Place 0x496ec4).
    fn ship_marker(id: u8, x: u16, y: u16) -> crate::dt::dtm::Army {
        let mut m = army(id, x, y, 1, &[]);
        m.leader_unit = crate::rules::world::SHIP_MARKER_LEADER;
        m.inactive = 1;
        m
    }

    fn ship_at(g: &Game) -> Option<((i32, i32), bool)> {
        g.ship.map(|s| (s.tile, s.aboard))
    }

    /// Activating a marker puts the one ship on its cell, land or water, without a terrain
    /// test; the marker stays waiting and never comes onto the map. A second summon moves the
    /// same ship (Razdor keeps one ship record).
    #[test]
    fn a_summoned_ship_marker_moves_the_one_ship_and_never_appears_on_the_map() {
        use crate::rules::events::EventWorld as _;
        let mut s = world(vec![]);
        s.armies = vec![ship_marker(5, 6, 4), ship_marker(6, 9, 7)];
        let mut g = start(&s);
        assert_eq!(ship_at(&g), None, "no ship before a summon");
        g.activate_army(5);
        assert_eq!(ship_at(&g), Some(((6, 4), false)), "on the marker's cell, ashore");
        g.activate_army(5);
        assert_eq!(ship_at(&g), Some(((6, 4), false)), "a second summon of the same marker: still one ship there");
        g.activate_army(6);
        assert_eq!(ship_at(&g), Some(((9, 7), false)), "the second marker moves the ship");
        assert!(g.world.armies.iter().all(|a| a.id != 5 && a.id != 6), "a marker never comes onto the map");
        assert_eq!(g.world.inactive.iter().filter(|a| a.ship_marker).count(), 2, "both stay waiting");
    }

    /// Deactivating a marker (0x496900 → Ship_Remove 0x49704c) takes its ship away.
    #[test]
    fn deactivating_a_ship_marker_removes_the_ship() {
        use crate::rules::events::EventWorld as _;
        let mut s = world(vec![]);
        s.armies = vec![ship_marker(5, 6, 4)];
        let mut g = start(&s);
        g.activate_army(5);
        g.deactivate_army(5);
        assert_eq!(ship_at(&g), None);
    }

    /// An ordinary waiting army still comes onto the map; the marker branch is only for 0xFE.
    #[test]
    fn an_ordinary_waiting_army_still_comes_onto_the_map() {
        use crate::rules::events::EventWorld as _;
        let mut s = world(vec![]);
        let mut waiting = army(7, 3, 3, 1, &[troop(4, 0, 1)]);
        waiting.inactive = 1;
        s.armies = vec![waiting];
        let mut g = start(&s);
        g.activate_army(7);
        assert!(g.world.armies.iter().any(|a| a.id == 7), "on the map");
        assert_eq!(ship_at(&g), None, "no ship for an ordinary army");
    }

    #[test]
    fn event_xp_goes_to_the_hero_as_it_is_and_new_levels_are_reported() {
        let mut gift = ev(EventKind::Global);
        gift.results.experience = 100;
        let mut g = start(&world(vec![gift]));
        let events = read(&mut g);
        // The knight of the test content needs 60, then 84: level 2 with 40 left.
        assert_eq!((g.squad[0].level, g.squad[0].xp), (2, 40));
        assert_eq!(g.squad[1].xp, 0, "only the hero");
        assert!(events.iter().any(|e| matches!(e, Event::LevelUp(0, 2))));
        let mut loss = ev(EventKind::Global);
        loss.results.experience = -50;
        let g = start(&world(vec![loss]));
        assert_eq!((g.squad[0].level, g.squad[0].xp), (1, 0), "negative XP does nothing");
    }

    #[test]
    fn level_conditions_count_from_zero() {
        let mut e = ev(EventKind::Global);
        (e.conditions.stats_check, e.conditions.level) = (1, 1);
        e.results.gold = 5;
        let mut g = start(&world(vec![e]));
        assert_eq!(g.gold, 100, "level 1 is the original's level 0");
        g.squad[0].level = 2;
        g.wait(1);
        read(&mut g);
        assert_eq!(g.gold, 105, "level 2 passes a level-1 condition");
    }

    /// The hand-over (0x4b5b64): the old hero's whole record replaces the new hero (wounds
    /// and class too); gold and mana are set; the old pack and army replace the new map's.
    #[test]
    fn the_next_map_starts_with_what_carries_over() {
        let mut g = start(&world(vec![]));
        g.squad[0].level = 4;
        g.squad[0].xp = 33;
        g.squad[0].hp -= 2;
        g.squad[0].items[0] = Some(ItemId(7));
        g.squad[1].level = 3;
        let mut dead = g.squad[1].clone();
        dead.hp = 0;
        let next = NextMap {
            experimental: Default::default(),
            name: "Road".into(),
            branch: None,
            gold: Some(70),
            mana: Some(9),
            fame: false,
            hero: g.squad[0].clone(),
            spells: Some(vec![2, 5]),
            hero_items: true,
            inventory: Some(vec![ItemId(7)].into()),
            army: Some(vec![Unit { unpaid: true, last_paid: 0, ..g.squad[1].clone() }, dead]),
            flags: String::new(),
            class: HeroClass::Knight,
            hero_name: None,
            figure: None,
            journal: crate::rules::journal::History::default(),
            chronicle: Default::default(),
        };
        // The next map's header takes it all.
        let mut all = world(vec![]);
        all.header.carry_over = [1; 7];
        let mut fresh = start(&all);
        fresh.pack = vec![ItemId(3)].into();
        let hp = g.squad[0].hp;
        fresh.apply_carry_over(&next);
        assert_eq!((fresh.squad[0].level, fresh.squad[0].xp, fresh.squad[0].hp), (4, 33, hp), "his wounds stay");
        assert_eq!(fresh.spells, vec![2, 5], "byte 3 keeps the spell book");
        assert_eq!(fresh.squad[0].items[0], Some(ItemId(7)), "byte 4: the hero's worn items");
        let now = fresh.clock.total_minutes() as u64;
        assert!(!fresh.squad[1].unpaid && fresh.squad[1].last_paid == now, "the army comes paid");
        assert_eq!((fresh.gold, fresh.mana), (70, 9), "set, not added");
        assert_eq!(fresh.squad.len(), 2, "the old army replaces the preset's; its dead are dropped");
        assert_eq!(fresh.squad[1].level, 3, "the army keeps its levels");
        assert_eq!(fresh.pack, vec![ItemId(7)], "the old pack replaces the new one");
        // Without the next map's bytes (РК4 has no pack and no army): level 1 with no XP and
        // this map's book, no worn items, this map's pack and preset army behind the old
        // hero, whatever the old map offered.
        let mut again = start(&world(vec![]));
        again.pack = vec![ItemId(3)].into();
        let book = again.spells.clone();
        let preset = again.squad.len();
        let gold = again.gold;
        again.apply_carry_over(&next);
        assert_eq!((again.squad[0].level, again.squad[0].xp), (1, 0));
        assert_eq!((again.spells.clone(), again.squad[0].items), (book, [None; crate::rules::items::MAX_SLOTS]));
        assert_eq!((again.gold, again.pack.items()), (gold, vec![ItemId(3)]));
        assert_eq!((again.squad.len(), again.pack.items()), (preset, vec![ItemId(3)]));
    }

    /// РК2's mines: a fort's own event asks for the peasants once the fort is the player's.
    /// Beating its garrison takes it but does not enter it (he stays on the cell he fought
    /// from, as the original: world.md §7.2, checked on РК1's ruins), so the event waits
    /// until he walks in.
    #[test]
    fn a_building_taken_from_its_garrison_runs_its_own_events_once_entered() {
        let mut mine = ev(EventKind::Local);
        let c = &mut mine.conditions;
        (c.buildings_check, c.buildings, c.buildings_owner) = (1, [1, 0, 0], [1, 0, 0]);
        mine.results.gold = 9;
        let mut s = world(vec![mine]);
        let mut fort = building(BuildingType::Fort, 5, 2, (1, 1));
        fort.garrison[0] = troop(4, 0, 1);
        (fort.faction, fort.relations) = (4, [-3, 0, 0, 0]);
        fort.event_slots[0] = 1;
        fort.event_count = 1;
        s.buildings = vec![fort];
        let mut g = start(&s);
        read(&mut g);
        let gold = g.gold;
        assert!(g.set_destination((5, 2)));
        walk(&mut g);
        assert!(matches!(g.foe, Some(Foe::Garrison(_))), "the garrison fights");
        let before = g.tile();
        let mut b = g.start_battle();
        b.begin();
        for f in b.fighters.iter_mut().filter(|f| f.team == crate::rules::battle::Team::Enemy) {
            f.hp = 0;
        }
        g.resolve_battle(&b);
        assert!(fired(&g.drain_events()).is_empty(), "not entered: its events wait");
        assert_eq!((g.tile(), g.location), (before, None), "outside, on the cell he fought from");
        assert!(g.world.locations[0].owned(), "taken");
        assert!(g.set_destination((5, 2)), "a click on it walks him in");
        let events = walk(&mut g);
        assert_eq!(g.tile(), (5, 2));
        assert_eq!(fired(&events), vec![1], "its event fires as he enters");
        // Its window opens once the event's is read; the gold changes at that OK.
        g.event_window_closed();
        assert!(g.gold >= gold + 9);
        assert_eq!(g.enter_waiting_building(), vec![Event::Arrived(0)]);
    }

    /// РК1 → РК2 → РК3: the next map starts with the carried army and the flags (the
    /// original stashes the flag string with the army, 4b5ef8, and puts it back, 4b5ff8)
    /// before its opening events run. РК2 opens with "the herald died" unless he came along,
    /// and РК3's king rewards the band beaten in РК2 by its flag.
    #[test]
    fn a_campaign_map_starts_with_the_carried_army_and_flags() {
        let mut band = ev(EventKind::Global);
        band.title = "Band%+Band".into();
        band.flags = crate::dt::dtm::FlagScript::from_title(&band.title);
        band.results.units_add = [4, 0, 0, 0];
        band.results.units_add_named = [1, 0, 0, 0];
        band.results.chained_event = 2;
        let mut win = ev(EventKind::Global);
        win.subordinate = 1;
        let mut s = world(vec![band, win]);
        s.header.victory_event = 2;
        s.next_map = "Next.DTm".into();
        s.header.carry_over = [1, 1, 1, 1, 1, 1, 1];
        s.named_characters = vec![crate::dt::dtm::NamedCharacter { unit: 4, name: "Herald".into() }];
        // The archmage's own preset, alone (an empty one would start him from the knight's).
        s.header.heroes[1] = hero(2, 2, 100, &[]);
        let mut g = Game::from_scenario(Arc::new(content()), &s, HeroClass::Archmage);
        read(&mut g);
        let next = g.next_map().expect("a victory with a next map");
        assert_eq!(next.flags, "Band\u{a0}");
        assert_eq!(next.class, HeroClass::Archmage);

        let mut died = ev(EventKind::Global);
        died.conditions.units_check = 1;
        (died.conditions.units, died.conditions.units_named, died.conditions.units_owner) = ([4, 0, 0], [1, 0, 0], [6, 0, 0]);
        let mut reward = ev(EventKind::Global);
        reward.title = "Reward%=Band".into();
        reward.flags = crate::dt::dtm::FlagScript::from_title(&reward.title);
        reward.results.gold = 5;
        let mut s2 = world(vec![died, reward]);
        s2.header.defeat_event = 1;
        s2.header.carry_over = [1; 7];
        s2.named_characters = s.named_characters.clone();
        let mut g2 = Game::from_campaign(Arc::new(content()), &s2, &next);
        assert_eq!(fired(&g2.drain_events()), vec![2], "the herald came along; the band's flag holds");
        assert_eq!(g2.script_end(), None);
        assert!(g2.script().unwrap().flag("Band"));
        assert_eq!(g2.archetype, 2);
        // The next map offers only the knight: Razdor fixes the original's bug, the carried
        // archmage starts on the knight's cell, not on cell (0, 0) of his empty preset.
        assert_eq!(g2.tile(), (2, 2));
        assert!(g2.squad.iter().any(|u| u.named == 1));

        // A restart (0x4b5ff8) starts the map again from that hand-over, the restart snapshot
        // a save keeps, not from the map's own preset.
        let (gold, units) = (g2.gold, g2.squad.len());
        g2.gold += 1000;
        g2.squad.truncate(1);
        let saved: Game = serde_json::from_value(serde_json::to_value(&g2).unwrap()).unwrap();
        assert_eq!(saved.carried, g2.carried);
        let mut again = saved.restart(Arc::new(content()), &s2);
        assert_eq!((again.gold, again.squad.len(), again.archetype), (gold, units, 2));
        assert!(again.squad.iter().any(|u| u.named == 1));
        assert_eq!(fired(&again.drain_events()), vec![2]);
        assert!(again.script().unwrap().flag("Band"));
        // A map started as a new game restarts from its preset, in the class it began with,
        // and its opening events run again (the herald joins).
        let fresh = g.restart(Arc::new(content()), &s);
        assert_eq!((fresh.carried.is_none(), fresh.archetype, fresh.squad.len()), (true, 2, 2));
    }

    /// The install's РК3 → РК4: РК4's header takes neither the pack nor the army (events.md
    /// §12: the next map's bytes 0x110–0x116), so the hero arrives with РК4's preset troops
    /// and pack, his own worn items still on him.
    #[test]
    fn rk4_takes_neither_the_army_nor_the_pack_of_rk3() {
        let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
        let dt = crate::dt::install::DtInstall::load(std::path::Path::new(&dir)).expect("install loads");
        let load = |prefix: &str| dt.maps.iter().find(|m| m.name.starts_with(prefix)).expect("map present").load().unwrap();
        let (rk3, rk4) = (load("РК3"), load("РК4"));
        assert_eq!(rk4.header.carry_over, [1, 1, 1, 1, 1, 0, 0]);
        let content = Arc::new(crate::rules::content::Content::from_dt(&dt));
        let mut g = Game::from_scenario(content.clone(), &rk3, HeroClass::Knight);
        g.pack = vec![ItemId(content.items[0].id)].into();
        g.squad[0].items[0] = Some(ItemId(content.items[0].id));
        g.gold = 1234;
        // A soldier hired on РК3.
        let soldier = UnitId(content.units[10].id);
        let free = content.formation.new_unit_slot(&g.squad.iter().map(|u| u.slot).collect::<Vec<_>>()).unwrap();
        g.squad.push(Unit::new(&content, soldier, free));
        let next = g.hand_over("РК4".into(), None);
        let preset = Game::from_scenario(content.clone(), &rk4, HeroClass::Knight);
        let g4 = Game::from_campaign(content, &rk4, &next);
        assert_eq!(g4.squad.len(), preset.squad.len(), "РК4's own preset army");
        assert_eq!(g4.pack, preset.pack, "РК4's own pack");
        assert_eq!(g4.gold, 1234, "byte 0: the gold");
        assert_eq!(g4.squad[0].items[0], g.squad[0].items[0], "byte 4: his worn items");
    }

    #[test]
    fn the_tutorial_ends_on_meeting_the_herald_and_hands_over_to_its_second_map() {
        // Обучающий1: victory event 21 «Встреча с королевским гонцом» fires on meeting army 11
        // and has its window; the next map, Обучающий2, is in the install, so the original
        // hands over to it once that window is read (events.md §11).
        let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
        let dt = crate::dt::install::DtInstall::load(std::path::Path::new(&dir)).expect("install loads");
        let load = |prefix: &str| dt.maps.iter().find(|m| m.name.starts_with(prefix)).expect("map present").load().unwrap();
        let t1 = load("Обучающий1");
        assert_eq!(t1.header.victory_event, 21);
        let win = &t1.events[20];
        assert_eq!((win.conditions.meet_army, win.message.is_empty()), (11, false));
        assert_eq!(t1.next_map.trim(), "Обучающий2.DTm");
        let content = Arc::new(crate::rules::content::Content::from_dt(&dt));
        let mut g = Game::from_scenario(content.clone(), &t1, HeroClass::Knight);
        g.script.as_mut().unwrap().end_for_test(EventOutcome::Victory(21));
        let next = g.next_map().expect("a next map after the victory");
        let stem = next.name.trim().strip_suffix(".DTm").unwrap();
        let entry = dt.maps.iter().find(|m| m.name == stem).expect("Обучающий2 in the install");
        let g2 = Game::from_campaign(content, &entry.load().unwrap(), &next);
        assert_eq!(g2.script_end(), None);
    }

    #[test]
    fn next_map_after_a_campaign_victory() {
        let mut branch = op(15, 3, 2, 0);
        branch.results.chained_event = 2;
        let mut win = ev(EventKind::Global);
        win.subordinate = 1;
        let mut s = world(vec![branch, win]);
        s.header.victory_event = 2;
        s.next_map = "0-0 Road".into();
        s.header.carry_over = [1, 0, 0, 1, 0, 1, 1];
        let mut g = start(&s);
        // The chained victory is decided at the branch window's OK (0x4ab1ec).
        read(&mut g);
        assert_eq!(g.script_end(), Some(ScriptEnd::Victory(2)));
        // Every unit's spell slots are wiped at the hand-over; the drain is the unit's.
        g.squad[1].spells[0] = Some(SpellSlot { spell: 1, until: u64::MAX });
        (g.squad[1].drain, g.squad[0].drain) = (20, 36);
        let next = g.next_map().unwrap();
        let army = next.army.clone().unwrap();
        assert_eq!((army[0].spells, army[0].drain, next.hero.drain), ([None; SPELL_SLOTS], 20, 36));
        assert_eq!(next.name, "3-2 Road");
        assert_eq!(next.branch, Some((3, 2)));
        // The hand-over offers everything; the next map's bytes choose (events.md §12).
        assert_eq!((next.gold, next.mana), (Some(100), Some(g.mana)));
        assert_eq!((next.hero.level, next.hero.xp), (1, 0));
        assert_eq!(army.len(), 1);
        assert!(next.inventory.is_some() && next.hero_items);
        assert_eq!(next.spells, Some(g.spells.clone()));

        // No branch: the scenario's next map; none before a victory.
        let mut win = ev(EventKind::Global);
        win.start_time = 624_354_300 + 120;
        let mut s = world(vec![win]);
        s.header.victory_event = 1;
        s.next_map = "Road".into();
        let mut g = start(&s);
        assert_eq!(g.next_map(), None);
        g.wait(4);
        read(&mut g);
        assert_eq!(g.next_map().map(|n| n.name), Some("Road".to_string()));
        assert_eq!(branch_name("Road", (4, 1)), "4-1");
        assert_eq!(branch_name("12-3.DTm", (4, 1)), "4-1.DTm");
    }
    /// Every string of the map has its double spaces collapsed at load (0x4b2aa1).
    #[test]
    fn map_strings_lose_their_double_spaces() {
        let mut e = ev(EventKind::Global);
        e.message = "Hail,   friend.".into();
        let mut s = world(vec![e]);
        let mut town = building(BuildingType::Town, 9, 2, (1, 1));
        town.name = "Old  Town".into();
        s.buildings = vec![town];
        let g = start(&s);
        assert_eq!(g.world.locations[0].name, "Old Town");
        assert_eq!(g.script().unwrap().event(1).unwrap().message, "Hail, friend.");
    }

    #[test]
    fn hero_name_escapes() {
        let g = start(&world(vec![]));
        let name = g.hero().name(&g.content).to_string();
        assert_eq!(g.fill_text("Hail, #HERONAME!\r\n"), format!("Hail, {name}!\n"));
        let mut g = g;
        g.set_hero_name("  Ivo ");
        assert_eq!(g.fill_text("#HERONAME the #HEROCLASS"), "Ivo the #HEROCLASS", "no other escape");
        g.set_hero_name(" ");
        assert_eq!(g.hero_name(), name, "an empty name is the class's");
    }

    #[test]
    fn shown_texts_quests_and_answers_are_in_the_chronicle_by_reference() {
        use crate::rules::chronicle::{EntryKind as K, TextRef};
        let mut g = start(&chronicle_map());
        g.chronicle.chapters[0].entries.clear();
        g.script_events(vec![
            EventOutcome::Fired { event: 2, message: true },
            EventOutcome::Fired { event: 3, message: false },
            EventOutcome::QuestAdded(4),
            EventOutcome::Question(5),
            EventOutcome::QuestCompleted { quest: 4, by: 6 },
        ]);
        let kinds: Vec<K> = g.chronicle.entries().map(|e| e.kind.clone()).collect();
        assert_eq!(
            kinds,
            vec![
                K::Text { text: TextRef::Event(2), answer: None },
                K::QuestTaken { quest: 4 },
                K::Text { text: TextRef::Event(5), answer: None },
                K::QuestDone { quest: 4 },
            ],
            "a silent event is not shown, so not kept"
        );
    }

    #[test]
    fn a_heros_level_up_is_in_the_chronicle_and_a_troops_is_not() {
        use crate::rules::chronicle::EntryKind as K;
        let mut g = start(&chronicle_map());
        g.chronicle.chapters[0].entries.clear();
        g.unit_gains(1, 100_000);
        assert!(g.chronicle.entries().all(|e| !matches!(e.kind, K::LevelUp { .. })), "a troop's level is not the hero's");
        g.unit_gains(0, 100_000);
        let level = g.squad[0].level;
        assert!(g.chronicle.entries().any(|e| e.kind == K::LevelUp { level }), "{:?}", g.chronicle.entries().collect::<Vec<_>>());
    }

    // --- Community Update beta 1.2.1, part 2: the world side of the beta opcodes -----------

    /// A game on `build`'s rules whose opening events have not run yet. `from_scenario` fires
    /// them during construction, so a record set after it comes after their effects; this
    /// lets [`fire`] set the record first.
    fn unstarted_on(build: Build, s: &Scenario) -> Game {
        let mut c = content();
        c.options.build = build;
        c.options.drain_rule = build.drain_rule();
        Game::unstarted(Arc::new(c), s, HeroClass::Knight)
    }

    /// The game's record set by `pre`, then the opening events run and their effects drain —
    /// as [`Game::from_scenario`] does, only with the record set before the scan instead of
    /// after it.
    fn fire(build: Build, s: &Scenario, pre: impl FnOnce(&mut Game)) -> Game {
        let mut g = unstarted_on(build, s);
        pre(&mut g);
        g.start_script();
        g.auto_promote_squad();
        read(&mut g);
        g
    }

    /// A game on `build` running the event `e`, with its record set by `pre` before the scan
    /// fires it.
    fn run_op(build: Build, e: DtEvent, pre: impl FnOnce(&mut Game)) -> Game {
        let s = world(vec![e]);
        fire(build, &s, pre)
    }

    /// A picture size table entry: the picture (kind, variant) and its footprint (w, h).
    type PictureSize = ((u8, u8), (i32, i32));

    /// [`fire`] with the content's picture size table extended by `sizes` — the table beta
    /// function 30 (0x48b6304) sizes a changed building's footprint from.
    fn fire_with(build: Build, s: &Scenario, sizes: &[PictureSize], pre: impl FnOnce(&mut Game)) -> Game {
        let mut c = content();
        c.options.build = build;
        c.options.drain_rule = build.drain_rule();
        c.picture_sizes.extend(sizes.iter().copied());
        let mut g = Game::unstarted(Arc::new(c), s, HeroClass::Knight);
        pre(&mut g);
        g.start_script();
        g.auto_promote_squad();
        read(&mut g);
        g
    }

    /// The beta's opcode 20 moves a scenario army (beta fix97: 0x48b3203): mana 1..=255
    /// names it, the column the XP, the row the gold, clamped to the map. An active army
    /// goes to the nearest free tile with its route dropped, its patrol centre moved along
    /// and its units' HP kept; an army not active yet only changes its start and its
    /// position; a defeated one stays. On 1.2 the opcode moves the player only.
    #[test]
    fn beta_opcode_20_moves_an_army_to_the_cell() {
        // The game the event runs on: army 3 at (5, 2) with two warriors hurt 20, on a
        // route with a patrol box; `inactive` keeps it off the map, `beaten` marks it beaten.
        let setup = |build: Build, inactive: bool, beaten: bool| {
            let mut s = world(vec![op(20, 9, 7, 3)]);
            s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 2)])];
            s.armies[0].inactive = inactive as u8;
            fire(build, &s, |g| {
                let a = if inactive { &mut g.world.inactive[0] } else { &mut g.world.armies[0] };
                a.path = vec![(1, 1), (2, 2)];
                a.box_centre = Some((12, 10));
                a.troops[0].hurt = 20;
                if beaten {
                    g.beaten_armies.insert(3);
                }
            })
        };
        // Mana 3 names army 3: it moves to column 9, row 7 — the grass is all passable, so
        // the place itself is the nearest free tile.
        let g = setup(Build::CommunityBeta121, false, false);
        let a = &g.world.armies[0];
        assert_eq!((a.tile(&g.world.map), a.post, a.patrol_centre()), ((9, 7), (9, 7), (9, 7)));
        assert!(a.path.is_empty(), "the route is dropped");
        assert_eq!(a.box_centre, None, "the patrol centre moves along");
        assert_eq!(a.troops[0].hurt, 20, "the units' HP is kept");
        // An army not active yet only changes its start and its position.
        let g = setup(Build::CommunityBeta121, true, false);
        let a = &g.world.inactive[0];
        assert_eq!((a.tile(&g.world.map), a.post), ((9, 7), (9, 7)));
        assert_eq!(a.path, vec![(1, 1), (2, 2)], "nothing else changes");
        // A defeated army stays.
        let g = setup(Build::CommunityBeta121, false, true);
        let a = &g.world.armies[0];
        assert_eq!(a.tile(&g.world.map), (5, 2));
        assert_eq!(a.path, vec![(1, 1), (2, 2)]);
        // The cell is clamped to the 16×12 map: (30, −4) becomes (15, 0).
        let mut s = world(vec![op(20, 30, -4, 3)]);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 2)])];
        let mut g = start_on(Build::CommunityBeta121, &s);
        read(&mut g);
        assert_eq!(g.world.armies[0].tile(&g.world.map), (15, 0));
        // On 1.2 the opcode moves the player only: the hero to (9, 7), the army stays.
        let g = setup(Build::Community12, false, false);
        assert_eq!(g.tile(), (9, 7));
        let a = &g.world.armies[0];
        assert_eq!(a.tile(&g.world.map), (5, 2));
        assert_eq!(a.troops[0].hurt, 20);
    }

    /// The beta's opcode 20 free-cell test (beta fix97: 0x48b3133): an active army takes the
    /// first cell of the rings 0..=4 around the place — each ring whole, row by row from the
    /// top left — that is on the map, not the player's, carries no army, hero or parked ship,
    /// and its own cost map allows: the ship map when it sails, the land map otherwise. When
    /// no cell is free that way the rings run again without the terrain, and when still
    /// nothing is free the army stays. The place IS its cell and nothing happens at all
    /// (beta fix97: 0x48b32a8).
    #[test]
    fn beta_opcode_20_the_army_takes_the_first_free_cell() {
        // The place itself is free: the army takes it, its route dropped.
        let mut s = world(vec![op(20, 9, 7, 3)]);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 2)])];
        let g = fire(Build::CommunityBeta121, &s, |g| {
            g.world.armies[0].path = vec![(1, 1), (2, 2)];
        });
        let a = &g.world.armies[0];
        assert_eq!((a.tile(&g.world.map), a.post), ((9, 7), (9, 7)));
        assert!(a.path.is_empty(), "the route is dropped");
        // The place taken by another army: the next cell in ring order — ring 1's top left.
        let mut s = world(vec![op(20, 9, 7, 3)]);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 2)]), army(4, 9, 7, -2, &[troop(4, 0, 2)])];
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        assert_eq!(g.world.armies[0].tile(&g.world.map), (8, 6));
        // The place is the player's cell — the hero at (2, 2) stands on it.
        let mut s = world(vec![op(20, 2, 2, 3)]);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 2)])];
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        assert_eq!(g.world.armies[0].tile(&g.world.map), (1, 1));
        // The place carries the hero's parked ship.
        let mut s = world(vec![op(20, 9, 7, 3)]);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 2)])];
        let g = fire(Build::CommunityBeta121, &s, |g| {
            g.ship = Some(Ship { tile: (9, 7), aboard: false });
        });
        assert_eq!(g.world.armies[0].tile(&g.world.map), (8, 6));
        // A ship army — it stands on water at the start (ai.md §13) — lands on the water
        // place; a land army does not: the water fails its cost map, ring 1's grass takes it.
        let mut s = world(vec![op(20, 9, 7, 3)]);
        set(&mut s, 5, 2, Surface::ShallowsFords);
        set(&mut s, 9, 7, Surface::ShallowsFords);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 2)])];
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        assert_eq!(g.world.armies[0].tile(&g.world.map), (9, 7), "the ship army lands on water");
        let mut s = world(vec![op(20, 9, 7, 3)]);
        set(&mut s, 9, 7, Surface::ShallowsFords);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 2)])];
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        assert_eq!(g.world.armies[0].tile(&g.world.map), (8, 6), "a land army does not");
        // Only blocked cells around — deep sea over the whole 9×9 of the rings: pass 1 finds
        // nothing, pass 2 puts the army on the blocked place itself.
        let mut s = world(vec![op(20, 9, 7, 3)]);
        for y in 3..=11 {
            for x in 5..=13 {
                set(&mut s, x, y, Surface::DeepSea);
            }
        }
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 2)])];
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        assert_eq!(g.world.armies[0].tile(&g.world.map), (9, 7), "pass 2: the blocked place");
        // Everything taken — the hero at (0, 0) and eight armies on the whole 3×3 map, the
        // moving one at (2, 2) among them: nothing found in either pass, it stays.
        let mut s = scenario(3, 3);
        s.header.heroes[0] = hero(0, 0, 100, &[troop(4, 0, 1)]);
        s.events = vec![op(20, 1, 1, 3)];
        s.armies = vec![
            army(3, 2, 2, -2, &[troop(4, 0, 2)]),
            army(4, 1, 0, -2, &[troop(4, 0, 2)]),
            army(5, 2, 0, -2, &[troop(4, 0, 2)]),
            army(6, 0, 1, -2, &[troop(4, 0, 2)]),
            army(7, 1, 1, -2, &[troop(4, 0, 2)]),
            army(8, 2, 1, -2, &[troop(4, 0, 2)]),
            army(9, 0, 2, -2, &[troop(4, 0, 2)]),
            army(10, 1, 2, -2, &[troop(4, 0, 2)]),
        ];
        let g = fire(Build::CommunityBeta121, &s, |g| {
            g.world.armies[0].path = vec![(0, 0)];
        });
        let a = &g.world.armies[0];
        assert_eq!(a.tile(&g.world.map), (2, 2), "nothing found: it stays");
        assert_eq!(a.path, vec![(0, 0)], "the route too");
        // The place IS its cell: nothing happens, the route and the patrol box too.
        let mut s = world(vec![op(20, 5, 2, 3)]);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 2)])];
        let g = fire(Build::CommunityBeta121, &s, |g| {
            let a = &mut g.world.armies[0];
            a.path = vec![(1, 1), (2, 2)];
            a.box_centre = Some((12, 10));
        });
        let a = &g.world.armies[0];
        assert_eq!((a.tile(&g.world.map), a.post), ((5, 2), (5, 2)));
        assert_eq!(a.path, vec![(1, 1), (2, 2)], "the route too");
        assert_eq!(a.box_centre, Some((12, 10)), "the patrol box too");
    }

    /// The beta's opcode 23 moves hit points (beta fix97: 0x47a2633): the mana percent of
    /// the maximum toward zero — ±100 is the whole maximum. A dead unit stays dead, one
    /// raised above zero lives again, the leader keeps one while another unit of the army
    /// lives, a garrison's or an off-map army's unit keeps one, and an army on the map with
    /// nobody left is removed as a beaten one. On 1.2 the opcode pokes bytes: nothing moves.
    #[test]
    fn beta_opcode_23_changes_hit_points_and_settles_the_dead() {
        // The hero at full and a warrior at 30 of 50, unpaid: −100 kills the warrior and
        // leaves the hero at one — the leader keeps one while another unit lived.
        let g = run_op(Build::CommunityBeta121, op(23, 0, -1, -100), |g| {
            g.squad[1].hp = 30;
            g.squad[1].unpaid = true;
        });
        assert_eq!(g.squad[0].hp, 1);
        assert_eq!(g.squad[1].hp, 0);
        assert_eq!(g.squad[1].died_at, Some(g.clock.total_minutes() as u64));
        assert!(!g.squad[1].unpaid, "the death is recorded as after a battle");
        // A dead unit raised above zero lives again, its death forgotten.
        let g = run_op(Build::CommunityBeta121, op(23, 0, -1, 100), |g| {
            g.squad[1].hp = 0;
            g.squad[1].died_at = Some(7);
        });
        assert_eq!((g.squad[1].hp, g.squad[1].died_at), (50, None), "raised above zero: it lives again");
        // Left at or below zero the corpse stays; the leader falls with the army when no
        // other unit lives (his own fall is the game's end, not recorded).
        let g = run_op(Build::CommunityBeta121, op(23, 0, -1, -100), |g| {
            g.squad[1].hp = 0;
            g.squad[1].died_at = Some(7);
        });
        assert_eq!((g.squad[1].hp, g.squad[1].died_at), (0, Some(7)), "the corpse stays");
        assert_eq!(g.squad[0].hp, 0);
        assert_eq!(g.squad[0].died_at, None, "the leader's fall is not recorded");
        // Two warriors of an army on the map: −100 kills both, and the army with nobody
        // left is removed as a beaten one.
        let mut s = world(vec![op(23, 3, -1, -100)]);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 2)])];
        let mut g = start_on(Build::CommunityBeta121, &s);
        read(&mut g);
        assert!(g.world.armies.iter().all(|a| a.id != 3), "the army with nobody left is removed");
        assert!(g.beaten_armies.contains(&3));
        assert!(g.world.respawns.iter().any(|r| r.army.id == 3));
        // Only the named slot dies; the army stays with its other unit.
        let mut s = world(vec![op(23, 3, 1, -100)]);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 2)])];
        let mut g = start_on(Build::CommunityBeta121, &s);
        read(&mut g);
        let t = &g.world.armies[0].troops;
        assert_eq!((t[0].alive(), t[1].alive()), (true, false));
        assert_eq!(t[1].died_at, Some(g.clock.total_minutes() as u64));
        assert_eq!(g.world.armies.len(), 1);
        // +100 fills the hurt: a troop at 30 of 50 is unhurt again.
        let mut s = world(vec![op(23, 3, 0, 100)]);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 1)])];
        let g = fire(Build::CommunityBeta121, &s, |g| {
            g.world.armies[0].troops[0].hurt = 20;
        });
        assert_eq!(g.world.armies[0].troops[0].hurt, 0);
        // A garrison's unit keeps one hit point: −100 leaves it at 1 of 50.
        let mut fort = building(BuildingType::Fort, 9, 2, (1, 1));
        fort.garrison[0] = troop(4, 0, 1);
        let mut s = world(vec![op(23, -1, 0, -100)]);
        s.buildings = vec![fort];
        let mut g = start_on(Build::CommunityBeta121, &s);
        read(&mut g);
        let l = g.world.locations.iter().find(|l| l.id == 1).unwrap();
        assert_eq!(l.garrison[0].hurt, 49, "the garrison's unit keeps one");
        assert_eq!(l.garrison[0].died_at, None);
        // An army off the map keeps one too.
        let mut s = world(vec![op(23, 4, -1, -100)]);
        s.armies = vec![army(4, 8, 9, -2, &[troop(4, 0, 1)])];
        s.armies[0].inactive = 1;
        let mut g = start_on(Build::CommunityBeta121, &s);
        read(&mut g);
        let t = &g.world.inactive[0].troops[0];
        assert_eq!((t.hurt, t.died_at), (49, None));
        // Mana 0 does nothing: the hurt stays as it is.
        let mut s = world(vec![op(23, 3, -1, 0)]);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 1)])];
        let g = fire(Build::CommunityBeta121, &s, |g| {
            g.world.armies[0].troops[0].hurt = 20;
        });
        assert_eq!(g.world.armies[0].troops[0].hurt, 20, "mana 0 changes no hit point");
        // On 1.2 opcode 23 pokes bytes like any other: no hit points change, the army stays.
        let mut s = world(vec![op(23, 3, -1, -100)]);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 2)])];
        let mut g = start_on(Build::Community12, &s);
        read(&mut g);
        assert!(g.world.armies.iter().any(|a| a.id == 3));
        assert!(g.world.armies[0].troops.iter().all(|t| t.alive()));
    }

    /// The beta's opcode 6 locks item cells (beta fix97: 0x48b5570): mode 2 puts every
    /// non-zero pick into its cell (an empty pick leaves the old item) and locks all four,
    /// 3 unlocks them with the items staying, 11–14 put the pick mode − 11 into the cell
    /// mode − 11 (an empty pick leaves the old item) and lock that cell either way, and 21–24
    /// unlock the cell mode − 21. Gold −1 is every slot of the first 12, 0..=11 that slot;
    /// the beta's selectors pick the units by kind or name first. A troop's wounds stay.
    /// On 1.2 a gold of −1 names no unit, so nothing happens.
    #[test]
    fn beta_opcode_6_locks_item_cells() {
        // Mode 2 over every slot: cell 0 and 2 take their picks, cell 1 keeps the old item.
        let mut e = op(6, 0, -1, 2);
        e.results.artifacts_add = [7, 0, 9, 0];
        let g = run_op(Build::CommunityBeta121, e, |g| {
            g.squad[1].items[1] = Some(ItemId(9));
        });
        assert_eq!(g.squad[0].items, [Some(ItemId(7)), None, Some(ItemId(9)), None, None, None]);
        assert_eq!(g.squad[1].items, [Some(ItemId(7)), Some(ItemId(9)), Some(ItemId(9)), None, None, None]);
        assert!(g.squad.iter().all(|u| u.locked == 0b1111));
        // Gold 1 is the warrior's slot only: the hero is not looked at.
        let mut e = op(6, 0, 1, 2);
        e.results.artifacts_add = [7, 0, 9, 0];
        let g = run_op(Build::CommunityBeta121, e, |_| {});
        assert_eq!(g.squad[0].locked, 0);
        assert_eq!(g.squad[1].locked, 0b1111);
        // Mode 3 unlocks all four with the items staying.
        let g = run_op(Build::CommunityBeta121, op(6, 0, 1, 3), |g| {
            g.squad[1].items = [Some(ItemId(7)), None, Some(ItemId(9)), None, None, None];
            g.squad[1].locked = 0b1111;
        });
        assert_eq!(g.squad[1].items, [Some(ItemId(7)), None, Some(ItemId(9)), None, None, None]);
        assert_eq!(g.squad[1].locked, 0);
        // Mode 12 (cell 1): the pick goes in, whatever the cell held, and the cell locks; an
        // empty pick only locks it.
        let mut e = op(6, 0, 1, 12);
        e.results.artifacts_add = [0, 7, 0, 0];
        let g = run_op(Build::CommunityBeta121, e, |_| {});
        assert_eq!((g.squad[1].items[1], g.squad[1].locked), (Some(ItemId(7)), 0b0010), "an empty cell takes the pick");
        let g = run_op(Build::CommunityBeta121, op(6, 0, 1, 12), |g| g.squad[1].items[1] = Some(ItemId(9)));
        assert_eq!((g.squad[1].items[1], g.squad[1].locked), (Some(ItemId(9)), 0b0010), "an empty pick only locks");
        let mut e = op(6, 0, 1, 12);
        e.results.artifacts_add = [0, 7, 0, 0];
        let g = run_op(Build::CommunityBeta121, e, |g| {
            g.squad[1].items[1] = Some(ItemId(9));
        });
        assert_eq!((g.squad[1].items[1], g.squad[1].locked), (Some(ItemId(7)), 0b0010));
        // Mode 21 unlocks cell 0.
        let g = run_op(Build::CommunityBeta121, op(6, 0, 1, 21), |g| {
            g.squad[1].locked = 0b1111;
        });
        assert_eq!(g.squad[1].locked, 0b1110);
        // The selector (gold 1004: every unit of kind 4): the warrior is looked at, the
        // hero (kind 1) is not.
        let selector = || {
            let mut e = op(6, 0, 1004, 2);
            e.results.artifacts_add = [7, 0, 9, 0];
            e
        };
        let g = run_op(Build::CommunityBeta121, selector(), |_| {});
        assert_eq!(g.squad[0].locked, 0, "the hero is not of kind 4");
        assert_eq!(g.squad[1].locked, 0b1111);
        // On 1.2 there is no selector: 1004 is past a unit slot, so nothing happens.
        let g = run_op(Build::Community12, selector(), |_| {});
        assert!(g.squad.iter().all(|u| u.locked == 0 && u.items.iter().all(|c| c.is_none())));
        // On 1.2 a gold of −1 names no unit either.
        let mut e = op(6, 0, -1, 2);
        e.results.artifacts_add = [7, 0, 9, 0];
        let g = run_op(Build::Community12, e, |_| {});
        assert!(g.squad.iter().all(|u| u.locked == 0 && u.items.iter().all(|c| c.is_none())));
        // A troop's cells lock as a unit's; its wounds stay as they are.
        let mut e = op(6, 3, -1, 2);
        e.results.artifacts_add = [7, 0, 9, 0];
        let mut s = world(vec![e]);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 2)])];
        let g = fire(Build::CommunityBeta121, &s, |g| {
            for t in g.world.armies[0].troops.iter_mut() {
                t.hurt = 20;
                t.worn[1] = Some(ItemId(9));
            }
        });
        for t in &g.world.armies[0].troops {
            assert_eq!(t.worn, [Some(ItemId(7)), Some(ItemId(9)), Some(ItemId(9)), None, None, None]);
            assert_eq!(t.locked, 0b1111);
            assert_eq!(t.hurt, 20, "the wounds stay");
        }
    }

    /// The beta's opcode 11 manages the units' spells (beta fix97: 0x48b5758): mode 1 adds
    /// every pick for good, 2 removes every pick, −N adds it until N hours of game time
    /// later (the original's N*6000 clock units are one hour, so −2 is 120 game minutes on).
    /// Adding drops the expired slots first; a spell already held keeps its later end; a new
    /// one takes the first free of the four slots, and none free leaves it out. On 1.2 the
    /// opcode sets the slots as they are — slot k takes entry k, a 0 empties it.
    #[test]
    fn beta_opcode_11_manages_unit_spells() {
        // The game's clock is moved to minute 1000 by the pre-step; the map start stays
        // 624_354_301, so the "for good" end is 624_510_889.
        let at_1000 = |g: &mut Game| {
            g.clock.set_total_minutes(1_000.0);
        };
        // Mode 1 adds every pick for good, the first free slot each; gold −1 every slot.
        let mut e = op(11, 0, -1, 1);
        e.results.spells_learned = [1, 2, 0, 0];
        let g = run_op(Build::CommunityBeta121, e, at_1000);
        let end = g.map_start() + crate::rules::magic::OPCODE_SPELL_END;
        assert_eq!(end, 624_510_889);
        for u in &g.squad {
            assert_eq!(u.spells, [Some(SpellSlot { spell: 1, until: end }), Some(SpellSlot { spell: 2, until: end }), None, None]);
        }
        // Adding drops the expired slot first; a spell already held keeps its later end.
        let mut e = op(11, 0, 1, 1);
        e.results.spells_learned = [1, 0, 0, 0];
        let g = run_op(Build::CommunityBeta121, e, |g| {
            at_1000(g);
            g.squad[1].spells = [
                Some(SpellSlot { spell: 5, until: 1_000 }),
                Some(SpellSlot { spell: 6, until: 1_500 }),
                Some(SpellSlot { spell: 1, until: 700_000_000 }),
                Some(SpellSlot { spell: 7, until: 2_000 }),
            ];
        });
        assert_eq!(g.squad[1].spells, [
            None,
            Some(SpellSlot { spell: 6, until: 1_500 }),
            Some(SpellSlot { spell: 1, until: 700_000_000 }),
            Some(SpellSlot { spell: 7, until: 2_000 }),
        ]);
        // No free slot: the new spell is left out.
        let mut e = op(11, 0, 1, 1);
        e.results.spells_learned = [1, 0, 0, 0];
        let g = run_op(Build::CommunityBeta121, e, |g| {
            at_1000(g);
            g.squad[1].spells = [
                Some(SpellSlot { spell: 5, until: 2_000 }),
                Some(SpellSlot { spell: 6, until: 2_000 }),
                Some(SpellSlot { spell: 7, until: 2_000 }),
                Some(SpellSlot { spell: 8, until: 2_000 }),
            ];
        });
        assert_eq!(g.squad[1].spells.iter().map(|s| s.as_ref().map(|s| s.spell)).collect::<Vec<_>>(), vec![Some(5), Some(6), Some(7), Some(8)]);
        // An instant spell acts at once and is not added as a lasting one.
        let mut c = content();
        c.options.build = Build::CommunityBeta121;
        c.spells = vec![crate::rules::content::testkit::spell(1, 0)];
        let mut g = Game::unstarted(Arc::new(c), &world(vec![]), HeroClass::Knight);
        g.unit_spells(Holder::Player, None, 1, &[1, 2]);
        assert_eq!(g.squad[1].spells.iter().flatten().map(|s| s.spell).collect::<Vec<_>>(), vec![2]);
        // Mode 2 removes every slot holding a pick.
        let mut e = op(11, 0, 1, 2);
        e.results.spells_learned = [5, 7, 0, 0];
        let g = run_op(Build::CommunityBeta121, e, |g| {
            at_1000(g);
            g.squad[1].spells = [
                Some(SpellSlot { spell: 5, until: 2_000 }),
                Some(SpellSlot { spell: 6, until: 2_000 }),
                Some(SpellSlot { spell: 7, until: 2_000 }),
                None,
            ];
        });
        assert_eq!(g.squad[1].spells, [None, Some(SpellSlot { spell: 6, until: 2_000 }), None, None]);
        // −2 adds it until two hours of game time later.
        let mut e = op(11, 0, -1, -2);
        e.results.spells_learned = [3, 0, 0, 0];
        let g = run_op(Build::CommunityBeta121, e, at_1000);
        for u in &g.squad {
            assert_eq!(u.spells[0], Some(SpellSlot { spell: 3, until: 1_120 }));
        }
        // An army's troops take the spells too.
        let mut e = op(11, 3, -1, 1);
        e.results.spells_learned = [1, 0, 0, 0];
        let mut s = world(vec![e]);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 2)])];
        let g = fire(Build::CommunityBeta121, &s, at_1000);
        let end = g.map_start() + crate::rules::magic::OPCODE_SPELL_END;
        assert!(g.world.armies[0].troops.iter().all(|t| t.spells[0] == Some(SpellSlot { spell: 1, until: end })));
        // On 1.2 the opcode sets the slots as they are: slot k takes entry k (a 0 empties
        // it), whatever the mana — the −2 sets the permanent end, not two hours.
        let mut e = op(11, 0, -1, -2);
        e.results.spells_learned = [3, 0, 0, 0];
        let g = run_op(Build::Community12, e, |g| {
            at_1000(g);
            g.squad[1].spells[1] = Some(SpellSlot { spell: 6, until: 2_000 });
        });
        assert_eq!(g.squad[1].spells, [Some(SpellSlot { spell: 3, until: end }), None, None, None], "the old slot is emptied");
    }

    /// The beta's opcode 11 instant spells (beta fix97: 0x48b2702): a `DeltaFixedHits`, a
    /// `DeltaPercentHits` or a `p-LifeLose` that is present and not zero acts at once
    /// (0x48b2786) in mode 1 and −N — a lasting one first takes a slot as the mode does,
    /// and no slot free leaves the spell out entirely. The drain acts on the first unit
    /// handled only; a garrison's or an off-map army's unit keeps one hit point; the dead
    /// are settled as after a battle. Mode 2 removes the picks without acting. On 1.2 the
    /// opcode sets the slots as they are and nothing acts.
    #[test]
    fn beta_opcode_11_instant_spells_act() {
        use crate::rules::content::{testkit as ck, SpellDef, Stat, StatMods};
        // Spell 1: +10 hits at once. Spell 2: +20 percent of the maximum at once. Spell 3:
        // −100 hits. Spell 4: p-LifeLose −50. Spell 5: −10 hits at once and an Initiative
        // bonus that lasts.
        let spells = vec![
            ck::spell(1, 0),
            SpellDef { delta_fixed_hits: None, delta_percent_hits: Some(20), ..ck::spell(2, 0) },
            SpellDef { delta_fixed_hits: Some(-100), ..ck::spell(3, 0) },
            SpellDef { delta_fixed_hits: None, life_lose_percent: Some(-50), ..ck::spell(4, 0) },
            SpellDef { delta_fixed_hits: Some(-10), add: StatMods::from([(Stat::Initiative, 1)]), ..ck::spell(5, 0) },
        ];
        let game = |build: Build, s: &Scenario| {
            let mut c = content();
            c.options.build = build;
            c.options.drain_rule = build.drain_rule();
            c.spells = spells.clone();
            let mut g = Game::unstarted(Arc::new(c), s, HeroClass::Knight);
            g.clock.set_total_minutes(1_000.0);
            g
        };
        let beta = Build::CommunityBeta121;
        // The "for good" end: the map start plus the opcode's absolute time.
        let end = game(beta, &world(vec![])).opcode_spell_end();
        assert_eq!(end, 624_510_889);
        // Heal fixed and percent: the +10 and the 20 percent of the maximum; neither spell
        // lasts, so no slot is taken.
        let mut g = game(beta, &world(vec![]));
        g.squad[0].hp = 20;
        g.squad[1].hp = 20;
        g.unit_spells(Holder::Player, None, 1, &[1, 2]);
        assert_eq!((g.squad[0].hp, g.squad[1].hp), (40, 40), "20 + 10 + 20 percent of 50");
        assert!(g.squad.iter().all(|u| u.spells.iter().all(|s| s.is_none())), "the spells do not last");
        // Damage that kills the warrior: the death is recorded as after a battle.
        let mut g = game(beta, &world(vec![]));
        g.squad[1].hp = 30;
        g.unit_spells(Holder::Player, Some(1), 1, &[3]);
        assert_eq!((g.squad[1].hp, g.squad[1].died_at), (0, Some(1_000)));
        assert_eq!(g.squad[0].hp, 50, "the other unit is not looked at");
        // A garrison's unit keeps one hit point.
        let mut fort = building(BuildingType::Fort, 9, 2, (1, 1));
        fort.garrison[0] = troop(4, 0, 1);
        let mut s = world(vec![]);
        s.buildings = vec![fort];
        let mut g = game(beta, &s);
        g.unit_spells(Holder::Building(1), None, 1, &[3]);
        let l = g.world.locations.iter().find(|l| l.id == 1).unwrap();
        assert_eq!((l.garrison[0].hurt, l.garrison[0].died_at), (49, None), "the garrison keeps one");
        // An army off the map keeps one too.
        let mut s = world(vec![]);
        s.armies = vec![army(4, 8, 9, -2, &[troop(4, 0, 1)])];
        s.armies[0].inactive = 1;
        let mut g = game(beta, &s);
        g.unit_spells(Holder::Army(4), None, 1, &[3]);
        let t = &g.world.inactive[0].troops[0];
        assert_eq!((t.hurt, t.died_at), (49, None));
        // An army on the map with everybody dead is removed as a beaten one.
        let mut s = world(vec![]);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 2)])];
        let mut g = game(beta, &s);
        g.unit_spells(Holder::Army(3), None, 1, &[3]);
        assert!(g.world.armies.iter().all(|a| a.id != 3), "the army with nobody left is removed");
        assert!(g.beaten_armies.contains(&3));
        // The drain acts on the first unit handled only: the hero is drained, the warrior
        // is left alone. His drain 50 cuts his maximum to 25 and the wounded HP follows the
        // maximum as [`Unit::follow_max`] does today: 25 × 25/50 = 12.
        let mut g = game(beta, &world(vec![]));
        g.unit_spells(Holder::Player, None, 1, &[4]);
        assert_eq!((g.squad[0].hp, g.squad[1].hp), (12, 50), "p-LifeLose −50 on the first unit");
        // A spell with both parts takes a slot and acts; with no slot free it does nothing
        // at all.
        let mut g = game(beta, &world(vec![]));
        g.squad[1].hp = 30;
        g.unit_spells(Holder::Player, Some(1), 1, &[5]);
        assert_eq!(g.squad[1].spells[0], Some(SpellSlot { spell: 5, until: end }), "the lasting part takes a slot");
        assert_eq!(g.squad[1].hp, 20, "the instant part hits");
        let mut g = game(beta, &world(vec![]));
        g.squad[1].hp = 30;
        g.squad[1].spells = [
            Some(SpellSlot { spell: 6, until: 2_000 }),
            Some(SpellSlot { spell: 7, until: 2_000 }),
            Some(SpellSlot { spell: 8, until: 2_000 }),
            Some(SpellSlot { spell: 9, until: 2_000 }),
        ];
        g.unit_spells(Holder::Player, Some(1), 1, &[5]);
        assert_eq!(g.squad[1].hp, 30, "no slot free: the spell does nothing at all");
        assert!(g.squad[1].spells.iter().all(|s| s.is_some_and(|s| s.until == 2_000)), "the slots stay");
        // −2 adds the lasting part until two hours of game time later, and the instant part
        // hits.
        let mut g = game(beta, &world(vec![]));
        g.squad[1].hp = 30;
        g.unit_spells(Holder::Player, Some(1), -2, &[5]);
        assert_eq!(g.squad[1].spells[0], Some(SpellSlot { spell: 5, until: 1_120 }));
        assert_eq!(g.squad[1].hp, 20);
        // The instant part counts from the maximum with the lasting part (0x4908a8 first): 25 of
        // 50 hits follow the doubled maximum to 50, then 20 percent of 100 come on top.
        let mut c = (*game(beta, &world(vec![])).content).clone();
        c.spells.push(SpellDef { delta_fixed_hits: None, delta_percent_hits: Some(20), percent: StatMods::from([(Stat::Hits, 100)]), ..ck::spell(6, 0) });
        let mut g = Game::unstarted(Arc::new(c), &world(vec![]), HeroClass::Knight);
        g.squad[1].hp = 25;
        g.unit_spells(Holder::Player, Some(1), 1, &[6]);
        assert_eq!((g.squad[1].max_hp(&g.content), g.squad[1].hp), (100, 70));
        // Mode 2 removes the picks without acting.
        let mut g = game(beta, &world(vec![]));
        g.squad[1].hp = 30;
        g.squad[1].spells = [Some(SpellSlot { spell: 5, until: 2_000 }), None, None, None];
        g.unit_spells(Holder::Player, Some(1), 2, &[5]);
        assert!(g.squad[1].spells.iter().all(|s| s.is_none()), "the pick is removed");
        assert_eq!(g.squad[1].hp, 30, "nothing acts");
        // On 1.2 the opcode sets the slots as they are (mana 1 goes to `set_spells`): the
        // instant spell takes its slot and nothing acts.
        let mut g = game(Build::Community12, &world(vec![]));
        g.squad[1].hp = 30;
        g.set_spells(Holder::Player, Some(1), &[1, 0, 0, 0]);
        assert_eq!(g.squad[1].spells[0], Some(SpellSlot { spell: 1, until: end }));
        assert_eq!(g.squad[1].hp, 30, "nothing acts on 1.2");
    }

    /// The beta's opcode 11 with mana 0 (beta fix97: 0x48b2702): the four slots are emptied
    /// first, then a lasting instant spell takes its own slot and acts, a pure instant one
    /// only acts, and the dead are settled as after a battle. On 1.2 the slots are set as
    /// they are and nothing acts.
    #[test]
    fn beta_opcode_11_mana_zero_empties_the_slots_and_acts() {
        use crate::rules::content::{testkit as ck, SpellDef, Stat, StatMods};
        // Spell 1: +10 hits at once. Spell 3: −100 hits. Spell 4: p-LifeLose −50. Spell 5:
        // −10 hits at once and an Initiative bonus that lasts.
        let spells = vec![
            ck::spell(1, 0),
            SpellDef { delta_fixed_hits: Some(-100), ..ck::spell(3, 0) },
            SpellDef { delta_fixed_hits: None, life_lose_percent: Some(-50), ..ck::spell(4, 0) },
            SpellDef { delta_fixed_hits: Some(-10), add: StatMods::from([(Stat::Initiative, 1)]), ..ck::spell(5, 0) },
        ];
        let game = |build: Build, s: &Scenario| {
            let mut c = content();
            c.options.build = build;
            c.options.drain_rule = build.drain_rule();
            c.spells = spells.clone();
            let mut g = Game::unstarted(Arc::new(c), s, HeroClass::Knight);
            g.clock.set_total_minutes(1_000.0);
            g
        };
        let beta = Build::CommunityBeta121;
        let end = game(beta, &world(vec![])).opcode_spell_end();
        // Mana 0 empties the old slots first: the lasting instant spell takes its own slot
        // and its instant part hits.
        let mut g = game(beta, &world(vec![]));
        g.squad[1].spells = [Some(SpellSlot { spell: 6, until: 2_000 }), Some(SpellSlot { spell: 7, until: 2_000 }), None, None];
        g.squad[1].hp = 30;
        g.set_spells(Holder::Player, Some(1), &[5, 0, 0, 0]);
        assert_eq!(g.squad[1].spells, [Some(SpellSlot { spell: 5, until: end }), None, None, None]);
        assert_eq!(g.squad[1].hp, 20, "the instant part hits");
        // With the picks [0, 5] it takes the first free slot (0x48b2695), not its own.
        let mut g = game(beta, &world(vec![]));
        g.set_spells(Holder::Player, Some(1), &[0, 5, 0, 0]);
        assert_eq!(g.squad[1].spells, [Some(SpellSlot { spell: 5, until: end }), None, None, None]);
        // A pure instant spell acts without taking a slot: the +10 heals the warrior.
        let mut g = game(beta, &world(vec![]));
        g.squad[1].hp = 30;
        g.set_spells(Holder::Player, Some(1), &[1, 0, 0, 0]);
        assert!(g.squad[1].spells.iter().all(|s| s.is_none()));
        assert_eq!(g.squad[1].hp, 40);
        // A kill through mana 0 is settled as after a battle.
        let mut g = game(beta, &world(vec![]));
        g.squad[1].hp = 30;
        g.set_spells(Holder::Player, Some(1), &[3, 0, 0, 0]);
        assert_eq!((g.squad[1].hp, g.squad[1].died_at), (0, Some(1_000)));
        // The drain acts on the first unit handled only: the hero's drain 50 cuts his
        // maximum to 25 and his HP follows it, 12.
        let mut g = game(beta, &world(vec![]));
        g.set_spells(Holder::Player, None, &[4, 0, 0, 0]);
        assert_eq!((g.squad[0].hp, g.squad[1].hp), (12, 50));
        // On 1.2 the slots are set as they are: the instant spell takes its slot and
        // nothing acts.
        let mut g = game(Build::Community12, &world(vec![]));
        g.squad[1].hp = 30;
        g.set_spells(Holder::Player, Some(1), &[1, 0, 0, 0]);
        assert_eq!(g.squad[1].spells[0], Some(SpellSlot { spell: 1, until: end }));
        assert_eq!(g.squad[1].hp, 30, "nothing acts on 1.2");
    }

    /// Opcode 13's negative mana on the beta (0xc27fc3): the unit's experience takes the mana
    /// off and may go below zero — the original lets it go negative — and its level and stats
    /// stay (gold −1 is the without-levels target). On 1.2 a negative gain is clamped to
    /// nothing, so the XP stays.
    #[test]
    fn beta_opcode_13_takes_negative_experience_off_the_units() {
        // The warrior at 100 XP: −30 leaves 70, its level and its stats stay.
        let g = run_op(Build::CommunityBeta121, op(13, 0, -1, -30), |g| {
            g.squad[1].xp = 100;
        });
        assert_eq!(g.squad[1].xp, 70);
        assert_eq!((g.squad[1].level, g.squad[1].hp), (1, 50), "the level and the stats stay");
        // Below zero: −200 off 100 leaves −100.
        let g = run_op(Build::CommunityBeta121, op(13, 0, -1, -200), |g| {
            g.squad[1].xp = 100;
        });
        assert_eq!(g.squad[1].xp, -100);
        // A single slot only: gold 1 is the warrior, the hero's XP stays.
        let g = run_op(Build::CommunityBeta121, op(13, 0, 1, -30), |g| {
            g.squad[0].xp = 100;
            g.squad[1].xp = 10;
        });
        assert_eq!((g.squad[0].xp, g.squad[1].xp), (100, -20), "10 − 30 goes below zero");
        // An army's troops take it too.
        let mut s = world(vec![op(13, 3, -1, -30)]);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 1)])];
        let g = fire(Build::CommunityBeta121, &s, |g| {
            g.world.armies[0].troops[0].xp = 100;
        });
        assert_eq!(g.world.armies[0].troops[0].xp, 70);
        // On 1.2 a negative gain is clamped to nothing: the XP stays.
        let g = run_op(Build::Community12, op(13, 0, -1, -30), |g| {
            g.squad[1].xp = 100;
        });
        assert_eq!(g.squad[1].xp, 100);
    }

    /// Opcode 13 with levels on the beta (0xc27fc3..0xc27fe7): the XP goes below zero and,
    /// while it stays there above level 1, the level drops one at a time, each drop giving
    /// back what the new lower level needs to rise (the testkit's table: 60 from level 1,
    /// 84 from level 2). Level 1 here is the exe's level 0 — the record numbers the first
    /// level 0 (+0x10) — so it keeps the debt below zero. Mana of 0 and above is the gain
    /// rule. On 1.2 the gold is the unit slot: 99 names none.
    #[test]
    fn beta_opcode_13_with_levels_drops_the_levels_and_keeps_the_debt() {
        // Level 3 at 0 XP with −200: down to level 1, −200 + 84 + 60 = −56. The maximum does
        // not grow with the level in the testkit's content, so the wounded HP stays.
        let g = run_op(Build::CommunityBeta121, op(13, 0, 99, -200), |g| {
            g.squad[1].level = 3;
            g.squad[1].hp = 30;
        });
        assert_eq!((g.squad[1].level, g.squad[1].xp), (1, -56));
        assert_eq!(g.squad[1].hp, 30);
        // Level 3 at 100 XP with −150: −50 left, one drop of 84 covers it: level 2, 34.
        let g = run_op(Build::CommunityBeta121, op(13, 0, 99, -150), |g| {
            g.squad[1].level = 3;
            g.squad[1].xp = 100;
        });
        assert_eq!((g.squad[1].level, g.squad[1].xp), (2, 34));
        // Level 1 keeps the debt: −100 with no level left to drop.
        let g = run_op(Build::CommunityBeta121, op(13, 0, 99, -100), |_| {});
        assert_eq!((g.squad[1].level, g.squad[1].xp), (1, -100));
        // A single slot: gold 101 is the slot 1 (+100, 0x48b2f2b), the hero's XP stays.
        let g = run_op(Build::CommunityBeta121, op(13, 0, 101, -200), |g| {
            g.squad[1].level = 3;
        });
        assert_eq!((g.squad[1].level, g.squad[1].xp), (1, -56));
        assert_eq!((g.squad[0].level, g.squad[0].xp), (1, 0), "the hero is not picked");
        // Mana of 0 and above is the gain rule: 60 lifts the warrior from level 1 to 2.
        let g = run_op(Build::CommunityBeta121, op(13, 0, 99, 60), |_| {});
        assert_eq!((g.squad[1].level, g.squad[1].xp), (2, 0));
        // An army's troops take it too: level 3 at 0 XP with −200 lands on level 1, −56.
        let mut s = world(vec![op(13, 3, 99, -200)]);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 1)])];
        let g = fire(Build::CommunityBeta121, &s, |g| {
            g.world.armies[0].troops[0].level = 3;
        });
        let t = &g.world.armies[0].troops[0];
        assert_eq!((t.level, t.xp), (1, -56));
        // On 1.2 gold 99 is the slot 99, none there: the level and the XP stay.
        let g = run_op(Build::Community12, op(13, 0, 99, -200), |g| {
            g.squad[1].level = 3;
        });
        assert_eq!((g.squad[1].level, g.squad[1].xp), (3, 0));
    }

    /// The XP below zero survives a save: the record holds it as it is.
    #[test]
    fn beta_opcode_13_negative_experience_survives_a_save() {
        use crate::rules::save::{self, SaveKind, ScenarioRef};
        let mut g = run_op(Build::CommunityBeta121, op(13, 0, 99, -200), |g| {
            g.squad[1].level = 3;
        });
        assert_eq!((g.squad[1].level, g.squad[1].xp), (1, -56));
        g.set_origin(ScenarioRef::Demo);
        let meta = save::meta_of(&g, SaveKind::Manual, "test").unwrap();
        let bytes = save::encode(&meta, &g).unwrap();
        let (_, loaded) = save::decode(&bytes).unwrap();
        assert_eq!((loaded.squad[1].level, loaded.squad[1].xp), (1, -56));
    }

    // --- Community Update beta 1.2.1, part 3: functions 22, 28, 29 and 31 on the game side ----

    /// The beta's function 22 (0x47a261c): opcode 22 with m == 0 switches the defeat off — a
    /// lost battle no longer ends the game, it takes the way back to the map, the events run
    /// at once and the units stay dead; any other m switches it on again. Community 1.2 does
    /// none of it: a lost battle still ends the game and no event runs after it.
    #[test]
    fn beta_function_22_switches_the_defeat_off() {
        // The revive: opcode 23 heals 100 percent to every unit, open only at 1 HP — on the
        // beta the hero's 0 HP holds it too, so it fires in the scan after the defeat.
        let mut revive = op(23, 0, -1, 100);
        revive.results.hero_one_hp = 1;
        let with_revive = {
            let mut s = world(vec![op(22, 0, 0, 0), revive]);
            s.armies = vec![army(2, 3, 2, -2, &[troop(4, 0, 1)])];
            s
        };
        let without = {
            let mut s = world(vec![op(22, 0, 0, 0)]);
            s.armies = vec![army(2, 3, 2, -2, &[troop(4, 0, 1)])];
            s
        };
        // A battle against the army, lost: every fighter of the player's falls.
        let lose = |g: &mut Game| {
            g.foe = Some(crate::rules::game::Foe::Army(0));
            let mut b = g.start_battle();
            b.begin();
            for f in b.fighters.iter_mut().filter(|f| f.team == crate::rules::battle::Team::Player) {
                f.hp = 0;
            }
            assert_eq!(g.resolve_battle(&b), crate::rules::game::BattleResult::Defeat);
        };
        // The beta: the switch is on, the lost battle does not end the game, and the revive
        // fires at once — the whole squad lives again.
        let mut g = start_on(Build::CommunityBeta121, &with_revive);
        assert_eq!(fired(&read(&mut g)), vec![1], "opcode 22 fires, the revive waits for the hero's HP");
        assert!(g.defeat_off);
        lose(&mut g);
        assert!(!g.army_fallen(), "the defeat is switched off");
        assert_eq!(g.script_end(), None, "no event declared the defeat");
        assert_eq!(fired(&read(&mut g)), vec![2], "the events run at once after the lost battle");
        assert!(g.squad.iter().all(|u| u.alive()), "the revive brings the whole squad back");
        assert_eq!(g.squad[1].hp, 50);
        assert!(g.squad.iter().all(|u| u.died_at.is_none()));
        // The switch on but nothing to revive: the units stay dead, the game does not end.
        let mut g = start_on(Build::CommunityBeta121, &without);
        assert_eq!(fired(&read(&mut g)), vec![1]);
        assert!(g.defeat_off);
        let now = g.clock.total_minutes() as u64;
        lose(&mut g);
        assert!(g.squad.iter().all(|u| !u.alive()), "the units stay dead");
        assert_eq!(g.squad[1].died_at, Some(now));
        assert!(!g.army_fallen(), "the defeat is switched off");
        assert_eq!(g.script_end(), None);
        assert!(read(&mut g).is_empty(), "no other event fires");
        // On 1.2 opcode 22 does none of it: the fallen army ends the game, no event runs.
        let mut g = start_on(Build::Community12, &with_revive);
        assert_eq!(fired(&read(&mut g)), vec![1], "the opcode fires, its effect is the beta's alone");
        assert!(!g.defeat_off);
        lose(&mut g);
        assert!(g.army_fallen(), "the army is fallen: the game is lost");
        assert_eq!(g.script_end(), None);
        assert!(read(&mut g).is_empty(), "no map event runs after a lost battle (events.md §11)");
    }

    /// A battle against a hero whose army has nobody alive is lost at once — no hang, no
    /// panic (beta fix97's function 22 keeps the game running with a dead army, so the
    /// battle itself must still settle). Community 1.2 loses it the same way.
    #[test]
    fn a_battle_with_a_dead_army_is_lost_at_once() {
        let fallen = |g: &mut Game| {
            let now = g.clock.total_minutes() as u64;
            for u in g.squad.iter_mut() {
                u.hp = 0;
            }
            g.squad[1].died_at = Some(now);
        };
        let scenario = {
            let mut s = world(vec![op(22, 0, 0, 0)]);
            s.armies = vec![army(2, 3, 2, -2, &[troop(4, 0, 1)])];
            s
        };
        let fight = |g: &mut Game| {
            g.foe = Some(crate::rules::game::Foe::Army(0));
            let mut b = g.start_battle();
            b.begin();
            assert!(matches!(b.outcome(), crate::rules::battle::Outcome::Defeat), "lost at once");
            assert_eq!(g.resolve_battle(&b), crate::rules::game::BattleResult::Defeat);
        };
        // The beta: the opening scan switches the defeat off while the army is alive, then
        // the army falls: the battle is lost at once, the game goes on.
        let mut g = fire(Build::CommunityBeta121, &scenario, |_| {});
        assert!(g.defeat_off);
        fallen(&mut g);
        assert!(!g.army_fallen(), "the switch holds the game open");
        fight(&mut g);
        assert!(!g.army_fallen());
        assert!(read(&mut g).is_empty());
        // On 1.2: the same battle, the same loss, the fallen army stays fallen.
        let mut g = fire(Build::Community12, &scenario, |_| {});
        assert!(!g.defeat_off);
        fallen(&mut g);
        assert!(g.army_fallen());
        fight(&mut g);
        assert!(g.army_fallen());
    }

    /// The beta's function 28 (0x48b5b3d): opcode 28 passes the building |x| to its new owner
    /// g — −1 to no owner with the faction neutral, 0 to the player, 1..=255 to that army's
    /// owner with its faction (an AI army without a home takes it as its home); x == 0, no
    /// such building, a g below −1 or an army that is not there: nothing. Community 1.2 does
    /// none of it.
    #[test]
    fn beta_function_28_passes_a_building_to_its_new_owner() {
        use crate::rules::world::Owner;
        // The village at (9, 2): the only building, so id 1 at index 0. Army 2 waits hostile,
        // without a home. The game starts with the village the player's and cleared.
        let setup = |x: i16, g: i16, build: Build, first: Option<Owner>| {
            let mut s = world(vec![op(28, x, g, 0)]);
            s.buildings = vec![building(BuildingType::Village, 9, 2, (1, 1))];
            s.armies = vec![army(2, 12, 10, -2, &[troop(4, 0, 1)])];
            fire(build, &s, |g| {
                g.world.give_to_player(0);
                g.world.locations[0].cleared = true;
                if let Some(o) = first {
                    g.world.locations[0].owner = o;
                }
            })
        };
        let sides = |g: &Game| {
            let l = &g.world.locations[0];
            (l.owner, l.faction, l.attitude, l.relations, l.cleared)
        };
        let player = (Owner::Player, 1, 3, [3, 2, 1, -2], true);
        // g == −1: no owner, the faction neutral as code has for unowned; cleared stays.
        let g = setup(1, -1, Build::CommunityBeta121, None);
        assert_eq!(sides(&g), (Owner::Neutral, 3, 0, [0; 4], true));
        // g == 0: the player's, with his faction and attitudes (the first gave it to army 2).
        let g = setup(1, 0, Build::CommunityBeta121, Some(Owner::Army(2)));
        assert_eq!(sides(&g), player);
        // g == 2: army 2's owner with its faction; the army without a home takes it.
        let g = setup(1, 2, Build::CommunityBeta121, None);
        assert_eq!(sides(&g), (Owner::Army(2), 4, -2, [-2, 0, 0, 0], false));
        assert_eq!(g.world.armies[0].home, Some(0));
        // x a negative: the building |x|, as the function reads it.
        let g = setup(-1, -1, Build::CommunityBeta121, None);
        assert_eq!(sides(&g), (Owner::Neutral, 3, 0, [0; 4], true));
        // x == 0, no such building, a g below −1, an army that is not there: nothing.
        for (x, owner) in [(0, 0), (5, 0), (1, -2), (1, 200)] {
            let g = setup(x, owner, Build::CommunityBeta121, None);
            assert_eq!(sides(&g), player, "x {x}, g {owner} changes nothing");
        }
        // On 1.2 the opcode does none of it.
        let g = setup(1, 2, Build::Community12, None);
        assert_eq!(sides(&g), player);
    }

    /// The beta's function 29 (0x48b62d1): opcode 29 marks the player (x == 0) or an army
    /// (x == 1..=255) "serving without pay" at g > 0, clears the mark at g == 0. Community
    /// 1.2 does none of it.
    #[test]
    fn beta_function_29_marks_serving_without_pay() {
        use crate::rules::events::EventWorld as _;
        let mut s = world(vec![op(29, 0, 1, 0), op(29, 2, 1, 0)]);
        s.armies = vec![army(2, 12, 10, -2, &[troop(4, 0, 1)])];
        let mut g = start_on(Build::CommunityBeta121, &s);
        read(&mut g);
        assert!(g.free_pay, "the player's mark is set");
        assert!(g.world.armies[0].free_pay, "the army's mark is set");
        // g == 0 clears: the marks go off one by one.
        g.set_free_pay(0, false);
        assert!(!g.free_pay);
        g.set_free_pay(2, false);
        assert!(!g.world.armies[0].free_pay);
        // An army that is not there (99) and x below 1 (−1): nothing changes.
        g.set_free_pay(0, true);
        g.set_free_pay(2, true);
        g.set_free_pay(99, true);
        g.set_free_pay(-1, true);
        assert!(g.free_pay && g.world.armies[0].free_pay);
        // On 1.2 the opcode does none of it.
        let mut g = start_on(Build::Community12, &s);
        read(&mut g);
        assert!(!g.free_pay);
        assert!(g.world.armies.iter().all(|a| !a.free_pay));
    }

    /// The beta's function 31 (0x48b5bf1, 0x48b2b4b): opcode 31 saves the reward rules —
    /// g 1..=4 replaces the rule of the same target and kind (a new one joins the list),
    /// g == 0 with m == −1 removes the rules of x (all of them when x == 0); any other g
    /// does nothing. [`Game::reward_rule`] reads them: the target's own rule when it has one
    /// (a value below 0 reads as none, the general is not asked), else the general's.
    /// Community 1.2 does none of it.
    #[test]
    fn beta_function_31_saves_the_reward_rules() {
        let rules = |events: Vec<DtEvent>| {
            let s = world(events);
            fire(Build::CommunityBeta121, &s, |_| {})
        };
        // The same target and kind: the rule is replaced, not joined.
        assert_eq!(rules(vec![op(31, 2, 1, 30), op(31, 2, 1, 70)]).reward_rules, vec![(2, 1, 70)]);
        // Other targets and kinds join the list: an army, a building (a negative target),
        // the general.
        assert_eq!(rules(vec![op(31, 2, 1, 30), op(31, -1, 3, 50), op(31, 0, 2, 20)]).reward_rules, vec![(2, 1, 30), (-1, 3, 50), (0, 2, 20)]);
        // g == 0 with another m, and any other g: nothing.
        assert_eq!(rules(vec![op(31, 2, 1, 30), op(31, 2, 5, 30), op(31, 2, 0, 5)]).reward_rules, vec![(2, 1, 30)]);
        // g == 0 with m == −1 removes the rules of x...
        assert_eq!(rules(vec![op(31, 2, 1, 30), op(31, -1, 3, 50), op(31, 2, 0, -1)]).reward_rules, vec![(-1, 3, 50)]);
        // ...and all of them when x == 0.
        assert!(rules(vec![op(31, 2, 1, 30), op(31, 0, 0, -1)]).reward_rules.is_empty());
        // On 1.2 the opcode does none of it.
        let s = world(vec![op(31, 2, 1, 30), op(31, 0, 0, -1)]);
        assert!(fire(Build::Community12, &s, |_| {}).reward_rules.is_empty());
        // The lookup: the target's own rule when it has one, else the general's; a value
        // below 0 reads as none and the general is not asked then.
        let g = fire(Build::CommunityBeta121, &world(vec![]), |g| {
            g.reward_rules = vec![(2, 1, 30), (0, 1, 10), (3, 2, -5), (0, 2, 40), (5, 4, 60)];
        });
        assert_eq!(g.reward_rule(2, 1), Some(30), "the target's own");
        assert_eq!(g.reward_rule(5, 1), Some(10), "the general when the target has none");
        assert_eq!(g.reward_rule(0, 1), Some(10), "the general itself");
        assert_eq!(g.reward_rule(3, 2), None, "the own value below 0 reads as none");
        assert_eq!(g.reward_rule(0, 2), Some(40));
        assert_eq!(g.reward_rule(2, 3), None);
        assert_eq!(g.reward_rule(0, 3), None);
        // Kind 4 (0x48b46e6) reads like the others: the target's own rule, and none when it
        // has none and no general stands behind it.
        assert_eq!(g.reward_rule(5, 4), Some(60));
        assert_eq!(g.reward_rule(6, 4), None);
    }

    // --- Community Update beta 1.2.1, part 3: the map function 32, the building editor ------

    /// The function 32's content (0x48b5d84): the testkit's units 1–5 and items 7 and 9, an
    /// undead unit 6 and ordinary units 7 and 8, and the spells 1 to 8.
    fn f32_content() -> crate::rules::content::Content {
        use crate::rules::content::{testkit as ck, Content, Nature, UnitDef};
        let base = content();
        let mut units = base.units.clone();
        units.push(UnitDef { nature: Nature::Undead, ..ck::warrior(6, 8, 3) });
        units.push(ck::warrior(7, 6, 2));
        units.push(ck::warrior(8, 7, 2));
        let spells: Vec<_> = (1..=8).map(|id| ck::spell(id, 0)).collect();
        Content::new(units, base.items, spells, base.options, base.formation)
    }

    /// The function 32's map: the market (id 1) at (5, 5), the town (id 2) at (8, 5) and the
    /// ruins (id 3) at (11, 5), the knight at (2, 2).
    fn f32_scenario() -> Scenario {
        let mut s = world(vec![]);
        s.buildings = vec![
            building(BuildingType::Market, 5, 5, (1, 1)),
            building(BuildingType::Town, 8, 5, (1, 1)),
            building(BuildingType::Ruins, 11, 5, (1, 1)),
        ];
        s
    }

    /// A game on the function 32's content and `build`'s rules.
    fn f32_game(build: Build, s: &Scenario) -> Game {
        let mut c = f32_content();
        c.options.build = build;
        c.options.drain_rule = build.drain_rule();
        Game::from_scenario(Arc::new(c), s, HeroClass::Knight)
    }

    /// As [`fire`], on the function 32's content: the opening events run and their effects
    /// drain.
    fn f32_fire(build: Build, s: &Scenario) -> Game {
        let mut c = f32_content();
        c.options.build = build;
        c.options.drain_rule = build.drain_rule();
        let mut g = Game::unstarted(Arc::new(c), s, HeroClass::Knight);
        g.start_script();
        g.auto_promote_squad();
        read(&mut g);
        g
    }

    /// The beta's function 32 (0x48b5d84): x == 0, no such building, a ruin, a g below 0, in
    /// 11..=1000 or above 1999: nothing; a negative x reads the building |x|.
    #[test]
    fn beta_function_32_touches_nothing_outside_its_range() {
        let mut g = f32_game(Build::CommunityBeta121, &f32_scenario());
        let quiet = |g: &Game| {
            assert!(g.building_rules.is_empty());
            for l in &g.world.locations {
                assert!(l.shop.is_none() && l.spells.is_empty() && l.recruits.is_empty() && !l.recruit_all_types, "building {} changed", l.id);
            }
        };
        quiet(&g);
        let cases: [(i16, i16, i16); 6] = [(0, 0, 0), (0, 1004, 5), (99, 0, 5), (3, 0, 5), (3, 1004, 5), (3, 4, 7)];
        for (x, mode, m) in cases {
            g.edit_building(x, mode, m, &[7], &[1]);
        }
        quiet(&g);
        for mode in [-1i16, 11, 500, 1000, 2000, 10000, i16::MIN, i16::MAX] {
            g.edit_building(1, mode, 5, &[7], &[1]);
        }
        quiet(&g);
        // A negative x reads the building |x|: the town (id 2) takes the kind 4.
        g.edit_building(-2, 1004, 5, &[], &[]);
        assert_eq!(g.world.locations[1].recruits, vec![crate::rules::world::Recruit { unit: UnitId(4), stock: Some(5), max: 5, progress: 0, slot: 0 }]);
    }

    /// The beta's function 32, g 0: each good to its first free place, marked as placed by the
    /// event; the item the install does not have dropped; each spell when it is not already
    /// taught and fewer than six stand there. The event gives nothing to the hero or the army.
    #[test]
    fn beta_function_32_places_goods_and_spells_on_a_building() {
        use crate::rules::town::{tabs, Tab};
        let mut g = f32_game(Build::CommunityBeta121, &f32_scenario());
        g.edit_building(1, 0, 0, &[7, 99, 9], &[1, 1, 2, 3, 4, 5, 6, 7, 8]);
        let l = &g.world.locations[0];
        let shop = l.shop.as_ref().unwrap();
        assert_eq!(shop.places[0], Some(crate::rules::world::Good { item: ItemId(7), fixed: true }));
        assert_eq!(shop.places[1], Some(crate::rules::world::Good { item: ItemId(9), fixed: true }));
        assert!(shop.places[2..].iter().all(|p| p.is_none()), "the 99 is dropped, the goods take the first free places");
        assert_eq!(l.spells, vec![1, 2, 3, 4, 5, 6], "the duplicate and the two past the six are dropped");
        // The market and the sanctuary stand; nothing goes to the hero or the army.
        let tabs = tabs(l, &g.content);
        assert!(tabs.contains(&Tab::Market) && tabs.contains(&Tab::Sanctuary));
        assert!(g.pack.is_empty() && g.squad.iter().all(|u| u.items.iter().all(|i| i.is_none())));
    }

    /// The beta's function 32, g 1: the listed goods go, marked or not, every copy, and the
    /// listed spells too; the market closes with its last good.
    #[test]
    fn beta_function_32_removes_the_listed_goods_and_spells() {
        let mut g = f32_game(Build::CommunityBeta121, &f32_scenario());
        g.edit_building(1, 0, 0, &[7, 7], &[1, 2]);
        g.world.locations[0].shop.as_mut().unwrap().places[5] = Some(crate::rules::world::Good { item: ItemId(9), fixed: true });
        g.edit_building(1, 1, 0, &[7, 9], &[2]);
        let l = &g.world.locations[0];
        assert!(l.shop.is_none(), "the last good gone and no random place: the market closes");
        assert_eq!(l.spells, vec![1], "spell 2 goes, the 1 stays");
    }

    /// The beta's function 32, g 2 and g 3: g 2 clears all the goods when the event has any
    /// and all the spells when it has any, then adds as g 0; g 3 clears the goods unless m == 2
    /// and the spells unless m == 1, and adds nothing.
    #[test]
    fn beta_function_32_resets_the_goods_and_the_spells() {
        let mut g = f32_game(Build::CommunityBeta121, &f32_scenario());
        g.edit_building(1, 0, 0, &[7, 9], &[1, 2]);
        // g 2 with goods and spells in the event: both lists go, then the listed ones come.
        g.edit_building(1, 2, 0, &[7], &[3]);
        let l = &g.world.locations[0];
        assert_eq!(l.shop.as_ref().unwrap().places[0], Some(crate::rules::world::Good { item: ItemId(7), fixed: true }));
        assert!(l.shop.as_ref().unwrap().places[1..].iter().all(|p| p.is_none()));
        assert_eq!(l.spells, vec![3]);
        // g 2 with only spells in the event: the goods stay.
        g.edit_building(1, 2, 0, &[], &[4]);
        assert_eq!(g.world.locations[0].shop.as_ref().unwrap().places[0], Some(crate::rules::world::Good { item: ItemId(7), fixed: true }));
        assert_eq!(g.world.locations[0].spells, vec![4]);
        // g 3 with m == 0: both go, nothing is added — the market closes with the goods.
        g.edit_building(1, 0, 0, &[9], &[5]);
        g.edit_building(1, 3, 0, &[], &[]);
        assert!(g.world.locations[0].shop.is_none());
        assert!(g.world.locations[0].spells.is_empty());
        // g 3 with m == 1: the goods go, the spells stay.
        g.edit_building(1, 0, 0, &[7], &[1, 2]);
        g.edit_building(1, 3, 1, &[], &[]);
        assert!(g.world.locations[0].shop.is_none());
        assert_eq!(g.world.locations[0].spells, vec![1, 2]);
        // g 3 with m == 2: the spells go, the goods stay and the market stands.
        g.edit_building(1, 0, 0, &[7], &[3]);
        g.edit_building(1, 3, 2, &[], &[]);
        let l = &g.world.locations[0];
        assert!(l.spells.is_empty());
        assert_eq!(l.shop.as_ref().unwrap().places[0], Some(crate::rules::world::Good { item: ItemId(7), fixed: true }));
    }

    /// The beta's function 32, g 4..=7: the random places (m clamped to 0..=12, m <= 0 also
    /// removing the unmarked goods), the price window (m below 0 reading 0), the install's own
    /// default for a highest price of 0 with random places, and the restock at once on g 4 and
    /// g 7 and when the building had no market yet.
    #[test]
    fn beta_function_32_sets_the_random_places_the_prices_and_restocks() {
        let mut g = f32_game(Build::CommunityBeta121, &f32_scenario());
        let now = g.clock.total_minutes() as u64;
        // g 4 on the market: 20 clamps to 12; the building had no market, so the restock runs
        // at once and the timer stands 12 hours on. The 0 highest price takes the install's own
        // default (the dearest item's Cost here, 100). The draws find a single candidate and
        // give up: no good is stocked.
        g.edit_building(1, 4, 20, &[], &[]);
        let shop = g.world.locations[0].shop.as_ref().unwrap();
        assert_eq!(shop.random, 12);
        assert_eq!(shop.timer, now + 720);
        assert_eq!(shop.price, (0, 100));
        assert!(shop.places.iter().all(|p| p.is_none()));
        // g 4 with m <= 0: no random places, the unmarked goods go, the marked stay.
        g.edit_building(1, 0, 0, &[7], &[]);
        g.edit_building(1, 4, -1, &[], &[]);
        let shop = g.world.locations[0].shop.as_ref().unwrap();
        assert_eq!(shop.random, 0);
        assert_eq!(shop.places[0], Some(crate::rules::world::Good { item: ItemId(7), fixed: true }));
        // g 5 and g 6: the price window, m below 0 reading 0; with no random place the 0
        // highest price stays.
        g.edit_building(1, 5, 90, &[], &[]);
        assert_eq!(g.world.locations[0].shop.as_ref().unwrap().price, (90, 100));
        g.edit_building(1, 6, 500, &[], &[]);
        assert_eq!(g.world.locations[0].shop.as_ref().unwrap().price, (90, 500));
        g.edit_building(1, 5, -3, &[], &[]);
        assert_eq!(g.world.locations[0].shop.as_ref().unwrap().price, (0, 500));
        g.edit_building(1, 6, -1, &[], &[]);
        assert_eq!(g.world.locations[0].shop.as_ref().unwrap().price, (0, 0));
        // g 7: the restock at once — the timer, pushed far out, comes back 12 hours on.
        g.edit_building(1, 4, 2, &[], &[]);
        g.world.locations[0].shop.as_mut().unwrap().timer = now + 5000;
        g.edit_building(1, 7, 0, &[], &[]);
        assert_eq!(g.world.locations[0].shop.as_ref().unwrap().timer, now + 720);
    }

    /// The beta's function 32, g 8 and g 9: the rule (building, kind, m) joins the list on
    /// the Game, a rule already there is not joined twice, m == 0 removes every rule of that
    /// kind for the building; any m is saved, only 1..=10 has effect at a restock.
    #[test]
    fn beta_function_32_saves_the_building_trade_rules() {
        let mut g = f32_game(Build::CommunityBeta121, &f32_scenario());
        g.edit_building(1, 8, 7, &[], &[]);
        g.edit_building(1, 8, 8, &[], &[]);
        g.edit_building(1, 8, 7, &[], &[]);
        g.edit_building(2, 9, 3, &[], &[]);
        assert_eq!(g.building_rules, vec![(1, 8, 7), (1, 8, 8), (2, 9, 3)]);
        // m == 0 removes every rule of that kind for the building.
        g.edit_building(1, 8, 0, &[], &[]);
        assert_eq!(g.building_rules, vec![(2, 9, 3)]);
        // A ruin and a building that is not there: nothing.
        g.edit_building(3, 8, 7, &[], &[]);
        g.edit_building(99, 9, 8, &[], &[]);
        assert_eq!(g.building_rules, vec![(2, 9, 3)]);
        // Any m is saved; the restock reads only 1..=10 (the economy's rule_kind_bit).
        g.edit_building(1, 8, 11, &[], &[]);
        assert_eq!(g.building_rules, vec![(2, 9, 3), (1, 8, 11)]);
    }

    /// The beta's function 32, g 1001..=1999: the six hiring slots — the count min(|m|, 99),
    /// the refill min(m, 99) when m > 0 and 0 when m < 0, m == 0 removing the kind, an
    /// existing slot rewritten, a unit the install does not doing nothing; g 10 clears the
    /// hiring; the empty slots close up, the order stays.
    #[test]
    fn beta_function_32_edits_the_hiring_slots() {
        let mut g = f32_game(Build::CommunityBeta121, &f32_scenario());
        use crate::rules::world::Recruit;
        let town = |g: &Game| g.world.locations[1].recruits.clone();
        let slot = |unit: u32, stock: i32, max: i32, k: u8| Recruit { unit: UnitId(unit), stock: Some(stock), max, progress: 0, slot: k };
        // m 5: the kind 4, five now, refilling to five; m −5: the same count, no refill;
        // m 10 rewrites the slot of the kind; the counts clamp to 99.
        g.edit_building(2, 1004, 5, &[], &[]);
        assert_eq!(town(&g), vec![slot(4, 5, 5, 0)]);
        g.edit_building(2, 1004, -5, &[], &[]);
        assert_eq!(town(&g), vec![slot(4, 5, 0, 0)]);
        g.edit_building(2, 1004, 10, &[], &[]);
        assert_eq!(town(&g), vec![slot(4, 10, 10, 0)]);
        g.edit_building(2, 1004, 150, &[], &[]);
        assert_eq!(town(&g), vec![slot(4, 99, 99, 0)]);
        g.edit_building(2, 1004, -150, &[], &[]);
        assert_eq!(town(&g), vec![slot(4, 99, 0, 0)]);
        // m == 0 removes the kind; the empty slots close up, the order stays.
        g.edit_building(2, 1001, 2, &[], &[]);
        g.edit_building(2, 1002, 3, &[], &[]);
        g.edit_building(2, 1003, 4, &[], &[]);
        assert_eq!(town(&g), vec![slot(4, 99, 0, 0), slot(1, 2, 2, 1), slot(2, 3, 3, 2), slot(3, 4, 4, 3)]);
        g.edit_building(2, 1002, 0, &[], &[]);
        assert_eq!(town(&g), vec![slot(4, 99, 0, 0), slot(1, 2, 2, 1), slot(3, 4, 4, 2)]);
        // A unit the install does not have (kind 10): nothing.
        g.edit_building(2, 1010, 5, &[], &[]);
        assert_eq!(town(&g).len(), 3);
        // g 10 clears the hiring.
        g.edit_building(2, 10, 0, &[], &[]);
        assert!(town(&g).is_empty());
    }

    /// The beta's function 32, the hiring's six slots and the natures: six ordinary kinds fill
    /// the six slots in order and the "all types" flag stays off; the seventh kind finds no
    /// slot free and adds nothing; a unit of no ordinary Nature sets the building's "all types
    /// of troops", even with no slot free for it.
    #[test]
    fn beta_function_32_hiring_holds_six_slots_and_reads_the_natures() {
        let mut g = f32_game(Build::CommunityBeta121, &f32_scenario());
        let adds: [(i16, i16); 6] = [(1, 1), (2, 2), (3, 3), (4, 4), (5, 5), (7, 6)];
        for (kind, count) in adds {
            g.edit_building(2, 1000 + kind, count, &[], &[]);
        }
        let town = &g.world.locations[1];
        assert_eq!(town.recruits.iter().map(|r| (r.unit.0, r.stock, r.slot)).collect::<Vec<_>>(), vec![(1, Some(1), 0), (2, Some(2), 1), (3, Some(3), 2), (4, Some(4), 3), (5, Some(5), 4), (7, Some(6), 5)]);
        assert!(!town.recruit_all_types, "six ordinary kinds leave the flag off");
        // The seventh kind (8): no slot free, nothing is added.
        g.edit_building(2, 1008, 7, &[], &[]);
        assert_eq!(g.world.locations[1].recruits.len(), 6);
        assert!(!g.world.locations[1].recruit_all_types);
        // The undead kind 6: no slot free for it, yet the flag goes on.
        g.edit_building(2, 1006, 5, &[], &[]);
        assert_eq!(g.world.locations[1].recruits.len(), 6);
        assert!(g.world.locations[1].recruit_all_types);
    }

    /// The beta's opcode 32 (0x48b5d84) wired to the world: the event's give-item and
    /// learn-spell lists go with it (the zeros out), x, g and m as they are. Community 1.2
    /// does none of it.
    #[test]
    fn beta_opcode_32_wires_the_event_lists_to_the_building() {
        let mut e1 = op(32, 1, 0, 0);
        e1.results.artifacts_add = [7, 9, 0, 0];
        e1.results.spells_learned = [1, 2, 0, 0];
        let e2 = op(32, 2, 1004, 5);
        let mut s = f32_scenario();
        s.events = vec![e1, e2];
        let g = f32_fire(Build::CommunityBeta121, &s);
        let market = &g.world.locations[0];
        let shop = market.shop.as_ref().unwrap();
        assert_eq!(shop.places[..2], [
            Some(crate::rules::world::Good { item: ItemId(7), fixed: true }),
            Some(crate::rules::world::Good { item: ItemId(9), fixed: true }),
        ]);
        assert_eq!(market.spells, vec![1, 2]);
        assert_eq!(g.world.locations[1].recruits, vec![crate::rules::world::Recruit { unit: UnitId(4), stock: Some(5), max: 5, progress: 0, slot: 0 }]);
        // On 1.2 the opcode does none of it.
        let g = f32_fire(Build::Community12, &s);
        for l in &g.world.locations {
            assert!(l.shop.is_none() && l.spells.is_empty() && l.recruits.is_empty(), "building {} changed on 1.2", l.id);
        }
    }

    /// The beta's function 32 goods in the open window: the market lists them and sells each
    /// once; with the last good gone and no random place the market closes on the next edit.
    #[test]
    fn beta_function_32_goods_show_in_the_window_and_sell_once() {
        use crate::rules::game::TradeError;
        use crate::rules::town::Tab;
        let mut g = f32_game(Build::CommunityBeta121, &f32_scenario());
        g.location = Some(0);
        g.gold = 10_000;
        g.edit_building(1, 0, 0, &[7, 9], &[1]);
        assert_eq!(g.market_here(), Some(vec![ItemId(7), ItemId(9)]));
        let tabs = g.tabs_here();
        assert!(tabs.contains(&Tab::Market) && tabs.contains(&Tab::Sanctuary));
        // Each good is bought once: the place empties, the next buy takes the next good.
        assert_eq!(g.buy(0), Ok(ItemId(7)));
        assert_eq!(g.buy(1), Err(TradeError::NoSuchItem));
        assert_eq!(g.buy(0), Ok(ItemId(9)));
        // The market with its last good gone and no random place closes on the next edit.
        g.edit_building(1, 7, 0, &[], &[]);
        assert!(g.world.locations[0].shop.is_none());
        assert_eq!(g.buy(0), Err(TradeError::NoMarket));
    }

    /// The beta's function 27 (0x48b5a56): opcode 27 with x == 0 — g == 0 holds the hero,
    /// any other g frees him. A held hero takes no step of any way (a click, the route that
    /// goes on) until freed; no game time passes on the refusal, the waits go on, and
    /// function 20 still moves him. On 1.2 the opcode does none of it.
    #[test]
    fn beta_function_27_holds_the_hero_until_a_freeing_g() {
        // The event holds him at the load: x == 0, g == 0.
        let s = world(vec![op(27, 0, 0, 0)]);
        let mut g = fire(Build::CommunityBeta121, &s, |_| {});
        assert!(g.hero_held);
        // A held hero takes no step: a click's route never begins, the tile stays, no game
        // time passes on the refusal and the route is dropped.
        let at = g.tile();
        let before = g.clock.total_minutes();
        assert!(g.set_destination((6, 6)));
        walk(&mut g);
        assert_eq!(g.tile(), at, "a held hero does not step");
        assert_eq!(g.clock.total_minutes(), before, "no game time passes on the refusal");
        assert!(g.path.is_empty() && g.goal.is_none(), "the route is dropped");
        // The waits go on under the hold.
        g.wait(1);
        assert!(g.clock.total_minutes() > before, "the wait runs under the hold");
        // Any other g frees him: the same click walks now.
        g.set_hero_hold(false);
        assert!(g.set_destination((6, 6)));
        walk(&mut g);
        assert_eq!(g.tile(), (6, 6), "freed, he walks to the click");
        // The hold survives a save: held, he is still held after a load; freed, he steps.
        g.set_hero_hold(true);
        let json = serde_json::to_string(&g).unwrap();
        let mut h: Game = serde_json::from_str(&json).unwrap();
        h.content = g.content.clone();
        h.world.restore_statics(crate::rules::world::World::from_scenario(&s, &g.content)).unwrap();
        assert!(h.hero_held, "the hold is saved");
        let at = h.tile();
        assert!(h.set_destination((10, 6)));
        walk(&mut h);
        assert_eq!(h.tile(), at, "a held hero does not step after a load either");
        h.set_hero_hold(false);
        assert!(h.set_destination((10, 6)));
        walk(&mut h);
        assert_eq!(h.tile(), (10, 6), "freed after the load, he steps");
        // Function 20 still moves him while held.
        let s = world(vec![op(27, 0, 0, 0), op(20, 5, 5, 0)]);
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        assert!(g.hero_held);
        assert_eq!(g.tile(), (5, 5), "function 20 moves a held hero");
        // On 1.2 the opcode does none of it: he walks.
        let s = world(vec![op(27, 0, 0, 0)]);
        let mut g = fire(Build::Community12, &s, |_| {});
        assert!(!g.hero_held);
        assert!(g.set_destination((6, 6)));
        walk(&mut g);
        assert_eq!(g.tile(), (6, 6));
    }

    /// The beta's function 27 (0x48b5a56): opcode 27 with x == 1..=255 sets the army's
    /// patrol — g < 0 switches it off, g >= 0 switches it on at radius g (0: it stands
    /// still but stays attackable). Its present goal and route drop either way. On 1.2 the
    /// opcode does none of it.
    #[test]
    fn beta_function_27_patrols_an_army_within_its_radius() {
        // A friendly army at (8, 6) on the 16×12 grass, the hero far away at (2, 2).
        let patrol = |radius: i16, m: i16| {
            let mut s = world(vec![op(27, 1, radius, m)]);
            s.armies = vec![army(1, 8, 6, 1, &[troop(4, 0, 1)])];
            fire(Build::CommunityBeta121, &s, |_| {})
        };
        // Radius 0: it stands still on its cell, for five days.
        let mut g = patrol(0, 0);
        let mut events = Vec::new();
        for _ in 0..5 {
            g.pass_time(1440.0, &mut events);
        }
        assert_eq!(g.world.armies[0].tile(&g.world.map), (8, 6), "radius 0 stands still");
        // Radius 3: it roams around (8, 6) and never leaves the box, for five days.
        let mut g = patrol(3, 0);
        for _ in 0..5 {
            g.pass_time(1440.0, &mut events);
            let a = &g.world.armies[0];
            assert!(crate::rules::ai::in_patrol(a, a.tile(&g.world.map)), "the army leaves its box");
        }
        // g < 0 switches the patrol off; the present goal and route drop, as they do for
        // g >= 0.
        let dropped = |radius: i16| {
            let mut s = world(vec![op(27, 1, radius, 0)]);
            s.armies = vec![army(1, 8, 6, 1, &[troop(4, 0, 1)])];
            fire(Build::CommunityBeta121, &s, |g| {
                let a = &mut g.world.armies[0];
                (a.patrols, a.patrol_radius) = (true, 5);
                a.path = vec![(9, 6), (10, 6)];
                a.mind.goal = Some(crate::rules::ai::goals::ArmyGoal {
                    goal: crate::rules::ai::goals::Goal::GoTo((12, 9)),
                    leg: 0,
                    done: false,
                });
            })
        };
        let g = dropped(-1);
        let a = &g.world.armies[0];
        assert!(!a.patrols, "g < 0 switches the patrol off");
        assert!(a.path.is_empty() && a.mind.goal.is_none(), "the route and the goal are dropped");
        let g = dropped(2);
        let a = &g.world.armies[0];
        assert!(a.patrols && a.patrol_radius == 2);
        assert!(a.path.is_empty() && a.mind.goal.is_none(), "the route and the goal are dropped");
        // On 1.2 the opcode does none of it.
        let mut s = world(vec![op(27, 1, 3, 0)]);
        s.armies = vec![army(1, 8, 6, 1, &[troop(4, 0, 1)])];
        let g = fire(Build::Community12, &s, |_| {});
        assert!(!g.world.armies[0].patrols);
    }

    /// The beta's function 27 (0x48b5a56): the patrol's centre — the post (the scenario
    /// start place, moved along by function 20) when m == 1 or the army is not active yet,
    /// else the cell it stands on now. A centre that differs from the post goes to
    /// `box_centre`; the post is left as it is.
    #[test]
    fn beta_function_27_centres_the_patrol_on_the_start_place_or_the_cell() {
        // The army stands away from its scenario start place (8, 6): m == 1 centres on the
        // start place, m == 0 (or any other m) on the cell it stands on now.
        let away = |m: i16| {
            let mut s = world(vec![op(27, 1, 3, m)]);
            s.armies = vec![army(1, 8, 6, 1, &[troop(4, 0, 1)])];
            fire(Build::CommunityBeta121, &s, |g| {
                g.world.armies[0].pos = g.world.map.center((12, 9));
            })
        };
        let g = away(1);
        let a = &g.world.armies[0];
        assert_eq!(a.tile(&g.world.map), (12, 9), "the army stands at (12, 9)");
        assert_eq!(a.patrol_centre(), (8, 6), "m == 1 centres on the scenario start place");
        assert_eq!(a.box_centre, None, "the centre equals the post: nothing to save");
        let g = away(0);
        let a = &g.world.armies[0];
        assert_eq!(a.patrol_centre(), (12, 9), "m == 0 centres on the cell it stands on");
        assert_eq!(a.box_centre, Some((12, 9)), "the centre away from the post goes to box_centre");
        // Function 20 moves the post along with the army: m == 1 then centres on the place
        // it was moved to, and the post stays reachable.
        let mut s = world(vec![op(20, 12, 9, 1), op(27, 1, 3, 1)]);
        s.armies = vec![army(1, 8, 6, 1, &[troop(4, 0, 1)])];
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        let a = &g.world.armies[0];
        assert_eq!(a.tile(&g.world.map), (12, 9), "function 20 moved it");
        assert_eq!(a.post, (12, 9), "the post moved along");
        assert!(a.patrols && a.patrol_radius == 3);
        assert_eq!(a.patrol_centre(), (12, 9), "m == 1 centres on the post");
        // An army not active yet centres on its start place whatever m is.
        let mut s = world(vec![op(27, 1, 3, 0)]);
        s.armies = vec![army(1, 8, 6, 1, &[troop(4, 0, 1)])];
        s.armies[0].inactive = 1;
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        let a = &g.world.inactive[0];
        assert!(a.patrols && a.patrol_radius == 3);
        assert_eq!(a.patrol_centre(), (8, 6), "an army not active yet centres on its start place");
    }

    /// The beta's function 33 (0x48b5c92): opcode 33 writes the event's own message to its
    /// target — an army x == 1..=255, a building x < 0 (its id is |x|); g == 0 its name,
    /// 1 the army leader or the building owner's name, 2 its description. g 0 and 1 collapse
    /// the blank runs, trim the ends and cut at 80 characters, an empty text does nothing;
    /// g 2 takes the text as it is. The event opens no window of its own. On 1.2 the opcode
    /// does none of it: its event opens its window as usual.
    #[test]
    fn beta_function_33_writes_the_object_texts() {
        // An opcode-33 event with its own message (the `op` helper clears it).
        let text_op = |x: i16, g: i16, message: &str| {
            let mut e = op(33, x, g, 0);
            e.message = message.into();
            e
        };
        // A scenario army with its leader and a building (id 1) of it.
        let scenario = || {
            let mut s = world(vec![]);
            s.armies = vec![army(1, 8, 6, 1, &[troop(4, 0, 1)])];
            s.buildings = vec![building(BuildingType::Castle, 12, 2, (1, 1))];
            s
        };
        let mut s = scenario();
        s.events = vec![
            text_op(1, 0, "  Sir \t Bo\n ild  "),
            text_op(1, 1, "Ivan  V "),
            text_op(1, 2, "  as written  \n"),
            text_op(-1, 0, "  The  Castle "),
            text_op(-1, 1, "Ivan  V "),
            text_op(-1, 2, "  as written  \n"),
        ];
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        let a = &g.world.armies[0];
        // g 0 and 1: the blank runs collapse to one space, the ends trim.
        assert_eq!(a.name, "Sir Bo ild");
        assert_eq!(a.name_set.as_deref(), Some("Sir Bo ild"));
        assert_eq!(a.leader_name, "Ivan V");
        // The leader table beside the armies follows the rename (the tooltips read it).
        assert_eq!(g.world.army_leaders[0], "Ivan V");
        // g 2: the text as it is — the game's load collapses the runs of spaces in every
        // event text (0x4b2aa1), and opcode 33 adds nothing to it.
        assert_eq!(a.description, " as written \n");
        let l = &g.world.locations[0];
        assert_eq!(l.name, "The Castle");
        assert_eq!(l.owner_name, "Ivan V");
        assert_eq!(l.description, " as written \n");
        // Cut at 80 characters, a Cyrillic letter one; g 2 keeps the text as it is.
        let long = "Я".repeat(100);
        let mut s = scenario();
        s.events = vec![text_op(1, 0, &long), text_op(1, 2, &long)];
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        assert_eq!(g.world.armies[0].name, "Я".repeat(80));
        assert_eq!(g.world.armies[0].description, long, "g 2 keeps the text as it is");
        // An empty text does nothing for g 0 and 1; g 2 takes it as it is.
        let mut s = scenario();
        s.events = vec![text_op(1, 0, ""), text_op(1, 1, "  \n\t ")];
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        assert_eq!(g.world.armies[0].name, "Army 1", "an empty text does nothing");
        assert_eq!(g.world.armies[0].leader_name, "");
        // x == 0, an army number past 255, a building the map has none of, another g: nothing.
        let mut s = scenario();
        s.events = vec![text_op(0, 0, "x"), text_op(300, 0, "x"), text_op(-300, 0, "x"), text_op(1, 5, "x")];
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        assert_eq!(g.world.armies[0].name, "Army 1");
        assert_eq!(g.world.locations[0].name, "Castle");
        // The event opens no window of its own: it fires silently, text and all.
        let mut s = scenario();
        s.events = vec![text_op(1, 0, "Renamed")];
        let mut g = unstarted_on(Build::CommunityBeta121, &s);
        g.start_script();
        let fired = g.drain_events();
        assert!(fired.iter().all(|e| !matches!(e, Event::Script(EventOutcome::Fired { message: true, .. }))), "{fired:?}");
        assert!(!g.script().unwrap().holds_window());
        assert_eq!(g.world.armies[0].name, "Renamed");
        // On 1.2 the event opens its window as usual and the text changes nothing.
        let mut h = unstarted_on(Build::Community12, &s);
        h.start_script();
        h.drain_events();
        assert!(h.script().unwrap().holds_window(), "1.2 opens the event's window");
        assert_eq!(h.world.armies[0].name, "Army 1", "1.2 does none of it");
    }

    /// The beta's function 33 (0x48b5c92): the changed texts survive a save — they are saved
    /// as overrides beside the scenario's texts and put back over them on load, the leader's
    /// into the tooltips' table too.
    #[test]
    fn beta_function_33_survives_a_save() {
        let mut e = op(33, 1, 0, 0);
        e.message = "  Sir  Bo ".into();
        let mut leader = op(33, 1, 1, 0);
        leader.message = "Ivan  V".into();
        let mut desc = op(33, 1, 2, 0);
        desc.message = "  as written  \n".into();
        let mut s = world(vec![e, leader, desc]);
        s.armies = vec![army(1, 8, 6, 1, &[troop(4, 0, 1)])];
        let g = fire(Build::CommunityBeta121, &s, |_| {});
        assert_eq!(g.world.armies[0].name, "Sir Bo");
        let json = serde_json::to_string(&g).unwrap();
        let mut h: Game = serde_json::from_str(&json).unwrap();
        h.content = g.content.clone();
        h.world.restore_statics(crate::rules::world::World::from_scenario(&s, &g.content)).unwrap();
        let a = &h.world.armies[0];
        assert_eq!(a.name, "Sir Bo", "the name is put back over the scenario's");
        assert_eq!(a.leader_name, "Ivan V");
        assert_eq!(h.world.army_leaders[0], "Ivan V", "the leader table follows");
        assert_eq!(a.description, " as written \n", "the description is kept as written");
        assert_eq!(a.name_set.as_deref(), Some("Sir Bo"), "the override is saved too");
    }

    // --- Community Update beta 1.2.1, part 4: functions 24 and 25 on the game side ----------

    /// The content the beta's function 24 casts from: the testkit's units and items with a
    /// heal (1, +30 hits at once) and a bolt (2, −100 hits at once, enough to empty an army).
    fn spelled(build: Build) -> crate::rules::content::Content {
        use crate::rules::content::testkit as ck;
        let mut c = content();
        c.options.build = build;
        c.options.drain_rule = build.drain_rule();
        let heal = crate::rules::content::SpellDef { delta_fixed_hits: Some(30), ..ck::spell(1, 0) };
        let bolt = crate::rules::content::SpellDef { delta_fixed_hits: Some(-100), ..ck::spell(2, 0) };
        c.spells = vec![heal, bolt];
        c
    }

    /// [`fire`] over a content carrying the function 24's spells, returning the game and the
    /// events the opening scan drained — functions 24 and 25 push theirs there.
    fn fire_shown(build: Build, s: &Scenario, pre: impl FnOnce(&mut Game)) -> (Game, Vec<Event>) {
        let mut g = Game::unstarted(Arc::new(spelled(build)), s, HeroClass::Knight);
        pre(&mut g);
        g.start_script();
        g.auto_promote_squad();
        let events = read(&mut g);
        (g, events)
    }

    /// The shows and the sound requests among `events`, in order.
    fn shows(events: &[Event]) -> Vec<(u32, (i32, i32), bool, bool)> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::EventShowSpell { spell, at, stays, acts } => Some((*spell, *at, *stays, *acts)),
                _ => None,
            })
            .collect()
    }

    fn sounds(events: &[Event]) -> Vec<(Option<u32>, u8, u8)> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::EventSound { file, mode, volume } => Some((*file, *mode, *volume)),
                _ => None,
            })
            .collect()
    }

    fn gifs(events: &[Event]) -> Vec<(u8, bool, u16)> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::EventGif { file, full, plays } => Some((*file, *full, *plays)),
                _ => None,
            })
            .collect()
    }

    /// The beta's function 24 (0x47a2aa0, 0x47a2d17) on the hero (x 0): the show lands on the
    /// hero's own cell, the gold says whether the camera stays, the hero's cells are not
    /// opened, and at mana 0 the spell acts on his army as a world spell would.
    #[test]
    fn beta_function_24_shows_the_spell_on_the_hero() {
        let mut e = op(24, 0, 1, 0);
        e.results.cast_spell = 1; // the heal
        let s = world(vec![e]);
        let (g, events) = fire_shown(Build::CommunityBeta121, &s, |g| {
            g.squad[1].hp = 10;
        });
        assert_eq!(shows(&events), vec![(1, (2, 2), true, true)], "the hero's cell, the camera stays (g 1), the spell acted");
        assert_eq!(g.squad[1].hp, 40, "the heal (+30) landed on the hurt warrior");
        assert!(g.pending_reveals.is_empty(), "the hero's own cell stays as it is");
    }

    /// The beta's function 24 on an army on the map (x 1..=255): the show lands on the
    /// army's cell, the cells around it open as `show_army` opens them, and at mana 0 the
    /// spell acts on the army — one the spell empties leaves the map beaten, as function
    /// 23's does.
    #[test]
    fn beta_function_24_opens_the_cells_around_an_army_and_a_bolt_empties_it() {
        let mut e = op(24, 3, 0, 0);
        e.results.cast_spell = 2; // the bolt (−100)
        let mut s = world(vec![e]);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 1)])];
        let (g, events) = fire_shown(Build::CommunityBeta121, &s, |_| {});
        assert_eq!(shows(&events), vec![(2, (5, 2), false, true)], "the army's cell, the camera goes back (g 0), the spell acted");
        assert_eq!(g.pending_reveals, vec![(5, 2, SHOW_ARMY_RADIUS)], "the cells around the army open");
        assert!(g.world.armies.iter().all(|a| a.id != 3), "the emptied army leaves the map");
        assert!(g.beaten_armies.contains(&3));
    }

    /// The beta's function 24 on a building (x below 0): the show lands on the building's
    /// top-left cell and the cells around it open; a building never acts, whatever the mana.
    #[test]
    fn beta_function_24_shows_on_a_building_without_acting() {
        let mut e = op(24, -1, 1, 0);
        e.results.cast_spell = 1;
        let mut s = world(vec![e]);
        s.buildings = vec![building(BuildingType::Fort, 9, 2, (2, 2))];
        let (g, events) = fire_shown(Build::CommunityBeta121, &s, |_| {});
        assert_eq!(shows(&events), vec![(1, (8, 1), true, false)], "the top-left cell, the camera stays (g 1), a building never acts");
        assert_eq!(g.pending_reveals, vec![(8, 1, SHOW_ARMY_RADIUS)], "the cells around the building open");
    }

    /// The beta's function 24 shows nothing for an army off the map, for no such building and
    /// for a spell the game does not know.
    #[test]
    fn beta_function_24_shows_nothing_for_a_target_that_is_not_there() {
        // An army not on the map (x 9, only army 3 is): nothing.
        let mut e = op(24, 9, 0, 0);
        e.results.cast_spell = 1;
        let mut s = world(vec![e]);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 1)])];
        let (g, events) = fire_shown(Build::CommunityBeta121, &s, |_| {});
        assert!(shows(&events).is_empty() && g.pending_reveals.is_empty());
        // No such building (x −77): nothing.
        let mut e = op(24, -77, 0, 0);
        e.results.cast_spell = 1;
        let mut s = world(vec![e]);
        s.buildings = vec![building(BuildingType::Fort, 9, 2, (1, 1))];
        let (g, events) = fire_shown(Build::CommunityBeta121, &s, |_| {});
        assert!(shows(&events).is_empty() && g.pending_reveals.is_empty());
        // An unknown spell (99) on the hero: nothing.
        let mut e = op(24, 0, 0, 0);
        e.results.cast_spell = 99;
        let s = world(vec![e]);
        let (_, events) = fire_shown(Build::CommunityBeta121, &s, |_| {});
        assert!(shows(&events).is_empty());
    }

    /// The beta's function 24 acts only at mana 0: with mana the spell shows but does not
    /// act, and the hero's army is left as it is.
    #[test]
    fn beta_function_24_acts_only_at_mana_zero() {
        let mut e = op(24, 0, 0, 5); // the mana 5
        e.results.cast_spell = 1;
        let s = world(vec![e]);
        let (g, events) = fire_shown(Build::CommunityBeta121, &s, |g| {
            g.squad[1].hp = 10;
        });
        assert_eq!(shows(&events), vec![(1, (2, 2), false, false)], "the show, no act at mana 5");
        assert_eq!(g.squad[1].hp, 10, "the hurt warrior is left");
    }

    /// The beta's function 25 (0x48b59c0, 0x48a90b9) on the battle-music keys (4 every
    /// battle, 5 the next one, 1000 + n the battles with army n, −n the storm of building
    /// n): x 1..=255 or −1 replaces the entry of the same key with (file, volume), any
    /// other x removes it, the volume clamps to 1..=100, and the keys push no sound.
    #[test]
    fn beta_function_25_sets_the_battle_music() {
        let s = world(vec![
            op(25, 5, 4, 80), // key 4: file 5, volume 80
            op(25, 7, 4, 0),  // key 4 replaced: file 7, volume 100 (m 0 clamps)
            op(25, 3, 5, 150), // key 5: file 3, volume 100 (m past 100 clamps)
            op(25, -1, -2, 60), // key −2 (building 2): the game's own theme, volume 60
            op(25, 9, 1002, 0), // key 1002 (army 2): file 9, volume 100
        ]);
        let (g, events) = fire_shown(Build::CommunityBeta121, &s, |_| {});
        assert!(sounds(&events).is_empty(), "the battle-music keys push no sound");
        assert_eq!(g.battle_music, vec![(4, 7, 100), (5, 3, 100), (-2, -1, 60), (1002, 9, 100)]);
        // Any other x removes the key's entry: x 0 and x past 255 alike.
        let s = world(vec![op(25, 5, 4, 80), op(25, 0, 4, 0)]);
        let (g, _) = fire_shown(Build::CommunityBeta121, &s, |_| {});
        assert!(g.battle_music.is_empty(), "x 0 removes the entry");
        let s = world(vec![op(25, 5, 5, 80), op(25, 256, 5, 0)]);
        let (g, _) = fire_shown(Build::CommunityBeta121, &s, |_| {});
        assert!(g.battle_music.is_empty(), "x past 255 removes the entry");
    }

    /// The beta's function 25 on any other gold: map file x plays in mode gold (0..=3, any
    /// other 0) at volume mana (below 1 or above 100: 100); x 0 and below stops the
    /// function's sounds; x past 255 does nothing. The request goes to the interface as an
    /// event.
    #[test]
    fn beta_function_25_plays_and_stops_map_sounds() {
        let s = world(vec![
            op(25, 5, 2, 70), // file 5, mode 2, volume 70
            op(25, 9, 7, 0),  // mode clamps to 0 (g past 3), volume 100 (m 0)
            op(25, 0, 1, 50), // stop (x 0), mode 1
            op(25, -3, 0, 0), // stop (x below 0), mode 0
            op(25, 256, 3, 50), // x past 255: nothing
        ]);
        let (_, events) = fire_shown(Build::CommunityBeta121, &s, |_| {});
        assert_eq!(
            sounds(&events),
            vec![(Some(5), 2, 70), (Some(9), 0, 100), (None, 1, 50), (None, 0, 100)],
            "the play, the clamps, the two stops; x 256 pushes nothing"
        );
    }

    /// The beta's function 25's winner at a battle's start ([`Game::pick_battle_music`]): the
    /// entry of the foe's own key (1000 + the army's id, − the building's id) first, then the
    /// key 5 — used up once picked, with the key 4 behind it for a missing file — then the key
    /// 4; nothing set: the game's own music. `start_battle` picks it.
    #[test]
    fn beta_function_25_picks_the_battle_music_by_priority() {
        let mut s = world(vec![]);
        s.armies = vec![army(3, 5, 2, -2, &[troop(4, 0, 1)]), army(2, 8, 9, -2, &[troop(4, 0, 1)])];
        s.buildings = vec![building(BuildingType::Fort, 9, 2, (1, 1))];
        let mut g = start(&s);
        g.battle_music = vec![(4, 1, 100), (5, 2, 90), (1003, 7, 80)];
        let pick = |g: &mut Game, foe: Foe| {
            g.foe = Some(foe);
            g.pick_battle_music()
        };
        // The foe's own key wins: army 3 stands at index 0 → key 1003; the key 5 waits on.
        assert_eq!(pick(&mut g, Foe::Army(0)), vec![(7, 80)]);
        assert_eq!(g.battle_music.len(), 3, "nothing is used up");
        // Army 2 (index 1) has no key of its own: the key 5 wins and is used up.
        assert_eq!(pick(&mut g, Foe::Army(1)), vec![(2, 90), (1, 100)]);
        assert_eq!(g.battle_music, vec![(4, 1, 100), (1003, 7, 80)]);
        // No key 5 left: the key 4 remains, as `start_battle` takes it.
        g.foe = Some(Foe::Army(1));
        g.start_battle();
        assert_eq!(g.battle_tracks(), [(1, 100)]);
        // A garrison: the building's id is its key (−1 for the fort at index 0).
        g.battle_music = vec![(4, 1, 100), (-1, 6, 50)];
        assert_eq!(pick(&mut g, Foe::Garrison(0)), vec![(6, 50)]);
        // Nothing set: the game's own music.
        g.battle_music = vec![];
        assert!(pick(&mut g, Foe::Army(0)).is_empty());
    }

    /// The beta's function 26 (0x48a97b4): the picture's file x (1..=255) plays over the map,
    /// the whole screen when the gold was 1, `plays` times (the mana, at least 1); the map's
    /// time stands still until it ends. The request goes to the interface as an event.
    #[test]
    fn beta_function_26_plays_the_gif_over_the_map() {
        let s = world(vec![
            op(26, 5, 1, 3),   // file 5, the whole screen (g 1), 3 plays
            op(26, 9, 0, 0),   // file 9, at its own size, 1 play (m 0 is at least 1)
            op(26, 7, 2, -4),  // file 7, at its own size (g past 1), 1 play (m below 1)
            op(26, 256, 1, 3), // x past 255: nothing
            op(26, 0, 1, 3),   // x 0: nothing
        ]);
        let (_, events) = fire_shown(Build::CommunityBeta121, &s, |_| {});
        assert_eq!(gifs(&events), vec![(5, true, 3), (9, false, 1), (7, false, 1)], "the plays and the sizes; x 256 and 0 push nothing");
    }

    /// On Community 1.2 none of the three functions runs: no show, no sound, no GIF, no battle
    /// music.
    #[test]
    fn community12_never_runs_the_functions_24_and_25() {
        let mut e = op(24, 0, 0, 0);
        e.results.cast_spell = 1;
        let s = world(vec![e, op(25, 5, 0, 50), op(25, 3, 4, 80), op(26, 5, 1, 3)]);
        let (g, events) = fire_shown(Build::Community12, &s, |_| {});
        assert!(shows(&events).is_empty() && sounds(&events).is_empty() && gifs(&events).is_empty());
        assert!(g.battle_music.is_empty());
    }

    // --- Community Update beta 1.2.1, part 3: the map function 30 -----------------------------

    /// The beta's map function 30 (beta fix97: 0x48b6304; the kind change 0x48b2fb2): the
    /// building |x|, none such nothing; m 101..=115 without 113 and 114 the new kind m − 100
    /// with the picture kind following it, g == 0 only the kind; a bridge (13, 14) never
    /// changes its kind, nothing at all. Any other m: nothing. On 1.2 the opcode does none
    /// of it.
    #[test]
    fn beta_function_30_changes_the_kind_by_m() {
        let village = |events: Vec<DtEvent>| {
            let mut s = world(events);
            s.buildings = vec![building(BuildingType::Village, 8, 6, (1, 1))];
            s
        };
        let kind_of = |m: i16| {
            let s = village(vec![op(30, 1, 0, m)]);
            fire_with(Build::CommunityBeta121, &s, &[], |_| {}).world.locations[0].kind
        };
        // m 101..=115 without 113 and 114: the kind m − 100.
        assert_eq!(kind_of(101), LocationKind::Town);
        assert_eq!(kind_of(103), LocationKind::Castle);
        assert_eq!(kind_of(104), LocationKind::Fort);
        assert_eq!(kind_of(112), LocationKind::Ruins);
        assert_eq!(kind_of(115), LocationKind::Obelisk);
        // The same kind changes nothing of it; 113 and 114 and every other m: nothing.
        assert_eq!(kind_of(102), LocationKind::Village);
        assert_eq!(kind_of(113), LocationKind::Village);
        assert_eq!(kind_of(114), LocationKind::Village);
        assert_eq!(kind_of(100), LocationKind::Village);
        assert_eq!(kind_of(116), LocationKind::Village);
        assert_eq!(kind_of(16), LocationKind::Village);
        assert_eq!(kind_of(-1), LocationKind::Village);
        // The building |x|: none such, nothing (x == 0 too — the scenario has no id 0).
        let s = village(vec![op(30, 5, 0, 103), op(30, 0, 0, 103)]);
        let g = fire_with(Build::CommunityBeta121, &s, &[], |_| {});
        assert_eq!(g.world.locations[0].kind, LocationKind::Village, "no building |5| and none |0|");
        // A bridge never changes its kind: nothing at all then. Its picture changes (0x48b6329).
        let bridge = |kind: BuildingType, m: i16| {
            let mut s = world(vec![op(30, 1, 1, m)]);
            s.buildings = vec![building(kind, 8, 6, (1, 1))];
            let g = fire_with(Build::CommunityBeta121, &s, &[((3, 0), (2, 2))], |_| {});
            let l = &g.world.locations[0];
            (l.kind, l.picture, l.size)
        };
        assert_eq!(bridge(BuildingType::StoneBridge, 103), (LocationKind::StoneBridge, (13, 0), (1, 1)));
        assert_eq!(bridge(BuildingType::WoodenBridge, 2), (LocationKind::WoodenBridge, (14, 0), (1, 1)), "no such picture");
        assert_eq!(bridge(BuildingType::WoodenBridge, 3), (LocationKind::WoodenBridge, (3, 0), (2, 2)));
        // On 1.2 the opcode does none of it: the building stays as the map has it.
        let s = village(vec![op(30, 1, 1, 103)]);
        let g = fire_with(Build::Community12, &s, &[((3, 0), (2, 2))], |_| {});
        let l = &g.world.locations[0];
        assert_eq!((l.kind, l.picture, l.size), (LocationKind::Village, (2, 0), (1, 1)), "1.2 does none of it");
    }

    /// The beta's map function 30: m 0..=15 changes no kind, the picture kind is m (0: the
    /// present one); g must be 1..=256 with the picture (picture kind, g − 1) in the table,
    /// else nothing at all — the kind stays too when the opcode would change it. g == 0 with
    /// a kind change changes only the kind; g == 0 without one, nothing.
    #[test]
    fn beta_function_30_changes_the_picture_by_m_and_g() {
        let village = |events: Vec<DtEvent>| {
            let mut s = world(events);
            s.buildings = vec![building(BuildingType::Village, 8, 6, (1, 1))];
            s
        };
        let sizes = [((2, 0), (1, 1)), ((2, 1), (2, 2)), ((1, 0), (3, 1)), ((3, 0), (2, 3))];
        let change = |g: i16, m: i16| {
            let s = village(vec![op(30, 1, g, m)]);
            let g = fire_with(Build::CommunityBeta121, &s, &sizes, |_| {});
            let l = &g.world.locations[0];
            (l.kind, l.picture, l.size)
        };
        // m 0..=15: no kind change, the picture kind m, the variant g − 1, the size the table.
        assert_eq!(change(1, 2), (LocationKind::Village, (2, 0), (1, 1)), "m 2: picture kind 2, variant 0");
        assert_eq!(change(2, 2), (LocationKind::Village, (2, 1), (2, 2)), "m 2: variant 1, the size from the table");
        assert_eq!(change(1, 1), (LocationKind::Village, (1, 0), (3, 1)), "m 1: picture kind 1");
        assert_eq!(change(1, 0), (LocationKind::Village, (2, 0), (1, 1)), "m 0: the present picture kind");
        // g == 0 without a kind change: nothing.
        assert_eq!(change(0, 2), (LocationKind::Village, (2, 0), (1, 1)));
        // g outside 1..=256 or the picture the table does not hold: nothing at all — with a
        // kind change the kind stays too.
        assert_eq!(change(257, 2), (LocationKind::Village, (2, 0), (1, 1)));
        assert_eq!(change(5, 2), (LocationKind::Village, (2, 0), (1, 1)), "the table does not hold (5, 0)");
        assert_eq!(change(2, 103), (LocationKind::Village, (2, 0), (1, 1)), "the table does not hold (3, 1): the kind stays too");
        // g == 0 with a kind change: only the kind.
        assert_eq!(change(0, 103), (LocationKind::Castle, (2, 0), (1, 1)));
    }

    /// The beta's map function 30: the picture's size from the table, clamped to the anchor
    /// (the bottom right stays); the footprint's changed cells free and take their tiles —
    /// the freed road comes back at the bare costs on the foot and on the ship map, a taken
    /// cell becomes the building's only when no other building covers it and no object
    /// stands on it, a neighbour's cell is never taken.
    #[test]
    fn beta_function_30_resizes_the_footprint() {
        // 4×4 → 7×7 near the edge: the anchor (6, 6) stays, every new cell taken, road and all.
        let s = {
            let mut s = world(vec![op(30, 1, 1, 2)]);
            s.buildings = vec![building(BuildingType::Village, 6, 6, (4, 4))];
            s
        };
        let g = fire_with(Build::CommunityBeta121, &s, &[((2, 0), (7, 7))], |_| {});
        let l = &g.world.locations[0];
        assert_eq!(l.size, (7, 7));
        assert_eq!(l.anchor, (6, 6), "the anchor stays");
        assert_eq!(l.tile, l.centre(), "the tile is the new footprint's centre");
        for t in crate::rules::world::footprint_cells((6, 6), (7, 7)) {
            assert_eq!(g.world.location_covering(t), Some(0), "{t:?} is not the building's");
            assert_eq!(g.world.map.cost(t), Some(crate::rules::map::ROAD), "{t:?} is not road");
        }
        // Clamped to the anchor: the table's 7×7 at (2, 1) fits 3×2 (anchor.x + 1, anchor.y + 1).
        let s = {
            let mut s = world(vec![op(30, 1, 1, 2)]);
            s.buildings = vec![building(BuildingType::Village, 2, 1, (1, 1))];
            s
        };
        let g = fire_with(Build::CommunityBeta121, &s, &[((2, 0), (7, 7))], |_| {});
        let l = &g.world.locations[0];
        assert_eq!(l.size, (3, 2), "clamped to the anchor");
        assert_eq!(l.anchor, (2, 1));
        // The freed cells of a 2×2 shrinking to 1×1: the road comes off, the bare grass cost
        // stands again on the foot map.
        let s = {
            let mut s = world(vec![op(30, 1, 2, 2)]);
            s.buildings = vec![building(BuildingType::Village, 8, 6, (2, 2))];
            s
        };
        let g = fire_with(Build::CommunityBeta121, &s, &[((2, 1), (1, 1))], |_| {});
        let l = &g.world.locations[0];
        assert_eq!(l.picture, (2, 1));
        assert_eq!(l.size, (1, 1));
        for t in [(7, 5), (8, 5), (7, 6)] {
            assert_eq!(g.world.location_covering(t), None, "{t:?} is still indexed");
            assert_eq!(g.world.map.cost(t), Some(5), "{t:?} is not at the bare grass cost");
        }
        // A freed cell of water: the bare water cost on the ship map and the sea flag back.
        let s = {
            let mut s = world(vec![op(30, 1, 2, 2)]);
            s.buildings = vec![building(BuildingType::Village, 8, 6, (2, 2))];
            set(&mut s, 7, 6, crate::dt::dtm::Surface::ShallowsFords);
            s
        };
        let g = fire_with(Build::CommunityBeta121, &s, &[((2, 1), (1, 1))], |_| {});
        assert_eq!(g.world.map.cost((7, 6)), None, "the water is walked after all");
        assert_eq!(g.world.map.water_cost((7, 6)), Some(2), "the bare shallow cost is not back");
        assert!(g.world.sea[(6 * 16 + 7) as usize], "the sea flag is not back");
        // A neighbour's cell and an object's cell are never taken.
        let s = {
            let mut s = world(vec![op(30, 1, 1, 2)]);
            s.buildings = vec![building(BuildingType::Village, 8, 6, (1, 1)), building(BuildingType::Village, 5, 6, (1, 1))];
            object(&mut s, 6, 3, crate::rules::map::object_class::TREES, 5);
            s
        };
        let g = fire_with(Build::CommunityBeta121, &s, &[((2, 0), (4, 4))], |_| {});
        let l = &g.world.locations[0];
        assert_eq!(l.size, (4, 4));
        assert_eq!(g.world.location_covering((5, 6)), Some(1), "the neighbour's cell is taken");
        assert_eq!(g.world.location_covering((6, 3)), None, "the tree's cell is taken");
        assert_eq!(g.world.map.cost((6, 3)), Some(9), "the tree's cell is paved after all");
        for t in [(8, 6), (7, 6), (6, 6), (5, 5), (8, 3)] {
            assert_eq!(g.world.location_covering(t), Some(0), "{t:?} is not the building's");
            assert_eq!(g.world.map.cost(t), Some(crate::rules::map::ROAD), "{t:?} is not road");
        }
    }

    /// The beta's map function 30: the armies and the hero on the footprint's changed cells
    /// move to the nearest free tile — the rings 1..=13 around it each taken row by row from
    /// the top left, the tile itself not counting, any building tile not free; none free
    /// leaves it. The hero's free tile counts the armies' too, priced after their moves.
    #[test]
    fn beta_function_30_moves_the_armies_and_the_hero_off_changed_cells() {
        let sizes = [((2, 0), (2, 2))];
        // The village 1×1 at (8, 6) grows to 2×2: (7, 5), (8, 5) and (7, 6) are taken.
        let grown = |events: Vec<DtEvent>| {
            let mut s = world(events);
            s.buildings = vec![building(BuildingType::Village, 8, 6, (1, 1))];
            s
        };
        // An army on a taken cell goes to the nearest free tile; one inside the old shape
        // that the new shape keeps is not on a changed cell and stays.
        let mut s = grown(vec![op(30, 1, 1, 2)]);
        s.armies = vec![army(1, 7, 6, 1, &[troop(4, 0, 1)]), army(2, 8, 6, 1, &[troop(4, 0, 1)])];
        let g = fire_with(Build::CommunityBeta121, &s, &sizes, |_| {});
        let a = &g.world.armies[0];
        assert_eq!(a.tile(&g.world.map), (6, 5), "the army on the taken cell does not move");
        assert_eq!(a.post, (6, 5));
        assert!(a.path.is_empty(), "the route is dropped");
        assert_eq!(g.world.armies[1].tile(&g.world.map), (8, 6), "the army inside the old shape stays");
        // The hero on a changed cell the same way — the armies' tiles not free.
        let mut s = grown(vec![op(30, 1, 1, 2)]);
        s.header.heroes[0] = hero(7, 6, 100, &[troop(4, 0, 1)]);
        s.armies = vec![army(1, 6, 5, 1, &[troop(4, 0, 1)])];
        let g = fire_with(Build::CommunityBeta121, &s, &sizes, |_| {});
        // The nearest free tile of (7, 6) row by row: (6, 5) the army holds, (7, 5) and
        // (8, 5) the building takes, (6, 6) free.
        assert_eq!(g.tile(), (6, 6), "the hero on the changed cell does not move");
        assert_eq!(g.world.armies[0].tile(&g.world.map), (6, 5), "the army off the changed cells stays");
    }

    /// The beta's map function 30: a kind change to a town, castle, fort or ruin without a
    /// garrison record yet gives it the scenario's garrison; to ruins the owner goes away as
    /// the function 28's gold −1 takes it. The income, the name and the rest stay.
    #[test]
    fn beta_function_30_regarrisons_and_unowns_the_new_kind() {
        // The village with scenario garrison slots becomes a castle: the garrison from them.
        let mut b = building(BuildingType::Village, 8, 6, (1, 1));
        b.gold_per_day = 7;
        b.name = "Old village".into();
        b.garrison[0] = troop(4, 0, 2);
        let mut s = world(vec![op(30, 1, 0, 103)]);
        s.buildings = vec![b];
        let g = fire_with(Build::CommunityBeta121, &s, &[], |_| {});
        let l = &g.world.locations[0];
        assert_eq!(l.kind, LocationKind::Castle);
        assert_eq!(l.garrison.len(), 2, "the garrison from the scenario's slots");
        assert!(l.garrison.iter().all(|t| t.unit == UnitId(4) && t.level == 1));
        assert_eq!(l.garrison[0].last_paid, g.world.start.total_minutes() as u64, "the garrison draws no wage");
        assert_eq!((l.gold_income, l.name.as_str()), (7, "Old village"), "the income and the name stay");
        // The castle of an army becomes ruins: the owner goes, the faction neutral.
        let mut b = building(BuildingType::Castle, 8, 6, (1, 1));
        b.owner_army = 1;
        b.relations = [2, 1, 0, -1];
        let mut s = world(vec![op(30, 1, 0, 112)]);
        s.buildings = vec![b];
        let g = fire_with(Build::CommunityBeta121, &s, &[], |_| {});
        let l = &g.world.locations[0];
        assert_eq!(l.kind, LocationKind::Ruins);
        assert_eq!(l.owner, Owner::Neutral);
        // A castle whose garrison is dead keeps its empty record: no new one (0x48b2fec).
        let mut b = building(BuildingType::Castle, 8, 6, (1, 1));
        b.garrison[0] = troop(4, 0, 2);
        let mut s = world(vec![op(30, 1, 0, 104)]);
        s.buildings = vec![b];
        let beaten = fire_with(Build::CommunityBeta121, &s, &[], |g| g.world.locations[0].garrison.clear());
        assert_eq!(beaten.world.locations[0].kind, LocationKind::Fort);
        assert!(beaten.world.locations[0].garrison.is_empty(), "no new garrison");
        assert_eq!((l.faction, l.attitude, l.relations), (3, 0, [0, 0, 0, 0]), "as the function 28's gold −1");
    }

    /// The beta's function 32: the changed hire slots keep their places after a load, where the
    /// map's own slots would otherwise come back.
    #[test]
    fn beta_function_32_hire_slots_survive_a_load() {
        let s = f32_scenario();
        let mut g = f32_game(Build::CommunityBeta121, &s);
        for (kind, m) in [(1004, 5), (1001, 3), (1002, 4), (1001, 0)] {
            g.edit_building(2, kind, m, &[], &[]);
        }
        let slots = |g: &Game| g.world.locations[1].recruits.iter().map(|r| (r.unit.0, r.slot)).collect::<Vec<_>>();
        assert_eq!(slots(&g), vec![(4, 0), (2, 1)]);
        let mut h: Game = serde_json::from_str(&serde_json::to_string(&g).unwrap()).unwrap();
        h.content = g.content.clone();
        h.world.restore_statics(crate::rules::world::World::from_scenario(&s, &g.content)).unwrap();
        assert_eq!(slots(&h), vec![(4, 0), (2, 1)]);
    }

    /// The beta's map function 30: the kind, picture, size and ownership survive a save, and
    /// with them the map — the changed building's costs, the footprint index and its tile
    /// after the load.
    #[test]
    fn beta_function_30_survives_a_save() {
        let mut b = building(BuildingType::Village, 8, 6, (1, 1));
        b.garrison[0] = troop(4, 0, 2);
        let mut s = world(vec![op(30, 1, 1, 103)]);
        s.buildings = vec![b];
        let sizes = [((3, 0), (2, 3))];
        let g = fire_with(Build::CommunityBeta121, &s, &sizes, |_| {});
        // Village → Castle (m 103), picture (3, 0), size 2×3: the anchor (8, 6) stays.
        let l = &g.world.locations[0];
        assert_eq!((l.kind, l.picture, l.size), (LocationKind::Castle, (3, 0), (2, 3)));
        assert_eq!(l.anchor, (8, 6));
        assert_eq!(l.tile, (8, 5), "the footprint's centre");
        assert!(g.world.buildings_rev > 0, "the drawn map is made again");
        assert_eq!(l.garrison.len(), 2, "the garrison from the slots");
        // The taken cells are the building's, road and all.
        let taken = [(7, 4), (8, 4), (7, 5), (8, 5), (7, 6)];
        for t in taken {
            assert_eq!(g.world.location_covering(t), Some(0), "{t:?} is not the building's");
            assert_eq!(g.world.map.cost(t), Some(crate::rules::map::ROAD), "{t:?} is not road");
        }
        // The save, the load and the map's statics back: the changed building keeps all of it.
        let json = serde_json::to_string(&g).unwrap();
        let mut h: Game = serde_json::from_str(&json).unwrap();
        h.content = g.content.clone();
        h.world.restore_statics(crate::rules::world::World::from_scenario(&s, &g.content)).unwrap();
        let l = &h.world.locations[0];
        assert_eq!((l.kind, l.picture, l.size), (LocationKind::Castle, (3, 0), (2, 3)));
        assert_eq!(l.anchor, (8, 6));
        assert_eq!(l.tile, (8, 5));
        assert_eq!(l.owner, Owner::Neutral);
        assert_eq!(l.garrison.len(), 2);
        for t in taken {
            assert_eq!(h.world.location_covering(t), Some(0), "{t:?} is not the building's after the load");
            assert_eq!(h.world.map.cost(t), Some(crate::rules::map::ROAD), "{t:?} is not road after the load");
        }
    }

    /// A world of 300 armies, as a beta 1.2.1 map reaches past a byte: the scenario's 255 — the
    /// numbers a file's own byte holds — and a package's spawned 256..=300. Army 290, a spawned
    /// one whose number is past 255, moves (function 20, 0x48b3203), fights, is the target of
    /// functions 7, 28 (0x48b5b3d) and 29 (0x48b62d1), owns a building, and survives a save and
    /// a recording.
    #[test]
    fn a_world_of_300_armies_lets_army_290_act() {
        use crate::rules::magic::CastTarget;
        use crate::rules::recording::stream::{decode, encode, Entry, Input, PlayerAction, Stamp};
        // Each event names army 290 in a different argument: the holder (7), the mana (20), the
        // new owner (28) and the mark's target (29).
        let mut s = world(vec![
            op(7, 290, 0, 5),
            op(20, 6, 8, 290),
            op(28, 1, 290, 0),
            op(29, 290, 1, 0),
        ]);
        // The scenario's armies 1..=255, one warrior each, on a cell away from the hero.
        s.armies = (1..=255u8).map(|id| army(id, 3, 9, -2, &[troop(4, 0, 1)])).collect();
        // The only building, the first: a village at (9, 2), id 1.
        s.buildings = vec![building(BuildingType::Village, 9, 2, (1, 1))];
        let mut g = fire(Build::CommunityBeta121, &s, |g| {
            // The spawned armies 256..=300, a warrior each. Their ids sit at or above the
            // package base, so a save carries them and `restore_statics` lets them through.
            for id in 256..=300u16 {
                g.world.spawn_army(id, (2, 9), 4, 4, vec![Troop::new(UnitId(4), 1, Slot::new(Row::Front, 1))], 10);
            }
        });
        // All 300 stand on the map, army 290 among them, its number and uid past a byte.
        assert_eq!(g.world.armies.len(), 300);
        assert!(g.world.inactive.is_empty());
        let uid = g.world.armies.iter().find(|a| a.id == 290).map(|a| a.uid).expect("army 290");
        assert!(uid > 255, "army 290's uid is past a byte");
        // Function 20 moved it to (6, 8); function 7 made its first unit a shooter.
        let army = g.world.armies.iter().find(|a| a.id == 290).expect("army 290");
        assert_eq!(army.tile(&g.world.map), (6, 8));
        assert_eq!(army.troops[0].unit, UnitId(5));
        // Function 28 gave the village to army 290, which took it as its home; function 29
        // marked it serving without pay.
        assert_eq!(g.world.locations[0].owner, Owner::Army(290));
        assert_eq!(army.home, Some(0));
        assert!(army.free_pay);
        // It fights: a battle opens against it by its number past 255.
        let foe = g.world.armies.iter().position(|a| a.id == 290).unwrap();
        EventWorld::start_battle(&mut g, 290);
        assert_eq!(g.foe, Some(Foe::Army(foe)), "the fight opens against army 290");
        // The save and the load: army 290 and every change come back.
        let json = serde_json::to_string(&g).unwrap();
        let mut h: Game = serde_json::from_str(&json).unwrap();
        h.content = g.content.clone();
        h.world.restore_statics(crate::rules::world::World::from_scenario(&s, &g.content)).unwrap();
        assert_eq!(h.world.armies.len(), 300, "the load keeps all 300");
        let army = h.world.armies.iter().find(|a| a.id == 290).expect("army 290 after the load");
        assert_eq!(army.uid, uid);
        assert_eq!(army.tile(&h.world.map), (6, 8));
        assert_eq!(army.troops[0].unit, UnitId(5));
        assert_eq!(h.world.locations[0].owner, Owner::Army(290));
        assert_eq!(army.home, Some(0));
        assert!(army.free_pay);
        // The recording: a spell on army 290 — its uid past 255 — round-trips through the stream.
        let cast = Entry { at: Stamp::default(), input: Input::Player(PlayerAction::Cast { spell: 1, target: CastTarget::Army(uid) }) };
        let bytes = encode(std::slice::from_ref(&cast));
        assert_eq!(decode(&bytes).unwrap(), vec![cast]);
    }
}

#[cfg(test)]
mod real_maps {
    //! РК1 with the player's install; skipped without `RAZDOR_DT_DIR`. Numbers only.
    use super::*;
    use crate::dt::install::DtInstall;
    use crate::rules::content::{Content, HeroClass};
    use std::sync::Arc;

    /// Answers every question Yes; counts the messages.
    fn settle(g: &mut Game, events: Vec<Event>, messages: &mut usize) {
        let mut queue = events;
        for _ in 0..200 {
            if queue.is_empty() {
                break;
            }
            let mut next = Vec::new();
            for e in queue {
                match e {
                    Event::Script(EventOutcome::Fired { message: true, .. }) => *messages += 1,
                    Event::Script(EventOutcome::Question(_)) => {
                        *messages += 1;
                        next.extend(g.answer_question(true));
                    }
                    _ => {}
                }
            }
            next.extend(g.drain_events());
            queue = next;
        }
    }

    /// РК3 → РК4 (the capital to the eastern province, report 1075): РК4's header bytes 0x110
    /// are [1, 1, 1, 1, 1, 0, 0] (events.md §12), so the gold, the mana, the book and the worn
    /// items carry, but the old pack and the old army are replaced by РК4's own (its preset
    /// army, its preset pack). Kept by 68a0988a; the old hero's own record always comes.
    #[test]
    fn the_eastern_province_drops_the_old_army_and_pack_and_keeps_the_worn_items() {
        let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
        let dt = DtInstall::load(std::path::Path::new(&dir)).expect("install loads");
        let c = Arc::new(Content::from_dt(&dt));
        let load = |name: &str| dt.maps.iter().find(|m| m.name == name).unwrap().load().unwrap();
        let (rk3, rk4) = (load("РК3-Столица"), load("РК4-Восточная провинция"));
        assert_eq!(rk4.header.carry_over, [1, 1, 1, 1, 1, 0, 0]);
        let mut old = Game::from_scenario(c.clone(), &rk3, HeroClass::Knight);
        let _ = old.drain_events();
        for _ in 0..3 {
            let u = old.squad[0].clone();
            old.squad.push(u);
        }
        old.pack = vec![ItemId(3), ItemId(5)].into();
        old.squad[0].items[0] = Some(ItemId(7));
        old.gold = 500;
        let army: Vec<Unit> = old.squad.iter().skip(1).cloned().collect();
        let prev = NextMap {
            experimental: Default::default(),
            name: "РК4-Восточная провинция.DTm".into(),
            branch: None,
            gold: Some(old.gold),
            mana: Some(old.mana),
            fame: true,
            hero: old.squad[0].clone(),
            spells: Some(old.spells.clone()),
            hero_items: true,
            inventory: Some(old.pack.clone()),
            army: Some(army),
            flags: String::new(),
            class: HeroClass::Knight,
            hero_name: None,
            figure: None,
            journal: crate::rules::journal::History::default(),
            chronicle: Default::default(),
        };
        let preset = Game::from_scenario(c.clone(), &rk4, HeroClass::Knight);
        let g = Game::from_campaign(c.clone(), &rk4, &prev);
        assert_eq!(g.squad.len(), preset.squad.len(), "the old army is replaced by РК4's preset army");
        assert_eq!(g.pack.entries().count(), preset.pack.entries().count(), "the old pack is replaced by РК4's pack");
        assert_eq!(g.squad[0].items[0], Some(ItemId(7)), "byte 4: the worn items stay");
        assert_eq!(g.gold, old.gold, "byte 0: the gold is set to the old amount");
    }

    /// Устье Трейна: event 66 ("- Проверка на меч", +DelSword) is on the wooden bridge at
    /// (32, 51) and is the only setter of the flag that event 78 needs to take the sword after
    /// the fight with Сэлдом. A walk that ends on a bridge enters it for its local events
    /// (world.md §7.2: "a bridge counts as the building the hero is on for events"), with the
    /// sword in the pack or worn.
    #[test]
    fn a_walk_ending_on_a_bridge_runs_its_events() {
        let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
        let dt = DtInstall::load(std::path::Path::new(&dir)).expect("install loads");
        let c = Arc::new(Content::from_dt(&dt));
        let s = dt.maps.iter().find(|m| m.name == "Устье Трейна").unwrap().load().unwrap();
        for worn in [false, true] {
            let mut g = Game::from_scenario(c.clone(), &s, HeroClass::Knight);
            let _ = g.drain_events();
            if worn {
                let cells = crate::rules::items::slot_count(&c);
                *g.squad[0].items.iter_mut().take(cells).find(|i| i.is_none()).unwrap() = Some(ItemId(2));
            } else {
                EventWorld::give_item(&mut g, 2);
            }
            // The bridge is not on the hero's land route: he is put beside it.
            g.teleport_player(30, 49);
            let _ = g.drain_events();
            assert!(g.set_destination((32, 51)), "a route onto the bridge");
            for _ in 0..400_000 {
                if !g.moving() {
                    break;
                }
                let _ = g.tick(0.05);
            }
            assert_eq!(g.tile(), (32, 51));
            assert!(g.location.is_none(), "a bridge is never entered");
            // A message window that opened on the way holds the scan until its OK; the scan
            // then goes on with the bridge under him (events.md §2).
            for _ in 0..20 {
                if !g.script().unwrap().holds_window() {
                    break;
                }
                let _ = g.event_window_closed();
            }
            assert!(g.script().unwrap().flag("DelSword"), "event 66 ran on the bridge (worn: {worn})");
        }
    }

    /// Coven Time(2) (the Evolution mod, a community map: the install and the map come from
    /// `RAZDOR_COMMUNITY_DIR`, skipped without it), the obelisk «Монумент Безумия» at (43, 1)
    /// (backlog 1674). An obelisk opens no window, but its local events are scanned when the
    /// hero walks into it: the original sets the hero's building for every non-bridge building
    /// (0x497c68), the scan after the step checks the local events of that building (0x4abfbc),
    /// and Building_Enter (0x4bbc84) skips only the window for types 13–15. The walk here ends on
    /// the one-cell obelisk from outside, which only the arrival (0x4ae5d8) enters.
    #[test]
    fn an_obelisks_local_events_run_when_the_hero_walks_in() {
        let Some(root) = std::env::var_os("RAZDOR_COMMUNITY_DIR") else { return };
        let root = std::path::PathBuf::from(root);
        let dt = DtInstall::load(&root.join("evolution/install")).expect("install loads");
        let c = Arc::new(Content::from_dt(&dt));
        let s = crate::dt::dtm::Scenario::load(&root.join("evolution/maps/Coven Time(2).DTm")).expect("map loads");
        let mut g = Game::from_scenario(c.clone(), &s, HeroClass::Knight);
        let _ = g.drain_events();
        let obelisk = (0..g.world.locations.len()).find(|&l| g.world.locations[l].kind == crate::rules::world::LocationKind::Obelisk).expect("an obelisk");
        let anchor = g.world.locations[obelisk].anchor;
        let local: Vec<EventId> = s.buildings[g.world.locations[obelisk].id as usize - 1].events().collect();
        assert!(!local.is_empty(), "the obelisk has local events");
        let beside = [(-1, 0), (1, 0), (0, -1), (0, 1)]
            .map(|(dx, dy)| (anchor.0 + dx, anchor.1 + dy))
            .into_iter()
            .find(|&t| g.world.map.passable(t) && g.world.location_covering(t).is_none())
            .expect("a passable cell beside the obelisk");
        // Event 405 asks that the monument's guard, army 1 beside it (43, 2), was beaten by the
        // player (its defeated check): that battle is recorded here.
        g.beaten_armies.insert(1);
        g.teleport_player(beside.0, beside.1);
        let _ = g.drain_events();
        assert!(g.set_destination(anchor), "a route into the obelisk");
        let mut events = Vec::new();
        for _ in 0..400_000 {
            if !g.moving() {
                break;
            }
            events.extend(g.tick(0.05));
        }
        assert_eq!(g.tile(), anchor);
        assert_eq!(g.location, Some(obelisk), "he stands in the obelisk");
        assert!(g.window_at(obelisk).is_none(), "an obelisk opens no window (0x4bbc84, types 13–15)");
        events.extend(g.drain_events());
        for _ in 0..20 {
            if !g.script().unwrap().holds_window() {
                break;
            }
            events.extend(g.event_window_closed());
        }
        let fired_ids: Vec<EventId> = events
            .iter()
            .filter_map(|e| match e {
                Event::Script(EventOutcome::Fired { event, .. }) => Some(*event),
                _ => None,
            })
            .collect();
        assert!(local.iter().any(|id| fired_ids.contains(id)), "one of its local events {local:?} fires on entering; fired {fired_ids:?}");
    }

    /// Устье Трейна (the base install): the merchant joins the hero (event 150, its question
    /// yes), then the hero's whole army falls in a battle (events.md §11: a lost battle plays
    /// no map event). Event 157 «Купец погиб» (the merchant is not in the living army) must not
    /// fire after it (backlog 1681). The battle's end (0x4c527d) runs no scan; the defeat report
    /// follows 250 ms later, and its OK ends the game.
    #[test]
    fn a_lost_battle_runs_no_map_event() {
        let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
        let dt = DtInstall::load(std::path::Path::new(&dir)).expect("install loads");
        let c = Arc::new(Content::from_dt(&dt));
        let s = dt.maps.iter().find(|m| m.name == "Устье Трейна").unwrap().load().unwrap();
        let mut g = Game::from_scenario(c.clone(), &s, HeroClass::Knight);
        let _ = g.drain_events();
        for _ in 0..20 {
            if !g.script().unwrap().holds_window() {
                break;
            }
            let _ = g.event_window_closed();
        }
        let joined = g.force_event(150);
        assert!(joined.iter().any(|e| matches!(e, Event::Script(EventOutcome::Question(150)))), "the merchant asks to join: {joined:?}");
        let _ = g.answer_question(true);
        for _ in 0..20 {
            if !g.script().unwrap().holds_window() {
                break;
            }
            let _ = g.event_window_closed();
        }
        let _ = g.drain_events();
        g.foe = Some(crate::rules::game::Foe::Army(0));
        let mut b = g.start_battle();
        b.begin();
        for f in b.fighters.iter_mut().filter(|f| f.team == crate::rules::battle::Team::Player) {
            f.hp = 0;
        }
        assert_eq!(g.resolve_battle(&b), crate::rules::game::BattleResult::Defeat);
        let after = g.drain_events();
        let fired: Vec<EventId> = after
            .iter()
            .filter_map(|e| match e {
                Event::Script(EventOutcome::Fired { event, .. }) => Some(*event),
                Event::Script(EventOutcome::Question(id)) => Some(*id),
                _ => None,
            })
            .collect();
        assert!(fired.is_empty(), "no map event runs after a lost battle (events.md §11): {fired:?}");
    }

    /// Reads every message window that holds the scan (OK), as the player does.
    fn close_windows(g: &mut Game) {
        for _ in 0..20 {
            if !g.script().unwrap().holds_window() {
                break;
            }
            let _ = g.event_window_closed();
        }
        let _ = g.drain_events();
    }

    /// Устье Трейна, the walk across the bridge (events.md §2 step 3, world.md §2 steps 3–4):
    /// the bridge's cells (31, 50) → (32, 51) → (33, 52) are the building he is on for events
    /// on every step, so event 66 ("- Проверка на меч", +DelSword, silent) runs on the step onto
    /// (32, 51), and the walk goes on. (The fight that event 78 needs, with army 19, is not
    /// scripted here: the army is inactive until the church's events of the town chain.)
    #[test]
    fn a_walk_across_a_bridge_runs_its_events_without_stopping_the_walk() {
        let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
        let dt = DtInstall::load(std::path::Path::new(&dir)).expect("install loads");
        let c = Arc::new(Content::from_dt(&dt));
        let s = dt.maps.iter().find(|m| m.name == "Устье Трейна").unwrap().load().unwrap();
        for worn in [false, true] {
            let mut g = Game::from_scenario(c.clone(), &s, HeroClass::Knight);
            let _ = g.drain_events();
            if worn {
                let cells = crate::rules::items::slot_count(&c);
                *g.squad[0].items.iter_mut().take(cells).find(|i| i.is_none()).unwrap() = Some(ItemId(2));
            } else {
                EventWorld::give_item(&mut g, 2);
            }
            g.teleport_player(30, 49);
            close_windows(&mut g);
            assert!(g.plan((33, 52)).contains(&(32, 51)), "the route crosses the bridge");
            assert!(g.set_destination((33, 52)));
            let mut events = Vec::new();
            for _ in 0..400_000 {
                if !g.moving() {
                    break;
                }
                events.extend(g.tick(0.05));
            }
            assert_eq!(g.tile(), (33, 52), "the walk goes on past the bridge's cell (32, 51)");
            assert!(!events.iter().any(Event::needs_reading), "event 66 is silent: no window stops the walk");
            assert!(g.script().unwrap().flag("DelSword"), "event 66 ran on the step onto the bridge (worn: {worn})");
            assert_eq!(g.script().unwrap().times_fired(66), 1);
            assert!(g.location.is_none(), "a bridge is never entered");

            // The sword is still his: nothing takes it on the way (event 78 needs the fight with
            // Сэлдом, army 19, which is inactive until the church's events bring him on the map).
            let (pack, worn_items) = EventWorld::player_items(&g);
            assert!(pack.contains(&2) || worn_items.contains(&2), "the sword is still his");
            assert_eq!(g.script().unwrap().times_fired(78), 0);
        }
    }

    #[test]
    fn rk1_opening_and_first_buildings_for_every_class() {
        let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
        let dt = DtInstall::load(std::path::Path::new(&dir)).expect("install loads");
        let c = Arc::new(Content::from_dt(&dt));
        let s = dt.maps.iter().find(|m| m.name.starts_with("РК1")).unwrap().load().unwrap();
        for class in HeroClass::ALL {
            let mut g = Game::from_scenario(c.clone(), &s, class);
            let mut messages = 0;
            let opening = g.drain_events();
            settle(&mut g, opening, &mut messages);
            let at_start = messages;
            // The two buildings nearest on foot.
            let mut visited = Vec::new();
            for _ in 0..2 {
                let from = g.tile();
                let Some((l, _)) = g.world.nearest_location(from, |l| !l.kind.is_bridge() && !visited.contains(&l.id)) else { break };
                visited.push(g.world.locations[l].id);
                g.set_destination(g.world.locations[l].tile);
                for _ in 0..40_000 {
                    if g.foe.is_some() || g.pending_question().is_some() {
                        break;
                    }
                    if !g.moving() {
                        if g.location == Some(l) {
                            break;
                        }
                        // Stopped to read: go on.
                        if !g.set_destination(g.world.locations[l].tile) {
                            break;
                        }
                    }
                    let events = g.tick(0.05);
                    settle(&mut g, events, &mut messages);
                }
                if g.foe.is_some() {
                    break;
                }
                // Leave the building for the next walk.
                g.location = None;
            }
            let engine = g.script().unwrap();
            println!(
                "РК1 {class:?}: {at_start} messages at the start, {messages} after {} buildings; {} firings, {} quests ({} done), day {}",
                visited.len(),
                engine.total_fired(),
                engine.journal().len() + engine.completed_quests().len(),
                engine.completed_quests().len(),
                g.clock.day_index() - g.world.start.day_index()
            );
            assert!(messages >= 1, "{class:?}: at least one dialog");
        }
    }


    /// Другой берег's tavern «В Таверне #4» (event 164, a question; it opens on day 3 of the
    /// map, `start_time` 4320): the step onto its first cell brings the noon report, the step
    /// onto the last cell the question. The building waits for the question (world.md §7.2):
    /// the report's OK does not enter it, and the answer does, once the event's message is read.
    #[test]
    fn a_tavern_question_at_noon_is_read_before_its_building_opens() {
        use crate::rules::clock::Clock;
        use crate::rules::world::LocationKind;
        let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
        let dt = DtInstall::load(std::path::Path::new(&dir)).expect("install loads");
        let c = Arc::new(Content::from_dt(&dt));
        let s = dt.maps.iter().find(|m| m.name == "Другой берег").expect("the map").load().unwrap();
        let mut g = Game::from_scenario(c, &s, HeroClass::Knight);
        let mut messages = 0;
        let opening = g.drain_events();
        settle(&mut g, opening, &mut messages);
        close_windows(&mut g);
        // The tavern of event 164: building id 98 (its tile is (12, 37), a 2 × 2 footprint).
        let l = g.world.locations.iter().position(|l| l.kind == LocationKind::Tavern && l.id == 98).expect("the tavern");
        let tile = g.world.locations[l].tile;
        // The hero on the free cell (10, 37), outside the footprint, with the clock just before
        // the noon of day 3.
        g.pos = g.world.map.center((tile.0 - 2, tile.1));
        g.location = None;
        g.clock = Clock::at_minutes(g.world.start.total_minutes() as u64 + 3 * 1440 + 11 * 60 + 55);
        assert!(g.set_destination(tile));
        let mut shown = Vec::new();
        let mut report_closed = false;
        for _ in 0..20_000 {
            if !g.moving() && !g.holds_events() {
                break;
            }
            // He has arrived, the report is on screen and the question is still held.
            if !report_closed && !g.moving() && g.holds_events() && shown.iter().any(|e| matches!(e, Event::NewDay(_))) {
                report_closed = true;
                assert!(g.enter_waiting_building().is_empty(), "the building waits for the held question");
            }
            shown.extend(g.tick_shown(0.016));
            if shown.contains(&Event::Script(EventOutcome::Question(164))) && !g.holds_events() {
                break;
            }
        }
        assert!(report_closed, "the noon report came with the arrival: {shown:?}");
        assert_eq!(g.pending_question(), Some(164), "the question is shown: {shown:?}");
        assert!(g.enter_waiting_building().is_empty(), "still waiting for the answer");
        // Yes: the event's message is a window of its own, which the building waits for too.
        let answer = g.answer_question(true);
        assert!(answer.contains(&Event::Script(EventOutcome::Fired { event: 164, message: true })), "{answer:?}");
        // Its OK, as the UI reports it when the window closes.
        let _ = g.event_window_closed();
        assert_eq!(g.enter_waiting_building(), vec![Event::Arrived(l)]);
    }

    /// Другой берег's bridge toll (a player's report: the toll was never asked). The bridge's
    /// ends are event points 10 (19,120) and 11 (13,114), on its cells: 136 «На мосту» (listed
    /// on point 11) sets flag BG; the middle point 9 (15,116) lists 137 «Встреча с охраной»,
    /// which needs BG, clears it and chains the toll question 139. The original reads the point
    /// under the hero before the building he stands in (0x4abfbc, events.md §2), so both fire
    /// on the bridge's cells. Walks as a step does, through `set_destination` and `tick_shown`.
    #[test]
    fn other_shore_the_bridge_toll_is_asked_on_the_bridge() {
        let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
        let dt = DtInstall::load(std::path::Path::new(&dir)).expect("install loads");
        let c = Arc::new(Content::from_dt(&dt));
        let s = dt.maps.iter().find(|m| m.name == "Другой берег").expect("the map").load().unwrap();
        let mut g = Game::from_scenario(c, &s, HeroClass::Knight);
        let _ = g.drain_events();
        close_windows(&mut g);
        let tile_of = |g: &Game, id: u16| g.world.points.iter().find(|p| p.id == id).expect("the point").tile;
        assert_eq!(tile_of(&g, 11), (13, 114), "point 11 is the bridge's end");
        assert_eq!(tile_of(&g, 9), (15, 116), "point 9 is on the bridge");
        // Walks as a step does: the scan runs on each step, the windows are read as they open.
        let walk = |g: &mut Game, to: (i32, i32)| {
            let mut shown = Vec::new();
            for _ in 0..20_000 {
                if !g.moving() && !g.holds_events() {
                    break;
                }
                shown.extend(g.tick_shown(0.016));
                if g.pending_question().is_some() {
                    shown.extend(g.answer_question(false));
                }
                while g.script().is_some_and(|s| s.holds_window()) {
                    shown.extend(g.event_window_closed());
                }
            }
            assert_eq!(g.tile(), to, "walked to {to:?}");
            shown
        };
        // The bridge's west end is on the land at (12, 114) (its cells run diagonally from
        // (13, 114) to (19, 120)); the fog is revealed around it, as a player's walk would
        // have explored it, because a route runs only over explored cells.
        g.fog.reveal(15, 117, 8);
        g.location = None;
        g.pos = g.world.map.center((12, 114));
        let end = (13, 114);
        assert!(g.set_destination(end), "a route from the west end onto point 11");
        let shown = walk(&mut g, end);
        assert!(g.script().unwrap().flag("BG"), "136 «На мосту» set BG on the bridge's end: {shown:?}");
        assert!(g.script().unwrap().times_fired(136) > 0, "{shown:?}");
        // Onwards to point 9 in the middle: 137 needs BG and chains the toll question 139.
        assert!(g.set_destination((15, 116)), "a route to point 9");
        let shown = walk(&mut g, (15, 116));
        assert!(
            shown.contains(&Event::Script(EventOutcome::Question(139))) || g.script().unwrap().times_fired(139) > 0,
            "the toll question opens in the middle of the bridge: {shown:?}"
        );
    }

    /// Report 1375: Warlock's army (id 23, «Армия Ротгера фон Варлока») attacked from the ghost's
    /// grave (point 57 at (186, 18)): event 109 «Месть Призрака» must not open on the attack
    /// (0x4ae72c zeroes the noted point before the contact check, 0x4ae776), so the battle starts.
    #[test]
    fn an_attack_from_the_ghosts_grave_starts_the_battle() {
        let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
        let dt = DtInstall::load(std::path::Path::new(&dir)).expect("install loads");
        let c = Arc::new(Content::from_dt(&dt));
        let s = dt.maps.iter().find(|m| m.name == "ДС2-Страшная история").unwrap().load().unwrap();
        let mut g = Game::from_scenario(c, &s, HeroClass::Knight);
        let _ = g.drain_events();
        while g.script().unwrap().holds_window() {
            let _ = g.event_window_closed();
        }
        // The flags of the ghost's chain: 106 «Благодарность Призрака» answered Yes, flag PK set.
        g.script.as_mut().unwrap().fired_for_test(106);
        g.script.as_mut().unwrap().set_flag_string("PK ");
        g.reveal(186, 18, 12);
        use crate::rules::events::EventWorld as _;
        g.activate_army(23);
        let i = g.world.armies.iter().position(|a| a.id == 23).expect("Warlock's army on the map");
        g.world.armies[i].pos = g.world.map.center((186, 19));
        g.pos = g.world.map.center((186, 18));
        assert!(g.set_destination((186, 19)), "the attack route");
        let mut events = Vec::new();
        for _ in 0..10_000 {
            if !g.moving() {
                break;
            }
            events.extend(g.tick(0.15));
        }
        let ghost = Event::Script(EventOutcome::Fired { event: 109, message: true });
        assert!(!events.contains(&ghost), "the ghost opened on the attack: {events:?}");
        assert!(g.foe.is_some(), "the battle with Warlock opens: {events:?}");
    }
}


/// Razdor's «Расстановка новых юнитов» (`arrange_new_units`): where an event's joiners stand.
#[cfg(test)]
mod arrange_new_units_tests {
    use super::*;
    use crate::rules::content::testkit as ck;
    use crate::rules::content::{ExperimentalRules, HeroClass, MagicDirection, MagicSchool, UnitDef};
    use crate::rules::events::EventWorld;
    use crate::rules::formation::Row;
    use crate::rules::world::testkit::{hero, scenario, troop};
    use std::sync::Arc;

    /// Units 1–3 the hero classes, 4 a warrior, 5 a shooter, 6 a weak peasant (5 HP, no attack).
    fn game(on: bool, class: HeroClass, start: &[u16]) -> Game {
        let units = vec![
            ck::warrior(1, 20, 5),
            ck::mage(2, 10, MagicSchool::Elemental, MagicDirection::ToEnemy),
            ck::shooter(3, 15),
            ck::warrior(4, 10, 2),
            ck::shooter(5, 8),
            UnitDef { hits: 5, ..ck::unit(6, "peasant") },
        ];
        let base = ck::content(units, Vec::new());
        let c = Arc::new(base.with_experimental(ExperimentalRules { arrange_new_units: on, ..Default::default() }));
        let mut s = scenario(16, 12);
        let troops: Vec<_> = start.iter().map(|&u| troop(u, 0, 1)).collect();
        s.header.heroes[0] = hero(2, 2, 100, &troops);
        Game::from_scenario(c, &s, class)
    }

    /// An event's joiners, the way the event engine adds them (events.rs, units_add).
    fn join(g: &mut Game, units: &[u16]) {
        let alone = g.hero_alone();
        for &u in units {
            g.add_unit(u, 0, None);
        }
        g.arrange_joined(alone);
    }

    fn rows(g: &Game) -> Vec<Row> {
        g.squad.iter().map(|u| u.slot.row).collect()
    }

    #[test]
    fn a_lone_mage_hero_steps_back_when_a_warrior_joins() {
        let mut g = game(true, HeroClass::Archmage, &[]);
        assert!(g.hero_alone());
        join(&mut g, &[4]);
        assert_eq!(rows(&g), vec![Row::Back, Row::Front]);
    }

    #[test]
    fn shooters_joining_a_lone_warrior_hero_stand_behind_him() {
        let mut g = game(true, HeroClass::Knight, &[]);
        join(&mut g, &[3, 3]);
        assert_eq!(rows(&g), vec![Row::Front, Row::Back, Row::Back]);
    }

    #[test]
    fn units_already_in_the_army_never_move() {
        let mut g = game(true, HeroClass::Archmage, &[5, 3]);
        assert!(!g.hero_alone());
        let before: Vec<Slot> = g.squad.iter().map(|u| u.slot).collect();
        join(&mut g, &[4]);
        let after: Vec<Slot> = g.squad.iter().take(before.len()).map(|u| u.slot).collect();
        assert_eq!(before, after);
        assert_eq!(g.squad.last().unwrap().slot.row, Row::Front);
    }

    #[test]
    fn a_weak_joiner_goes_to_the_reserve() {
        let mut g = game(true, HeroClass::Knight, &[4, 4]);
        join(&mut g, &[6]);
        assert_eq!(g.squad.last().unwrap().slot.row, Row::Reserve);
        // A strong one does not.
        join(&mut g, &[4]);
        assert_eq!(g.squad.last().unwrap().slot.row, Row::Front);
    }

    #[test]
    fn a_hero_beside_a_corpse_is_not_alone() {
        let mut g = game(true, HeroClass::Archmage, &[4]);
        g.squad[1].hp = 0;
        g.squad[1].died_at = Some(0);
        assert!(!g.hero_alone());
    }

    #[test]
    fn a_full_army_still_takes_the_joiner() {
        let mut g = game(true, HeroClass::Knight, &[]);
        while g.squad.len() < g.max_squad() {
            let taken: Vec<Slot> = g.squad.iter().map(|u| u.slot).collect();
            let slot = g.content.formation.new_unit_slot(&taken).unwrap();
            g.squad.push(Unit::new(&g.content, UnitId(4), slot));
        }
        join(&mut g, &[4]);
        assert_eq!(g.squad.len(), g.max_squad());
        let mut cells: Vec<Slot> = g.squad.iter().map(|u| u.slot).collect();
        cells.sort_by_key(|s| (s.row, s.col));
        cells.dedup();
        assert_eq!(cells.len(), g.squad.len(), "two units on one cell");
    }

    #[test]
    fn off_the_joiners_take_the_originals_cells() {
        for (class, start, joiners) in [
            (HeroClass::Archmage, &[][..], &[4u16][..]),
            (HeroClass::Knight, &[][..], &[3, 3][..]),
            (HeroClass::Archmage, &[5, 3][..], &[4][..]),
            (HeroClass::Knight, &[4, 4][..], &[6][..]),
        ] {
            let mut g = game(false, class, start);
            let mut want = g.squad.clone();
            for &u in joiners {
                let taken: Vec<Slot> = want.iter().map(|u| u.slot).collect();
                let slot = g.content.formation.new_unit_slot(&taken).unwrap();
                want.push(Unit::new(&g.content, UnitId(u as u32), slot));
            }
            let hero = g.squad[0].slot;
            join(&mut g, joiners);
            assert_eq!(g.squad[0].slot, hero);
            let got: Vec<Slot> = g.squad.iter().map(|u| u.slot).collect();
            let want: Vec<Slot> = want.iter().map(|u| u.slot).collect();
            assert_eq!(got, want, "{class:?} {start:?} + {joiners:?}");
        }
    }
}

/// The beta's wide map numbers in a game (Community Update beta 1.2.1: 0x26e2000, 0x26e2085,
/// 0x26e2197): the blocks of the map file, through the events, a save and a load.
#[cfg(test)]
mod wide_map_tests {
    use super::*;
    use crate::dt::data::Build;
    use crate::dt::dtm::{Event as DtEvent, Scenario};
    use crate::rules::content::testkit as ck;
    use crate::rules::content::HeroClass;
    use crate::rules::world::testkit::{hero, scenario, troop};
    use crate::rules::world::World;
    use std::sync::Arc;

    /// A joining event, then one that needs the joined named unit in the hero's army and pays
    /// 77 gold; the name is number 300 only through the blocks.
    fn map() -> Scenario {
        let mut s = scenario(16, 12);
        s.header.heroes[0] = hero(2, 2, 100, &[troop(4, 0, 1)]);
        let mut join = DtEvent { kind: 1, repeat: 1440, duration: 1440, once: 1, ..Default::default() };
        join.results.units_add[0] = 4;
        let mut pay = DtEvent { kind: 1, repeat: 1440, duration: 1440, once: 1, ..Default::default() };
        (pay.conditions.units_check, pay.conditions.units[0], pay.conditions.units_owner[0]) = (1, 4, 1);
        pay.results.gold = 77;
        s.events = vec![join, pay];
        let mut bytes = s.to_payload();
        let mut records: Vec<(u8, u16, u16, u8)> = vec![(3, 0, 101, 45), (3, 1, 40, 45), (6, 300, 0, 4), (6, 300, 1, 3)];
        records.extend(b"Eva".iter().enumerate().map(|(k, &b)| (6, 300, 2 + k as u16, b)));
        bytes.extend(b"DTWX\0\0\0\0");
        bytes.extend((records.len() as u32).to_le_bytes());
        for (kind, index, offset, side) in records {
            bytes.push(kind);
            bytes.extend(index.to_le_bytes());
            bytes.extend(offset.to_le_bytes());
            bytes.push(side);
        }
        Scenario::parse_payload(&bytes).unwrap()
    }

    fn game(build: Build, s: &Scenario) -> Game {
        let mut c = ck::content((1..=6).map(|i| ck::unit(i, "unit")).collect(), Vec::new());
        c.options.build = build;
        Game::from_scenario(Arc::new(c), s, HeroClass::Knight)
    }

    #[test]
    fn a_named_unit_above_255_joins_is_found_and_survives_a_save() {
        let s = map();
        let mut g = game(Build::CommunityBeta121, &s);
        for _ in 0..3 {
            g.run_script();
        }
        assert!(g.squad.iter().any(|u| u.named == 300));
        assert_eq!(g.world.named_characters.get(299).map(String::as_str), Some("Eva"));
        assert!(g.script().unwrap().happened(2).is_some(), "the second event found the unit by its number");
        let json = serde_json::to_string(&g).unwrap();
        let mut h: Game = serde_json::from_str(&json).unwrap();
        h.content = g.content.clone();
        h.world.restore_statics(World::from_scenario(&s, &g.content)).unwrap();
        assert!(h.squad.iter().any(|u| u.named == 300));
        assert_eq!(h.world.named_characters[299], "Eva");
        assert_eq!(h.gold, g.gold);
    }

    /// Past 255 points a point's number is its place in the list (0x4b314c), the record's own
    /// byte is not enough.
    #[test]
    fn three_hundred_points_keep_their_own_events() {
        let mut s = scenario(20, 20);
        s.header.heroes[0] = hero(2, 2, 100, &[troop(4, 0, 1)]);
        s.points = (0..300u16)
            .map(|i| {
                let mut p = crate::dt::dtm::Point { x: i % 20, y: i / 20, id: (i + 1) as u8, radius: 1, event_count: 1, ..Default::default() };
                p.event_slots[0] = i + 1;
                p
            })
            .collect();
        s.events = vec![DtEvent::default(); 300];
        let g = EventEngine::new(&s, Build::CommunityBeta121);
        assert_eq!((g.events_at(Place::Point(44)), g.events_at(Place::Point(300))), (vec![44].as_slice(), vec![300].as_slice()));
        let w = World::from_scenario(&s, &ck::content(Vec::new(), Vec::new()));
        assert_eq!((w.points[299].id, w.points[299].tile), (300, (19, 14)));
        assert_eq!(crate::rules::fog::lantern(&s, 300), Some(((19, 14), 1)));
    }

    #[test]
    fn community_12_ignores_the_blocks() {
        let g = game(Build::Community12, &map());
        assert!(g.squad.iter().all(|u| u.named == 0));
        assert!(g.world.named_characters.is_empty());
    }
}
