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
status=0
"$pkg/formalys-web" init "$work/legacy-dispatch.db" test DEV https://formalys.test:8443 \
  >"$work/legacy-dispatch.out" 2>"$work/legacy-dispatch.err" || status=$?
[[ $status == 2 && ! -e $work/legacy-dispatch.db ]] || p2_die "release binary exposes legacy init"
p2_pass "release binary refuses legacy command dispatch"
p2_pass "extracted package layout"

port=$(p2_free_port)
export FORMALYS_HOME="$work/state-test"
export FORMALYS_ORIGIN="https://formalys.test:${port}"
export FORMALYS_LISTEN="127.0.0.1:${port}"
password_file="$work/owner-password-test"
printf 'owner-password-test\n' >"$password_file"
chmod 600 "$password_file"

chmod 644 "$password_file"
if FORMALYS_HOME="$work/insecure-password-state" "$pkg/formalys-home" init --unattended \
  --instance test --env DEV --origin "$FORMALYS_ORIGIN" \
  --owner-email owner@example.test --password-file "$password_file" \
  >"$work/insecure.out" 2>"$work/insecure.err"; then
  p2_die "world-readable password file was accepted"
fi
grep -q 'secret file must be private' "$work/insecure.err"
chmod 600 "$password_file"
p2_pass "password file permissions enforced"

# Review section 5: a symlinked or FIFO secret file is refused, and a FIFO does not hang.
ln -s -- "$password_file" "$work/password-link"
if FORMALYS_HOME="$work/symlink-password-state" "$pkg/formalys-home" init --unattended \
  --instance test --env DEV --origin "$FORMALYS_ORIGIN" \
  --owner-email owner@example.test --password-file "$work/password-link" \
  >"$work/symlink-password.out" 2>"$work/symlink-password.err"; then
  p2_die "symlinked password file was accepted"
fi
mkfifo "$work/password-fifo"
fifo_status=0
FORMALYS_HOME="$work/fifo-password-state" timeout 20 "$pkg/formalys-home" init --unattended \
  --instance test --env DEV --origin "$FORMALYS_ORIGIN" \
  --owner-email owner@example.test --password-file "$work/password-fifo" \
  >"$work/fifo-password.out" 2>"$work/fifo-password.err" || fifo_status=$?
[[ $fifo_status != 0 && $fifo_status != 124 ]] || p2_die "FIFO password file was accepted or hung"
# The web binary reads the password file itself. Call it directly, so a refusal
# by the launcher alone cannot pass this check.
rust_status=0
"$pkg/formalys-web" instance init --state-dir "$work/rust-symlink-state" --instance test --env DEV \
  --origin "$FORMALYS_ORIGIN" --owner-email owner@example.test --password-file "$work/password-link" \
  >/dev/null 2>"$work/rust-symlink.err" || rust_status=$?
[[ $rust_status != 0 ]] || p2_die "web binary read a symlinked password file"
rust_status=0
timeout 20 "$pkg/formalys-web" instance init --state-dir "$work/rust-fifo-state" --instance test --env DEV \
  --origin "$FORMALYS_ORIGIN" --owner-email owner@example.test --password-file "$work/password-fifo" \
  >/dev/null 2>"$work/rust-fifo.err" || rust_status=$?
[[ $rust_status != 0 && $rust_status != 124 ]] || p2_die "web binary read a FIFO password file or hung"
p2_pass "symlinked and FIFO password files refused"

# Review finding 5: a FORMALYS_HOME whose parent this user cannot write is refused by init.
if [[ $(id -u) == 0 ]]; then
  p2_pass "parent-writable check not exercised: root ignores directory permissions"
else
  mkdir -- "$work/ro-parent"
  chmod 500 "$work/ro-parent"
  if FORMALYS_HOME="$work/ro-parent/home" "$pkg/formalys-home" init --unattended \
    --instance test --env DEV --origin "$FORMALYS_ORIGIN" \
    --owner-email owner@example.test --password-file "$password_file" \
    >"$work/ro-parent.out" 2>"$work/ro-parent.err"; then
    p2_die "init ran with a parent directory it cannot write"
  fi
  chmod 700 "$work/ro-parent"
  grep -q 'must be writable by this user' "$work/ro-parent.err" || p2_die "init did not explain the unwritable parent"
  p2_pass "init refuses a parent directory this user cannot write"
