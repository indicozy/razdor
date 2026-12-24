# Package scenes: a battle called off, a big picture, music, and starting a package (2026-12-24)

Follows `package-play-2026-12-15.md`. All of it is Razdor's own package feature: with no package loaded nothing
changes (`docs/flows/studio.md`, "Parity guarantees"). Approved by the owner on 2026-12-24 for a one-map story package.

## Approaches considered for the interrupted battle

- **A battle moment and an action that calls the battle off (picked, the owner's idea).** A real battle runs, the
  story stops it.
- A messenger army met before the battle: no engine work, but no battle is ever seen. Dropped.
- Scripted (Lua) battles from `v2-packages`: far larger than this needs. Dropped.

## R1. Rules and format

- Event `battle_round`: keys `army` and `round` (1 or more). It fires once the battle against that army reaches the
  start of that round. **If the battle would end earlier (either side beaten), it fires then**, before the battle is
  settled, so a story that calls the battle off cannot be skipped by a quick win or lost by a defeat.
- Action `wait_hours = n` (1 to 24): map time runs only while the hero walks or waits, so a story starts the player's wait
  to let armies move. The action keeps the hours (`Game::take_story_wait`); the map screen begins the wait when no window is open.
- Action `call_off_battle = true`: the running battle ends with no winner. The squad, the armies and a garrison are put
  back as the battle began (`Game::battle_undo`, as `Game::retreat_battle` does), with no dead, experience, loot or
  chronicle entry. It does not need `can_retreat`. The army forgets the hero for 120 minutes. The rewind happens at the
  action, so actions after it act on the restored armies; `razdor-pack check` warns when an army action stands before it
  in the same list. Outside a battle it does nothing.
- `Game::story_stop_round(&self) -> Option<u32>`: the lowest round a not yet fired `battle_round` trigger waits for
  against the current foe. The battle view and the quick battle stop there.
- `Game::story_battle_round(&mut self, round: u32) -> (Vec<Event>, bool)`: raises the moment; true when the battle was
  called off.
- A dialog key `scene = true`: its picture is shown big (U2). Needs `picture`.
- A map key `music = "music/<name>.ogg"` in `map.toml`: the track of that map (U2). The check: the file exists and is an
  Ogg file.

## U1. The battle view

The view asks `story_stop_round` and, at that round or at an earlier end, once no animation plays, raises the moment.
«Быстрый бой», the watched battle and the computer's side stop there too. Its dialogs open over the battle window; a battle
called off leaves for the map once they are read, with no result window.

## U2. The scene window and the music

- `scene = true`: a large window with the picture on top (up to 640x480 of the package's picture, scaled to fit the
  screen, its proportions kept), the text under it, and OK. Desktop, landscape and upright phones.
- The map's track plays in place of the map rotation and loops; volume and mute as usual.

## U3. Starting and loading a package

- The packages in the game's own packages folder are listed where the player picks a scenario; picking one goes through
  `App::start_package` with the hero choice the map offers. Desktop and phones.
- Loading a package's save opens its package from that folder or the saved path, checks the hash, and sets the package
  root, so pictures and music work after a load. A missing or changed package gives the existing message.

The Hub's own `kind = "package"` entry is a later step: how already released versions read an unknown kind must be
checked first.

## Approval

Every new window (U2, U3) needs the owner's yes on screenshots, desktop and phones, before `main`.
