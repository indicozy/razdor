//! Community Update 1.2.1 tags in building descriptions ("Таверна [дорого3]",
//! "Лавка [обязательно 21] [запрет 20]").
//!
//! One tag is "[" + directly ONE keyword + its content + "]" (0x48b36a6, 0x48b353b,
//! 0x48b3809). There are exactly six keywords: the three lists `обязательно`, `только`,
//! `запрет` and the three prices `дешево`, `дорого`, `бесплатно`. The text is compared
//! after lower-casing and turning "ё" into "е", so "[Дёшево]" works. A bracket that does
//! not open with a keyword, or that holds something the keyword does not take, stays
//! plain text.
//!
//! `tags::parse` pulls the tagged sections out of the description text and leaves the
//! plain text as-is; `tags::visible` strips the tag spans so the shown description looks
//! like the original's. A build without beta features never calls either (see
//! ui/world_view.rs, ui/building_view.rs), so old builds keep showing the raw description
//! byte for byte.

/// One entry of a tagged list: an item number or a kind bit mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// Item number, written as-is (1..=1023; anything else is dropped).
    Num(u16),
    /// Kind mask: OR of the kind bits the word asks for.
    Kind(u16),
}

/// A tagged section of the description.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Tags {
    /// Price tag percent, e.g. дорого3 = 170. None = no price tag written; of several
    /// price tags the last one counts.
    pub price: Option<u32>,
    /// "обязательно ...": these goods must appear, at most [`MAX_ENTRIES`] of them over
    /// all tags, in the written order.
    pub must: Vec<Entry>,
    /// "только ...": only these goods appear, no limit of entries. None = no such tag
    /// written; `Some([])` is a tag whose numbers were all dropped ("[только 5000]").
    pub only: Option<Vec<Entry>>,
    /// "запрет ...": these goods must not appear, no limit of entries.
    pub forbid: Vec<Entry>,
}

impl Tags {
    /// True when no tag at all was written.
    pub fn empty(&self) -> bool {
        self.price.is_none() && self.must.is_empty() && self.only.is_none() && self.forbid.is_empty()
    }

    /// True when the tag changes what a shop offers (a list is written; "[только 5000]"
    /// counts as a written list).
    pub fn offers(&self) -> bool {
        !self.must.is_empty() || self.only.is_some() || !self.forbid.is_empty()
    }
}

/// Kind bits, the same in the kind words below and in the item kinds.
pub const KIND_BLOW: u16 = 0x01;
pub const KIND_SHOT: u16 = 0x02;
pub const KIND_ARMOR: u16 = 0x04;
pub const KIND_HELM: u16 = 0x08;
pub const KIND_SHIELD: u16 = 0x10;
pub const KIND_STAFF: u16 = 0x20;
pub const KIND_AMULET: u16 = 0x40;
pub const KIND_RING: u16 = 0x80;
pub const KIND_POTION: u16 = 0x100;
pub const KIND_ITEM: u16 = 0x200;
pub const KIND_BLESS: u16 = 0x400;
pub const KIND_PRIEST: u16 = 0x800;
pub const KIND_FURS: u16 = 0x1000;
pub const KIND_WITCH: u16 = 0x2000;
pub const KIND_INN: u16 = 0x4000;
pub const KIND_BONUS: u16 = 0x7c00;

/// Most entries the must list keeps over all tags; the rest are dropped. The forbid and
/// the only lists have no limit of entries.
const MAX_ENTRIES: usize = 24;

/// The six keywords, right after the bracket (0x48b36a6). Nothing else introduces a tag:
/// the bare lists and the old "нельзя", "без" and "должны" are gone.
const MUST: &str = "обязательно";
const ONLY: &str = "только";
const FORBID: &str = "запрет";
const CHEAP: &str = "дешево";
const DEAR: &str = "дорого";
const FREE: &str = "бесплатно";

