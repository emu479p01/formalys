#!/usr/bin/env bash
# Synthetic end-to-end check of an extracted Home launcher package.
#
# Extracts ARCHIVE into a fresh temporary directory, uses an isolated HOME and
# FORMALYS_HOME inside it, and exercises the launcher: init, start, status, key,
# HTTPS API checks with the package's own CA, stop, backup, start, status,
# restart persistence checks and stop. The key is captured to a private file
# and never printed. Certificate verification is never disabled.
#
# Default checks use 127.0.0.1:18443. If that port is already occupied, the
# script refuses to run and does not touch the listener. After the default
# flow, the script covers stored config, origin mismatch, and, when the
# packaged binary supports them, proxy mode and move-origin.
#
# Usage: scripts/test-home.sh ARCHIVE
set -euo pipefail
export LC_ALL=C

usage() {
  echo "usage: $0 ARCHIVE" >&2
  exit 2
}

die() {
  echo "test-home: $*" >&2
  exit 1
}

pass() {
  echo "PASS $*"
}

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo=$(cd -- "$script_dir/.." && pwd)
repo_license="$repo/LICENSE"
[[ -f $repo_license ]] || die "missing repository LICENSE"

[[ $# -eq 1 ]] || usage
archive_arg=$1
[[ -f $archive_arg ]] || die "ARCHIVE not found"
archive_dir=$(cd -- "$(dirname -- "$archive_arg")" && pwd)
base=$(basename -- "$archive_arg")
[[ $base =~ ^(formalys-home-[0-9]+\.[0-9]+\.[0-9]+-linux-x86_64)\.tar\.gz$ ]] \
  || die "ARCHIVE must be named formalys-home-X.Y.Z-linux-x86_64.tar.gz"
name=${BASH_REMATCH[1]}
[[ -f "$archive_dir/$base.sha256" ]] || die "missing adjacent $base.sha256"
(cd -- "$archive_dir" && sha256sum -c --quiet -- "$base.sha256") \
  || die "checksum does not match the archive"
pass "archive checksum"

ORIGIN_HOST=formalys.test
PORT=18443
ORIGIN="https://${ORIGIN_HOST}:${PORT}"
RESOLVE="${ORIGIN_HOST}:${PORT}:127.0.0.1"

umask 077
work=$(mktemp -d)
[[ -n $work && -d $work ]] || die "could not create a temporary directory"
chmod 700 "$work"

started=0
proxy_started=0
pkg=""
cleanup() {
  local rc=$?
  if (( started )) && [[ -n $pkg ]]; then
    (cd -- "$pkg" && ./formalys-home stop) >/dev/null 2>&1 || true
  fi
  if (( proxy_started )) && [[ -n $pkg ]]; then
    (cd -- "$pkg" && FORMALYS_HOME="$work/formalys-home-proxy" ./formalys-home stop) >/dev/null 2>&1 || true
  fi
  if [[ -n ${work:-} && -d $work ]]; then
    rm -rf -- "$work"
  fi
  exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

export HOME="$work/home"
export FORMALYS_HOME="$work/formalys-home-data"
mkdir -p -- "$HOME"
: > "$work/cookies.txt"

port_busy() {
  (exec 3<>"/dev/tcp/127.0.0.1/$PORT") >/dev/null 2>&1
}

if port_busy; then
  die "127.0.0.1:$PORT is already in use; not touching it"
fi

mkdir -- "$work/extract"
tar -xzf "$archive_dir/$base" -C "$work/extract"
pkg="$work/extract/$name"
[[ -x $pkg/formalys-home && -x $pkg/formalys-web && -f $pkg/README.md && -f $pkg/LICENSE ]] \
  || die "extracted package is missing an expected file"
cmp --silent "$pkg/LICENSE" "$repo_license" \
  || die "package LICENSE does not match repository LICENSE"
pass "extracted package layout"

lr() {
  (cd -- "$pkg" && ./formalys-home "$@")
}

# api METHOD PATH OUTFILE [curl args...]  -> prints HTTP status code only.
# Uses the cookie jar, exact Origin on writes, and normal TLS verification.
api() {
  local method=$1 path=$2 out=$3
  shift 3
  curl --noproxy '*' --resolve "$RESOLVE" --cacert "$FORMALYS_HOME/tls/ca.crt" \
    --proto '=https' --tlsv1.2 --silent --show-error --max-time 15 \
    -b "$work/cookies.txt" -c "$work/cookies.txt" \
    -X "$method" -o "$out" -w '%{http_code}' \
    -H 'Accept: application/json' \
    "$@" "$ORIGIN$path"
}

# json_ok FILE PYTHON_EXPR -> exit 0 when the expression over d is true.
json_ok() {
  python3 -I -c 'import json, sys
d = json.load(open(sys.argv[1], encoding="utf-8"))
sys.exit(0 if eval(sys.argv[2]) else 1)' "$1" "$2" 2>/dev/null
}

# json_get FILE PYTHON_EXPR -> prints the value of expression over d.
json_get() {
  python3 -I -c 'import json, sys
d = json.load(open(sys.argv[1], encoding="utf-8"))
print(eval(sys.argv[2]))' "$1" "$2"
}

wait_ready() {
  local i code
  for ((i = 0; i < 60; i++)); do
    code=$(curl --noproxy '*' --resolve "$RESOLVE" --cacert "$FORMALYS_HOME/tls/ca.crt" \
      --silent --max-time 2 -o /dev/null -w '%{http_code}' "$ORIGIN/api/context" 2>/dev/null) || code=000
    [[ $code == 200 ]] && return 0
    sleep 0.5
  done
  return 1
}

stopped_ok() {
  local code
  code=$(curl --noproxy '*' --resolve "$RESOLVE" --cacert "$FORMALYS_HOME/tls/ca.crt" \
    --silent --max-time 2 -o /dev/null -w '%{http_code}' "$ORIGIN/api/context" 2>/dev/null) || code=000
  [[ $code != 200 ]]
}

start_server() {
  started=1
  lr start >/dev/null 2>&1 || die "start failed"
  wait_ready || die "server did not answer on $ORIGIN"
  started=1
}

stop_server() {
  lr stop >/dev/null 2>&1 || die "stop failed"
  started=0
  stopped_ok || die "server still answers after stop"
}

# ---- init and first start -------------------------------------------------

lr init >/dev/null 2>&1 || die "init failed"
pass "init"

start_server
pass "start"

lr status >/dev/null 2>&1 || die "status failed after start"
pass "status after start"

# Capture the key privately; never print it.
lr key > "$work/key.txt" 2>/dev/null || die "key command failed"
key=$(tr -d '\r\n' < "$work/key.txt")
rm -f -- "$work/key.txt"
[[ $key =~ ^[0-9a-f]{64}$ ]] || die "key command did not return a 64-character key"
pass "key captured"

# ---- public and login checks ----------------------------------------------

code=$(api GET /api/context "$work/resp.json") || die "GET /api/context request failed"
[[ $code == 200 ]] || die "GET /api/context returned $code"
json_ok "$work/resp.json" "d.get('origin') == '$ORIGIN' and d.get('env') == 'DEV'" \
  || die "context does not match origin or DEV"
pass "public context over trusted HTTPS"

code=$(curl --noproxy '*' --resolve "$RESOLVE" --cacert "$FORMALYS_HOME/tls/ca.crt" \
  --proto '=https' --tlsv1.2 --silent --max-time 15 -o "$work/resp.json" -w '%{http_code}' \
  "$ORIGIN/api/form") || die "unauthenticated request failed"
[[ $code == 401 ]] || die "GET /api/form without a session returned $code"
pass "unauthenticated form is rejected"

code=$(printf '%s' '{"key":"0000000000000000000000000000000000000000000000000000000000000000"}' \
  | api POST /api/login "$work/resp.json" -H 'Content-Type: application/json' \
      -H "Origin: $ORIGIN" --data-binary @-) || die "bad-key login request failed"
[[ $code == 401 ]] || die "wrong key was not rejected (status $code)"
pass "wrong key is rejected"

: > "$work/cookies.txt"
code=$(printf '%s' "{\"key\":\"$key\"}" \
  | api POST /api/login "$work/resp.json" -H 'Content-Type: application/json' \
      -H "Origin: $ORIGIN" --data-binary @-) || die "login request failed"
[[ $code == 200 ]] || die "login returned $code"
json_ok "$work/resp.json" "d.get('ok') is True" || die "login reply was not ok"
pass "login with stdin key"

# ---- inventory form -------------------------------------------------------

FORM_CHECK="d.get('app') == 'inventory' and d.get('title') == 'Inventory' and d.get('editable') is True and d.get('can_write') is True and [{key: value for key, value in field.items() if key != 'id'} for field in d.get('fields', [])] == [{'label': 'Item', 'kind': 'text', 'required': True}] and all('id' not in field or field['id'].startswith('isv.') for field in d['fields'])"

code=$(api GET /api/form "$work/form.json") || die "GET /api/form request failed"
[[ $code == 200 ]] || die "GET /api/form returned $code"
json_ok "$work/form.json" "$FORM_CHECK" || die "inventory form does not match the starter form"
rev=$(json_get "$work/form.json" "d['revision']")
pass "inventory form (revision $rev)"

# ---- record CRUD before restart --------------------------------------------

code=$(printf '%s' "{\"op\":\"create\",\"revision\":$rev,\"values\":[\"smoke-item-one\"]}" \
  | api POST /api/records "$work/resp.json" -H 'Content-Type: application/json' \
      -H "Origin: $ORIGIN" --data-binary @-) || die "create record request failed"
[[ $code == 200 ]] || die "create record returned $code"
json_ok "$work/resp.json" "d.get('ok') is True and d.get('version') == 1" || die "create record reply unexpected"
rec_id=$(json_get "$work/resp.json" "d['id']")
pass "record create"

code=$(api GET "/api/records?page=1&q=smoke-item" "$work/resp.json") || die "list records request failed"
[[ $code == 200 ]] || die "list records returned $code"
json_ok "$work/resp.json" "d.get('total') == 1 and d['records'][0]['id'] == $rec_id and d['records'][0]['values'] == ['smoke-item-one']" \
  || die "record list does not show the created record"
pass "record read"

code=$(printf '%s' "{\"op\":\"update\",\"id\":$rec_id,\"version\":1,\"revision\":$rev,\"values\":[\"smoke-item-two\"]}" \
  | api POST /api/records "$work/resp.json" -H 'Content-Type: application/json' \
      -H "Origin: $ORIGIN" --data-binary @-) || die "update record request failed"
[[ $code == 200 ]] || die "update record returned $code"
json_ok "$work/resp.json" "d.get('ok') is True and d.get('version') == 2" || die "update record reply unexpected"
pass "record update"

# ---- stop, backup, restart ------------------------------------------------

stop_server
pass "stop"

lr backup >/dev/null 2>&1 || die "backup failed"
pass "backup"

start_server
pass "start after backup"

lr status >/dev/null 2>&1 || die "status failed after restart"
pass "status after restart"

# ---- persistence across restart -------------------------------------------

: > "$work/cookies.txt"
code=$(printf '%s' "{\"key\":\"$key\"}" \
  | api POST /api/login "$work/resp.json" -H 'Content-Type: application/json' \
      -H "Origin: $ORIGIN" --data-binary @-) || die "re-login request failed"
[[ $code == 200 ]] || die "re-login returned $code"
pass "re-login after restart"

code=$(api GET /api/form "$work/form.json") || die "GET /api/form request failed after restart"
[[ $code == 200 ]] || die "GET /api/form returned $code after restart"
json_ok "$work/form.json" "$FORM_CHECK and d['revision'] == $rev" \
  || die "inventory form changed across restart"
pass "inventory form survives restart"

code=$(api GET "/api/records?page=1&q=smoke-item" "$work/resp.json") || die "list records request failed after restart"
[[ $code == 200 ]] || die "list records returned $code after restart"
json_ok "$work/resp.json" "d.get('total') == 1 and d['records'][0]['id'] == $rec_id and d['records'][0]['version'] == 2 and d['records'][0]['values'] == ['smoke-item-two']" \
  || die "updated record did not persist across restart"
pass "record persists across restart"

code=$(printf '%s' "{\"op\":\"delete\",\"id\":$rec_id,\"version\":2,\"revision\":$rev}" \
  | api POST /api/records "$work/resp.json" -H 'Content-Type: application/json' \
      -H "Origin: $ORIGIN" --data-binary @-) || die "delete record request failed"
[[ $code == 200 ]] || die "delete record returned $code"
pass "record delete"

code=$(api GET "/api/records?page=1&q=smoke-item" "$work/resp.json") || die "list records request failed after delete"
[[ $code == 200 ]] || die "list records returned $code after delete"
json_ok "$work/resp.json" "d.get('total') == 0" || die "record still listed after delete"
pass "record gone after delete"

# ---- final stop ------------------------------------------------------------

stop_server
pass "final stop"

# ---- stored config and default back-compat --------------------------------

[[ -f $FORMALYS_HOME/config ]] || die "init did not write state config"
mode=$(python3 -I -c 'import os,sys; print(oct(os.stat(sys.argv[1]).st_mode & 0o777)[2:])' "$FORMALYS_HOME/config")
[[ $mode == 600 ]] || die "state config permissions are not 0600"
grep -qx 'origin=https://formalys.test:18443' "$FORMALYS_HOME/config" \
  || die "state config origin is not the default"
grep -qx 'mode=tls' "$FORMALYS_HOME/config" || die "state config mode is not tls"
grep -qx 'listen=127.0.0.1:18443' "$FORMALYS_HOME/config" \
  || die "state config listen is not the default"
pass "init wrote private config"

if FORMALYS_ORIGIN="https://other.test:18443" lr status >/dev/null 2>"$work/mismatch.err"; then
  die "mismatching FORMALYS_ORIGIN was accepted"
fi
grep -q 'move-origin' "$work/mismatch.err" || die "origin mismatch error did not mention move-origin"
pass "mismatching env origin is refused"

for bad_origin in "https://forms.example.com:443" "https://forms.123"; do
  bad_home="$work/bad-origin-home"
  rm -rf "$bad_home"
  if FORMALYS_HOME="$bad_home" FORMALYS_ORIGIN="$bad_origin" FORMALYS_LISTEN=127.0.0.1:18999 \
      lr init >/dev/null 2>&1; then
    die "launcher accepted origin $bad_origin"
  fi
  [[ ! -e $bad_home/tls ]] || die "launcher created state for refused origin $bad_origin"
done
pass "launcher refuses origins the binary refuses, before creating state"

# Existing Home state without a config file keeps today's defaults.
compat_home="$work/formalys-home-compat"
cp -a -- "$FORMALYS_HOME" "$compat_home"
rm -f -- "$compat_home/config"
FORMALYS_HOME="$compat_home" lr start >/dev/null 2>&1 || die "start without config failed"
started=1
wait_ready || die "server without config did not answer on $ORIGIN"
FORMALYS_HOME="$compat_home" lr status >/dev/null 2>&1 || die "status without config failed"
FORMALYS_HOME="$compat_home" lr stop >/dev/null 2>&1 || die "stop without config failed"
started=0
stopped_ok || die "server without config still answers after stop"
pass "state without config keeps default origin"

# ---- proxy mode and move-origin -------------------------------------------

binary_usage=$("$pkg/formalys-web" 2>&1 || true)
if [[ $binary_usage != *serve-proxy* || $binary_usage != *origin-move* ]]; then
  echo "SKIP proxy mode and move-origin: formalys-web serve-proxy is unsupported"
  echo "PASS home package test: $name"
  exit 0
fi

PROXY_PORT=18444
PROXY_ORIGIN="https://home-proxy.test:${PROXY_PORT}"
PROXY_LISTEN="127.0.0.1:${PROXY_PORT}"
proxy_home="$work/formalys-home-proxy"

port_busy_proxy() {
  (exec 3<>"/dev/tcp/127.0.0.1/$PROXY_PORT") >/dev/null 2>&1
}

if port_busy_proxy; then
  die "127.0.0.1:$PROXY_PORT is already in use; not touching it"
fi

FORMALYS_HOME="$proxy_home" FORMALYS_ORIGIN="$PROXY_ORIGIN" FORMALYS_MODE=proxy \
  FORMALYS_LISTEN="$PROXY_LISTEN" lr init >/dev/null 2>&1 || die "proxy init failed"
grep -qx "origin=${PROXY_ORIGIN}" "$proxy_home/config" || die "proxy config origin mismatch"
grep -qx 'mode=proxy' "$proxy_home/config" || die "proxy config mode mismatch"
pass "proxy init"

proxy_started=1
FORMALYS_HOME="$proxy_home" lr start >/dev/null 2>&1 || die "proxy start failed"
code=$(curl --noproxy '*' --silent --max-time 5 -o "$work/resp.json" -w '%{http_code}' \
  -H "Host: home-proxy.test:${PROXY_PORT}" \
  "http://${PROXY_LISTEN}/api/context") || die "proxy context request failed"
[[ $code == 200 ]] || die "proxy GET /api/context returned $code"
json_ok "$work/resp.json" "d.get('origin') == '$PROXY_ORIGIN' and d.get('env') == 'DEV'" \
  || die "proxy context does not match origin or DEV"
pass "proxy health"

FORMALYS_HOME="$proxy_home" lr status >/dev/null 2>&1 || die "proxy status failed"
pass "proxy status"

if FORMALYS_HOME="$proxy_home" lr move-origin "https://moved-proxy.test:${PROXY_PORT}" \
    >/dev/null 2>"$work/move-running.err"; then
  die "move-origin succeeded while the server was running"
fi
pass "move-origin refused while running"

FORMALYS_HOME="$proxy_home" lr stop >/dev/null 2>&1 || die "proxy stop failed"
proxy_started=0
pass "proxy stop"

FORMALYS_HOME="$proxy_home" lr health >/dev/null 2>&1 && die "health passed with the server stopped"
pass "health fails when stopped"

FORMALYS_HOME="$proxy_home" lr backup >"$work/proxy-backup.out" 2>&1 || die "proxy backup failed"
proxy_backup=$(sed -n 's/^backup: .*\/\(formalys-[0-9TZ-]*\)$/\1/p' "$work/proxy-backup.out" | head -1)
[[ -n $proxy_backup ]] || proxy_backup=$(ls "$proxy_home/backups" | head -1)
[[ -n $proxy_backup ]] || die "proxy backup name not found"
pass "proxy backup before move-origin"

MOVED_ORIGIN="https://moved-proxy.test:${PROXY_PORT}"
# Compose users may already have the new origin in .env when they move.
FORMALYS_HOME="$proxy_home" FORMALYS_ORIGIN="$MOVED_ORIGIN" lr move-origin "$MOVED_ORIGIN" >/dev/null 2>&1 \
  || die "move-origin failed"
grep -qx "origin=${MOVED_ORIGIN}" "$proxy_home/config" || die "config origin was not updated"
[[ ! -e $proxy_home/config.new ]] || die "staged config was left behind"
pass "move-origin with the new origin already in the environment"

FORMALYS_HOME="$proxy_home" lr verify-backup "$proxy_backup" >/dev/null 2>"$work/verify-old.err" \
  || die "backup taken before move-origin no longer verifies"
grep -q 'differs from the current origin' "$work/verify-old.err" \
  || die "verify-backup did not note the old backup origin"
pass "backup taken before move-origin still verifies"

if FORMALYS_HOME="$proxy_home" FORMALYS_ORIGIN="$PROXY_ORIGIN" lr status \
    >/dev/null 2>"$work/mismatch-proxy.err"; then
  die "old FORMALYS_ORIGIN was accepted after move-origin"
fi
grep -q 'move-origin' "$work/mismatch-proxy.err" \
  || die "post-move origin mismatch error did not mention move-origin"
pass "old env origin refused after move-origin"

proxy_started=1
FORMALYS_HOME="$proxy_home" lr start >/dev/null 2>&1 || die "proxy start after move-origin failed"
code=$(curl --noproxy '*' --silent --max-time 5 -o "$work/resp.json" -w '%{http_code}' \
  -H "Host: moved-proxy.test:${PROXY_PORT}" \
  "http://${PROXY_LISTEN}/api/context") || die "moved proxy context request failed"
[[ $code == 200 ]] || die "moved proxy GET /api/context returned $code"
json_ok "$work/resp.json" "d.get('origin') == '$MOVED_ORIGIN'" \
  || die "moved proxy context does not match the new origin"
pass "proxy health after move-origin"

FORMALYS_HOME="$proxy_home" lr stop >/dev/null 2>&1 || die "final proxy stop failed"
proxy_started=0
pass "final proxy stop"

echo "PASS home package test: $name"
