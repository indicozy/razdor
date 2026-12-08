#!/usr/bin/env python3
"""Replays the pending battles with `razdor-verify` and posts the verdicts to the server.

The owner runs it nightly on the PC that holds the DT install (`RAZDOR_DT_DIR` in `.env`). It pages
through the battles with no verdict (`GET /v1/battles?pending=1&limit=1000`, then `&after=<next>` until
the server's `next` is null), downloads them in batches of up to 100 (`GET /v1/battles/{id}`, framed),
runs `razdor-verify` once per batch (one JSON line per file, matched back by file name) and posts each
verdict (`POST /v1/verdicts`). Only `ok` battles go into training data.

`--recheck-unverified` lists the battles already marked `unverified` (`GET /v1/battles?verdict=unverified`)
instead, and runs the same check on them: an `ok` is posted, a changed `unverified` reason is posted, and
an `unverified` whose reason (digits as #) matches the server row's is left alone.

The server's verdict kinds are `ok`, `suspicious` and `unverified`. A `suspicious` verdict from the verifier
is NOT posted unless `--post-suspicious` is given: by default the battle is printed (id and reason) and
stays pending, for the owner to look at. A battle the verifier cannot replay (`unverified`: a mod's battle,
«Максимум» on the enemy side) is posted as `unverified` with its reason, so it leaves the pending queue
and never reaches training data. A battle missing from the verifier's output counts as `failed`.

The server must be deployed with the `unverified` kind before this script runs: an older server refuses
it with 400 (it knows only `ok` and `suspicious`). The server's migration moves the older `suspicious`
rows whose reason starts with `unverified:` to the `unverified` kind.

Settings (environment): `RAZDOR_ADMIN_TOKEN` (the raw admin token, never in git), `RAZDOR_SERVER`
(default https://razdor.indicozy.dev/api), `RAZDOR_VERIFY` (the verifier binary, default
`razdor-verify` on PATH), `RAZDOR_VERIFY_INSTALLS` (optional: a folder of installs, passed as
`--installs`), `RAZDOR_VERIFY_SCRATCH` (where the fetched records go, default a temp folder that is
removed at the end).

Usage: python3 -I tools/stats/verify_battles.py [--dry-run] [--limit N] [--post-suspicious] [--recheck-unverified]
"""

import argparse
import collections
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unicodedata
import urllib.error
import urllib.parse
import urllib.request

DEFAULT_SERVER = "https://razdor.indicozy.dev/api"
ADMIN_HEADER = "x-razdor-admin"
SCHEMA = 1
PAGE_SIZE = 1000
BATCH_SIZE = 100
REASON_LEN = 80
MAX_REASON = 256  # the server's limit (crates/wire limits::MAX_TEXT)
NO_REASON = "no reason given"


def post_reason(reason):
    """A reason the server accepts: control characters become spaces, at most MAX_REASON characters."""
    clean = "".join(" " if unicodedata.category(c) == "Cc" else c for c in reason or "").strip()
    if not clean:
        return NO_REASON
    if len(clean) > MAX_REASON:
        clean = clean[: MAX_REASON - 1] + "…"
    return clean


def verdict_body(battle_id, verdict):
    """The POST body for the verifier's JSON line (`{"verdict", "reason"}`)."""
    kind = verdict.get("verdict")
    reason = verdict.get("reason") or ""
    if kind == "ok":
        return {"schema": SCHEMA, "battle_id": battle_id, "kind": "ok"}
    if kind == "suspicious":
        return {"schema": SCHEMA, "battle_id": battle_id, "kind": "suspicious", "reason": post_reason(reason)}
    if kind == "unverified":
        return {"schema": SCHEMA, "battle_id": battle_id, "kind": "unverified", "reason": post_reason(reason)}
    return None


def held_back(verdict, post_suspicious):
    """Whether the verifier's own `suspicious` verdict stays unposted. `unverified` is posted as before."""
    return verdict.get("verdict") == "suspicious" and not post_suspicious


def tally_key(reason):
    """A reason as the tally and the recheck compare it: digits as #, the first 80 characters."""
    return re.sub(r"\d", "#", reason or NO_REASON)[:REASON_LEN]


def parse_verdicts(stdout):
    """The verifier's JSON lines, as {file name: verdict dict}. Lines that are not verdicts are skipped."""
    out = {}
    for line in stdout.splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            value = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(value, dict) and "verdict" in value and "file" in value:
            out[os.path.basename(str(value["file"]))] = value
    return out


def run_batch(binary, paths, installs=None):
    """One `razdor-verify` process over several fetched battles.

    Returns (verdicts by file name, a note: the stderr tail, empty when there is none). Raises OSError
    when the verifier cannot start.
    """
    cmd = [binary]
    if installs:
        cmd += ["--installs", installs]
    cmd += list(paths)
    done = subprocess.run(cmd, capture_output=True, text=True, check=False)
    return parse_verdicts(done.stdout), done.stderr.strip()[-300:]


def request(server, token, method, path, body=None):
    """One call to the server. Returns the response bytes."""
    data = None
    headers = {ADMIN_HEADER: token}
    if body is not None:
        data = json.dumps(body).encode("utf-8")
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(server.rstrip("/") + path, data=data, method=method, headers=headers)
    with urllib.request.urlopen(req, timeout=60) as resp:
        return resp.read()


