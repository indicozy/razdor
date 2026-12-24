//! The story runtime of a package (S3-D, from v2 `src/rules/triggers.rs`): attach, start, the
//! trigger queue, variables, conditions and the dialogs. The actions (`act`) are a stub until
//! S3-E/F; the arrivals (`flush_goal_arrivals`) wait for S3-G.
use super::compile::{compare, has_spell, matches, moment_name, place_has};
use super::*;
use crate::rules::ai;
use crate::rules::events::EventWorld;
use crate::rules::game::{Event, Foe, Game};
use crate::rules::units::{SpellSlot, SPELL_SLOTS};
use crate::rules::world::{Army, Troop};
use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;

impl Game {
    /// Attaches a package's story. An empty story attaches nothing. Variables the state does not
    /// hold yet take their defaults; the package generator starts from the story's seed, once.
    pub fn attach_story(&mut self, story: Story) {
        if story.is_empty() {
            self.story = None;
            return;
        }
        for (name, (_, default)) in &story.vars {
            self.triggers.vars.entry(name.clone()).or_insert_with(|| default.clone());
        }
        if self.triggers.rng == 0 {
            self.triggers.rng = story.seed.max(1);
        }
        self.story = Some(Arc::new(story));
    }

    /// The attached story, if any.
    pub fn story(&self) -> Option<&Story> {
        self.story.as_deref()
    }

    /// The hours of a `wait_hours` action, handed out once: the interface starts the player's wait with
    /// [`Game::begin_wait`] (a later action replaced an earlier one; the story's end cleared it).
    pub fn take_story_wait(&mut self) -> Option<u32> {
        self.triggers.wait.take()
    }

    /// The package's ending, once a `victory` or `defeat` action ran.
    pub fn story_end(&self) -> Option<Ending> {
        self.triggers.ended
    }

    /// Whether the story still greets army `id` (a `hero_meets_army` trigger that may run): the hero's
    /// planner goes round such an army next to him unless it was clicked, as round one with a meeting
    /// event of the original's waiting. Without it a friend in the way greets him again at every step.
    /// Razdor package feature: false without a story.
    pub(crate) fn story_greeting_waits(&self, id: ArmyId) -> bool {
        self.story.as_ref().is_some_and(|s| {
            s.triggers.iter().any(|t| matches!(&t.when, When::HeroMeetsArmy(a) if *a == id) && !(t.once && self.triggers.fired.contains(&t.id)))
        })
    }

    /// A package variable's current value.
    pub fn story_var(&self, name: &str) -> Option<VarValue> {
        self.triggers.vars.get(name).cloned()
    }

    /// The package's pictures on the map that show now (their flags hold).
    pub fn story_pictures(&self) -> impl Iterator<Item = &MapPicture> {
        let holds = |(name, want): &(String, bool)| self.triggers.vars.get(name) == Some(&VarValue::Bool(*want));
        self.story().into_iter().flat_map(|s| &s.pictures).filter(move |p| p.flags.iter().all(holds))
    }

    /// The map's look at this moment: per field, the last `[[look.at]]` entry whose flags hold and
    /// that sets the field wins. None without a `[look]`.
    pub fn story_look(&self) -> Option<LookNow> {
        let look = self.story()?.look.as_ref()?;
        let holds = |(name, want): &(String, bool)| self.triggers.vars.get(name) == Some(&VarValue::Bool(*want));
        let mut now = LookNow { hour: look.hour, snow: look.snow };
        for at in look.at.iter().filter(|a| a.flags.iter().all(holds)) {
            now.hour = at.hour.or(now.hour);
            now.snow = at.snow.or(now.snow);
        }
        Some(now)
    }

    /// A dialog of the attached story, by id.
    pub fn story_dialog(&self, id: &str) -> Option<&DialogDef> {
        self.story()?.dialogs.iter().find(|d| d.id == id)
    }

    /// A text of the story by its key (the key itself when the story has no such text).
    pub fn story_text(&self, key: &str) -> String {
        self.story().and_then(|s| s.texts.get(key)).cloned().unwrap_or_else(|| key.to_string())
    }

