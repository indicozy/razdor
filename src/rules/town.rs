//! Building services: the tabs of a town, castle, fort, village or church window and what
//! each tab does (mechanics.md 1.6, 3.1, 4, 5.3): hiring, paid healing and resurrection,
//! garrisons, the market, the sanctuary (spell shop) and village tribute.
//!
//! Only the building the hero stands in can be used. There is no attitude test anywhere
//! (economy.md §7): an ill-disposed building trades, hires and heals, dearer at its market
//! (see `economy::relation_price`).

use super::clock::MINUTES_PER_DAY;
use super::content::{Content, ItemId, SpellDef};
use super::formation::Slot;
use super::game::{Event, Game, Price};
use super::units::Stats;
use super::world::{EventId, Location, LocationKind, Stationed};

/// A tab of a building window. "Exit" is the UI's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tab {
    /// Description, quests and rumours.
    MainHall,
    /// Hire, heal and (towns, churches) resurrect.
    Barracks,
    /// Leave or take troops (the player's castles and forts).
    Garrison,
    /// Razdor's deviation (the owner's request, not parity): the loot his own building's
    /// garrison could not wear, taken into the pack; shown only while it is not empty.
    Store,
    /// Buy and sell items.
    Market,
    /// Learn spells.
    Sanctuary,
    /// A village's tribute and its alternatives.
    Tribute,
    /// Not a tab: a shipyard opens the original's small ship window instead of the building
    /// window (0x4bbc84, 0x4d3ec0), with "Нанять корабль" (`rules::ships`) and "Отмена".
    Shipyard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceError {
    /// This building does not offer it (or is hostile, or the hero is on the road).
    NotHere,
    /// Not enough gold, or mana for units paid in mana.
    CannotAfford,
    NotWounded,
    NotDead,
    SquadFull,
    GarrisonFull,
    /// The hero cannot be left, dismissed or healed away from his army.
    Hero,
    /// A named character cannot be left in a garrison.
    Named,
    /// A fallen unit cannot be left in a garrison (Razdor's rule; the original takes it).
    Dead,
    /// An unpaid garrison unit costs this much gold to take back.
    Unpaid(i32),
    AlreadyKnown,
    /// The spell book holds exactly 15 spells, and the shop refuses a book of 15 (the original's
    /// test, 0x4ba078; see [`Game::spell_room`]).
    BookFull,
    NoSuchUnit,
    /// The hero's pack has no room (never in Razdor's growing pack; see `pack.rs`).
    PackFull,
    /// No store item at that place.
    NoSuchItem,
}

/// The tabs location `l` shows the player, in the original's order (economy.md §7,
/// 0x4bbc84), with no attitude test:
/// - every building with a window: the main hall;
/// - the hire tab ([`Location::hires`]), where healing and (towns, churches) resurrection
///   live too;
/// - the player's castles and forts: the garrison;
/// - a building with goods (only towns, markets and churches keep them): the market; with
///   spells: the sanctuary;
/// - villages: the tribute.
///
/// A shipyard has no building window: only [`Tab::Shipyard`], the original's ship window,
/// whatever its attitude, owner, barracks, goods or spells (0x4bbc84 opens it for every
/// type-9 building and tests neither attitude nor owner). Bridges, the obelisk, the demo's
/// camps and a garrison still to be beaten have none.
pub fn tabs(l: &Location, c: &Content) -> Vec<Tab> {
    if l.kind.is_bridge() || matches!(l.kind, LocationKind::Obelisk | LocationKind::Camp) || l.defended() {
        return Vec::new();
    }
    if l.kind == LocationKind::Shipyard {
        return vec![Tab::Shipyard];
    }
    let mut tabs = vec![Tab::MainHall];
    if l.hires(c) {
        tabs.push(Tab::Barracks);
    }
    if l.takes_garrison() {
        tabs.push(Tab::Garrison);
    }
    // Razdor's deviation (the owner's request, the experimental «Склад в своих зданиях»): the
    // store of his own building, shown only while it holds loot. Off, the original's rule: the
    // owner never takes items out of his building.
    if c.experimental.building_store && l.owned() && !l.treasure.is_empty() {
        tabs.push(Tab::Store);
    }
    if l.shop.is_some() {
        tabs.push(Tab::Market);
    }
    if !l.spells.is_empty() {
        tabs.push(Tab::Sanctuary);
    }
    if l.kind == LocationKind::Village {
        tabs.push(Tab::Tribute);
    }
    tabs
}

/// The tab a building window opens on: a village's tribute, a shipyard's ship window, else
/// the main hall.
pub fn first_tab(l: &Location, c: &Content) -> Option<Tab> {
    let t = tabs(l, c);
    t.iter().copied().find(|&t| matches!(t, Tab::Tribute | Tab::Shipyard)).or_else(|| t.first().copied())
}

impl Game {
    fn here(&self) -> Option<&Location> {
        self.location.map(|l| &self.world.locations[l])
    }

    /// Tabs of the building the hero stands in: none in a shipyard while he is at sea (the
    /// original opens nothing there, 0x4bbc84).
    pub fn tabs_here(&self) -> Vec<Tab> {
        match self.here() {
            Some(l) if l.kind == LocationKind::Shipyard && self.aboard() => Vec::new(),
            Some(l) => tabs(l, &self.content),
            None => Vec::new(),
        }
    }

    /// The window building `l` opens for the hero, by its first tab ([`first_tab`]): none
    /// for a shipyard while he is at sea (0x4bbc84 tests the at-sea flag there and opens
    /// nothing; on land it opens the ship window).
    pub fn window_at(&self, l: usize) -> Option<Tab> {
        let loc = &self.world.locations[l];
        if loc.kind == LocationKind::Shipyard && self.aboard() {
            return None;
        }
        first_tab(loc, &self.content)
    }

    fn offers(&self, tab: Tab) -> bool {
        self.tabs_here().contains(&tab)
    }

    /// Quests and rumours listed in the main hall here (see [`World::local_events`]).
    ///
    /// [`World::local_events`]: super::world::World::local_events
    pub fn local_events(&self) -> Vec<EventId> {
        self.location.map_or_else(Vec::new, |l| self.world.local_events(l))
    }

    /// Paid healing is possible here: wherever the hire tab is shown.
    pub fn heals_here(&self) -> bool {
        self.offers(Tab::Barracks)
    }

    /// Resurrection is possible here: the hire tab of a town or church.
    pub fn resurrects_here(&self) -> bool {
        self.offers(Tab::Barracks) && self.here().is_some_and(|l| matches!(l.kind, LocationKind::Town | LocationKind::Church))
    }

    /// Whether the heal or raise button of squad member `i` is enabled: its price against
    /// the currency it is paid in. Razdor fixes the original's bug (0xc260c5): its heal
    /// button compared even an elemental's price, paid in mana, with the gold.
    pub fn can_pay_service(&self, price: Price) -> bool {
        match price.currency {
            super::game::Currency::Gold => self.gold >= price.amount,
            super::game::Currency::Mana => self.mana >= price.amount,
        }
    }

    /// Pays a heal or a resurrection in `price`'s currency, clamped at 0 (0x4ab150).
    fn pay_service(&mut self, price: Price) {
        match price.currency {
            super::game::Currency::Gold => self.gold = (self.gold - price.amount).max(0),
            super::game::Currency::Mana => self.mana = (self.mana - price.amount).max(0),
        }
    }

    /// Heals squad member `i` to full HP for [`Game::heal_price`], paid at once. No game
    /// time passes (the exe uses `HealingTime` only for AI armies). The returned events are
    /// always empty; the signature keeps room for a timed service.
    pub fn heal(&mut self, i: usize) -> Result<Vec<Event>, ServiceError> {
        let _rec = crate::rules::recording::actions::scope(self, || crate::rules::recording::actions::PlayerAction::Heal { unit: i as u32 });
        if !self.heals_here() {
            return Err(ServiceError::NotHere);
        }
        let u = self.squad.get(i).ok_or(ServiceError::NoSuchUnit)?;
        if !u.alive() {
            return Err(ServiceError::NotWounded);
        }
        let price = self.heal_price(i).ok_or(ServiceError::NotWounded)?;
        if !self.can_pay_service(price) {
            return Err(ServiceError::CannotAfford);
        }
        self.pay_service(price);
        let c = self.content.clone();
        self.squad[i].heal_full(&c);
        self.scan_on_close = true;
        Ok(Vec::new())
    }

    /// Raises the corpse of squad member `i` in a town or church for
    /// [`Game::resurrect_price`], with no time limit (`MaxTimeResurection` is the AI's). It
    /// comes back at once with full HP, marked paid (its last pay unchanged).
    pub fn resurrect(&mut self, i: usize) -> Result<Vec<Event>, ServiceError> {
        let _rec = crate::rules::recording::actions::scope(self, || crate::rules::recording::actions::PlayerAction::Resurrect { unit: i as u32 });
        if !self.resurrects_here() {
            return Err(ServiceError::NotHere);
        }
        let u = self.squad.get(i).ok_or(ServiceError::NoSuchUnit)?;
        if u.alive() {
            return Err(ServiceError::NotDead);
        }
        let price = self.resurrect_price(i).ok_or(ServiceError::NotDead)?;
        if !self.can_pay_service(price) {
            return Err(ServiceError::CannotAfford);
        }
        self.pay_service(price);
        let c = self.content.clone();
        let u = &mut self.squad[i];
        u.died_at = None;
        u.unpaid = false;
        u.heal_full(&c);
        self.scan_on_close = true;
        Ok(Vec::new())
    }

    /// The player's troops in the garrison here.
    pub fn garrison_here(&self) -> &[Stationed] {
        match self.here() {
            Some(l) if l.takes_garrison() => &l.stationed,
            _ => &[],
        }
    }

    /// The defence the building here adds to its garrison's defences (the garrison record's
    /// +0x378c, its `ExtraDefense`): what the original's garrison cards add (0x49462c).
    pub fn garrison_defence_here(&self) -> i32 {
        self.here().filter(|l| l.takes_garrison()).map_or(0, |l| l.garrison_defence)
    }

    /// Opens the garrison tab here (0x4ba854 tab 2): every unit of the hero's army is
    /// stamped with now, and the paid mark of every garrison unit is set, the only place it
    /// is: paid when last paid less than 1441 minutes ago, or when 1440 minutes or more
    /// passed since its stamp (units placed at map load have none, so they are always paid).
    /// A unit put into the garrison during the visit keeps the mark it had in the army.
    pub fn open_garrison(&mut self) {
        let _rec = crate::rules::recording::actions::scope(self, || crate::rules::recording::actions::PlayerAction::OpenGarrison);
        let Some(l) = self.location.filter(|_| self.offers(Tab::Garrison)) else { return };
        let now = self.clock.total_minutes() as u64;
        for u in self.squad.iter_mut() {
            u.seen = now;
        }
        for s in self.world.locations[l].stationed.iter_mut() {
            let u = &mut s.unit;
            u.unpaid = !(now.saturating_sub(u.last_paid) < MINUTES_PER_DAY + 1 || now.saturating_sub(u.seen) >= MINUTES_PER_DAY);
        }
    }

    /// The free cell for a unit of `row` that wants `cell` in a formation of `units`: that cell
    /// when the formation has it and it is free, else the first free one of the row. The
    /// original has 12 fixed places (0x4c6f50), so a cell off the grid is never kept: that
    /// would draw the unit past the grid's edge.
    fn free_cell(units: &[Slot], f: super::formation::Formation, want: Slot, row: super::formation::Row) -> Option<Slot> {
        if units.len() >= f.capacity() {
            return None;
        }
        if f.contains(want) && !units.contains(&want) { Some(want) } else { f.free_slot(units, row) }
    }

    /// Leaves squad member `i` in the garrison of the castle or fort here, at `cell` (an empty
    /// one; `None`: its own or the first free). The hero and named units are refused
    /// (0x4c6f50). A fallen unit is taken too (the original's rule, economy.md §2), unless the
    /// experimental «Мёртвых не оставлять в гарнизоне» (`no_corpse_garrison`) refuses it. The
    /// whole record moves, paid mark and last pay included; a garrison is never paid, and it heals
    /// `GarrisonAutoHeal`% every midnight (a corpse does not heal).
    pub fn leave_in_garrison(&mut self, i: usize, cell: Option<Slot>) -> Result<(), ServiceError> {
        let _rec = crate::rules::recording::actions::scope(self, || crate::rules::recording::actions::PlayerAction::LeaveInGarrison { unit: i as u32, cell });
        if !self.offers(Tab::Garrison) {
            return Err(ServiceError::NotHere);
        }
        if i == 0 {
            return Err(ServiceError::Hero);
        }
        let u = self.squad.get(i).ok_or(ServiceError::NoSuchUnit)?;
        if u.named > 0 {
            return Err(ServiceError::Named);
        }
        // Original behaviour (0x4c6f50): a fallen unit goes into a garrison, corpses move both ways.
        // Razdor's switch `no_corpse_garrison` (a player's report) refuses them.
        if self.content.experimental.no_corpse_garrison && !u.alive() {
            return Err(ServiceError::Dead);
        }
        let l = self.location.ok_or(ServiceError::NotHere)?;
        let taken: Vec<Slot> = self.world.locations[l].stationed.iter().map(|s| s.unit.slot).collect();
        let row = Stats::of_level(&self.content, u.def, u.level).preferred_row();
        let slot = Self::free_cell(&taken, self.content.formation, cell.unwrap_or(u.slot), row).ok_or(ServiceError::GarrisonFull)?;
        let mut unit = self.squad.remove(i);
        unit.slot = slot;
        self.world.locations[l].stationed.push(Stationed { unit });
        Ok(())
    }

    /// The store here (Razdor's deviation, the owner's request): the loot of his own building
    /// its garrison could not wear, `Location::treasure`, while the store tab is offered; else
    /// nothing.
    pub fn store_here(&self) -> &[ItemId] {
        match self.here() {
            Some(l) if self.offers(Tab::Store) => &l.treasure,
            _ => &[],
        }
    }

    /// Takes store item `index` of the building here into the hero's pack (Razdor's deviation,
    /// the owner's request, the experimental «Склад в своих зданиях»). The original never lets the
    /// owner take items out of his own building: only a hero who beats its garrison loots the
    /// record (0x4c50ec). Taking only: nothing goes in. Refused unless the switch is on, the
    /// building is his and the hero stands in it (`offers`, which the switch gates through `tabs`).
    pub fn take_from_store(&mut self, index: usize) -> Result<ItemId, ServiceError> {
        let _rec = crate::rules::recording::actions::scope(self, || crate::rules::recording::actions::PlayerAction::TakeFromStore { index: index as u32 });
        if !self.offers(Tab::Store) {
            return Err(ServiceError::NotHere);
        }
        let l = self.location.ok_or(ServiceError::NotHere)?;
        let item = *self.world.locations[l].treasure.get(index).ok_or(ServiceError::NoSuchItem)?;
        if self.pack.is_full() {
            return Err(ServiceError::PackFull);
        }
        self.world.locations[l].treasure.remove(index);
        self.pack.add(item);
        self.chronicle_artefact(item, false);
        Ok(item)
    }

    /// What taking garrison unit `j` into an empty cell of the army costs: nothing when it
    /// is paid, else one day's kind-1 wage of its type (0x4acff4).
    pub fn garrison_price(&self, j: usize) -> Option<i32> {
        let u = &self.garrison_here().get(j)?.unit;
        Some(if u.unpaid { self.content.wage(u.def) } else { 0 })
    }

    /// Takes garrison unit `j` of the castle or fort here into an empty cell of the army
    /// (`None`: its own or the first free; the army must have room). A paid unit comes free,
    /// its last pay now; an unpaid one only with `pay`, for [`Game::garrison_price`], asked
    /// only when that is strictly below the gold, and it comes paid with its last pay now.
    pub fn take_from_garrison(&mut self, j: usize, cell: Option<Slot>, pay: bool) -> Result<(), ServiceError> {
        let _rec = crate::rules::recording::actions::scope(self, || crate::rules::recording::actions::PlayerAction::TakeFromGarrison { j: j as u32, cell, pay });
        if !self.offers(Tab::Garrison) {
            return Err(ServiceError::NotHere);
        }
        let l = self.location.ok_or(ServiceError::NotHere)?;
        let price = self.garrison_price(j).ok_or(ServiceError::NoSuchUnit)?;
        if price > 0 && !pay {
            return Err(ServiceError::Unpaid(price));
        }
        if price > 0 && price >= self.gold {
            return Err(ServiceError::CannotAfford);
        }
        if self.squad.len() >= self.max_squad() {
            return Err(ServiceError::SquadFull);
        }
        let s = &self.world.locations[l].stationed[j];
        let taken: Vec<Slot> = self.squad.iter().map(|u| u.slot).collect();
        let row = Stats::of_level(&self.content, s.unit.def, s.unit.level).preferred_row();
        let slot = Self::free_cell(&taken, self.content.formation, cell.unwrap_or(s.unit.slot), row).ok_or(ServiceError::SquadFull)?;
        let mut unit = self.world.locations[l].stationed.remove(j).unit;
        unit.slot = slot;
        if price > 0 {
            self.gold -= price;
            unit.unpaid = false;
        }
        unit.last_paid = self.clock.total_minutes() as u64;
        self.squad.push(unit);
        Ok(())
    }

    /// Swaps squad member `i` with garrison unit `j` (0x4c653c, 0x4c6f50): the two records
    /// change places, each taking the other's cell, with no price and no question, so an
    /// unpaid garrison unit comes in unpaid; it is also the only way into a full army. The
    /// army's unit must not be the hero or a named unit. A fallen one is refused only behind the
    /// experimental `no_corpse_garrison` (as for [`Game::leave_in_garrison`]; the original moves
    /// corpses both ways, 0x4c653c). Only when the garrison unit was
    /// selected first does it get its last pay now, and only if it is paid (the original's
    /// two click handlers differ).
    pub fn swap_with_garrison(&mut self, i: usize, j: usize, garrison_first: bool) -> Result<(), ServiceError> {
        let _rec = crate::rules::recording::actions::scope(self, || crate::rules::recording::actions::PlayerAction::SwapWithGarrison { i: i as u32, j: j as u32, garrison_first });
        if !self.offers(Tab::Garrison) {
            return Err(ServiceError::NotHere);
        }
        let l = self.location.ok_or(ServiceError::NotHere)?;
        if i == 0 {
            return Err(ServiceError::Hero);
        }
        let u = self.squad.get(i).ok_or(ServiceError::NoSuchUnit)?;
        if u.named > 0 {
            return Err(ServiceError::Named);
        }
        // Original behaviour (0x4c653c, 0x4c6f50): corpses move both ways. Razdor's switch
        // `no_corpse_garrison` refuses them.
        if self.content.experimental.no_corpse_garrison && !u.alive() {
            return Err(ServiceError::Dead);
        }
        let g = &mut self.world.locations[l].stationed;
        if j >= g.len() {
            return Err(ServiceError::NoSuchUnit);
        }
        let (army_cell, guard_cell) = (self.squad[i].slot, g[j].unit.slot);
        std::mem::swap(&mut self.squad[i], &mut g[j].unit);
        self.squad[i].slot = army_cell;
        g[j].unit.slot = guard_cell;
        if garrison_first && !self.squad[i].unpaid {
            self.squad[i].last_paid = self.clock.total_minutes() as u64;
        }
        Ok(())
    }

    /// Moves garrison unit `j` to `cell` of the garrison here, swapping with a unit there
    /// (only the formation changes).
    pub fn move_guard(&mut self, j: usize, cell: Slot) -> bool {
        let _rec = crate::rules::recording::actions::scope(self, || crate::rules::recording::actions::PlayerAction::MoveGuard { j: j as u32, cell });
        let Some(l) = self.location.filter(|_| self.offers(Tab::Garrison)) else { return false };
        let g = &mut self.world.locations[l].stationed;
        if j >= g.len() || !self.content.formation.slots().any(|s| s == cell) {
            return false;
        }
        let from = g[j].unit.slot;
        if let Some(other) = g.iter().position(|s| s.unit.slot == cell) {
            g[other].unit.slot = from;
        }
        g[j].unit.slot = cell;
        true
    }

    /// Spells the sanctuary here teaches.
    pub fn spells_here(&self) -> Vec<&SpellDef> {
        if !self.offers(Tab::Sanctuary) {
            return Vec::new();
        }
        let l = self.here().expect("offers a sanctuary");
        l.spells.iter().filter_map(|&id| self.content.spells.iter().find(|s| s.id == id as u32)).collect()
    }

    pub fn knows_spell(&self, id: u32) -> bool {
        self.spells.iter().any(|&s| s as u32 == id)
    }

