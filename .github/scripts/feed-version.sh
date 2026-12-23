#!/usr/bin/env bash
# Prints the version on the `feed` branch, or nothing if there is no such branch.
# Any other answer is an error, so an outage is never read as "nothing released".
# It reads through git: the raw URL the app uses is cached for about 5 minutes.
set -euo pipefail
REMOTE="https://github.com/${GITHUB_REPOSITORY}.git"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
git init -q "$WORK"
STATUS=0
git -C "$WORK" ls-remote --exit-code "$REMOTE" refs/heads/feed >/dev/null || STATUS=$?
case "$STATUS" in
  0) ;;
  2) exit 0 ;;
  *) echo "Could not read the feed branch (git exited $STATUS)" >&2; exit 1 ;;
esac
git -C "$WORK" fetch -q --depth=1 "$REMOTE" refs/heads/feed
git -C "$WORK" show FETCH_HEAD:latest.json >"$WORK/latest.json"
jq -er .version "$WORK/latest.json"
