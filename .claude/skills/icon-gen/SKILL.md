---
name: icon-gen
description: Use when Razdor needs a new small icon or sprite drawn in the original's look - "generate an icon", "make an image of X for the UI", "нарисуй иконку", "сделай значок", replacing a vector-drawn mark (circle, line) with a painted one. ALWAYS ask the owner before starting it (see the first section). Covers rendering candidates with the local Qwen-Image model in ComfyUI, the owner's pick, cutting the pick down to DT's resolution and palette, embedding it, and the screenshots for approval.
---

# Icons in the original's look

## Ask first (the owner's rule, 2026-12-01)

Never start this skill on your own. Before rendering anything, ask the owner (in the terminal,
or with stolik `reply` when they write from Telegram) in one short message: what icon, where it
goes, its size in px at 800x600, and that you'd render about 8 candidates. Start only after
their yes. That yes covers this icon only.

## 1. Candidates

- ComfyUI is the `comfyui.service` (global CLAUDE.md). Check it is up and the queue is empty:
  `systemctl --user is-active comfyui`, `curl -s localhost:8188/queue`.
- Use the small model, Qwen-Image 2.1 Turbo int8 (~7 GB, about 15 s an image):
  `python3 -I ~/Documents/projects/bannerwright/tools/art/gen_qwen21.py --model turbo
  --prompt "<prompt>" --out <dir> --prefix <name><n> --seed <s> --width 1024 --height 1024`.
  The big model (`gen_qwen.py`, qwen_image_2512 fp8) needs about 21 GB of RAM and earlyoom
  kills it whenever builds run (15 restarts, 2026-11-30); don't use it for icons.
  No LoRA is needed with the turbo model; `bwstyle-v1` and the Lightning LoRAs are for 2512 only.
- Prompt shape that worked: "a game inventory icon: <object, material, colours>, tilted
  diagonally, hand-painted fantasy RPG style, crisp dark outline, centred, on a plain flat pure
  black background, no text, no shadow". The black background is what step 3 cuts out.
- 2 prompts x 4 seeds = 8 images. Make a contact sheet (labels: number, prompt, seed) as a
  JPEG and send it; the owner picks one.
- Scratch goes under `/mnt/ai_models/razdor-scratch/<task>/`. Free the VRAM after:
  `curl -s -X POST localhost:8188/free -H 'Content-Type: application/json' -d '{"unload_models": true, "free_memory": true}'`.

## 2. Size

Find how big the game draws the spot: the `Rect` passed to the drawing function, in px at the
800x600 base (`k = 1`). The sprite is made at that size; the game scales it by `k` with
nearest filtering. Example: the save pin is 22 px (`src/ui/saves.rs`, `sign = 22.0 * k`).

## 3. DT look

`python3 -I tools/icon-gen/dtify.py <pick.png> <size> <out.png>`: crops the object off the black
background, scales it down, flattens it to 16 colours with no dithering, hard alpha, and a
1 px dark brown outline. A clean render becomes a small hand-painted sprite at the original's
resolution. For an off or disabled state, make a greyscale copy with the same alpha.
Check an 8x nearest zoom before going on; send it to the owner.

## 4. In the game

- Commit the PNGs under `data/ui/<name>-<size>.png` (Razdor's own generated art: allowed; never
  the original's sprites).
- Embed with `include_bytes!` and `Texture2D::from_file_with_format`, built once in a
  `thread_local!` `OnceCell`, `set_filter(FilterMode::Nearest)`, drawn with `draw_texture_ex`
  at the old rect (`dest_size`). The save pin in `src/ui/saves.rs` (`draw_pin`) is the example.
- This is a UI change: the `razdor-ui` rules apply. Work on a branch; nothing reaches `main`
  before the owner's yes on the screenshots.

## 5. Screenshots for approval

- Off-screen shots (`offscreen-snapshot` skill) of every screen that shows the icon, with the
  old and the new binary: 800x600, 1280x800, and a phone upright (1080x2400, `RAZDOR_DP=2.625`).
  A scene that needs data (saves, a pinned row) gets copies in a scratch `RAZDOR_SAVE_DIR`;
  never touch the owner's own saves.
- Send them small: old | new side by side as JPEG (quality ~75, about 200 KB; a phone shot
  scaled to ~1100 px high), plus a 4x nearest zoom crop of the icon (~30 KB). Show every state
  (on, off, hover).
- After the owner's yes: changelog line in `changelog/unreleased.md`, then the merge they ask for.
  A Discord post only when they ask for one.

## Cleanup

Remove the scratch build target, worktrees and local branches once pushed. Keep the candidate
renders until the owner says they can go.