    /// The game starts: the triggers on `game_start` run; their events wait in
    /// [`Game::drain_events`], as the scenario's opening events do.
    pub fn start_story(&mut self) {
        let events = self.story_events(When::GameStart);
        self.pending.extend(events);
    }


    /// The player chose `choice` in dialog `dialog` (`None`: its «Далее»): the choice's actions run,
    /// then the triggers on `dialog_choice`. Returns what followed.
    pub fn answer_story_dialog(&mut self, dialog: &str, choice: Option<&str>) -> Vec<Event> {
        let Some(story) = self.story.clone() else { return Vec::new() };
        let Some(d) = story.dialogs.iter().find(|d| d.id == dialog) else { return Vec::new() };
        let mut queue = VecDeque::new();
        self.note(Trace::Answer { dialog: dialog.to_string(), choice: choice.map(str::to_string) });
        if let Some(cid) = choice {
            let Some(c) = d.choices.iter().find(|c| c.id == cid) else { return Vec::new() };
            for a in &c.then {
                self.act(a, &story, &mut queue);
            }
            queue.push_back(When::DialogChoice { dialog: d.id.clone(), choice: c.id.clone() });
        }
        self.run_queue(&story, queue)
    }

    /// The moments of a midnight that begins `day` (an absolute day index): day start every day,
    /// week start every 7th day and new moon every 28th. Called by the clock's midnight.
    pub(crate) fn story_midnight(&mut self, day: u64) -> Vec<Event> {
        if self.story.is_none() {
            return Vec::new();
        }
        let mut events = self.story_events(When::DayStart);
        if day.is_multiple_of(7) {
            events.extend(self.story_events(When::WeekStart));
        }
        if day.is_multiple_of(28) {
            events.extend(self.story_events(When::NewMoon));
        }
        events
    }

    /// Runs the triggers that wait for `when`. A game without a story does nothing here.
    pub(crate) fn story_events(&mut self, when: When) -> Vec<Event> {
        let Some(story) = self.story.clone() else { return Vec::new() };
        self.run_queue(&story, VecDeque::from([when]))
    }

    /// Runs the triggers for each raised moment in the queue, in order, and hands on the dialogs
    /// they opened. A variable's change queues its `var_changed` moment.
    fn run_queue(&mut self, story: &Story, queue: VecDeque<When>) -> Vec<Event> {
        self.run_queue_counted(story, queue).0
    }

    /// [`Game::run_queue`], also telling whether any trigger fired (its conditions and chance held).
    fn run_queue_counted(&mut self, story: &Story, mut queue: VecDeque<When>) -> (Vec<Event>, bool) {
        let mut runs = 0;
        let mut fired_any = false;
        while let Some(when) = queue.pop_front() {
            runs += 1;
            if runs > MAX_RUNS {
                crate::diag!("package triggers: loop guard reached, {} moments left for the next", queue.len() + 1);
                break;
            }
            for t in &story.triggers {
                if !matches(&t.when, &when) || (t.once && self.triggers.fired.contains(&t.id)) {
                    continue;
                }
                if !t.cond.iter().all(|c| self.holds(c)) {
                    continue;
                }
                if t.chance < 100 && self.draw(100) >= i64::from(t.chance) {
                    continue;
                }
                if t.once {
                    self.triggers.fired.insert(t.id.clone());
                }
                fired_any = true;
                self.note(Trace::Fired { trigger: t.id.clone(), moment: moment_name(story, &when) });
                for a in &t.then {
                    self.act(a, story, &mut queue);
                }
            }
        }
        (std::mem::take(&mut self.triggers.dialogs).into_iter().map(Event::Package).collect(), fired_any)
    }

    /// The package's meeting triggers for army `id` (`hero_meets_army`), run at a meeting (see
    /// `Game::meet_as`). Returns their events, and whether any trigger fired: then the meeting
    /// stops the battle. A trigger's `start_battle` joins the events as the battle they start.
    pub(crate) fn story_meet(&mut self, id: ArmyId) -> (Vec<Event>, bool) {
        let Some(story) = self.story.clone() else { return (Vec::new(), false) };
        let (mut events, fired) = self.run_queue_counted(&story, VecDeque::from([When::HeroMeetsArmy(id)]));
        // A battle a trigger started (`start_battle`) is a battle the meeting's events started, so
        // it comes back as an `Encounter` (the event's own battle, not a cancel of the meeting's).
        for e in std::mem::take(&mut self.effect_events) {
            events.push(e);
        }
        (events, fired)
    }

