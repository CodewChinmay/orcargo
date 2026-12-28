#!/usr/bin/env bash
# Runs every check on this Mac and tells GitHub that the pushed commit passed. `main` asks for this status, because
# GitHub does not always have a macOS machine. It needs `gh` with the right to write. CARGO works as in `gate.sh`.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ $(uname) == Darwin ]] || { echo "this status is for macOS" >&2; exit 2; }

# Only what GitHub has may get the status, so nothing may differ from the commit, before or after the checks.
clean() { [[ -z $(git status --porcelain) ]]; }
clean || { echo "commit your changes first: the checks must see what was pushed" >&2; exit 2; }
commit=$(git rev-parse HEAD)
git fetch --quiet origin
[[ -n $(git branch --remotes --contains "$commit") ]] || { echo "push this commit first" >&2; exit 2; }

scripts/gate.sh
python3 scripts/try-upgrade.py
if [[ $(git rev-parse HEAD) != "$commit" ]] || ! clean; then
  echo "the files changed during the checks; nothing was sent" >&2
  exit 1
fi

gh api --silent --method POST "repos/{owner}/{repo}/statuses/$commit" \
  -f state=success -f context="gate (macos, local)" \
  -f description="scripts/gate.sh and scripts/try-upgrade.py passed on macOS"
echo "GitHub knows that ${commit:0:7} passed on macOS"
