#!/usr/bin/env bash
# Takes a small app from code through new versions that work and fail, with a real Docker, and checks after each
# failure that the version before runs again with its data.
#
#   scripts/demo-code.sh
#
# ORCARGO     the program to try; built from this repository when not set
# CARGO       the cargo to build it with, or a wrapper
#
# The apps stand in a data folder of their own, in a temporary folder of your home. At the end, also after a failure, their
# containers, volumes, networks and images are removed, and the builder when it was not there before.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
work=
step="getting ready"

say() {
  step=$*
  printf '\n==> %s\n' "$step"
}

fail() {
  printf '\ndemo: FAILED in "%s": %s\n' "$step" "$*" >&2
  exit 1
}

cleanup() {
  local status=$? folder project image images left
  trap - EXIT
  trap '' INT TERM HUP
  printf '\n==> removing what this run made\n'
  for folder in "$work"/data/orcargo-app-*; do
    [ -f "$folder/.env" ] || continue
    project=$(basename "$folder")
    (cd "$folder" && docker compose --profile backup down --volumes --remove-orphans --timeout 2) || status=1
    image=$(sed -n 's/^APP_IMAGE=//p' "$folder/.env")
    images=$(docker image ls "$image" --format '{{.Repository}}:{{.Tag}}') || status=1
    # shellcheck disable=SC2086 # one word for each image
    [ -z "$images" ] || docker image rm $images >/dev/null || status=1
    left=$(docker ps -aq --filter "label=com.docker.compose.project=$project" &&
      docker volume ls -q --filter "label=com.docker.compose.project=$project" &&
      docker image ls -q "$image") || status=1
    if [ -n "$left" ]; then
      printf 'demo: FAILED: not removed, of %s:\n%s\n' "$project" "$left" >&2
      status=1
    fi
  done
  [ "$had_builder" = yes ] || docker buildx rm orcargo-build >/dev/null 2>&1 || true
  rm -rf "$work"
  exit "$status"
}

# Runs orcargo, shows what it says, and requires this exit code. Nobody answers its questions.
orcargo() {
  local want=$1 got
  shift
  printf '$ orcargo %s\n' "$*"
  set +e
  "$program" "$@" </dev/null 2>&1 | tee "$work/output"
  got=${PIPESTATUS[0]}
  set -e
  [ "$got" = "$want" ] || fail "orcargo $* ended with exit code $got, not $want"
}

said() {
  grep -qF -- "$1" "$work/output" || fail "the output does not say: $1"
}

expect() {
  [ "$3" = "$2" ] || fail "$1: expected '$2', found '$3'"
  printf 'ok  %s: %s\n' "$1" "$2"
}

inside() {
  (cd "$app" && docker compose exec -T app sh -c "$1")
}

# The version that the app says it is, over its network.
page() {
  inside "wget -q -O - http://127.0.0.1:3000/version"
}

# Builds what stands in the folder of the code, and updates to it with this exit code.
update() {
  local want=$1 version
  shift
  orcargo 0 build "$name" "$work/code" "$@"
  version=$(sed -n 's/^Version \(.*\) is built\. .*/\1/p' "$work/output")
  [ -n "$version" ] || fail "the build named no version"
  orcargo "$want" update "$version" --yes --file "$app/orcargo.yaml"
}

# The code of a version: its name, what the command before a start does, and what the page for its health needs.
code() {
  printf '%s\n' "$1" >"$work/code/version"
  printf '%s\n' "$2" >"$work/code/prepare.sh"
  printf 'mkdir -p /data /tmp/www\ncp version /tmp/www/version\n%s\nexec httpd -f -p 3000 -h /tmp/www\n' "$3" >"$work/code/serve.sh"
  printf 'FROM busybox:1.37\nWORKDIR /app\nSTOPSIGNAL KILL\nCOPY . .\nCMD ["sh", "serve.sh"]\n' >"$work/code/Dockerfile"
}

# Waits less for a version that never becomes healthy: a change by hand, which goes away again with `patient`.
impatient() {
  cp "$app/orcargo.yaml" "$work/patient"
  if grep -q '^    health:$' "$app/orcargo.yaml"; then
    sed '/^    health:$/s/$/ # shorter/' "$work/patient" | awk '{ print } /# shorter$/ { print "      wait: 15s" }' >"$work/edited"
  else
    { cat "$work/patient" && printf '    health: { wait: 15s }\n'; } >"$work/edited"
  fi
  cat "$work/edited" >"$app/orcargo.yaml"
}

patient() {
  cat "$work/patient" >"$app/orcargo.yaml"
}

folder_of() {
  "$program" stacks --json | sed -n "s|.*\"folder\": *\"\([^\"]*\)\".*|\1|p" | tail -n 1
}

