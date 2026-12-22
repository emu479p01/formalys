#!/usr/bin/env bash
# Usage: scripts/release-sign.sh VERSION DIST_DIR COMMIT [OCI_DIGEST] PRIVATE.pem [--test-key PUB.pem]
# The signature covers compact UTF-8 JSON with no trailing newline.
# Test mode accepts -test kit archives and writes canonical fixture copies in DIST_DIR.
set +x
set -euo pipefail
export LC_ALL=C

die() {
  echo "release-sign: $*" >&2
  exit 1
}

if [[ -n ${FORMALYS_BUILD_VERSION+x} ]]; then
  die "refusing to run while FORMALYS_BUILD_VERSION is set"
fi
if [[ -n ${FORMALYS_BUILD_SCHEMA+x} ]]; then
  die "refusing to run while FORMALYS_BUILD_SCHEMA is set"
fi

usage() {
  echo "usage: $0 VERSION DIST_DIR COMMIT [OCI_DIGEST] PRIVATE.pem [--test-key PUB.pem]" >&2
  exit 2
}

test_key=''
if [[ ( $# -eq 6 || $# -eq 7 ) && ${@: -2:1} == --test-key && -n ${@: -1} ]]; then
  test_key=${@: -1}
  set -- "${@:1:$#-2}"
fi
[[ $# -eq 4 || $# -eq 5 ]] || usage
version=$1
dist=$(realpath -e -- "$2")
commit=$3
digest=''
if [[ $# -eq 5 ]]; then
  digest=$4
  [[ -z $digest || $digest =~ ^sha256:[0-9a-f]{64}$ ]] || die "invalid OCI digest"
fi
private_arg=${@: -1}
[[ -f $private_arg && ! -L $private_arg ]] || die "private key must be a regular file"
private_key=$(realpath -e -- "$private_arg")
[[ $(stat -c '%a:%u' -- "$private_key") == "600:$UID" ]] \
  || die "private key must be owned by the current user and have mode 0600"

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
common=$(git -C "$repo" rev-parse --path-format=absolute --git-common-dir)
repo_root=$(realpath -e -- "$common/..")
case "$private_key" in
  "$repo/"*|"$repo_root/"*) die "private key must be outside the repository" ;;
esac
component='(0|[1-9][0-9]{0,8})'
[[ $version =~ ^$component\.$component\.$component$ ]] || die "VERSION must be stable X.Y.Z"
[[ $commit =~ ^[0-9a-f]{40}$ ]] || die "COMMIT must be a lowercase 40-hex git SHA"
[[ -d $dist ]] || die "DIST_DIR must exist"

binary="formalys-web-${version}-linux-x86_64"
bundle="formalys-update-${version}-linux-x86_64.tar.gz"
[[ -f $dist/$binary && ! -L $dist/$binary && -x $dist/$binary ]] || die "missing executable $binary"
info=$(file -b -- "$dist/$binary")
[[ $info == ELF\ 64-bit*x86-64* && ( $info == *statically\ linked* || $info == *static-pie\ linked* ) ]] \
  || die "binary must be a static Linux x86-64 executable"
[[ $(stat -c %s -- "$dist/$binary") -le 67108864 ]] || die "binary exceeds the runner size limit"

if [[ -z $test_key ]]; then
  [[ $(git -C "$repo" rev-parse HEAD) == "$commit" && $(cat "$repo/VERSION") == "$version" ]] \
    || die "release version and commit must match the signing checkout"
fi

stage=$(mktemp -d -- "$dist/.release-sign.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
openssl pkey -in "$private_key" -pubout -outform DER -out "$stage/public.der" 2>/dev/null \
  || die "could not derive public key from signing key"
hash=$(sha256sum < "$stage/public.der")
hash=${hash%% *}
id=${hash:0:16}
public_key=${test_key:-"$repo/deploy/home/release-keys/$id.pem"}
[[ -f $public_key ]] || die "signing key has no matching release pin"
openssl pkey -pubin -in "$public_key" -outform DER -out "$stage/pin.der"
cmp -s "$stage/public.der" "$stage/pin.der" || die "public pin does not match signing key"
openssl pkey -pubin -inform DER -in "$stage/pin.der" -pubout -out "$stage/pin.pem"

cp -- "$dist/$binary" "$stage/$binary"
python3 - "$dist" "$stage" "$binary" "$version" "$commit" "$digest" "$id" "$hash" "${test_key:+test}" <<'PY'
import hashlib
import json
import shutil
import sys
import tarfile
from pathlib import Path

dist, stage, binary, version, commit, digest, key_id, public_hash, mode = sys.argv[1:]
dist, stage = Path(dist), Path(stage)
test_build = mode == "test"
expected_build = {"version": version, "commit": commit, "test-build": test_build}
if test_build:
    expected_build["test-keys"] = {key_id: public_hash}

def sha256(stream):
    digest = hashlib.sha256()
    for block in iter(lambda: stream.read(1024 * 1024), b""):
        digest.update(block)
    return digest.hexdigest()

with (stage / binary).open("rb") as stream:
    binary_hash = sha256(stream)

def read_member(archive, path):
    member = archive.getmember(path)
    if not member.isreg():
        raise ValueError(f"{path} must be a regular file")
    return archive.extractfile(member)

payload = [binary]
for kit in ("home", "compose"):
    root = f"formalys-{kit}-{version}-linux-x86_64"
    name = f"{root}.tar.gz"
    source_root = f"{root}-test" if test_build else root
    source_name = f"{source_root}.tar.gz"
    source = dist / source_name
    if not source.is_file() or source.is_symlink():
        raise SystemExit(f"missing kit archive: {source_name}")
    shutil.copyfile(source, stage / name)
    with tarfile.open(stage / name, "r:gz") as archive:
        if json.load(read_member(archive, f"{source_root}/build-info.json")) != expected_build:
            raise SystemExit(f"build-info.json does not match signing inputs: {source_name}")
        if read_member(archive, f"{source_root}/release-keys/{key_id}.pem").read() != (stage / "pin.pem").read_bytes():
            raise SystemExit(f"public pin does not match signing inputs: {source_name}")
        if sha256(read_member(archive, f"{source_root}/formalys-web")) != binary_hash:
            raise SystemExit(f"bundled binary does not match release binary: {source_name}")
        if not test_build:
            archive.getmember(f"{source_root}/formalys-runner.py")
    payload.append(name)

def entry(name):
    path = stage / name
    with path.open("rb") as stream:
        return {"name": name, "size": path.stat().st_size, "sha256": sha256(stream)}

entries = [entry(name) for name in payload]
sidecars = []
for asset in entries[1:]:
    sidecar = asset["name"] + ".sha256"
    checksum = f'{asset["sha256"]}  {asset["name"]}\n'
    if not test_build and (dist / sidecar).read_bytes() != checksum.encode("ascii"):
        raise SystemExit(f"checksum does not match kit archive: {sidecar}")
    (stage / sidecar).write_text(checksum, encoding="ascii")
    sidecars.append(entry(sidecar))

with (stage / "SHA256SUMS").open("w", encoding="ascii") as checksums:
    for asset in entries + sidecars:
        checksums.write(f'{asset["sha256"]}  {asset["name"]}\n')

manifest = {
    "format": 1,
    "project": "formalys",
    "tag": f"v{version}",
    "version": version,
    "commit": commit,
    "target": "x86_64-unknown-linux-musl",
    "key_id": key_id,
    "min_runner": "1.0.0",
    "schema": {"input_min": 11, "input_max": 11, "output": 11},
    "notes": "SQLite schema is version 11. A 0.32 runner refuses this release.",
    "files": entries + sidecars + [entry("SHA256SUMS")],
    "oci": {"repository": "ghcr.io/emu479p01/formalys", "digest": digest} if digest else None,
}
(stage / "manifest.json").write_bytes(json.dumps(manifest, separators=(",", ":")).encode("utf-8"))
PY

openssl pkeyutl -sign -rawin -inkey "$private_key" -in "$stage/manifest.json" -out "$stage/manifest.sig"
[[ $(stat -c %s -- "$stage/manifest.sig") == 64 ]] || die "signature is not raw Ed25519"
openssl pkeyutl -verify -rawin -pubin -inkey "$stage/pin.pem" \
  -in "$stage/manifest.json" -sigfile "$stage/manifest.sig"

chmod 0644 "$stage/manifest.json" "$stage/manifest.sig"
chmod 0755 "$stage/$binary"
tar --format=ustar --mtime=@0 --owner=0 --group=0 --numeric-owner -C "$stage" \
  -cf - manifest.json manifest.sig "$binary" | gzip -n -9 > "$stage/$bundle"
[[ $(stat -c %s -- "$stage/$bundle") -le 83886080 ]] || die "offline bundle exceeds the runner size limit"

if [[ -n $test_key ]]; then
  for fixture in "$stage"/formalys-{home,compose}-*.tar.gz{,.sha256}; do
    name=${fixture##*/}
    if [[ -e $dist/$name || -L $dist/$name ]]; then
      [[ -f $dist/$name && ! -L $dist/$name ]] && cmp -s "$fixture" "$dist/$name" \
        || die "canonical test fixture destination differs: $name"
    fi
  done
  mv -f -- "$stage"/formalys-{home,compose}-*.tar.gz{,.sha256} "$dist/"
fi
mv -f -- "$stage/SHA256SUMS" "$stage/manifest.json" "$stage/manifest.sig" "$stage/$bundle" "$dist/"
echo "Signed v$version with public key $id"
