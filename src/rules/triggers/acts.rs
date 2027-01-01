//! The trigger actions of a package: each action's effect on the game (from v2).
use super::*;
use crate::rules::ai;
use crate::rules::formation::{Row, Slot};
use crate::rules::events::{EventWorld, Holder as DtHolder};
use crate::rules::game::{arranged, arrange_troops, Game};
use crate::rules::items;
use crate::rules::units::SPELL_SLOTS;
use crate::rules::world::{Army, Troop, MAP_ARMY_SPELL_END};
use std::collections::VecDeque;

/// A goal as the story writes it in the trace (`go_to [x, y]`, `follow hero`, …).
fn goal_text(story: &Story, goal: &ai::goals::Goal) -> String {
    use ai::goals::{Goal, GoalTarget};
    let army = |id: &ArmyId| story.army_names.get(id).cloned().unwrap_or_else(|| format!("#{id}"));
    let target = |t: &GoalTarget| match t {
        GoalTarget::Hero => "hero".to_string(),
        GoalTarget::Army(id) => army(id),
    };
    match goal {
        Goal::GoTo((x, y)) => format!("go_to [{x}, {y}]"),
        Goal::GoToBuilding(b) => format!("go_to_building {}", story.building_names.get(b).cloned().unwrap_or_else(|| format!("#{b}"))),
        Goal::Follow(t) => format!("follow {}", target(t)),
        Goal::Attack(t) => format!("attack {}", target(t)),
        Goal::Patrol(cells) => format!("patrol through {} cells", cells.len()),
    }
}
impl Game {
    pub(super) fn act(&mut self, a: &Act, story: &Story, queue: &mut VecDeque<When>) {
        match a {
            Act::Set(name, v) => self.set_var(name, v.clone(), queue),
            Act::Add { name, value, min, max } => {
                let mut v = self.var_int(name).saturating_add(*value);
                if let Some(lo) = min {
                    v = v.max(*lo);
                }
                if let Some(hi) = max {
                    v = v.min(*hi);
                }
                self.set_var(name, VarValue::Int(v), queue);
            }
            Act::RandomVar(name, lo, hi) => {
                let v = VarValue::Int(lo + self.draw(hi - lo + 1));
                self.set_var(name, v, queue);
            }
            Act::Dialog(id) => self.open_dialog(id, story),
            Act::GiveGold(n) => self.add_gold(*n),
            Act::GiveItem(item, who) => self.give_package_item(*item, *who),
            Act::GiveUnit(unit, named) => self.add_unit(unit.0 as u16, *named, None),
            Act::GiveXp(n, who) => self.give_package_xp(*n, *who),
            Act::Spawn { army, at, faction, model, troops } => self.spawn_package_army(*army, *at, *faction, *model, troops),
            Act::RemoveArmy(id) => self.deactivate_army(*id),
            Act::StartBattle(id) => self.start_story_battle(*id),
            Act::TeleportHero(t) => self.teleport_player(t.0, t.1),
            Act::TeleportArmy(id, dest) => self.teleport_package_army(*id, *dest),
            Act::SetFaction(of, faction) => {
                let was = match of {
                    Entity::Building(b) => self.location_ref(*b).is_some_and(|l| l.owned()),
                    Entity::Army(_) => false,
                };
                self.set_faction(entity_holder(*of), *faction);
                if let Entity::Building(b) = of {
                    if was && !self.location_ref(*b).is_some_and(|l| l.owned()) {
                        queue.push_back(When::BuildingLost(*b));
                    }
                }
            }
            Act::SetRelation(of, towards, value) => self.set_relation(entity_holder(*of), *towards, *value),
            Act::AddUnits(of, troops) => self.add_package_troops(*of, troops),
            Act::RemoveUnit { named, who } => self.remove_named(*named, *who),
            Act::Cast { spell, who, until } => self.cast_package_spell(*spell, *who, *until),
            Act::RemoveSpells(who) => {
                for slots in self.slots_mut(*who) {
                    *slots = [None; SPELL_SLOTS];
                }
                self.recount_if_hero(*who);
            }
            Act::ForgetSpell(s) => self.forget_spell(*s as u16),
            Act::ArmyGoal { army, goal } => {
                if self.set_army_goal(*army, goal.clone()) {
                    let name = story.army_names.get(army).cloned().unwrap_or_else(|| army.to_string());
                    let text = goal.as_ref().map_or_else(|| "clear".to_string(), |g| goal_text(story, g));
                    self.note(Trace::Goal { army: name, goal: text });
                }
            }
            Act::ArmySpeed { army, percent } => {
                self.set_army_pace(*army, *percent);
            }
            Act::End(e) => {
                if self.triggers.ended.is_none() {
                    self.note(Trace::End(*e));
                }
                self.triggers.ended.get_or_insert(*e);
                self.triggers.wait = None;
            }
            // The place is shown as an event's (`reveal_area`): the camera flies there once the windows are closed.
            Act::Reveal { at, radius } => self.reveal_area(*at, *radius),
            Act::WaitHours(hours) => {
                // Razdor package feature: a wait is the player's, started by the interface; after the ending none starts.
                if self.triggers.ended.is_none() {
                    self.triggers.wait = Some(*hours);
                }
            }
            Act::Quest { id, title, text } => {
                let minutes = self.clock.total_minutes() as u64;
                self.journal.story_quest(id, minutes, title, text);
            }
            Act::RestoreArmy => self.restore_package_army(),
            Act::ArrangeArmy => self.arrange_package_army(),
            // Razdor's package feature: the map's looped music changes to the package file from here on.
            Act::Music(path) => self.triggers.music = Some(path.clone()),
            Act::CallOffBattle => self.call_off_story_battle(),
            Act::CompleteQuest(id) => {
                let minutes = self.clock.total_minutes() as u64;
                self.journal.story_quest_done(id, minutes);
            }
        }
    }