had_builder=no
docker buildx inspect orcargo-build >/dev/null 2>&1 && had_builder=yes
# Not in /tmp: Orcargo keeps no app in a folder that others can write in too.
work=$(mktemp -d "$HOME/.orcargo-demo-code.XXXXXX")
work=$(cd "$work" && pwd -P)
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM HUP

if [ -n "${ORCARGO:-}" ]; then
  program=$(command -v "$ORCARGO") || fail "ORCARGO=$ORCARGO is not a program"
  case $program in
    /*) ;;
    *) program=$PWD/$program ;;
  esac
else
  say "building orcargo"
  read -r -a cargo <<<"${CARGO:-cargo}"
  messages=$(cd "$root" && "${cargo[@]}" build --message-format=json-render-diagnostics) || fail "the build failed"
  program=$(printf '%s\n' "$messages" | sed -n 's/.*"executable":"\([^"]*\/orcargo\)".*/\1/p' | tail -n 1)
  [ -x "$program" ] || fail "cargo did not say where the program is"
fi

# Settings of the shell would win over those of the apps.
unset APP_VERSION APP_IMAGE COMPOSE_FILE COMPOSE_PROFILES COMPOSE_ENV_FILES COMPOSE_PROJECT_NAME
mkdir -m 700 "$work/data" "$work/code"
export ORCARGO_DATA=$work/data
healthy='echo ok >/tmp/www/health'

say "an app that says nothing about itself"
name=blog
code one 'true' 'true'
orcargo 0 create blog "$work/code"
app=$(folder_of)
[ -d "$app" ] || fail "the folder of the app is not known"
expect "version served" one "$(page)"
inside 'echo first >/data/notes; chown 1000:1000 /data/notes; chmod 600 /data/notes'

say "a version that ends at once, without a data folder"
code broken 'true' 'exit 1'
impatient
update 1
patient
said "It goes back by itself."
said "The data was not put back"
expect "version served" one "$(page)"
inside 'echo first >/data/notes; chown 1000:1000 /data/notes; chmod 600 /data/notes'

say "a data folder that the app does not have"
orcargo 2 build blog "$work/code" --data /nowhere
said "will be LOST"
said "/data/notes"
orcargo 2 build blog "$work/code" --data /nowhere --yes
said "has no folder /nowhere"
expect "version served" one "$(page)"
expect "the notes" first "$(inside 'cat /data/notes')"

say "files of the app outside the data folder"
inside 'mkdir -p /elsewhere && echo x >/elsewhere/file'
orcargo 2 build blog "$work/code" --data /data
said "/elsewhere/file"
expect "version served" one "$(page)"
inside 'rm -r /elsewhere'

say "the app says where its data is, how it prepares it, and which page is its health"
code two 'cp /data/notes /data/copied && echo prepared >>/data/notes' "$healthy"
update 0 --data /data --before 'sh ./prepare.sh' --health 3000/health
said "Verified that"
expect "version served" two "$(page)"
expect "the notes moved along" "first prepared" "$(inside 'tr "\n" " " </data/notes' | sed 's/ $//')"
expect "their owner and rights" "1000 600" "$(inside 'stat -c "%u %a" /data/notes')"
notes=$(inside 'cat /data/notes')
two=$(sed -n 's/^APP_VERSION=//p' "$app/.env")

# After a failure everything is as it was with version two.
as_before() {
  expect "version served" two "$(page)"
  expect "version in .env" "$two" "$(sed -n 's/^APP_VERSION=//p' "$app/.env")"
  expect "the notes" "$notes" "$(inside 'cat /data/notes')"
  expect "nothing else is there" "copied notes" "$(inside 'ls /data' | tr '\n' ' ' | sed 's/ $//')"
  orcargo 0 status --file "$app/orcargo.yaml"
}

say "a build that fails"
code three 'true' "$healthy"
printf 'RUN exit 3\n' >>"$work/code/Dockerfile"
orcargo 1 build blog "$work/code"
said "the build failed"
as_before

say "a command before the start that fails after it spoiled the data"
code three 'echo spoiled >/data/notes; touch /data/more /data/.hidden; echo "no such column" >&2; exit 1' "$healthy"
update 1
said "no such column"
said "The data is as it was at"
as_before
expect "no hidden file is left" "" "$(inside 'ls -A /data | grep hidden || true')"

say "a version that never becomes healthy and changed the data"
impatient
code four 'echo four >>/data/notes' 'rm -f /data/copied'
update 1
said "did not become healthy"
said "The data is as it was at"
as_before
orcargo 2 build blog "$work/code" --health 3000/other
said "changed by hand"
patient

