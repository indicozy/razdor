//! Compiles a package's story (triggers and dialogs) into the engine's [`Story`]: the ids, the
//! texts, the conditions and the actions. The cut actions (battles, victories, travel, campaign
//! endings and figures) are refused by name until their round lands.
use super::*;

use crate::pack::aliases;
use crate::pack::load::Package;
use crate::pack::refs::{DtKind, Ref};
use crate::pack::resolve::Resolve;
use crate::pack::triggers::{self as pt};
use crate::rules::ai::goals::{Goal, GoalTarget};
use crate::rules::events::Holder as DtHolder;
use crate::rules::units::{SpellSlot, SPELL_SLOTS};
pub fn compile(pkg: &Package, lang: &str, map: &str, resolve: &dyn Resolve, seed: u32) -> Result<Story, Vec<StoryError>> {
    let mut b = Builder {
        pkg,
        resolve,
        spawns: BTreeMap::new(),
        named: BTreeMap::new(),
        named_order: Vec::new(),
        army_names: BTreeMap::new(),
        building_names: BTreeMap::new(),
        at: String::new(),
        errors: Vec::new(),
    };
    b.assign_spawns();
    // Named characters keep their ids over the package's maps (a campaign carries them): they are
    // numbered by first mention in every trigger and dialog, whichever map each is for.
    let mut scratch = Builder {
        pkg,
        resolve,
        spawns: b.spawns.clone(),
        named: BTreeMap::new(),
        named_order: Vec::new(),
        army_names: BTreeMap::new(),
        building_names: BTreeMap::new(),
        at: String::new(),
        errors: Vec::new(),
    };
    for t in &pkg.triggers {
        let _ = scratch.trigger(&t.value);
    }
    for d in &pkg.dialogs {
        let _ = scratch.dialog(&d.value);
    }
    b.named = scratch.named;
    b.named_order = scratch.named_order;
    let mut story = Story { seed: seed.max(1), ..Story::default() };
    for v in &pkg.vars {
        story.vars.insert(v.value.name.clone(), (v.value.kind, default_of(&v.value)));
    }
    story.texts = pkg.texts.get(lang).or_else(|| pkg.texts.values().next()).cloned().unwrap_or_default();
    for t in pkg.triggers.iter().filter(|t| applies(&t.value, map)) {
        b.at = format!("{}:{}", t.file, t.line);
        if let Some(tr) = b.trigger(&t.value) {
            if t.value.map.is_some() {
                story.scoped.insert(tr.id.clone());
            }
            story.triggers.push(tr);
        }
    }
    let wanted = opened_dialogs(pkg, map);
    for d in pkg.dialogs.iter().filter(|d| wanted.contains(&d.value.id)) {
        b.at = format!("{}:{}", d.file, d.line);
        if let Some(dd) = b.dialog(&d.value) {
            story.dialogs.push(dd);
        }
    }
    story.named = b.named_order.iter().map(|id| named_text(&story.texts, id, map)).collect();
    story.army_names = b.army_names.clone();
    story.army_names.extend(b.spawns.iter().map(|(name, id)| (*id, name.clone())));
    story.building_names = b.building_names.clone();
    if let Some(m) = pkg.maps.get(map).and_then(|e| e.spec.as_ref()) {
        story.pictures = m.picture.iter().map(|p| map_picture(p.get_ref())).collect();
        story.look = m.look.as_ref().map(map_look);
    }
    if b.errors.is_empty() {
        Ok(story)
    } else {
        Err(b.errors)
    }
}

fn map_picture(p: &crate::pack::map::PictureSpec) -> MapPicture {
    MapPicture {
        cell: (p.cell[0] as i32, p.cell[1] as i32),
        path: p.picture.clone(),
        flags: picture_flags(&p.if_true, &p.if_false),
        light: p.light,
    }
}

/// The flags of a picture or a `[[look.at]]` entry: each named flag with the value it must have.
fn picture_flags(if_true: &Option<String>, if_false: &Option<String>) -> Vec<(String, bool)> {
    let flags = [(if_true, true), (if_false, false)];
    flags.into_iter().filter_map(|(f, v)| Some((f.clone()?, v))).collect()
}

/// The map's `[look]`, with its `[[look.at]]` entries in order.
fn map_look(l: &crate::pack::map::LookSpec) -> MapLook {
    MapLook {
        hour: l.hour,
        snow: l.snow,
        at: l
            .at
            .iter()
            .map(|a| LookAt {
                flags: picture_flags(&a.get_ref().if_true, &a.get_ref().if_false),
                hour: a.get_ref().hour,
                snow: a.get_ref().snow,
            })
            .collect(),
    }
}

