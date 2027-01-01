//! The beta's wide map numbers put to use (Community Update beta 1.2.1): the "DTWX" and "DTPL"
//! blocks ([`super::dtm::WideBlocks`]) give the one-byte fields of a map numbers above 255.
//! [`Scenario::widened`] makes the copy the game plays; the parsed map, the writer and the
//! editor keep the file's own bytes.

use std::borrow::Cow;

use super::data::Build;
use super::dtm::{Army, Building, Event, HeroPreset, NamedCharacter, Scenario, Troop, WideBlocks};

/// The record kinds of a "DTWX" block (0x26e2139, 0x47a8099, 0x26e0109, 0xc2af8f).
const HEADER: u8 = 0;
const ARMY: u8 = 1;
const BUILDING: u8 = 2;
const EVENT: u8 = 3;
const EVENT_EXTRA: u8 = 5;
const NAMED: u8 = 6;
const PRESET: u8 = 7;
/// The highest named character a block may bring (0x26e219c).
const NAMED_MAX: u16 = 4000;
/// The first one a block brings: 32 fit the map's own list (0x26e2197).
const NAMED_FIRST: u16 = 33;

/// The ground the beta's new terrain codes 16-19 play as (0x47a40ec): plain, lowland, snow, sand.
/// The exe keeps the code for the picture and takes this ground's where the file is missing
/// (0x47a40b0); Razdor always draws this ground's.
const NEW_GROUNDS: [u8; 4] = [6, 5, 14, 10];

/// The ground of a terrain code on the beta (0x47a4040): a code past the new ones is plain.
fn ground(code: u8) -> u8 {
    match code {
        0..=15 => code,
        _ => NEW_GROUNDS.get(code as usize - 16).copied().unwrap_or(NEW_GROUNDS[0]),
    }
}

/// One record of the map: its kind and number (from 0) in the block.
struct At<'a> {
    wide: &'a WideBlocks,
    kind: u8,
    index: u16,
}

impl At<'_> {
    fn side(&self, offset: usize) -> u8 {
        self.wide.side(self.kind, self.index, offset as u16)
    }

    /// A building's or an army's number at byte `offset` (0xc2b4dc, 0xc2b476).
    fn number(&self, v: &mut u16, offset: usize) {
        *v = self.wide.plain(*v, self.side(offset));
    }

    fn numbers(&self, v: &mut [u16], offset: usize) {
        v.iter_mut().enumerate().for_each(|(k, v)| self.number(v, offset + k));
    }

    fn artefacts(&self, v: &mut [u16], offset: usize) {
        for (k, v) in v.iter_mut().enumerate() {
            *v = self.wide.value(self.wide.artefact_list(), *v, self.side(offset + k));
        }
    }

    fn spells(&self, v: &mut [u16], offset: usize) {
        for (k, v) in v.iter_mut().enumerate() {
            *v = self.wide.value(self.wide.spell_list(), *v, self.side(offset + k));
        }
    }

    /// A unit's kind. 0xFE and 0xFF with no side are no kinds but marks (the ship's marker
    /// army, "any unit" and "a joined unit" of an event): they stay.
    fn unit(&self, v: &mut u16, offset: usize) {
        let side = self.side(offset);
        if side != 0 || *v < 0xFE {
            *v = self.wide.value(self.wide.unit_list(), *v, side);
        }
    }

    fn units(&self, v: &mut [u16], offset: usize) {
        v.iter_mut().enumerate().for_each(|(k, v)| self.unit(v, offset + k));
    }

    fn troops(&self, v: &mut [Troop], offset: usize) {
        v.iter_mut().enumerate().for_each(|(k, t)| self.unit(&mut t.unit, offset + 3 * k));
    }

    /// A named character's number: the field's own byte, or with an empty one 255 more than the
    /// word its side and the byte `high` make (0x26e2085, 0x26e2000).
    fn named(&self, v: &mut u16, offset: usize, high: u8) {
        if *v == 0 {
            let n = u16::from_le_bytes([self.side(offset), high]);
            *v = if n == 0 { 0 } else { n.saturating_add(255) };
        }
    }
}