/// The price tag's percents by its level (0x48b3809): cheap 1/2/3 and dear 1/2/3.
const CHEAP_LEVELS: [u32; 3] = [100, 90, 75];
const DEAR_LEVELS: [u32; 3] = [125, 145, 170];

/// Kind word table (0x48b7460): (prefix, mask), tried in this order. «оруж» is not here: it
/// means both weapons only where its group names no other kind ([`parse_list`]).
const STEMS: &[(&str, u16)] = &[
    ("ближн", KIND_BLOW),
    ("стрелк", KIND_SHOT),
    ("доспех", KIND_ARMOR),
    ("брон", KIND_ARMOR),
    ("шлем", KIND_HELM),
    ("щит", KIND_SHIELD),
    ("посох", KIND_STAFF),
    ("жезл", KIND_STAFF),
    ("амулет", KIND_AMULET),
    ("кольц", KIND_RING),
    ("колец", KIND_RING),
    ("зель", KIND_POTION),
    ("снадоб", KIND_POTION),
    ("проч", KIND_ITEM),
    ("закл", KIND_BLESS),
    ("лечен", KIND_PRIEST),
    ("исцел", KIND_PRIEST),
    ("шкур", KIND_FURS),
    ("маги", KIND_WITCH),
    ("ман", KIND_WITCH),
    ("жалован", KIND_INN), // жалованье asks the innkeeper only (0x4000), not all the kinds
    ("бонус", KIND_BONUS), // «бонус» alone asks all the kinds (0x7c00)
];

/// One recognized bracket: its keyword and what it holds.
enum Tag {
    Price(u32),
    Must(Vec<Entry>),
    Only(Vec<Entry>),
    Forbid(Vec<Entry>),
}

/// A letter as the original compares it (0x48b3519): Cyrillic lower-cased, "ё" as "е"; `None`
/// for anything else, Latin included.
fn letter(c: char) -> Option<char> {
    match c {
        'ё' | 'Ё' => Some('е'),
        'А'..='я' => c.to_lowercase().next(),
        _ => None,
    }
}

/// The numbers of a list (0x48b2bbe), in written order. A "-" after a number (spaces allowed)
/// makes a range when the next number is greater, else that number stands alone ("5-1" is 5
/// and 1); any other sign or letter starts afresh, and a range's end never starts another.
/// Only 1..=1023 is kept.
fn numbers(content: &[char]) -> Vec<Entry> {
    let mut out = Vec::new();
    let (mut prev, mut dash) = (0u32, false);
    let mut i = 0;
    while i < content.len() {
        match content[i] {
            '0'..='9' => {
                let mut n = 0u32;
                while let Some(d) = content.get(i).and_then(|c| c.to_digit(10)) {
                    // The original stops adding digits above 99,999 and skips the rest.
                    if n <= 99_999 {
                        n = n * 10 + d;
                    }
                    i += 1;
                }
                let first = if dash && n > prev { prev + 1 } else { n };
                out.extend((first.max(1)..=n.min(1023)).map(|k| Entry::Num(k as u16)));
                prev = if dash { 0 } else { n };
                dash = false;
                continue;
            }
            '-' => dash = prev != 0,
            ' ' => {}
            _ => (prev, dash) = (0, false),
        }
        i += 1;
    }
    out
}

/// The kinds of a list (0x48b353b), one entry per kind: the words between two commas, or the
/// word "и", are one group, its kinds in the order of their bits. «оружие» means both weapons
/// only in a group without another kind, so «ближнее оружие» is the melee ones. `None` when a
/// word is no kind word.
fn kinds(content: &[char]) -> Option<Vec<Entry>> {
    let mut out = Vec::new();
    let (mut group, mut weapons) = (0u16, false);
    let mut flush = |group: &mut u16, weapons: &mut bool| {
        let mask = if *group == 0 && *weapons { KIND_BLOW | KIND_SHOT } else { *group };
        out.extend((0..16).map(|b| 1 << b).filter(|b| mask & b != 0).map(Entry::Kind));
        (*group, *weapons) = (0, false);
    };
    let mut i = 0;
    while i < content.len() {
        if content[i] == ',' {
            flush(&mut group, &mut weapons);
        }
        let word: String = content[i..].iter().map_while(|&c| letter(c)).collect();
        if word.is_empty() {
            i += 1;
            continue;
        }
        i += word.chars().count();
        if word == "и" {
            flush(&mut group, &mut weapons);
        } else if word.starts_with("оруж") {
            weapons = true;
        } else {
            group |= STEMS.iter().find(|(stem, _)| word.starts_with(stem))?.1;
        }
    }
    flush(&mut group, &mut weapons);
    Some(out)
}

