#!/usr/bin/env bash
# Ships the current checkout's API to the VPS. The owner runs it from the repo root, after the commit is
# pushed. It builds the image under the tag the VPS's quadlet already names (so the root-owned unit needs
# no edit), keeps the running image as a rollback copy, loads the new one, restarts razdor-api and checks
# the public health URL.
#
#   server/deploy/deploy-api.sh
#
# Env: RAZDOR_VPS (the ssh host of the deploy user razdor; default razdor-vps, an alias in ~/.ssh/config),
# RAZDOR_ROLLBACK_DIR (default /mnt/ai_models/razdor-scratch/api-rollback; the newest 3 copies are kept),
# CARGO_TARGET_DIR (default /mnt/ai_models/razdor-scratch/api-build/target).
# The remote steps use only the deploy user's sudo rules (sudoers-razdor), with -n so a missing rule fails.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"
VPS="${RAZDOR_VPS:-razdor-vps}"
ROLLBACK_DIR="${RAZDOR_ROLLBACK_DIR:-/mnt/ai_models/razdor-scratch/api-rollback}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/mnt/ai_models/razdor-scratch/api-build/target}"
UNIT=/etc/containers/systemd/razdor-api.container
HEALTH_URL="https://razdor.indicozy.dev/api/healthz"
ROLLBACK_TAR=""

step() { printf '\n== %s\n' "$*"; }
die() { printf 'deploy-api: %s\n' "$*" >&2; exit 1; }

cd "$REPO"

step "check the checkout: no uncommitted changes under server/ or crates/wire/"
if [ -n "$(git status --porcelain -- server crates/wire)" ]; then
  git status --short -- server crates/wire
  die "uncommitted changes under server/ or crates/wire/: commit them and push before deploying"
fi

step "check that HEAD is on its upstream (pushed)"
if ! git merge-base --is-ancestor HEAD "@{u}"; then
  die "HEAD is not on its upstream: push the commit first (or the branch has no upstream)"
fi
COMMIT="$(git rev-parse --short=12 HEAD)"
echo "deploying commit $COMMIT: $(git log -1 --format=%s HEAD)"

step "read the live image tag from $VPS ($UNIT)"
UNIT_TEXT="$(ssh "$VPS" cat "$UNIT")" || die "cannot read $UNIT on $VPS: nothing was changed"
TAG="$(printf '%s\n' "$UNIT_TEXT" | sed -n 's/^Image=//p' | tail -n 1)"
TAG="${TAG%$'\r'}"
[ -n "$TAG" ] || die "no Image= line in $UNIT on $VPS"
[[ "$TAG" =~ ^[A-Za-z0-9._/:-]+$ ]] || die "the Image= value is not a plain image tag: $TAG"
echo "live tag: $TAG"

step "rollback copy of the running image"
if podman image exists "$TAG"; then
  mkdir -p "$ROLLBACK_DIR"
  NAME="${TAG//:/-}"
  NAME="${NAME//\//_}"
  ROLLBACK_TAR="$ROLLBACK_DIR/$NAME-$(date -u +%Y%m%d-%H%M%S).tar"
  podman save "$TAG" -o "$ROLLBACK_TAR"
  echo "rollback copy: $ROLLBACK_TAR"
  find "$ROLLBACK_DIR" -maxdepth 1 -name '*.tar' -printf '%T@ %p\n' | sort -rn | tail -n +4 | cut -d' ' -f2- |
    while IFS= read -r old; do
      rm -f -- "$old"
      echo "removed old rollback copy: $old"
    done
else
  echo "warning: no local image $TAG: a rollback means rebuilding the previous commit with server/deploy/build.sh"
fi

step "build the image $TAG"
if command -v ai-resources >/dev/null 2>&1; then
  read -r -a PREFIX <<< "$(ai-resources prefix)"
else
  echo "ai-resources is not on PATH: building with nice -n 19"
  PREFIX=(nice -n 19)
fi
CARGO_BUILD_JOBS=12 "${PREFIX[@]}" "$HERE/build.sh" "$TAG"

step "ship the image to $VPS"
podman save "$TAG" | ssh "$VPS" sudo -n /usr/bin/podman load

step "restart razdor-api on $VPS"
ssh "$VPS" sudo -n /usr/bin/systemctl restart razdor-api

step "health check $HEALTH_URL (12 tries, 5 s apart)"
HEALTHY=0
for i in $(seq 1 12); do
  if curl -fsS "$HEALTH_URL" >/dev/null 2>&1; then
    HEALTHY=1
    break
  fi
  echo "  try $i: no answer yet"
  if [ "$i" -lt 12 ]; then sleep 5; fi
done

if [ "$HEALTHY" -ne 1 ]; then
  echo "FAILED: $HEALTH_URL did not answer after 12 tries" >&2
  if [ -n "$ROLLBACK_TAR" ]; then
    echo "rollback: cat \"$ROLLBACK_TAR\" | ssh \"$VPS\" sudo -n /usr/bin/podman load" >&2
    echo "          ssh \"$VPS\" sudo -n /usr/bin/systemctl restart razdor-api" >&2
  else
    echo "rollback: no rollback copy was made; rebuild the previous commit with server/deploy/build.sh" >&2
  fi
  exit 1
fi
echo "OK"

step "deployed"
echo "commit $COMMIT, image $TAG"