    /// Learns spell `id` in the sanctuary here for its `CostGold`; it goes into the hero's
    /// book, to be cast on the map (`rules::magic`).
    pub fn learn_spell(&mut self, id: u32) -> Result<(), ServiceError> {
        let _rec = crate::rules::recording::actions::scope(self, || crate::rules::recording::actions::PlayerAction::LearnSpell { id });
        let spell = self.spells_here().into_iter().find(|s| s.id == id).ok_or(ServiceError::NotHere)?;
        // Exactly `CostGold`, a negative one too (it then pays the hero).
        let price = Price::gold(spell.cost_gold);
        // The shop's tests in its order (0x4ba078): known, then room, then gold.
        if self.knows_spell(id) {
            return Err(ServiceError::AlreadyKnown);
        }
        if !self.spell_room() {
            return Err(ServiceError::BookFull);
        }
        if !self.can_afford(price) {
            return Err(ServiceError::CannotAfford);
        }
        self.spend(price);
        self.spells.push(id as u16);
        self.chronicle_spell(id);
        Ok(())
    }

    /// Whether the shop sells into the book (the buy button and [`Game::learn_spell`]). The
    /// original refuses exactly when the book holds 15 spells (0x4ba078), so a book of 16 or more
    /// (an event taught past 15) buys again: the original's bug, kept as original behaviour. The
    /// experimental «Без предела книги заклинаний» (`unlimited_spells`, Razdor's rule) has no room
    /// test at all.
    pub fn spell_room(&self) -> bool {
        self.content.experimental.unlimited_spells || self.spells.len() != super::magic::BOOK_PAGE
    }