/// The display name of named character `id` in the story of `map`: its key `named.<id>`; else the
/// map's own `<map>.named.<id>`; else the first key `<block>.named.<id>` of any chapter (in key
/// order); else the id itself.
pub fn named_text(texts: &BTreeMap<String, String>, id: &str, map: &str) -> String {
    if let Some(t) = texts.get(&format!("named.{id}")) {
        return t.clone();
    }
    if let Some(t) = texts.get(&format!("{map}.named.{id}")) {
        return t.clone();
    }
    let suffix = format!(".named.{id}");
    texts.iter().find(|(k, _)| k.ends_with(&suffix)).map_or_else(|| id.to_string(), |(_, v)| v.clone())
}

/// Compiles conditions (a campaign's `if`, `campaign.toml`) against the names of a map, as a
/// trigger's `if` is compiled.
pub fn compile_conditions(pkg: &Package, resolve: &dyn Resolve, conds: &[pt::Cond]) -> Result<Vec<Cond>, Vec<StoryError>> {
    let mut b = Builder {
        pkg,
        resolve,
        spawns: BTreeMap::new(),
        named: BTreeMap::new(),
        named_order: Vec::new(),
        army_names: BTreeMap::new(),
        building_names: BTreeMap::new(),
        at: String::new(),
        errors: Vec::new(),
    };
    let out: Option<Vec<Cond>> = conds.iter().map(|c| b.cond(c)).collect();
    match out {
        Some(out) if b.errors.is_empty() => Ok(out),
        _ => Err(b.errors),
    }
}

/// Whether a trigger applies to map `map`: one without `map`, or one naming it.
fn applies(t: &pt::Trigger, map: &str) -> bool {
    t.map.as_deref().is_none_or(|m| m == map)
}

/// The dialogs the triggers of map `map` open, and the dialogs those open in their choices.
fn opened_dialogs(pkg: &Package, map: &str) -> BTreeSet<String> {
    let mut todo: Vec<String> = pkg.triggers.iter().filter(|t| applies(&t.value, map)).flat_map(|t| opens(&t.value.then)).collect();
    let mut seen = BTreeSet::new();
    while let Some(id) = todo.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        if let Some(d) = pkg.dialogs.iter().find(|d| d.value.id == id) {
            todo.extend(d.value.choices.iter().flat_map(|c| opens(&c.then)));
        }
    }
    seen
}

/// The dialogs an action list opens.
fn opens(then: &[pt::Action]) -> Vec<String> {
    then.iter()
        .filter_map(|a| match a {
            pt::Action::Dialog(d) | pt::Action::Ending(d) => Some(d.clone()),
            _ => None,
        })
        .collect()
}

fn default_of(v: &pt::Var) -> VarValue {
    v.default.clone()
}

/// A reason the story does not compile. `code` is a package diagnostic code (`T004`, `T005`, ...), or
/// empty when the error has no code yet; `at` is where the table being compiled is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoryError {
    pub code: &'static str,
    pub at: String,
    pub message: String,
}

impl StoryError {
    /// The plain text of the error: `at: message`.
    pub fn text(&self) -> String {
        format!("{}: {}", self.at, self.message)
    }
}

struct Builder<'a> {
    pkg: &'a Package,
    resolve: &'a dyn Resolve,
    /// The package's spawned armies, by name.
    spawns: BTreeMap<String, ArmyId>,
    /// Named characters by name, in order of first mention.
    named: BTreeMap<String, u16>,
    named_order: Vec<String>,
    /// The scenario's armies and buildings the story names, by id, for the trace.
    army_names: BTreeMap<ArmyId, String>,
    building_names: BTreeMap<u16, String>,
    /// Where the table being compiled is, for the errors.
    at: String,
    errors: Vec<StoryError>,
}