    /// The lowest round a not yet fired `battle_round` trigger of the current foe army waits for, past the
    /// rounds already raised in this battle (Razdor package feature). The battle view stops there. None
    /// without a story, outside an army battle, and when no such trigger is left.
    pub fn story_stop_round(&self) -> Option<u32> {
        let story = self.story.as_ref()?;
        self.battle_undo.as_ref()?;
        let Some(Foe::Army(i)) = self.foe else { return None };
        let id = self.world.armies.get(i)?.id;
        story
            .triggers
            .iter()
            .filter(|t| !(t.once && self.triggers.fired.contains(&t.id)))
            .filter_map(|t| match t.when {
                When::BattleRound { army, round } if army == id && round > self.story_round_raised => Some(round),
                _ => None,
            })
            .min()
    }

    /// Raises the `battle_round` moment of the current foe army at `round` (Razdor package feature): its
    /// triggers run, and the events they open come back. The bool tells whether the battle was called off
    /// by one of them (`call_off_battle`). Nothing without a story, outside an army battle.
    pub fn story_battle_round(&mut self, round: u32) -> (Vec<Event>, bool) {
        let Some(story) = self.story.clone() else { return (Vec::new(), false) };
        if self.battle_undo.is_none() {
            return (Vec::new(), false);
        }
        let Some(Foe::Army(i)) = self.foe else { return (Vec::new(), false) };
        let Some(id) = self.world.armies.get(i).map(|a| a.id) else { return (Vec::new(), false) };
        self.story_round_raised = self.story_round_raised.max(round);
        let (events, _) = self.run_queue_counted(&story, VecDeque::from([When::BattleRound { army: id, round }]));
        (events, self.battle_undo.is_none())
    }

    /// What a battle's end is compared with: the armies beaten and the buildings taken so far.
    /// None without a story, so a game without one reads nothing.
    pub(crate) fn story_battle_snapshot(&self) -> Option<(BTreeSet<ArmyId>, BTreeSet<u16>)> {
        self.story.as_ref()?;
        Some((self.beaten_armies.clone(), self.world.locations.iter().filter(|l| l.owned()).map(|l| l.id).collect()))
    }

    /// The moments of a battle's end: an army the player beat (`army_defeated`), a building its
    /// garrison's defeat gave him (`building_captured`).
    pub(crate) fn story_battle_end(&mut self, before: (BTreeSet<ArmyId>, BTreeSet<u16>)) -> Vec<Event> {
        let (beaten, owned) = before;
        let armies: Vec<ArmyId> = self.beaten_armies.difference(&beaten).copied().collect();
        let buildings: Vec<u16> = self.world.locations.iter().filter(|l| l.owned()).map(|l| l.id).filter(|id| !owned.contains(id)).collect();
        let mut events = Vec::new();
        for a in armies {
            events.extend(self.story_events(When::ArmyDefeated(a)));
        }
        for b in buildings {
            events.extend(self.story_events(When::BuildingCaptured(b)));
        }
        events
    }

    /// The package generator: a 32-bit linear congruential step, `n` values in `0..n` by the high
    /// bits. Its state is saved; `rules::rng` (the original's generator) is never touched.
    pub(super) fn draw(&mut self, n: i64) -> i64 {
        self.triggers.rng = self.triggers.rng.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        if n <= 1 {
            return 0;
        }
        ((u64::from(self.triggers.rng) * n as u64) >> 32) as i64
    }

    pub(super) fn now(&self) -> u64 {
        self.clock.total_minutes() as u64
    }

    fn var_value(&self, name: &str) -> Option<VarValue> {
        self.triggers.vars.get(name).cloned().or_else(|| self.story().and_then(|s| s.vars.get(name)).map(|v| v.1.clone()))
    }