    fn cast_package_spell(&mut self, spell: u32, who: Who, until: Until) {
        let now = self.now();
        let end = match until {
            Until::Permanent => MAP_ARMY_SPELL_END,
            Until::Minutes(m) => now.saturating_add(m),
        };
        for slots in self.slots_mut(who) {
            set_spell(slots, spell, end, now);
        }
        self.recount_if_hero(who);
    }

    /// An item to a holder: an army's loot, a named character's free worn slot (else the pack),
    /// or the pack. A named character not in the army gets nothing.
    fn give_package_item(&mut self, item: ItemId, who: Who) {
        match who {
            Who::Army(id) => {
                if let Some(a) = self.army_mut_any(id) {
                    a.items.push(item);
                }
            }
            Who::Named(k) => {
                let Some(i) = self.squad.iter().position(|u| u.named == k) else { return };
                let content = self.content.clone();
                let free = (0..items::slot_count(&content)).find(|&s| self.squad[i].items[s].is_none());
                match free {
                    Some(s) => items::put_on(&content, &mut self.squad[i], s, item),
                    None => {
                        self.pack.add(item);
                    }
                }
            }
            Who::Garrison(b) => {
                let content = self.content.clone();
                if let Some(l) = self.world.locations.iter_mut().find(|l| l.id == b) {
                    ai::give_item_to(&content, &mut l.garrison, &mut l.treasure, item);
                }
            }
            Who::Player | Who::Pack => {
                self.pack.add(item);
            }
        }
    }

    fn give_package_xp(&mut self, xp: i64, who: Who) {
        match who {
            Who::Player | Who::Pack => self.add_experience(xp),
            Who::Army(id) => self.give_unit_xp(DtHolder::Army(id), None, xp),
            Who::Named(k) => {
                if let Some(i) = self.squad.iter().position(|u| u.named == k) {
                    self.give_unit_xp(DtHolder::Player, Some(i as u8), xp);
                }
            }
            Who::Garrison(b) => self.give_unit_xp(DtHolder::Building(b), None, xp),
        }
    }

    /// A package army on the map at `at`: its troops in formation, the faction's attitude. An id
    /// already taken, or a cell off the map, spawns nothing.
    fn spawn_package_army(&mut self, id: ArmyId, at: Tile, faction: u8, model: u8, troops: &[UnitId]) {
        let taken = self.world.armies.iter().chain(self.world.inactive.iter()).any(|a| a.id == id) || self.world.respawns.iter().any(|r| r.army.id == id);
        if taken || troops.is_empty() || !self.world.map.in_bounds(at) {
            return;
        }
        let content = self.content.clone();
        let mut list: Vec<Troop> = troops.iter().map(|u| Troop::new(*u, 1, Slot::new(Row::Front, 0))).collect();
        arrange_troops(&content, &mut list, 0);
        let speed = Army::speed_for(0, troops[0].0);
        self.world.spawn_army(id, at, faction, model, list, speed);
        // An AI army from its first step on: its record is set up as a fresh one (`fresh_mind`).
        let last = self.world.armies.len() - 1;
        self.fresh_mind(last);
        self.triggers.spawned.insert(id);
        let name = self.story().and_then(|s| s.army_names.get(&id)).cloned().unwrap_or_else(|| id.to_string());
        self.note(Trace::Spawn { army: name });
        if let Some(uid) = self.world.armies.last().map(|a| a.uid) {
            self.mark_dirty(uid);
        }
    }

    fn teleport_package_army(&mut self, id: ArmyId, dest: Dest) {
        let tile = match dest {
            Dest::Cell(x, y) => (x, y),
            Dest::Building(b) => match self.world.locations.iter().find(|l| l.id == b) {
                Some(l) => l.tile,
                None => return,
            },
        };
        if !self.world.map.in_bounds(tile) {
            return;
        }
        let centre = self.world.map.center(tile);
        if let Some(a) = self.army_mut_any(id) {
            a.pos = centre;
            a.post = tile;
            a.box_centre = None;
            a.path.clear();
        }
    }

    /// `restore_army`: every unit of the hero's squad is healed to full, and a fallen one stands up
    /// (`Game::resurrect` without its price: the raised unit is marked paid, its last pay unchanged,
    /// as the town's service leaves it).
    fn restore_package_army(&mut self) {
        let c = self.content.clone();
        for u in self.squad.iter_mut() {
            if !u.alive() {
                u.died_at = None;
                u.unpaid = false;
            }
            u.heal_full(&c);
        }
    }

    /// `arrange_army`: the hero's living squad takes the cells the original's auto-arrange gives it
    /// ([`arranged`], as the map load does it). A fallen unit is not moved, unless a living unit now
    /// takes its cell: it goes to a free cell, so no two units of the squad share one.
    fn arrange_package_army(&mut self) {
        let player: Vec<_> = self.squad.iter().enumerate().filter(|(_, u)| u.alive()).collect();
        for (i, s) in arranged(&self.content, &player, 0) {
            self.squad[i].slot = s;
        }
        let mut taken: Vec<Slot> = self.squad.iter().filter(|u| u.alive()).map(|u| u.slot).collect();
        for k in 0..self.squad.len() {
            if self.squad[k].alive() {
                continue;
            }
            if !taken.contains(&self.squad[k].slot) {
                taken.push(self.squad[k].slot);
                continue;
            }
            if let Some(free) = self.content.formation.free_slot(&taken, self.squad[k].slot.row) {
                self.squad[k].slot = free;
                taken.push(free);
            }
        }
    }

