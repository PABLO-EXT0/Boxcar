#!/usr/bin/env bash
# Fails unless the commit being released is still the newest one on main.
set -euo pipefail

: "${GITHUB_REPOSITORY:?}" "${GITHUB_SHA:?}"
HEAD=$(gh api "repos/${GITHUB_REPOSITORY}/git/ref/heads/main" --jq .object.sha)
if [ "$HEAD" != "$GITHUB_SHA" ]; then
  echo "::error::main is at $HEAD, not at this run's $GITHUB_SHA. Start a new run."
  exit 1
fi
