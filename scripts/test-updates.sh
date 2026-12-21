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
cleanup() {
  if [[ -n ${pkg:-} && -x $pkg/formalys-home ]]; then
    (cd -- "$pkg" && ./formalys-home stop) >/dev/null 2>&1 || true
  fi
  rm -rf -- "$work"
}
trap cleanup EXIT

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

password_file="$work/owner-password-test"
printf 'owner-password-test\n' >"$password_file"
chmod 600 "$password_file"
"$pkg/formalys-home" init --unattended \
  --instance test --env DEV --origin "$FORMALYS_ORIGIN" \
  --owner-email owner@example.test --password-file "$password_file" >/dev/null
"$pkg/formalys-home" update-operator grant >/dev/null
"$pkg/formalys-home" start >/dev/null
p2_pass "fresh init and start"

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

"$pkg/formalys-home" update-fetch --file "$bundle" >/dev/null
if "$pkg/formalys-home" update-apply "$b" >"$work/error" 2>&1; then
  p2_die 'apply while running succeeded'
fi
p2_pass "apply while running refused"
"$pkg/formalys-home" stop >/dev/null
"$pkg/formalys-home" update-apply "$b" >/dev/null
"$pkg/formalys-home" start >/dev/null
python3 - "$FORMALYS_HOME/releases/current.json" "$b" <<'PY'
import json,sys
p=json.load(open(sys.argv[1])); assert p['current']==sys.argv[2] and p['pending'] is None
PY
p2_pass "updated to $b"

"$pkg/formalys-home" stop >/dev/null
"$pkg/formalys-home" rollback >/dev/null
"$pkg/formalys-home" start >/dev/null
python3 - "$FORMALYS_HOME/releases/current.json" "$b" <<'PY'
import json,sys
p=json.load(open(sys.argv[1])); assert p["current"] != sys.argv[2] and p["pending"] is None
PY
p2_pass "rollback"

# Browser-initiated update and rollback (T18). Current version is 1.0.0.
p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
  -c "$work/cookies" -o /dev/null \
  -H 'Content-Type: application/json' -H "Origin: $FORMALYS_ORIGIN" \
  --data '{"email":"owner@example.test","password":"owner-password-test"}' \
  "$FORMALYS_ORIGIN/api/login"
code=$(p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
  -b "$work/cookies" -o "$work/updates.json" -w '%{http_code}' \
  "$FORMALYS_ORIGIN/api/updates")
[[ $code == 200 ]] || p2_die "browser update status failed ($code)"
uid=$(python3 -c 'import time,secrets; print("%d-%s"%(int(time.time()), secrets.token_hex(16)))')
code=$(p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
  -b "$work/cookies" -o "$work/upload.json" -w '%{http_code}' \
  -H "Origin: $FORMALYS_ORIGIN" -H "X-Formalys-Update-Id: $uid" \
  -H 'Content-Type: application/octet-stream' \
  --data-binary @"$bundle" "$FORMALYS_ORIGIN/api/updates/upload")
[[ $code == 202 ]] || p2_die "browser upload failed ($code)"
upload_id=$uid
ready=0
for _ in $(seq 1 80); do
  code=$(p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
    -b "$work/cookies" -o "$work/upload-status.json" -w '%{http_code}' \
    "$FORMALYS_ORIGIN/api/updates?id=$upload_id")
  if [[ $code == 200 ]] && python3 - "$work/upload-status.json" <<'PY'
import json,sys
d=json.load(open(sys.argv[1]))
job=d.get("job") or {}
sys.exit(0 if job.get("state")=="succeeded" else 1)
PY
  then
    ready=1
    break
  fi
  sleep 0.25
done
[[ $ready == 1 ]] || p2_die "browser upload did not finish"
p2_pass "browser upload"

uid=$(python3 -c 'import time,secrets; print("%d-%s"%(int(time.time()), secrets.token_hex(16)))')
code=$(p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
  -b "$work/cookies" -o "$work/apply.json" -w '%{http_code}' \
  -H "Origin: $FORMALYS_ORIGIN" -H "X-Formalys-Update-Id: $uid" \
  -H 'Content-Type: application/json' \
  --data "{\"version\":\"$b\",\"if_current\":\"1.0.0\",\"confirm\":true}" \
  "$FORMALYS_ORIGIN/api/updates/apply")
[[ $code == 202 ]] || { cat "$work/apply.json" >&2; p2_die "browser apply failed ($code)"; }
apply_id=$uid
ready=0
for _ in $(seq 1 80); do
  if p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" -o /dev/null "$FORMALYS_ORIGIN/api/health" 2>/dev/null; then
    ready=1
    break
  fi
  sleep 0.25
done
[[ $ready == 1 ]] || p2_die "browser apply did not bring the service back"
python3 - "$FORMALYS_HOME/releases/current.json" "$b" <<'PY'
import json,sys
p=json.load(open(sys.argv[1])); assert p['current']==sys.argv[2] and p['pending'] is None
PY
p2_pass "browser apply to $b"

p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
  -c "$work/cookies" -o /dev/null \
  -H 'Content-Type: application/json' -H "Origin: $FORMALYS_ORIGIN" \
  --data '{"email":"owner@example.test","password":"owner-password-test"}' \
  "$FORMALYS_ORIGIN/api/login"
uid=$(python3 -c 'import time,secrets; print("%d-%s"%(int(time.time()), secrets.token_hex(16)))')
code=$(p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
  -b "$work/cookies" -o "$work/rollback.json" -w '%{http_code}' \
  -H "Origin: $FORMALYS_ORIGIN" -H "X-Formalys-Update-Id: $uid" \
  -H 'Content-Type: application/json' \
  --data "{\"version\":\"1.0.0\",\"if_current\":\"$b\",\"confirm\":true}" \
  "$FORMALYS_ORIGIN/api/updates/rollback")
[[ $code == 202 ]] || { cat "$work/rollback.json" >&2; p2_die "browser rollback failed ($code)"; }
ready=0
for _ in $(seq 1 80); do
  if p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" -o /dev/null "$FORMALYS_ORIGIN/api/health" 2>/dev/null; then
    ready=1
    break
  fi
  sleep 0.25
done
[[ $ready == 1 ]] || p2_die "browser rollback did not bring the service back"
python3 - "$FORMALYS_HOME/releases/current.json" "$b" <<'PY'
import json,sys
p=json.load(open(sys.argv[1])); assert p["current"] != sys.argv[2] and p["pending"] is None
PY
p2_pass "browser rollback"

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
p2_pass "schema 10 manifest refused"

echo "test-updates: ok"
