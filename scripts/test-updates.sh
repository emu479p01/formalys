#!/usr/bin/env bash
# Synthetic native update lifecycle and rejection tests.
# Usage: scripts/test-updates.sh KIT_A.tar.gz BUNDLE_B.tar.gz BUNDLE_BAD.tar.gz TEST_PRIVKEY.pem
# KIT_A is a --test-key Home kit; B is a higher signed healthy release;
# BUNDLE_BAD is a still higher signed release whose executable exits immediately.
# TEST_PRIVKEY is the disposable key corresponding to the kit's test pin.
set -euo pipefail
export LC_ALL=C
[[ $# == 4 ]] || { echo "usage: $0 KIT_A.tar.gz BUNDLE_B.tar.gz BUNDLE_BAD.tar.gz TEST_PRIVKEY.pem" >&2; exit 2; }
die() { echo "test-updates: $*" >&2; exit 1; }
pass() { echo "PASS $*"; }
for arg in "$@"; do [[ -f $arg ]] || die "input missing: $arg"; done
kit=$(realpath "$1"); bundle=$(realpath "$2"); bad=$(realpath "$3"); keyfile=$(realpath "$4")
umask 077
work=$(mktemp -d); pkg=
cleanup() { local rc=$?; trap - EXIT; if [[ -n $pkg ]]; then (cd "$pkg" && ./formalys-home stop) >/dev/null 2>&1 || true; fi; rm -rf -- "$work"; exit "$rc"; }
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
export HOME="$work/home" FORMALYS_HOME="$work/state"
mkdir -p "$HOME" "$work/extract" "$work/fixtures"
# A free ephemeral port reduces collisions; another process could claim it before init.
port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')
export FORMALYS_ORIGIN="https://formalys.test:$port" FORMALYS_LISTEN="127.0.0.1:$port"
tar -xzf "$kit" -C "$work/extract"
mapfile -t launchers < <(find "$work/extract" -name formalys-home -type f)
[[ ${#launchers[@]} == 1 ]] || die 'kit must contain one launcher'
pkg=$(dirname "${launchers[0]}")
[[ -x $pkg/formalys-home && -f $pkg/formalys-runner.py && -d $pkg/release-keys && -f $pkg/build-info.json ]] || die 'kit layout incomplete'
python3 - "$pkg/build-info.json" <<'PY'
import json,sys
assert json.load(open(sys.argv[1])).get('test-build') is True
PY
lr() { (cd "$pkg" && ./formalys-home "$@"); }
api() { local method=$1 path=$2; shift 2; curl --noproxy '*' --resolve "formalys.test:$port:127.0.0.1" --cacert "$FORMALYS_HOME/tls/ca.crt" --silent --show-error --max-time 5 -b "$work/cookies" -c "$work/cookies" -X "$method" -o "$work/response" -w '%{http_code}' "$@" "$FORMALYS_ORIGIN$path"; }
ready() { local i code; for ((i=0;i<60;i++)); do code=$(api GET /api/context 2>/dev/null) || code=000; [[ $code == 200 ]] && return 0; sleep .5; done; return 1; }
start() { lr start >"$work/start.out" 2>&1 || die 'start failed'; ready || die 'health failed'; }
stop() { lr stop >"$work/stop.out" 2>&1 || die 'stop failed'; }
version() { python3 - "$1" <<'PY'
import json,sys,tarfile
with tarfile.open(sys.argv[1], 'r:gz') as t: print(json.load(t.extractfile('manifest.json'))['version'])
PY
}
b=$(version "$bundle"); c=$(version "$bad")
lr init >/dev/null 2>&1 || die 'init failed'
a=$(python3 - "$FORMALYS_HOME/current.json" <<'PY'
import json,sys
print(json.load(open(sys.argv[1]))['current'])
PY
)
python3 - "$a" "$b" "$c" <<'PY'
import sys
v=lambda x: tuple(map(int,x.split('.')))
assert v(sys.argv[1]) < v(sys.argv[2]) < v(sys.argv[3])
PY
start
lr versions --json >"$work/versions" || die 'versions failed'
python3 - "$FORMALYS_HOME" "$a" "$work/versions" <<'PY'
import json,sys,os
s,a,v=sys.argv[1:]; report=json.load(open(v)); assert isinstance(report,dict) and a in json.dumps(report)
r=json.load(open(os.path.join(s,'releases',a,'release.json'))); assert r['source']=='bundled'
PY
pass 'fresh init, start and bundled version'
key=$(lr key | tr -d '\r\n'); [[ $key =~ ^[0-9a-f]{64}$ ]] || die 'invalid designer key'
login() { [[ $(printf '{"key":"%s"}' "$key" | api POST /api/login -H 'Content-Type: application/json' -H "Origin: $FORMALYS_ORIGIN" --data-binary @-) == 200 ]] || die 'designer login failed'; }
record() { login; [[ $(api GET '/api/records?page=1&q=update-test-item') == 200 ]] || die 'record query failed'; python3 - "$work/response" <<'PY'
import json,sys
r=json.load(open(sys.argv[1])); assert r['total']==1 and r['records'][0]['values']==['update-test-item']
PY
}
login
[[ $(api GET /api/form) == 200 ]] || die 'form failed'
rev=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["revision"])' "$work/response")
[[ $(printf '{"op":"create","revision":%s,"values":["update-test-item"]}' "$rev" | api POST /api/records -H 'Content-Type: application/json' -H "Origin: $FORMALYS_ORIGIN" --data-binary @-) == 200 ]] || die 'record create failed'
record; pass 'synthetic record and designer key'
lr update-fetch --file "$bundle" >/dev/null 2>&1 || die 'fetch B failed'
lr update-fetch --file - <"$bundle" >/dev/null 2>&1 || die 'repeat stdin fetch failed'
pass 'file and stdin fetch are idempotent'
if lr update-apply "$b" >"$work/error" 2>&1; then die 'apply while running succeeded'; fi
# TODO(contract): agree on stopped-instance refusal wording.
grep -Eiq 'running|stop|lease|busy' "$work/error" || die 'unclear running refusal'
pass 'apply while running refused'
stop
lr update-apply "$b" >/dev/null 2>&1 || die 'apply B failed'
python3 - "$FORMALYS_HOME/current.json" "$b" <<'PY'
import json,sys
p=json.load(open(sys.argv[1]))['pending']; assert p and p['target']==sys.argv[2]
PY
pass 'stopped apply records pending'
start
python3 - "$FORMALYS_HOME/current.json" "$b" "$a" <<'PY'
import json,sys
p=json.load(open(sys.argv[1])); assert p['current']==sys.argv[2] and p['previous']==sys.argv[3] and p['pending'] is None
PY
lr versions --json >"$work/versions"; python3 - "$work/versions" "$a" "$b" <<'PY'
import json,sys
s=json.dumps(json.load(open(sys.argv[1]))); assert all(x in s for x in sys.argv[2:])
PY
record; pass 'B healthy, context and data survive'
stop; lr rollback >/dev/null 2>&1 || die 'rollback failed'; start
python3 - "$FORMALYS_HOME/current.json" "$a" <<'PY'
import json,sys
assert json.load(open(sys.argv[1]))['current']==sys.argv[2]
PY
record; pass 'rollback to A preserves record'
stop; lr update-apply "$b" >/dev/null 2>&1 || die 'reapply healthy B failed'; start; record
pass 'reapply highest healthy B'
lr update-fetch --file "$bad" >/dev/null 2>&1 || die 'fetch failing candidate failed'
stop; lr update-apply "$c" >/dev/null 2>&1 || die 'apply failing candidate failed'
if lr start >"$work/failure" 2>&1; then die 'failed trial start returned success'; fi
ready || die 'fallback not serving'
python3 - "$FORMALYS_HOME/current.json" "$b" <<'PY'
import json,sys
p=json.load(open(sys.argv[1])); assert p['current']==sys.argv[2] and p['pending'] is None
PY
lr versions --json >"$work/versions" || die 'versions after failure failed'
# TODO(contract): freeze the JSON field for the last failed transaction.
python3 - "$work/versions" <<'PY'
import json,sys
s=json.dumps(json.load(open(sys.argv[1]))).lower(); assert 'fail' in s or 'error' in s
PY
record; pass 'failed candidate restores B and data'
stop
# Create each malformed envelope independently from the signed B fixture.
openssl genpkey -algorithm ED25519 -out "$work/wrong.pem" >/dev/null 2>&1
python3 - "$bundle" "$work/fixtures" "$keyfile" "$work/wrong.pem" <<'PY'
import copy,hashlib,io,json,os,subprocess,sys,tarfile
bundle,out,key,wrong=sys.argv[1:]
with tarfile.open(bundle,'r:gz') as t:
    members=t.getmembers(); data=[t.extractfile(m).read() for m in members]
assert len(members)==3
names=[m.name for m in members]; raw,sig,binary=data
original=json.loads(raw)
def sign(data, private=key):
    src=os.path.join(out,'sign-input'); dst=os.path.join(out,'signature')
    open(src,'wb').write(data)
    subprocess.run(['openssl','pkeyutl','-sign','-rawin','-inkey',private,'-in',src,'-out',dst],check=True,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    return open(dst,'rb').read()
def archive(label, manifest=raw, signature=sig, content=binary, extra=None, binname=None):
    with tarfile.open(os.path.join(out,label+'.tar.gz'),'w:gz',format=tarfile.USTAR_FORMAT) as t:
        for n,d in [('manifest.json',manifest),('manifest.sig',signature),(binname or names[2],content)]:
            info=tarfile.TarInfo(n); info.size=len(d); info.mode=0o600; t.addfile(info,io.BytesIO(d))
        if extra:
            info=tarfile.TarInfo(extra[0]); info.type=extra[1]; info.linkname=extra[2]; t.addfile(info,io.BytesIO(b'') if info.isfile() else None)
archive('wrong-key',signature=sign(raw,wrong))
archive('bad-signature',signature=bytes([sig[0]^1])+sig[1:])
archive('altered-binary',content=bytes([binary[0]^1])+binary[1:])
duplicate=b'{"format":1,'+raw.lstrip()[1:]; archive('duplicate',manifest=duplicate,signature=sign(duplicate))
mismatch=copy.deepcopy(original); mismatch['tag']='v0.0.0'; m=json.dumps(mismatch,separators=(',',':')).encode(); archive('mismatch',manifest=m,signature=sign(m))
archive('extra',extra=('extra',tarfile.REGTYPE,''))
archive('symlink',extra=('link',tarfile.SYMTYPE,'manifest.json'))
archive('traversal',extra=('../escape',tarfile.REGTYPE,''))
# A separately signed old release must stage before applying it can test the high-water mark.
old=copy.deepcopy(original); old['version']='0.0.0'; old['tag']='v0.0.0'
oldname='formalys-web-0.0.0-linux-x86_64'
for entry in old['files']:
    entry['name']=entry['name'].replace(original['version'],'0.0.0')
m=json.dumps(old,separators=(',',':')).encode(); archive('old',manifest=m,signature=sign(m),binname=oldname)
PY
# Compare durable state and release bytes, excluding diagnostic logs and transient locks.
snapshot() { python3 - "$FORMALYS_HOME" <<'PY'
import hashlib,os,sys
root=sys.argv[1]
for name in ('current.json','releases'):
 p=os.path.join(root,name)
 if os.path.isfile(p): print(name,hashlib.sha256(open(p,'rb').read()).hexdigest())
 elif os.path.isdir(p):
  for d,dirs,files in os.walk(p):
   dirs.sort()
   for f in sorted(files):
    q=os.path.join(d,f); print(os.path.relpath(q,root),hashlib.sha256(open(q,'rb').read()).hexdigest())
PY
}
reject() {
  local name=$1; shift
  snapshot >"$work/before"
  if "$@" >"$work/error" 2>&1; then die "$name accepted"; fi
  # TODO(contract): freeze precise diagnostic categories for rejected inputs.
  grep -Eiq 'error|invalid|fail|reject|signature|key|version|archive|bundle|size|limit|tar|member|digest|hash|json|manifest|old|downgrade' "$work/error" || die "$name lacked a useful error"
  snapshot >"$work/after"; cmp -s "$work/before" "$work/after" || die "$name changed durable release state"
  pass "$name rejected without state change"
}
for name in wrong-key bad-signature altered-binary duplicate mismatch extra symlink traversal; do
  reject "$name" lr update-fetch --file "$work/fixtures/$name.tar.gz"
done
# The old fixture's binary still reports B's version, so the runner may refuse
# it at fetch (version mismatch); if it stages, apply must refuse the downgrade.
if lr update-fetch --file "$work/fixtures/old.tar.gz" >"$work/error" 2>&1; then
  reject 'version below highest healthy' lr update-apply 0.0.0
else
  grep -Eiq 'version|downgrade|older|healthy' "$work/error" || die 'old fixture refused without a version reason'
  pass 'version below highest healthy refused at fetch'
fi
# head exits on SIGPIPE if the runner rejects early; check the launcher status itself.
snapshot >"$work/before"
set +e
head -c $((80*1024*1024+1)) /dev/zero | lr update-fetch --file - >"$work/error" 2>&1
status=${PIPESTATUS[1]}
set -e
[[ $status != 0 ]] || die 'oversized stream accepted'
grep -Eiq 'error|size|limit|large|bundle|archive|invalid' "$work/error" || die 'oversized input lacked a useful error'
snapshot >"$work/after"; cmp -s "$work/before" "$work/after" || die 'oversized input changed durable release state'
pass 'oversized stream rejected without state change'
# Disable all common proxies except the deliberately unreachable HTTPS proxy.
reject 'offline update-check' env https_proxy=http://127.0.0.1:9 HTTPS_PROXY=http://127.0.0.1:9 ALL_PROXY=http://127.0.0.1:9 NO_PROXY= no_proxy= bash -c 'cd "$1" && timeout 30 ./formalys-home update-check' _ "$pkg"
