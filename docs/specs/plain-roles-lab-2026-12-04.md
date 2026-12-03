# Plain roles lab (2026-12-04)

Question: does the original battle AI play better when a unit's role ignores the flat bonus
additions? A player (Discord, 2026-12-03) pointed at the role formula of the original (4836cc):
score = best of AB/AS/MP + a third of the other two, plus GodAnger +10, ArmorIgnore +15,
GodStrike +20, FlankStrike +10, Counterblow +AB; a mage if MP reaches score/1.5, else a shooter if
AS does, else a warrior. Razdor already matches it (`experience::role`, `battle.rs`
`ai_power_role`). The idea for the «Раздор» AI (backlog 1705): drop the bonus additions, so that a
good shooter with a damage bonus is not kept in front as a warrior.

## What was tested

- `experience::role_plain`: the same formula without the bonus additions. It only lowers the
  thresholds, so a role can only move melee → shooter, melee → mage or shooter → mage.
- Lab only (`Battle::use_plain_roles`, `lab::Config::OrigPlain`, `razdor-maxlab roles` and
  `h2h --a origplain`): the side's `ai_role` (front-row retreat, targeting, threat, blessing) and,
  for the enemy only, the AI's deployment. The player's side keeps its recorded human placement.
- Starts: the 2,727 uploaded player battles (`razdor-stats/battles/decisions-all/battles`); 2,458
  open (the rest are mod or other-game records the lab refuses). Each played twice per
  configuration (both orientations): `orig` vs `orig` as the baseline, `origplain` vs `orig`.
  Results: `/mnt/ai_models/razdor-stats/battles/maxlab/plain-roles-2026-12-04/`.

## Results

| | Count |
|---|---|
| Battles opened | 2,458 |
| Battles where any enemy unit changes role | 0 |
| Battles where any player unit changes role | 16 (2 melee → shooter, 14 melee → mage) |
| Games compared (battle × side) | 4,916 |
| Games where the winner changed | 0 (McNemar p = 1) |
| Mean change of worth kept / taken | 0.0‰ / +0.1‰ (all games); 0 / +11.8‰ on the 16 flip battles |

## Verdict

No gain. In the original campaign's and the community's armies the bonus additions almost never
decide a role: enemy units never flip, and the 16 player-side flips change no outcome. Not worth a
switch or a «Раздор» style on its own. The lab code stays (it costs nothing at play time; the flag is
lab-only and never saved). Any later role idea for the «Раздор» styles can reuse `origplain`.