    pub(super) fn var_int(&self, name: &str) -> i64 {
        match self.var_value(name) {
            Some(VarValue::Int(n)) => n,
            _ => 0,
        }
    }

    pub(super) fn set_var(&mut self, name: &str, value: VarValue, queue: &mut VecDeque<When>) {
        if self.var_value(name).as_ref() != Some(&value) {
            self.note(Trace::Var { name: name.to_string(), value: value.clone() });
            self.triggers.vars.insert(name.to_string(), value);
            queue.push_back(When::VarChanged(name.to_string()));
        }
    }

    /// Records a step of the run for the trace, when one is asked for (see [`TriggerState::trace`]).
    pub(crate) fn note(&mut self, what: Trace) {
        let at = self.now();
        if let Some(log) = self.triggers.trace.as_mut() {
            log.push((at, what));
        }
    }

    pub(crate) fn holds(&mut self, c: &Cond) -> bool {
        match c {
            Cond::Var { name, cmp, value } => match (self.var_value(name), value) {
                (Some(VarValue::Int(a)), VarValue::Int(b)) => compare(a, *cmp, *b),
                (Some(VarValue::Bool(a)), VarValue::Bool(b)) => match cmp {
                    Cmp::Eq => a == *b,
                    Cmp::Ne => a != *b,
                    _ => false,
                },
                _ => false,
            },
            Cond::Random(p) => self.draw(100) < i64::from(*p),
            Cond::HeroAt(p) => {
                let (x, y) = self.tile();
                place_has(p, x, y)
            }
            // On the map only: a waiting army keeps its last cell in its record.
            Cond::ArmyAt(id, p) => self.world.armies.iter().find(|a| a.id == *id).is_some_and(|a| {
                let (x, y) = a.tile(&self.world.map);
                place_has(p, x, y)
            }),
            Cond::HasNamed { named, unit, who, present } => self.named_unit_in(*who, *named, *unit) == *present,
            Cond::HasItem(item, who) => self.holds_item(*item, *who),
            Cond::Gold(n, cmp) => compare(i64::from(self.gold), *cmp, *n),
            Cond::ArmyAlive(id, alive) => (self.army_active(*id) || self.army_inactive(*id)) == *alive,
            Cond::BuildingOwner(b, faction) => self.building_state(*b).is_some_and(|(_, f)| f == *faction),
            Cond::HasSpell { spell, who, all } => {
                let now = self.now();
                let slots = self.slots_of(*who);
                if *all {
                    !slots.is_empty() && slots.iter().all(|s| has_spell(s, *spell, now))
                } else {
                    slots.iter().any(|s| has_spell(s, *spell, now))
                }
            }
        }
    }

    /// A named character of `named` (of unit type `unit`) among the troops `who` names.
    fn named_unit_in(&self, who: Who, named: u8, unit: UnitId) -> bool {
        // A named character who died in battle is not in the army any more (his record stays).
        let troop = |t: &Troop| t.named == named && t.unit == unit && t.alive();
        match who {
            Who::Player | Who::Pack | Who::Named(_) => self.squad.iter().any(|u| u.named == named && u.def == unit && u.alive()),
            Who::Army(id) => self.army_ref(id).is_some_and(|a| a.troops.iter().any(troop)),
            Who::Garrison(b) => self.location_ref(b).is_some_and(|l| l.garrison.iter().any(troop)),
        }
    }

    fn holds_item(&self, item: ItemId, who: Who) -> bool {
        match who {
            Who::Player | Who::Pack => self.pack.contains(item) || self.squad.iter().any(|u| u.items.contains(&Some(item))),
            Who::Army(id) => self.army_ref(id).is_some_and(|a| a.items.contains(&item)),
            Who::Named(k) => self.squad.iter().any(|u| u.named == k && u.items.contains(&Some(item))),
            Who::Garrison(b) => self.location_ref(b).is_some_and(|l| l.garrison.iter().any(|t| t.worn.contains(&Some(item))) || l.treasure.contains(&item)),
        }
    }