/// A list keyword's content: its numbers, then its kinds. `None` (the bracket stays plain
/// text) for an unknown word, for a sign other than a comma, "-" or a space, and when it holds
/// neither a digit nor a kind. Numbers outside 1..=1023 are dropped, but the tag still counts.
fn parse_list(content: &[char]) -> Option<Vec<Entry>> {
    if !content.iter().all(|&c| c.is_ascii_digit() || matches!(c, ',' | '-' | ' ') || letter(c).is_some()) {
        return None;
    }
    let kinds = kinds(content)?;
    if kinds.is_empty() && !content.iter().any(char::is_ascii_digit) {
        return None;
    }
    let mut entries = numbers(content);
    entries.extend(kinds);
    Some(entries)
}

/// Whether a price keyword takes this content (0x48b36a6): spaces, commas, "-" and at most
/// `digits` digits.
fn price_content(content: &[char], digits: usize) -> bool {
    content.iter().all(|&c| c.is_ascii_digit() || matches!(c, ',' | '-' | ' ')) && content.iter().filter(|c| c.is_ascii_digit()).count() <= digits
}

/// The level of a cheap or dear tag (0x48b3936): the first character after the spaces when it
/// is 1, 2 or 3, else 3.
fn price_level(content: &[char]) -> usize {
    match content.iter().find(|&&c| c != ' ') {
        Some('1') => 1,
        Some('2') => 2,
        _ => 3,
    }
}

/// Split one bracket's text into its tag. The keyword must come directly after the
/// bracket; the rest is its content. None when the bracket holds something the keyword
/// does not take or nothing at all, so the text stays plain.
fn parse_tag(text: &[char]) -> Option<Tag> {
    let rest = |keyword: &str| {
        let n = keyword.chars().count();
        (text.len() >= n && keyword.chars().zip(text).all(|(k, &c)| letter(c) == Some(k))).then(|| &text[n..])
    };
    if let Some(c) = rest(MUST) {
        return parse_list(c).map(Tag::Must);
    }
    if let Some(c) = rest(ONLY) {
        return parse_list(c).map(Tag::Only);
    }
    if let Some(c) = rest(FORBID) {
        return parse_list(c).map(Tag::Forbid);
    }
    if let Some(c) = rest(CHEAP) {
        return price_content(c, 1).then(|| Tag::Price(CHEAP_LEVELS[price_level(c) - 1]));
    }
    if let Some(c) = rest(DEAR) {
        return price_content(c, 1).then(|| Tag::Price(DEAR_LEVELS[price_level(c) - 1]));
    }
    rest(FREE).filter(|c| price_content(c, 0)).map(|_| Tag::Price(0))
}

