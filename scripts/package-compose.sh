#!/usr/bin/env bash
# Package a static Linux x86-64 formalys-web binary with the Docker Compose
# kit into a versioned archive and an adjacent SHA-256 file.
#
# The archive holds exactly nine files in one flat folder: compose.yaml,
# Dockerfile, .dockerignore, .env.example, entrypoint.sh and README.md from
# deploy/compose/, LICENSE (repository root), formalys-home (deploy/home) and
# the supplied formalys-web binary. It never includes state, databases, keys,
# certificates, a real .env file or other private files.
#
# Usage: scripts/package-compose.sh BINARY VERSION OUTPUT_DIR
#   BINARY      path to the built static formalys-web executable (Linux x86-64)
#   VERSION     X.Y.Z, used in the archive and folder names
#   OUTPUT_DIR  created if missing; receives the .tar.gz and .tar.gz.sha256
set -euo pipefail
export LC_ALL=C

usage() {
  echo "usage: $0 BINARY VERSION OUTPUT_DIR" >&2
  exit 2
}

die() {
  echo "package-compose: $*" >&2
  exit 1
}

require_static_linux_x86_64_binary() {
  local bin=$1
  command -v file >/dev/null 2>&1 || die "file(1) is required to verify BINARY"
  local info
  info=$(file -bL -- "$bin") || die "could not inspect BINARY"
  [[ $info == ELF\ 64-bit* ]] || die "BINARY must be a 64-bit ELF executable"
  [[ $info == *x86-64* ]] || die "BINARY must be Linux x86-64"
  [[ $info == *statically\ linked* || $info == *static-pie\ linked* ]] || die "BINARY must be statically linked"
}

[[ $# -eq 3 ]] || usage
binary=$1
version=$2
out_arg=$3

[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "VERSION must look like X.Y.Z"
[[ -f $binary && -x $binary ]] || die "BINARY must be an executable file"
require_static_linux_x86_64_binary "$binary"

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo=$(cd -- "$script_dir/.." && pwd)
compose_dir="$repo/deploy/compose"
launcher="$repo/deploy/home/formalys-home"

compose_yaml="$compose_dir/compose.yaml"
dockerfile="$compose_dir/Dockerfile"
dockerignore="$compose_dir/.dockerignore"
entrypoint="$compose_dir/entrypoint.sh"
env_example="$compose_dir/.env.example"
readme="$compose_dir/README.md"
license="$repo/LICENSE"

for path in "$compose_yaml" "$dockerfile" "$dockerignore" "$entrypoint" "$env_example" "$readme" "$license" "$launcher"; do
  [[ -f $path ]] || die "missing required file: $path"
done

name="formalys-compose-${version}-linux-x86_64"
archive="$name.tar.gz"

mkdir -p -- "$out_arg"
out_dir=$(cd -- "$out_arg" && pwd)

stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT

pkg="$stage/$name"
mkdir -- "$pkg"
cp -L -- "$compose_yaml" "$pkg/compose.yaml"
cp -L -- "$dockerfile" "$pkg/Dockerfile"
cp -L -- "$dockerignore" "$pkg/.dockerignore"
cp -L -- "$entrypoint" "$pkg/entrypoint.sh"
cp -L -- "$env_example" "$pkg/.env.example"
cp -L -- "$readme" "$pkg/README.md"
cp -L -- "$license" "$pkg/LICENSE"
cp -L -- "$launcher" "$pkg/formalys-home"
cp -L -- "$binary" "$pkg/formalys-web"
chmod 0755 "$pkg/formalys-web" "$pkg/formalys-home" "$pkg/entrypoint.sh"
chmod 0644 "$pkg/compose.yaml" "$pkg/Dockerfile" "$pkg/.dockerignore" "$pkg/.env.example" "$pkg/README.md" "$pkg/LICENSE"

# Deterministic archive: sorted names, root ownership, fixed mtime, no gzip name.
tar --sort=name --owner=0 --group=0 --numeric-owner \
  "--mtime=@${SOURCE_DATE_EPOCH:-0}" -C "$stage" -cf - "$name" \
  | gzip -n -9 > "$stage/$archive"

expected=$(printf '%s\n' \
  "$name/" \
  "$name/.dockerignore" \
  "$name/.env.example" \
  "$name/Dockerfile" \
  "$name/LICENSE" \
  "$name/README.md" \
  "$name/compose.yaml" \
  "$name/entrypoint.sh" \
  "$name/formalys-home" \
  "$name/formalys-web" | sort)
listed=$(tar -tzf "$stage/$archive" | sort)
[[ $listed == "$expected" ]] || die "archive contents are not the expected nine files"

(cd -- "$stage" && sha256sum -- "$archive") > "$stage/$archive.sha256"

mv -f -- "$stage/$archive" "$out_dir/$archive"
mv -f -- "$stage/$archive.sha256" "$out_dir/$archive.sha256"

(cd -- "$out_dir" && sha256sum -c --quiet -- "$archive.sha256") \
  || die "checksum verification failed after writing"

echo "PACKAGE $out_dir/$archive"
echo "SHA256  $out_dir/$archive.sha256"