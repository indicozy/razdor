# The Community Update beta 1.2.1 build

The «Community Update beta 1.2.1» install (the notes' build name: fix97, exe sha256 `bc0340fb…`).
It is the vanilla game plus the Community Update 1.2 patch plus a new layer of the patch's own
changes, read from the executable and written down in raw notes first. Where the notes correct
themselves on a second reading, the later reading wins. Confidence tags as in the other specs:
**code** (read in the executable), **data** (from data or the exe's own texts), **guess**,
**unknown**. The 1.2 side of every difference is in [community-patches.md](community-patches.md)
(cross-referenced by name only; its numbers are not repeated here).

## 0. What it is

- 456 new or moved jumps/calls from CODE into patch sections; no 1.2 hook is removed. New
  sections: `.avg` (battle bonuses), `.ctl` (Amok, Taunt, Control), `.ter` (terrain, AlwaysFirst),
  `.opt` (economy, terrain), `.f73` (map functions), `.lb`, `.icons`, `.rc11`, `.snd` (sounds and
  music), `.gif` (map functions, limits). **code**
- The old patch section `.mod` keeps its 176 changed places: most only follow data that moved or
  jump into the new sections. The real number changes: Bleed's mark 75 → 50 and ArmorBreaker's
  lasting part 25% → 40% of DB and DS, each in three copies (melee, shot, magic): c29260, c2926b,
  c29756, c2974b, c29a13, c29a1e (75 → 50); c292b7, c292c7, c297a2, c297b2, c29a6a, c29a7a
  (25 → 40). KillingStrike stays 25% (c2933e). **code**
- How Razdor tells the builds apart: `is_beta_exe` (`src/dt/install.rs`) — the exe's section table
  carries a `.f73` or an `.avg` section, which no other build's exe has. The build enum
  `Build::CommunityBeta121` and its gate `has_beta_features` are in `src/dt/data.rs`; every beta
  rule below is behind that gate. The beta runs the 1.2 patch's magic drain. **code**

## 1. Battle rules that differ from 1.2

Bonus byte: unit record and battle record +0x62. New tokens: 0x35 Vanguard, 0x36 LifeDebt,
0x37 Redirect, 0x38 Herbalist, 0x39/0x3a/0x3b Holy/Dark/ElementalBlades, 0x3c Immunity,
0x3d/0x3e/0x3f Life/Death/ElementalEnchant, 0x40 WarEconomy, 0x41 MasterMerchant, 0x42/0x43/0x44
Amok/Taunt/Control (the last three: §3). 1.2's bonus list ends before them (community-patches.md).

| Rule | Community 1.2 | beta 1.2.1 | Address |
|---|---|---|---|
| Neighbour and row raise | none | For one blow the attacker's AB and AS and the defender's DB and DS are each raised by a percent, both sides of the blow: when v > 0, v += trunc(v × percent / 100). percent = neighbours + row. Neighbours: for each of the two cells left and right in the same row (rows 1-3), +25 per living unit there with Vanguard, +33 per living unit there with Bastion; the unit itself needs nothing. Row: rows 1 and 2, +25 per living HoldLine unit of the row, itself included, adds up; the unit itself needs no HoldLine (the test's jump is replaced by NOPs). | 4790000 (in place of 485908), 47901cc, 47901f0, 4790261, 47902a6, 47902fd |
| Magic power raise | none | The whole spell formula still runs (485b3c: neighbours, Splash, protection); only the caster's neighbour percent is added, on its magic power. Not the row part. | 479010e |
| Bastion (0x25) | AB, AS, DB, DS each doubled at every turn start, compounding; no building test (community-patches.md) | The turn doubling is OFF (the bonus number in the test became 0xff). New, once, when the battle record is made: own building defence >= 10 and Garrison or Bastion: AB, DB, DS doubled; Bastion also MP doubled. AS is not doubled. Physical damage taken in a building >= 10: × 2/3 for Bastion as for Garrison. Shots: the older Garrison fix (at a building defence of exactly 10 the attack modifier gains AS at each turn start) now serves Bastion too. | c26ed6, 479038a, 4790367, 4790e01 |
| ArmorBreaker (0x2a) | the lasting part 25% | The hit itself: the defender's DB and DS less trunc(40%), after the neighbours' part, then the normal damage routine. The lasting part: 40%. | 479009f; c292b7, c292c7, c297a2, c297b2, c29a6a, c29a7a |
| Bleed (0x27) | 75% of the SUM of the three attacks | The table value (now 50) only says "bleeds" (> 0). At its own action the unit loses trunc((66 × the LARGEST of its present +0x2c, +0x30, +0x34, the three attacks, + 50) / 100) hits; at 0 or below it dies. | 4792048, 489f50 |
| Hunger (0x16) | the melee-kill heal has an address slip (community-patches.md) | A kill sets HP to max HP; the slip is gone. | 4790e3b |
| HoldLine (0x2e) | the token exists, no code tests it (community-patches.md) | The row raise above: +25 per living HoldLine unit of the row. | 47902a6 |
| CtrPoison (0x1a) | 20 less every time, adding up | Sets −15 unless the value is already −15 or lower. The poison writers: −20 (0xffffffec) at three places, −25 at three places, −15 kept as a floor at two. | c25c61 → 47905e1; 4790f16, 4790f31, 4790f4c; 4790f67, 4790f82, 4790f9d; 4790590, 47905e1 |
| Suicide (0x1b) | writes 0 into HP, row and column | The attacker and a killed target go through the game's own death routine at once, so the on-hit block no longer runs after the blow (a FateGift of the target does not save it). When the target's DeathCurse has already taken the attacker away, the routine is called a second time with the same list place, which may take the next unit. | c261df, c262bf → 4791dcd, 489f50 |
| EternalGift (0x33) | the Life blessing subtracted from DB and DS | The Life blessing ADDS to DB and DS for good. Before a blessing and after a curse by a bearer (returning into the curse code), the target's DB, DS, AB, AS and initiative (record bytes 0x38, 0x3c, 0x2c, 0x30, 0x54; list) below 0 are raised to 0. The attack part of a lasting blessing or curse goes by the unit's KIND (47a3c80): its AB if the kind has one, else its AS if it has one, else nothing (1.2: by the present AB, so a mage gained an AS). | c2a04b, 4791e0e, 4791e9b, 4791e63, 48b1d1 |
| FateGift (0x34) | the 1.2 rule (community-patches.md) | Called from the three on-hit blocks after KillingStrike when the bonus is 0x34 and the hits are 0 or below. Actions = Manevres. Both attacks, magic power, both defences and max hits (+0x2c, +0x30, +0x34, +0x38, +0x3c, +0x4c): + trunc(25%) of the unit's own value. The three protections (+0x40, +0x44, +0x48): +25; regeneration (+0x5e): + trunc(25%) of its own value; these four stop at 99, a value already 99 or more stays. Then full hits, the bonus is used up (+0x62 = 0), the initiative modifier +0x89 grows by 5. "Own" = as the battle record was made, before the doubling of Garrison and Bastion (479038a). | c33749, c2939a, c29885, c29b4d, 498615, c33700 |
| LifeDebt (0x36) | none | The hit is not taken from HP: it is summed per side and slot. owed = min(999, trunc((100 × sum + maxHP/2) / maxHP)); regeneration falls by owed − (owed so far). At the unit's regeneration tick, only when a debt is recorded (else the usual regeneration): regeneration += owed; HP += trunc((maxHP × regeneration ± 50) / 100) − sum, at most max; sum cleared. Kept per side, army slot and battle. | 4791461, 4791504 |
| Redirect (0x37) | none | Max HP × 70/100, set in the stat rebuild after the drain. A hit on a non-Redirect unit in rows 1-2 goes to the first living Redirect unit of that row by column. Both parts are inside the damage routine, called from all five hits; the damage is worked out against the aimed unit; only the HP loss moves, capped at the HP of the unit that takes it. Poison, stun and on-hit effects stay on the aimed unit. If the Redirect unit has died of it, the first target's HP becomes 0 as well (it dies). | 4791392, 479124e, 47912f5, 47913da, 48a354, 48ad48, 48aff8, 48b12a, 48b280, 48b37f, 4917cb |
| Herbalist (0x38) | none | Potion: the 21 effect fields doubled, and the healing unless it is beyond ±999. | 479162b, 47915a6 |
| Holy/Dark/ElementalBlades (0x39/0x3a/0x3b) | none | Added to the finished damage: blow codes 4, 5 with AB, shot code 7 with AS (the raised values), attack > 0 only: trunc(attack × (100 − clamp(protection, 0, 100)) × 33 / 10000). Holy reads protection life (+0x40), Dark +0x44, Elemental +0x48; Holy against nature 1 (+0x2b) uses 66. | 4790e64, 47a3f90 |
| Immunity (0x3c) | none | No poison from any of the poison writers. | 4790590, 47905e1, 4790f16-4790f9d |
| Life/Death/ElementalEnchant (0x3d/0x3e/0x3f) | none | Called straight after the damage routine (blow, shot), before poison. Power = trunc(attack / 2), must be > 0; school life 1 / death 3 / elemental 2; then the normal hostile magic formula (485b3c with code 0xd) gives p, must be > 0. Life: defence mod −= p/[4ed3a8] + 1, attack mod −= p/[4ed3b0]. Death: attack mod −= p/[4ed3a4] + 1, defence mod −= p/[4ed3ac]. Elemental: initiative mod −= p/[4ed398] + 1. It always applies: the "uncursed or its curse is the attacker's own" check only decides what is REMEMBERED, not whether the Enchant applies. | 4790fe6, 4790fb8, 4790fcf, 4791139, 4791191 |

## 2. Unit keys

Read for unit kinds 0-1023. Each key is kept as 0-255, missing = 0; the tables are by kind number
(4acd00f, 4acd40f, 4acd80f + number; read by 48b711c, kept at 47274c). **code**

- **ForceRow** (2 bits per type at 47a1f80, only types below 0x200, a value above 3 reads as 0):
  1 = counted as a warrior when arranging (479188a); 2 = a warrior is counted as a shooter
  (479189b); 3 = after arranging moved to the first free tent cell (47918b3); in the tent it stays
  there while a living unit of its side stands in rows 1-2 (479193b: that is the head of the AI's
  choice, 4864e0, not of the row collapse — the AI answers "own cell" for it). **code**
- **EternalManeuvers** (1 bit per type at 4791740, the key of the CASTER's type): an Elemental
  blessing adds its actions for its power to the target's Manevres for good (4791826); a curse takes
  the same amount away, never below 1 (4791845). **code**
- **AlwaysFirst** (1 bit per type at 47a5e00, types below 0x200; 47a4348): before the normal scan,
  among living units of both sides with actions left (+0x91) and the key: the highest current
  initiative + initiative modifier acts; a tie keeps the first found (side 1, list order). **code**
- **MagicMoves** (48b716b): turns by the mage's power: 0-19: 0, 20-44: 1, 45-99: 2, 100-224: 3,
  225-499: 4, 500-999: 5, from 1000: 6; not above the key, key 0 = 3. **code**
- **GhostLimit** (48b71e9): needed resistance = 30 × turns (unit +0x50); with the key above 0, not
  above it. The kind checked is the one stored at record +0x23. **code**
- **TentNoBuff** (48b720e): only for a bearer in the tent (line 3). In the table of what can be done
  to each place, every action code above 3 goes to 0 (1 on its own place), except code 9 on a
  wounded living unit of its side that 485b3c accepts for action 12 (heal). **code**

## 3. Amok, Taunt, Control (0x42, 0x43, 0x44; `.ctl`)

- State on the victim: +0x1a kind (1 Amok, 2 Taunt, 3 Control), +0x1b last turn (0 = to the end),
  +0x1c who (side << 4 | army slot). Cleared for all at battle start (47a64fb). A new effect
  overwrites the old one. **code**
- Set once per action, after the main hit and before the Splash follow-ups (they re-enter at
  48b2f6 / 48b214, not at 48a5c4): 48b5a5 remembers, 47a6531 and 47a65e6 set. Actions 4, 5, 7
  (blow, shot) and 8, 0xd, 0xe (spells). Both sides' units must be alive, and the victim's HP must
  be lower than before; Amok and Control by a spell also work without HP loss, Taunt never. **code**
- Length: `[GlobalOptions]` AmokRounds, TauntRounds, ControlRounds: last turn = turn + N − 1;
  0, absent or above 255 = to the end (47a66a0, 47a67ef). **code**
- Ends when the last turn has passed or the one who set it is not alive (47a6083). Control: the
  same unit's older victim is freed (47a665e). **code**
- Allowed actions (47a618e): Amok: attacks on both sides, no waiting while a target exists, from
  the tent only moves out. Taunt: attacks only on the taunter. Control adds attacks on its own side
  (47a610c): AS any distance; AB distance <= 1; magic distance >= 2; rows 1-2. They run the full
  cases (47a66cd → 48b2f6, 48b214, 48ac7e). **code**
- AI (47a62ef, after the original choice): Amok compares both sides, enemy first; Control only its
  own side; Taunt the taunter, else a move or a friendly action of the original choice, else its own
  cell. **code**
- Amok's target choice (47a6420): a shooter prefers targets it would shoot at close range
  (penalty 0), then the lowest +0x64 × HP / max HP. **code**
- On the screen (47a6813): Amok = the AI plays the unit; Control = the side of the one who set it,
  so also the player an enemy unit. No mark is drawn anywhere; 47a6c02, 47a6caa, 47a6c2e, 47a6c3a
  are the click routes for a controlled enemy unit (cards, free cells, its own card = pass),
  47a68e2 lights its cells as usual. **code**

## 4. Trade, tags, prices, WarEconomy

- Bonus test (47a3d00): a LIVING unit with the bonus as its own or by one of its 4 items. It serves
  WarEconomy, AddPayment, Merchant, MasterMerchant: on the beta a dead bearer does not count.
  **code**
- WarEconomy (0x40, 47a3e04): a unit cost (unit record +0x1c) of an army with a living bearer is
  ×67/100, rounded (+50); read at 47a3e18, 47a3e2e, 47a3e47 (in 47a3e2e the hero's unit count is
  lowered by one while looking). Pay (47a3d65): the army's pay (+0x16e0) is ×50% with a living
  WarEconomy bearer, else ×70% with a living AddPayment (0x10) bearer, else ×100%, rounded (+50,
  47a3dc7). WarEconomy is tested first, so the two do not add up, and several bearers do not
  either. So: hire −33%, pay −50%. The hero's mana wages (elementals) take the same percent (47a3db0). An AI army's elementals no longer take mana from the hero (47a3de8; 1.2 charged him for every army). **code**
- MasterMerchant (0x41, 47a3e65): level 2 in byte 0x671250 (the older bonus 5 = level 1, none 0).
  Level 2: ×45 instead of ×30 over 100 on the buy side (47a3e8e), ×65/100 instead of half on the
  sell side (47a3ea7). **code**
- Selling (4b9e18, shown by 4bca8c): base = Cost × ItemSaleCost × F / 10000; Merchant adds base/2,
  MasterMerchant adds base × 65/100 (added, not instead). Then 48b4de0 ALWAYS, tag or not:
  p = the price here of a good of cost 1000 (48b4d0e: tag, else attitude). p = 0 (free): sells for
  0. s2 = sell × 10 / p × 100 + (sell × 10 % p) × 100 / p. s2 <= sell: s2. Else cap = the item's
  buy price here less the merchant's share (0, 30, 45%): s2 > cap ? max(cap, sell) : s2. So a good
  price level raises the sale, a bad one lowers it, and buying to resell never pays. Not in the
  spec of 1.2. **code**
- Buy price (48b4d0e): the tag percent INSTEAD of the attitude; base cost above 10,000,000 stays as
  it is; free = 0 for the player, 1 for an AI army. With several price tags the LAST one counts.
  **code**
- Price percents by level (48b73f7 + level): expensive 3, 2, 1 = 170, 145, 125; no tag 110; cheap
  1, 2, 3 = 100, 90, 75; free = 0 (but 1 in one of the two uses). Without a digit 1-3 the strongest.
  With a tag the owner's attitude is not asked (4a03ec); price = (price × percent + 50) / 100, not
  above 10,000,000. **code**

### Tags in building descriptions (`.f73`)

Reader 48b36a6 (words table 48b7560), rules 48b3809, price 48b4d0e, the text shown without tags
48b4ea4. **code**

- What is a tag (48b36a6): "[", at once one of the six words (0 запрет, 1 только, 2 обязательно,
  3 дешево, 4 дорого, 5 бесплатно; case ignored, 48b3519), up to "]". For 0-2: item kinds (table
  48b7460) or numbers and ranges a-b; any unknown word = the whole thing is plain text; empty =
  plain text. 3, 4: at most one digit (1-3, else the strongest = 3); 5: no digits. Numbers above
  1023 are dropped; ranges on "must have" go in one by one, at most 24 entries in all. **code**
- The kind table (48b7460): 12 bytes each — a stem of up to 10 letters plus a u16 kind mask; a word
  matches by its beginning. Bit k = item kind k (melee, ranged, armour, helmet, shield, staff,
  amulet, ring, potion, other); the village kinds share the mask (blessing, healing, hides, mana,
  wages). Item kind = item record +0x24. **code**
- Kinds in the rules: rules of function 32 gold 8 replace the tag "only" lists; gold 9 kinds are
  added to "forbidden". **code**
- Restock with tags (48b49dc), in this order: (1) random goods that are forbidden leave the shelf,
  with "only" ALL random goods leave; event goods (negative) always stay. (2) room = random places
  (at most 12) minus the event goods. (3) "must have", in the written order: a kind is met by a good
  of that kind already on the shelf, else one is drawn from the kind's candidates (48b3aed); a good
  already there = nothing; room left = first empty place, else it replaces a random good that is not
  itself "must have"; none = dropped. (4) with "only": candidates = its numbers that are not
  forbidden + the candidates of its kinds; places are filled by random draws, one good at most
  twice, but once when the highest price is 501 or more. "Forbidden" does not hold back "must have"
  numbers. The original's draw runs first (each candidate list goes through 48b480e), then 48b49dc
  works on its result. **code**
- Without "only": the original's own random draw, each candidate tested against "forbidden"
  (48b480e); also without any tag, the wider search runs after 20 lists in a row with fewer than 2
  candidates, or at once in the rebuild after a list ran down to one (4be8a3). The wider search:
  round k = 1-33: lowest price >> (k mod 16), goods' price >> (k mod 16) against the highest, no
  upper limit when k mod 17 is 15 or 16, "forbidden" itself ignored from k = 17 on; the first round
  with two or more candidates wins. **code**
- Village offers (48b703b): five kinds in the order spell, healing, hides, mana, wages (1-5).
  Offered for sure = "must have" minus "forbidden" (hides also drop out when the hero's bag count
  [0x68e0e0] is above 24): one of them at random, whatever "only" says. None = the original's own
  random offer; it is cancelled when forbidden, or when an "only" list exists and it is not in it.
  **code**

## 5. Map functions

### Records and dispatcher

- Event record: 0xab bytes; base [0x68ecec], count [0x68ecdc]; +0x94 the marker, +0x11 the number,
  +0x53 XP, +0x55 gold, +0x59 mana (signed words), +0x9a a "switched off" byte (as functions 25, 31,
  32 use it). Building record: 0x166 bytes; base [0x68ece0], count [0x68ecd0], 1-based; a bad
  number is skipped (48b34af). Army record: 0x3827 bytes at 0x26fb000; last number [0x68ecd4],
  0 = the player. **code**
- Dispatcher (`.f73`, compiled from C): 4ab555 → 48b248b → 48b5534, jump table 48b7360 for numbers
  6-33. An entry 48b5577 returns 0: the older code goes on (7, 8, 10, 12-19, 21-24, 26). Return 1 =
  done, the older code is skipped. New or changed there: 6 (48b5570), 9 (48b56b5), 11 (48b5758),
  20 (48b69d1 → 48b3203), 25 (48b59c0), 27 (48b5a56), 28 (48b5b3d), 29 (48b62d1), 30 (48b6304),
  31 (48b5bf1), 32 (48b5d84), 33 (48b5c92). Elsewhere: 24 `.opt` 47a2aa0; 25 and 26 `.snd`
  48a90b9, 48a97b4; 22 and 23: their own hooks below. **code**
- Limits: the exe's own refusal texts say armies up to 1022 and maps up to 1024 x 1024 (26e02eb,
  26e0339). **data** The real check: more than 1022 armies or a map above 1,081,344 tiles
  (1024 x 1056) = a message and the game ends (26e01b1). Events are numbered by u16; named characters to 4000.
  **code**

### Selectors: units by kind or by name (gold 1000 and up; 48b6b31, 48b2ea6)

For functions 6, 7, 11, 12, 13, 23 (14 has its own way: not read). Gold 1001-1999 = every unit of
that kind; 2001-2999 = the named one (unit +0x14 + 1 = the number); for 13 also 3000 and 4000 up to
4999. Above the function's range or no match = done, nothing happens. Only the first 12 units of the
army or garrison. The game then runs the same event once per matching slot with gold = the slot
(13 with 3000+: slot + 100), 12 only for the first match, and puts the gold back. **code**

### Field width of functions 1-5

Now known per field: table 47a2f00, one byte per offset of the event record (0xab bytes): 4 =
dword (only offset 0x2), 2 = word (offsets 0x6, 0x8, 0xb, 0xd, 0x13, 0x15, 0x19, 0x39, 0x3b, 0x3e,
0x40, 0x46, 0x48, 0x4d, 0x4f, 0x53, 0x55, 0x59, 0x7c, 0x7e, 0x80, 0x82, 0x84, 0x86, 0x8a, 0xa3),
anything else = one byte. Event number and field are checked (47a2347: must be a real event; field
above 0xaa = nothing). 1.2 poked single bytes and checked less. Both argument sets stay: the event's
own (XP 0x53, gold 0x55, mana 0x59) and the second one (offsets 0x15, 0x13, 0x19 with the action in
0xb). **code**

- **1** — adds the value to the field. A byte wraps as before; a word is kept within
  −32768..32767; a dword is plain 32 bits. **code**
- **2** — sets the field (47a2396), the same width rules. A 1.2 map that poked the HIGH byte of a
  word (field+1) still works on that byte (its own table entry is 0 = byte), but one that added to
  the low byte now carries into the high one. A visible change for old maps, small. **code**
- **3, 4, 5** — a condition (47a2455): field <= / = / >= the value, for the whole field; a byte is
  taken as signed only when the value is below 0. A bad event or field = the condition fails.
  **code**

### The other functions

- **6** — taken over only for mana 2, 3, 11-14, 21-24 (mask 0xfe1f87f3 = the values left to the
  older code). x the target: army 0..last, or a building's garrison (building +0x156, none =
  nothing). g the slot: −1 = all 12 slots, 0-11 = that slot. m the mode. Lock bits are byte 2 of the
  dword at unit +0x18 (0x110000 << cell). m 2: each picked artefact goes into its cell (an empty
  pick leaves the old one), all four cells locked. m 3: all four unlocked. m 11-14: the pick with
  the same position goes into cell 1-4 if there is one, that cell locked. m 21-24: that cell
  unlocked. The selector works (above). **code**
- **7** — keeps the 1.2 behaviour (events.md); the beta adds the selector. **code**
- **8** — keeps the 1.2 behaviour (events.md). **code**
- **9** (48b56b5) — mana 1: the new mode, group 1-4 only, else nothing. The holder (army, player,
  building) gets the group (+0x16ab; a building +0x151) and its four attitudes (+0x16af..+0x16b2; a
  building +0x152) become that group's row of the map header's relation table; a header of sixteen
  zeros = the default table (48b7898). Any other mana: the older code, the group only. **code**
- **10** — keeps the 1.2 behaviour (events.md). **code**
- **11** — taken over when mana is 1, 2 or below 0, or when a picked spell is "instant" (48b2702:
  spell +0x284, +0x288 or +0x30c not 0, and its byte in 48ba1a0, which is 1 for every spell that
  exists). x the target and g the slot as in 6; m the mode. Mana 0: the unit's four timed-spell
  slots (+0x24, 8 bytes: spell, end time) are emptied, then the picks go in for good (end
  0x7f000000). 1: added for good. 2: removed. −N: added until now + N × 6000 clock units
  ([0x68dcb8]). Adding (48b2695): expired slots are freed on the way; the same spell keeps the
  later end; else the first free slot; none free = not added.
  The instant part (48b2786), only for slots below the army's unit count and units with hits above
  0, in the original's order (life lost, fixed, percent): hits += +0x284, plus +0x288 percent (above
  0: of the full hits; below 0: of the hits after the flat part). At or above full = full (−1). At
  or below 0 = dead, but 1 for a garrison or an army not on the map. Dead units are left out. A
  spell with +0x30c (= p-LifeLose; unit +0x1bf = its life-lost percent) acts once, on the first slot
  handled. 48b2746: the spell also has a lasting part (any stat change in its d or p block, or a
  Bonus key; 48ba5a0); with a lasting part the pick is also added as mana 1; no free slot = it does
  not act either. Mana 0 with an instant pick: all four slots emptied first, lasting picks go to
  their own slot for good, instant ones act at once. After the instant part 48b2307 clears away a
  dead army. The selector works. **code**
- **12** — keeps the 1.2 behaviour (events.md); the beta adds the selector; only the first match
  runs the event. **code**
- **13** (c27f2d) — gold 99 and more = minus 100 and "with levels"; the selector takes 3000-4999 too
  (48b6b31; the slot is then handed over as slot + 100). Mana below 0: experience += mana, may stay
  below 0; with levels, while the experience is below 0 and the level (+0x10) above 0: one level
  less, experience += that level's need (492720); a need of 0 or less still takes the level
  (c27fe0). Mana 0 and above: the level-up routine 49273c as before. **code**
- **14** — a condition; the beta's helper (c28075, 47a800e): x = army, g = unit slot (−1 = all; a
  slot past the count = "missing"), and the event's four spell picks (+0x5d..). Each picked spell is
  looked for in the unit's four spell slots (army +0x28, 8 bytes each). Mana 0: every looked-at unit
  has every pick; 1: none of them has any; 2: at least one has at least one; 3: at least one lacks
  at least one; anything else = 0. Gold from 1000 on = the selector (48b24a6, 48b6c64) over the
  matching units, dead ones too; no match = "lacks"; a building, no army or gold above 2999 = the
  condition fails. **code**
