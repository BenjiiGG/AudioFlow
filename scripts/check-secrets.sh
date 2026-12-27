#!/usr/bin/env bash
# Looks for keys and personal paths in every version of every file. It never prints
# what it finds, only where: the output of the checks is public.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

patterns=(
  'gh[pousr]_[A-Za-z0-9]{36}'
  'github_pat_[A-Za-z0-9_]{60,}'
  'AKIA[0-9A-Z]{16}'
  'AIza[0-9A-Za-z_-]{35}'
  'xox[abprs]-[A-Za-z0-9-]{10,}'
  '\bsk-[A-Za-z0-9_-]{32,}'
  '-----BEGIN [A-Z ]*PRIVATE KEY-----'
  '[A-Za-z]:\\Users\\[A-Za-z0-9._-]+\\(AppData|Desktop|Documents|\.cargo)'
  '/(home|Users)/[a-z0-9._-]+/\.(cargo|ssh)'
)
expression=$(IFS='|'; echo "${patterns[*]}")

found=0
while read -r commit; do
  # This file has the patterns themselves.
  if hits=$(git grep -IlE -e "$expression" "$commit" -- . ':!scripts/check-secrets.sh'); then
    echo "$hits" | sed 's/^/possible secret or personal path: /'
    found=1
  fi
done < <(git rev-list --all)

if [ "$found" -ne 0 ]; then
  echo "Review those files. A key that was ever public must be revoked, not only removed."
  exit 1
fi
echo "Nothing found."
