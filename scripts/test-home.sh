#!/usr/bin/env bash
# Fresh-install check of an extracted Home kit.
# Usage: scripts/test-home.sh ARCHIVE
# Uses temporary directories whose names contain "test". Does not touch real state.
set -euo pipefail
export LC_ALL=C
P2_NAME=test-home
script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo=$(cd -- "$script_dir/.." && pwd)
# shellcheck source=test-home-common.sh
source "$script_dir/test-home-common.sh"

[[ $# -eq 1 ]] || { echo "usage: $0 ARCHIVE" >&2; exit 2; }
archive_arg=$1
[[ -f $archive_arg ]] || p2_die "ARCHIVE not found"
archive_dir=$(cd -- "$(dirname -- "$archive_arg")" && pwd)
base=$(basename -- "$archive_arg")
[[ $base =~ ^(formalys-home-[0-9]+\.[0-9]+\.[0-9]+-linux-x86_64(-test)?)\.tar\.gz$ ]] \
  || p2_die "ARCHIVE must be named formalys-home-X.Y.Z-linux-x86_64[-test].tar.gz"
name=${BASH_REMATCH[1]}
[[ -f $archive_dir/$base.sha256 ]] || p2_die "missing adjacent $base.sha256"
(cd -- "$archive_dir" && sha256sum -c --quiet -- "$base.sha256") || p2_die "checksum mismatch"
p2_pass "archive checksum"

umask 077
work=$(mktemp -d /tmp/formalys-home-test.XXXXXX)
chmod 700 "$work"
started=0
pkg=""
cleanup() {
  local rc=$?
  if (( started )) && [[ -n $pkg ]]; then
    (cd -- "$pkg" && ./formalys-home stop) >/dev/null 2>&1 || true
  fi
  rm -rf -- "$work"
  exit "$rc"
}
trap cleanup EXIT

export HOME="$work/home-test"
mkdir -p -- "$HOME"
mkdir -- "$work/extract"
tar -xzf "$archive_dir/$base" -C "$work/extract"
pkg="$work/extract/$name"
[[ -x $pkg/formalys-home && -x $pkg/formalys-web && -f $pkg/formalys-runner.py ]] \
  || p2_die "extracted package is missing an expected file"
p2_require_real "$pkg/formalys-web"
p2_pass "extracted package layout"

port=$(p2_free_port)
export FORMALYS_HOME="$work/state-test"
export FORMALYS_ORIGIN="https://formalys.test:${port}"
export FORMALYS_LISTEN="127.0.0.1:${port}"
password_file="$work/owner-password-test"
printf 'owner-password-test\n' >"$password_file"
chmod 600 "$password_file"

legacy="$work/legacy-test"
mkdir -- "$legacy"
printf 'legacy-bytes' >"$legacy/formalys.db"
chmod 600 "$legacy/formalys.db"
before=$(sha256sum "$legacy/formalys.db")
if FORMALYS_HOME="$legacy" "$pkg/formalys-home" init --unattended \
  --instance test --env DEV --origin "$FORMALYS_ORIGIN" \
  --owner-email owner@example.test --password-file "$password_file" \
  >"$work/legacy.out" 2>"$work/legacy.err"; then
  p2_die "0.32 state was accepted"
fi
grep -F -q "$legacy" "$work/legacy.err" || p2_die "refusal did not name the folder"
[[ $(sha256sum "$legacy/formalys.db") == "$before" ]] || p2_die "0.32 state changed"
p2_pass "0.32 folder refused before write"

if "$pkg/formalys-home" init --unattended >"$work/nodefault.out" 2>"$work/nodefault.err"; then
  p2_die "init succeeded without identity settings"
fi
grep -Eiq 'missing setting' "$work/nodefault.err" || p2_die "missing setting was not named"
p2_pass "no default name, email or password"

"$pkg/formalys-home" init --unattended \
  --instance test --env DEV --origin "$FORMALYS_ORIGIN" \
  --owner-email owner@example.test --password-file "$password_file" \
  >"$work/init.out"
grep -q 'initialized' "$work/init.out" || p2_die "init did not report initialized"
[[ ! -e $FORMALYS_HOME/alice-designer.key ]] || p2_die "access key was issued"
p2_no_demo "$FORMALYS_HOME/web.db" >/dev/null
"$pkg/formalys-web" instance check --state-dir "$FORMALYS_HOME" >/dev/null
p2_pass "fresh local init"

started=1
"$pkg/formalys-home" start >/dev/null
"$pkg/formalys-home" status >/dev/null
p2_pass "start and status"

code=$(p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
  -o "$work/context.json" -w '%{http_code}' "$FORMALYS_ORIGIN/api/context")
[[ $code == 200 ]] || p2_die "context returned $code"
python3 - "$work/context.json" "$FORMALYS_ORIGIN" <<'PY'
import json,sys
d=json.load(open(sys.argv[1]))
assert d=={"instance":"test","env":"DEV","origin":sys.argv[2]}
PY
p2_pass "public context"

"$pkg/formalys-home" stop >/dev/null
started=0
"$pkg/formalys-home" backup >"$work/backup.out"
backup=$(awk '/^backup:/{print $2}' "$work/backup.out")
name=$(basename -- "$backup")
[[ -f $backup/manifest.json && -f $backup/web.db && -f $backup/config ]] || p2_die "backup set incomplete"
[[ ! -e $backup/encryption.key ]] || p2_die "backup contained the encryption key"
grep -q key_id "$backup/manifest.json" || p2_die "backup manifest has no key ID"
grep -q provider_secret_files "$backup/manifest.json" || p2_die "backup manifest does not state provider secret exclusion"
"$pkg/formalys-home" verify-backup "$name" >/dev/null
"$pkg/formalys-home" recover "$name" >/dev/null
p2_pass "backup set, verify and recover"

port2=$(p2_free_port)
export FORMALYS_HOME="$work/state-code-test"
export FORMALYS_ORIGIN="https://formalys.test:${port2}"
export FORMALYS_LISTEN="127.0.0.1:${port2}"
"$pkg/formalys-home" init --unattended \
  --instance testcode --env UAT --origin "$FORMALYS_ORIGIN" \
  --owner-email owner@example.test --setup-code \
  >"$work/code.out"
grep -q 'setup code:' "$work/code.out" || p2_die "setup code was not printed"
read -r owners pending <<<"$(p2_owner_state "$FORMALYS_HOME/web.db")"
[[ $owners == 0 && $pending == owner@example.test ]] || p2_die "setup-code claim is not pending"
p2_pass "local setup-code starts pending"

echo "test-home: ok"
