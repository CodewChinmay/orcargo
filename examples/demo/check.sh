#!/bin/sh
# Looks whether a restored database can be used: the notes and the list of migrations are there and can be read.
set -eu
cd "$(dirname "$0")"

ask() {
  docker compose exec -T db psql -U demo -d demo -v ON_ERROR_STOP=1 -qtAc "$1"
}
[ "$(ask 'SELECT count(*) FROM schema_migrations')" -gt 0 ] || { echo "no migration is written down" >&2; exit 1; }
echo "$(ask 'SELECT count(*) FROM notes') notes"
