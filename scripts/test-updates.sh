#!/usr/bin/env bash
# Signed update, rollback and schema-range checks for Home and a Compose-layout volume.
# Usage:
#   scripts/test-updates.sh
#   scripts/test-updates.sh KIT_A.tar.gz BUNDLE_B.tar.gz BUNDLE_BAD.tar.gz TEST_PRIVKEY.pem
set -euo pipefail
export LC_ALL=C
P2_NAME=test-updates
script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo=$(cd -- "$script_dir/.." && pwd)
# shellcheck source=test-home-common.sh
source "$script_dir/test-home-common.sh"

umask 077
work=$(mktemp -d /tmp/formalys-updates-test.XXXXXX)
chmod 700 "$work"
pkg=""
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

python3 -B "$repo/tests/upgrade/runner_downloads.py" || p2_die "the updater does not name why a download failed"
p2_pass "each download failure has its own reason"
python3 -B "$repo/tests/upgrade/runner_restore.py" || p2_die "a restore does not survive every failure"
p2_pass "a restore ends with the old or the restored database after every failure"
python3 -B "$repo/tests/upgrade/runner_delete.py" || p2_die "a staged release is not deleted safely"
p2_pass "a staged release is deleted only when nothing needs it"

# current.json must name VERSION with no transaction left pending.
assert_current() {
  python3 - "$FORMALYS_HOME/releases/current.json" "$1" <<'PY' || p2_die "current version is not $1"
import json,sys
p=json.load(open(sys.argv[1]))
sys.exit(0 if p['current']==sys.argv[2] and p['pending'] is None else 1)
PY
}

new_update_id() {
  python3 -c 'import time,secrets; print("%d-%s"%(int(time.time()), secrets.token_hex(16)))'
}

browser_login() {
  p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
    -c "$work/cookies" -o /dev/null -w '%{http_code}' \
    -H 'Content-Type: application/json' -H "Origin: $FORMALYS_ORIGIN" \
    --data '{"email":"owner@example.test","password":"owner-password-test"}' \
    "$FORMALYS_ORIGIN/api/login"
}

# Wait for one browser job. Apply and rollback restart the server, so a refused
# or unauthenticated poll signs in again and retries.
wait_job() {
  local id=$1 code
  for _ in $(seq 1 120); do
    code=$(p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
      -b "$work/cookies" -o "$work/job.json" -w '%{http_code}' \
      "$FORMALYS_ORIGIN/api/updates?id=$id" 2>/dev/null) || code=000
    if [[ $code == 200 ]]; then
      case $(python3 -c 'import json,sys; print((json.load(open(sys.argv[1])).get("job") or {}).get("state"))' "$work/job.json") in
        succeeded) return 0 ;;
        failed|restored) cat "$work/job.json" >&2; return 1 ;;
      esac
    else
      browser_login >/dev/null 2>&1 || true
    fi
    sleep 0.25
  done
  echo "job $id still open, last answer $code:" >&2
  cat "$work/job.json" >&2 || true
  return 1
}

browser_post() {
  local action=$1 id=$2 code
  shift 2
  code=$(p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
    -b "$work/cookies" -o "$work/$action.json" -w '%{http_code}' \
    -H "Origin: $FORMALYS_ORIGIN" -H "X-Formalys-Update-Id: $id" \
    "$@" "$FORMALYS_ORIGIN/api/updates/$action")
  [[ $code == 202 ]] || { cat "$work/$action.json" >&2; p2_die "browser $action failed ($code)"; }
}

# Browser-initiated update and rollback (T18), starting and ending on version $a.
browser_cycle() {
  local label=$1 archive=$2 target=$3 id
  [[ $(browser_login) == 200 ]] || p2_die "$label browser sign-in failed"
  id=$(new_update_id)
  browser_post upload "$id" -H 'Content-Type: application/octet-stream' --data-binary @"$archive"
  wait_job "$id" || p2_die "$label browser upload did not finish"
  browser_post upload "$id" -H 'Content-Type: application/octet-stream' --data-binary @"$archive"
  local conflict
  conflict=$(p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
    -b "$work/cookies" -o "$work/conflict.json" -w '%{http_code}' \
    -H "Origin: $FORMALYS_ORIGIN" -H "X-Formalys-Update-Id: $id" \
    -H 'Content-Type: application/octet-stream' --data-binary @"$bad" \
    "$FORMALYS_ORIGIN/api/updates/upload")
  [[ $conflict == 409 ]] || p2_die "$label allowed a reused id with a different bundle"
  p2_pass "$label browser upload and idempotency"
  id=$(new_update_id)
  browser_post apply "$id" -H 'Content-Type: application/json' \
    --data "{\"version\":\"$target\",\"if_current\":\"$a\",\"confirm\":true}"
  wait_job "$id" || p2_die "$label browser apply did not finish"
  assert_current "$target"
  p2_pass "$label browser apply to $target"
  id=$(new_update_id)
  browser_post rollback "$id" -H 'Content-Type: application/json' \
    --data "{\"version\":\"$a\",\"if_current\":\"$target\",\"confirm\":true}"
  wait_job "$id" || p2_die "$label browser rollback did not finish"
  assert_current "$a"
  p2_pass "$label browser rollback"
}