impl Scenario {
    /// The map as `build` plays it: [`Scenario::widened`] on the beta, as it is on any other.
    pub fn played(&self, build: Build) -> Cow<'_, Scenario> {
        if build.has_beta_features() { self.widened() } else { Cow::Borrowed(self) }
    }

    /// The map with its real numbers, as the beta plays it; the map itself when it has no
    /// blocks and none of the beta's new grounds. Every other build ignores the blocks: see
    /// [`Scenario::played`].
    pub fn widened(&self) -> Cow<'_, Scenario> {
        if self.wide == WideBlocks::default() && self.terrain.iter().all(|&c| c < 16) {
            return Cow::Borrowed(self);
        }
        let mut s = self.clone();
        // Taken out, so that the numbers are never widened twice.
        let wide = std::mem::take(&mut s.wide);
        s.terrain.iter_mut().for_each(|c| *c = ground(*c));
        let at = |kind: u8, index: usize| At { wide: &wide, kind, index: u16::try_from(index).unwrap_or(u16::MAX) };
        for (p, h) in s.header.heroes.iter_mut().enumerate() {
            preset(h, &at(HEADER, 0), 0x3c + 50 * p, wide.any_side(PRESET, 0x10 + p as u16));
        }
        s.armies.iter_mut().enumerate().for_each(|(i, a)| army(a, &at(ARMY, i)));
        s.buildings.iter_mut().enumerate().for_each(|(i, b)| building(b, &at(BUILDING, i)));
        s.events.iter_mut().enumerate().for_each(|(i, e)| event(e, &at(EVENT, i), &at(EVENT_EXTRA, i)));
        for n in &mut s.named_characters {
            at(HEADER, 1).unit(&mut n.unit, 0);
        }
        named_characters(&mut s.named_characters, &wide);
        Cow::Owned(s)
    }
}

fn preset(h: &mut HeroPreset, at: &At, start: usize, building_side: u8) {
    at.troops(&mut h.troops, start + 19); // 0x4b44ab: the slots count from 1
    at.artefacts(&mut h.artifacts, start + 41);
    at.spells(&mut h.spells, start + 44);
    // The start building has a record of its own, whatever offset it gives (0x26df070).
    h.start_building = at.wide.plain(h.start_building, building_side);
}

fn army(a: &mut Army, at: &At) {
    at.unit(&mut a.leader_unit, 26);
    at.troops(&mut a.troops, 28);
    at.artefacts(&mut a.artifacts, 50);
    // These three have tables of their own, 0x100 past the field (0x26df01f, 0x47a8060,
    // 0x26e2085).
    at.number(&mut a.home_building, 0x119);
    at.number(&mut a.spell, 0x154);
    at.named(&mut a.named_character, 58, at.side(0x13a));
}

fn building(b: &mut Building, at: &At) {
    // 255 with no side is nobody (0x26e0078).
    at.number(&mut b.owner_army, 0x124);
    at.spells(&mut b.spells_for_sale, 0x134);
    b.barracks.iter_mut().enumerate().for_each(|(k, r)| at.unit(&mut r.unit, 0x108 + 3 * k));
    at.troops(&mut b.garrison, 0x13a);
}

fn event(e: &mut Event, at: &At, extra: &At) {
    let c = &mut e.conditions;
    at.number(&mut c.army_inactive, 15);
    at.numbers(&mut c.buildings, 30);
    at.units(&mut c.units, 37);
    at.artefacts(&mut c.artifacts, 47);
    at.numbers(&mut c.defeated_armies, 54);
    at.numbers(&mut c.beaten_armies, 67);
    at.number(&mut c.meet_army, 74);
    at.number(&mut c.army_active, 75);
    at.number(&mut c.army_at_home, 146);
    let r = &mut e.results;
    at.number(&mut r.patrol_army, 16);
    at.spells(std::slice::from_mut(&mut r.cast_spell), 81);
    at.spells(&mut r.spells_learned, 93);
    at.units(&mut r.units_add, 97);
    at.units(&mut r.units_remove, 105);
    at.artefacts(&mut r.artifacts_add, 113);
    at.artefacts(&mut r.artifacts_remove, 117);
    at.numbers(&mut r.activate_armies, 121);
    at.number(&mut r.deactivate_army, 123);
    at.number(&mut r.removed_units_to_army, 136);
    at.unit(&mut r.new_hero_class, 137);
    at.number(&mut r.units_from_army, 142);
    at.number(&mut r.show_army, 144);
    at.number(&mut r.start_battle_with, 147);
    for (names, offset) in [(&mut c.units_named[..], 40), (&mut r.units_add_named[..], 101), (&mut r.units_remove_named[..], 109)] {
        for (k, n) in names.iter_mut().enumerate() {
            at.named(n, offset + k, extra.side(0x100 + offset + k));
        }
    }
}