fi

# Trusted-proxy flags are built only when the operator sets both settings. This
# checks the command the runner builds. The server that accepts the flags is on
# another branch, so no server is started here.
PYTHONDONTWRITEBYTECODE=1 python3 - "$pkg/formalys-runner.py" <<'PYPROXY' || p2_die "trusted-proxy command build is wrong"
import os, runpy, sys
from types import SimpleNamespace
runner = runpy.run_path(sys.argv[1])
st = SimpleNamespace(state="/s", listen="127.0.0.1:1", cert="/c", key="/k")
base = ["/bin/web", "instance", "serve", "--state-dir", "/s", "--listen", "127.0.0.1:1",
        "--tls-cert", "/c", "--tls-key", "/k"]

def build(ranges, header):
    for name, value in (("FORMALYS_TRUSTED_PROXY", ranges), ("FORMALYS_CLIENT_ADDRESS_HEADER", header)):
        if value is None:
            os.environ.pop(name, None)
        else:
            os.environ[name] = value
    try:
        return runner["serve_args"](st, "/bin/web"), None
    except runner["RunnerError"] as exc:
        return None, str(exc)

args, err = build(None, None)
assert err is None and args == base, args
args, err = build("127.0.0.1/32,10.0.0.0/8", "cf-connecting-ip")
assert err is None
assert args == base + ["--trusted-proxy", "127.0.0.1/32", "--trusted-proxy", "10.0.0.0/8",
                       "--client-address-header", "cf-connecting-ip"], args
args, err = build("::1/128", "x-forwarded-for")
assert err is None and args[-2:] == ["--client-address-header", "x-forwarded-for"], args
_, err = build("127.0.0.1/32", None)
assert err and "set together" in err, err
_, err = build(None, "cf-connecting-ip")
assert err and "set together" in err, err
_, err = build("127.0.0.1/32", "x-real-ip")
assert err and "cf-connecting-ip or x-forwarded-for" in err, err
_, err = build("127.0.0.1/8", "cf-connecting-ip")
assert err and "not an IP address or CIDR" in err, err
_, err = build("localhost", "cf-connecting-ip")
assert err and "not an IP address or CIDR" in err, err
print("ok")
PYPROXY
p2_pass "trusted-proxy flags are built only when both settings are set and valid"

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

# Emulate an interruption after the Rust installer wrote its state marker.
partial="$work/resumable-test"
mkdir -m 700 "$partial.installing"
printf 'formalys first install\n' >"$partial.installing/install"
"$pkg/formalys-web" instance init --state-dir "$partial.installing/state" \
  --instance test --env DEV --origin "$FORMALYS_ORIGIN" \
  --owner-email owner@example.test --password-file "$password_file"
[[ ! -e $partial/ready ]] || p2_die "interrupted install was published"
FORMALYS_HOME="$partial" "$pkg/formalys-home" init --unattended \
  --instance test --env DEV --origin "$FORMALYS_ORIGIN" \
  --owner-email owner@example.test --password-file "$password_file" >/dev/null
[[ -f $partial/ready && -f $partial/tls/server.key && -f $partial/encryption.key ]] \
  || p2_die "resumed install is incomplete"
p2_pass "interrupted first install resumes before publishing readiness"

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
python3 - "$FORMALYS_HOME" <<'PY'
import os,sys
root=sys.argv[1]
for dirpath, _, filenames in os.walk(root):
    for name in filenames:
        path=os.path.join(dirpath, name)
        if name in ("alice-designer.key",) or "inventory" in name.lower():
            raise SystemExit("fresh install contains %s" % path)
        if name.endswith((".db", ".json", ".log", "config")):
            data=open(path, "rb").read().lower()
            if b"inventory" in data or b"alice-designer" in data:
                raise SystemExit("fresh install file contains demo data: %s" % path)
PY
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