compose_start() {
  (cd -- "$compose_pkg" && exec ./entrypoint.sh serve) >>"$work/compose-serve.log" 2>&1 &
  serve_pid=$!
  for _ in $(seq 1 80); do
    if p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" --fail -o /dev/null "$FORMALYS_ORIGIN/api/setup/status" 2>/dev/null; then
      return 0
    fi
    sleep 0.25
  done
  p2_die "Compose entrypoint did not become ready"
}

compose_stop() {
  kill -TERM "$serve_pid" >/dev/null 2>&1 || true
  wait "$serve_pid" >/dev/null 2>&1 || true
  serve_pid=""
}

p2_refuse_build_override "$repo/scripts/package-home.sh"
p2_refuse_build_override "$repo/scripts/package-compose.sh"
p2_refuse_build_override "$repo/scripts/release-sign.sh"
p2_pass "packaging and signing refuse a build-time override"

if [[ $# -eq 0 ]]; then
  openssl genpkey -algorithm ED25519 -out "$work/private.pem"
  chmod 600 "$work/private.pem"
  openssl pkey -in "$work/private.pem" -pubout -out "$work/public.pem"
  p2_build_web "$work/formalys-web" "1.0.0" "$repo"
  "$repo/scripts/package-home.sh" "$work/formalys-web" "1.0.0" "$work/kits" --test-key "$work/public.pem"
  "$repo/scripts/package-compose.sh" "$work/formalys-web" "1.0.0" "$work/kits" --test-key "$work/public.pem"
  kit="$work/kits/formalys-home-1.0.0-linux-x86_64-test.tar.gz"
  mkdir -p "$work/healthy" "$work/failing"
  p2_build_web "$work/healthy/formalys-web-1.0.1-linux-x86_64" "1.0.1" "$repo"
  "$repo/scripts/package-home.sh" "$work/healthy/formalys-web-1.0.1-linux-x86_64" "1.0.1" "$work/healthy" --test-key "$work/public.pem"
  "$repo/scripts/package-compose.sh" "$work/healthy/formalys-web-1.0.1-linux-x86_64" "1.0.1" "$work/healthy" --test-key "$work/public.pem"
  commit=$(git -C "$repo" rev-parse HEAD)
  "$repo/scripts/release-sign.sh" "1.0.1" "$work/healthy" "$commit" "$work/private.pem" --test-key "$work/public.pem"
  bundle="$work/healthy/formalys-update-1.0.1-linux-x86_64.tar.gz"
  cat >"$work/fail.c" <<'EOF'
#include <stdio.h>
#include <string.h>
int main(int argc, char **argv) {
    if (argc == 2 && strcmp(argv[1], "--about") == 0) {
        puts("{\"version\":\"1.0.2\",\"schema\":11,\"gate\":1}");
        return 0;
    }
    if (argc == 2 && strcmp(argv[1], "--update-protocol") == 0) {
        puts("{\"v\":1}");
        return 0;
    }
    return 1;
}
EOF
  zig=$(python3 -c 'import os,pwd; print(os.path.join(pwd.getpwuid(os.getuid()).pw_dir, ".local/share/formalys-build/ziglang/zig"))')
  if [[ -x $zig ]]; then
    "$zig" cc -target x86_64-linux-musl -static -o "$work/failing/formalys-web-1.0.2-linux-x86_64" "$work/fail.c"
  else
    cc -static -o "$work/failing/formalys-web-1.0.2-linux-x86_64" "$work/fail.c"
  fi
  chmod 0755 "$work/failing/formalys-web-1.0.2-linux-x86_64"
  "$repo/scripts/package-home.sh" "$work/failing/formalys-web-1.0.2-linux-x86_64" "1.0.2" "$work/failing" --test-key "$work/public.pem"
  "$repo/scripts/package-compose.sh" "$work/failing/formalys-web-1.0.2-linux-x86_64" "1.0.2" "$work/failing" --test-key "$work/public.pem"
  "$repo/scripts/release-sign.sh" "1.0.2" "$work/failing" "$commit" "$work/private.pem" --test-key "$work/public.pem"
  bad="$work/failing/formalys-update-1.0.2-linux-x86_64.tar.gz"
  keyfile="$work/private.pem"
elif [[ $# -eq 4 ]]; then
  kit=$(realpath "$1"); bundle=$(realpath "$2"); bad=$(realpath "$3"); keyfile=$(realpath "$4")
else
  echo "usage: $0 [KIT_A.tar.gz BUNDLE_B.tar.gz BUNDLE_BAD.tar.gz TEST_PRIVKEY.pem]" >&2
  exit 2
fi

export HOME="$work/home-test"
mkdir -p -- "$HOME" "$work/extract"
port=$(p2_free_port)
export FORMALYS_HOME="$work/state-test"
export FORMALYS_ORIGIN="https://formalys.test:$port"
export FORMALYS_LISTEN="127.0.0.1:$port"
tar -xzf "$kit" -C "$work/extract"
mapfile -t launchers < <(find "$work/extract" -name formalys-home -type f)
[[ ${#launchers[@]} == 1 ]] || p2_die 'kit must contain one launcher'
pkg=$(dirname "${launchers[0]}")
p2_require_real "$pkg/formalys-web"
# The version under test is the kit's own, so CI can pass any release version.
a=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$pkg/build-info.json")

baseline="$work/baseline"
mkdir -p "$baseline"
openssl pkey -in "$keyfile" -pubout -out "$baseline/public.pem"
baseline_binary="$baseline/formalys-web-$a-linux-x86_64"
install -m 0755 "$pkg/formalys-web" "$baseline_binary"
for kit_kind in home compose; do
  "$repo/scripts/package-$kit_kind.sh" "$baseline_binary" "$a" "$baseline" --test-key "$baseline/public.pem"
done
"$repo/scripts/release-sign.sh" "$a" "$baseline" "$(git -C "$repo" rev-parse HEAD)" "$keyfile" --test-key "$baseline/public.pem"
baseline_bundle="$baseline/formalys-update-$a-linux-x86_64.tar.gz"

password_file="$work/owner-password-test"
printf 'owner-password-test\n' >"$password_file"
chmod 600 "$password_file"
"$pkg/formalys-home" init --unattended \
  --instance test --env DEV --origin "$FORMALYS_ORIGIN" \
  --owner-email owner@example.test --password-file "$password_file" >/dev/null
python3 - "$pkg/formalys-web" <<'PYGATE'
import json, os, subprocess, sys, time
from urllib.parse import urlsplit

home, origin, listen = (os.environ[key] for key in
                        ("FORMALYS_HOME", "FORMALYS_ORIGIN", "FORMALYS_LISTEN"))
host, port = urlsplit(origin).hostname, urlsplit(origin).port
read_fd, write_fd = os.pipe()
with subprocess.Popen(
    [sys.argv[1], "instance", "serve", "--state-dir", home, "--listen", listen,
     "--tls-cert", home + "/tls/server.crt", "--tls-key", home + "/tls/server.key"],
    env=dict(os.environ, FORMALYS_ACTIVATION_FD=str(read_fd)), pass_fds=(read_fd,),
) as server:
    os.close(read_fd)

    def request(path, method="GET"):
        return subprocess.run(
            ["curl", "-s", "--max-time", "1", "--noproxy", "*", "--resolve",
             f"{host}:{port}:127.0.0.1", "--cacert", home + "/tls/ca.crt",
             "-X", method, "-w", "\n%{http_code}", origin + path],
            capture_output=True, text=True,
        ).stdout.rpartition("\n")[::2]

    def wait_for(check):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            if check():
                return
            assert server.poll() is None
            time.sleep(0.1)
        raise AssertionError("activation phase never became ready")

    def health(phase):
        body, status = request("/api/health")
        return status == "200" and json.loads(body).get("activation") == phase

    try:
        wait_for(lambda: health("trial"))
        assert request("/api/context")[1] == "503"
        assert request("/api/login", "POST")[1] == "503"
        assert request("/api/health", "POST")[1] == "503"
        assert request("/api/updates/upload", "POST")[1] == "503"
        os.write(write_fd, b"A")
        wait_for(lambda: health("armed"))
        assert request("/api/context")[1] == "503"
        assert request("/api/login", "POST")[1] == "503"
        os.write(write_fd, b"B")
        wait_for(lambda: request("/api/context")[1] == "200")
    finally:
        os.close(write_fd)
        server.terminate()
        server.wait(timeout=5)
PYGATE
p2_pass "installed server gates application traffic until activation"

"$pkg/formalys-home" update-operator grant >/dev/null
"$pkg/formalys-home" start >/dev/null
p2_pass "fresh init and start"
"$pkg/formalys-home" update-fetch --file "$baseline_bundle" >/dev/null

python3 - "$bundle" <<'PY'
import json,sys,tarfile
with tarfile.open(sys.argv[1],'r:gz') as t:
    man=json.load(t.extractfile('manifest.json'))
assert man['schema']=={'input_min':11,'input_max':11,'output':11}
print(man['version'])
PY
b=$(python3 - "$bundle" <<'PY'
import json,sys,tarfile
with tarfile.open(sys.argv[1],'r:gz') as t:
    print(json.load(t.extractfile('manifest.json'))['version'])
PY
)
c=$(python3 - "$bad" <<'PY'
import json,sys,tarfile
with tarfile.open(sys.argv[1],'r:gz') as t:
    print(json.load(t.extractfile('manifest.json'))['version'])
PY
)

# A server without CA certificates: only the call to GitHub fails, as curl does there.
mkdir "$work/no-ca"
cat >"$work/no-ca/curl" <<SH
#!/bin/sh
case "\$*" in
  *api.github.com*) echo "curl: (77) error setting certificate file" >&2; exit 77 ;;
esac
exec "$(command -v curl)" "\$@"
SH
chmod 700 "$work/no-ca/curl"
"$pkg/formalys-home" stop >/dev/null
PATH="$work/no-ca:$PATH" "$pkg/formalys-home" start >/dev/null
[[ $(browser_login) == 200 ]] || p2_die "browser sign-in without CA certificates failed"
id=$(new_update_id)
browser_post check "$id" -H 'Content-Type: application/json' --data '{}'
if wait_job "$id" 2>/dev/null; then p2_die "a check without CA certificates succeeded"; fi
grep -Eq '"error": ?"certificates"' "$work/job.json" || p2_die "the missing certificates are not named"
grep -q "job $id failed: certificates: .*curl exit 77" "$FORMALYS_HOME/log/update.log" \
  || p2_die "the update log does not keep the reason"
p2_pass "a check without CA certificates names them and logs the reason"

export FORMALYS_TEST_RELEASE_DIR="$work/remote-release"
mkdir "$FORMALYS_TEST_RELEASE_DIR"
tar -xzf "$bundle" -C "$FORMALYS_TEST_RELEASE_DIR"
printf '{"tag_name":"v%s"}\n' "$b" >"$FORMALYS_TEST_RELEASE_DIR/latest.json"
"$pkg/formalys-home" stop >/dev/null
"$pkg/formalys-home" start >/dev/null
[[ $(browser_login) == 200 ]] || p2_die "browser sign-in for check/fetch failed"
id=$(new_update_id)
browser_post check "$id" -H 'Content-Type: application/json' --data '{}'
wait_job "$id" || p2_die "check did not finish through the live runner"
id=$(new_update_id)
browser_post fetch "$id" -H 'Content-Type: application/json' --data "{\"version\":\"$b\"}"
wait_job "$id" || p2_die "fetch did not finish through the live runner"
unset FORMALYS_TEST_RELEASE_DIR
p2_pass "browser check and fetch verified release assets through the live runner"

id=$(new_update_id)
browser_post delete "$id" -H 'Content-Type: application/json' \
  --data "{\"version\":\"$b\",\"if_current\":\"$a\",\"confirm\":true}"
wait_job "$id" || p2_die "browser deletion did not finish"
[[ ! -e $FORMALYS_HOME/releases/$b ]] || p2_die "the browser deletion left the release"
"$pkg/formalys-home" update-fetch --file "$bundle" >/dev/null
"$pkg/formalys-home" update-delete "$b" >/dev/null
[[ ! -e $FORMALYS_HOME/releases/$b ]] || p2_die "update-delete left the release"
if "$pkg/formalys-home" update-delete "$a" >"$work/error" 2>&1; then
  p2_die "the running version was deleted"
fi
assert_current "$a"
p2_pass "a staged release is deleted from the browser and the host, and can be fetched again"

# The fixture stands for already-accepted business data in the instance DB.
# Install it offline and check it after every interruption.
expect_crash() {
  local point=$1 result=0
  shift
  FORMALYS_TEST_CRASH="$point" "$pkg/formalys-home" "$@" >"$work/crash.log" 2>&1 || result=$?
  [[ $result == 99 ]] || { cat "$work/crash.log" >&2; p2_die "$point did not reach its crash hook ($result)"; }
}

check_preserved_data() {
  python3 - "$FORMALYS_HOME" <<'PYDATA'
from pathlib import Path
import sqlite3, sys
state = Path(sys.argv[1])
with sqlite3.connect((state / "web.db").as_uri() + "?mode=ro", uri=True) as db:
    assert db.execute("SELECT name FROM update_test_orders WHERE id=1").fetchone() == ("order placed",)
assert (state / "files" / "receipt.txt").read_text() == "receipt before update"
PYDATA
}

"$pkg/formalys-home" stop >/dev/null
python3 - "$FORMALYS_HOME" <<'PYDATA'
from pathlib import Path
import sqlite3, sys
state = Path(sys.argv[1])
with sqlite3.connect(state / "web.db") as db:
    db.execute("CREATE TABLE update_test_orders(id INTEGER PRIMARY KEY, name TEXT NOT NULL)")
    db.execute("INSERT INTO update_test_orders VALUES (1, 'order placed')")
(state / "files" / "receipt.txt").write_text("receipt before update")
PYDATA
expect_crash release-staging update-fetch --file "$bad"
assert_current "$a"
check_preserved_data
"$pkg/formalys-home" update-fetch --file "$bundle" >/dev/null
python3 - "$pkg/formalys-runner.py" "$FORMALYS_HOME" "$b" <<'PY'
import runpy, sys
from pathlib import Path
from types import SimpleNamespace
runner, home, version = sys.argv[1:]
namespace = runpy.run_path(runner)
executable = Path(home) / "releases" / version / "formalys-web"
original = executable.read_bytes()
try:
    executable.chmod(0o700)
    with executable.open("ab") as output:
        output.write(b"fixture digest mismatch")
    executable.chmod(0o500)
    state = SimpleNamespace(release_dir=lambda v: str(executable.parent),
                            release_bin=lambda v: str(executable))
    def refuse_probe(*args):
        raise AssertionError("unverified executable was probed")
    namespace["update_protocol_ok"].__globals__["probe_executable"] = refuse_probe
    assert not namespace["update_protocol_ok"](state, version)
finally:
    executable.chmod(0o700)
    executable.write_bytes(original)
    executable.chmod(0o500)
PY
p2_pass "digest mismatch refused before executable probe"
expect_crash snapshot update-apply "$b"
assert_current "$a"
check_preserved_data
"$pkg/formalys-home" update-apply "$b" >/dev/null
status=0
FORMALYS_TEST_UNACKNOWLEDGED="$b" "$pkg/formalys-home" start >"$work/no-ack.log" 2>&1 || status=$?
[[ $status != 0 ]] || p2_die "candidate with failed activation reported success"
assert_current "$a"
check_preserved_data
"$pkg/formalys-home" stop >/dev/null
"$pkg/formalys-home" update-apply "$b" >/dev/null
p2_pass "failed activation restored the previous release and its data"
expect_crash prepared serve
check_preserved_data
expect_crash trial serve
check_preserved_data
# Simulate a candidate's interrupted database change after the snapshot.
python3 - "$FORMALYS_HOME/web.db" <<'PYDATA'
import sqlite3, sys
with sqlite3.connect(sys.argv[1]) as db:
    db.execute("UPDATE update_test_orders SET name='uncommitted trial change' WHERE id=1")
PYDATA
expect_crash restoring serve
status=0
"$pkg/formalys-home" start >/dev/null || status=$?
[[ $status == 3 ]] || p2_die "restart did not report recovering the interrupted trial"
assert_current "$a"
check_preserved_data
"$pkg/formalys-home" stop >/dev/null
"$pkg/formalys-home" update-apply "$b" >/dev/null
expect_crash after-commit serve
"$pkg/formalys-home" start >/dev/null
assert_current "$b"
check_preserved_data
"$pkg/formalys-home" stop >/dev/null
"$pkg/formalys-home" rollback >/dev/null
"$pkg/formalys-home" start >/dev/null
assert_current "$a"
p2_pass "update crash phases preserve the order and its attachment"

"$pkg/formalys-home" update-fetch --file "$bundle" >/dev/null
if "$pkg/formalys-home" update-apply "$b" >"$work/error" 2>&1; then
  p2_die 'apply while running succeeded'
fi
p2_pass "apply while running refused"
"$pkg/formalys-home" stop >/dev/null
# Review finding 1: CLI check and fetch write staging/ and take the same runner
# lock as browser jobs. A second caller is refused at once, without network.
# The holder is a separate process, so the lock really is contended.
python3 -c '
import fcntl, os, sys, time
fd = os.open(sys.argv[1], os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
fcntl.flock(fd, fcntl.LOCK_EX)
print("held", flush=True)
time.sleep(600)
' "$FORMALYS_HOME/lock" >"$work/lock-holder.out" 2>&1 &
lock_holder_pid=$!
for _ in $(seq 1 100); do grep -q '^held$' "$work/lock-holder.out" 2>/dev/null && break; sleep 0.05; done
grep -q '^held$' "$work/lock-holder.out" || p2_die "test lock holder did not start"
for busy in "update-check" "update-fetch --file $bundle"; do
  # shellcheck disable=SC2086
  if "$pkg/formalys-home" $busy >"$work/busy.out" 2>&1; then
    p2_die "$busy ran while the runner lock was held"
  fi
  grep -q 'another update is running' "$work/busy.out" || p2_die "$busy did not report the held lock"
done
kill "$lock_holder_pid" 2>/dev/null || true
wait "$lock_holder_pid" 2>/dev/null || true
"$pkg/formalys-home" update-fetch --file "$bundle" >/dev/null
p2_pass "CLI update-check and update-fetch refused while another update holds the runner lock"
# Review section 5: low disk refuses the switch before any snapshot is written.
# The free space is stubbed in a test build, so no test fills the real disk.
snapshots_before=$(ls -1 "$FORMALYS_HOME/backups/updates" 2>/dev/null | wc -l)
if FORMALYS_TEST_FREE_BYTES=1 "$pkg/formalys-home" update-apply "$b" >"$work/lowdisk.out" 2>&1; then
  p2_die "update-apply ran with no free disk space"
fi
grep -q 'not enough free disk space' "$work/lowdisk.out" || p2_die "update-apply did not refuse for disk space"
[[ $(ls -1 "$FORMALYS_HOME/backups/updates" 2>/dev/null | wc -l) == "$snapshots_before" ]] || p2_die "low-disk update-apply wrote a snapshot"
assert_current "$a"
p2_pass "low disk refuses update-apply before the snapshot"
files_digest() {
  find "$FORMALYS_HOME/files" -printf '%P %m %s\n' | sort
  find "$FORMALYS_HOME/files" -type f -exec sha256sum {} + | sort
}
files_before=$(files_digest)
"$pkg/formalys-home" update-apply "$b" >/dev/null
"$pkg/formalys-home" start >/dev/null
assert_current "$b"
p2_pass "updated to $b"

"$pkg/formalys-home" stop >/dev/null
if FORMALYS_TEST_FREE_BYTES=1 "$pkg/formalys-home" rollback >"$work/lowdisk.out" 2>&1; then
  p2_die "rollback ran with no free disk space"
fi
grep -q 'not enough free disk space' "$work/lowdisk.out" || p2_die "rollback did not refuse for disk space"
assert_current "$b"
"$pkg/formalys-home" rollback >/dev/null
"$pkg/formalys-home" start >/dev/null
assert_current "$a"
[[ $(files_digest) == "$files_before" ]] || p2_die "files/ changed across update and rollback"
p2_pass "low disk refuses rollback; rollback leaves files/ unchanged"

browser_cycle "Home" "$bundle" "$b"

# Restore from the browser: back up, lose data, restore, and go back after a crash.
home_api() {
  local path=$1
  shift
  p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
    -b "$work/cookies" -o "$work/api.json" -w '%{http_code}' \
    -H "Origin: $FORMALYS_ORIGIN" "$@" "$FORMALYS_ORIGIN$path"
}

lose_data() {
  python3 - "$FORMALYS_HOME" <<'PYDATA'
from pathlib import Path
import sqlite3, sys
state = Path(sys.argv[1])
with sqlite3.connect(state / "web.db", timeout=10) as db:
    db.execute("UPDATE update_test_orders SET name='changed after the backup' WHERE id=1")
(state / "files" / "receipt.txt").unlink()
PYDATA
}

start_restore() {
  [[ $(browser_login) == 200 ]] || p2_die "browser sign-in before a restore failed"
  local code
  # The server answers a moment before the runner behind it does.
  for _ in $(seq 1 120); do
    [[ $(home_api /api/system/backups) == 200 ]] \
      && python3 -c 'import json,sys; sys.exit(not json.load(open(sys.argv[1]))["restore"]["available"])' "$work/api.json" \
      && break
    sleep 0.25
  done
  code=$(home_api "/api/system/backups/$1/restore" -H 'Content-Type: application/json' \
    -H "X-Formalys-Update-Id: $2" --data '{"confirm":"test"}')
  [[ $code == 202 ]] || { cat "$work/api.json" >&2; p2_die "browser restore failed ($code)"; }
}

[[ $(browser_login) == 200 ]] || p2_die "browser sign-in before a backup failed"
[[ $(home_api /api/system/backups -H 'Content-Type: application/json' --data '{}') == 202 ]] \
  || { cat "$work/api.json" >&2; p2_die "browser backup did not start"; }
set_name=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["job"]["name"])' "$work/api.json")
backup_state=running
for _ in $(seq 1 120); do
  [[ $(home_api /api/system/backups) == 200 ]] || p2_die "the backup list failed"
  backup_state=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["job"]["state"])' "$work/api.json")
  [[ $backup_state != running ]] && break
  sleep 0.25
done
[[ $backup_state == succeeded ]] || { cat "$work/api.json" >&2; p2_die "browser backup did not succeed"; }
previous_before=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["previous"])' "$FORMALYS_HOME/releases/current.json")

lose_data
id=$(new_update_id)
start_restore "$set_name" "$id"
wait_job "$id" || p2_die "browser restore did not succeed"
check_preserved_data
assert_current "$a"
[[ $(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["previous"])' "$FORMALYS_HOME/releases/current.json") == "$previous_before" ]] \
  || p2_die "a restore changed the version to roll back to"
safety=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["job"]["safety_backup"])' "$work/job.json")
[[ -d $FORMALYS_HOME/backups/$safety ]] || p2_die "the safety backup is missing"
p2_pass "browser restore brings back the data and keeps the version"

lose_data
"$pkg/formalys-home" stop >/dev/null
FORMALYS_TEST_CRASH=restore-swapped "$pkg/formalys-home" serve >"$work/crash.log" 2>&1 &
serve_pid=$!
for _ in $(seq 1 120); do
  p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" --fail -o /dev/null "$FORMALYS_ORIGIN/api/setup/status" 2>/dev/null && break
  sleep 0.25
done
start_restore "$set_name" "$(new_update_id)"
status=0
wait "$serve_pid" || status=$?
serve_pid=""
[[ $status == 99 ]] || { cat "$work/crash.log" >&2; p2_die "restore-swapped did not reach its crash hook ($status)"; }
status=0
"$pkg/formalys-home" start >/dev/null || status=$?
[[ $status == 3 ]] || p2_die "restart did not report taking back the interrupted restore ($status)"
assert_current "$a"
python3 - "$FORMALYS_HOME/web.db" <<'PYDATA'
import sqlite3, sys
with sqlite3.connect(sys.argv[1], timeout=10) as db:
    assert db.execute("SELECT name FROM update_test_orders WHERE id=1").fetchone() == ("changed after the backup",)
    db.execute("UPDATE update_test_orders SET name='order placed' WHERE id=1")
PYDATA
[[ -z $(find "$FORMALYS_HOME/backups/updates" -name rollback.db -o -name reserve) ]] \
  || p2_die "a finished transaction kept its way back"
p2_pass "a restore interrupted after the swap goes back to the database from before it"

"$pkg/formalys-home" stop >/dev/null
"$pkg/formalys-home" update-apply "$b" >/dev/null
"$pkg/formalys-home" start >/dev/null
p2_pass "reapplied $b"

"$pkg/formalys-home" update-fetch --file "$bad" >/dev/null
"$pkg/formalys-home" stop >/dev/null
"$pkg/formalys-home" update-apply "$c" >/dev/null
if "$pkg/formalys-home" start >"$work/failure" 2>&1; then
  :
fi
python3 - "$FORMALYS_HOME/releases/current.json" "$b" <<'PY'
import json,sys
p=json.load(open(sys.argv[1]))
assert p['pending'] is None
assert p['current']==sys.argv[2]
PY
p2_pass "failed candidate restored previous version"
"$pkg/formalys-home" stop >/dev/null

# The same update and rollback on a Compose-layout volume, through the entrypoint.
compose_kit=$(dirname -- "$kit")/$(basename -- "$kit" | sed 's/^formalys-home-/formalys-compose-/')
[[ -f $compose_kit ]] || p2_die "Compose kit is missing next to the Home kit"
mkdir -p -- "$work/compose-extract" "$work/volume-test/home"
tar -xzf "$compose_kit" -C "$work/compose-extract"
compose_pkg=$(dirname -- "$(find "$work/compose-extract" -name entrypoint.sh -type f)")
home_state=$FORMALYS_HOME
home_origin=$FORMALYS_ORIGIN
port=$(p2_free_port)
export FORMALYS_VOLUME="$work/volume-test"
export FORMALYS_HOME="$FORMALYS_VOLUME/home"
export FORMALYS_ORIGIN="https://formalys.test:$port"
export FORMALYS_LISTEN="127.0.0.1:$port"
export FORMALYS_INSTANCE=testcompose FORMALYS_ENV=DEV FORMALYS_OWNER_EMAIL=owner@example.test
export FORMALYS_PASSWORD_FILE="$password_file"

compose_start
(cd -- "$compose_pkg" && ./entrypoint.sh update-fetch --file "$baseline_bundle") >/dev/null
[[ $(browser_login) == 200 ]] || p2_die "Compose-layout sign-in before the grant failed"
p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" -b "$work/cookies" -o "$work/no-grant.json" \
  "$FORMALYS_ORIGIN/api/updates"
grep -q '"updates_not_granted"' "$work/no-grant.json" || p2_die "the missing browser grant is not explained"
p2_pass "the owner is told that browser updates are not allowed yet"
(cd -- "$compose_pkg" && ./entrypoint.sh update-operator grant) >/dev/null
(cd -- "$compose_pkg" && ./entrypoint.sh update-fetch --file "$bundle") >/dev/null
(cd -- "$compose_pkg" && ./entrypoint.sh update-delete "$b") >/dev/null
[[ ! -e $FORMALYS_HOME/releases/$b ]] || p2_die "Compose-layout update-delete left the release"
(cd -- "$compose_pkg" && ./entrypoint.sh update-fetch --file "$bundle") >/dev/null
compose_stop
(cd -- "$compose_pkg" && ./entrypoint.sh update-apply "$b") >/dev/null
compose_start
assert_current "$b"
p2_pass "Compose-layout CLI update to $b"
compose_stop
(cd -- "$compose_pkg" && ./entrypoint.sh rollback) >/dev/null
compose_start
assert_current "$a"
p2_pass "Compose-layout CLI rollback"
browser_cycle "Compose-layout" "$bundle" "$b"
grep -Eq '"compose": ?true' "$work/job.json" || p2_die "the status does not name a Compose installation"
compose_stop
unset FORMALYS_VOLUME FORMALYS_INSTANCE FORMALYS_ENV FORMALYS_OWNER_EMAIL FORMALYS_PASSWORD_FILE
export FORMALYS_HOME=$home_state FORMALYS_ORIGIN=$home_origin

python3 - "$bundle" "$work" "$keyfile" <<'PY'
import json,os,subprocess,sys,tarfile,io
bundle, work, key = sys.argv[1:]
with tarfile.open(bundle,'r:gz') as t:
    raw=t.extractfile('manifest.json').read()
    binary=t.extractfile([m.name for m in t.getmembers() if m.name.startswith('formalys-web-')][0]).read()
    binname=[m.name for m in t.getmembers() if m.name.startswith('formalys-web-')][0]
man=json.loads(raw)
man['schema']={'input_min':10,'input_max':10,'output':10}
data=json.dumps(man,separators=(',',':')).encode()
open(os.path.join(work,'m.json'),'wb').write(data)
subprocess.run(['openssl','pkeyutl','-sign','-rawin','-inkey',key,'-in',os.path.join(work,'m.json'),'-out',os.path.join(work,'m.sig')],check=True)
with tarfile.open(os.path.join(work,'schema10.tar.gz'),'w:gz') as t:
    for n,d in [('manifest.json',data),('manifest.sig',open(os.path.join(work,'m.sig'),'rb').read()),(binname,binary)]:
        info=tarfile.TarInfo(n); info.size=len(d); t.addfile(info, io.BytesIO(d))
PY
if "$pkg/formalys-home" update-fetch --file "$work/schema10.tar.gz" >"$work/schema.out" 2>"$work/schema.err"; then
  p2_die "schema 10 manifest was accepted"
fi
grep -qi 'schema' "$work/schema.err" || p2_die "CLI refusal did not identify the schema"
unset FORMALYS_LISTEN
"$pkg/formalys-home" start >/dev/null
[[ $(browser_login) == 200 ]] || p2_die "browser sign-in for schema refusal failed"
schema_id=$(new_update_id)
browser_post upload "$schema_id" -H 'Content-Type: application/octet-stream' --data-binary @"$work/schema10.tar.gz"
if wait_job "$schema_id" 2>"$work/schema-browser.err"; then
  p2_die "browser accepted a non-11 schema"
fi
python3 - "$work/job.json" <<'PY'
import json, sys
job = json.load(open(sys.argv[1]))["job"]
assert job["state"] == "failed" and job["error"] == "incompatible"
assert "schema 11" in job["message"] and "formalys-home update-apply" in job["message"]
PY
"$pkg/formalys-home" stop >/dev/null
p2_pass "schema 10 manifest refused"

if command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1; then
  echo "test-updates: ok (Compose rows ran against the entrypoint, not a container)"
else
  echo "test-updates: ok (Compose rows ran only against the entrypoint; no Docker engine)"
fi