/// The named characters past the map's own 32 (0x26e2197): 66 bytes each, the unit's kind, the
/// name's length and the name. Numbers no record gives stay empty.
fn named_characters(list: &mut Vec<NamedCharacter>, wide: &WideBlocks) {
    let Some(last) = wide.last_index(NAMED, NAMED_FIRST, NAMED_MAX) else { return };
    list.resize((last as usize).max(list.len()), NamedCharacter { unit: 0, name: String::new() });
    for n in NAMED_FIRST..=last {
        let at = At { wide, kind: NAMED, index: n };
        let mut unit = u16::from(at.side(0));
        if unit != 0 {
            unit = wide.value(wide.unit_list(), unit, 0);
        }
        let name: Vec<u8> = (0..at.side(1).min(64) as usize).map(|k| at.side(2 + k)).collect();
        list[n as usize - 1] = NamedCharacter { unit, name: super::text::decode(&name) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dt::dtm::{Point, Scenario};

    fn rec(kind: u8, index: u16, offset: u16, side: u8) -> [u8; 6] {
        let ([a, b], [c, d]) = (index.to_le_bytes(), offset.to_le_bytes());
        [kind, a, b, c, d, side]
    }

    /// A map of one army, one building and one event, with the blocks in its file.
    fn map(records: &[[u8; 6]], lists: [&[u16]; 3], edit: impl FnOnce(&mut Scenario)) -> Scenario {
        let mut s = crate::rules::world::testkit::scenario(8, 8);
        s.armies = vec![crate::rules::world::testkit::army(1, 2, 2, 0, &[])];
        s.buildings = vec![Building::default()];
        s.events = vec![Event::default()];
        s.points = Vec::<Point>::new();
        edit(&mut s);
        let mut bytes = s.to_payload();
        bytes.extend(b"DTWX\0\0\0\0");
        bytes.extend((records.len() as u32).to_le_bytes());
        records.iter().for_each(|r| bytes.extend(r));
        bytes.extend(b"DTPL\0\0");
        lists.iter().for_each(|l| bytes.extend((l.len() as u16).to_le_bytes()));
        lists.iter().flat_map(|l| l.iter()).for_each(|w| bytes.extend(w.to_le_bytes()));
        Scenario::parse_payload(&bytes).unwrap()
    }

    #[test]
    fn a_map_without_blocks_is_played_as_it_is() {
        let s = crate::rules::world::testkit::scenario(8, 8);
        assert!(matches!(s.widened(), Cow::Borrowed(_)));
    }

    #[test]
    fn the_new_grounds_play_as_the_old_ones() {
        let mut s = crate::rules::world::testkit::scenario(8, 8);
        s.terrain[..7].copy_from_slice(&[15, 16, 17, 18, 19, 20, 255]);
        assert_eq!(s.widened().terrain[..7], [15, 6, 5, 14, 10, 6, 6]);
        assert!(matches!(s.played(Build::Community12), Cow::Borrowed(_)));
    }

    #[test]
    fn a_side_byte_adds_255_each_in_every_kind_of_record() {
        let records = [
            rec(0, 0, 0x3c + 19, 1),
            rec(0, 0, 0x3c + 41, 2),
            rec(0, 0, 0x3c + 44, 1),
            rec(7, 0x10, 0, 3),
            rec(1, 0, 26, 1),
            rec(1, 0, 31, 1),
            rec(1, 0, 50, 1),
            rec(1, 0, 0x119, 1),
            rec(1, 0, 0x154, 1),
            rec(2, 0, 0x124, 1),
            rec(2, 0, 0x134, 1),
            rec(2, 0, 0x108, 1),
            rec(2, 0, 0x13d, 1),
            rec(3, 0, 30, 1),
            rec(3, 0, 74, 2),
            rec(5, 0, 97, 1),
            rec(3, 0, 105, 1),
        ];
        let s = map(&records, [&[], &[], &[]], |s| {
            let h = &mut s.header.heroes[0];
            (h.troops[0].unit, h.artifacts[0], h.spells[0], h.start_building) = (5, 1, 2, 4);
            let a = &mut s.armies[0];
            (a.leader_unit, a.troops[1].unit, a.artifacts[0], a.home_building, a.spell) = (3, 7, 9, 2, 6);
            let b = &mut s.buildings[0];
            (b.owner_army, b.spells_for_sale[0], b.barracks[0].unit, b.garrison[1].unit) = (255, 8, 1, 2);
            let e = &mut s.events[0];
            (e.conditions.buildings[0], e.conditions.meet_army) = (1, 10);
            (e.results.units_add[0], e.results.units_remove[0], e.results.units_remove[1]) = (1, 0xFE, 0xFE);
        });
        let w = s.widened();
        let h = &w.header.heroes[0];
        assert_eq!((h.troops[0].unit, h.artifacts[0], h.spells[0], h.start_building), (260, 511, 257, 769));
        let a = &w.armies[0];
        assert_eq!((a.leader_unit, a.troops[1].unit, a.artifacts[0], a.home_building, a.spell), (258, 262, 264, 257, 261));
        let b = &w.buildings[0];
        assert_eq!((b.owner_army, b.spells_for_sale[0], b.barracks[0].unit, b.garrison[1].unit), (510, 263, 256, 257));
        let e = &w.events[0];
        assert_eq!((e.conditions.buildings[0], e.conditions.meet_army), (256, 520));
        assert_eq!((e.results.units_add[0], e.results.units_remove), (256, [509, 0xFE, 0, 0]), "a mark with no side stays a mark");
        // Once only.
        assert_eq!(w.widened().armies, w.armies);
    }

    #[test]
    fn an_empty_field_stays_empty_and_nobody_stays_nobody() {
        let s = map(&[rec(1, 0, 26, 1), rec(1, 0, 50, 1)], [&[], &[], &[]], |s| s.buildings[0].owner_army = 255);
        let w = s.widened();
        assert_eq!((w.armies[0].leader_unit, w.armies[0].artifacts[0], w.buildings[0].owner_army), (0, 0, 255));
    }

    #[test]
    fn the_lists_give_the_numbers_of_fields_with_no_side() {
        let s = map(&[rec(1, 0, 51, 1)], [&[300, 0, 302], &[400], &[500, 501]], |s| {
            let a = &mut s.armies[0];
            (a.artifacts, a.leader_unit, a.home_building, a.spell) = ([1, 3, 2], 2, 1, 1);
            s.events[0].results.cast_spell = 1;
            s.named_characters = vec![NamedCharacter { unit: 1, name: "A".into() }];
        });
        let w = s.widened();
        let a = &w.armies[0];
        assert_eq!(a.artifacts, [300, 258, 2], "a list entry, a side before the list, an empty entry");
        assert_eq!((a.leader_unit, a.home_building, a.spell), (501, 1, 1), "no list for a building, none for the army's spell");
        assert_eq!((w.events[0].results.cast_spell, w.named_characters[0].unit), (400, 500));
    }

    #[test]
    fn named_characters_past_the_first_32() {
        let mut records = vec![rec(1, 0, 58, 45), rec(3, 0, 40, 1), rec(5, 0, 0x100 + 40, 2), rec(3, 0, 102, 9)];
        records.extend([rec(6, 300, 0, 7), rec(6, 300, 1, 2), rec(6, 300, 2, b'O'), rec(6, 300, 3, b'k'), rec(6, 300, 4, b'x')]);
        records.extend([rec(6, 32, 0, 1), rec(6, 4001, 0, 1)]);
        let s = map(&records, [&[], &[], &[]], |s| s.events[0].results.units_add_named[1] = 3);
        let w = s.widened();
        assert_eq!(w.armies[0].named_character, 300, "45 + 255");
        assert_eq!(w.events[0].conditions.units_named[0], 1 + 2 * 256 + 255);
        assert_eq!(w.events[0].results.units_add_named[1], 3, "the field's own byte wins");
        assert_eq!(w.named_characters.len(), 300, "32 and 4001 are out of the range");
        assert_eq!(w.named_characters[299], NamedCharacter { unit: 7, name: "Ok".into() });
        assert_eq!(w.named_characters[100], NamedCharacter { unit: 0, name: String::new() });
    }
}