- **15-18** — keep the 1.2 behaviour (events.md). **code**
- **19** — a condition; the beta's new check (c33b40): an army number past the last one = the
  condition fails (1.2 read past the table). **code**
- **20** — mana 1..last army: moves that AI army to x:gold (x the cell), clamped to the map; mana
  <= 0: the older code (the player). A gone army (+4 = 0xfe): nothing. Not active yet: only its
  start and position change. Active: rings 0-4 around the place, row by row, first free tile, in two
  passes (48b3133): free = on the map, not the player's cell, nobody standing or drawn there, and in
  the first pass also a cell the army's own cost map (land or ship) lets it walk; the second pass
  drops that last test; none = nothing. The target being its present cell = nothing (48b32a8). Its
  units' hits are kept, a patrol moves along with the same radius. (The 14-ring case not read.)
  **code**
- **21** — a condition; the beta's fixed named-squad check (c2a9c0): the event's three required
  units (word lists read through 26e2415 and c2b651): each one set must be in the player's army,
  alive (hits not 0), with that kind AND that name/number (unit +0x14); one missing = the condition
  fails. An empty named field is skipped. This fixes 1.2's "one type off". **code**
- **22** (47a261c) — the dispatcher's entry returns 0 (the 1.2 code goes on); the beta's part is
  this hook. Mana 0 sets byte 0x26fe825 (the player's army +0x3825), any other mana clears it. While
  it is set the lost-battle and all-dead defeats are passed over (47a2867, 47a288b, 47a28a3) and the
  formation is kept by unit place (47a273c, 47a27b4): back to the map, events are checked at once.
  The army is dead, the hero has 0 hits. Off again on a new map. (The exact screens passed over not
  checked.) **code**
- **23** (47a2633) — the dispatcher's entry returns 0; the beta's part is this hook. Mana 0 or a bad
  target = nothing. x the army 0..last or a garrison; g −1 = the army's whole count, else one slot
  below the count. change = (full hits × mana + 50 with mana's sign) / 100, cut toward 0; 0 becomes
  1 with mana's sign; added to the hits (full counts as full). At or above full = full (−1). At or
  below 0: a dead one stays dead; a living one gets 0, but 1 in a garrison or an army not on the
  map. After it (player, armies on the map) 47a272e → 4905de, the older end-of-army code: first it
  empties the four spell slots of dead units; the rest not read. The selector works. **code**
- **24** (47a2aa0) — the event's spell shows on the map. x the target: 0 = the hero, above 0 = an
  army that is on the map (else nothing), below 0 = building |x|; its top left tile (+0, +2) is the
  place. The spell = event +0x51 (1 .. count, else nothing). g not 0 = the camera stays. Mana 0 on an
  army = the spell acts, else only the picture. Queued: a glide of 900 ms (0x384) to the place, kept
  inside the map (47a2bdb; always, unless the camera is there to the pixel: the 300 px of a cast
  spell, 4afa98, are not asked); for a target other than the hero the "show army" opening of radius
  6 as in 4af83c; then the spell's map animation (47a2d17, 4af2f8) which applies the spell to the army
  (4900fc) unless it is a picture only (0x10000: building, or mana not 0); gold 0 = a glide back to
  the hero, else the camera stays. The event's spell field +0x51 is then NOT cast on the hero as in
  an ordinary event (47a2dbd). It sets 68eca4 = 1 (cast by an event): on the hero the spell lasts
  the longer "event" time (490557-4905ce), on other armies the ordinary one. **code**
- **25** — the decision code is 48b59c0 (`.f73`), the playing is `.snd` (48a90b9); the choice
  48b2d78, the start 48b4f72, the end 48b512c. Only events that are on (+0x9a = 1). Gold 4, 5, above
  1000 or below 0 = battle music: earlier events with the same gold are switched off; this one is
  kept on when XP is 1-255 or −1. Own key (1000 + army, or minus the building's number) beats 5,
  5 beats 4. 5 is switched off at the battle's end only when it was the one playing; if its file is
  missing it is switched off at once and the next best plays. File −1 = the game's own theme; a
  mode 2 loop of the map is silenced for that battle. Else XP <= 0 stops the sounds, above 255
  nothing; gold 0-3 the mode (any other = 0), bit 2 = the looped channel; volume = mana, <= 0 or
  > 100 = 100. **code**
- **26** — XP 1-255 the file, gold the screen mode, mana the repeats (at least 1); the playing is
  `.snd` (48a97b4). Razdor: `src/ui/gif_player.rs`. **code**
- **27** — number below 0 or past the last army: nothing. Player: gold 0 stops them (mark "STOP" at
  +0x16bc), any other gold frees them. Army: gold below 0 = patrol off (+0x16bb = 0); gold >= 0 =
  patrol on with radius gold (+0x16bc) around a point: mana 1, or an army not active yet = its start
  (+0x171c), else where it stands (+0x1724); then its goal is dropped. **code**
- **28** — x = the building, sign ignored. Gold −1 = no owner (group 3, colour 0); 0..last army =
  owner, with that army's group and colour; below −1 nothing. An army other than the player with no
  home building (+0x16b3) gets this one. **code**
- **29** — x = 0..last army (0 = the player); gold above 0 sets the mark 0x5950304e at +0x3816, else
  clears it. At the noon pay (48b20b8, called from 4a43f4 and c25f1c, for the player and the AI):
  with the mark, gold below 0 becomes 0 and the army counts as having enough gold; the mark clears
  the mana-short flag at every noon, also with enough gold (48b20d4). **code**
- **30** — x = the building, sign ignored. Mana 101-115 without 113 and 114 = change the building's
  kind to mana−100 (a bridge, kinds 13 and 14, never); mana 0-15 = only the picture's kind, 0 = the
  present one; else nothing. Gold 0 with a kind change: only the kind. Else gold 1-256 = the
  picture; no such picture = nothing at all, the kind stays too. Then +4 = picture−1, +5 = picture
  kind, size +0x121, +0x122 from the picture's own table (48bb000, filled by the picture loader
  48b2110 from 4cebd5 — the footprint), the bottom right corner stays, +0 and +2 move. Same size:
  done. Tiles outside the new shape are freed, new ones taken only when nobody's and empty. New
  width > height: one extra row on top, as everywhere. 48b2972 writes a tile's three cost maps
  (68e790 foot, 68e794, 68e798 ship): a freed tile with 3 and 3: by surface code s,
  c = [4ed128 + 4s] (2 1 − − 3 5 5 5 8 − 5 5 4 5 6 −), water (s <= 2): 0, c, c; land: c, 5c, 0; a
  taken tile: 3, 6, 3, only when its foot cost was not 0. Armies standing on it are moved as by
  function 20 (rings up to 13), the hero to the nearest free tile (rings 1-13); AI armies on the map
  within 25 tiles drop their route. Kind change (48b2fb2): same kind = nothing. To city, castle,
  fort or ruin (1, 3, 4, 12) without a garrison record: one is made from the guard slots (+0x13a,
  3 bytes each). To a ruin: also the owner is taken away (48b2052 on +0x124). Then +6 = the kind,
  49e234 only redraws the marks of the minimap. **code**
- **31** — gold 1-4 sets a rule: earlier function 31 events with the same XP and gold are switched
  off, this one is kept on (+0x9a = 1). Gold 0 with mana −1 resets: all rules, or with XP not 0 the
  rules of that XP.
  Which rule wins (48b2b4b): the event must be switched on (+0x9a = 1). A rule of the army itself
  wins; its mana below 0 = no rule at all, the general one does not count either. Else the last
  general one (XP 0). None = no change.
  How it is applied (48b4637, the player's experience): base × [0x4ed3f0] × [0x68e784] × army
  correction (+0x3823) / 1,000,000, then × percent / 100 if a rule 1 exists; above 5256 = 5256; then
  not above rule 2. Rules are found by 48b2b4b(army, gold). Rule 1 = percent of the player's gain
  per unit, before the cap of 5256; rule 2 = its maximum after it (48b4637); rule 3 = the most gold
  of the victory report, treasury and units' money together (48b47e8 on 668ce4); rule 4 = percent of
  the gain of an AI army's units, the army or garrison that GAINS (48b46e6):
  trunc(share × AIpercent / 100 × rule / 100), at most 5256; 0 = nothing at all. An army's own rule
  with mana −1 is an exception from the general one. **code**
- **32** — x = the building, sign ignored; a ruin (kind 12) or gold below 0, 11-1000, 2000 and up:
  nothing. Fields: shelf +0x88, 12 words, goods put there by an event are NEGATIVE, random ones
  positive; spells +0x134, 6 bytes (high bytes in a table beside); random places +0x127; lowest and
  highest price +0x14d, +0x14f; market open +0x15a; hire slots +0x108, 6 × (kind, now, refill).
  - Gold 0 add: an item goes to the first empty place, else over the last random one, else it is
    dropped; a spell already there or a seventh is dropped. 1 remove (goods of both signs).
    2 = clear goods if items are picked, clear spells if spells are picked, then add. 3 = clear
    goods unless mana 2, spells unless mana 1. 4 = random places 0-12; mana <= 0 also removes the
    random goods. 5, 6 = the prices, at least 0. 7 = restock.
  - After 0-7: with random places and highest price 0 the price becomes [0x4ed474]; restock at once
    (4be178) on 4 and 7, or when the market was closed; the market is open when the shelf or the
    random places are not empty. If the hero is in that building with the shop loaded ([0x68dc74],
    byte [0x66d008]), the shown shelf is taken first and written back after.
  - 8, 9 (read at 48b39be-48b3a4a per building, cached by day and building): events of function 32
    that are kept on (+0x9a = 1); mana 1-10 = the kind (bit mana−1). Rules 8 together REPLACE the
    "only" kinds and numbers of the tags (48b39a8-48b3a5a), rules 9 are ORed to the forbidden kinds
    (48b3a62). Other values do nothing. Mana 0 = this building's rules with that gold are switched
    off.
  - 10: all hire slots cleared. 1001-1999: unit kind gold−1000; mana 0 removes it; else now = |mana|
    up to 99, refill = the same for mana above 0 and 0 below; an existing slot is rewritten, else
    the first free one, none = nothing. A unit whose nature (not 0) turns on building +0x164 ("all
    kinds of troops"). Slots are then closed up, +0x126 = any left. **code**
- **33** — gold 0-2, XP not 0 and a real army or building; else nothing. Text = the event's own
  (texts [0x68ed0c], 12 bytes each, +8 or else +4). Gold 0 and 1: runs of blanks and control
  characters become one space, ends trimmed, cut at 80; empty = nothing. Gold 2: as it is. Written
  to the army's ([0x68ed04]) or building's ([0x68ed08]) string number gold. **code**

### New grounds and hills (`.ter`, `.opt`)

- Terrain codes 16-19 are new pictures of old grounds: at the load the game keeps the code for
  drawing and plays the cell as plain 6, lowland 5, snow 14, sand 10 (47a4040, table 47a40ec); a
  code from 20 on is plain for both. Without the new picture file the old ground's is drawn
  (47a40b0). **code**
- Massifs with a picture of 70 and up: the side is ((picture − 10) mod 60 + 10) div 10, so 1-6 again
  (47a3380). **code**

### The map file: two extra blocks (and DTPL)

Two extra blocks after the older content, found by their marks; the older reader ignores them. None
of the community installs checked here carries a DTWX (grep). **code**

- **Points past 255**: a point's number is its place in the file's list, counted from 1 (0x4b314c); the
  record's own byte is not read. The guide gives 8192 points and 5000 events per building or point.
- **DTWX** (c2aebd, called in the map loader): bytes "DTWX", a dword, then a dword count (up to
  0x200000), then count records of 6 bytes: kind u8, index u16, offset u16, value u8. Each puts one
  byte into a side table that goes with a record: the high byte or an extra field. Value = own byte
  + 255 × side byte, side 0 = the old value; a field whose own byte is 0 stays empty (the readers
  test the own byte first). Which field: always the one at the SAME offset of the record itself.
  Routing order (26e2139 → 47a8099 → 26e0109 → c2af8f): kind 1 army, index below 0x404; kind 2
  building, index below 0x2000; kind 3 events (index u16); kind 5 events too; kind 6 named characters
  0x21-0xfa0 (33-4000); kind 7 presets; kind 0 header; kind 4 and others ignored.
  - Kind 0, the header (offset from its start; the three hero presets at 0x3c + 50 × p): map-wide
    fields (offset below 0x12f, index 0); in a preset the six unit slots (19-36, three bytes each,
    the first = the unit kind; c2b15e), artefacts 41-43 (c2b092), spells 44 and on (c2b0f8).
  - Kind 7: index 0x10 + p (p = 0-2), 0x32 bytes each: the side byte of preset p's start building
    (preset offset 16). 26df070.
  - Kind 1, an army record (89 bytes): leader unit 26 (c2b288), unit slots 28-45 (three bytes each,
    the first = the kind; c2b288), artefacts 50-52 (c2b1bc, c2b1ef), named character 58
    (26e23f8 → 26e2085). Own tables by army number, each offset + 0x100: 0x119 = army byte 0x19
    (home building), 0x13a = army byte 0x3a (named character), 0x154 = army byte 0x54 (spell cast on
    the army). Home building: own + 255 × side, own 0 = none (26df01f). Named character: own not 0
    = own; else n = [offset 0x3a] + 256 × [offset 0x13a], n not 0 = n + 255 (26e2085). Spell: own +
    255 × side (47a8060).
  - Kind 2, buildings: offsets below 0x166. Owner +0x124 (26e0078: own + 255 × side; 255 with side
    0 = nobody), spells +0x134-0x139, hire kinds +0x108 and on, step 3.
  - Kind 3: event record 0xab as in 1.2 (c2afe9). Kind 5: same table as 3 for offsets below 0xab;
    0x100+ = 16 more bytes, given by offset−0x100 in 0x28-0x2a, 0x65-0x68, 0x6d-0x70 (26e2055).
    Events: value = own byte + 255 × side byte (c2b4dc, c2b476); seen for armies and buildings at
    +0x0f, +0x10, +0x36, +0x37, +0x43, +0x44, +0x4a, +0x4b, +0x79-0x7b, +0x88, +0x8e, +0x90,
    +0x92, +0x93, and for artefacts and spells at +0x51, +0x5d-0x60, +0x71-0x74. Names of
    characters in events (+0x28-0x2a, +0x65-0x68, +0x6d-0x70), 26e2000, as an army's own (+0x3a,
    26e2085): own byte not 0 = that; else n = side byte + 256 × the byte from offset 0x100 + the
    field's (kind 5; an army's: kind 1, 0x13a); n not 0 = named character n + 255.
  - Kind 6 (26e2197): the named characters 33-4000, past the map's own 32: 66 bytes each, +0 the
    unit's kind, +1 the name's length, +2 the name.
  - Tile owners: 26e0000, own | side << 8. Tile owners above 255 exist only at run time and in the
    saves (425d000), not in the map file.
  - With side 0 a second step looks the number up in a table (c2b032, c2b062: 17b60c0, 17b62c0; an
    empty entry = the number itself): DTPL fills it (below).
  **Razdor: implemented** — `src/dt/dtm.rs` reads the block, `src/dt/dtm_wide.rs` applies it.
- **DTPL** (c2ac18): marker "DTPL" + u16, then three u16 counts (+6, +8, +10), then three word
  lists: [1] artefacts (17b60c0), [2] spells (17b62c0), [3] units (17b64c0). Entry i of a list
  (1-255) = the real number that the map's byte i means; 0 or no entry = the byte itself. Used only
  where the DTWX side byte is 0. Units: the whole unit table is rearranged at the load (c2ad80) with
  the upgrade links renumbered, so a byte i is unit list[i]. **Razdor: implemented** (`src/dt/dtm_wide.rs`).
- **DTEL** (48b6dae): bytes "DTELEL01", a dword count (up to 0x100000), count words = one pool of
  event numbers. A list is long when its marker is there (48b2f3f): word 0x4c45 ("EL"), word length,
  dword start in the pool. A point (record 0x63 bytes): marker at +0x40. A building: marker at
  +0x80, in place of its slots 61-64, and its used count +0x120 is exactly 60. Bad start or length =
  not a long list. So an old game sees the first 60 and 5. **Razdor: implemented** —
  `src/dt/dtm.rs` reads DTEL (LONG_EVENTS_MARK, read_long_events, marker_events, event_list).
- Saves of the beta: extra blocks "DTA9" (26e021d, tile owners) and "DT10" (26e21f7, names and event
  bytes). Razdor has its own saves: not needed.

## 6. Known differences and open points

Notes against code (both places given, no choice made):

1. **Suicide.** The second removal after a DeathCurse (§2) is an original bug: Razdor does not take
   the next unit.
2. **Looped map sounds.** The original pauses a looped sound for a battle's own music and goes on
   from the same place (48b4fe2, 48b5108). Razdor cannot pause a sound: it runs on unheard.
3. **Function 20 for the player.** The original writes the clamped cell with no search (c33d50);
   Razdor's `teleport_player` looks for a free cell near it, in 1.2 too.

Other open points:

- The 14-ring case of function 20: not read.
- Function 22: the exact screens passed over not checked.
- 4905de (function 23's end-of-army code): the rest not read.
- The sections `.icons`, `.lb`, `.rc11`: read only where a rule above names them (the widening of
  numbers, pictures of cards and bonuses).
- Armies: the exe's own texts say 1022; another count seen goes to 1023; the map block's check is
  index below 0x404. Why the difference: not known.
- A controlled enemy unit attacking itself by the second mouse event of its own card (47a6d0f; most
  likely the right button, not proven): Razdor leaves it out.
- Draft-only items (from the notes' drafts of the changed `.mod` places; a reading aid, never a
  source): c26c66 — a cap of four uses of a value 200/160 written to +0x28 at 48f3de is gone;
  c27028, c27052, c27076, c26f7e, c27136, c271de, c272b8 — Splash finds its two neighbours by army
  slot remembered at the blow, not by column while units die meanwhile; c27248 — a bounds check;
  c2745c — Caster is looked for in the army at the moment instead of an old flag; c2787d… — function
  arguments read as words; c27418 — a column distance limit (less than 2) in a row test is gone,
  which blow it belongs to not known; event functions 6-13 in `.mod` — each now first checks its
  target (47a2200: army number, garrison exists, slot 0-11), a bad one = nothing, and item, spell
  and army numbers are read through c2b476 (wider than a byte, see DTWX); function 13 with mana
  below 0 no longer goes through the level-up routine: the unit's experience dword (+4) just gets
  mana added, can go below 0 (c27f2d); function 20 for the player: column and row clamped to the map
  (c28807); the random draw c28db8 has a new formula (same range, even chances); the tag stem values
  (48b7460).

## 7. Razdor now → original

Razdor: `src/dt/install.rs` (`is_beta_exe`, `build`), `src/dt/data.rs` (`Build`, `has_beta_features`,
the unit keys), `src/rules/battle.rs` (the gates and the bonuses), `src/rules/events.rs`
(`beta_field_width`, the selectors, the opcodes, the conditions), `src/rules/script.rs`,
`src/rules/economy.rs`, `src/rules/tags.rs`, `src/rules/game.rs`, `src/rules/world.rs`,
`src/dt/dtm.rs`. The build is set at load from the exe; Community 1.2 is the default and unchanged.

| Item | Razdor now | Status |
|---|---|---|
| Build detection | `is_beta_exe`: a `.f73` or `.avg` section; `Build::CommunityBeta121`, `has_beta_features` | Same |
| Magic drain | the 1.2 patch's drain on the beta | Same |
| Neighbour raise (Vanguard/Bastion) | `neighbour_percent` (0x47901f0): the left and right cells of the unit's row, any row — Razdor's rows are numbered 1-3 | Same |
| Row raise (HoldLine) | `hold_line_percent` (0x47902a6): rows 1-2, itself included | Same |
| The raise on both sides of the blow | `physical_damage` + `raise_percent` (0x4790000, 0x47901cc) | Same |
| Magic power: the caster's neighbour percent only | the magic path raises the power by `neighbour_percent` (0x479010e) | Same |
| Bastion once, with the building test | the battle-record gate (0x479038a, 0x4790367); the turn doubling off (c26ed6) | Same |
| ArmorBreaker 40% | the on-hit block (c292b7 …) | Same |
| Bleed 66% of the largest | the bleed value and its tick (0x4792048) | Same |
| Hunger: a kill sets full HP | the melee-kill heal | Same |
| CtrPoison −15 floor | the poison writers | Same |
| Immunity | the poison gate | Same |
| The three Enchants | the after-hit call (0x4790fe6) | Same |
| Blades | the damage tail (0x4790e64, 0x47a3f90) | Same |
| LifeDebt | the debt sums and the tick (0x4791461, 0x4791504) | Same |
| Redirect | the damage routine's two parts (0x479124e, 0x47912f5) | Same |
| Herbalist | the potion path (0x479162b, 0x47915a6) | Same |
| EternalGift | the curse floor (0x4791e9b); the blessing adds | Same (the pre-blessing raise 0x4791e0e is not cited in the code) |
| EternalManeuvers | the curse and blessing branches require the caster's EternalGift, as both hooks are reached only with it (c2a0c2, c29e6d) | Same |
| FateGift | the on-hit block (c33749), `Fighter::own` | Same |
| Suicide | the death at once (4791dcd) | Same, except the second removal (§6.1) |
| ForceRow, AlwaysFirst, MagicMoves, GhostLimit, TentNoBuff | the unit keys and their rules | Same |
| Amok, Taunt, Control | the marks, the moves, the AI, the screen control | Same, except the self-attack of a controlled unit (47a6d0f) is left out |
| The "hero at 1 HP" condition at 0 hits | byte 145 also holds at 0 HP on the beta (0x47a261c) | Kept rule |
| WarEconomy hiring ×67 | `Game::hire_price` | Same |
| WarEconomy/AddPayment pay | `beta_bill_cut`: ×50 rounded, else ×70, never both | Same |
| MasterMerchant, the living-bearer test | `has_master_merchant`, `squad_living_has` (0x47a3d00); the pack part is Razdor's deviation (an option) | Same on the army |
| The sale and buy prices, the tags | `sell_price`, `location_tags`, `tags.rs` | Same |
| Restock with tags, the wide search, the villages | the restock and `visit_village` paths | Same |
| Functions 1-5 field widths | `beta_field_width` | Same |
| The selectors | the selector before the functions 6, 7, 11, 12, 13, 23; 13's 3000-4999 (0x48b6b31) | Same |
| Function 6 (artefact cells) | the opcode 6 modes | Same |
| Function 9 | the opcode 9; mana 1 also writes the group's row of the map's relations (0x48b56b5) | Same |
| Function 11 (timed and instant spells) | the opcode 11 modes and the instant part | Same |
| Functions 13, 14, 19, 21 | levels taken with the experience (0xc27f2d); the beta's tests (0xc28070, 0x47a800e, 0xc33b40, 0xc2a9c0) | Same |
| Function 20 (move an army) | the opcode 20 modes, the free cell in two passes (0x48b3133) | Same for an army; the player differs (§6.3) |
| Function 22 (defeat switch) | the opcode 22 switch; the formation kept | Same |
| Function 23 (hits change) | the opcode 23 and `change_unit_hp` | Same; Razdor also keeps the rule that the leader keeps 1 hit while others live (`leader_keeps`) — the original's code past 4905de not read, so parity unknown |
| Function 24 (show a spell) | the opcode 24 queue | Same |
| Function 25 (sounds and music) | the opcode 25 and the music paths | Same, except the pause (§6.2) |
| Function 26 | `src/ui/gif_player.rs`: the GIF of the map's folder, once or looped | Same |
| Functions 27-33 | the opcodes 27-33 and the world-side rules | Same |
| Function 31 rules | `reward_rule` and the experience paths | Same |
| DTEL | `dtm.rs` reads the long-event lists | Same |
| DTWX, DTPL | `Scenario::widened` (`src/dt/dtm_wide.rs`): the game plays a copy of the map with the real numbers; the editor and the writer keep the file's bytes | Same; a portrait (+0x52) and the unit numbers in functions 7 and 1001-1999 do not go through the DTPL unit list |
| Grounds 16-19, hills from 70 | `Scenario::widened` and `map::object_side`: the same ground and size | Same rules; the new ground pictures are never drawn (the old ground's is) |
| The beta's saves (DTA9, DT10) | Razdor's own saves | Not needed |