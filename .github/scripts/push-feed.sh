#!/usr/bin/env bash
# Commits latest.json to the `feed` branch and pushes it with the deploy key,
# the only thing the branch ruleset lets through. Run only by the approved
# release job. See docs/RELEASE.md.
# Usage: FEED_DEPLOY_KEY=... GITHUB_REPOSITORY=owner/repo RELEASE_VERSION=1.2.3 \
#          .github/scripts/push-feed.sh <latest.json>
# With --check in place of the file, only tries a dry-run push, which fails if
# the key cannot log in or may not write, and changes nothing.
set -euo pipefail

FEED=$1
NEEDED=(FEED_DEPLOY_KEY GITHUB_REPOSITORY)
test "$FEED" = --check || NEEDED+=(RELEASE_VERSION)
for name in "${NEEDED[@]}"; do
  test -n "${!name:-}" || { echo "Missing $name" >&2; exit 1; }
done
test "$FEED" = --check || test "$(jq -er .version "$FEED")" = "$RELEASE_VERSION" || {
  echo "$FEED is not version $RELEASE_VERSION" >&2
  exit 1
}

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
# ssh wants a final newline and no carriage returns.
(umask 077 && printf '%s\n' "$FEED_DEPLOY_KEY" | tr -d '\r' >"$WORK/key")
unset FEED_DEPLOY_KEY
# GitHub's published host key:
# https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/githubs-ssh-key-fingerprints
echo 'github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl' \
  >"$WORK/known_hosts"
export GIT_SSH_COMMAND="ssh -F /dev/null -i $WORK/key -o IdentitiesOnly=yes -o IdentityAgent=none \
-o BatchMode=yes -o StrictHostKeyChecking=yes -o HostKeyAlgorithms=ssh-ed25519 \
-o UserKnownHostsFile=$WORK/known_hosts -o GlobalKnownHostsFile=/dev/null"
REMOTE="git@github.com:${GITHUB_REPOSITORY}.git"

git init -q "$WORK/repo"
repo() {
  git -C "$WORK/repo" -c core.hooksPath=/dev/null -c core.autocrlf=false -c commit.gpgsign=false \
    -c user.name='github-actions[bot]' \
    -c user.email='41898282+github-actions[bot]@users.noreply.github.com' "$@"
}
if [ "$FEED" = --check ]; then
  # An empty commit to a branch that does not exist; --dry-run sends nothing.
  repo commit -q --allow-empty -m "key check"
  repo push -q --dry-run "$REMOTE" HEAD:refs/heads/feed-key-check || {
    echo "::error::FEED_DEPLOY_KEY cannot push to this repository (docs/RELEASE.md)." >&2
    exit 1
  }
  echo "The deploy key can push"
  exit 0
fi
STATUS=0
repo ls-remote --exit-code "$REMOTE" refs/heads/feed >/dev/null || STATUS=$?
case "$STATUS" in
  0)
    repo fetch -q --depth=1 "$REMOTE" refs/heads/feed
    repo checkout -q -B feed FETCH_HEAD
    ;;
  2) repo symbolic-ref HEAD refs/heads/feed ;; # first release
  *) echo "Could not read the feed branch (git exited $STATUS)" >&2; exit 1 ;;
esac
cp "$FEED" "$WORK/repo/latest.json"
repo add latest.json
repo commit -q -m "feed: Boxcar $RELEASE_VERSION"
# Never forced: if the branch moved in the meantime, this fails.
repo push -q "$REMOTE" HEAD:refs/heads/feed
echo "Pushed $RELEASE_VERSION to the feed branch"