    /// `remove_unit`: the named character leaves the holder; his worn items go to the pack.
    fn remove_named(&mut self, named: u16, who: Who) {
        let mut worn: Vec<ItemId> = Vec::new();
        match who {
            Who::Player | Who::Pack | Who::Named(_) => {
                for u in self.squad.iter().filter(|u| u.named == named) {
                    worn.extend(u.items.iter().flatten());
                }
                self.squad.retain(|u| u.named != named);
            }
            Who::Army(id) => {
                if let Some(a) = self.army_mut_any(id) {
                    for t in a.troops.iter().filter(|t| t.named == named) {
                        worn.extend(t.worn.iter().flatten());
                    }
                    a.troops.retain(|t| t.named != named);
                }
            }
            Who::Garrison(b) => {
                if let Some(l) = self.world.locations.iter_mut().find(|l| l.id == b) {
                    for t in l.garrison.iter().filter(|t| t.named == named) {
                        worn.extend(t.worn.iter().flatten());
                    }
                    l.garrison.retain(|t| t.named != named);
                }
            }
        }
        for item in worn {
            self.pack.add(item);
        }
    }

    fn add_package_troops(&mut self, of: Entity, troops: &[UnitId]) {
        let content = self.content.clone();
        let fresh = |troops: &[UnitId]| -> Vec<Troop> { troops.iter().map(|u| Troop::new(*u, 1, Slot::new(Row::Front, 0))).collect() };
        match of {
            Entity::Army(id) => {
                if let Some(a) = self.army_mut_any(id) {
                    a.troops.extend(fresh(troops));
                    arrange_troops(&content, &mut a.troops, 0);
                }
            }
            Entity::Building(b) => {
                if let Some(l) = self.world.locations.iter_mut().find(|l| l.id == b) {
                    l.garrison.extend(fresh(troops));
                    let defence = l.garrison_defence;
                    arrange_troops(&content, &mut l.garrison, defence);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::aliases;
    use crate::pack::refs::DtKind;
    use crate::rules::content::{Content, HeroClass};
    use crate::rules::clock::Clock;
    use crate::rules::journal::Tab;
    use crate::rules::game::Event;
    use std::sync::Arc;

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
    fn three_triggers_tell_a_story_from_start_to_victory() {
        // 1. On game start a dialog with two choices. 2. «take» sets dread to 2 and gives gold.
        // 3. On the week start, with dread at 2, an army appears. 4. Beating it is the victory.
        let mut g = game();
        let rebels = 200;
        let intro = dialog("intro", vec![choice("take", vec![], vec![Act::Set("dread".into(), VarValue::Int(2)), Act::GiveGold(50)]), choice("refuse", vec![], vec![])]);
        let start = trig("start", When::GameStart, vec![], vec![Act::Dialog("intro".into())]);
        let (x, y) = (2, 2);
        let spawn = trig(
            "spawn",
            When::WeekStart,
            vec![Cond::Var { name: "dread".into(), cmp: Cmp::Ge, value: VarValue::Int(2) }],
            vec![Act::Spawn { army: rebels, at: (x, y), faction: 4, model: 5, troops: vec![unit("knight")] }],
        );
        let win = trig("win", When::ArmyDefeated(rebels), vec![], vec![Act::End(Ending::Victory)]);
        g.attach_story(story(&[("dread", VarValue::Int(0))], vec![start, spawn, win], vec![intro]));
        let gold = g.gold;

        g.start_story();
        let shown = pending_ids(&g.drain_events());
        assert_eq!(shown, vec![PendingDialog { id: "intro".into(), choices: vec!["take".into(), "refuse".into()] }]);

        let after = g.answer_story_dialog("intro", Some("take"));
        assert!(after.is_empty());
        assert_eq!(g.story_var("dread"), Some(VarValue::Int(2)));
        assert_eq!(g.gold, gold + 50);

        let armies = g.world.armies.len();
        g.story_events(When::WeekStart);
        assert_eq!(g.world.armies.len(), armies + 1, "the army appears on the week start");
        assert!(g.world.armies.iter().any(|a| a.id == rebels && a.faction == 4));
        assert!(g.triggers.spawned.contains(&rebels));
        assert_eq!(g.triggers.ended, None);

        g.story_events(When::ArmyDefeated(rebels));
        assert_eq!(g.story_end(), Some(Ending::Victory));
        assert_eq!(g.triggers.ended, Some(Ending::Victory));
    }

    #[test]
    fn a_choice_runs_its_triggers_and_the_others_do_not() {
        let mut g = game();
        let d = dialog("d", vec![choice("a", vec![], vec![]), choice("b", vec![], vec![])]);
        let on_a = trig("on_a", When::DialogChoice { dialog: "d".into(), choice: "a".into() }, vec![], vec![Act::Add { name: "a".into(), value: 1, min: None, max: None }]);
        let on_b = trig("on_b", When::DialogChoice { dialog: "d".into(), choice: "b".into() }, vec![], vec![Act::Add { name: "b".into(), value: 1, min: None, max: None }]);
        g.attach_story(story(&[("a", VarValue::Int(0)), ("b", VarValue::Int(0))], vec![on_a, on_b], vec![d]));
        g.answer_story_dialog("d", Some("b"));
        assert_eq!(g.story_var("a"), Some(VarValue::Int(0)));
        assert_eq!(g.story_var("b"), Some(VarValue::Int(1)));
        assert!(g.answer_story_dialog("d", Some("nope")).is_empty(), "an unknown choice does nothing");
    }

    #[test]
    fn items_units_and_xp_go_to_their_holders() {
        let mut g = game();
        let relic = ItemId(aliases::resolve(DtKind::Item, "viking_sword").expect("alias"));
        g.attach_story(story(&[], vec![], vec![dialog("d", vec![])]));
        let s = g.story.clone().unwrap();
        let mut q = VecDeque::new();
        let before = g.pack.iter().count();
        g.act(&Act::GiveItem(relic, Who::Pack), &s, &mut q);
        assert_eq!(g.pack.iter().count(), before + 1);
        assert!(g.holds(&Cond::HasItem(relic, Who::Player)));
        let squad = g.squad.len();
        g.act(&Act::GiveUnit(unit("knight"), 0), &s, &mut q);
        assert_eq!(g.squad.len(), squad + 1, "a unit joins the hero's army");
        let xp = g.hero().xp;
        g.act(&Act::GiveXp(100, Who::Player), &s, &mut q);
        assert!(g.hero().xp > xp || g.hero().level > 1, "the hero gains experience");
    }

    #[test]
    fn restore_army_heals_the_squad_and_raises_its_dead() {
        let mut g = game();
        g.attach_story(story(&[], vec![], vec![dialog("d", vec![])]));
        let s = g.story.clone().unwrap();
        let mut q = VecDeque::new();
        let c = g.content.clone();
        g.act(&Act::GiveUnit(unit("knight"), 0), &s, &mut q);
        assert!(g.squad.len() >= 2, "the test squad has a second unit");
        g.squad[0].hp = 1;
        g.squad[1].hp = 0;
        g.squad[1].died_at = Some(7);
        g.squad[1].unpaid = true;
        g.act(&Act::RestoreArmy, &s, &mut q);
        assert!(g.squad.iter().all(|u| u.alive() && u.hp == u.max_hp(&c)), "every unit is whole again");
        assert_eq!(g.squad[1].died_at, None);
        assert!(!g.squad[1].unpaid, "a raised unit owes no wage");
        assert_eq!(g.squad[1].hp, g.squad[1].max_hp(&c), "the raised unit comes back at full HP");
    }

    #[test]
    fn arrange_army_puts_the_warrior_in_front_and_the_shooter_behind() {
        let mut g = game();
        g.attach_story(story(&[], vec![], vec![dialog("d", vec![])]));
        let s = g.story.clone().unwrap();
        let mut q = VecDeque::new();
        g.act(&Act::GiveUnit(g.content.unit_by_key("swordsman").unwrap(), 0), &s, &mut q);
        g.act(&Act::GiveUnit(g.content.unit_by_key("archer").unwrap(), 0), &s, &mut q);
        let n = g.squad.len();
        let (warrior, shooter) = (n - 2, n - 1);
        g.act(&Act::ArrangeArmy, &s, &mut q);
        assert_eq!(g.squad[warrior].slot.row, Row::Front, "the warrior stands in front");
        assert_eq!(g.squad[shooter].slot.row, Row::Back, "the shooter stands behind");
        assert!(g.squad.iter().all(|u| u.slot.row != Row::Reserve), "no unit is in reserve");
        let cells: Vec<Slot> = g.squad.iter().map(|u| u.slot).collect();
        assert!((0..n).all(|a| (a + 1..n).all(|b| cells[a] != cells[b])), "every unit has its own cell");
    }

    #[test]
    fn music_changes_the_map_music_from_that_moment() {
        let mut g = game();
        g.attach_story(story(&[], vec![], vec![dialog("d", vec![])]));
        let s = g.story.clone().unwrap();
        assert_eq!(g.triggers.music, None, "the map's own music until a `music` action runs");
        run_at(&mut g, 100.0, &s, &[Act::Music("music/feast.ogg".into())]);
        assert_eq!(g.triggers.music.as_deref(), Some("music/feast.ogg"));
    }

    #[test]
    fn spells_on_units_and_armies() {
        let mut g = game();
        let spell = aliases::resolve(DtKind::Spell, "fireball").unwrap_or(1);
        g.attach_story(story(&[], vec![], vec![dialog("d", vec![])]));
        let s = g.story.clone().unwrap();
        let mut q = VecDeque::new();
        let c = Cond::HasSpell { spell, who: Who::Player, all: true };
        assert!(!g.holds(&c));
        g.act(&Act::Cast { spell, who: Who::Player, until: Until::Minutes(120) }, &s, &mut q);
        assert!(g.holds(&Cond::HasSpell { spell, who: Who::Player, all: true }), "every unit of the hero's army holds it");
        g.act(&Act::RemoveSpells(Who::Player), &s, &mut q);
        assert!(!g.holds(&Cond::HasSpell { spell, who: Who::Player, all: false }));
        g.act(&Act::Cast { spell, who: Who::Player, until: Until::Permanent }, &s, &mut q);
        assert!(g.holds(&Cond::HasSpell { spell, who: Who::Player, all: false }));
        g.act(&Act::ForgetSpell(spell), &s, &mut q);
        assert!(!g.spells.contains(&(spell as u16)));
    }

    #[test]
    fn a_package_army_spawns_once_moves_and_leaves() {
        let mut g = game();
        g.attach_story(story(&[], vec![], vec![dialog("d", vec![])]));
        let s = g.story.clone().unwrap();
        let mut q = VecDeque::new();
        let troops = vec![unit("knight")];
        g.act(&Act::Spawn { army: 201, at: (3, 3), faction: 4, model: 5, troops: troops.clone() }, &s, &mut q);
        let n = g.world.armies.len();
        g.act(&Act::Spawn { army: 201, at: (3, 3), faction: 4, model: 5, troops: troops.clone() }, &s, &mut q);
        assert_eq!(g.world.armies.len(), n, "an id in use spawns nothing");
        assert!(g.holds(&Cond::ArmyAt(201, Place::Cell(3, 3))));
        assert!(g.holds(&Cond::ArmyAlive(201, true)));
        g.act(&Act::TeleportArmy(201, Dest::Cell(4, 4)), &s, &mut q);
        assert!(g.holds(&Cond::ArmyAt(201, Place::Area(4, 4, 1, 1))), "teleported");
        g.act(&Act::RemoveArmy(201), &s, &mut q);
        assert!(!g.holds(&Cond::ArmyAt(201, Place::Cell(4, 4))), "it left the map");
    }

    #[test]
    fn the_faction_and_relation_of_an_army_and_a_building() {
        let mut g = game();
        g.attach_story(story(&[], vec![], vec![dialog("d", vec![])]));
        let s = g.story.clone().unwrap();
        let mut q = VecDeque::new();
        g.act(&Act::Spawn { army: 202, at: (5, 5), faction: 4, model: 5, troops: vec![unit("knight")] }, &s, &mut q);
        g.act(&Act::SetFaction(Entity::Army(202), 3), &s, &mut q);
        assert_eq!(g.army_ref(202).map(|a| a.faction), Some(3));
        let b = g.world.locations[0].id;
        g.act(&Act::SetFaction(Entity::Building(b), 4), &s, &mut q);
        assert_eq!(g.world.locations[0].faction, 4);
        assert!(g.holds(&Cond::BuildingOwner(b, 4)));
        g.act(&Act::AddUnits(Entity::Army(202), vec![unit("knight")]), &s, &mut q);
        assert_eq!(g.army_ref(202).map(|a| a.troops.len()), Some(2));
    }

    #[test]
    fn a_victory_and_a_defeat_end_the_story_once() {
        let mut g = game();
        g.attach_story(story(&[], vec![], vec![dialog("d", vec![])]));
        let s = g.story.clone().unwrap();
        let mut q = VecDeque::new();
        g.act(&Act::End(Ending::Defeat), &s, &mut q);
        g.act(&Act::End(Ending::Victory), &s, &mut q);
        assert_eq!(g.story_end(), Some(Ending::Defeat), "the first ending holds");
        assert_eq!(g.triggers.ended, Some(Ending::Defeat));
    }

    fn diary_story() -> Story {
        let mut s = story(&[], vec![], vec![dialog("gate", vec![])]);
        s.dialogs[0].title = "gate.title".into();
        s.dialogs[0].text = "gate.text".into();
        for (k, v) in [("gate.title", "Ворота"), ("gate.text", "Кто идёт?"), ("ford.title", "Удержать брод"), ("ford.text", "Соберите людей."), ("ford.new", "Мёртвые у брода.")] {
            s.texts.insert(k.into(), v.into());
        }
        s
    }

    fn quest(id: &str, text: &str) -> Act {
        Act::Quest { id: id.into(), title: "ford.title".into(), text: text.into() }
    }

    /// Runs `acts` at game minute `minutes`, as a story's actions do.
    fn run_at(g: &mut Game, minutes: f64, s: &Story, acts: &[Act]) {
        g.clock.set_total_minutes(minutes);
        let mut q = VecDeque::new();
        for a in acts {
            g.act(a, s, &mut q);
        }
    }

    #[test]
    fn a_quest_is_added_updated_and_completed_with_its_dates() {
        let mut g = game();
        let s = diary_story();
        g.attach_story(s.clone());
        run_at(&mut g, 100.0, &s, &[quest("ford", "ford.text")]);
        run_at(&mut g, 200.0, &s, &[quest("ford", "ford.new")]);
        let active = g.journal_rows(Tab::Active);
        assert_eq!(active.len(), 1, "an active id is updated, not added again");
        assert_eq!(active[0].title, "Удержать брод", "the texts are the story's, in the game's language");
        assert_eq!(active[0].text, "Мёртвые у брода.");
        assert_eq!(active[0].date, Some(Clock::at_minutes(100)), "the date is when it was added");
        assert_eq!(active[0].elapsed, Some(100), "the time since it was received");
        run_at(&mut g, 300.0, &s, &[Act::CompleteQuest("ford".into()), Act::CompleteQuest("nope".into())]);
        assert!(g.journal_rows(Tab::Active).is_empty(), "completed: out of the active tab");
        let done = g.journal_rows(Tab::Completed);
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].date, Some(Clock::at_minutes(300)), "dated when it was completed");
        assert_eq!(done[0].text, "Мёртвые у брода.");
        run_at(&mut g, 310.0, &s, &[Act::CompleteQuest("ford".into())]);
        assert_eq!(g.journal_rows(Tab::Completed).len(), 1, "completing it again, or an unknown id, changes nothing");
        run_at(&mut g, 400.0, &s, &[quest("ford", "ford.text")]);
        run_at(&mut g, 500.0, &s, &[Act::CompleteQuest("ford".into())]);
        let done = g.journal_rows(Tab::Completed);
        assert_eq!(done.iter().map(|r| r.date).collect::<Vec<_>>(), vec![Some(Clock::at_minutes(500)), Some(Clock::at_minutes(300))], "a quest added again is a new entry, newest first");
    }

    #[test]
    fn a_dialog_shown_is_a_message_once_a_minute_and_reread_later() {
        let mut g = game();
        let s = diary_story();
        g.attach_story(s.clone());
        g.clock.set_total_minutes(50.0);
        g.open_dialog("gate", &s);
        g.open_dialog("gate", &s);
        let msgs = g.journal_rows(Tab::Messages);
        assert_eq!(msgs.len(), 1, "the same dialog in the same minute is kept once");
        assert_eq!((msgs[0].title.as_str(), msgs[0].text.as_str()), ("Ворота", "Кто идёт?"));
        g.clock.set_total_minutes(60.0);
        g.open_dialog("gate", &s);
        assert_eq!(g.journal_rows(Tab::Messages).len(), 2, "shown again later: a new message");
    }

    #[test]
    fn a_dialog_choice_adds_a_quest_and_a_campaign_keeps_it_until_updated() {
        let mut g = game();
        let mut d = dialog("gate", vec![choice("take", vec![], vec![quest("ford", "ford.text")])]);
        d.title = "gate.title".into();
        d.text = "gate.text".into();
        let mut s = diary_story();
        s.dialogs = vec![d];
        g.attach_story(s.clone());
        g.clock.set_total_minutes(10.0);
        g.answer_story_dialog("gate", Some("take"));
        assert_eq!(g.journal_rows(Tab::Active).len(), 1, "a choice's quest is added");
        g.journal.next_chapter();
        let active = g.journal_rows(Tab::Active);
        assert_eq!(active.len(), 1, "an active quest stays active on the next map");
        assert_eq!(active[0].chapter, 0, "it still belongs to the map it came from");
        run_at(&mut g, 20.0, &s, &[quest("ford", "ford.new")]);
        let active = g.journal_rows(Tab::Active);
        assert_eq!((active.len(), active[0].chapter), (1, 1), "updated on the next map, it is listed there");
    }

    // Razdor package triggers (S3-H); nothing without a story.
    #[test]
    fn a_meeting_trigger_fires_for_its_army_and_a_once_one_only_once() {
        let mut g = game();
        let greet = trig("greet", When::HeroMeetsArmy(7), vec![], vec![Act::Add { name: "greeted".into(), value: 1, min: None, max: None }]);
        g.attach_story(story(&[("greeted", VarValue::Int(0))], vec![greet], vec![]));
        assert!(!g.story_meet(8).1, "another army: no trigger fires");
        assert!(g.story_meet(7).1, "its meeting fires the trigger");
        assert_eq!(g.story_var("greeted"), Some(VarValue::Int(1)));
        assert!(!g.story_meet(7).1, "a once trigger is spent by its first meeting");
    }

    #[test]
    fn start_battle_opens_a_meeting_with_the_placed_army() {
        let mut g = game();
        g.attach_story(story(&[], vec![], vec![dialog("d", vec![])]));
        let s = g.story.clone().unwrap();
        let mut q = VecDeque::new();
        g.act(&Act::Spawn { army: 201, at: (3, 3), faction: 4, model: 5, troops: vec![unit("knight")] }, &s, &mut q);
        g.drain_events();
        g.act(&Act::StartBattle(201), &s, &mut q);
        let i = g.world.armies.iter().position(|a| a.id == 201).expect("the placed army");
        assert_eq!(g.foe, Some(crate::rules::game::Foe::Army(i)));
        assert!(g.effect_events.contains(&Event::Encounter(i)), "the battle is raised as a meeting");
    }

    // Razdor package triggers (S3-H); nothing without a story.
    #[test]
    fn a_meeting_the_ai_starts_fires_a_trigger_that_is_not_once_each_time() {
        let mut g = game();
        g.world.spawn_army(7, (5, 5), 1, 0, Vec::new(), 10);
        let i = g.world.armies.len() - 1;
        let greet = Trigger { once: false, ..trig("greet", When::HeroMeetsArmy(7), vec![], vec![Act::Add { name: "greeted".into(), value: 1, min: None, max: None }]) };
        g.attach_story(story(&[("greeted", VarValue::Int(0))], vec![greet], vec![]));
        let mut events = Vec::new();
        assert!(g.meet(Event::Met(i), &mut events), "the AI's greeting fires the trigger");
        assert!(g.meet(Event::Met(i), &mut events), "not once: it fires at the next meeting too");
        assert_eq!(g.story_var("greeted"), Some(VarValue::Int(2)));
        let mut events = Vec::new();
        assert!(g.meet(Event::Encounter(i), &mut events), "an attack the trigger answers");
        assert!(g.foe.is_none(), "no battle opens: the event fired");
        assert_eq!(g.story_var("greeted"), Some(VarValue::Int(3)));
    }

    // Razdor package triggers (S3-H); nothing without a story.
    #[test]
    fn a_meeting_trigger_that_fires_without_a_dialog_still_counts_as_fired() {
        let mut g = game();
        let quiet = Trigger { once: false, ..trig("quiet", When::HeroMeetsArmy(7), vec![], vec![Act::Set("seen".into(), VarValue::Bool(true))]) };
        g.attach_story(story(&[("seen", VarValue::Bool(false))], vec![quiet], vec![]));
        let (events, fired) = g.story_meet(7);
        assert!(fired, "its actions ran");
        assert!(events.is_empty(), "no window opened: {events:?}");
        assert_eq!(g.story_var("seen"), Some(VarValue::Bool(true)));
    }

    /// A story with the triggers (`None`: no story at all), and a battle the hero is in against an army of
    /// two knights beside him (Razdor package feature: `call_off_battle`, `battle_round`).
    fn battle_with(triggers: Option<Vec<Trigger>>) -> Game {
        let mut g = game();
        let s = story(&[("hits", VarValue::Int(0))], triggers.clone().unwrap_or_default(), vec![]);
        if triggers.is_some() {
            g.attach_story(s.clone());
        }
        let here = g.tile();
        let free = |g: &Game, t| g.world.map.passable(t) && g.world.location_at(t).is_none();
        let at = g.world.map.grid.neighbours(here).find(|&n| free(&g, n)).unwrap();
        let mut q = VecDeque::new();
        g.act(&Act::Spawn { army: 201, at, faction: 4, model: 5, troops: vec![unit("knight"), unit("knight")] }, &s, &mut q);
        g.drain_events();
        g.act(&Act::StartBattle(201), &s, &mut q);
        let _ = g.start_battle();
        g
    }

    fn round_trigger(id: &str, round: u32, cond: Vec<crate::rules::triggers::Cond>, then: Vec<Act>) -> Trigger {
        trig(id, When::BattleRound { army: 201, round }, cond, then)
    }

    fn add_hits() -> Act {
        Act::Add { name: "hits".into(), value: 1, min: None, max: None }
    }

    #[test]
    fn battle_round_is_raised_once_at_its_round() {
        let mut g = battle_with(Some(vec![round_trigger("second", 2, vec![], vec![add_hits()])]));
        let (events, off) = g.story_battle_round(1);
        assert!(events.is_empty() && !off, "round 1 is not round 2");
        assert_eq!(g.story_var("hits"), Some(VarValue::Int(0)));
        g.story_battle_round(2);
        assert_eq!(g.story_var("hits"), Some(VarValue::Int(1)), "raised at its round");
        g.story_battle_round(2);
        assert_eq!(g.story_var("hits"), Some(VarValue::Int(1)), "and once");
    }

    #[test]
    fn story_stop_round_is_the_next_round_a_trigger_waits_for() {
        let g = battle_with(None);
        assert_eq!(g.story_stop_round(), None, "without a story");
        let mut g = battle_with(Some(vec![round_trigger("three", 3, vec![], vec![]), round_trigger("five", 5, vec![], vec![])]));
        assert_eq!(g.story_stop_round(), Some(3));
        g.story_battle_round(3);
        assert_eq!(g.story_stop_round(), Some(5), "after the round 3 moment was raised");
        g.story_battle_round(5);
        assert_eq!(g.story_stop_round(), None, "no trigger is left");
        let mut g = battle_with(Some(vec![round_trigger("never", 2, vec![crate::rules::triggers::Cond::Random(0)], vec![add_hits()])]));
        assert_eq!(g.story_stop_round(), Some(2));
        g.story_battle_round(2);
        assert_eq!(g.story_var("hits"), Some(VarValue::Int(0)), "its condition failed");
        assert_eq!(g.story_stop_round(), None, "the battle goes on past a failed round: no stop again");
    }

    #[test]
    fn call_off_restores_wounded_and_dead_units_on_both_sides_with_no_experience() {
        let mut g = battle_with(Some(vec![]));
        let s = g.story.clone().unwrap_or_default();
        let i = g.world.armies.iter().position(|a| a.id == 201).unwrap();
        if g.squad.len() < 2 {
            let taken: Vec<_> = g.squad.iter().map(|u| u.slot).collect();
            let free = g.content.formation.free_slot(&taken, crate::rules::formation::Row::Back).unwrap();
            g.squad.push(crate::rules::units::Unit::new(&g.content, unit("knight"), free));
        }
        let squad: Vec<(i32, i32)> = g.squad.iter().map(|u| (u.hp, u.xp)).collect();
        let troops: Vec<i32> = g.world.armies[i].troops.iter().map(|t| t.hurt).collect();
        let mut b = g.start_battle();
        b.begin();
        let mine: Vec<usize> = (0..b.fighters.len()).filter(|&k| b.fighters[k].team == crate::rules::battle::Team::Player).collect();
        let theirs: Vec<usize> = (0..b.fighters.len()).filter(|&k| b.fighters[k].team == crate::rules::battle::Team::Enemy).collect();
        assert!(mine.len() >= 2 && theirs.len() >= 2, "a wounded and a dead unit on each side");
        b.fighters[mine[0]].hp = 0;
        b.fighters[mine[1]].hp -= 2;
        b.fighters[theirs[0]].hp = 0;
        b.fighters[theirs[1]].hp -= 2;
        g.battle_write_back(&b);
        assert_ne!(g.squad.iter().map(|u| (u.hp, u.xp)).collect::<Vec<_>>(), squad, "the fight changed the squad");
        g.act(&Act::CallOffBattle, &s, &mut VecDeque::new());
        assert_eq!(g.squad.iter().map(|u| (u.hp, u.xp)).collect::<Vec<_>>(), squad, "the squad as before the battle, no experience");
        assert_eq!(g.world.armies.iter().find(|a| a.id == 201).map(|a| a.troops.iter().map(|t| t.hurt).collect::<Vec<_>>()), Some(troops), "the army as before");
        assert!(g.foe.is_none() && g.story_stop_round().is_none());
    }

    #[test]
    fn army_actions_after_the_call_off_stick() {
        let cell = (40, 40);
        let then = vec![Act::CallOffBattle, Act::ArmyGoal { army: 201, goal: Some(crate::rules::ai::goals::Goal::GoTo(cell)) }, Act::RemoveArmy(202)];
        let mut g = battle_with(Some(vec![round_trigger("call", 1, vec![], then)]));
        let here = g.tile();
        let at = g.world.map.grid.neighbours(here).filter(|&n| g.world.map.passable(n) && g.world.location_at(n).is_none()).nth(1).unwrap();
        let s = g.story.clone().unwrap_or_default();
        g.act(&Act::Spawn { army: 202, at, faction: 4, model: 5, troops: vec![unit("knight")] }, &s, &mut VecDeque::new());
        g.drain_events();
        let (_, off) = g.story_battle_round(1);
        assert!(off, "the trigger called the battle off");
        assert!(g.world.armies.iter().all(|a| a.id != 202), "the removal after the call-off is kept");
        let goal = g.world.armies.iter().find(|a| a.id == 201).and_then(|a| a.mind.goal.as_ref()).map(|x| x.goal.clone());
        assert_eq!(goal, Some(crate::rules::ai::goals::Goal::GoTo(cell)), "the goal after the call-off is kept, and army 201 stays");
    }

    #[test]
    fn the_hero_walks_round_an_army_the_story_greets_unless_it_is_clicked() {
        let mut g = game();
        let hero = g.tile();
        let free = |g: &Game, t: (i32, i32)| g.world.map.passable(t) && g.world.location_at(t).is_none();
        let (at, beyond) = g.world.map.grid.neighbours(hero).map(|n| (n, (2 * n.0 - hero.0, 2 * n.1 - hero.1))).find(|&(n, b)| free(&g, n) && free(&g, b) && g.plan(b).first() == Some(&n)).expect("a cell reached through another");
        let mut t = trig("hello", When::HeroMeetsArmy(210), vec![], vec![Act::GiveGold(0)]);
        t.once = false;
        g.attach_story(story(&[], vec![t.clone()], vec![]));
        let s = g.story.clone().unwrap_or_default();
        g.act(&Act::Spawn { army: 210, at, faction: 4, model: 5, troops: vec![unit("knight")] }, &s, &mut VecDeque::new());
        let round = g.plan(beyond);
        assert!(!round.is_empty() && !round.contains(&at), "he goes round it");
        assert_eq!(g.plan(at), vec![at], "clicked, it is walked to");
        t.once = true;
        g.attach_story(story(&[], vec![t], vec![]));
        g.triggers.fired.insert("hello".into());
        assert_eq!(g.plan(beyond).first(), Some(&at), "with no greeting left the way is as in the original");
    }

    #[test]
    fn a_map_picture_shows_while_its_flags_hold() {
        let mut g = game();
        let pic = |path: &str, flags: Vec<(String, bool)>| MapPicture { cell: (3, 3), path: path.into(), flags, light: 0.0 };
        let mut s = story(&[("lit", VarValue::Bool(false))], vec![], vec![]);
        s.pictures = vec![pic("always", vec![]), pic("dark", vec![("lit".into(), false)]), pic("bright", vec![("lit".into(), true)])];
        g.attach_story(s);
        let shown = |g: &Game| g.story_pictures().map(|p| p.path.clone()).collect::<Vec<_>>();
        assert_eq!(shown(&g), ["always", "dark"]);
        g.triggers.vars.insert("lit".into(), VarValue::Bool(true));
        assert_eq!(shown(&g), ["always", "bright"]);
    }

    #[test]
    fn a_reveal_action_opens_the_dark_round_its_cell() {
        let mut g = game();
        g.attach_story(story(&[], vec![], vec![]));
        let s = g.story.clone().unwrap_or_default();
        g.fog = crate::rules::fog::Fog::new(g.world.map.w, g.world.map.h);
        let dark = (1, 1);
        assert!(!g.fog.explored(dark));
        g.act(&Act::Reveal { at: dark, radius: 2 }, &s, &mut VecDeque::new());
        assert!(g.fog.explored(dark));
        assert_eq!(g.shown.iter().map(|s| (s.at, s.radius)).collect::<Vec<_>>(), [(dark, 2)], "the map flies there");
    }

    #[test]
    fn a_wait_hours_action_hands_its_hours_out_once() {
        let mut g = game();
        g.attach_story(story(&[], vec![], vec![]));
        let s = g.story.clone().unwrap_or_default();
        assert_eq!(g.take_story_wait(), None);
        g.act(&Act::WaitHours(3), &s, &mut VecDeque::new());
        assert!(!g.waiting(), "the action does not begin the wait");
        assert_eq!(g.take_story_wait(), Some(3));
        assert_eq!(g.take_story_wait(), None, "handed out once");
    }

    #[test]
    fn a_later_wait_hours_replaces_an_earlier_one() {
        let mut g = game();
        g.attach_story(story(&[], vec![], vec![]));
        let s = g.story.clone().unwrap_or_default();
        g.act(&Act::WaitHours(2), &s, &mut VecDeque::new());
        g.act(&Act::WaitHours(5), &s, &mut VecDeque::new());
        assert_eq!(g.take_story_wait(), Some(5), "the later one stands");
        assert_eq!(g.take_story_wait(), None);
    }

    #[test]
    fn the_story_end_clears_a_pending_wait_and_none_starts_after_it() {
        let mut g = game();
        g.attach_story(story(&[], vec![], vec![]));
        let s = g.story.clone().unwrap_or_default();
        g.act(&Act::WaitHours(2), &s, &mut VecDeque::new());
        g.act(&Act::End(Ending::Victory), &s, &mut VecDeque::new());
        assert_eq!(g.take_story_wait(), None, "the end clears it");
        g.act(&Act::WaitHours(4), &s, &mut VecDeque::new());
        assert_eq!(g.take_story_wait(), None, "no wait after the ending");
        assert_eq!(g.story_end(), Some(Ending::Victory));
    }

    #[test]
    fn during_a_story_wait_an_army_walks_to_its_goal_and_army_arrives_fires() {
        let mut g = game();
        let hero = g.tile();
        let at = g.world.map.grid.neighbours(hero).find(|&n| g.world.map.passable(n) && g.world.location_at(n).is_none()).expect("a free cell by the hero");
        let target = g.world.map.grid.neighbours(at).find(|&n| n != hero && g.world.map.passable(n) && g.world.location_at(n).is_none()).expect("a free cell beyond");
        let arrive = trig("arrive", When::ArmyArrives { army: 210, at: Some(target), building: None }, vec![], vec![Act::GiveGold(7)]);
        g.attach_story(story(&[], vec![arrive], vec![]));
        let s = g.story.clone().unwrap_or_default();
        g.act(&Act::Spawn { army: 210, at, faction: 4, model: 5, troops: vec![unit("knight")] }, &s, &mut VecDeque::new());
        g.act(&Act::ArmyGoal { army: 210, goal: Some(crate::rules::ai::goals::Goal::GoTo(target)) }, &s, &mut VecDeque::new());
        g.drain_events();
        let gold = g.gold;
        g.act(&Act::WaitHours(2), &s, &mut VecDeque::new());
        let hours = g.take_story_wait().expect("the wait is handed out");
        g.begin_wait(hours);
        let mut steps = 0;
        while g.waiting() && steps < 10_000 {
            g.tick(crate::rules::game::STEP_SECONDS);
            steps += 1;
        }
        assert!(!g.waiting(), "the wait ran out");
        assert_eq!(g.gold, gold + 7, "the army reached its cell during the wait and army_arrives fired");
    }

    #[test]
    fn call_off_works_with_no_back_cell_and_the_hero_stays() {
        let mut g = battle_with(Some(vec![]));
        let s = g.story.clone().unwrap_or_default();
        assert!(g.back_to.is_none());
        let here = g.tile();
        g.act(&Act::CallOffBattle, &s, &mut VecDeque::new());
        assert!(g.foe.is_none(), "the battle is over");
        assert_eq!(g.tile(), here, "no back cell: he stays where he is");
    }

    #[test]
    fn a_call_off_outside_a_battle_does_nothing() {
        let mut g = game();
        g.attach_story(story(&[], vec![], vec![]));
        let s = g.story.clone().unwrap_or_default();
        let (squad, here) = (g.squad.iter().map(|u| u.hp).collect::<Vec<_>>(), g.tile());
        g.act(&Act::CallOffBattle, &s, &mut VecDeque::new());
        assert!(g.foe.is_none());
        assert_eq!((g.tile(), g.squad.iter().map(|u| u.hp).collect::<Vec<_>>()), (here, squad));
        let (events, off) = g.story_battle_round(1);
        assert!(events.is_empty() && !off, "no moment outside a battle");
        assert_eq!(g.story_stop_round(), None);
    }
}