say "orcargo is killed while the command before the start is at work"
code late 'echo spoiled >/data/notes; sleep 300; echo late >>/data/notes' "$healthy"
orcargo 0 build blog "$work/code"
late=$(sed -n 's/^Version \(.*\) is built\. .*/\1/p' "$work/output")
"$program" update "$late" --yes --file "$app/orcargo.yaml" </dev/null >"$work/killed" 2>&1 &
killed=$!
leftover() {
  docker ps -q --filter "label=com.docker.compose.project=$(basename "$app")" --filter label=com.docker.compose.oneoff=True --filter name=app-run
}
for _ in $(seq 60); do
  [ -z "$(leftover)" ] || break
  sleep 1
done
[ -n "$(leftover)" ] || fail "the command before the start did not begin"
sleep 1
kill -9 "$killed"
wait "$killed" || true
orcargo 0 rollback --database restore --yes --file "$app/orcargo.yaml"
expect "nothing writes into the data any more" "" "$(leftover)"
as_before

say "the next good version"
code five 'echo five >>/data/notes' "$healthy"
update 0
expect "version served" five "$(page)"
expect "the notes" "$notes five" "$(inside 'cat /data/notes' | tr '\n' ' ' | sed 's/ $//; s/first prepared/first\
prepared/')"
orcargo 0 history --file "$app/orcargo.yaml"
said "back from"

say "a backup by hand, and putting it back"
notes=$(inside 'cat /data/notes')
# Its name is random, and an earlier backup is of an update that was cut off, which may not go back.
touch "$work/earlier"
orcargo 0 backup --file "$app/orcargo.yaml"
inside 'echo later >>/data/notes'
backup=$(cd "$app/backups" && find . -name 'manual.*' -newer "$work/earlier")
orcargo 0 restore "${backup#./}" --yes --file "$app/orcargo.yaml"
expect "the notes" "$notes" "$(inside 'cat /data/notes')"

running() {
  sed -n 's/^APP_VERSION=//p' "$app/.env"
}

say "back to an earlier version on the data as it is now, without a build"
five=$(running)
orcargo 1 rollback --to "$two" --yes --file "$app/orcargo.yaml"
said "--database keep"
said "--database restore"
expect "version served" five "$(page)"
# The restore above made a backup with the note that it took away, and the newest one counts.
orcargo 0 backup --file "$app/orcargo.yaml"
began=$SECONDS
orcargo 0 rollback --to "$two" --database keep --yes --file "$app/orcargo.yaml"
printf 'it took %s seconds, with the ten that a version must stay good\n' "$((SECONDS - began))"
expect "version served" two "$(page)"
expect "the notes" "$notes" "$(inside 'cat /data/notes')"

say "and to another one with the data of its newest backup"
inside 'echo "of version two" >>/data/notes'
orcargo 0 rollback --to "$five" --database restore --yes --file "$app/orcargo.yaml"
expect "version served" five "$(page)"
expect "the notes" "$notes" "$(inside 'cat /data/notes')"
orcargo 0 rollback --to "$two" --database restore --yes --file "$app/orcargo.yaml"
expect "the notes that version two left" "of version two" "$(inside 'tail -n 1 /data/notes')"
orcargo 0 rollback --to "$five" --database restore --yes --file "$app/orcargo.yaml"
expect "the notes" "$notes" "$(inside 'cat /data/notes')"

say "an earlier version that does not work on the data of now makes room again"
code six 'true' 'test ! -e /data/newer || exit 1; echo ok >/tmp/www/health'
update 0
six=$(running)
code seven 'touch /data/newer' "$healthy"
update 0
seven=$(running)
impatient
orcargo 1 rollback --to "$six" --database keep --yes --file "$app/orcargo.yaml"
patient
said "Version $seven runs again."
expect "version served" seven "$(page)"

say "only the version in use and the five before it keep their images"
built() {
  docker image ls "$(sed -n 's/^APP_IMAGE=//p' "$app/.env")" --format '{{.Tag}}' | sort
}
for number in eight nine; do
  code "$number" 'true' "$healthy"
  update 0
done
said "older images of this app"
expect "the oldest image" "$two" "$(built | head -n 1)"
orcargo 0 versions --file "$app/orcargo.yaml"
expect "versions to go back to" 5 "$(grep -cE '^ +[0-9]{8}-[0-9]{6} +[0-9-]+ ' "$work/output")"

say "a new app that says it all at once and does not run as root"
code one 'id -u >/data/prepared' "$healthy"
printf 'RUN mkdir /data && chown 1000:1000 /data\nUSER 1000:1000\n' >>"$work/code/Dockerfile"
orcargo 0 create small "$work/code" --data /data --before 'sh ./prepare.sh' --health 3000/health
said "Verified that"
app=$(folder_of)
expect "the command ran before the first start, as the user of the image" 1000 "$(inside 'cat /data/prepared')"

say "a data folder that would hide the code"
code one 'true' "$healthy"
orcargo 1 create wrong "$work/code" --data /app
said "is where the code is"

printf '\ndemo: every step ended as expected, in %s seconds.\n' "$SECONDS"