/// Parse the tags of a description text. Returns (tags, the text without them): as the original
/// (0x48b4ea4) the spaces before a tag go, and those after it too when no text stands before.
/// When nothing tagged is found, the text comes back whole.
pub fn parse(text: &str) -> (Tags, String) {
    let chars: Vec<char> = text.chars().collect();
    let mut tags = Tags::default();
    let mut out = String::new();
    let mut found = false;
    let mut i = 0;
    while i < chars.len() {
        let close = if chars[i] == '[' { chars[i..].iter().position(|&c| c == ']').map(|n| i + n) } else { None };
        let Some((close, tag)) = close.and_then(|e| Some((e, parse_tag(&chars[i + 1..e])?))) else {
            out.push(chars[i]);
            i += 1;
            continue;
        };
        found = true;
        match tag {
            Tag::Price(p) => tags.price = Some(p), // of several the last counts
            Tag::Must(list) => {
                // 24 numbers and item kinds over all tags; a village's offers take no place.
                for e in list {
                    let item = |e: &Entry| !matches!(e, Entry::Kind(k) if k & KIND_BONUS != 0);
                    if !item(&e) || tags.must.iter().filter(|e| item(e)).count() < MAX_ENTRIES {
                        tags.must.push(e);
                    }
                }
            }
            Tag::Only(list) => tags.only.get_or_insert_with(Vec::new).extend(list),
            Tag::Forbid(list) => tags.forbid.extend(list),
        }
        out.truncate(out.trim_end_matches(' ').len());
        i = close + 1;
        while out.is_empty() && chars.get(i) == Some(&' ') {
            i += 1;
        }
    }
    if found { (tags, out) } else { (tags, text.to_string()) }
}

