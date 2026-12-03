# Download statistics (private)

`downloads.py` reads the download counts of Razdor's releases and of the Hub's catalog
releases from GitHub, appends a snapshot to a CSV, and prints a short summary: the latest
finished release window, the current release so far, the catalog, and downloads per day over
the last releases.

## The premise

The in-game updater downloads release assets, so a release's download count is roughly the
number of players who updated to it. It is a trend, not a headcount: manual downloads count
too, a retried update can count twice, and players with updates off are missing.

## Bot floor and updater count

Every release also ships developer tools (`razdor-translate`, `razdor-translate-macos`,
`Razdor-translate.exe`) that players never download. Mirrors, scanners and crawlers fetch
every asset about once per release, so each release gets a floor of about 1 download per file.
Per release, `floor` is the smallest download count among its translate assets, and the
summary shows **after bots** = raw minus floor per player platform (never below 0), with the
raw number in parentheses. Assumptions: bots hit every file equally, once per release. The
releases with no translate assets (the early ones, 54 at the time of writing) have no measured floor: they use
an **assumed** floor of 1, the level seen on every release that has them. Their after-bots
numbers are therefore an estimate.

The in-game updater downloads `SHA256SUMS` to verify, manual downloads almost never do, so
**updater** = `SHA256SUMS` downloads minus the floor (never below 0). It is shown in the
window, current, weekly and daily sections. Assumption: manual downloaders skip the checksum
file, and bots fetch it as often as any other asset.

Both are stored in the CSV as the rows `translate` (the floor) and `sums` (the raw checksum
downloads) of each razdor release, one snapshot at a time.

## Weekly and daily views

Releases came up to ten a day at times, so a single release's count mostly shows how often
releases were cut, not how popular the game is. The summary therefore has two trend views:
"Downloads by week" (the downloads of the releases published in each ISO week, Monday start,
UTC, with the change of the last complete week against the one before; `--weeks N`, default 8)
and "Downloads by day" (the same for each UTC day of the last 14). Read these two; the per-release
chart is kept, but it is noisy while releases were more frequent than daily. The totals are
cumulative, so an older week has had longer to collect downloads than the current one.

## Run

```
python3 -I tools/stats/downloads.py                 # append a snapshot, print the summary
python3 -I tools/stats/downloads.py --no-save       # print only
python3 -I tools/stats/downloads.py --releases 20   # longer per-release chart
python3 -I tools/stats/downloads.py --weeks 12      # longer weekly view
```

The release skill runs it at every release and shows the summary to the owner.

Options: `--csv PATH` (default: `$RAZDOR_STATS_CSV`, else
`/mnt/ai_models/razdor-stats/downloads.csv`). A GitHub token in `$GH_TOKEN` is used when set,
else `gh auth token -u indicozy`, else the API is called unauthenticated (60 requests an hour).

## The CSV

Columns: `snapshot_utc,repo,tag,published_at,platform,downloads,approx`.

- One row per razdor release and platform, one row per catalog release (platform `all`), per run.
  Each razdor release also gets a `translate` row (its bot floor, see above) and a `sums` row
  (its raw SHA256SUMS downloads). Snapshots written before these rows existed lack them; the
  summary then uses the live values.
- `approx=0` for live snapshots.
- On the first run, when the CSV does not exist, a backfill is written first with `approx=1`:
  each release's total up to the next release's publication. The backfill overestimates old
  releases, because their counts include downloads that came long after their window closed.

The CSV holds the counts of the owner's players. It lives outside the repository and is never
committed.

## Analytics scripts

- `verify_battles.py`: pages through the pending battles (`GET /v1/battles?pending=1&limit=1000`, following
  `next` to the end), runs `razdor-verify` on them in batches of up to 100 per process and posts each
  verdict. `RAZDOR_VERIFY_INSTALLS` (optional) is the folder of per-game installs, passed as `--installs`
  (made by `razdor-verify-installs`). `--recheck-unverified` lists the battles already marked `unverified`
  instead and posts `ok` or a changed reason. The run prints an `unverified reasons:` tally (digits as #)
  before the final `verdicts:` line. `--limit N` caps how many are
  processed (default: all). The server takes `ok`, `suspicious` and `unverified`. A `suspicious` verdict from
  the verifier is printed (id and reason) and left pending unless `--post-suspicious` is given. An `unverified`
  battle (a mod's, or «Максимум» on the enemy side) is posted as `unverified` with its reason. The server
  must be deployed first: an older one refuses `unverified` with 400.
  Needs `RAZDOR_ADMIN_TOKEN`; `--dry-run` prints the verdicts and posts nothing.
- `battle_decisions.py`: compares the player's hand decisions in battles with the original AI and «Максимум»
  in the same positions (`razdor-decisions`). Three steps: `fetch --out DIR [--hard] [--limit N]` downloads
  the battles (admin token from `~/.config/razdor/admin-token`, GET only); `run --out DIR` writes
  `decisions.jsonl` (one row per decision); `summary --out DIR` writes `summary.md`. Analysis only; keep
  the output folder private (it holds battle ids).
- `digest.py`: reads `/admin/api/summary.json` and sends the weekly digest with `tg-notify --silent`
  (`--dry-run` prints it, `--file` reads a saved summary).

Their unit tests: `python3 -I -m unittest discover -s tools/stats -p 'test_*.py'`.
