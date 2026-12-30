#!/bin/sh
# Lists the dumps that are there, one on each line: when it was made, and its name. The names hold the moment.
set -eu
cd "$(dirname "$0")"

for dump in backups/update-*.sql backups/manual-*.sql; do
  [ -s "$dump" ] || continue
  name=${dump#backups/}
  time=${name##*-}
  echo "${time%.sql} $name"
done