    pub(super) fn open_dialog(&mut self, id: &str, story: &Story) {
        let Some(d) = story.dialogs.iter().find(|d| d.id == id) else { return };
        let choices: Vec<String> = d.choices.iter().filter(|c| c.cond.iter().all(|x| self.holds(x))).map(|c| c.id.clone()).collect();
        self.note(Trace::Dialog { id: d.id.clone(), choices: choices.clone() });
        // The diary keeps every dialog shown, so a closed one can be reread («Сообщения»).
        let minutes = self.clock.total_minutes() as u64;
        self.journal.story_message(&d.id, minutes, &d.title, &d.text);
        self.triggers.dialogs.push(PendingDialog { id: d.id.clone(), choices });
    }

    pub(super) fn army_ref(&self, id: ArmyId) -> Option<&Army> {
        self.world.armies.iter().chain(self.world.inactive.iter()).find(|a| a.id == id)
    }

    pub(crate) fn army_mut_any(&mut self, id: ArmyId) -> Option<&mut Army> {
        self.world.armies.iter_mut().chain(self.world.inactive.iter_mut()).find(|a| a.id == id)
    }

    /// The spell slots of the units `who` names (copies, for the conditions).
    fn slots_of(&self, who: Who) -> Vec<[Option<SpellSlot>; SPELL_SLOTS]> {
        match who {
            Who::Player | Who::Pack => self.squad.iter().map(|u| u.spells).collect(),
            Who::Named(k) => self.squad.iter().filter(|u| u.named == k).map(|u| u.spells).collect(),
            Who::Army(id) => self.army_ref(id).map_or_else(Vec::new, |a| a.troops.iter().map(|t| t.spells).collect()),
            Who::Garrison(b) => self.location_ref(b).map_or_else(Vec::new, |l| l.garrison.iter().map(|t| t.spells).collect()),
        }
    }

    pub(super) fn location_ref(&self, b: u16) -> Option<&crate::rules::world::Location> {
        self.world.locations.iter().find(|l| l.id == b)
    }

    pub(super) fn slots_mut(&mut self, who: Who) -> Vec<&mut [Option<SpellSlot>; SPELL_SLOTS]> {
        match who {
            Who::Player | Who::Pack => self.squad.iter_mut().map(|u| &mut u.spells).collect(),
            Who::Named(k) => self.squad.iter_mut().filter(|u| u.named == k).map(|u| &mut u.spells).collect(),
            Who::Army(id) => {
                let w = &mut self.world;
                match w.armies.iter_mut().chain(w.inactive.iter_mut()).find(|a| a.id == id) {
                    Some(a) => a.troops.iter_mut().map(|t: &mut Troop| &mut t.spells).collect(),
                    None => Vec::new(),
                }
            }
            Who::Garrison(b) => match self.world.locations.iter_mut().find(|l| l.id == b) {
                Some(l) => l.garrison.iter_mut().map(|t: &mut Troop| &mut t.spells).collect(),
                None => Vec::new(),
            },
        }
    }

    pub(super) fn recount_if_hero(&mut self, who: Who) {
        if matches!(who, Who::Player | Who::Pack | Who::Named(_)) {
            self.mark_dirty(ai::HERO);
            self.recount_hero();
        }
    }