    /// Sends squad member `i` away (the army screen's "dismiss"), or buries a corpse: the
    /// same action (0x4b1778). Only the hero is refused; named and event units go too. No
    /// refund, no cost, and its worn items are lost with it: the original's Army_RemoveUnit
    /// moves nothing to the pack.
    pub fn dismiss(&mut self, i: usize) -> Result<(), ServiceError> {
        let _rec = crate::rules::recording::actions::scope(self, || crate::rules::recording::actions::PlayerAction::Dismiss { i: i as u32 });
        if i == 0 {
            return Err(ServiceError::Hero);
        }
        if i >= self.squad.len() {
            return Err(ServiceError::NoSuchUnit);
        }
        let (unit, alive) = (self.squad[i].def, self.squad[i].alive());
        self.squad.remove(i);
        if alive {
            self.chronicle_dismissed(unit);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::dt::dtm::{BuildingType, RecruitSlot, Scenario};
    use crate::rules::game::Tribute;
    use crate::rules::battle::{Battle, Team};
    use crate::rules::content::testkit as ck;
    use crate::rules::content::{ArtefactType, Bonus, Content, HeroClass, ItemId, MagicDirection, MagicSchool, Nature, UnitDef, UnitId};
    use crate::rules::game::{BattleResult, Currency, DayReport, Foe, Game};
    use crate::rules::world::testkit::{army, building, hero, scenario, troop};
    use crate::rules::world::Owner;

    /// Units: 1–3 heroes; 4 militia (cost 50); 5 archer (cost 90); 6 priest (cost 60,
    /// Surrender 20); 7 merchant (cost 100, Merchant); 8 golem (cost 80, Elemental); 9 bandit
    /// (cost 55, Rogue); 10 quartermaster (cost 100, AddPayment); 11 medic (cost 40,
    /// ArmyMedic). Items: 20 sword (100), 21 ring (40), 22 potion (60), 23 ring (300), 24 amulet
    /// (1000), 25 trinket (1), 135 furs (1000, goods). Spells 1 (200 gold, +30 hits), 2 (500
    /// gold), 3 (a 4-hour blessing, d-DefenceBlow +2).
    fn content() -> Content {
        let mut units = vec![
            ck::warrior(1, 20, 5),
            ck::mage(2, 10, MagicSchool::Elemental, MagicDirection::ToEnemy),
            ck::shooter(3, 15),
            UnitDef { cost: 50, hits: 40, ..ck::warrior(4, 10, 2) },
            UnitDef { cost: 90, ..ck::shooter(5, 8) },
            UnitDef { cost: 60, surrender: 20, ..ck::mage(6, 8, MagicSchool::Life, MagicDirection::ToAlly) },
            UnitDef { cost: 100, bonus: Some(Bonus::Merchant), ..ck::warrior(7, 5, 1) },
            UnitDef { cost: 80, nature: Nature::Elemental, ..ck::warrior(8, 12, 4) },
            UnitDef { cost: 55, nature: Nature::Rogue, ..ck::warrior(9, 9, 1) },
            UnitDef { cost: 100, bonus: Some(Bonus::AddPayment), ..ck::warrior(10, 5, 1) },
            UnitDef { cost: 40, bonus: Some(Bonus::ArmyMedic), ..ck::warrior(11, 5, 1) },
        ];
        for u in &mut units[..3] {
            u.cost = 0;
        }
        let item = |id, kind, cost| crate::rules::content::ArtefactDef { cost, ..ck::item(id, kind) };
        let items = vec![
            item(20, ArtefactType::BlowWeapon, 100),
            item(21, ArtefactType::Ring, 40),
            item(22, ArtefactType::Potion, 60),
            item(23, ArtefactType::Ring, 300),
            item(24, ArtefactType::Amulet, 1000),
            item(25, ArtefactType::Ring, 1),
            item(135, ArtefactType::Item, 1000),
        ];
        let heal = crate::rules::content::SpellDef { delta_fixed_hits: Some(30), ..ck::spell(1, 200) };
        let bless = crate::rules::content::SpellDef {
            delta_fixed_hits: None,
            time_work: Some(4),
            add: crate::rules::content::StatMods::from([(crate::rules::content::Stat::DefenceBlow, 2)]),
            ..ck::spell(3, 100)
        };
        let spells = vec![heal, ck::spell(2, 500), bless];
        Content::new(units, items, spells, Default::default(), crate::rules::formation::Formation::WIDE)
    }

    /// A 24×8 grass map; the knight starts at (2, 2) with 1000 gold and two militia.
    fn map() -> Scenario {
        let mut s = scenario(24, 8);
        s.header.heroes[0] = hero(2, 2, 1000, &[troop(4, 0, 2)]);
        s
    }

    fn start(s: &Scenario) -> Game {
        Game::from_scenario(Arc::new(content()), s, HeroClass::Knight)
    }

    fn town(kind: BuildingType, x: u16, y: u16, attitude: i8) -> crate::dt::dtm::Building {
        let mut b = building(kind, x, y, (1, 1));
        b.relations = [attitude, 0, 0, 0];
        b.faction = if attitude < 0 { 4 } else { 3 };
        b
    }

    /// [`town`] with a barracks slot (militia, none left): the hire tab, where healing is.
    fn hall(kind: BuildingType, x: u16, y: u16, attitude: i8) -> crate::dt::dtm::Building {
        let mut b = town(kind, x, y, attitude);
        b.barracks[0] = RecruitSlot { unit: 4, start_count: 0, max_count: 0 };
        b
    }

    /// A game standing in building 0 of `s`.
    fn inside(s: &Scenario) -> Game {
        let mut g = start(s);
        g.location = Some(0);
        g
    }

    #[test]
    fn tabs_follow_the_building_type() {
        let mut s = map();
        let mut t = town(BuildingType::Town, 5, 5, 1);
        t.barracks[0] = RecruitSlot { unit: 4, start_count: 2, max_count: 4 };
        t.random_artifacts_for_sale = 3;
        t.spells_for_sale[0] = 1;
        let mut castle = town(BuildingType::Castle, 8, 5, 3);
        castle.faction = 1;
        castle.owner_army = 0; // the owner byte makes it the player's
        let mut fort = town(BuildingType::Fort, 11, 5, -2);
        fort.barracks[2] = RecruitSlot { unit: 5, start_count: 1, max_count: 1 };
        fort.random_artifacts_for_sale = 4; // wiped at load: only towns, markets, churches sell
        let village = town(BuildingType::Village, 14, 5, 1);
        let mut church = town(BuildingType::Church, 17, 5, 1);
        church.spells_for_sale[0] = 2;
        let mut tavern = town(BuildingType::Tavern, 20, 5, 1);
        tavern.barracks[0] = RecruitSlot { unit: 4, start_count: 1, max_count: 1 };
        tavern.barracks[1] = RecruitSlot { unit: 9, start_count: 1, max_count: 1 };
        let mut market = town(BuildingType::Market, 22, 5, 1);
        market.random_artifacts_for_sale = 5;
        let mut hostile = town(BuildingType::Town, 5, 7, -2);
        hostile.random_artifacts_for_sale = 3;
        hostile.garrison[0] = troop(4, 0, 1);
        let bridge = town(BuildingType::StoneBridge, 3, 7, 1);
        let mut altar = town(BuildingType::Altar, 7, 7, 1);
        altar.barracks[0] = RecruitSlot { unit: 9, start_count: 1, max_count: 1 };
        altar.recruit_all_types = 1;
        altar.random_artifacts_for_sale = 2;
        let obelisk = town(BuildingType::Obelisk, 9, 7, 1);
        let mut yard = town(BuildingType::Shipyard, 11, 7, -2);
        yard.barracks[0] = RecruitSlot { unit: 9, start_count: 1, max_count: 1 };
        yard.recruit_all_types = 1;
        s.buildings = vec![t, castle, fort, village, church, tavern, market, hostile, bridge, altar, obelisk, yard];
        let g = start(&s);
        let c = g.content.clone();
        let tabs: Vec<Vec<Tab>> = g.world.locations.iter().map(|l| tabs(l, &c)).collect();
        use Tab::*;
        assert_eq!(tabs[0], [MainHall, Barracks, Market, Sanctuary]);
        assert_eq!(tabs[1], [MainHall, Garrison], "the player's castle: no barracks slot, no hire tab");
        assert_eq!(tabs[2], [MainHall, Barracks], "an ill-disposed fort still hires: no attitude test");
        assert_eq!(tabs[3], [MainHall, Tribute]);
        assert_eq!(tabs[4], [MainHall, Sanctuary]);
        assert_eq!(tabs[5], [MainHall], "a rogue in the barracks closes the hire tab");
        assert_eq!(tabs[6], [MainHall, Market]);
        assert_eq!(tabs[7], [MainHall, Market], "an ill-disposed town trades (its garrison is AI-only)");
        assert!(tabs[8].is_empty());
        assert_eq!(tabs[9], [MainHall, Barracks], "the all-types byte opens it; an altar keeps no goods");
        assert!(tabs[10].is_empty(), "the obelisk has no window");
        assert!(g.world.locations[11].hostile());
        assert_eq!(tabs[11], [Shipyard], "an ill-disposed shipyard opens its ship window, no attitude test, and nothing else even with a barracks slot (0x4bbc84)");
    }

    #[test]
    fn heal_costs_a_share_of_the_unit_cost_over_f_and_no_time() {
        let mut s = map();
        s.buildings = vec![hall(BuildingType::Town, 2, 2, 1)];
        let mut g = inside(&s);
        assert_eq!(g.difficulty(), 120, "no impossible difficulty");
        assert_eq!(g.heal_price(1), None, "unhurt");
        g.squad[1].hp = 10; // 30 of 40 missing: 30/40 × 50 × 50% × 100/120 = 15.6 → 16
        assert_eq!(g.heal_price(1), Some(Price::gold(16)));
        g.squad[2].hp = 39; // 0.52 → 1, and never below 1
        assert_eq!(g.heal_price(2), Some(Price::gold(1)));
        let (gold, t) = (g.gold, g.clock.total_minutes());
        assert_eq!(g.heal(1), Ok(Vec::new()));
        assert_eq!((g.squad[1].hp, g.gold), (40, gold - 16));
        assert_eq!(g.clock.total_minutes(), t, "no game time passes");
        assert_eq!(g.heal(1), Err(ServiceError::NotWounded));
        g.gold = 0;
        assert_eq!(g.heal(2), Err(ServiceError::CannotAfford));
        g.location = None;
        assert_eq!(g.heal(2), Err(ServiceError::NotHere));
    }

    #[test]
    fn healing_and_resurrection_take_no_time_even_before_noon() {
        let mut s = map();
        s.buildings = vec![hall(BuildingType::Church, 2, 2, 1)];
        let mut g = inside(&s);
        g.pass_time(2.5 * 60.0, &mut Vec::new()); // 09:00 -> 11:30
        g.squad[1].hp = 1;
        let t = g.clock.total_minutes();
        let events = g.heal(1).unwrap();
        assert!(events.is_empty() && g.clock.total_minutes() == t, "{events:?}");
    }

    #[test]
    fn no_healing_without_a_hire_tab() {
        let mut s = map();
        s.buildings = vec![town(BuildingType::Tavern, 6, 2, 1), town(BuildingType::Village, 9, 2, 1), hall(BuildingType::Church, 12, 2, -2)];
        let mut g = inside(&s);
        g.squad[1].hp = 1;
        for l in 0..2 {
            g.location = Some(l);
            assert_eq!(g.heal(1), Err(ServiceError::NotHere), "{l}");
        }
        g.location = Some(2);
        assert!(g.heal(1).is_ok(), "an ill-disposed church still heals");
    }

    fn bandit_army() -> crate::rules::world::Army {
        let mut s = map();
        s.armies = vec![army(1, 20, 6, -2, &[troop(9, 0, 1)])];
        start(&s).world.armies.remove(0)
    }

    /// Kills squad member `i` in a won battle against a one-bandit army.
    fn lose_unit_in_battle(g: &mut Game, i: usize) {
        g.world.armies.push(bandit_army());
        g.foe = Some(Foe::Army(g.world.armies.len() - 1));
        let mut b = g.start_battle();
        b.begin();
        for f in b.fighters.iter_mut() {
            if f.team == Team::Enemy || f.squad_index == Some(i) {
                f.hp = 0;
            }
        }
        assert!(matches!(g.resolve_battle(&b), BattleResult::Victory { lost: 1, .. }));
    }

    #[test]
    fn the_dead_stay_as_corpses_and_can_be_raised_in_a_town() {
        let mut s = map();
        s.buildings = vec![hall(BuildingType::Town, 2, 2, 1), hall(BuildingType::Castle, 6, 2, 2)];
        let mut g = inside(&s);
        g.squad[1].items[0] = Some(ItemId(20));
        lose_unit_in_battle(&mut g, 1);
        assert_eq!(g.squad.len(), 3, "the corpse stays in the army");
        let corpse = &g.squad[1];
        assert!(!corpse.alive() && corpse.died_at.is_some());
        assert!(corpse.items[0] == Some(ItemId(20)) && !g.pack.contains(ItemId(20)), "Razdor's: the corpse keeps its items");
        assert_eq!(g.heal_price(1), None);
        // Resurrection: Round(Cost × 300% × 100 / F) = 50 × 3 / 1.2.
        assert_eq!(g.resurrect_price(1), Some(Price::gold(125)));
        g.location = Some(1);
        assert_eq!(g.resurrect(1), Err(ServiceError::NotHere), "castles heal but do not resurrect");
        g.location = Some(0);
        let gold = g.gold;
        g.resurrect(1).unwrap();
        assert_eq!((g.squad[1].hp, g.squad[1].died_at, g.gold), (40, None, gold - 125));
        assert_eq!(g.resurrect(1), Err(ServiceError::NotDead));
        // Corpses do not fight, and the wage bill does not count them (0x4a184a).
        lose_unit_in_battle(&mut g, 2);
        assert_eq!((g.wage(2), g.daily_wages()), (0, 6));
        let b = g.start_battle();
        assert!(b.fighters.iter().all(|f| f.squad_index != Some(2)));
    }

    #[test]
    fn the_players_corpses_are_never_buried_and_raised_paid() {
        let mut s = map();
        s.buildings = vec![hall(BuildingType::Church, 2, 2, 1)];
        let mut g = inside(&s);
        g.mana = 1000;
        lose_unit_in_battle(&mut g, 1);
        g.squad[1].unpaid = true;
        // `MaxTimeResurection` is the AI's: a month later the body is still there.
        g.pass_time(30.0 * 24.0 * 60.0, &mut Vec::new());
        assert_eq!(g.squad.len(), 3);
        assert!(g.resurrect_price(1).is_some());
        let last_paid = g.squad[1].last_paid;
        g.gold = 1000;
        g.resurrect(1).unwrap();
        assert!(g.squad[1].alive() && !g.squad[1].unpaid, "raised and marked paid");
        assert_eq!(g.squad[1].last_paid, last_paid, "its last pay unchanged");
    }

    #[test]
    fn a_cost_of_2_mod_256_is_resurrected_for_gold() {
        let mut c = content();
        c.units.iter_mut().find(|u| u.id == 4).unwrap().cost = 2050; // as unit 56
        let mut s = map();
        s.buildings = vec![hall(BuildingType::Town, 2, 2, 1)];
        let mut g = Game::from_scenario(Arc::new(c), &s, HeroClass::Knight);
        g.location = Some(0);
        g.squad[1].hp = 0;
        // Round(2050 × 300% × 100 / 120) = 5125, in gold: the Community's bug read the Cost's
        // low byte (2) as "pay in mana".
        assert_eq!(g.resurrect_price(1), Some(Price { amount: 5125, currency: Currency::Gold }));
        (g.gold, g.mana) = (5000, 9000);
        assert_eq!(g.resurrect(1), Err(ServiceError::CannotAfford));
        g.gold = 6000;
        g.resurrect(1).unwrap();
        assert_eq!((g.gold, g.mana), (6000 - 5125, 9000));
    }

    #[test]
    fn barracks_stock_goes_down_and_regrows_by_chance() {
        let mut s = map();
        let mut t = town(BuildingType::Town, 2, 2, 1);
        t.barracks[0] = RecruitSlot { unit: 4, start_count: 1, max_count: 5 };
        t.barracks[1] = RecruitSlot { unit: 5, start_count: 0, max_count: 1 };
        s.buildings = vec![t];
        let mut g = inside(&s);
        assert_eq!(g.recruits_here(), vec![UnitId(4)], "no archers yet");
        g.hire(UnitId(4)).unwrap();
        assert_eq!(g.gold, 950);
        assert_eq!(g.hire(UnitId(4)), Err(crate::rules::game::HireError::NotOffered), "sold out");
        // MaxDayCountForNewUnit = 10: 5 militia gain one with chance 1/2 a day, an archer
        // (max 1) with 1/10.
        let day = 24.0 * 60.0;
        let (mut militia, mut archers) = (Vec::new(), Vec::new());
        g.pass_time(15.0 * 60.0, &mut Vec::new()); // the first midnight
        for _ in 0..60 {
            militia.push(g.world.locations[0].recruits[0].stock.unwrap());
            archers.push(g.world.locations[0].recruits[1].stock.unwrap());
            g.pass_time(day, &mut Vec::new());
        }
        assert!(militia.windows(2).all(|w| w[1] - w[0] <= 1 && w[1] >= w[0]), "one at a time: {militia:?}");
        let full = militia.iter().position(|&n| n == 5).expect("full in 60 days");
        assert!((4..30).contains(&full), "about 2 days a unit: {militia:?}");
        assert_eq!(*militia.last().unwrap(), 5, "capped at the maximum");
        assert_eq!(*archers.last().unwrap(), 1);
    }

    #[test]
    fn elementals_are_hired_healed_and_paid_in_mana() {
        let mut s = map();
        let mut t = town(BuildingType::Town, 2, 2, 1);
        t.barracks[0] = RecruitSlot { unit: 8, start_count: 3, max_count: 3 };
        t.recruit_all_types = 1; // an elemental is not of ordinary Nature
        s.buildings = vec![t];
        let mut g = inside(&s);
        assert_eq!(g.hire_price(UnitId(8)), Price { amount: 80, currency: Currency::Mana });
        assert_eq!(g.hire(UnitId(8)), Err(crate::rules::game::HireError::NotEnoughGold), "no mana");
        g.mana = 100;
        g.hire(UnitId(8)).unwrap();
        assert_eq!((g.mana, g.gold), (20, 1000));
        g.squad[3].hp = 25; // of 50: 1/2 × 80 × 50% × 100/120 = 16.7 → 17 mana
        assert_eq!(g.heal_price(3), Some(Price { amount: 17, currency: Currency::Mana }));
        // The heal is checked against the mana it is paid in (the original's bug compared it
        // with the gold).
        g.gold = 0;
        g.heal(3).unwrap();
        assert_eq!((g.mana, g.gold), (3, 0));
        g.gold = 1000;
        // Wage 80/2 × ½ = 20 mana a day.
        assert_eq!((g.daily_wages(), g.daily_mana_wages()), (12, 20));
    }

    #[test]
    fn noon_pays_recruits_whatever_their_nature_and_reports_the_nominal_income() {
        let mut s = map();
        s.header.heroes[0] = hero(2, 2, 100, &[troop(4, 0, 1), troop(9, 0, 1)]);
        let mut fort = town(BuildingType::Fort, 8, 2, 3);
        fort.faction = 1;
        fort.owner_army = 0; // the owner byte makes it the player's
        fort.gold_per_day = 40;
        fort.mana_per_day = 7;
        let mut village = town(BuildingType::Village, 12, 2, 1);
        village.gold_per_day = 500; // tribute, not income
        s.buildings = vec![fort, village];
        let mut g = start(&s);
        g.first_noon_today();
        // Militia 50/2 × ¼ = 6.25 → 6. The bandit (a rogue) is a recruit too: 55/2 × ½ = 13.75 → 14.
        assert_eq!((g.wage(0), g.wage(1), g.wage(2)), (0, 6, 14));
        assert_eq!(g.squad[0].wage_kind, crate::rules::content::WageKind::Leader);
        // The report shows the fort's 40 × F/100, but the noon pays its stock, which a fort
        // with no maximum never has, and no building pays mana.
        assert_eq!((g.daily_income(), g.daily_wages()), (48, 20));
        let mut events = Vec::new();
        g.pass_time(3.0 * 60.0, &mut events); // 09:00 -> 12:00
        let day = g.clock.day_index();
        let want = DayReport { day, income: 48, wages: 20, mana_wages: 0, unpaid: 0, deserted: vec![], gold: 100, mana_total: 0 };
        assert_eq!(events, vec![Event::NewDay(want)], "the gold before the payment");
        assert_eq!((g.gold, g.mana), (80, 0));
        assert_eq!(g.stored_income, 40, "the fort's nominal income, without F");
    }

    /// «Бесплатные юниты» (`ExperimentalRules::free_units`): the player's units ask no wages,
    /// gold or mana, in the bills, the cards and the noon report; the hire price is unchanged.
    #[test]
    fn free_units_ask_no_wages_in_gold_or_mana() {
        use crate::rules::content::ExperimentalRules;
        let mut s = map();
        s.header.heroes[0] = hero(2, 2, 100, &[troop(4, 0, 1), troop(8, 0, 1)]);
        let mut fort = town(BuildingType::Fort, 8, 2, 3);
        fort.faction = 1;
        fort.owner_army = 0;
        fort.gold_per_day = 40;
        fort.mana_per_day = 7;
        s.buildings = vec![fort];
        let mut classic = start(&s);
        classic.first_noon_today();
        assert!(classic.daily_wages() > 0 && classic.daily_mana_wages() > 0, "the classic rules pay both");
        let rules = ExperimentalRules { free_units: true, ..Default::default() };
        let mut free = Game::from_scenario(Arc::new(content().with_experimental(rules)), &s, HeroClass::Knight);
        free.first_noon_today();
        assert_eq!((free.daily_wages(), free.daily_mana_wages(), free.bills()), (0, 0, (0, 0)));
        assert_eq!((free.wage(1), free.wage(2)), (0, 0), "the cards read no wage");
        assert_eq!(free.hire_price(UnitId(4)), classic.hire_price(UnitId(4)), "hiring keeps its price");
        let mut events = Vec::new();
        free.pass_time(3.0 * 60.0, &mut events);
        assert!(events.iter().any(|e| matches!(e, Event::NewDay(r) if r.wages == 0 && r.mana_wages == 0 && r.unpaid == 0)), "the noon report asks nothing");
        assert!(!free.mana_short, "no elemental goes unpaid");
    }

    /// The beta's function 29 (0x48b20b8): the mark clears the mana-short flag at a noon with
    /// enough gold too, so a unit paid in mana is paid from an empty mana purse.
    #[test]
    fn the_free_pay_mark_pays_the_elementals_without_mana() {
        let mut s = map();
        s.header.heroes[0] = hero(2, 2, 100, &[troop(8, 0, 1)]);
        for marked in [false, true] {
            let mut g = start(&s);
            g.first_noon_today();
            (g.gold, g.mana, g.free_pay) = (1000, 0, marked);
            assert!(g.daily_mana_wages() > 0);
            g.pass_time(3.0 * 60.0, &mut Vec::new());
            assert_eq!(g.squad[1].unpaid, !marked);
            assert!(!g.mana_short);
        }
    }

    #[test]
    fn castles_and_forts_pay_their_grown_stock_and_towns_nothing() {
        let mut s = map();
        s.header.heroes[0] = hero(2, 2, 100, &[]);
        let mut fort = town(BuildingType::Fort, 8, 2, 3);
        (fort.faction, fort.gold_per_day, fort.gold_max, fort.mana_per_day, fort.mana_max) = (1, 30, 90, 5, 20);
        let mut t = town(BuildingType::Town, 12, 2, 3);
        (t.faction, t.gold_per_day, t.gold_max) = (1, 50, 100);
        (fort.owner_army, t.owner_army) = (0, 0); // the owner byte makes them the player's
        s.buildings = vec![fort, t];
        let mut g = start(&s);
        // Both start at 0 and grow from the first midnight, every building with a maximum.
        assert_eq!(g.world.locations[0].tribute_gold, 0);
        g.pass_time(15.0 * 60.0 + 1.0, &mut Vec::new()); // past midnight
        assert_eq!((g.world.locations[0].tribute_gold, g.world.locations[0].tribute_mana, g.world.locations[1].tribute_gold), (30, 5, 50));
        let mut events = Vec::new();
        g.pass_time(12.0 * 60.0, &mut events); // the first noon
        // The report: 30 + 50 nominal × 1.2; the pay: the fort's stock 30 × 1.2, the town nothing.
        assert!(matches!(&events[..], [Event::NewDay(DayReport { income: 96, gold: 100, .. })]), "{events:?}");
        assert_eq!((g.gold, g.mana), (136, 0), "no mana at noon");
        let l = &g.world.locations;
        assert_eq!((l[0].tribute_gold, l[0].tribute_mana, l[1].tribute_gold), (0, 5, 50));
    }

    #[test]
    fn unpaid_units_sit_out_and_desert_a_week_after_their_last_pay() {
        let mut s = map();
        s.header.heroes[0] = hero(2, 2, 0, &[troop(4, 0, 2)]);
        s.buildings = vec![town(BuildingType::Village, 12, 2, 1)];
        let mut g = start(&s);
        g.first_noon_today();
        g.squad[1].items[0] = Some(ItemId(21));
        let mut events = Vec::new();
        g.pass_time(3.0 * 60.0, &mut events);
        let Event::NewDay(r) = &events[0] else { panic!() };
        assert_eq!((r.wages, r.unpaid, r.gold), (12, 2, 0));
        assert!(g.squad[1].unpaid && g.squad[2].unpaid);
        let b = g.start_battle();
        assert_eq!(b.fighters.iter().filter(|f| f.team == Team::Player).count(), 1, "only the hero fights");
        // 6 gold for a bill of 12: the cheapest (the first of two equals) gets his back.
        g.gold = 6;
        events.clear();
        g.pass_time(24.0 * 60.0, &mut events);
        let Event::NewDay(r) = &events[0] else { panic!() };
        assert_eq!((r.wages, r.unpaid, r.gold, g.gold), (12, 1, 6, 0));
        assert!(g.squad[1].unpaid && !g.squad[2].unpaid);
        // MaxTimeNotUpkeep = 7 days since the last pay: the first militia (last paid at the
        // start, 09:00) leaves at the 8th noon, his ring with him (Army_RemoveUnit moves
        // nothing to the pack). The other was paid a day later.
        events.clear();
        g.pass_time(5.0 * 24.0 * 60.0, &mut events);
        assert_eq!(g.squad.len(), 3, "not yet");
        g.pass_time(24.0 * 60.0, &mut events);
        let deserted: Vec<UnitId> = events.iter().flat_map(|e| match e {
            Event::NewDay(r) => r.deserted.clone(),
            _ => vec![],
        }).collect();
        assert_eq!(deserted, vec![UnitId(4)]);
        assert_eq!(g.squad.len(), 2);
        assert!(!g.pack.contains(ItemId(21)));
    }

    #[test]
    fn a_short_noon_refunds_the_cheapest_and_keeps_the_dearest_paid() {
        let mut s = map();
        // Militia 6, archer 90/2 × ½ = 22.5 → 22, merchant 100/2 × ½ = 25.
        s.header.heroes[0] = hero(2, 2, 30, &[troop(4, 0, 1), troop(5, 0, 1), troop(7, 0, 1)]);
        let mut g = start(&s);
        g.first_noon_today();
        assert_eq!(g.daily_wages(), 53);
        let mut events = Vec::new();
        g.pass_time(3.0 * 60.0, &mut events);
        // 30 − 53 = −23: the militia's 6 back (−17), the archer's 22 back (+5): gold set to 0.
        // The report shows the bill and the gold before the payment.
        let Event::NewDay(r) = &events[0] else { panic!() };
        assert_eq!((r.wages, r.unpaid, r.gold, g.gold), (53, 2, 30, 0));
        assert!(g.squad[1].unpaid && g.squad[2].unpaid && !g.squad[3].unpaid);
    }

    #[test]
    fn the_refunds_are_full_wages_corpses_included_never_elementals() {
        let mut s = map();
        // Golem (an elemental, 20 mana), quartermaster 25 (Rear Service), archer 22, militia 6.
        s.header.heroes[0] = hero(2, 2, 0, &[troop(8, 0, 1), troop(10, 0, 1), troop(5, 0, 1), troop(4, 0, 1)]);
        let mut g = start(&s);
        g.content = std::sync::Arc::new(g.content.with_experimental(crate::rules::content::ExperimentalRules { rear_service_flat: true, ..Default::default() }));
        g.first_noon_today();
        g.mana = 100;
        g.squad[4].hp = 0; // the militia is a corpse: not billed
        g.gold = 10;
        // The shown bill is the one Rear Service cuts: 47 × 178 div 256.
        assert_eq!(g.daily_wages(), 47 * 178 / 256);
        // Rear Service is always × 178 div 256 (the patch author's intended rule, 2026-10-20): 47 × 178 div
        // 256 = 32 is deducted, 10 − 32 = −22. The corpse's 6 comes back first (−16), then the
        // archer's 22 (+6): enough.
        g.pass_time(3.0 * 60.0, &mut Vec::new());
        assert_eq!(g.gold, 0);
        assert_eq!(g.squad.iter().map(|u| u.unpaid).collect::<Vec<_>>(), [false, false, false, true, true]);
        assert_eq!(g.mana, 80, "the golem is paid in mana");
        // 0 − 32: the corpse (6), the archer (22), then the quartermaster (25): the golem is never
        // refunded.
        g.pass_time(24.0 * 60.0, &mut Vec::new());
        assert_eq!(g.squad.iter().map(|u| u.unpaid).collect::<Vec<_>>(), [false, false, true, true, true]);
    }

    #[test]
    fn with_no_mana_the_elementals_go_unpaid_and_everyone_else_is_paid() {
        let mut s = map();
        // Golem (an elemental, 20 mana) and two militia.
        s.header.heroes[0] = hero(2, 2, 0, &[troop(8, 0, 1), troop(4, 0, 2)]);
        let mut g = start(&s);
        g.first_noon_today();
        // A short noon: the militia refunded and unpaid.
        g.pass_time(3.0 * 60.0, &mut Vec::new());
        assert!(g.squad[2].unpaid && g.squad[3].unpaid);
        // Enough gold, but no mana: the golem goes unpaid, the militia are paid again and the
        // flag is cleared. The original's bug (0xc25f7d) left every other unit's old mark,
        // so the militia stayed unpaid though their wages were paid, and the flag stayed up.
        g.mana = 0;
        g.gold = 100;
        g.pass_time(24.0 * 60.0, &mut Vec::new());
        assert!(!g.mana_short);
        assert_eq!(g.squad.iter().map(|u| u.unpaid).collect::<Vec<_>>(), [false, true, false, false]);
        let now = g.clock.total_minutes() as u64;
        assert!(g.squad.iter().all(|u| u.last_paid + 60 > now), "paid now, so nobody deserts");
        // With mana an enough-gold noon pays everyone.
        g.mana = 100;
        g.gold = 100;
        g.pass_time(24.0 * 60.0, &mut Vec::new());
        assert!(!g.mana_short && g.squad.iter().all(|u| !u.unpaid));
    }

    #[test]
    fn event_units_and_the_hero_are_free_and_garrisons_are_never_paid() {
        let mut s = map();
        let mut castle = town(BuildingType::Castle, 2, 2, 3);
        castle.faction = 1;
        castle.owner_army = 0; // the owner byte makes it the player's
        s.buildings = vec![castle];
        let mut g = inside(&s);
        g.squad[2].wage_kind = crate::rules::content::WageKind::Event;
        assert_eq!((g.wage(0), g.wage(1), g.wage(2)), (0, 6, 0));
        g.leave_in_garrison(1, None).unwrap();
        assert_eq!(g.daily_wages(), 0);
    }

    #[test]
    fn rear_service_cuts_the_whole_bill_and_more_without_stored_income() {
        let mut s = map();
        // Quartermaster 25, archer 22, two militia 6: a bill of 59.
        s.header.heroes[0] = hero(2, 2, 1000, &[troop(10, 0, 1), troop(5, 0, 1), troop(4, 0, 2)]);
        let mut fort = town(BuildingType::Fort, 8, 2, 3);
        fort.faction = 1;
        fort.owner_army = 0; // the owner byte makes it the player's
        fort.gold_per_day = 10;
        s.buildings = vec![fort];
        let mut g = start(&s);
        // The experimental «Интендантство всегда −30%» (`rear_service_flat`, Razdor's rule): ×178 at
        // any income.
        g.content = std::sync::Arc::new(g.content.with_experimental(crate::rules::content::ExperimentalRules { rear_service_flat: true, ..Default::default() }));
        g.first_noon_today();
        g.mana = 1000;
        // The shown wages are the bill after Rear Service (Razdor's deviation): 59 × 178 div 256.
        assert_eq!((g.wage(1), g.daily_wages()), (25, 41));
        // The fort's nominal income is stored: 59 × 178 div 256 = 41 (per unit it would be 40).
        g.pass_time(3.0 * 60.0, &mut Vec::new());
        assert_eq!((g.gold, g.stored_income), (959, 10));
        // Without it the stored income is 0. Rear Service stays × 178 div 256 = 41 (the patch
        // author's intended −30%; the original's × 78 branch at zero income is not reproduced).
        g.world.locations[0].owner = crate::rules::world::Owner::Neutral;
        g.pass_time(24.0 * 60.0, &mut Vec::new());
        assert_eq!((g.gold, g.stored_income), (918, 0));
        // A dead quartermaster still counts.
        g.squad[1].hp = 0;
        g.pass_time(24.0 * 60.0, &mut Vec::new());
        assert_eq!(g.gold, 918 - 34 * 178 / 256);
    }

    /// The original's Rear Service (economy.md §1 step 7, 0xc250e4 → 0xc25001): ×78/256 while the
    /// player's stored income is 0, ×178/256 otherwise. The experimental «Интендантство всегда −30%»
    /// (`rear_service_flat`) keeps ×178. An AI army's own quartermaster cut reads the same test.
    #[test]
    fn rear_service_is_the_originals_cut_by_default() {
        let mut s = map();
        // Quartermaster 25, archer 22, two militia 6: a bill of 59.
        s.header.heroes[0] = hero(2, 2, 1000, &[troop(10, 0, 1), troop(5, 0, 1), troop(4, 0, 2)]);
        let mut g = start(&s);
        g.mana = 1000;
        g.stored_income = 0;
        assert_eq!(g.daily_wages(), 17, "59 × 78 div 256");
        g.stored_income = 10;
        assert_eq!(g.daily_wages(), 41, "59 × 178 div 256");
        g.content = std::sync::Arc::new(g.content.with_experimental(crate::rules::content::ExperimentalRules { rear_service_flat: true, ..Default::default() }));
        g.stored_income = 0;
        assert_eq!(g.daily_wages(), 41, "the flat cut at no income too");
    }

    /// Razdor's deviation (the owner's decision, 2026-10-20): the wage bill the screens and the
    /// noon report show is the bill after Rear Service, the one the payment takes. A bill of 130
    /// (two Quartermasters 50, two archers 44, six militia 36) shows 130 × 178 div 256 = 90;
    /// without the bonus (four archers, seven militia) it shows 130.
    #[test]
    fn the_shown_bill_is_the_one_rear_service_cuts() {
        let mut s = map();
        s.header.heroes[0] = hero(2, 2, 1000, &[troop(10, 0, 2), troop(5, 0, 2), troop(4, 0, 6)]);
        let mut g = start(&s);
        g.content = std::sync::Arc::new(g.content.with_experimental(crate::rules::content::ExperimentalRules { rear_service_flat: true, ..Default::default() }));
        g.first_noon_today();
        assert_eq!(g.daily_wages(), 90, "130 × 178 div 256");
        let mut events = Vec::new();
        g.pass_time(3.0 * 60.0, &mut events);
        let Event::NewDay(r) = &events[0] else { panic!("{events:?}") };
        assert_eq!(r.wages, 90, "the report shows the cut bill too");
        assert_eq!(g.gold, 1000 - 90, "and the payment takes it");

        let mut s = map();
        s.header.heroes[0] = hero(2, 2, 1000, &[troop(5, 0, 4), troop(4, 0, 7)]);
        let mut g = start(&s);
        g.first_noon_today();
        assert_eq!(g.daily_wages(), 130, "no Rear Service: the whole bill");
    }

    #[test]
    fn elementals_go_unpaid_when_the_mana_runs_out() {
        let mut s = map();
        s.header.heroes[0] = hero(2, 2, 100, &[troop(8, 0, 2), troop(4, 0, 1)]);
        let mut g = start(&s);
        g.first_noon_today();
        g.mana = 30; // two golems want 20 each
        let mut events = Vec::new();
        g.pass_time(3.0 * 60.0, &mut events);
        let Event::NewDay(r) = &events[0] else { panic!() };
        assert_eq!((g.mana, r.unpaid, r.wages), (0, 2, 6));
        assert!(g.squad[1].unpaid && g.squad[2].unpaid && !g.squad[3].unpaid);
    }

    #[test]
    fn villages_linked_to_the_players_castle_pay_their_gold_into_his_noon() {
        let mut s = map();
        let mut castle = town(BuildingType::Castle, 8, 2, 3);
        castle.faction = 1;
        castle.owner_army = 0; // the owner byte makes it the player's
        let mut v = town(BuildingType::Village, 14, 2, 1);
        v.gold_per_day = 30;
        v.gold_max = 90;
        v.mana_per_day = 4;
        v.mana_max = 10;
        v.linked_building = 1;
        s.buildings = vec![castle, v];
        let mut g = start(&s);
        g.first_noon_today();
        assert_eq!(g.daily_income(), 0, "the report shows castles, not village stocks");
        let mut events = Vec::new();
        g.pass_time(3.0 * 60.0, &mut events);
        assert!(matches!(&events[..], [Event::NewDay(DayReport { income: 0, wages: 12, .. })]), "{events:?}");
        assert_eq!(g.gold, 1000 + 30 - 12);
        assert_eq!(g.stored_income, 30, "its stock goes into the stored income");
        assert_eq!((g.world.locations[1].tribute_gold, g.world.locations[1].tribute_mana), (0, 4), "gold only");
    }

    #[test]
    fn a_medic_heals_ten_percent_at_midnight() {
        let mut s = map();
        s.header.heroes[0] = hero(2, 2, 1000, &[troop(4, 0, 1), troop(11, 0, 1)]);
        let mut g = start(&s);
        g.squad[1].hp = 10; // of 40
        g.pass_time(14.0 * 60.0, &mut Vec::new()); // 09:00 -> 23:00: noon is not a heal
        assert_eq!(g.squad[1].hp, 10);
        g.pass_time(60.0, &mut Vec::new());
        assert_eq!(g.squad[1].hp, 14);
        // A dead medic still counts (0x4a1dca).
        g.squad[2].hp = 0;
        g.pass_time(24.0 * 60.0, &mut Vec::new());
        assert_eq!(g.squad[1].hp, 18);
    }

    /// The hero walks from (2, 2) into a village at (8, 2) holding 40 gold and 5 mana, with
    /// `rng` seed `seed`. Returns the game, the events of the walk, and his mana before it.
    fn walk_into_village(seed: u32, attitude: i8) -> (Game, Vec<Event>, i32) {
        let mut s = map();
        let mut v = town(BuildingType::Village, 8, 2, attitude);
        (v.gold_per_day, v.gold_max, v.mana_per_day, v.mana_max) = (40, 40, 5, 5);
        s.buildings = vec![v];
        let mut g = start(&s);
        g.rng = crate::rules::rng::Rng::new(seed);
        let mana = g.mana;
        assert!(g.set_destination(g.world.locations[0].tile));
        let mut events = Vec::new();
        for _ in 0..2000 {
            if !g.moving() {
                break;
            }
            events.extend(g.tick(0.05));
        }
        assert_eq!(g.location, Some(0));
        (g, events, mana)
    }

    #[test]
    fn entering_a_village_collects_its_tribute_at_once() {
        // world.md / economy.md §3 (0x4c6000) and the footage: no button, the hero takes it all.
        let seed = (0..200).find(|&s| walk_into_village(s, 1).0.village_offer().is_none()).unwrap();
        let (g, events, mana) = walk_into_village(seed, 1);
        assert!(events.contains(&Event::Tribute { at: 0, paid: Tribute::Gold(40), mana: 5 }), "{events:?}");
        assert_eq!((g.world.locations[0].tribute_gold, g.world.locations[0].tribute_mana), (0, 0));
        assert_eq!(g.mana, mana + 5);
        assert_eq!(g.tribute_available(), None, "already collected");
    }

    #[test]
    fn a_click_on_the_village_he_stands_in_pays_what_has_refilled() {
        // 0x4cd0aa → 0x4bbc84: the click enters it again, so the refilled stock is paid
        // (Razdor 0.4.4 showed "already taken" and left it in the village).
        let seed = (0..200).find(|&s| walk_into_village(s, 1).0.village_offer().is_none()).unwrap();
        let (mut g, _, _) = walk_into_village(seed, 1);
        (g.world.locations[0].tribute_gold, g.world.locations[0].tribute_mana) = (40, 5);
        let (gold, mana) = (g.gold, g.mana);
        let events = g.reenter_building();
        assert!(events.contains(&Event::Arrived(0)), "{events:?}");
        if g.village_offer().is_none() {
            assert!(events.contains(&Event::Tribute { at: 0, paid: Tribute::Gold(40), mana: 5 }), "{events:?}");
            assert_eq!((g.gold, g.mana), (gold + 40, mana + 5));
        }
    }

    #[test]
    fn with_an_offer_the_tribute_waits_for_the_answer() {
        let seed = (0..200).find(|&s| walk_into_village(s, 1).0.village_offer().is_some()).unwrap();
        let (mut g, events, _) = walk_into_village(seed, 1);
        assert!(!events.iter().any(|e| matches!(e, Event::Tribute { .. })), "not before the answer");
        assert_eq!(g.world.locations[0].tribute_gold, 40);
        let gold = g.gold;
        assert_eq!(g.decline_offer(), Some(Tribute::Gold(40)), "no thanks: the tribute instead");
        assert_eq!((g.gold, g.world.locations[0].tribute_gold), (gold + 40, 0));
        assert_eq!(g.village_offer(), None);
    }

    #[test]
    fn an_ill_disposed_village_stepped_on_is_his_unless_guarded() {
        // World.md §4.2 (0x4ad94c): an unguarded village is taken by stepping on it, whatever
        // its owner, so it pays.
        let (g, events, _) = walk_into_village(1, -1);
        assert!(events.contains(&Event::Captured(0)), "{events:?}");
        assert!(g.world.locations[0].owned());
        assert!(g.village_offer().is_some() || events.iter().any(|e| matches!(e, Event::Tribute { .. })), "{events:?}");
        // Guarded by an ill-disposed army standing in it (on another of its cells), the
        // guard is met instead. Only an army in the building guards it (+0x3788, the
        // building it stands in), not one whose home it is that is away.
        let walk = |guard_at: (u16, u16)| {
            let mut s = map();
            let mut v = crate::rules::world::testkit::building(BuildingType::Village, 8, 2, (1, 2));
            v.relations = [-1, 0, 0, 0];
            v.faction = 4;
            (v.gold_per_day, v.gold_max) = (40, 40);
            s.buildings = vec![v];
            let mut guard = crate::rules::world::testkit::army(1, guard_at.0, guard_at.1, -2, &[crate::rules::world::testkit::troop(4, 0, 1)]);
            guard.home_building = 1;
            (guard.patrols, guard.patrol_radius) = (1, 0);
            s.armies = vec![guard];
            let mut g = start(&s);
            let cell = (8, 2);
            assert_eq!(g.world.location_covering(cell), Some(0));
            assert!(g.set_destination(cell));
            let mut events = Vec::new();
            while g.moving() {
                events.extend(g.tick(0.05));
            }
            (g, events)
        };
        let other = (8, 1);
        let (g, events) = walk(other);
        assert_eq!(g.world.location_covering((8, 1)), Some(0));
        assert_eq!(events.last(), Some(&Event::Encounter(0)), "{events:?}");
        assert!(!g.world.locations[0].owned() && g.location.is_none());
        assert_eq!(g.world.locations[0].tribute_gold, 40);
        let (g, events) = walk((12, 6));
        assert!(events.contains(&Event::Captured(0)), "its army is away: {events:?}");
        assert!(g.world.locations[0].owned());
    }

    /// A village with `gold`/`mana` waiting, the hero entering it with `rng` seed `seed`.
    fn visit_village(gold: u16, mana: u8, seed: u32, setup: &dyn Fn(&mut Game)) -> Game {
        let mut s = map();
        let mut v = town(BuildingType::Village, 2, 2, 1);
        (v.gold_per_day, v.gold_max, v.mana_per_day, v.mana_max) = (gold, gold, mana, mana);
        s.buildings = vec![v];
        let mut g = inside(&s);
        g.rng = crate::rules::rng::Rng::new(seed);
        setup(&mut g);
        g.visit_village(0);
        g
    }

    #[test]
    fn a_village_makes_at_most_one_offer_by_its_rolls_and_conditions() {
        use crate::rules::economy::{OfferResult, VillageOffer};
        let mut seen = std::collections::BTreeMap::new();
        for seed in 0..400 {
            let g = visit_village(40, 5, seed, &|_| {});
            *seen.entry(g.village_offer()).or_insert(0) += 1;
        }
        // No one unpaid or hurt: never the innkeeper or the priest. The witch needs 3 spells.
        assert!(!seen.contains_key(&Some(VillageOffer::Innkeeper)) && !seen.contains_key(&Some(VillageOffer::Priest)));
        assert!(!seen.contains_key(&Some(VillageOffer::Witch)));
        let bless = seen[&Some(VillageOffer::Blessing)];
        assert!((40..110).contains(&bless), "about 1 in 6: {seen:?}");
        assert!(seen[&Some(VillageOffer::Furs)] > 30 && seen[&None] > 200, "{seen:?}");

        // The unpaid, broke army: the innkeeper (1 in 2) pays everyone and the village is emptied.
        let broke = |g: &mut Game| {
            g.gold = 0;
            g.squad.iter_mut().skip(1).for_each(|u| u.unpaid = true);
        };
        let mut g = (0..50).map(|seed| visit_village(40, 5, seed, &broke)).find(|g| g.village_offer() == Some(VillageOffer::Innkeeper)).unwrap();
        assert_eq!(g.accept_offer(), Some(OfferResult::Paid(3)));
        assert!(g.squad.iter().all(|u| !u.unpaid));
        assert_eq!((g.world.locations[0].tribute_gold, g.world.locations[0].tribute_mana), (0, 0));
        assert_eq!(g.village_offer(), None);

        // The wounded army: the priest casts spell 1 (+30 each).
        let hurt = |g: &mut Game| g.squad.iter_mut().for_each(|u| u.hp = 5);
        let mut g = (0..50).map(|seed| visit_village(40, 5, seed, &hurt)).find(|g| g.village_offer() == Some(VillageOffer::Priest)).unwrap();
        assert!(matches!(g.accept_offer(), Some(OfferResult::Healed(h)) if h > 0));
        assert_eq!(g.squad[1].hp, 35);

        // Furs: item 135. The witch: 300–500 mana, when mana < gold and 3 spells are known.
        let mut g = (0..80).map(|seed| visit_village(40, 5, seed, &|_| {})).find(|g| g.village_offer() == Some(VillageOffer::Furs)).unwrap();
        assert_eq!(g.accept_offer(), Some(OfferResult::Furs(ItemId(135))));
        assert_eq!(g.pack, vec![ItemId(135)]);
        let learned = |g: &mut Game| g.spells = vec![1, 2, 3];
        let mut g = (0..200).map(|seed| visit_village(40, 5, seed, &learned)).find(|g| g.village_offer() == Some(VillageOffer::Witch)).unwrap();
        let mana = g.mana;
        let Some(OfferResult::Mana(m)) = g.accept_offer() else { panic!() };
        assert!((300..=500).contains(&m) && m % 50 == 0 && g.mana == mana, "paid at the result window's OK");
        g.finish_offer();
        assert_eq!(g.mana, mana + m);
    }

    #[test]
    fn the_village_blessing_lasts_ten_times_its_time() {
        use crate::rules::economy::{OfferResult, VillageOffer};
        let blessing = |seed| visit_village(40, 5, seed, &|_| {});
        let mut g = (0..400).map(blessing).find(|g| g.village_offer() == Some(VillageOffer::Blessing) && g.offer_roll == 0).unwrap();
        let now = g.clock.total_minutes() as u64;
        assert_eq!(g.accept_offer(), Some(OfferResult::Blessing(3)), "spell 3 + 2·0");
        // TimeWork 4 h × 10.
        assert_eq!(g.active_spells().iter().map(|e| (e.spell, e.until)).collect::<Vec<_>>(), [(3, now + 40 * 60)]);
    }

    /// The blessing's spell and the witch's mana are rolled as the offer's window is built
    /// (0x4aca80: `Random(5)` before the window's chord), not at the answer: a yes draws
    /// nothing. The blessing is spell 3 + 2·r even when the install lacks it (not cast then).
    #[test]
    fn the_offers_roll_is_drawn_as_it_opens() {
        use crate::rules::economy::{OfferResult, VillageOffer};
        let learned = |g: &mut Game| g.spells = vec![1, 2, 3];
        for (kind, setup) in [(VillageOffer::Witch, &learned as &dyn Fn(&mut Game)), (VillageOffer::Blessing, &|_: &mut Game| {})] {
            let mut g = (0..400).map(|seed| visit_village(40, 5, seed, setup)).find(|g| g.village_offer() == Some(kind) && g.offer_roll > 0).unwrap();
            let r = g.offer_roll;
            let state = g.rng.state();
            let mana = g.mana;
            let result = g.accept_offer();
            assert_eq!(g.rng.state(), state, "the yes draws nothing");
            match result {
                Some(OfferResult::Mana(m)) => {
                    g.finish_offer();
                    assert_eq!((m, g.mana), (300 + 50 * r, mana + m));
                }
                Some(OfferResult::Blessing(id)) => {
                    assert_eq!(id, 3 + 2 * r as u32);
                    assert!(g.active_spells().is_empty(), "spell {id} is not in the test content");
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn the_village_that_made_the_last_offer_makes_none_until_its_tribute_is_taken() {
        use crate::rules::economy::VillageOffer;
        let seed = (0..80).find(|&seed| visit_village(40, 5, seed, &|_| {}).village_offer().is_some()).unwrap();
        let mut g = visit_village(40, 5, seed, &|_| {});
        let first = g.village_offer().unwrap();
        for _ in 0..30 {
            g.visit_village(0);
            assert_eq!(g.village_offer(), None, "the same village again");
        }
        assert!(g.collect_tribute().is_some());
        g.pass_time(24.0 * 60.0, &mut Vec::new());
        // Visit by visit: a kind is never offered on the very next visit after it, but an
        // empty visit in between clears "last" (the original's behaviour).
        let mut visits = vec![Some(first)];
        for _ in 0..60 {
            g.visit_village(0);
            let o = g.village_offer();
            visits.push(o);
            if o.is_some() {
                g.collect_tribute();
                g.pass_time(24.0 * 60.0, &mut Vec::new());
            }
        }
        assert!(visits.windows(2).all(|w| w[0].is_none() || w[0] != w[1]), "{visits:?}");
        assert!(visits.windows(3).any(|w| w[1].is_none() && w[0].is_some() && w[0] == w[2]), "a kind back after an empty visit: {visits:?}");
        let _ = VillageOffer::Witch;
    }

    #[test]
    fn a_village_rolls_every_offer_and_forgets_the_last_after_an_empty_visit() {
        use crate::rules::economy::VillageOffer;
        use crate::rules::rng::Rng;
        // No one unpaid or hurt and two spells known: only the blessing and the furs can
        // pass. The blessing was the last offer, so its roll is drawn but cannot pass.
        let last = |g: &mut Game| g.last_offer = Some(VillageOffer::Blessing);
        let (mut blessed, mut empty) = (false, false);
        for seed in 0..200 {
            let g = visit_village(40, 5, seed, &last);
            let mut r = Rng::new(seed);
            r.random(2);
            r.random(3);
            blessed |= r.random(6) == 0;
            let furs = r.random(6) == 0;
            if !furs {
                r.random(6);
            }
            assert_eq!(g.rng.state(), r.state(), "seed {seed}: every roll up to the first that passes");
            let want = furs.then_some(VillageOffer::Furs);
            assert_eq!(g.village_offer(), want, "seed {seed}");
            // "Last" becomes the offer, or none after an empty visit.
            assert_eq!(g.last_offer, want);
            empty |= want.is_none();
        }
        assert!(blessed && empty);
        // After the empty visit the blessing may come again.
        let seed = (0..200).find(|&s| visit_village(40, 5, s, &|_| {}).village_offer() == Some(VillageOffer::Blessing)).unwrap();
        let none = |g: &mut Game| g.last_offer = None;
        assert_eq!(visit_village(40, 5, seed, &none).village_offer(), Some(VillageOffer::Blessing));
    }

    #[test]
    fn the_innkeeper_and_the_priest_compare_with_the_army_size_div_2() {
        use crate::rules::economy::VillageOffer;
        use crate::rules::rng::Rng;
        // An army of 3: one unpaid unit is enough (3 div 2 = 1).
        let seed = (0..200).find(|&s| Rng::new(s).random(2) == 0).unwrap();
        let broke = |g: &mut Game| {
            g.gold = 0;
            g.squad.truncate(3);
            g.squad.iter_mut().for_each(|u| u.unpaid = false);
            g.squad[2].unpaid = true;
        };
        let g = visit_village(40, 5, seed, &broke);
        assert_eq!(g.squad.len(), 3);
        assert_eq!(g.village_offer(), Some(VillageOffer::Innkeeper));
        // The priest counts the living (not the wounded) against the size div 2: in an
        // army of 7, three wounded units missing over 50 HP in all are enough (7 div 2 = 3),
        // though they are fewer than half.
        let seed = (0..200).find(|&s| {
            let mut r = Rng::new(s);
            r.random(2) != 0 && r.random(3) == 0
        });
        let seed = seed.unwrap();
        let hurt = |g: &mut Game| {
            g.squad.truncate(2);
            while g.squad.len() < 7 {
                g.squad.push(g.squad[1].clone());
            }
            (1..4).for_each(|k| g.squad[k].hp = 1);
        };
        let g = visit_village(40, 5, seed, &hurt);
        let missing: i32 = g.squad.iter().map(|u| u.max_hp(&g.content) - u.hp).sum();
        assert!(missing > 50 && g.squad.iter().filter(|u| u.hp < u.max_hp(&g.content)).count() == 3);
        assert_eq!(g.village_offer(), Some(VillageOffer::Priest));
    }

    #[test]
    fn a_rogue_hero_gets_nothing_from_villages() {
        let mut g = visit_village(40, 5, 1, &|_| {});
        assert!(g.tribute_available().is_some());
        g.squad[0].def = UnitId(9);
        assert_eq!(g.tribute_available(), None);
        assert_eq!(g.collect_tribute(), None);
    }

    /// The gate reads the hero's live nature (`Unit::stats`, 0x75aa61), not only his type's:
    /// a hero whose stats say Rogue gets nothing, whatever his def says. Razdor's rebuild
    /// keeps the type's nature, so this is the same test as above, through the stats.
    #[test]
    fn the_village_gate_reads_the_heros_live_nature() {
        let mut g = visit_village(40, 5, 1, &|_| {});
        assert!(g.tribute_available().is_some());
        assert_eq!(g.squad[0].stats(&g.content).nature, g.content.unit(g.squad[0].def).nature);
        let rogue = UnitId(9);
        g.squad[0].def = rogue;
        assert_eq!(g.squad[0].stats(&g.content).nature, Nature::Rogue);
        assert_eq!(g.tribute_available(), None);
    }

    #[test]
    fn village_tribute_accumulates_to_its_cap_and_is_collected_on_a_visit() {
        let mut s = map();
        let mut v = town(BuildingType::Village, 2, 2, 1);
        v.gold_per_day = 30;
        v.gold_max = 70;
        v.mana_per_day = 10;
        v.mana_max = 25;
        s.buildings = vec![v];
        let mut g = inside(&s);
        assert_eq!(g.tribute_available(), Some(30), "one day's worth at the start");
        g.pass_time(24.0 * 60.0, &mut Vec::new());
        let v = &g.world.locations[0];
        // 30 + 30 × √(1 − 30/70) = 52.7 → 53; mana 10 + 10 × √(1 − 10/25) = 17.7 → 18.
        assert_eq!((v.tribute_gold, v.tribute_mana), (53, 18), "slower as it fills");
        g.pass_time(4.0 * 24.0 * 60.0, &mut Vec::new());
        let v = &g.world.locations[0];
        assert_eq!((v.tribute_gold, v.tribute_mana), (70, 25), "capped");
        let (gold, mana) = (g.gold, g.mana);
        assert!(g.collect_tribute().is_some());
        assert_eq!((g.gold, g.mana), (gold + 70, mana + 25));
        assert_eq!(g.tribute_available(), None);
    }

    #[test]
    fn garrisons_take_troops_who_are_never_paid_and_heal_at_midnight() {
        let mut s = map();
        let mut castle = town(BuildingType::Castle, 2, 2, 3);
        castle.faction = 1;
        castle.owner_army = 0; // the owner byte makes it the player's
        s.buildings = vec![castle, town(BuildingType::Castle, 8, 2, 1)];
        let mut g = inside(&s);
        g.first_noon_today();
        assert_eq!(g.leave_in_garrison(0, None), Err(ServiceError::Hero));
        g.squad[2].hp = 20; // of 40
        g.leave_in_garrison(2, None).unwrap();
        assert_eq!((g.squad.len(), g.garrison_here().len()), (2, 1));
        assert_eq!(g.daily_wages(), 6, "the garrison is not paid");
        let mut events = Vec::new();
        g.pass_time(3.0 * 60.0, &mut events); // noon
        assert!(matches!(&events[..], [Event::NewDay(DayReport { wages: 6, .. })]), "{events:?}");
        assert_eq!(g.garrison_here()[0].unit.hp, 20, "no heal at noon");
        g.pass_time(12.0 * 60.0, &mut events); // midnight
        assert_eq!(g.garrison_here()[0].unit.hp, 24, "GarrisonAutoHeal 10%");
        g.take_from_garrison(0, None, false).unwrap();
        assert_eq!((g.squad.len(), g.squad[2].hp), (3, 24));
        assert_eq!(g.take_from_garrison(0, None, false), Err(ServiceError::NoSuchUnit));
        g.location = Some(1);
        assert_eq!(g.leave_in_garrison(1, None), Err(ServiceError::NotHere), "not the player's castle");
    }

    #[test]
    fn a_unit_on_a_cell_past_the_grid_is_seated_on_a_free_one() {
        // The original has 12 fixed places (0x4c6f50): a unit whose own cell is past the 6-wide
        // grid (Front 6) is not left on it, in the garrison or taken back into the army.
        use crate::rules::formation::{Row, Slot};
        let mut s = map();
        let mut castle = town(BuildingType::Castle, 2, 2, 3);
        castle.faction = 1;
        castle.owner_army = 0;
        s.buildings = vec![castle];
        let mut g = inside(&s);
        g.first_noon_today();
        g.squad[2].slot = Slot::new(Row::Front, 6);
        g.leave_in_garrison(2, None).unwrap();
        let placed = g.garrison_here()[0].unit.slot;
        assert!(g.content.formation.contains(placed), "left on {placed:?}, off the grid");
        g.world.locations[0].stationed[0].unit.slot = Slot::new(Row::Front, 6);
        g.take_from_garrison(0, None, false).unwrap();
        let back = g.squad[2].slot;
        assert!(g.content.formation.contains(back), "taken back on {back:?}, off the grid");
    }

    /// The knight in his own castle (building 0) with 1000 gold and two militia.
    fn in_own_castle() -> Game {
        let mut s = map();
        let mut castle = town(BuildingType::Castle, 2, 2, 3);
        castle.faction = 1;
        castle.owner_army = 0; // the owner byte makes it the player's
        s.buildings = vec![castle];
        inside(&s)
    }

    /// His castle with the experimental «Склад в своих зданиях» on (the store tab's rule).
    fn in_own_castle_with_store() -> Game {
        let mut g = in_own_castle();
        g.content = std::sync::Arc::new(g.content.with_experimental(crate::rules::content::ExperimentalRules { building_store: true, ..Default::default() }));
        g
    }

    #[test]
    fn with_the_store_switch_off_his_building_has_no_store_and_takes_nothing() {
        // The original's rule (the switch off, a new game's): loot stays in his building, no store
        // tab, the window opens on the main hall, and a take is refused.
        let mut g = in_own_castle();
        g.world.locations[0].treasure = vec![ItemId(7), ItemId(9)];
        assert!(!g.tabs_here().contains(&Tab::Store));
        assert!(g.store_here().is_empty());
        assert_eq!(g.take_from_store(1), Err(ServiceError::NotHere));
        assert_eq!(g.world.locations[0].treasure, [ItemId(7), ItemId(9)]);
        assert_eq!(g.window_at(0), Some(Tab::MainHall));
        assert_eq!(g.tabs_here().first(), Some(&Tab::MainHall));
    }

    #[test]
    fn the_store_of_his_own_building_gives_its_loot_to_the_pack_and_shows_only_with_loot() {
        // Razdor's deviation (the owner's request, the experimental «Склад в своих зданиях», on):
        // the loot in his own building is taken to the pack. The original never lets the owner
        // take items out of his building (0x4c50ec only).
        let mut g = in_own_castle_with_store();
        assert!(!g.tabs_here().contains(&Tab::Store), "no loot, no store tab");
        assert_eq!(g.take_from_store(0), Err(ServiceError::NotHere));
        g.world.locations[0].treasure = vec![ItemId(7), ItemId(9)];
        assert!(g.tabs_here().contains(&Tab::Store));
        assert_eq!(g.store_here(), [ItemId(7), ItemId(9)]);
        let before = g.pack.count();
        assert_eq!(g.take_from_store(5), Err(ServiceError::NoSuchItem));
        assert_eq!(g.take_from_store(1), Ok(ItemId(9)));
        assert_eq!(g.world.locations[0].treasure, [ItemId(7)]);
        assert_eq!(g.pack.count(), before + 1);
        assert!((0..g.pack.len()).any(|i| g.pack.get(i) == Some(ItemId(9))), "the item is in the pack");
        g.take_from_store(0).unwrap();
        assert!(g.world.locations[0].treasure.is_empty());
        assert!(!g.tabs_here().contains(&Tab::Store), "emptied, the tab goes");
    }

    #[test]
    fn the_store_is_only_his_own_building_s() {
        // Another owner's building with loot: no store, nothing taken out of it.
        let mut g = in_own_castle_with_store();
        g.world.locations[0].owner = Owner::Neutral;
        g.world.locations[0].treasure = vec![ItemId(7)];
        assert!(!g.tabs_here().contains(&Tab::Store));
        assert!(g.store_here().is_empty());
        assert_eq!(g.take_from_store(0), Err(ServiceError::NotHere));
        assert_eq!(g.world.locations[0].treasure, [ItemId(7)]);
    }

    #[test]
    fn an_unpaid_unit_parked_for_less_than_a_day_costs_a_days_wage_to_take_back() {
        let mut g = in_own_castle();
        let day = MINUTES_PER_DAY;
        g.pass_time(3.0 * day as f32, &mut Vec::new());
        let now = g.clock.total_minutes() as u64;
        // Left unpaid by short noons: last paid three days ago.
        (g.squad[1].unpaid, g.squad[1].last_paid) = (true, now - 3 * day);
        g.open_garrison();
        assert!(g.squad.iter().all(|u| u.seen == now), "the tab stamps the hero's army");
        g.leave_in_garrison(1, None).unwrap();
        assert!(g.garrison_here()[0].unit.unpaid, "it keeps its mark until the tab opens again");
        // Opening again the same day: last paid over 1440 minutes ago, stamped under a day ago.
        g.pass_time(600.0, &mut Vec::new());
        g.open_garrison();
        assert!(g.garrison_here()[0].unit.unpaid);
        // One day's kind-1 wage of its type: militia 6, asked only below the gold.
        assert_eq!(g.garrison_price(0), Some(6));
        assert_eq!(g.take_from_garrison(0, None, false), Err(ServiceError::Unpaid(6)));
        g.gold = 6;
        assert_eq!(g.take_from_garrison(0, None, true), Err(ServiceError::CannotAfford), "strictly below the gold");
        g.gold = 7;
        g.take_from_garrison(0, None, true).unwrap();
        let now = g.clock.total_minutes() as u64;
        assert_eq!((g.gold, g.squad[2].unpaid, g.squad[2].last_paid), (1, false, now));
        // Parked a whole day since its stamp, it is paid again: free.
        (g.squad[2].unpaid, g.squad[2].last_paid) = (true, now - 3 * day);
        g.open_garrison();
        g.leave_in_garrison(2, None).unwrap();
        g.pass_time(day as f32, &mut Vec::new());
        g.open_garrison();
        assert_eq!(g.garrison_price(0), Some(0));
        g.take_from_garrison(0, None, false).unwrap();
        assert_eq!(g.squad[2].last_paid, g.clock.total_minutes() as u64);
    }

    #[test]
    fn a_swap_with_the_garrison_is_free_and_named_units_and_corpses() {
        let mut g = in_own_castle();
        g.leave_in_garrison(2, None).unwrap();
        g.squad[1].named = 1;
        assert_eq!(g.leave_in_garrison(1, None), Err(ServiceError::Named), "named units stay");
        g.squad[1].named = 0;
        let l = g.location.unwrap();
        let guard = &mut g.world.locations[l].stationed[0].unit;
        (guard.unpaid, guard.last_paid) = (true, 5);
        let (army_cell, guard_cell) = (g.squad[1].slot, g.garrison_here()[0].unit.slot);
        // The two records change places, each in the other's cell, with no price: the unpaid
        // guard comes in unpaid, and (the army's unit clicked first) nobody's pay refreshed.
        let gold = g.gold;
        g.swap_with_garrison(1, 0, false).unwrap();
        assert_eq!((g.squad[1].unpaid, g.squad[1].last_paid, g.squad[1].slot, g.gold), (true, 5, army_cell, gold));
        assert_eq!(g.garrison_here()[0].unit.slot, guard_cell);
        assert_eq!(g.swap_with_garrison(0, 0, true), Err(ServiceError::Hero));
        // The garrison's unit clicked first: it gets its last pay now, if it is paid.
        g.swap_with_garrison(1, 0, true).unwrap();
        assert_eq!(g.squad[1].last_paid, g.clock.total_minutes() as u64);
        g.squad[1].unpaid = true;
        g.squad[1].last_paid = 7;
        g.swap_with_garrison(1, 0, false).unwrap();
        g.swap_with_garrison(1, 0, true).unwrap();
        assert_eq!(g.squad[1].last_paid, 7, "unpaid: not refreshed");
    }

    /// The original's rule (0x4c653c, 0x4c6f50), with the experimental «Мёртвых не оставлять в
    /// гарнизоне» (`no_corpse_garrison`) off, is the default: a fallen unit goes into a garrison and
    /// comes out again, both ways, with nothing else changed (see the next test for the switch on).
    #[test]
    fn a_fallen_unit_goes_into_a_garrison_and_back_by_default() {
        let mut g = in_own_castle();
        let army = g.squad.len();
        let gold = g.gold;
        g.squad[2].hp = 0;
        let (corpse_slot, living_slot) = (g.squad[2].slot, g.squad[1].slot);
        g.leave_in_garrison(2, None).unwrap();
        assert_eq!((g.squad.len(), g.garrison_here().len()), (army - 1, 1));
        assert!(!g.garrison_here()[0].unit.alive(), "the corpse is in the garrison");
        assert_eq!(g.garrison_here()[0].unit.slot, corpse_slot, "its cell is the one it had");
        // The living unit swaps with the corpse: the corpse comes out, the living unit goes in.
        g.swap_with_garrison(1, 0, false).unwrap();
        assert!(!g.squad[1].alive() && g.garrison_here()[0].unit.alive(), "the corpse is out");
        // The corpse goes back in by a swap, the living unit comes out.
        g.swap_with_garrison(1, 0, false).unwrap();
        assert!(g.squad[1].alive() && !g.garrison_here()[0].unit.alive(), "the corpse swapped in");
        assert_eq!((g.squad[1].slot, g.garrison_here()[0].unit.slot), (living_slot, corpse_slot), "each keeps its cell");
        assert_eq!((g.squad.len(), g.gold), (army - 1, gold), "nothing else changed");
    }

    /// With the experimental «Мёртвых не оставлять в гарнизоне» on (`no_corpse_garrison`), the
    /// fallen unit of the army goes into no garrison, neither left there nor swapped in (Razdor's
    /// rule; the original takes it, 0x4c6f50). A corpse already in a garrison (an older save) still
    /// comes back, alone or by a swap.
    #[test]
    fn a_fallen_unit_is_not_left_in_a_garrison_when_the_switch_is_on() {
        let mut g = in_own_castle();
        g.content = std::sync::Arc::new(g.content.with_experimental(crate::rules::content::ExperimentalRules { no_corpse_garrison: true, ..Default::default() }));
        g.squad[2].hp = 0;
        assert_eq!(g.leave_in_garrison(2, None), Err(ServiceError::Dead));
        assert_eq!((g.squad.len(), g.garrison_here().len()), (3, 0), "nothing moved");
        g.leave_in_garrison(1, None).unwrap();
        let army = g.squad.len();
        assert_eq!(g.swap_with_garrison(1, 0, false), Err(ServiceError::Dead), "the corpse selected first");
        assert_eq!(g.swap_with_garrison(1, 0, true), Err(ServiceError::Dead), "the guard selected first");
        assert!(g.garrison_here()[0].unit.alive() && !g.squad[1].alive() && g.squad.len() == army);
        // A corpse already in the garrison: it can be swapped out with a living unit, and taken.
        let l = g.location.unwrap();
        g.world.locations[l].stationed[0].unit.hp = 0;
        g.squad[1].hp = 20;
        g.swap_with_garrison(1, 0, false).unwrap();
        assert!(!g.squad[1].alive() && g.garrison_here()[0].unit.alive());
        g.squad[1].hp = 20;
        g.world.locations[l].stationed[0].unit.hp = 0;
        g.take_from_garrison(0, None, false).unwrap();
        assert_eq!((g.squad.len(), g.garrison_here().len()), (army + 1, 0));
    }

    #[test]
    fn a_scenario_garrison_of_an_own_castle_is_the_players_and_free() {
        let mut s = map();
        let mut castle = town(BuildingType::Castle, 2, 2, 3);
        castle.faction = 1;
        castle.owner_army = 0; // the owner byte makes it the player's
        castle.garrison[0] = troop(4, 0, 3);
        s.buildings = vec![castle];
        let g = inside(&s);
        assert_eq!(g.garrison_here().len(), 3);
        assert!(g.world.locations[0].garrison.is_empty());
        assert_eq!(g.daily_wages(), 12, "only the two in the squad");
    }

    fn shop_town(attitude: i8) -> Scenario {
        let mut s = map();
        let mut t = town(BuildingType::Market, 2, 2, attitude);
        t.artifact_slots[0] = 24;
        t.random_artifacts_for_sale = 3;
        t.price_min = 50;
        t.price_max = 400;
        s.buildings = vec![t];
        s
    }

    #[test]
    fn a_map_load_starts_the_generator_at_1_so_fresh_markets_are_always_the_same() {
        let s = shop_town(2);
        let (a, b) = (start(&s), start(&s));
        assert_eq!(a.world.locations[0].shop.as_ref().unwrap().places, b.world.locations[0].shop.as_ref().unwrap().places);
        // State 1, the restock, then the world music's Random(90000).
        let mut want = start(&s);
        want.rng = crate::rules::rng::Rng::new(1);
        want.world.locations[0].shop.as_mut().unwrap().timer = 1;
        want.restock_markets();
        want.rng.random(90_000);
        assert_eq!(a.rng.state(), want.rng.state());
        assert_eq!(a.world.locations[0].shop.as_ref().unwrap().places, want.world.locations[0].shop.as_ref().unwrap().places);
    }

    /// A trade (or a heal, or a raise) asks for the events to be checked as the building
    /// window closes (0x4ed440 → 0x4b8f63): an event the purchase allows opens then, not at
    /// the next step; a window closed without one checks nothing.
    #[test]
    fn a_trade_has_the_events_checked_as_the_window_closes() {
        use crate::dt::dtm::EventKind;
        use crate::rules::events::EventOutcome;
        let mut s = shop_town(2);
        let mut e = crate::dt::dtm::Event { kind: EventKind::Global as u8, repeat: 1440, duration: 1440, once: 1, title: "t".into(), message: "m".into(), ..Default::default() };
        (e.conditions.artifacts_check, e.conditions.artifacts, e.conditions.artifacts_owner) = (1, [24, 0, 0], [1, 0, 0]);
        s.events = vec![e];
        let mut g = start(&s);
        g.drain_events();
        g.gold = 10_000;
        assert_eq!(g.location, Some(0), "he starts in the market");
        assert!(g.window_closed().is_empty(), "no trade: no check");
        let at = g.market_here().unwrap().iter().position(|i| i.0 == 24).unwrap();
        g.buy(at).unwrap();
        let fired = |ev: &[Event]| ev.iter().any(|e| matches!(e, Event::Script(EventOutcome::Fired { event: 1, .. })));
        assert!(fired(&g.window_closed()), "the amulet bought: the event opens as the window closes");
        assert!(g.window_closed().is_empty(), "asked once");
    }

    #[test]
    fn midnight_draws_building_by_building_its_market_then_its_barracks() {
        // Building 0 a market, building 1 a castle whose militia (max 5) grow when
        // Random(10 div 5) is 0: that draw comes after the market's restock.
        let mut s = shop_town(2);
        let mut castle = town(BuildingType::Castle, 10, 2, 1);
        castle.barracks[0] = RecruitSlot { unit: 4, start_count: 0, max_count: 5 };
        s.buildings.push(castle);
        let mut order_shows = false;
        for state in 1..100 {
            // Both restocks due.
            let due = |g: &mut Game| g.world.locations[0].shop.as_mut().unwrap().timer = 1;
            let mut g = start(&s);
            due(&mut g);
            g.rng = crate::rules::rng::Rng::new(state);
            g.economy_midnight();
            let mut want = start(&s);
            due(&mut want);
            want.rng = crate::rules::rng::Rng::new(state);
            want.restock_market(0);
            want.restock_market(1);
            let grows = want.rng.random(2) == 0;
            assert_eq!(g.world.locations[1].recruits[0].stock, Some(if grows { 1 } else { 0 }), "state {state}");
            assert_eq!(g.rng.state(), want.rng.state());
            order_shows |= grows != (crate::rules::rng::Rng::new(state).random(2) == 0);
        }
        assert!(order_shows, "some states grow only in one order");
    }

    #[test]
    fn markets_stock_fixed_goods_and_random_items_in_their_price_range() {
        let g = inside(&shop_town(2));
        let stock = g.market_here().unwrap();
        // The count (3) includes the fixed amulet: two random goods.
        assert_eq!(stock.len(), 3);
        assert_eq!(stock[0], ItemId(24), "the fixed good in its place, whatever its price: nothing is sorted");
        // A market sells no potions: of the items between 50 and 400 (or 401), the sword
        // (100) and the ring (300).
        assert!(stock[1..].iter().all(|i| [20, 23].contains(&i.0)), "{stock:?}");
    }

    #[test]
    fn fixed_goods_do_not_come_back_but_the_random_ones_are_drawn_every_midnight() {
        let mut g = inside(&shop_town(2));
        g.gold = 100_000;
        let amulet = g.market_here().unwrap().iter().position(|&i| i == ItemId(24)).unwrap();
        g.buy(amulet).unwrap();
        assert_eq!(g.pack, vec![ItemId(24)]);
        g.buy(0).unwrap();
        assert_eq!(g.market_here().unwrap().len(), 1);
        g.pass_time(14.0 * 60.0, &mut Vec::new()); // 09:00 -> 23:00
        assert_eq!(g.market_here().unwrap().len(), 1, "not yet");
        g.pass_time(60.0, &mut Vec::new());
        let stock = g.market_here().unwrap();
        assert_eq!(stock.len(), 3, "no fixed goods left: three random ones");
        assert!(!stock.contains(&ItemId(24)), "the fixed amulet is sold for good");
    }

    #[test]
    fn a_restock_sets_its_timer_twelve_hours_on() {
        // Loaded at 20:00: the load's restock is due again at 08:00, so the first midnight
        // passes it by; the second redraws it.
        let mut s = shop_town(2);
        s.header.start_time = s.header.start_time / 1440 * 1440 + 20 * 60;
        let mut g = inside(&s);
        let now = g.clock.total_minutes() as u64;
        assert_eq!(g.world.locations[0].shop.as_ref().unwrap().timer, now + 720);
        let before = g.world.locations[0].shop.clone();
        g.pass_time(4.0 * 60.0 + 1.0, &mut Vec::new()); // past midnight
        assert_eq!(g.world.locations[0].shop, before, "not due");
        g.pass_time(24.0 * 60.0, &mut Vec::new());
        // Redrawn in the slice that reached midnight: 12 hours from then.
        let midnight = (g.clock.total_minutes() as u64) / 1440 * 1440;
        let timer = g.world.locations[0].shop.as_ref().unwrap().timer;
        assert!((midnight + 720..midnight + 760).contains(&timer), "{timer}");
    }

    #[test]
    fn a_town_with_only_map_goods_gets_a_healing_potion_every_midnight() {
        let mut c = content();
        c.items.extend([98, 99, 100].map(|id| crate::rules::content::ArtefactDef { cost: 50, ..ck::item(id, ArtefactType::Potion) }));
        let c = Content::new(c.units.clone(), c.items.clone(), c.spells.clone(), Default::default(), crate::rules::formation::Formation::WIDE);
        let mut s = map();
        let mut t = town(BuildingType::Town, 2, 2, 1);
        (t.artifact_slots[0], t.artifact_slots[2]) = (20, 23);
        s.buildings = vec![t];
        let mut g = Game::from_scenario(Arc::new(c), &s, HeroClass::Knight);
        g.location = Some(0);
        // No random goods: no restock at load, the map's goods in their places.
        assert_eq!(g.market_here().unwrap(), [ItemId(20), ItemId(23)]);
        // R = 0 − 2: 0 div 5 + 1 = 1 healing potion, into the first empty place, each midnight
        // (the timer stays 1); the previous one is dropped as a random good.
        g.pass_time(15.0 * 60.0 + 1.0, &mut Vec::new());
        let goods = g.market_here().unwrap();
        assert_eq!((goods.len(), goods[0], goods[2]), (3, ItemId(20), ItemId(23)));
        assert!((98..=100).contains(&goods[1].0), "{goods:?}");
        g.pass_time(24.0 * 60.0, &mut Vec::new());
        assert_eq!(g.market_here().unwrap().len(), 3);
        assert_eq!(g.world.locations[0].shop.as_ref().unwrap().timer, 1);
    }

    #[test]
    fn a_map_good_of_negative_cost_pays_its_buyer() {
        let mut c = content();
        c.items.push(crate::rules::content::ArtefactDef { cost: -100, ..ck::item(40, ArtefactType::Ring) });
        let c = Arc::new(Content::new(c.units.clone(), c.items.clone(), c.spells.clone(), Default::default(), crate::rules::formation::Formation::WIDE));
        let mut s = map();
        let mut t = town(BuildingType::Market, 2, 2, 0);
        t.artifact_slots[0] = 40;
        s.buildings = vec![t];
        let mut g = Game::from_scenario(c, &s, HeroClass::Knight);
        g.location = Some(0);
        // Round(−100 × 1.1) = −110 (0x4b9e18 takes the sign off the goods id, not the Cost).
        assert_eq!(g.buy_price(ItemId(40)), -110);
        let gold = g.gold;
        g.buy(0).unwrap();
        assert_eq!(g.gold, gold + 110);
        assert!(!g.can_sell(ItemId(40)), "and it cannot be sold back");
    }

    #[test]
    fn the_map_load_sets_the_price_window() {
        use crate::rules::world::Shop;
        // The top capped at the dearest item, the bottom 0 unless below the top; 0 means
        // the dearest.
        assert_eq!(Shop::from_map(vec![], 3, (50, 400), 1000).price, (50, 400));
        assert_eq!(Shop::from_map(vec![], 3, (1000, 2000), 1000).price, (0, 1000));
        assert_eq!(Shop::from_map(vec![], 3, (200, 0), 1000).price, (0, 1000));
        assert_eq!(Shop::from_map(vec![], 0, (200, 0), 1000).price, (200, 0), "only with random goods");
    }

    #[test]
    fn churches_sell_amulets_and_potions_but_no_death_items() {
        let mut c = content();
        c.items.push(crate::rules::content::ArtefactDef { cost: 120, magic: Some(MagicSchool::Death), ..ck::item(30, ArtefactType::Amulet) });
        c.items.push(crate::rules::content::ArtefactDef { cost: 150, ..ck::item(31, ArtefactType::Amulet) });
        c.items.push(crate::rules::content::ArtefactDef { cost: 140, ..ck::item(32, ArtefactType::Potion) });
        let c = Arc::new(Content::new(c.units.clone(), c.items.clone(), c.spells.clone(), Default::default(), crate::rules::formation::Formation::WIDE));
        for (kind, want) in [(BuildingType::Church, vec![31, 32]), (BuildingType::Market, vec![20, 30]), (BuildingType::Town, vec![20, 31])] {
            let mut s = map();
            let mut t = town(kind, 2, 2, 1);
            t.random_artifacts_for_sale = 12;
            (t.price_min, t.price_max) = (100, 150);
            s.buildings = vec![t];
            let g = Game::from_scenario(c.clone(), &s, HeroClass::Knight);
            let mut goods: Vec<u32> = g.world.locations[0].shop.as_ref().unwrap().goods().iter().map(|i| i.0).filter(|&i| i < 95).collect();
            goods.sort();
            goods.dedup();
            assert_eq!(goods, want, "{kind:?}");
        }
    }

    #[test]
    fn towns_stock_healing_potions_first() {
        // Items 98–100 are the healing potions the exe gives towns, 95–97, 114 and 115 the
        // others.
        let mut c = content();
        c.items.extend([95, 96, 97, 98, 99, 100, 114, 115].map(|id| crate::rules::content::ArtefactDef { cost: 50, ..ck::item(id, ArtefactType::Potion) }));
        let c = Content::new(c.units.clone(), c.items.clone(), c.spells.clone(), Default::default(), crate::rules::formation::Formation::WIDE);
        let mut s = map();
        let mut t = town(BuildingType::Town, 2, 2, 1);
        t.random_artifacts_for_sale = 10;
        (t.price_min, t.price_max) = (1000, 2000);
        s.buildings = vec![t];
        let g = Game::from_scenario(Arc::new(c), &s, HeroClass::Knight);
        let stock = g.world.locations[0].shop.as_ref().unwrap().goods();
        // 10 div 5 + 1 = 3 potions, and 7 left (more than 6): one of them is one of the
        // others. The 7 others from the window, which the load opened to 0..1000 (its top
        // above the dearest item, 1000, and the bottom not below it): four items fit, each
        // once (the top is above 500) until the 26th try stocks the last drawn anyway.
        let healing = stock.iter().filter(|i| (98..=100).contains(&i.0)).count();
        let others = stock.iter().filter(|i| crate::rules::economy::TOWN_EXTRAS.contains(&i.0)).count();
        assert_eq!((healing, others, stock.len()), (2, 1, 10), "{stock:?}");
        assert_eq!(&stock[..3].iter().filter(|i| i.0 >= 95).count(), &3, "the potions first: {stock:?}");
        assert!(stock[3..].iter().all(|i| [20, 21, 23, 24].contains(&i.0)), "no potions from the window: {stock:?}");
    }

    #[test]
    fn prices_follow_relation_merchant_and_sale_percent() {
        for (attitude, want) in [(3, 750), (2, 900), (1, 1000), (0, 1100), (-1, 1250), (-2, 1450), (-3, 1700)] {
            let g = inside(&shop_town(attitude));
            assert_eq!(g.buy_price(ItemId(24)), want, "attitude {attitude}");
        }
        let mut s = shop_town(-2);
        s.header.heroes[0] = hero(2, 2, 5000, &[troop(7, 0, 1)]);
        let mut g = inside(&s);
        assert_eq!(g.buy_price(ItemId(24)), 1450 - 1450 * 30 / 100, "Merchant: −30%");
        g.pack = vec![ItemId(23), ItemId(25)].into();
        // Cost × ItemSaleCost × F / 10000 = 300 × 25 × 120 / 10000 = 90; Merchant + 45.
        assert_eq!(g.sell_price(ItemId(23)), 135);
        assert_eq!(g.sell(1), Err(crate::rules::game::TradeError::NotForSale), "worth 1: not sold");
        assert_eq!(g.sell(0), Ok(135));
        let g = inside(&shop_town(1));
        assert_eq!(g.sell_price(ItemId(23)), 90, "the relation does not count");
    }

    /// Razdor's deviation (the owner's wish, 2026-10-20): a Merchant item in the hero's pack
    /// gives the Merchant prices too, with no unit wearing it. The original counts only the army.
    #[test]
    fn a_merchant_item_in_the_pack_gives_the_merchant_prices() {
        use crate::rules::content::Bonus;
        let mut c = content();
        c.items.push(crate::rules::content::ArtefactDef { cost: 300, bonus: Some(Bonus::Merchant), ..ck::item(26, ArtefactType::Ring) });
        // The experimental «Скидка торговца от предмета» (`merchant_item`, Razdor's rule).
        let rules = crate::rules::content::ExperimentalRules { merchant_item: true, ..Default::default() };
        let c = Arc::new(Content::new(c.units.clone(), c.items.clone(), c.spells.clone(), Default::default(), crate::rules::formation::Formation::WIDE).with_experimental(rules));
        let mut g = Game::from_scenario(c, &shop_town(-2), HeroClass::Knight);
        g.location = Some(0);
        assert!(!g.has_merchant(), "no Merchant anywhere");
        assert_eq!(g.buy_price(ItemId(24)), 1450);
        assert_eq!(g.sell_price(ItemId(26)), 90);
        g.pack = vec![ItemId(26)].into();
        assert!(g.has_merchant(), "the pack's Merchant");
        assert_eq!(g.buy_price(ItemId(24)), 1450 - 1450 * 30 / 100, "−30% with the item in the pack");
        assert_eq!(g.sell_price(ItemId(26)), 135, "+50% with the item in the pack");
        g.pack = vec![ItemId(23)].into();
        assert_eq!(g.buy_price(ItemId(24)), 1450, "an item without the bonus: the plain price");
    }

    /// The original (economy.md, «Merchant discount source»): only a unit of the army with the
    /// bonus gives the Merchant prices; a Merchant item in the pack gives none.
    #[test]
    fn a_merchant_item_in_the_pack_gives_no_merchant_price_by_default() {
        use crate::rules::content::Bonus;
        let mut c = content();
        c.items.push(crate::rules::content::ArtefactDef { cost: 300, bonus: Some(Bonus::Merchant), ..ck::item(26, ArtefactType::Ring) });
        let c = Arc::new(Content::new(c.units.clone(), c.items.clone(), c.spells.clone(), Default::default(), crate::rules::formation::Formation::WIDE));
        let mut g = Game::from_scenario(c, &shop_town(-2), HeroClass::Knight);
        g.location = Some(0);
        g.pack = vec![ItemId(26)].into();
        assert!(!g.has_merchant(), "the pack's Merchant does not count by default");
        assert_eq!(g.buy_price(ItemId(24)), 1450);
        assert_eq!(g.sell_price(ItemId(26)), 90);
    }

    #[test]
    fn ill_disposed_buildings_trade_hire_and_pay_tribute() {
        // No attitude test anywhere (economy.md §7, §3).
        let g = inside(&shop_town(-1));
        assert_eq!(g.market_here().map(|g| g.len()), Some(3));
        let mut s = map();
        let mut t = town(BuildingType::Town, 2, 2, -1);
        t.barracks[0] = RecruitSlot { unit: 4, start_count: 3, max_count: 3 };
        let mut v = town(BuildingType::Village, 6, 2, -1);
        v.gold_per_day = 20;
        s.buildings = vec![t, v];
        let mut g = inside(&s);
        assert_eq!(g.recruits_here(), vec![UnitId(4)]);
        g.location = Some(1);
        assert_eq!(g.tribute_available(), Some(20));
    }

    #[test]
    fn walking_into_an_empty_hostile_fort_takes_it() {
        let mut s = map();
        let mut fort = town(BuildingType::Fort, 8, 2, -2);
        fort.gold_per_day = 25;
        s.buildings = vec![fort];
        let mut g = start(&s);
        assert!(g.set_destination(g.world.locations[0].tile));
        let mut events = Vec::new();
        for _ in 0..1000 {
            if !g.moving() {
                break;
            }
            events.extend(g.tick(0.05));
        }
        assert!(events.contains(&Event::Captured(0)), "{events:?}");
        assert!(g.world.locations[0].owned() && g.foe.is_none());
        assert_eq!(g.daily_income(), 30, "25 × F/100");
    }

    #[test]
    fn sanctuaries_teach_spells_for_gold_into_the_book() {
        let mut s = map();
        let mut church = town(BuildingType::Church, 2, 2, 1);
        church.spells_for_sale = [1, 2, 0, 0, 0, 0];
        s.buildings = vec![church];
        let mut g = inside(&s);
        assert_eq!(g.spells_here().iter().map(|sp| (sp.id, sp.cost_gold)).collect::<Vec<_>>(), [(1, 200), (2, 500)]);
        g.learn_spell(1).unwrap();
        assert_eq!((g.gold, g.spells.clone()), (800, vec![1]));
        assert_eq!(g.learn_spell(1), Err(ServiceError::AlreadyKnown));
        g.gold = 499;
        assert_eq!(g.learn_spell(2), Err(ServiceError::CannotAfford));
        // The original refuses a book of exactly 15 (0x4ba078), and a book of 16 buys again (its
        // bug, kept). The experimental «Без предела книги заклинаний» has no room test.
        g.gold = 500;
        g.spells = (3..18).collect();
        assert_eq!(g.learn_spell(2), Err(ServiceError::BookFull));
        g.spells = (3..19).collect();
        g.learn_spell(2).unwrap();
        assert_eq!(g.spells.len(), 17);
        g.spells = (3..18).collect();
        g.gold = 500;
        g.content = std::sync::Arc::new(g.content.with_experimental(crate::rules::content::ExperimentalRules { unlimited_spells: true, ..Default::default() }));
        g.learn_spell(2).unwrap();
        assert_eq!(g.spells.len(), 16, "no room test with the unlimited book");
        g.content = std::sync::Arc::new(g.content.with_experimental(Default::default()));
        g.gold = 0;
        g.spells = vec![1];
        assert_eq!(g.learn_spell(7), Err(ServiceError::NotHere));
        // Exactly CostGold is taken (0x4ba3b0): a negative one pays the hero.
        let mut c = (*g.content).clone();
        c.spells.iter_mut().find(|sp| sp.id == 1).unwrap().cost_gold = -50;
        g.content = std::sync::Arc::new(c);
        g.spells.clear();
        assert_eq!((g.learn_spell(1), g.gold), (Ok(()), 50));
    }

    #[test]
    fn a_dismissed_unit_takes_its_worn_items() {
        // Army_RemoveUnit moves nothing to the pack (0x4b1778); no refund, no cost.
        let mut g = start(&map());
        g.squad[1].items[0] = Some(ItemId(20));
        g.squad[1].named = 1;
        assert_eq!(g.dismiss(0), Err(ServiceError::Hero));
        let gold = g.gold;
        g.dismiss(1).unwrap();
        assert_eq!((g.squad.len(), g.pack.items(), g.gold), (2, vec![], gold));
        g.squad[1].hp = 0;
        g.dismiss(1).unwrap();
        assert_eq!(g.squad.len(), 1, "a corpse is buried the same way");
    }

    #[test]
    fn ai_victory_gold_is_all_below_the_minimum_else_half() {
        let g = start(&map());
        // VictoryGoldDiv 2, MinVictoryGold 25: a threshold, not a floor.
        assert_eq!([0, 10, 24, 25, 30, 50, 120].map(|x| g.victory_gold(x)), [0, 10, 24, 12, 15, 25, 60]);
    }

    #[test]
    fn beating_an_army_whose_home_castle_is_empty_takes_the_castle() {
        let mut s = map();
        let mut castle = town(BuildingType::Castle, 12, 2, -2);
        castle.faction = 4;
        let mut foe = army(1, 20, 6, -2, &[]);
        foe.leader_unit = 9;
        foe.gold_income = 11;
        foe.home_building = 1;
        s.armies = vec![foe];
        s.buildings = vec![castle];
        let mut g = start(&s);
        assert_eq!(g.world.armies[0].home, Some(0));
        g.foe = Some(Foe::Army(0));
        let mut b = g.start_battle();
        b.begin();
        b.fighters.iter_mut().filter(|f| f.team == Team::Enemy).for_each(|f| f.hp = 0);
        let gold = g.world.armies[0].gold;
        let r = g.resolve_battle(&b);
        // Half its gold, no minimum; its leader draws no wage.
        assert!(matches!(r, BattleResult::Victory { reward, captured: Some(0), .. } if reward == gold / 2), "{r:?}");
        assert!(g.world.locations[0].owned());
    }

    #[test]
    fn capturing_a_fort_pays_a_day_of_income_and_surrender_mana_and_raises_income() {
        let mut s = map();
        let mut fort = town(BuildingType::Fort, 8, 2, -1);
        fort.gold_per_day = 30;
        fort.garrison[0] = troop(9, 0, 2);
        fort.garrison[1] = troop(6, 0, 1);
        s.buildings = vec![fort];
        let mut g = start(&s);
        g.location = Some(0);
        g.foe = Some(Foe::Garrison(0));
        let mut b: Battle = g.start_battle();
        b.begin();
        // The bandits fall; the remaining priest (Surrender 20) gives up after the next action.
        b.fighters.iter_mut().filter(|f| f.team == Team::Enemy && f.surrender == 0).for_each(|f| f.hp = 0);
        b.pass();
        let (gold, mana) = (g.gold, g.mana);
        let r = g.resolve_battle(&b);
        assert!(matches!(r, BattleResult::Victory { reward: 30, mana: 20, captured: Some(0), .. }), "{r:?}");
        assert_eq!((g.gold, g.mana), (gold + 30, mana + 20));
        assert_eq!(g.daily_income(), 36, "its income (× F/100) counts at once");
        assert_eq!(g.tabs_here(), vec![Tab::MainHall, Tab::Garrison], "no barracks slot, no hire tab");
    }

    #[test]
    fn the_chronicle_has_a_won_battle_with_its_losses_and_foe() {
        let mut g = start(&map());
        lose_unit_in_battle(&mut g, 1);
        let battles: Vec<_> = g.chronicle.entries().map(|e| e.kind.clone()).filter(|k| matches!(k, crate::rules::chronicle::EntryKind::Battle { .. })).collect();
        assert!(
            matches!(battles.as_slice(), [crate::rules::chronicle::EntryKind::Battle { won: true, own_losses: 1, foe: Some(crate::rules::chronicle::FoeRef::Army(1)), foe_losses, .. }] if *foe_losses >= 1),
            "{battles:?}"
        );
    }

    #[test]
    fn hirings_dismissals_and_spells_are_in_the_chronicle() {
        use crate::rules::chronicle::EntryKind as K;
        let mut s = map();
        let mut t = town(BuildingType::Town, 2, 2, 1);
        t.barracks[0] = RecruitSlot { unit: 4, start_count: 1, max_count: 5 };
        let mut church = town(BuildingType::Church, 5, 2, 1);
        church.spells_for_sale = [1, 0, 0, 0, 0, 0];
        s.buildings = vec![t, church];
        let mut g = inside(&s);
        g.hire(UnitId(4)).unwrap();
        g.location = Some(1);
        g.learn_spell(1).unwrap();
        let hired = g.squad.len() - 1;
        g.dismiss(hired).unwrap();
        // A corpse is buried, not dismissed: nothing is recorded for it.
        g.squad[1].hp = 0;
        g.dismiss(1).unwrap();
        let kinds: Vec<K> = g.chronicle.entries().map(|e| e.kind.clone()).collect();
        assert_eq!(
            kinds,
            vec![K::Hired { unit: UnitId(4), count: 1 }, K::SpellLearned { spell: 1 }, K::Dismissed { unit: UnitId(4), count: 1 }],
            "{kinds:?}"
        );
    }

    // ---------------------------------------------------------------------------------------
    // The Community Update beta 1.2.1's own rules: the WarEconomy and MasterMerchant bonuses,
    // the description price tags, the tagged restock and the tagged village offers. All of it
    // is the beta build's; the build without it keeps the old rules (the last test).
    // ---------------------------------------------------------------------------------------

    /// `content` on the Community Update beta 1.2.1's build, with two more units: 12 warlord
    /// (cost 200, WarEconomy) and 13 grand merchant (cost 200, MasterMerchant).
    fn beta_content() -> Content {
        let mut c = content();
        c.units.push(UnitDef { cost: 200, bonus: Some(Bonus::WarEconomy), ..ck::warrior(12, 10, 2) });
        c.units.push(UnitDef { cost: 200, bonus: Some(Bonus::MasterMerchant), ..ck::warrior(13, 10, 2) });
        c.options.build = crate::rules::content::Build::CommunityBeta121;
        // Rebuild through `Content::new`: it indexes the units by id, so units pushed onto the
        // built content would never be found (the wages and the bonuses would read nothing).
        Content::new(c.units, c.items, c.spells, c.options, c.formation)
    }

    /// A beta game standing in building 0 of `s`.
    fn beta_inside(s: &Scenario) -> Game {
        let mut g = Game::from_scenario(Arc::new(beta_content()), s, HeroClass::Knight);
        g.location = Some(0);
        g
    }

    /// A beta game in a hero with `units` in the squad, standing outside (no building: the
    /// wages and the hiring read the squad and the content only).
    fn beta_hero(units: &[u16]) -> Game {
        let mut s = map();
        let troops: Vec<_> = units.iter().map(|&u| troop(u, 0, 1)).collect();
        s.header.heroes[0] = hero(2, 2, 1000, &troops);
        Game::from_scenario(Arc::new(beta_content()), &s, HeroClass::Knight)
    }

    /// The market's places as (item, fixed) pairs, for the restock assertions.
    fn places_of(g: &Game) -> Vec<Option<(u32, bool)>> {
        g.world.locations[0].shop.as_ref().unwrap().places.iter().map(|p| p.map(|g| (g.item.0, g.fixed))).collect()
    }

    /// The beta market of `shop_town(2)` restocked with the description `desc` at the rng
    /// state `seed` (the load's own restock already ran with the plain description).
    fn tagged_restock(desc: &str, seed: u32) -> Game {
        let mut g = beta_inside(&shop_town(2));
        g.world.locations[0].description = desc.into();
        g.world.locations[0].shop.as_mut().unwrap().timer = 1;
        g.rng = crate::rules::rng::Rng::new(seed);
        g.restock_market(0);
        g
    }

    /// A beta village visit with the description `desc` at the rng seed `seed`.
    fn visit_beta_village(desc: &str, seed: u32, setup: &dyn Fn(&mut Game)) -> Game {
        let mut s = map();
        let mut v = town(BuildingType::Village, 2, 2, 1);
        (v.gold_per_day, v.gold_max, v.mana_per_day, v.mana_max) = (40, 40, 5, 5);
        v.description = desc.into();
        s.buildings = vec![v];
        let mut g = beta_inside(&s);
        g.rng = crate::rules::rng::Rng::new(seed);
        setup(&mut g);
        g.visit_village(0);
        g
    }

    #[test]
    fn beta_wages_take_the_war_economy_cut_and_the_rear_service_30_percent() {
        let g = beta_hero(&[12]);
        let bill = g.bills().0;
        assert!(bill > 0);
        assert_eq!(g.daily_wages(), (bill * 50 + 50) / 100, "WarEconomy alone halves the bill");
        let g = beta_hero(&[12, 10]);
        let bill = g.bills().0;
        assert_eq!(g.daily_wages(), (bill * 50 + 50) / 100, "never both: the WarEconomy wins");
        let g = beta_hero(&[10]);
        let bill = g.bills().0;
        assert_eq!(g.daily_wages(), (bill * 70 + 50) / 100, "the Rear Service alone takes 30%");
        let g = beta_hero(&[4, 4]);
        assert_eq!(g.daily_wages(), g.bills().0, "neither: the bill as it is");
        // A dead WarEconomy does not count: the bill falls to the Rear Service's cut.
        let mut g = beta_hero(&[12, 10]);
        g.squad.iter_mut().find(|u| u.def == UnitId(12)).unwrap().hp = 0;
        let bill = g.bills().0; // the corpse is not billed
        assert_eq!(g.daily_wages(), (bill * 70 + 50) / 100, "a dead WarEconomy: the Rear Service's 30%");
    }

    /// The same cut on the elementals' mana (0x47a3db0); 1.2 takes the whole.
    #[test]
    fn beta_mana_wages_take_the_same_cut() {
        for (units, percent) in [(&[8][..], 100), (&[8, 12], 50), (&[8, 10], 70), (&[8, 10, 12], 50)] {
            let g = beta_hero(units);
            let bill = g.bills().1;
            assert!(bill > 0);
            assert_eq!(g.daily_mana_wages(), (bill * percent + 50) / 100, "{units:?}");
        }
    }

    #[test]
    fn beta_hire_takes_67_percent_with_a_living_war_economy() {
        let g = beta_hero(&[12]);
        // The militia costs 50: (50 × 67 + 50) div 100 = 34.
        assert_eq!(g.hire_price(UnitId(4)).amount, 34);
        let mut g = beta_hero(&[12]);
        g.squad.iter_mut().find(|u| u.def == UnitId(12)).unwrap().hp = 0;
        assert_eq!(g.hire_price(UnitId(4)).amount, 50, "a dead WarEconomy: the full cost");
    }

    #[test]
    fn beta_master_merchant_beats_the_merchant_on_buy_and_sell() {
        // The grand merchant in the army at a −2 market: the amulet (relation 1450) at −45%,
        // the ring (sale base 90) at ×65% — 148, scaled by the −2 price of 1000 (1450).
        let mut s = shop_town(-2);
        s.header.heroes[0] = hero(2, 2, 5000, &[troop(13, 0, 1)]);
        let g = beta_inside(&s);
        assert_eq!(g.buy_price(ItemId(24)), 1450 - 1450 * 45 / 100, "MasterMerchant: −45%");
        let p = 1450; // the −2 relation price of a good of cost 1000
        assert_eq!(g.sell_price(ItemId(23)), 148 * 10 / p * 100 + (148 * 10 % p) * 100 / p, "×65% then the scale");
        // With the Merchant too, the MasterMerchant wins.
        let mut s = shop_town(-2);
        s.header.heroes[0] = hero(2, 2, 5000, &[troop(13, 0, 1), troop(7, 0, 1)]);
        let g = beta_inside(&s);
        assert_eq!(g.buy_price(ItemId(24)), 1450 - 1450 * 45 / 100);
        assert_eq!(g.sell_price(ItemId(23)), 148 * 10 / p * 100 + (148 * 10 % p) * 100 / p);
        // It counts where the Merchant counts: the pack's item, with `merchant_item` on.
        let mut c = beta_content();
        c.items.push(crate::rules::content::ArtefactDef { cost: 300, bonus: Some(Bonus::MasterMerchant), ..ck::item(27, ArtefactType::Ring) });
        let rules = crate::rules::content::ExperimentalRules { merchant_item: true, ..Default::default() };
        // Keep the beta options while rebuilding over the new item list.
        let c = Arc::new(Content::new(c.units, c.items, c.spells, c.options, crate::rules::formation::Formation::WIDE).with_experimental(rules));
        let mut g = Game::from_scenario(c, &shop_town(-2), HeroClass::Knight);
        g.location = Some(0);
        assert!(!g.has_master_merchant());
        assert_eq!(g.buy_price(ItemId(24)), 1450);
        g.pack = vec![ItemId(27)].into();
        assert!(g.has_master_merchant(), "the pack's MasterMerchant counts where the Merchant would");
        assert_eq!(g.buy_price(ItemId(24)), 1450 - 1450 * 45 / 100);
    }

    #[test]
    fn beta_a_dead_merchant_does_not_count_but_community12_keeps_it() {
        // The beta counts the living army units only (0x47a3d00): the dead Merchant takes
        // nothing off the amulet (relation 1450) and adds nothing to the ring's sale.
        let mut s = shop_town(-2);
        s.header.heroes[0] = hero(2, 2, 5000, &[troop(7, 0, 1)]);
        let mut g = beta_inside(&s);
        g.squad.iter_mut().find(|u| u.def == UnitId(7)).unwrap().hp = 0;
        assert!(!g.has_merchant(), "the dead Merchant: the beta does not count it");
        assert_eq!(g.buy_price(ItemId(24)), 1450, "no −30% either");
        let p = 1450;
        assert_eq!(g.sell_price(ItemId(23)), 90 * 10 / p * 100 + (90 * 10 % p) * 100 / p, "and no +50%: the scale of 90 by 1450");
        // Community 1.2 keeps the dead Merchant (the original's rule).
        let mut c = beta_content();
        c.options.build = crate::rules::content::Build::Community12;
        let mut g = Game::from_scenario(Arc::new(c), &s, HeroClass::Knight);
        g.location = Some(0);
        g.squad.iter_mut().find(|u| u.def == UnitId(7)).unwrap().hp = 0;
        assert!(g.has_merchant(), "the dead Merchant counts on Community 1.2");
        assert_eq!(g.buy_price(ItemId(24)), 1450 - 1450 * 30 / 100);
        assert_eq!(g.sell_price(ItemId(23)), 135, "the Merchant's +50%, the scale never runs");
    }

    #[test]
    fn beta_price_tags_change_the_buy_and_the_sell() {
        // The amulet (cost 1000) at a +1 market: the relation price is 1000, the tag takes
        // `(1000 × percent + 50) div 100` of it; бесплатно buys at 0.
        for (tag, want) in [("дорого3", 1700), ("дорого2", 1450), ("дорого1", 1250), ("дешево1", 1000), ("дешево2", 900), ("дешево3", 750), ("бесплатно", 0)] {
            let mut s = shop_town(1);
            s.buildings[0].description = format!("Лавка [{tag}]");
            let g = beta_inside(&s);
            assert_eq!(g.buy_price(ItemId(24)), want, "{tag}");
        }
        // The tag replaces the relation price, it does not multiply on top of it: at +3 the
        // relation price of the amulet is 750, the tag дорого3 still gives 1700.
        let mut s = shop_town(3);
        s.buildings[0].description = "[дорого3]".into();
        let g = beta_inside(&s);
        assert_eq!(g.buy_price(ItemId(24)), 1700);
        // The sell (ring 23, sale base 90): the tag scales it by the price here of a good of
        // cost 1000 — дорого3/2/1 by 1700/1450/1250, дешево2/3 up to the cap, бесплатно at 0.
        for (tag, want) in [("дорого3", 52), ("дорого2", 62), ("дорого1", 72), ("дешево1", 90), ("дешево2", 100), ("дешево3", 120), ("дорого", 52), ("дёшево", 120)] {
            let mut s = shop_town(1);
            s.buildings[0].description = format!("Лавка [{tag}]");
            let g = beta_inside(&s);
            assert_eq!(g.sell_price(ItemId(23)), want, "{tag}");
        }
        let mut s = shop_town(1);
        s.buildings[0].description = "[бесплатно]".into();
        let g = beta_inside(&s);
        assert_eq!(g.sell_price(ItemId(23)), 0, "бесплатно sells at 0");
        // The tag replaces the relation price, then the MasterMerchant takes its cuts: the
        // buy (1000 × 170 + 50) div 100 = 1700 at −45%; the sell takes ×65% and the scale.
        let mut s = shop_town(-2);
        s.buildings[0].description = "[дорого3]".into();
        s.header.heroes[0] = hero(2, 2, 5000, &[troop(13, 0, 1)]);
        let g = beta_inside(&s);
        assert_eq!(g.buy_price(ItemId(24)), 1700 - 1700 * 45 / 100);
        // The sell: 90 + 58 = 148, scaled by the tag's 1700.
        let p = 1700;
        assert_eq!(g.sell_price(ItemId(23)), 148 * 10 / p * 100 + (148 * 10 % p) * 100 / p);
        // The cap branch: the scaled-up sale may not pass the item's own price here less
        // the merchant's cut, but never falls below what the merchant left.
        let mut s = shop_town(1);
        s.buildings[0].description = "[дешево3]".into();
        s.header.heroes[0] = hero(2, 2, 5000, &[troop(7, 0, 1)]);
        let g = beta_inside(&s);
        // The Merchant: 90 + 45 = 135, the scale by 750 gives 180; the cap is 225 − 67,
        // and max(158, 135) = 158.
        assert_eq!(g.sell_price(ItemId(23)), 158);
        let mut s = shop_town(1);
        s.buildings[0].description = "[дешево3]".into();
        s.header.heroes[0] = hero(2, 2, 5000, &[troop(13, 0, 1)]);
        let g = beta_inside(&s);
        // The MasterMerchant: 148, the scale gives 197; the cap is 225 − 101, and
        // max(124, 148) = 148.
        assert_eq!(g.sell_price(ItemId(23)), 148);
        // Above 10,000,000 the tag takes the cost itself, whatever the product.
        let mut c = beta_content();
        c.items.push(crate::rules::content::ArtefactDef { cost: 10_000_000, ..ck::item(28, ArtefactType::Ring) });
        c.items.push(crate::rules::content::ArtefactDef { cost: 10_000_001, ..ck::item(29, ArtefactType::Ring) });
        // Keep the beta options while rebuilding over the new item list.
        let c = Arc::new(Content::new(c.units, c.items, c.spells, c.options, crate::rules::formation::Formation::WIDE));
        let mut s = shop_town(-3);
        s.buildings[0].description = "[дорого3]".into();
        let mut g = Game::from_scenario(c, &s, HeroClass::Knight);
        g.location = Some(0);
        // At 10,000,000 the product still goes: (10,000,000 × 170 + 50) div 100; one above
        // it, the cost itself.
        assert_eq!(g.buy_price(ItemId(28)), 17_000_000);
        assert_eq!(g.buy_price(ItemId(29)), 10_000_001);
        // Hiring and healing are untouched by the price tags.
        let mut s = shop_town(1);
        s.buildings[0].description = "[дорого3]".into();
        let mut g = beta_inside(&s);
        assert_eq!(g.hire_price(UnitId(4)).amount, 50, "no WarEconomy: the full cost");
        g.squad[1].hp = 5;
        assert!(g.heal_price(1).is_some(), "healing works as always");
    }

    #[test]
    fn beta_tagged_restock_places_the_written_goods() {
        // The room: min(3, 12) − 1 fixed (the amulet) = 2. "[обязательно 21] [запрет 20]":
        // the forbid keeps the sword 20 out of every candidate list; the thin lists reach
        // the wide search (0x48b480e), which supplies the rings 21 and 23, and both drawn
        // places take the ring 21 — the must 21 already stands on a place, so nothing is
        // added and no forbidden good is ever drawn.
        let g = tagged_restock("[обязательно 21] [запрет 20]", 1);
        let places = places_of(&g);
        assert_eq!(places[0], Some((24, true)), "the fixed good keeps its place");
        assert_eq!(places[1], Some((21, false)));
        assert_eq!(places[2], Some((21, false)), "the wide search stocked the ring twice");
        assert!(places[3..].iter().all(|p| p.is_none()), "{places:?}");
        // "[только 20] [запрет 20]": the only number is forbidden, so the only list stays
        // empty and the cleanup empties every random place — only the fixed good remains.
        let g = tagged_restock("[только 20] [запрет 20]", 1);
        let places = places_of(&g);
        assert_eq!(places[0], Some((24, true)));
        assert!(places[1..].iter().all(|p| p.is_none()), "{places:?}");
        // "[обязательно 20] [запрет 20]": a must wins over the forbid — the cleanup ran
        // before the must list, so the written 20 replaces a random good and stays.
        let g = tagged_restock("[обязательно 20] [запрет 20]", 1);
        let places = places_of(&g);
        assert_eq!(places[0], Some((24, true)));
        assert_eq!(places[1], Some((21, false)), "the other random good stays");
        assert_eq!(places[2], Some((20, false)), "the must replaced a random good");
    }

    #[test]
    fn beta_tagged_restock_expands_kinds_and_cleans_the_forbidden_out() {
        // "[обязательно 21] [обязательно кольца] [запрет 23]": the forbid keeps the ring 23
        // out of the lists, the wide search supplies the sword 20 and the ring 21, and both
        // drawn places take the 20. The must 21 is not on a place and the room is full: it
        // replaces a random good. The must кольца resolves to the ring now standing on a
        // place (21) — already there, nothing is done.
        let g = tagged_restock("[обязательно 21] [обязательно кольца] [запрет 23]", 1);
        let places = places_of(&g);
        assert_eq!(places[1], Some((20, false)));
        assert_eq!(places[2], Some((21, false)), "the must number replaced a random good");
        assert!(places[3..].iter().all(|p| p.is_none()), "{places:?}");
        // "[обязательно кольца] [запрет 23]": no ring stands on a place, so the kind draws
        // from its candidates (0x48b3aed) — the rings 21 and 25; the drawn 25 replaces a
        // random good, the trinket stocked under 50.
        let g = tagged_restock("[обязательно кольца] [запрет 23]", 1);
        let places = places_of(&g);
        assert_eq!(places[1], Some((20, false)), "the sword the restock drew stays");
        assert_eq!(places[2], Some((25, false)), "the kind's pick replaced a random good");
        // A must entry has no limit and a fixed place counts as a place: the amulet 24
        // written again already stands on its fixed place, so nothing is added — whatever
        // the window's width (the limit is the only list's, 0x48b49dc).
        let mut s = shop_town(2);
        s.buildings[0].price_max = 600; // the window 50..600
        let mut g = beta_inside(&s);
        g.world.locations[0].description = "[обязательно 24]".into();
        g.world.locations[0].shop.as_mut().unwrap().timer = 1;
        g.rng = crate::rules::rng::Rng::new(1);
        g.restock_market(0);
        let places = places_of(&g);
        assert_eq!(places[0], Some((24, true)));
        assert_eq!(places[1], Some((23, false)), "what the plain restock drew stays");
        assert_eq!(places[2], Some((20, false)));
        // Below 500 too: the must 24 stands on the fixed place, nothing is added.
        let g = tagged_restock("[обязательно 24]", 1);
        let places = places_of(&g);
        assert_eq!(places[0], Some((24, true)));
        assert_eq!(places[1], Some((23, false)));
        assert_eq!(places[2], Some((20, false)));
    }

    /// A shelf with an item the install does not have: the tags pass it over (Razdor's guard),
    /// and a village's word in a shop's list asks for no good.
    #[test]
    fn beta_tags_pass_over_an_unknown_item_on_the_shelf() {
        use crate::rules::world::Good;
        let mut g = beta_inside(&shop_town(2));
        g.world.locations[0].description = "[обязательно кольца, меха] [запрет доспехи]".into();
        let shop = g.world.locations[0].shop.as_mut().unwrap();
        shop.timer = 1;
        shop.places[0] = Some(Good { item: ItemId(900), fixed: true });
        g.restock_market(0);
        assert!(places_of(&g).iter().flatten().all(|&(id, _)| id != 900));
    }

    #[test]
    fn beta_village_offers_answer_the_written_kinds() {
        use crate::rules::economy::VillageOffer;
        // "[обязательно заклинание]": the must kind asks for the blessing, whatever the
        // rolls: one random pick of the one candidate, no conditions, no "last" check.
        for seed in 0..20 {
            let g = visit_beta_village("[обязательно заклинание]", seed, &|_| {});
            assert_eq!(g.village_offer(), Some(VillageOffer::Blessing), "seed {seed}");
        }
        // The witch with no spells: the must path asks no conditions (the plain roll would).
        let g = visit_beta_village("[обязательно маги]", 3, &|_| {});
        assert_eq!(g.village_offer(), Some(VillageOffer::Witch));
        // «жалованье» asks the innkeeper only (0x4000): always him, whatever the rolls.
        for seed in 0..50 {
            let g = visit_beta_village("[обязательно жалованье]", seed, &|_| {});
            assert_eq!(g.village_offer(), Some(VillageOffer::Innkeeper), "seed {seed}");
        }
        // «бонус» asks all the kinds (0x7c00): one of the five, whatever the conditions.
        for seed in 0..50 {
            let g = visit_beta_village("[обязательно бонус]", seed, &|_| {});
            assert!(g.village_offer().is_some(), "seed {seed}");
        }
        // "only" does not matter on the must path: the written kind stands whatever the
        // only list says.
        let g = visit_beta_village("[обязательно заклинание] [только шкуры]", 3, &|_| {});
        assert_eq!(g.village_offer(), Some(VillageOffer::Blessing));
        // A forbid of another kind leaves the pick alone.
        let g = visit_beta_village("[обязательно заклинание] [запрет шкуры]", 7, &|_| {});
        assert_eq!(g.village_offer(), Some(VillageOffer::Blessing));
        // "[запрет ...]" takes the kind out of the candidates: must blessing + forbid
        // blessing leaves none, the visit falls back to the plain rolls — where the forbid
        // cancels the blessing too.
        let mut seen = std::collections::BTreeMap::new();
        for seed in 0..400 {
            let g = visit_beta_village("[обязательно заклинание] [запрет заклинание]", seed, &|_| {});
            *seen.entry(g.village_offer()).or_insert(0) += 1;
        }
        assert!(seen.len() > 1, "the plain rolls ran, not only the written kind: {seen:?}");
        assert!(!seen.contains_key(&Some(VillageOffer::Blessing)), "the forbid cancels the blessing on the plain roll too: {seen:?}");
        // The plain roll's offer is cancelled by the tags: a seed whose plain visit offers
        // the blessing, then forbid it, then an only list that holds it.
        let seed = (0..1000u32).find(|s| visit_beta_village("", *s, &|_| {}).village_offer() == Some(VillageOffer::Blessing)).expect("some seed offers the blessing");
        let g = visit_beta_village("[запрет заклинание]", seed, &|_| {});
        assert_eq!(g.village_offer(), None, "the forbid cancels the rolled blessing");
        let g = visit_beta_village("[только шкуры]", seed, &|_| {});
        assert_eq!(g.village_offer(), None, "the only list lacks the rolled blessing");
        let g = visit_beta_village("[только заклинание]", seed, &|_| {});
        assert_eq!(g.village_offer(), Some(VillageOffer::Blessing), "the only list holds it");
        // The furs need a pack of at most 24: with a full one the must path has no
        // candidate and the plain rolls run (they refuse the furs too).
        let full = |g: &mut Game| {
            g.pack = (0..25).map(|_| ItemId(21)).collect::<Vec<_>>().into();
        };
        for seed in 0..100 {
            let g = visit_beta_village("[обязательно шкуры]", seed, &full);
            assert_ne!(g.village_offer(), Some(VillageOffer::Furs), "seed {seed}");
        }
        for seed in 0..20 {
            let g = visit_beta_village("[обязательно шкуры]", seed, &|_| {});
            assert_eq!(g.village_offer(), Some(VillageOffer::Furs), "seed {seed}");
        }
    }

    #[test]
    fn community12_keeps_the_old_rules_with_the_tags_written() {
        use crate::rules::economy::VillageOffer;
        // The same content, the Community 1.2 build: the tags are plain text everywhere.
        let mut c = beta_content();
        c.options.build = crate::rules::content::Build::Community12;
        let c = Arc::new(c);
        // Wages: the WarEconomy unit cuts nothing; the hiring takes no ×67 either.
        let mut s = map();
        s.header.heroes[0] = hero(2, 2, 1000, &[troop(12, 0, 1)]);
        let mut g = Game::from_scenario(c.clone(), &s, HeroClass::Knight);
        g.location = Some(0);
        assert_eq!(g.daily_wages(), g.bills().0, "WarEconomy: no cut on Community 1.2");
        assert_eq!(g.hire_price(UnitId(4)).amount, 50);
        // Prices: no tag, no MasterMerchant cut; the Merchant still takes its −30%.
        let mut s = shop_town(-2);
        s.buildings[0].description = "[дорого3]".into();
        s.header.heroes[0] = hero(2, 2, 5000, &[troop(13, 0, 1), troop(7, 0, 1)]);
        let mut g = Game::from_scenario(c.clone(), &s, HeroClass::Knight);
        g.location = Some(0);
        assert_eq!(g.buy_price(ItemId(24)), 1450 - 1450 * 30 / 100, "the Merchant, not the MasterMerchant");
        assert_eq!(g.sell_price(ItemId(23)), 135, "the Merchant's +50%, not the mirrored factor");
        // The restock: the tagged description stocks as it always did.
        let mut s = shop_town(2);
        s.buildings[0].description = "[обязательно: 21] [нельзя: 20]".into();
        let g = Game::from_scenario(c.clone(), &s, HeroClass::Knight);
        let stock = g.market_here().unwrap();
        assert_eq!(stock.len(), 3);
        assert!(stock[1..].iter().all(|i| [20, 23].contains(&i.0)), "{stock:?}");
        // The village: the plain rolls, the written kind not answered.
        let mut s = map();
        let mut v = town(BuildingType::Village, 2, 2, 1);
        (v.gold_per_day, v.gold_max, v.mana_per_day, v.mana_max) = (40, 40, 5, 5);
        v.description = "[заклинание]".into();
        s.buildings = vec![v];
        let mut seen = std::collections::BTreeMap::new();
        for seed in 0..200 {
            let mut g = Game::from_scenario(c.clone(), &s, HeroClass::Knight);
            g.location = Some(0);
            g.rng = crate::rules::rng::Rng::new(seed);
            g.visit_village(0);
            *seen.entry(g.village_offer()).or_insert(0) += 1;
        }
        assert!(seen.contains_key(&Some(VillageOffer::Blessing)), "the blessing still comes: {seen:?}");
        assert!(seen.len() > 1, "not always the written kind: {seen:?}");
    }

    #[test]
    fn beta_forbid_keeps_its_goods_out_of_every_list() {
        // "[запрет 21] [запрет кольца]" (0x48b480e): the number and the kind forbid every
        // ring. The candidate lists stay thin and the wide search runs — it leaves the
        // forbidden goods out while k <= 16 and stops at k = 2 with the sword and the
        // amulet, so no ring is ever drawn, whatever the rolls.
        for seed in 0..200u32 {
            let g = tagged_restock("[запрет 21] [запрет кольца]", seed);
            let places = places_of(&g);
            for id in [21, 23, 25] {
                assert!(places.iter().all(|p| p.is_none_or(|(i, _)| i != id)), "seed {seed}: {id} in {places:?}");
            }
            assert!(places.iter().any(|p| p.is_some_and(|(_, f)| !f)), "seed {seed}: the restock stocked nothing: {places:?}");
        }
    }

    #[test]
    fn beta_must_number_below_the_window_is_placed_exactly_once() {
        // "[обязательно 21]": the ring worth 40 is below the window 50..400, so the plain
        // restock never draws it; the must places it instead — the room (2) is full of the
        // drawn goods, so it replaces one of them (0x48b49dc). Exactly once, whatever the
        // rolls.
        for seed in 0..200u32 {
            let g = tagged_restock("[обязательно 21]", seed);
            let places = places_of(&g);
            assert_eq!(places.iter().filter(|p| p.is_some_and(|(i, _)| i == 21)).count(), 1, "seed {seed}: {places:?}");
        }
    }

    #[test]
    fn beta_must_kind_resolving_to_a_fixed_good_adds_nothing() {
        // "[обязательно амулеты]": a place (a fixed one too) already holds an amulet — the
        // fixed 24 — so the kind resolves to it and, being already on a place, nothing is
        // done (0x48b49dc). The stocking stays what the plain restock drew at the same seed.
        for seed in 0..50u32 {
            let (a, b) = (tagged_restock("[обязательно амулеты]", seed), tagged_restock("", seed));
            assert_eq!(places_of(&a), places_of(&b), "seed {seed}");
        }
    }

    #[test]
    fn beta_must_list_stops_when_no_random_good_is_left_to_replace() {
        // "[обязательно 21 25 20]" with the room 2: the 21 and the 25 replace the two drawn
        // goods; the 20 then finds no random good that is not an earlier resolved must
        // entry, and the must handling stops — the 20 never appears (0x48b49dc).
        for seed in 0..100u32 {
            let g = tagged_restock("[обязательно 21 25 20]", seed);
            let places = places_of(&g);
            let has = |id: u32| places.iter().any(|p| p.is_some_and(|(i, _)| i == id));
            assert!(has(21) && has(25) && !has(20), "seed {seed}: {places:?}");
        }
    }

    #[test]
    fn beta_only_list_fills_the_room_up_to_its_limit() {
        // "[только 20 23]" (0x48b49dc): the cleanup empties every random place, then the
        // only list — the numbers in ascending order — fills the room. The limit is two
        // with a window up to 500, one above it.
        for seed in 0..20u32 {
            // The window 50..400: the limit is two, the room two.
            let g = tagged_restock("[только 20 23]", seed);
            let places = places_of(&g);
            assert!(places[1].is_some_and(|(i, _)| [20, 23].contains(&i)), "seed {seed}: {places:?}");
            assert!(places[2].is_some_and(|(i, _)| [20, 23].contains(&i)), "seed {seed}: {places:?}");
            assert!(places[3..].iter().all(|p| p.is_none()), "seed {seed}: {places:?}");
        }
        // The window 50..501: the limit is one, each number stocked once.
        for seed in 0..20u32 {
            let mut s = shop_town(2);
            s.buildings[0].price_max = 501;
            let mut g = beta_inside(&s);
            g.world.locations[0].description = "[только 20 23]".into();
            g.world.locations[0].shop.as_mut().unwrap().timer = 1;
            g.rng = crate::rules::rng::Rng::new(seed);
            g.restock_market(0);
            let places = places_of(&g);
            let count = |id: u32| places.iter().filter(|p| p.is_some_and(|(i, _)| i == id)).count();
            assert_eq!(count(20), 1, "seed {seed}: {places:?}");
            assert_eq!(count(23), 1, "seed {seed}: {places:?}");
        }
        // The room 3 (random 4) with the limit one: the list runs out after the two numbers
        // and the last place of the room stays empty.
        let mut s = shop_town(2);
        s.buildings[0].random_artifacts_for_sale = 4;
        s.buildings[0].price_max = 501;
        let mut g = beta_inside(&s);
        g.world.locations[0].description = "[только 20 23]".into();
        g.world.locations[0].shop.as_mut().unwrap().timer = 1;
        g.rng = crate::rules::rng::Rng::new(1);
        g.restock_market(0);
        let places = places_of(&g);
        assert_eq!(places[0], Some((24, true)));
        assert!(places[1].is_some_and(|(i, _)| [20, 23].contains(&i)), "{places:?}");
        assert!(places[2].is_some_and(|(i, _)| [20, 23].contains(&i)), "{places:?}");
        assert_ne!(places[1], places[2], "{places:?}");
        assert!(places[3..].iter().all(|p| p.is_none()), "{places:?}");
    }

    #[test]
    fn beta_only_tag_with_nothing_in_it_empties_the_random_places() {
        // "[только 5000]": the number is out of range and dropped, but the tag counts — an
        // "only" with an empty list. The cleanup empties every random place and the empty
        // list fills nothing: only the fixed good remains (0x48b49dc).
        for seed in 0..20u32 {
            let g = tagged_restock("[только 5000]", seed);
            let places = places_of(&g);
            assert_eq!(places[0], Some((24, true)), "seed {seed}");
            assert!(places[1..].iter().all(|p| p.is_none()), "seed {seed}: {places:?}");
        }
    }

    #[test]
    fn beta_only_kind_fills_the_places_with_its_candidates() {
        // "[только зелья]": the potion is the market's one candidate of the kind (0x48b3aed,
        // the window never widens past it), and with the limit two it is stocked twice —
        // the cleanup had emptied the drawn goods (0x48b49dc).
        for seed in 0..20u32 {
            let g = tagged_restock("[только зелья]", seed);
            let places = places_of(&g);
            assert_eq!(places[0], Some((24, true)), "seed {seed}");
            assert_eq!(places[1], Some((22, false)), "seed {seed}");
            assert_eq!(places[2], Some((22, false)), "seed {seed}");
            assert!(places[3..].iter().all(|p| p.is_none()), "seed {seed}: {places:?}");
        }
    }

    #[test]
    fn beta_wide_search_stocks_nothing_when_no_good_fits() {
        // A market whose goods are all of the kinds it never stocks (potions and "other"):
        // every candidate list stays empty, the twentieth thin one in a row and the rebuild
        // after a ran-down list both reach the wide search (0x48b480e), and the wide search
        // finds nothing in all 33 rounds — its empty last list stocks nothing.
        let mut c = beta_content();
        c.items = vec![
            crate::rules::content::ArtefactDef { cost: 60, ..ck::item(22, ArtefactType::Potion) },
            crate::rules::content::ArtefactDef { cost: 1000, ..ck::item(135, ArtefactType::Item) },
        ];
        let c = Arc::new(Content::new(c.units, c.items, c.spells, c.options, crate::rules::formation::Formation::WIDE));
        for seed in 0..3u32 {
            let s = shop_town(2);
            let mut g = Game::from_scenario(c.clone(), &s, HeroClass::Knight);
            g.location = Some(0);
            g.world.locations[0].shop.as_mut().unwrap().timer = 1;
            g.rng = crate::rules::rng::Rng::new(seed);
            g.restock_market(0);
            let places = places_of(&g);
            assert!(places.iter().all(|p| p.is_none()), "seed {seed}: {places:?}");
        }
    }

    #[test]
    fn beta_price_tag_alone_leaves_the_restock_as_it_was() {
        // A price tag answers the prices, not the stocking: "[дорого3]" and "[бесплатно]"
        // restock exactly as the plain description does at the same seed.
        for seed in 0..50u32 {
            let (a, b, c) = (tagged_restock("[дорого3]", seed), tagged_restock("[бесплатно]", seed), tagged_restock("", seed));
            assert_eq!(places_of(&a), places_of(&c), "seed {seed}: дорого3");
            assert_eq!(places_of(&b), places_of(&c), "seed {seed}: бесплатно");
        }
    }

    // ---------------------------------------------------------------------------------------
    // Community Update beta 1.2.1, map function 32 (0x48b5d84): the building editor's marks
    // and rules at a restock — a good an event placed stays until bought, the building's own
    // rules 8 and 9 answer the restock like the description's tags do.
    // ---------------------------------------------------------------------------------------

    /// A market with no goods and no random places: the map load leaves it without a shop.
    fn bare_market() -> Scenario {
        let mut s = map();
        s.buildings = vec![town(BuildingType::Market, 2, 2, 2)];
        s
    }

    /// The beta market of `shop_town(2)` with the beta function 32's `setup` run on it, then
    /// restocked at the rng state `seed` (the load's own restock already ran).
    fn f32_restock(setup: &dyn Fn(&mut Game), seed: u32) -> Game {
        let mut g = beta_inside(&shop_town(2));
        setup(&mut g);
        g.world.locations[0].shop.as_mut().unwrap().timer = 1;
        g.rng = crate::rules::rng::Rng::new(seed);
        g.restock_market(0);
        g
    }

    #[test]
    fn beta_function_32_rule_eight_replaces_the_only_kinds_at_a_restock() {
        // Two rules 8 — the amulet (m 7) and the ring (m 8): the union of their kinds
        // replaces the «only» tag's kinds and numbers (0x48b5d84), so "[только 20]" stocks
        // no sword: the rings' candidates [21, 23] fill the room two (the window 50..400
        // keeps the limit two), the fixed amulet stays.
        for seed in 0..20u32 {
            let g = f32_restock(
                &|g: &mut Game| {
                    g.world.locations[0].description = "[только 20]".into();
                    g.edit_building(1, 8, 7, &[], &[]);
                    g.edit_building(1, 8, 8, &[], &[]);
                },
                seed,
            );
            let places = places_of(&g);
            assert_eq!(places[0], Some((24, true)), "seed {seed}");
            assert!(places[1].is_some_and(|(i, _)| [21, 23].contains(&i)), "seed {seed}: {places:?}");
            assert!(places[2].is_some_and(|(i, _)| [21, 23].contains(&i)), "seed {seed}: {places:?}");
            assert!(places[3..].iter().all(|p| p.is_none()), "seed {seed}: {places:?}");
        }
        // The control: the same description without the rules stocks the sword twice — the
        // only list's number, the window's limit two.
        for seed in 0..20u32 {
            let g = tagged_restock("[только 20]", seed);
            let places = places_of(&g);
            assert_eq!(places[0], Some((24, true)), "seed {seed}");
            assert_eq!(places[1], Some((20, false)), "seed {seed}: {places:?}");
            assert_eq!(places[2], Some((20, false)), "seed {seed}: {places:?}");
            assert!(places[3..].iter().all(|p| p.is_none()), "seed {seed}: {places:?}");
        }
    }

    #[test]
    fn beta_function_32_rule_nine_keeps_its_kinds_out_of_the_restock() {
        // A rule 9 (the ring, m 8) joins the forbidden kinds of the tags (0x48b5d84): no
        // ring reaches a place. The plain lists stay thin without the rings, the twentieth
        // thin one in a row reaches the wide search (0x48b480e), which stocks the sword or
        // the amulet.
        let mut sword = false;
        for seed in 0..20u32 {
            let g = f32_restock(&|g: &mut Game| g.edit_building(1, 9, 8, &[], &[]), seed);
            let places = places_of(&g);
            assert_eq!(places[0], Some((24, true)), "seed {seed}");
            assert!(places[1].is_some_and(|(i, _)| [20, 24].contains(&i)), "seed {seed}: {places:?}");
            assert!(places[2].is_some_and(|(i, _)| [20, 24].contains(&i)), "seed {seed}: {places:?}");
            assert!(places[3..].iter().all(|p| p.is_none()), "seed {seed}: {places:?}");
            sword |= places[1..3].iter().any(|p| p.is_some_and(|(i, _)| i == 20));
        }
        assert!(sword, "the sword reaches a place on some seed");
    }

    #[test]
    fn beta_function_32_must_and_rule_nine_place_the_must_good_once() {
        // "[обязательно 21]" with a rule 9 (the ring, m 8): the drawn goods stay out of the
        // rings, and the must 21 — itself a ring — replaces one drawn good (0x48b49dc):
        // exactly one 21 on the shelf, the other random good a sword or an amulet.
        for seed in 0..20u32 {
            let g = f32_restock(
                &|g: &mut Game| {
                    g.world.locations[0].description = "[обязательно 21]".into();
                    g.edit_building(1, 9, 8, &[], &[]);
                },
                seed,
            );
            let places = places_of(&g);
            assert_eq!(places[0], Some((24, true)), "seed {seed}");
            assert_eq!(places.iter().filter(|p| p.is_some_and(|(i, _)| i == 21)).count(), 1, "seed {seed}: {places:?}");
            assert!(places[1..3].iter().flatten().all(|&(i, _)| [20, 21, 24].contains(&i)), "seed {seed}: {places:?}");
            assert!(places[3..].iter().all(|p| p.is_none()), "seed {seed}: {places:?}");
        }
    }

    #[test]
    fn beta_function_32_marked_goods_survive_three_restocks() {
        // A good placed by an event stays until bought, as a fixed one does (0x48b5d84):
        // the marked trinket never moves through three restocks, which redraw the unmarked
        // goods around it — one good per restock, the random count less the fixed and the
        // marked ones.
        let mut g = beta_inside(&shop_town(2));
        assert_eq!(places_of(&g)[0], Some((24, true)), "the load's restock stocked the fixed amulet");
        g.edit_building(1, 0, 0, &[25], &[]);
        let marked = g.world.locations[0].shop.as_ref().unwrap().places[3];
        assert_eq!(marked, Some(crate::rules::world::Good { item: ItemId(25), fixed: true }));
        for day in 1..=3 {
            g.world.locations[0].shop.as_mut().unwrap().timer = 1;
            g.restock_market(0);
            let places = &g.world.locations[0].shop.as_ref().unwrap().places;
            assert_eq!(places[0], Some(crate::rules::world::Good { item: ItemId(24), fixed: true }), "day {day}");
            assert_eq!(places[3], marked, "day {day}: the marked good stays");
            let stock = places.iter().filter(|p| p.as_ref().is_some_and(|g| !g.fixed)).count();
            assert_eq!(stock, 1, "day {day}: one random good redrawn, {places:?}");
        }
    }

    #[test]
    fn beta_function_32_twelve_marked_goods_and_a_thirteenth() {
        // g 3 empties the goods and the market stands on its random places (shop_town's 3,
        // 0x48b5d84); twelve event goods fill all twelve places, each marked; the
        // thirteenth finds no free place and no unmarked good to go over: it is dropped.
        let mut g = beta_inside(&shop_town(2));
        g.edit_building(1, 3, 0, &[], &[]);
        assert!(g.world.locations[0].shop.as_ref().unwrap().places.iter().all(|p| p.is_none()), "g 3 emptied the goods, the market stands on the random places");
        let adds: [u16; 12] = [20, 21, 22, 23, 24, 25, 135, 20, 21, 22, 23, 24];
        g.edit_building(1, 0, 0, &adds, &[]);
        let places = g.world.locations[0].shop.as_ref().unwrap().places.clone();
        for (k, &item) in adds.iter().enumerate() {
            assert_eq!(places[k], Some(crate::rules::world::Good { item: ItemId(item as u32), fixed: true }), "place {k}");
        }
        // The thirteenth: no free place, no unmarked good to go over — dropped.
        g.edit_building(1, 0, 0, &[25], &[]);
        assert_eq!(g.world.locations[0].shop.as_ref().unwrap().places, places);
    }

    #[test]
    fn beta_function_32_goods_go_over_the_last_unmarked_one() {
        // A bare market (the map load left it without a shop) with g 4 m 1: one random
        // place, the install's own default for the 0 highest price, one unmarked good drawn
        // into the first place (0x48b5d84). Twelve event goods fill the eleven free places;
        // the twelfth goes over the last unmarked good — the drawn one — and is marked.
        let mut g = beta_inside(&bare_market());
        assert!(g.world.locations[0].shop.is_none(), "the bare market stands without a shop");
        g.edit_building(1, 4, 1, &[], &[]);
        let shop = g.world.locations[0].shop.as_ref().unwrap();
        assert_eq!(shop.random, 1);
        assert_eq!(shop.price, (0, 1000), "the dearest item's Cost is the default");
        let drawn = shop.places[0].expect("the restock stocked one good");
        assert!(!drawn.fixed);
        assert!([20, 21, 23, 24].contains(&drawn.item.0), "{drawn:?}");
        // Twelve adds: the eleven free places take the first eleven, the twelfth goes over
        // the drawn good.
        let adds: [u16; 12] = [20, 21, 22, 24, 25, 135, 20, 21, 22, 24, 25, 23];
        g.edit_building(1, 0, 0, &adds, &[]);
        let places = g.world.locations[0].shop.as_ref().unwrap().places.clone();
        assert_eq!(places[0], Some(crate::rules::world::Good { item: ItemId(23), fixed: true }), "the twelfth went over the drawn good");
        for (k, &item) in adds[..11].iter().enumerate() {
            assert_eq!(places[k + 1], Some(crate::rules::world::Good { item: ItemId(item as u32), fixed: true }), "place {}", k + 1);
        }
    }
}

#[cfg(test)]
mod real_maps {
    //! Checks against the player's install; skipped without `RAZDOR_DT_DIR`. Only numbers
    //! and ids are compared, all read from the player's files.
    use std::sync::Arc;

    use super::*;
    use crate::dt::install::DtInstall;
    use crate::rules::content::{Content, HeroClass, ItemId, UnitId};
    use crate::rules::world::LocationKind;

    #[test]
    fn rk1_home_castle_and_the_first_friendly_church_offer_their_file_stock() {
        let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
        let dt = DtInstall::load(std::path::Path::new(&dir)).expect("install loads");
        let c = Arc::new(Content::from_dt(&dt));
        let s = dt.maps.iter().find(|m| m.name.starts_with("РК1")).unwrap().load().unwrap();
        let mut g = Game::from_scenario(c.clone(), &s, HeroClass::Knight);
        g.world.armies.clear();

        // Messages on the way stop the walk, and the fog hides the far ground: walk on.
        let walk_into = |g: &mut Game, l: usize| {
            for _ in 0..10 {
                if g.location == Some(l) {
                    break;
                }
                g.walk_through_fog(g.world.locations[l].tile);
            }
            assert_eq!(g.location, Some(l), "arrived");
        };

        // His own castle, next to his start: barracks with the file's stock, a garrison.
        let home = g.world.locations.iter().position(|l| l.owned() && l.kind == LocationKind::Castle).expect("a home castle");
        walk_into(&mut g, home);
        let b = &s.buildings[home];
        assert!(g.world.locations[home].owned());
        assert_eq!(g.tabs_here()[..3], [Tab::MainHall, Tab::Barracks, Tab::Garrison]);
        let file: Vec<(u32, i32, i32)> = b
            .barracks
            .iter()
            .filter(|r| r.unit != 0)
            .map(|r| (r.unit as u32, r.start_count as i32, r.max_count.max(r.start_count) as i32))
            .collect();
        let ours: Vec<(u32, i32, i32)> = g.world.locations[home].recruits.iter().map(|r| (r.unit.0, r.stock.unwrap(), r.max)).collect();
        assert_eq!(ours, file);

        // Walk into the nearest friendly building that hires.
        let (l, _) = g
            .world
            .nearest_location(g.tile(), |l| l.hires(&g.content) && !l.hostile() && !l.owned() && l.kind != LocationKind::Castle)
            .expect("a friendly town or church");
        walk_into(&mut g, l);
        let b = &s.buildings[l];
        let tabs = g.tabs_here();
        assert!(tabs.contains(&Tab::Barracks));
        let offered: Vec<UnitId> = b.barracks.iter().filter(|r| r.unit != 0 && r.start_count > 0).map(|r| UnitId(r.unit as u32)).collect();
        assert_eq!(g.recruits_here(), offered);
        if b.random_artifacts_for_sale > 0 || b.artifacts().next().is_some() {
            assert!(tabs.contains(&Tab::Market));
            let stock = g.market_here().unwrap();
            let fixed: Vec<ItemId> = b.artifact_slots[..12].iter().filter(|&&i| i != 0).map(|&i| ItemId(i as u32)).filter(|&i| c.try_item(i).is_some()).collect();
            // The building's count includes the fixed goods; towns add healing potions first.
            let mut r = b.random_artifacts_for_sale as i32 - fixed.len() as i32;
            if g.world.locations[l].kind == LocationKind::Town {
                r -= r / 5 + 1;
            }
            assert!(fixed.iter().all(|i| stock.contains(i)));
            assert!(stock.len() <= 12, "{stock:?}");
            let potions = |i: &ItemId| (98..=100).contains(&i.0) || crate::rules::economy::TOWN_EXTRAS.contains(&i.0);
            // With more than one good to draw the bands stay in the window the load set.
            let shop = g.world.locations[l].shop.as_ref().unwrap();
            let (lo, hi) = (shop.price.0.max(5), shop.price.1.min(5000) + 1);
            for item in stock.iter().filter(|i| r > 1 && !fixed.contains(i) && !potions(i)) {
                let cost = c.item(*item).cost;
                assert!((lo.min(hi)..=hi).contains(&cost), "{cost} outside the range");
            }
            let loc = &g.world.locations[l];
            for &item in &stock {
                let want = crate::rules::economy::relation_price(c.item(item).cost, loc.attitude, loc.owned());
                let want = if g.has_merchant() { crate::rules::economy::merchant_price(want) } else { want };
                assert_eq!(g.buy_price(item), want);
            }
        }
        // "Impossible difficulty" is on in this install: F = 100.
        assert_eq!(g.difficulty(), 100);
        let wounded = g.squad.iter().position(|u| u.alive()).unwrap();
        let u = &mut g.squad[wounded];
        let max = u.max_hp(&c);
        u.hp = max / 2;
        let cost = c.unit(u.def).cost as i64;
        let want = crate::rules::economy::round_ratio((max - max / 2) as i64 * cost * c.options.healing_const as i64, max as i64 * 100).max(1);
        if g.heals_here() {
            assert_eq!(g.heal_price(wounded).map(|p| p.amount as i64), Some(want));
        }
        let spells: Vec<u32> = b.spells_for_sale.iter().filter(|&&x| x != 0).map(|&x| x as u32).collect();
        assert_eq!(g.spells_here().iter().map(|sp| sp.id).collect::<Vec<_>>(), spells);
        assert_eq!(tabs.contains(&Tab::Sanctuary), !spells.is_empty());
    }
}