impl Builder<'_> {
    /// Gives every name a `spawn_army` names its army id, in order of first mention.
    fn assign_spawns(&mut self) {
        let mut all: Vec<&pt::Action> = Vec::new();
        for t in &self.pkg.triggers {
            all.extend(&t.value.then);
        }
        for d in &self.pkg.dialogs {
            for c in &d.value.choices {
                all.extend(&c.then);
            }
        }
        for a in all {
            if let pt::Action::SpawnArmy { army, .. } = a {
                if !self.spawns.contains_key(army) && self.spawns.len() < PACKAGE_SLOTS {
                    self.spawns.insert(army.clone(), PACKAGE_BASE as u16 + self.spawns.len() as u16);
                }
            }
        }
    }

    fn fail<T>(&mut self, message: impl Into<String>) -> Option<T> {
        self.fail_code("", message)
    }

    fn fail_code<T>(&mut self, code: &'static str, message: impl Into<String>) -> Option<T> {
        self.errors.push(StoryError { code, at: self.at.clone(), message: message.into() });
        None
    }

    fn army(&mut self, name: &str) -> Option<ArmyId> {
        if let Some(id) = self.spawns.get(name) {
            return Some(*id);
        }
        match self.resolve.army(name) {
            Some(id) => {
                self.army_names.insert(id, name.to_string());
                Some(id)
            }
            None => self.fail_code("T004", format!("no army `{name}`: a spawn_army of this package or a scenario army")),
        }
    }

    fn named(&mut self, name: &str) -> Option<u16> {
        if let Some(id) = self.named.get(name) {
            return Some(*id);
        }
        if self.named_order.len() >= PACKAGE_SLOTS {
            return self.fail("more named characters than the package can hold (56)");
        }
        let id = u16::from(PACKAGE_BASE) + self.named_order.len() as u16;
        self.named.insert(name.to_string(), id);
        self.named_order.push(name.to_string());
        Some(id)
    }

    fn building(&mut self, name: &str) -> Option<u16> {
        match self.resolve.building(name) {
            Some(id) => {
                self.building_names.insert(id, name.to_string());
                Some(id)
            }
            None => self.fail_code("T004", format!("no building `{name}` in the scenario")),
        }
    }

    fn unit(&mut self, r: &Ref) -> Option<UnitId> {
        let id = match r {
            Ref::Dt { kind: DtKind::Unit, alias } => aliases::resolve(DtKind::Unit, alias).map(UnitId),
            Ref::Local { id } => self.resolve.unit(id),
            _ => None,
        };
        match id {
            Some(u) if u.0 <= 255 => Some(u),
            Some(_) => self.fail(format!("unit `{r}` has an id above 255: not supported yet")),
            None => self.fail_code("T004", format!("unit `{r}` does not resolve")),
        }
    }

    fn item(&mut self, r: &Ref) -> Option<ItemId> {
        let id = match r {
            Ref::Dt { kind: DtKind::Item, alias } => aliases::resolve(DtKind::Item, alias).map(ItemId),
            Ref::Local { id } => self.resolve.item(id),
            _ => None,
        };
        match id {
            Some(i) => Some(i),
            None => self.fail_code("T004", format!("item `{r}` does not resolve")),
        }
    }

    fn spell(&mut self, r: &Ref) -> Option<u32> {
        match r {
            Ref::Dt { kind: DtKind::Spell, alias } => match aliases::resolve(DtKind::Spell, alias) {
                Some(s) => Some(s),
                None => self.fail_code("T004", format!("spell `{r}` does not resolve")),
            },
            _ => self.fail_code("T004", format!("spell `{r}` is not a base spell")),
        }
    }

    fn who(&mut self, h: &pt::Holder) -> Option<Who> {
        Some(match h {
            pt::Holder::Player => Who::Player,
            pt::Holder::Pack => Who::Pack,
            pt::Holder::Army(name) => Who::Army(self.army(name)?),
            pt::Holder::Named(name) => Who::Named(self.named(name)?),
            pt::Holder::Garrison(name) => Who::Garrison(self.building(name)?),
        })
    }

    /// A goal's target.
    fn goal_target(&mut self, t: &pt::Target) -> Option<GoalTarget> {
        Some(match t {
            pt::Target::Hero => GoalTarget::Hero,
            pt::Target::Army(name) => GoalTarget::Army(self.army(name)?),
        })
    }

    /// A cut action (not in this round): the package is refused, by name.
    fn cut<T>(&mut self, action: &str) -> Option<T> {
        self.fail_code("T005", format!("{action} is not supported yet (Razdor Studio round 2026-12-01)"))
    }

    fn entity(&mut self, e: &pt::Entity) -> Option<Entity> {
        Some(match e {
            pt::Entity::Army(name) => Entity::Army(self.army(name)?),
            pt::Entity::Building(name) => Entity::Building(self.building(name)?),
        })
    }

    fn declared(&mut self, name: &str) -> Option<()> {
        if self.pkg.vars.iter().any(|v| v.value.name == name) {
            Some(())
        } else {
            self.fail_code("V001", format!("variable `{name}` is not declared"))
        }
    }

    fn when(&mut self, e: &pt::Event) -> Option<When> {
        Some(match e {
            pt::Event::GameStart => When::GameStart,
            pt::Event::DayStart => When::DayStart,
            pt::Event::WeekStart => When::WeekStart,
            pt::Event::NewMoon => When::NewMoon,
            pt::Event::HeroEnters(p) => When::HeroEnters(*p),
            pt::Event::HeroEntersBuilding(b) => When::HeroEntersBuilding(self.building(b)?),
            pt::Event::ArmyDefeated(a) => When::ArmyDefeated(self.army(a)?),
            pt::Event::BuildingCaptured(b) => When::BuildingCaptured(self.building(b)?),
            pt::Event::BuildingLost(b) => When::BuildingLost(self.building(b)?),
            pt::Event::SimVictory => return self.fail("sim_victory is not supported yet (Razdor Studio round 2026-12-01)"),
            pt::Event::DialogChoice { dialog, choice } => When::DialogChoice { dialog: dialog.clone(), choice: choice.clone() },
            pt::Event::VarChanged(name) => {
                self.declared(name)?;
                When::VarChanged(name.clone())
            }
            pt::Event::ArmyArrives { army, at, building } => {
                let building = match building {
                    Some(b) => Some(self.building(b)?),
                    None => None,
                };
                When::ArmyArrives { army: self.army(army)?, at: *at, building }
            }
            pt::Event::HeroMeetsArmy(army) => When::HeroMeetsArmy(self.army(army)?),
            pt::Event::BattleRound { army, round } => When::BattleRound { army: self.army(army)?, round: *round },
        })
    }

    fn cond(&mut self, c: &pt::Cond) -> Option<Cond> {
        Some(match c {
            pt::Cond::Var { name, cmp, value } => {
                self.declared(name)?;
                Cond::Var { name: name.clone(), cmp: *cmp, value: value.clone() }
            }
            pt::Cond::Random(p) => Cond::Random(*p),
            pt::Cond::HeroAt(p) => Cond::HeroAt(*p),
            pt::Cond::ArmyAt { army, at } => Cond::ArmyAt(self.army(army)?, *at),
            pt::Cond::HasNamed { named, unit, holder, present } => Cond::HasNamed { named: self.named(named)?, unit: self.unit(unit)?, who: self.who(holder)?, present: *present },
            pt::Cond::HasItem { item, holder } => Cond::HasItem(self.item(item)?, self.who(holder)?),
            pt::Cond::Gold { amount, cmp } => Cond::Gold(*amount, *cmp),
            pt::Cond::ArmyAlive { army, alive } => Cond::ArmyAlive(self.army(army)?, *alive),
            pt::Cond::BuildingOwner { building, faction } => Cond::BuildingOwner(self.building(building)?, *faction),
            pt::Cond::HasSpell { spell, holder, all } => Cond::HasSpell { spell: self.spell(spell)?, who: self.who(holder)?, all: *all },
        })
    }

    fn units(&mut self, troops: &[Ref]) -> Option<Vec<UnitId>> {
        troops.iter().map(|t| self.unit(t)).collect()
    }

    fn act(&mut self, a: &pt::Action) -> Option<Act> {
        Some(match a {
            pt::Action::Set { name, value } => {
                self.declared(name)?;
                Act::Set(name.clone(), value.clone())
            }
            pt::Action::Add { name, value, min, max } => {
                self.declared(name)?;
                Act::Add { name: name.clone(), value: *value, min: *min, max: *max }
            }
            pt::Action::RandomVar { name, min, max } => {
                self.declared(name)?;
                Act::RandomVar(name.clone(), *min, *max)
            }
            pt::Action::Dialog(d) => {
                if !self.pkg.dialogs.iter().any(|x| &x.value.id == d) {
                    return self.fail_code("T004", format!("no dialog `{d}`"));
                }
                Act::Dialog(d.clone())
            }
            pt::Action::GiveGold(n) => Act::GiveGold(*n),
            pt::Action::GiveItem { item, to } => Act::GiveItem(self.item(item)?, self.who(to)?),
            pt::Action::GiveUnit { unit, named } => {
                let u = self.unit(unit)?;
                let k = match named {
                    Some(n) => self.named(n)?,
                    None => 0,
                };
                Act::GiveUnit(u, k)
            }
            pt::Action::GiveXp { amount, to } => Act::GiveXp(*amount, self.who(to)?),
            pt::Action::SpawnArmy { army, at, faction, model, troops } => {
                Act::Spawn { army: self.army(army)?, at: *at, faction: *faction, model: *model, troops: self.units(troops)? }
            }
            pt::Action::RemoveArmy(a) => Act::RemoveArmy(self.army(a)?),
            pt::Action::StartBattle { army, rules } => {
                if !(rules.is_empty() || rules == "dt") {
                    return self.cut(&format!("start_battle with rules = \"{rules}\" (a field battle)"));
                }
                Act::StartBattle(self.army(army)?)
            }
            pt::Action::TeleportHero(t) => Act::TeleportHero(*t),
            pt::Action::TeleportArmy { army, to } => {
                let id = self.army(army)?;
                let dest = match to {
                    pt::Dest::Cell(x, y) => Dest::Cell(*x, *y),
                    pt::Dest::Building(b) => Dest::Building(self.building(b)?),
                };
                Act::TeleportArmy(id, dest)
            }
            pt::Action::SetFaction { of, faction } => Act::SetFaction(self.entity(of)?, *faction),
            pt::Action::SetRelation { of, towards, value } => Act::SetRelation(self.entity(of)?, *towards, *value as i8),
            pt::Action::AddUnits { of, troops } => Act::AddUnits(self.entity(of)?, self.units(troops)?),
            pt::Action::Cast { spell, holder, until } => Act::Cast { spell: self.spell(spell)?, who: self.who(holder)?, until: *until },
            pt::Action::RemoveSpells(h) => Act::RemoveSpells(self.who(h)?),
            pt::Action::ForgetSpell(s) => Act::ForgetSpell(self.spell(s)?),
            pt::Action::Victory => Act::End(Ending::Victory),
            pt::Action::Defeat => Act::End(Ending::Defeat),
            pt::Action::ArmyGoal { army, goal } => {
                let army = self.army(army)?;
                let goal = match goal {
                    pt::GoalSpec::GoTo(c) => Some(Goal::GoTo(*c)),
                    pt::GoalSpec::GoToBuilding(b) => Some(Goal::GoToBuilding(self.building(b)?)),
                    pt::GoalSpec::Follow(t) => Some(Goal::Follow(self.goal_target(t)?)),
                    pt::GoalSpec::Attack(t) => Some(Goal::Attack(self.goal_target(t)?)),
                    pt::GoalSpec::Patrol(cells) => Some(Goal::Patrol(cells.clone())),
                    pt::GoalSpec::Clear => None,
                };
                Act::ArmyGoal { army, goal }
            }
            pt::Action::ArmySpeed { army, percent } => Act::ArmySpeed { army: self.army(army)?, percent: *percent },
            pt::Action::HeroFigure(_) => return self.cut("hero_figure"),
            pt::Action::ArmyFigure { .. } => return self.cut("army_figure"),
            pt::Action::RemoveUnit { named, holder } => Act::RemoveUnit { named: self.named(named)?, who: self.who(holder)? },
            pt::Action::VictoryTo(_) => return self.cut("victory_to"),
            pt::Action::Travel { .. } => return self.cut("travel"),
            pt::Action::Quest { id, title, text } => Act::Quest { id: id.clone(), title: title.clone(), text: text.clone() },
            pt::Action::CompleteQuest(id) => Act::CompleteQuest(id.clone()),
            pt::Action::RestoreArmy => Act::RestoreArmy,
            pt::Action::ArrangeArmy => Act::ArrangeArmy,
            pt::Action::Music(path) => Act::Music(path.clone()),
            pt::Action::CallOffBattle => Act::CallOffBattle,
            pt::Action::WaitHours(hours) => Act::WaitHours(*hours),
            pt::Action::Reveal { at, radius } => Act::Reveal { at: *at, radius: *radius as i32 },
            pt::Action::Ending(_) => return self.cut("end_campaign"),
        })
    }

    fn trigger(&mut self, t: &pt::Trigger) -> Option<Trigger> {
        let when = self.when(&t.when)?;
        let cond = t.cond.iter().map(|c| self.cond(c)).collect::<Option<Vec<_>>>()?;
        let then = t.then.iter().map(|a| self.act(a)).collect::<Option<Vec<_>>>()?;
        Some(Trigger { id: t.id.clone(), when, cond, then, once: t.once, chance: t.chance })
    }

    fn dialog(&mut self, d: &pt::Dialog) -> Option<DialogDef> {
        let speaker = match &d.speaker {
            Some(r) => Some(self.unit(r)?),
            None => None,
        };
        let choices = d
            .choices
            .iter()
            .map(|c| {
                let cond = c.cond.iter().map(|x| self.cond(x)).collect::<Option<Vec<_>>>()?;
                let then = c.then.iter().map(|x| self.act(x)).collect::<Option<Vec<_>>>()?;
                Some(Choice { id: c.id.clone(), text: c.text.clone(), cond, then })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(DialogDef { id: d.id.clone(), title: d.title.clone(), text: d.text.clone(), speaker, picture: d.picture.clone(), scene: d.scene, choices })
    }
}

/// A moment as the trace writes it: the event, with the names the story gives its armies and
/// buildings.
pub(super) fn moment_name(story: &Story, when: &When) -> String {
    let army = |id: &ArmyId| story.army_names.get(id).cloned().unwrap_or_else(|| format!("#{id}"));
    let building = |id: &u16| story.building_names.get(id).cloned().unwrap_or_else(|| format!("#{id}"));
    match when {
        When::GameStart => "game_start".into(),
        When::DayStart => "day_start".into(),
        When::WeekStart => "week_start".into(),
        When::NewMoon => "new_moon".into(),
        When::HeroEnters(Place::Cell(x, y)) => format!("hero_enters [{x}, {y}]"),
        When::HeroEnters(Place::Area(x, y, w, h)) => format!("hero_enters [{x}, {y}, {w}, {h}]"),
        When::HeroEntersBuilding(b) => format!("hero_enters_building {}", building(b)),
        When::ArmyDefeated(a) => format!("army_defeated {}", army(a)),
        When::BuildingCaptured(b) => format!("building_captured {}", building(b)),
        When::BuildingLost(b) => format!("building_lost {}", building(b)),
        When::DialogChoice { dialog, choice } => format!("dialog_choice {dialog}.{choice}"),
        When::VarChanged(v) => format!("var_changed {v}"),
        When::ArmyArrives { army: a, at, building: b } => {
            let mut text = format!("army_arrives {}", army(a));
            if let Some((x, y)) = at {
                text += &format!(" [{x}, {y}]");
            }
            if let Some(b) = b {
                text += &format!(" in {}", building(b));
            }
            text
        }
        When::HeroMeetsArmy(a) => format!("hero_meets_army {}", army(a)),
        When::BattleRound { army: a, round } => format!("battle_round {} {round}", army(a)),
    }
}

/// Whether trigger moment `on` is raised `raised`: a cell inside an area, else the same moment.
// Kept for S3-D (trigger matching, variables and spells), not called yet.
#[allow(dead_code)]
pub(super) fn matches(on: &When, raised: &When) -> bool {
    match (on, raised) {
        (When::HeroEnters(p), When::HeroEnters(Place::Cell(x, y))) => place_has(p, *x, *y),
        (When::ArmyArrives { army, at, building }, When::ArmyArrives { army: raised, at: cell, building: raised_building }) => {
            army == raised && at.is_none_or(|p| Some(p) == *cell) && building.is_none_or(|b| Some(b) == *raised_building)
        }
        (When::BattleRound { army, round }, When::BattleRound { army: raised, round: at }) => army == raised && round == at,
        (a, b) => a == b,
    }
}

// Kept for S3-D (trigger matching, variables and spells), not called yet.
#[allow(dead_code)]
pub(super) fn place_has(p: &Place, x: i32, y: i32) -> bool {
    match *p {
        Place::Cell(a, b) => a == x && b == y,
        Place::Area(a, b, w, h) => x >= a && x < a + w && y >= b && y < b + h,
    }
}

// Kept for S3-D (trigger matching, variables and spells), not called yet.
#[allow(dead_code)]
pub(super) fn compare(v: i64, cmp: Cmp, n: i64) -> bool {
    match cmp {
        Cmp::Eq => v == n,
        Cmp::Ne => v != n,
        Cmp::Lt => v < n,
        Cmp::Le => v <= n,
        Cmp::Gt => v > n,
        Cmp::Ge => v >= n,
    }
}

// Kept for S3-D (trigger matching, variables and spells), not called yet.
#[allow(dead_code)]
pub(super) fn set_spell(slots: &mut [Option<SpellSlot>; SPELL_SLOTS], spell: u32, until: u64, now: u64) {
    if let Some(s) = slots.iter_mut().flatten().find(|s| s.spell == spell) {
        s.until = until;
        return;
    }
    if let Some(free) = slots.iter_mut().find(|s| s.as_ref().is_none_or(|x| x.until <= now)) {
        *free = Some(SpellSlot { spell, until });
    }
}

// Kept for S3-D (trigger matching, variables and spells), not called yet.
#[allow(dead_code)]
pub(super) fn has_spell(slots: &[Option<SpellSlot>; SPELL_SLOTS], spell: u32, now: u64) -> bool {
    slots.iter().flatten().any(|s| s.spell == spell && s.until > now)
}

pub(super) fn entity_holder(e: Entity) -> DtHolder {
    match e {
        Entity::Army(a) => DtHolder::Army(a),
        Entity::Building(b) => DtHolder::Building(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::check as pack_check;
    use crate::pack::files::Files;
    use crate::pack::resolve::NoScenario;

    /// A trigger with its place-free parts (the `placed` test builds its own from TOML).
    fn trig(id: &str, when: When, cond: Vec<Cond>, then: Vec<Act>) -> Trigger {
        Trigger { id: id.into(), when, cond, then, once: true, chance: 100 }
    }

    /// A unit type of the base game, by alias.
    fn unit(alias: &str) -> UnitId {
        UnitId(aliases::resolve(DtKind::Unit, alias).expect("alias"))
    }

    fn package(files: &[(&str, &str)]) -> Package {
        let mut f = Files::default();
        for (p, t) in files {
            f.insert(p, t.as_bytes());
        }
        Package::parse(f).0
    }

    #[test]
    fn a_toml_story_compiles_to_engine_ids() {
        let manifest = "id = \"demo\"\nversion = \"0.1.0\"\nformat = 1\ntitle = \"story.title\"\nauthor = \"Razdor\"\nlicense = \"MIT\"\n";
        let pkg = package(&[
            ("package.toml", manifest),
            ("texts/en.toml", "[story]\ntitle = \"Story\"\n\n[gate]\ntitle = \"The gate\"\ntext = \"Who goes there?\"\npay = \"Pay\"\n\n[named]\nivo = \"Ivo the Bold\"\n"),
            (
                "triggers/main.toml",
                "[vars]\ndread = 0\nheld = false\n\n[[trigger]]\nid = \"start\"\nwhen = { event = \"game_start\" }\nthen = [ { dialog = \"gate\" } ]\n\n[[trigger]]\nid = \"spawn\"\nwhen = { event = \"week_start\" }\nif = [ { var = \"dread\", op = \">=\", value = 1 } ]\nthen = [ { spawn_army = \"rebels\", at = [5, 5], faction = \"enemy\", troops = [\"dt:knight\"] } ]\n\n[[trigger]]\nid = \"win\"\nwhen = { event = \"army_defeated\", army = \"rebels\" }\nthen = [ { victory = true }, { give_gold = 5 } ]\n\n[[trigger]]\nid = \"take\"\nwhen = { event = \"dialog_choice\", dialog = \"gate\", choice = \"pay\" }\nthen = [ { set = \"dread\", value = 1 }, { give_unit = \"dt:knight\", named = \"ivo\" } ]\n",
            ),
            (
                "dialogs/gate.toml",
                "[[dialog]]\nid = \"gate\"\ntitle = \"gate.title\"\ntext = \"gate.text\"\nspeaker = \"dt:knight\"\npicture = \"pictures/gate.png\"\n\n[[dialog.choice]]\nid = \"pay\"\ntext = \"gate.pay\"\nthen = [ { give_gold = -10 } ]\n",
            ),
        ]);
        // The picture file is left out on purpose: its only error is D005 (missing), the rest is clean.
        let report = pack_check::check(&pkg);
        assert!(report.diagnostics.iter().all(|d| d.severity != crate::pack::Severity::Error || d.code.as_deref() == Some("D005")), "{}", report.to_text());
        let story = compile(&pkg, "en", "demo", &NoScenario, 9).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(story.dialogs[0].picture.as_deref(), Some("pictures/gate.png"));
        assert_eq!(story.triggers.len(), 4);
        assert_eq!(story.dialogs.len(), 1);
        assert_eq!(story.dialogs[0].speaker, Some(unit("knight")));
        assert_eq!(story.named, ["Ivo the Bold"], "the named character takes its text");
        assert_eq!(story.seed, 9);
        // The army «rebels» is the package's first spawned army: id 200.
        assert!(matches!(&story.triggers[2].when, When::ArmyDefeated(200)));
        assert!(matches!(&story.triggers[1].then[0], Act::Spawn { army: 200, .. }));
        // The named character is the first named one: id 200, and the trigger gives it to the hero.
        assert!(matches!(&story.triggers[3].then[1], Act::GiveUnit(_, 200)));
        // Playing the story (the dialog shown, the choice's gold, the named unit joining) needs
        // the Game's story runtime, which is not on this branch yet: it is tested with that step.
    }

    #[test]
    fn a_story_with_an_unknown_name_does_not_compile() {
        let manifest = "id = \"demo\"\nversion = \"0.1.0\"\nformat = 1\ntitle = \"story.title\"\nauthor = \"Razdor\"\nlicense = \"MIT\"\n";
        let pkg = package(&[
            ("package.toml", manifest),
            ("texts/en.toml", "[story]\ntitle = \"Story\"\n"),
            ("triggers/main.toml", "[[trigger]]\nid = \"t\"\nwhen = { event = \"army_defeated\", army = \"ghost\" }\nthen = [ { give_gold = 1 } ]\n"),
        ]);
        let errs = compile(&pkg, "en", "demo", &NoScenario, 1).unwrap_err();
        assert!(errs.iter().any(|e| e.text().contains("no army `ghost`") && e.text().contains("triggers/main.toml:")), "{errs:?}");
    }

    #[test]
    fn the_triggers_with_a_place_are_listed_for_their_map() {
        let manifest = "id = \"demo\"\nversion = \"0.1.0\"\nformat = 1\ntitle = \"story.title\"\nauthor = \"Razdor\"\nlicense = \"MIT\"\n";
        let pkg = package(&[
            ("package.toml", manifest),
            ("texts/en.toml", "[story]\ntitle = \"Story\"\n"),
            (
                "triggers/main.toml",
                "[[trigger]]\nid = \"spawn\"\nwhen = { event = \"game_start\" }\nthen = [ { spawn_army = \"rebels\", at = [5, 5], faction = \"enemy\", troops = [\"dt:knight\"] } ]\n\n\
                 [[trigger]]\nid = \"cell\"\nonce = true\nwhen = { event = \"hero_enters\", at = [3, 4] }\nthen = [ { give_gold = 1 } ]\n\n\
                 [[trigger]]\nid = \"area\"\nonce = false\nwhen = { event = \"hero_enters\", at = [10, 5, 4, 3] }\nthen = [ { give_gold = 1 } ]\n\n\
                 [[trigger]]\nid = \"arrive\"\nwhen = { event = \"army_arrives\", army = \"rebels\", at = [6, 6] }\nthen = [ { give_gold = 1 } ]\n\n\
                 [[trigger]]\nid = \"nowhere\"\nwhen = { event = \"army_arrives\", army = \"rebels\" }\nthen = [ { give_gold = 1 } ]\n\n\
                 [[trigger]]\nid = \"meet\"\nwhen = { event = \"hero_meets_army\", army = \"rebels\" }\nthen = [ { give_gold = 1 } ]\n\n\
                 [[trigger]]\nid = \"elsewhere\"\nmap = \"two\"\nwhen = { event = \"hero_enters\", at = [1, 1] }\nthen = [ { give_gold = 1 } ]\n",
            ),
        ]);
        let story = compile(&pkg, "en", "one", &NoScenario, 1).unwrap_or_else(|e| panic!("{e:?}"));
        let fired: BTreeSet<String> = ["cell", "area"].iter().map(|s| s.to_string()).collect();
        let placed = story.placed(&fired);
        let got: Vec<(&str, &str, Spot, Option<ArmyId>, bool)> = placed.iter().map(|p| (p.id.as_str(), p.kind, p.spot, p.army, p.fired)).collect();
        assert_eq!(
            got,
            vec![
                ("cell", "hero_enters", Spot::Place(Place::Cell(3, 4)), None, true),
                ("area", "hero_enters", Spot::Place(Place::Area(10, 5, 4, 3)), None, false),
                ("arrive", "army_arrives", Spot::Place(Place::Cell(6, 6)), Some(200), false),
                ("meet", "hero_meets_army", Spot::Army(200), Some(200), false),
            ],
            "the spawn, the cell-less arrival and the other map's trigger are left out; a `once` one that ran is fired"
        );
        // Buildings: a building trigger has its place, and a non-`once` one is never fired.
        let mut bld = trig("bld", When::HeroEntersBuilding(7), vec![], vec![]);
        bld.once = false;
        let captured = trig("taken", When::BuildingCaptured(8), vec![], vec![]);
        let lost = trig("lost", When::BuildingLost(9), vec![], vec![]);
        let by_id = Story { triggers: vec![bld, captured, lost], ..Story::default() };
        let fired: BTreeSet<String> = ["bld", "taken"].iter().map(|s| s.to_string()).collect();
        let placed = by_id.placed(&fired);
        let spots: Vec<(&str, Spot, bool)> = placed.iter().map(|p| (p.id.as_str(), p.spot, p.fired)).collect();
        assert_eq!(spots, vec![("bld", Spot::Building(7), false), ("taken", Spot::Building(8), true), ("lost", Spot::Building(9), false)]);
    }

    #[test]
    fn a_trigger_scoped_to_a_map_compiles_only_on_that_map() {
        let manifest = "id = \"demo\"\nversion = \"0.1.0\"\nformat = 1\ntitle = \"story.title\"\nauthor = \"Razdor\"\nlicense = \"MIT\"\n";
        let pkg = package(&[
            ("package.toml", manifest),
            ("texts/en.toml", "[story]\ntitle = \"Story\"\n"),
            (
                "triggers/main.toml",
                "[[trigger]]\nid = \"here\"\nmap = \"one\"\nwhen = { event = \"game_start\" }\nthen = [ { give_gold = 1 } ]\n\n[[trigger]]\nid = \"all\"\nwhen = { event = \"game_start\" }\nthen = [ { give_gold = 2 } ]\n",
            ),
        ]);
        let on_one = compile(&pkg, "en", "one", &NoScenario, 1).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(on_one.triggers.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["here", "all"]);
        let on_two = compile(&pkg, "en", "two", &NoScenario, 1).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(on_two.triggers.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["all"], "the other map's trigger is left out");
    }

    #[test]
    fn a_start_battle_with_lua_rules_is_refused_by_name() {
        let manifest = "id = \"demo\"\nversion = \"0.1.0\"\nformat = 1\ntitle = \"story.title\"\nauthor = \"Razdor\"\nlicense = \"MIT\"\n";
        let pkg = package(&[
            ("package.toml", manifest),
            ("texts/en.toml", "[story]\ntitle = \"Story\"\n"),
            ("triggers/main.toml", "[[trigger]]\nid = \"fight\"\nwhen = { event = \"game_start\" }\nthen = [ { start_battle = \"guard\", rules = \"lua:siege\" } ]\n"),
        ]);
        let errs = compile(&pkg, "en", "demo", &NoScenario, 1).unwrap_err();
        assert!(errs.iter().any(|e| e.code == "T005" && e.text().contains("start_battle with rules = \"lua:siege\"")), "{errs:?}");
    }

    #[test]
    fn a_start_battle_with_dt_rules_compiles() {
        let manifest = "id = \"demo\"\nversion = \"0.1.0\"\nformat = 1\ntitle = \"story.title\"\nauthor = \"Razdor\"\nlicense = \"MIT\"\n";
        let pkg = package(&[
            ("package.toml", manifest),
            ("texts/en.toml", "[story]\ntitle = \"Story\"\n"),
            ("triggers/main.toml", "[[trigger]]\nid = \"fight\"\nwhen = { event = \"game_start\" }\nthen = [ { spawn_army = \"guard\", at = [10, 10], faction = \"enemy\", model = 11, troops = [\"dt:militiaman\"] }, { start_battle = \"guard\", rules = \"dt\" } ]\n"),
        ]);
        let _ = compile(&pkg, "en", "demo", &NoScenario, 1).unwrap_or_else(|e| panic!("{e:?}"));
    }
}