/// The description to show: tags removed, plain text otherwise.
pub fn visible(text: &str) -> String {
    parse(text).1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn price_tags() {
        let (t, _) = parse("Таверна [дорого3]");
        assert_eq!(t.price, Some(170));
        let (t, _) = parse("[дешево2] Магазин");
        assert_eq!(t.price, Some(90));
        let (t, _) = parse("[бесплатно] Лавка");
        assert_eq!(t.price, Some(0));
        let (t, s) = parse("Без тега");
        assert_eq!(t.price, None);
        assert_eq!(s, "Без тега");
    }

    #[test]
    fn price_levels_and_digits() {
        // 1, 2, 3 are the level; no digit or another digit is the third level.
        for (tag, want) in [
            ("[дорого1]", 125),
            ("[дорого2]", 145),
            ("[дорого3]", 170),
            ("[дорого]", 170),
            ("[дорого,2]", 170),
            ("[дорого 2]", 145),
            ("[дорого0]", 170),
            ("[дешево1]", 100),
            ("[дешево2]", 90),
            ("[дешево3]", 75),
            ("[дешево]", 75),
            ("[дешево7]", 75),
        ] {
            let (t, _) = parse(tag);
            assert_eq!(t.price, Some(want), "{tag}");
        }
        // Two digits, or any word after the keyword, leave the bracket plain.
        for s in ["[дорого12]", "[дорого 1 2]", "[бесплатно для друзей]"] {
            assert_eq!(parse(s), (Tags::default(), s.to_string()));
        }
        // бесплатно takes no digit.
        let (t, s) = parse("[бесплатно2]");
        assert!(t.empty() && s == "[бесплатно2]", "{t:?} {s}");
        // A word the price tag does not take: the bracket stays plain.
        let (t, s) = parse("[дорого3 bla]");
        assert!(t.empty() && s == "[дорого3 bla]", "{t:?} {s}");
    }

    #[test]
    fn last_price_tag_wins() {
        let (t, _) = parse("[дорого3] Таверна [дешево1]");
        assert_eq!(t.price, Some(100));
        let (t, _) = parse("[бесплатно] [дорого2]");
        assert_eq!(t.price, Some(145));
    }

    #[test]
    fn case_and_yo() {
        // Compared after lower-casing and ё → е.
        let (t, _) = parse("[Дёшево]");
        assert_eq!(t.price, Some(75));
        let (t, _) = parse("[ДОРОГО1]");
        assert_eq!(t.price, Some(125));
        let (t, _) = parse("[Обязательно Щиты]");
        assert_eq!(t.must, vec![Entry::Kind(KIND_SHIELD)]);
    }

    #[test]
    fn keyword_right_after_the_bracket() {
        // No keyword directly after the bracket: plain text. The bare lists and the old
        // "нельзя", "без" and "должны" are gone.
        for s in ["[1 2 3]", "[12, 45]", "[нельзя 7]", "[без 7]", "[должны 7]", "[фухтырты]"] {
            let (t, text) = parse(s);
            assert!(t.empty(), "{s}: {t:?}");
            assert_eq!(text, s);
        }
        // "[только для своих]" — "своих" is not a kind word, so the tag stays text.
        let (t, s) = parse("Таверна [только для своих]");
        assert!(t.empty());
        assert_eq!(s, "Таверна [только для своих]");
    }

    #[test]
    fn unclosed_bracket_is_text() {
        let (t, s) = parse("[дорого1 Магазин");
        assert!(t.empty());
        assert_eq!(s, "[дорого1 Магазин");
    }

    #[test]
    fn must_only_forbid() {
        let (t, _) = parse("[обязательно 1, 2] [только 5] [запрет 7]");
        assert_eq!(t.must, vec![Entry::Num(1), Entry::Num(2)]);
        assert_eq!(t.only, Some(vec![Entry::Num(5)]));
        assert_eq!(t.forbid, vec![Entry::Num(7)]);
    }

    #[test]
    fn written_out_of_range_numbers_still_count() {
        // "[только 5000]" is an "only" with nothing in it; the tag still counts.
        let (t, _) = parse("[только 5000]");
        assert_eq!(t.only, Some(vec![]));
        assert!(t.offers());
        let (t, _) = parse("[обязательно 0 1024]");
        assert!(t.must.is_empty());
    }

    #[test]
    fn numbers_out_of_range_dropped() {
        let (t, _) = parse("[обязательно 0 1024 5000]");
        assert!(t.must.is_empty());
        let (t, _) = parse("[обязательно 1 1023]");
        assert_eq!(t.must, vec![Entry::Num(1), Entry::Num(1023)]);
        // A number too long for u64 is dropped, not an error.
        let (t, _) = parse("[обязательно 99999999999999999999999 5]");
        assert_eq!(t.must, vec![Entry::Num(5)]);
    }

    #[test]
    fn kind_stems_and_phrases() {
        let (t, _) = parse("[обязательно оружие]");
        assert_eq!(t.must, vec![Entry::Kind(KIND_BLOW), Entry::Kind(KIND_SHOT)]);
        // Beside another kind of its group «оружие» adds nothing; a comma parts the groups.
        let (t, _) = parse("[обязательно оружие щиты]");
        assert_eq!(t.must, vec![Entry::Kind(KIND_SHIELD)]);
        let (t, _) = parse("[обязательно щиты, оружие]");
        assert_eq!(t.must, vec![Entry::Kind(KIND_SHIELD), Entry::Kind(KIND_BLOW), Entry::Kind(KIND_SHOT)]);
        let (t, _) = parse("[обязательно ближнее оружие]");
        assert_eq!(t.must, vec![Entry::Kind(KIND_BLOW)]);
        let (t, _) = parse("[обязательно стрелковое оружие]");
        assert_eq!(t.must, vec![Entry::Kind(KIND_SHOT)]);
        let (t, _) = parse("[обязательно щиты посохи амулеты]");
        assert_eq!(
            t.must,
            vec![Entry::Kind(KIND_SHIELD), Entry::Kind(KIND_STAFF), Entry::Kind(KIND_AMULET)]
        );
    }

    #[test]
    fn written_order_kept() {
        // The numbers of a tag come before its kinds; the kinds of one group by their bits.
        let (t, _) = parse("[обязательно щиты, 7]");
        assert_eq!(t.must, vec![Entry::Num(7), Entry::Kind(KIND_SHIELD)]);
        let (t, _) = parse("[обязательно посохи шлемы]");
        assert_eq!(t.must, vec![Entry::Kind(KIND_HELM), Entry::Kind(KIND_STAFF)]);
        let (t, _) = parse("[обязательно щиты, посохи, шлемы]");
        assert_eq!(
            t.must,
            vec![Entry::Kind(KIND_SHIELD), Entry::Kind(KIND_STAFF), Entry::Kind(KIND_HELM)]
        );
    }

    #[test]
    fn separators_comma_space_and() {
        let (t, _) = parse("[обязательно 1 и 2]");
        assert_eq!(t.must, vec![Entry::Num(1), Entry::Num(2)]);
        let (t, _) = parse("[запрет щиты и посохи]");
        assert_eq!(t.forbid, vec![Entry::Kind(KIND_SHIELD), Entry::Kind(KIND_STAFF)]);
    }

    #[test]
    fn ranges() {
        // "a-b" with optional spaces round the "-".
        for s in ["[обязательно 1-5]", "[обязательно 1 - 5]", "[обязательно 1 -5]", "[обязательно 1- 5]"] {
            let (t, _) = parse(s);
            assert_eq!(t.must, vec![Entry::Num(1), Entry::Num(2), Entry::Num(3), Entry::Num(4), Entry::Num(5)], "{s}");
        }
        // The original's reading of odd ranges (0x48b2bbe).
        let nums = |s: &str| -> Vec<u16> { parse(s).0.must.iter().map(|e| match e { Entry::Num(n) => *n, Entry::Kind(k) => panic!("{k}") }).collect() };
        assert_eq!(nums("[обязательно 1-]"), [1]);
        assert_eq!(nums("[обязательно 5-1]"), [5, 1]);
        assert_eq!(nums("[обязательно 0-5]"), [5]);
        assert_eq!(nums("[обязательно 1-3-5]"), [1, 2, 3, 5]);
        // Clamped to 1..=1023 before the loop: the huge range does not loop for long.
        let (t, _) = parse("[обязательно 1-99999999999]");
        assert_eq!(t.must.len(), MAX_ENTRIES);
        assert_eq!(t.must.first(), Some(&Entry::Num(1)));
        assert_eq!(t.must.last(), Some(&Entry::Num(24)));
    }

    #[test]
    fn must_capped_only_and_forbid_not() {
        // Only the must is limited: 24 entries over all tags, the written order kept.
        let (t, _) = parse("[обязательно 1-30] [обязательно 31-40]");
        assert_eq!(t.must.len(), MAX_ENTRIES);
        assert_eq!(t.must.first(), Some(&Entry::Num(1)));
        assert_eq!(t.must.last(), Some(&Entry::Num(24)));
        // The forbid and the only have no limit of entries.
        let (t, _) = parse("[запрет 1-30]");
        assert_eq!(t.forbid.len(), 30);
        let (t, _) = parse("[только 1-30]");
        assert_eq!(t.only.map(|l| l.len()), Some(30));
    }

    #[test]
    fn village_kind_words() {
        // жалованье asks the innkeeper only (0x4000); «бонус» asks all the kinds (0x7c00).
        let (t, _) = parse("[обязательно жалованье]");
        assert_eq!(t.must, vec![Entry::Kind(KIND_INN)]);
        let (t, _) = parse("[обязательно бонус]");
        assert_eq!(t.must, [KIND_BLESS, KIND_PRIEST, KIND_FURS, KIND_WITCH, KIND_INN].map(Entry::Kind));
        let (t, _) = parse("[только шкуры маги заклинание]");
        assert_eq!(
            t.only,
            Some(vec![Entry::Kind(KIND_BLESS), Entry::Kind(KIND_FURS), Entry::Kind(KIND_WITCH)])
        );
    }

    #[test]
    fn visible_strips_tags() {
        assert_eq!(visible("Таверна [дорого3]"), "Таверна");
        assert_eq!(visible("[дорого1] Магазин щитов"), "Магазин щитов");
        assert_eq!(visible("Просто текст"), "Просто текст");
        // Only the spaces beside a tag go; the author's own stay.
        assert_eq!(visible("Две  части [дорого1] текста"), "Две  части текста");
    }
}
