#!/usr/bin/env bash
# Compose kit checks without touching real containers, volumes or host state.
# Usage: scripts/test-compose.sh ARCHIVE
set -euo pipefail
export LC_ALL=C
P2_NAME=test-compose
script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo=$(cd -- "$script_dir/.." && pwd)
# shellcheck source=test-home-common.sh
source "$script_dir/test-home-common.sh"

[[ $# -eq 1 ]] || { echo "usage: $0 ARCHIVE" >&2; exit 2; }
archive_arg=$1
[[ -f $archive_arg && ! -L $archive_arg ]] || p2_die "ARCHIVE not found"
archive_dir=$(cd -- "$(dirname -- "$archive_arg")" && pwd)
base=$(basename -- "$archive_arg")
[[ $base =~ ^(formalys-compose-[0-9]+\.[0-9]+\.[0-9]+-linux-x86_64(-test)?)\.tar\.gz$ ]] \
  || p2_die "ARCHIVE must be named formalys-compose-X.Y.Z-linux-x86_64[-test].tar.gz"
name=${BASH_REMATCH[1]}
[[ -f $archive_dir/$base.sha256 && ! -L $archive_dir/$base.sha256 ]] || p2_die "missing checksum"
(cd -- "$archive_dir" && sha256sum -c --quiet -- "$base.sha256") || p2_die "checksum mismatch"
p2_pass "archive checksum"

umask 077
work=$(mktemp -d /tmp/formalys-compose-test.XXXXXX)
chmod 700 "$work"
serve_pid=""
cleanup() {
  if [[ -n ${serve_pid:-} ]]; then
    kill -TERM "$serve_pid" >/dev/null 2>&1 || true
    wait "$serve_pid" >/dev/null 2>&1 || true
  fi
  if [[ -n ${pkg:-} && -x $pkg/formalys-home ]]; then
    (cd -- "$pkg" && ./formalys-home stop) >/dev/null 2>&1 || true
  fi
  rm -rf -- "$work"
}
trap cleanup EXIT

mkdir -- "$work/extract"
tar -xzf "$archive_dir/$base" -C "$work/extract"
pkg="$work/extract/$name"
for f in compose.yaml Dockerfile entrypoint.sh formalys-home formalys-web formalys-runner.py .env.example; do
  [[ -e $pkg/$f ]] || p2_die "kit missing $f"
done
grep -q 'FORMALYS_INSTANCE:?' "$pkg/compose.yaml" || p2_die "compose still has a default instance"
p2_require_real "$pkg/formalys-web"
p2_pass "static kit layout"

volume="$work/volume-test"
mkdir -p -- "$volume/home"
export HOME="$work/home-test"
mkdir -p -- "$HOME"
export FORMALYS_HOME="$volume/home"
export FORMALYS_VOLUME="$volume"
port=$(p2_free_port)
export FORMALYS_INSTANCE=test
export FORMALYS_ENV=PROD
export FORMALYS_ORIGIN="https://formalys.test:${port}"
export FORMALYS_LISTEN="127.0.0.1:${port}"
export FORMALYS_MODE=tls
export FORMALYS_OWNER_EMAIL=owner@example.test
password_file="$work/owner-password-test"
printf 'owner-password-test\n' >"$password_file"
chmod 600 "$password_file"
export FORMALYS_PASSWORD_FILE="$password_file"

printf 'legacy' >"$FORMALYS_HOME/formalys.db"
before=$(sha256sum "$FORMALYS_HOME/formalys.db")
if (cd -- "$pkg" && ./entrypoint.sh serve) >"$work/legacy.out" 2>"$work/legacy.err"; then
  p2_die "0.32 volume was accepted"
fi
grep -F -q "$volume" "$work/legacy.err" || p2_die "refusal did not name the volume"
[[ $(sha256sum "$FORMALYS_HOME/formalys.db") == "$before" ]] || p2_die "0.32 volume changed"
p2_pass "0.32 volume refused before write"
rm -f -- "$FORMALYS_HOME/formalys.db"

(cd -- "$pkg" && ./entrypoint.sh serve) >"$work/serve.out" 2>"$work/serve.err" &
serve_pid=$!
ready=0
for _ in $(seq 1 80); do
  if p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
    -o "$work/context.json" "$FORMALYS_ORIGIN/api/context" 2>/dev/null; then
    ready=1
    break
  fi
  sleep 0.25
done
[[ $ready == 1 ]] || p2_die "entrypoint serve did not become ready"
[[ -f $FORMALYS_HOME/instance.json && -f $FORMALYS_HOME/web.db ]] || p2_die "compose init did not publish ready state"
[[ ! -e $FORMALYS_HOME/alice-designer.key ]] || p2_die "compose issued an access key"
p2_no_demo "$FORMALYS_HOME/web.db" >/dev/null
p2_pass "compose-layout fresh init through the entrypoint"

code=$(p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
  -c "$work/cookies" -o "$work/login.json" -w '%{http_code}' \
  -H 'Content-Type: application/json' -H "Origin: $FORMALYS_ORIGIN" \
  --data '{"email":"owner@example.test","password":"owner-password-test"}' \
  "$FORMALYS_ORIGIN/api/login")
[[ $code == 200 ]] || p2_die "compose owner login failed ($code)"
p2_secret_scan "owner-password-test" "$work/serve.out" "$work/serve.err" "$FORMALYS_HOME/log/serve.log"

kill -TERM "$serve_pid" >/dev/null 2>&1 || true
wait "$serve_pid" >/dev/null 2>&1 || true
serve_pid=""
(cd -- "$pkg" && ./formalys-home stop) >/dev/null 2>&1 || true
(cd -- "$pkg" && ./entrypoint.sh backup) >/dev/null
p2_pass "compose-layout start, login, backup and stop"

if command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1; then
  echo "test-compose: ok"
else
  echo "test-compose: ok (Compose rows ran only against the entrypoint; no Docker engine)"
fi