    /// The `building_lost` moments of the buildings the AI took from the player this tick, once
    /// the tick is over (their triggers may move armies, so they do not run inside the AI's loop).
    pub(crate) fn flush_lost_buildings(&mut self) {
        let lost = std::mem::take(&mut self.triggers.lost);
        for b in lost {
            let events = self.story_events(When::BuildingLost(b));
            self.ai_events.extend(events);
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::aliases;
    
    use crate::pack::refs::DtKind;
    
    use crate::rules::content::{Content, HeroClass};
    
    
    

    fn content() -> Arc<Content> {
        Arc::new(Content::builtin())
    }

    fn game() -> Game {
        Game::new(content(), HeroClass::Knight)
    }

    /// A story made of runtime parts (the compile step is tested on TOML below).
    fn story(vars: &[(&str, VarValue)], triggers: Vec<Trigger>, dialogs: Vec<DialogDef>) -> Story {
        Story {
            vars: vars.iter().map(|(n, v)| (n.to_string(), (kind_of(v), v.clone()))).collect(),
            triggers,
            dialogs,
            texts: BTreeMap::new(),
            named: Vec::new(),
            seed: 7,
            ..Story::default()
        }
    }

    fn kind_of(v: &VarValue) -> VarKind {
        match v {
            VarValue::Int(_) => VarKind::Int,
            VarValue::Bool(_) => VarKind::Bool,
        }
    }

    fn trig(id: &str, when: When, cond: Vec<Cond>, then: Vec<Act>) -> Trigger {
        Trigger { id: id.into(), when, cond, then, once: true, chance: 100 }
    }

    fn dialog(id: &str, choices: Vec<Choice>) -> DialogDef {
        DialogDef { id: id.into(), title: "t".into(), text: "x".into(), speaker: None, picture: None, scene: false, choices }
    }

    fn choice(id: &str, cond: Vec<Cond>, then: Vec<Act>) -> Choice {
        Choice { id: id.into(), text: id.into(), cond, then }
    }

    /// A unit type of the base game, by alias.
    fn unit(alias: &str) -> UnitId {
        UnitId(aliases::resolve(DtKind::Unit, alias).expect("alias") )
    }

    fn pending_ids(events: &[Event]) -> Vec<PendingDialog> {
        events.iter().filter_map(|e| if let Event::Package(d) = e { Some(d.clone()) } else { None }).collect()
    }

    #[test]
    fn conditions_on_variables_random_and_gold() {
        let mut g = game();
        g.attach_story(story(&[("dread", VarValue::Int(3)), ("held", VarValue::Bool(true))], vec![], vec![dialog("d", vec![])]));
        let c = |name: &str, cmp: Cmp, v: VarValue| Cond::Var { name: name.into(), cmp, value: v };
        assert!(g.holds(&c("dread", Cmp::Ge, VarValue::Int(3))));
        assert!(!g.holds(&c("dread", Cmp::Gt, VarValue::Int(3))));
        assert!(g.holds(&c("held", Cmp::Eq, VarValue::Bool(true))));
        assert!(!g.holds(&c("held", Cmp::Ne, VarValue::Bool(true))));
        assert!(!g.holds(&c("dread", Cmp::Eq, VarValue::Bool(true))), "a number is not a flag");
        assert!(g.holds(&Cond::Random(100)));
        assert!(!g.holds(&Cond::Random(0)));
        g.gold = 40;
        assert!(g.holds(&Cond::Gold(40, Cmp::Ge)));
        assert!(!g.holds(&Cond::Gold(41, Cmp::Ge)));
    }

    #[test]
    fn the_package_generator_is_its_own_and_saved() {
        let mut g = game();
        g.attach_story(story(&[], vec![], vec![dialog("d", vec![])]));
        let before = g.rng.state();
        let seeds = g.triggers.rng;
        let rolls: Vec<i64> = (0..5).map(|_| g.draw(100)).collect();
        assert_eq!(g.rng.state(), before, "the original's generator is not drawn");
        assert_ne!(g.triggers.rng, seeds, "the package generator advanced");
        assert!(rolls.iter().all(|r| (0..100).contains(r)));
        let mut h = game();
        h.attach_story(story(&[], vec![], vec![dialog("d", vec![])]));
        let again: Vec<i64> = (0..5).map(|_| h.draw(100)).collect();
        assert_eq!(rolls, again, "the same seed, the same rolls");
    }

    #[test]
    fn variable_actions_and_the_change_moment() {
        let mut g = game();
        let watch = trig("watch", When::VarChanged("dread".into()), vec![], vec![Act::Add { name: "alarm".into(), value: 1, min: None, max: None }]);
        g.attach_story(story(
            &[("dread", VarValue::Int(0)), ("alarm", VarValue::Int(0))],
            vec![watch],
            vec![dialog("d", vec![])],
        ));
        let mut q = VecDeque::new();
        let s = g.story.clone().unwrap();
        g.act(&Act::Add { name: "dread".into(), value: 2, min: None, max: None }, &s, &mut q);
        assert_eq!(g.story_var("dread"), Some(VarValue::Int(2)));
        g.act(&Act::Set("dread".into(), VarValue::Int(2)), &s, &mut q);
        assert_eq!(q.len(), 1, "setting the same value is no change");
        let events = g.run_queue(&s, q);
        assert!(events.is_empty());
        assert_eq!(g.story_var("alarm"), Some(VarValue::Int(1)), "the change ran its trigger");
        g.act(&Act::RandomVar("dread".into(), 5, 5), &s, &mut VecDeque::new());
        assert_eq!(g.story_var("dread"), Some(VarValue::Int(5)), "a range of one value");
    }

    #[test]
    fn runaway_triggers_stop_at_the_loop_guard() {
        // Each change raises the next change: the chain never ends, and the guard stops it.
        let mut g = game();
        let mut bump = trig("bump", When::VarChanged("n".into()), vec![], vec![Act::Add { name: "n".into(), value: 1, min: None, max: None }]);
        bump.once = false;
        g.attach_story(story(&[("n", VarValue::Int(0))], vec![bump], vec![dialog("d", vec![])]));
        g.story_events(When::VarChanged("n".into()));
        match g.story_var("n") {
            Some(VarValue::Int(n)) => assert!(n > 1 && n <= MAX_RUNS as i64 + 1, "stopped by the guard at {n}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn day_week_and_moon_moments() {
        let mut g = game();
        let day = trig("day", When::DayStart, vec![], vec![Act::Add { name: "days".into(), value: 1, min: None, max: None }]);
        let week = trig("week", When::WeekStart, vec![], vec![Act::Add { name: "weeks".into(), value: 1, min: None, max: None }]);
        let moon = trig("moon", When::NewMoon, vec![], vec![Act::Add { name: "moons".into(), value: 1, min: None, max: None }]);
        let repeat = |mut t: Trigger| {
            t.once = false;
            t
        };
        g.attach_story(story(
            &[("days", VarValue::Int(0)), ("weeks", VarValue::Int(0)), ("moons", VarValue::Int(0))],
            vec![repeat(day), repeat(week), repeat(moon)],
            vec![dialog("d", vec![])],
        ));
        for d in 0..30 {
            g.story_midnight(d);
        }
        assert_eq!(g.story_var("days"), Some(VarValue::Int(30)));
        assert_eq!(g.story_var("weeks"), Some(VarValue::Int(5)), "days 0, 7, 14, 21, 28");
        assert_eq!(g.story_var("moons"), Some(VarValue::Int(2)), "days 0 and 28");
    }

    #[test]
    fn a_hero_step_onto_a_cell_or_into_an_area_raises_its_moment() {
        let mut g = game();
        let (x, y) = g.tile();
        let on_cell = trig("cell", When::HeroEnters(Place::Cell(x, y)), vec![], vec![Act::Add { name: "hits".into(), value: 1, min: None, max: None }]);
        let mut on_area = trig("area", When::HeroEnters(Place::Area(x - 1, y - 1, 3, 3)), vec![], vec![Act::Add { name: "area".into(), value: 1, min: None, max: None }]);
        on_area.once = false;
        g.attach_story(story(&[("hits", VarValue::Int(0)), ("area", VarValue::Int(0))], vec![on_cell, on_area], vec![dialog("d", vec![])]));
        g.story_events(When::HeroEnters(Place::Cell(x, y)));
        g.story_events(When::HeroEnters(Place::Cell(x + 1, y)));
        g.story_events(When::HeroEnters(Place::Cell(x + 9, y)));
        assert_eq!(g.story_var("hits"), Some(VarValue::Int(1)), "once, on that cell");
        assert_eq!(g.story_var("area"), Some(VarValue::Int(2)), "twice in the area, not outside it");
    }

    #[test]
    fn a_dialog_opens_with_the_choices_its_conditions_allow() {
        let mut g = game();
        let shown = dialog(
            "gate",
            vec![
                choice("pay", vec![], vec![Act::GiveGold(10)]),
                choice("secret", vec![Cond::Var { name: "dread".into(), cmp: Cmp::Ge, value: VarValue::Int(5) }], vec![]),
            ],
        );
        let open = trig("open", When::GameStart, vec![], vec![Act::Dialog("gate".into())]);
        g.attach_story(story(&[("dread", VarValue::Int(0))], vec![open], vec![shown]));
        g.start_story();
        let shown = pending_ids(&g.drain_events());
        assert_eq!(shown, vec![PendingDialog { id: "gate".into(), choices: vec!["pay".into()] }], "the hidden choice is left out");
    }

    #[test]
    fn a_dialog_without_choices_answers_with_next() {
        let mut g = game();
        let open = trig("open", When::GameStart, vec![], vec![Act::Dialog("note".into())]);
        g.attach_story(story(&[], vec![open], vec![dialog("note", vec![])]));
        g.start_story();
        let shown = pending_ids(&g.drain_events());
        assert_eq!(shown, vec![PendingDialog { id: "note".into(), choices: vec![] }]);
        let gold = g.gold;
        assert!(g.answer_story_dialog("note", None).is_empty());
        assert_eq!(g.gold, gold);
    }

    #[test]
    fn a_story_with_only_a_look_attaches_and_gives_it() {
        let mut g = game();
        let mut s = Story::default();
        s.look = Some(crate::rules::triggers::MapLook { hour: Some(18.0), ..Default::default() });
        g.attach_story(s);
        assert!(g.story().is_some(), "a look alone is a story");
        assert_eq!(g.story_look(), Some(LookNow { hour: Some(18.0), snow: None }));
    }

    #[test]
    fn story_look_is_none_without_a_look() {
        let mut g = game();
        g.attach_story(story(&[("lit", VarValue::Bool(false))], vec![], vec![]));
        assert_eq!(g.story_look(), None);
    }

    #[test]
    fn story_look_last_matching_entry_wins_per_field() {
        use crate::rules::triggers::{LookAt, MapLook};
        let flag = |v: bool| vec![("lit".to_string(), v)];
        let at = |flags, hour, snow| LookAt { flags, hour, snow };
        let mut g = game();
        let mut s = story(&[("lit", VarValue::Bool(false))], vec![], vec![]);
        s.look = Some(MapLook {
            hour: Some(12.0),
            snow: Some(0.2),
            at: vec![
                at(flag(true), Some(20.0), None),  // not holding
                at(vec![], Some(6.0), None),       // holds: hour 6
                at(flag(false), None, Some(0.9)),  // holds: snow 0.9
                at(flag(false), Some(7.0), None),  // holds, and last for the hour: 7
            ],
        });
        g.attach_story(s);
        assert_eq!(g.story_look(), Some(LookNow { hour: Some(7.0), snow: Some(0.9) }));
        g.triggers.vars.insert("lit".into(), VarValue::Bool(true));
        assert_eq!(g.story_look(), Some(LookNow { hour: Some(6.0), snow: Some(0.2) }), "the base holds where no entry does");
    }

    #[test]
    fn a_look_with_only_snow_leaves_the_hour_to_the_player() {
        use crate::rules::triggers::MapLook;
        let mut g = game();
        let mut s = story(&[], vec![], vec![]);
        s.look = Some(MapLook { snow: Some(0.5), ..Default::default() });
        g.attach_story(s);
        assert_eq!(g.story_look(), Some(LookNow { hour: None, snow: Some(0.5) }));
    }

    #[test]
    fn a_picture_hidden_by_its_flag_gives_no_light() {
        let mut g = game();
        let pic = |path: &str, flags: Vec<(String, bool)>, light: f32| MapPicture { cell: (3, 3), path: path.into(), flags, light };
        let mut s = story(&[("lit", VarValue::Bool(false))], vec![], vec![]);
        s.pictures = vec![pic("lamp", vec![("lit".into(), true)], 3.0), pic("sign", vec![], 0.0)];
        g.attach_story(s);
        let lights = |g: &Game| g.story_pictures().map(|p| p.light).collect::<Vec<_>>();
        assert_eq!(lights(&g), [0.0], "the lamp is hidden, so its light is not given");
        g.triggers.vars.insert("lit".into(), VarValue::Bool(true));
        assert_eq!(lights(&g), [3.0, 0.0], "in the package order");
    }
}