def list_rows(server, token, query, limit=None, call=None):
    """The rows of a battle listing (`query` is e.g. `pending=1` or `verdict=unverified`), at most `limit`.

    `call(server, token, method, path)` makes the request (`request` by default). The pages follow the
    server's `next` cursor until it is null.
    """
    if call is None:
        call = request
    rows = []
    after = None
    while limit is None or len(rows) < limit:
        path = f"/v1/battles?{query}&limit={PAGE_SIZE}"
        if after is not None:
            path += "&after=" + urllib.parse.quote(after, safe="")
        page = json.loads(call(server, token, "GET", path))
        for row in page.get("rows", []):
            rows.append(row)
            if limit is not None and len(rows) >= limit:
                break
        nxt = page.get("next")
        if not nxt or nxt == after:
            break
        after = nxt
    return rows if limit is None else rows[:limit]


def pending(server, token, limit=None, call=None):
    """The ids of the pending battles, at most `limit` (all of them when None)."""
    return [row["id"] for row in list_rows(server, token, "pending=1", limit, call)]


def verify_batch(binary, installs, scratch, server, token, batch):
    """Downloads one batch of battles, runs the verifier once over them and removes their files.

    Returns {battle id: (verdict dict or None, error text)}.
    """
    results = {}
    made = []
    found = {}
    try:
        for battle_id in batch:
            path = os.path.join(scratch, battle_id + ".bin")
            made.append(path)
            try:
                with open(path, "wb") as f:
                    f.write(request(server, token, "GET", "/v1/battles/" + battle_id))
            except (OSError, urllib.error.URLError) as e:
                results[battle_id] = (None, f"not downloaded: {e}")
                continue
            found[battle_id] = path
        if found:
            try:
                verdicts, note = run_batch(binary, list(found.values()), installs)
            except OSError as e:
                verdicts, note = {}, f"the verifier did not start: {e}"
            for battle_id in found:
                verdict = verdicts.get(battle_id + ".bin")
                if verdict is None:
                    results[battle_id] = (None, "no verdict" + (f" ({note})" if note else ""))
                else:
                    results[battle_id] = (verdict, "")
    finally:
        for path in made:
            if os.path.exists(path):
                os.remove(path)
    return results


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--dry-run", action="store_true", help="verify and print, post nothing")
    ap.add_argument("--limit", type=int, default=None, help="at most this many battles (default: all)")
    ap.add_argument("--post-suspicious", action="store_true", help="also post the verifier's suspicious verdicts")
    ap.add_argument(
        "--recheck-unverified",
        action="store_true",
        help="verify the battles already marked unverified instead of the pending ones",
    )
    args = ap.parse_args(argv)

    token = os.environ.get("RAZDOR_ADMIN_TOKEN", "")
    if not token:
        print("RAZDOR_ADMIN_TOKEN is not set", file=sys.stderr)
        return 2
    server = os.environ.get("RAZDOR_SERVER", DEFAULT_SERVER)
    binary = os.environ.get("RAZDOR_VERIFY", "razdor-verify")
    installs = os.environ.get("RAZDOR_VERIFY_INSTALLS") or None
    scratch = os.environ.get("RAZDOR_VERIFY_SCRATCH") or tempfile.mkdtemp(prefix="razdor-verify-")
    os.makedirs(scratch, exist_ok=True)
    recheck = args.recheck_unverified
    counts = {"ok": 0, "suspicious": 0, "unverified": 0, "held": 0, "failed": 0}
    if recheck:
        counts["unchanged"] = 0
    tally = collections.Counter()
    try:
        try:
            rows = list_rows(server, token, "verdict=unverified" if recheck else "pending=1", args.limit)
        except (urllib.error.URLError, ValueError) as e:
            print(f"the server did not list the battles: {e}", file=sys.stderr)
            return 1
        row_reason = {row["id"]: row.get("reason") for row in rows}
        ids = [row["id"] for row in rows]
        for start in range(0, len(ids), BATCH_SIZE):
            batch = ids[start:start + BATCH_SIZE]
            results = verify_batch(binary, installs, scratch, server, token, batch)
            for battle_id in batch:
                verdict, error = results[battle_id]
                if verdict is None:
                    counts["failed"] += 1
                    print(f"{battle_id}: not verified: {error}", file=sys.stderr)
                    continue
                kind = verdict.get("verdict", "failed")
                counts[kind] = counts.get(kind, 0) + 1
                reason = verdict.get("reason") or ""
                if kind == "unverified":
                    tally[tally_key(reason)] += 1
                if held_back(verdict, args.post_suspicious):
                    counts["held"] += 1
                    print(f"{battle_id}: suspicious, not posted (stays pending): {reason or NO_REASON}")
                    continue
                if recheck and kind == "unverified" and row_reason.get(battle_id) is not None:
                    if tally_key(row_reason[battle_id]) == tally_key(reason):
                        counts["unchanged"] += 1
                        continue
                body = verdict_body(battle_id, verdict)
                if body is None:
                    counts["failed"] += 1
                    continue
                if args.dry_run:
                    print(json.dumps(body, ensure_ascii=False))
                else:
                    request(server, token, "POST", "/v1/verdicts", body)
    finally:
        if not os.environ.get("RAZDOR_VERIFY_SCRATCH"):
            shutil.rmtree(scratch, ignore_errors=True)
    if tally:
        print("unverified reasons:")
        for reason, n in tally.most_common():
            print(f"  {n} {reason}")
    print("verdicts: " + ", ".join(f"{k} {v}" for k, v in counts.items()))
    return 0


if __name__ == "__main__":
    sys.exit(main())