code=$(p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
  -c "$work/cookies" -o "$work/login.json" -w '%{http_code}' \
  -H 'Content-Type: application/json' -H "Origin: $FORMALYS_ORIGIN" \
  --data '{"email":"owner@example.test","password":"owner-password-test"}' \
  "$FORMALYS_ORIGIN/api/login")
[[ $code == 200 ]] || p2_die "owner login failed ($code)"
code=$(p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
  -b "$work/cookies" -o "$work/me.json" -w '%{http_code}' \
  "$FORMALYS_ORIGIN/api/me")
[[ $code == 200 ]] || p2_die "owner session failed ($code)"
python3 - "$work/me.json" <<'PY'
import json,sys
d=json.load(open(sys.argv[1]))
assert d.get("email")=="owner@example.test"
assert d.get("isMasterAdmin") is True
PY
p2_pass "owner password login"

# The runner starts the server from a sealed memfd. Script functions make the
# server start itself again, so publish one and run it on the real kit.
post() {
  local want=$1 path=$2 data=$3 code
  code=$(p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
    -b "$work/cookies" -o "$work/post.json" -w '%{http_code}' \
    -H 'Content-Type: application/json' -H "Origin: $FORMALYS_ORIGIN" \
    --data "$data" "$FORMALYS_ORIGIN$path")
  [[ $code == "$want" ]] || p2_die "$path returned $code: $(head -c 300 -- "$work/post.json")"
}
post 201 /api/designer/artifacts \
  '{"kind":"app","name":"probe","models":[{"name":"Base","layer":"DEV"}]}'
post 201 /api/designer/artifacts \
  '{"kind":"function","name":"PROBE_Sum","app":"probe","model":"Base","layer":"DEV","label":"Sum","executionMode":"transactional","code":"return { sum: args.a + args.b };"}'
post 200 /api/action/PROBE_Sum '{"a":2,"b":3}'
grep -q '"sum":5' "$work/post.json" || p2_die "script function returned a wrong result"
p2_pass "script function published and run"

pid=$("$pkg/formalys-home" status | awk '/^running pid /{print $3}')
if [[ -n $pid && -r /proc/$pid/cmdline ]]; then
  tr '\0' ' ' <"/proc/$pid/cmdline" >"$work/cmdline"
  p2_secret_scan "owner-password-test" "$work/cmdline" "$FORMALYS_HOME/log/serve.log" "$work/init.out"
fi
p2_pass "password absent from process arguments and logs"

"$pkg/formalys-home" stop >/dev/null
started=0
"$pkg/formalys-home" backup >"$work/backup.out"
backup=$(awk '/^backup:/{print $2}' "$work/backup.out")
name=$(basename -- "$backup")
[[ -f $backup/manifest.json && -f $backup/web.db && -f $backup/config ]] || p2_die "backup set incomplete"
[[ ! -e $backup/encryption.key ]] || p2_die "backup contained the encryption key"
[[ ! -e $backup/oidc-secret ]] || p2_die "backup contained a provider secret"
grep -q key_id "$backup/manifest.json" || p2_die "backup manifest has no key ID"
grep -q provider_secret_files "$backup/manifest.json" || p2_die "backup manifest does not state provider secret exclusion"
p2_secret_scan "owner-password-test" "$backup/manifest.json" "$backup/config" "$work/backup.out"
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
setup_code=$(awk '/setup code:/{print $3}' "$work/code.out")
started=1
"$pkg/formalys-home" start >/dev/null
code=$(p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
  -o "$work/setup-complete.json" -w '%{http_code}' \
  -H 'Content-Type: application/json' -H "Origin: $FORMALYS_ORIGIN" \
  --data "{\"code\":\"$setup_code\",\"email\":\"owner@example.test\",\"password\":\"owner-password-test\"}" \
  "$FORMALYS_ORIGIN/api/setup/complete")
[[ $code == 200 ]] || p2_die "setup complete failed ($code)"
p2_secret_scan "$setup_code" "$FORMALYS_HOME/log/serve.log"
"$pkg/formalys-home" stop >/dev/null
started=0
p2_pass "local setup-code starts pending and completes"

echo "test-home: ok"
