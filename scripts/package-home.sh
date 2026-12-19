#!/usr/bin/env bash
# Package a supplied formalys-web binary with the Home Server launcher into a
# versioned Linux archive and an adjacent SHA-256 file.
#
# The archive holds exactly four files, all taken from the supplied binary and
# the repository: formalys-web, formalys-home (deploy/home), README.md
# (deploy/home) and LICENSE (repository root). It never includes state,
# databases, keys, certificates or other private files.
#
# Usage: scripts/package-home.sh BINARY VERSION OUTPUT_DIR
#   BINARY      path to the built formalys-web executable
#   VERSION     X.Y.Z, used in the archive and folder names
#   OUTPUT_DIR  created if missing; receives the .tar.gz and .tar.gz.sha256
set -euo pipefail
export LC_ALL=C

usage() {
  echo "usage: $0 BINARY VERSION OUTPUT_DIR" >&2
  exit 2
}

die() {
  echo "package-home: $*" >&2
  exit 1
}

[[ $# -eq 3 ]] || usage
binary=$1
version=$2
out_arg=$3

[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "VERSION must look like X.Y.Z"
[[ -f $binary && -x $binary ]] || die "BINARY must be an executable file"

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo=$(cd -- "$script_dir/.." && pwd)
launcher="$repo/deploy/home/formalys-home"
readme="$repo/deploy/home/README.md"
license="$repo/LICENSE"
[[ -f $launcher ]] || die "missing deploy/home/formalys-home"
[[ -f $readme ]] || die "missing deploy/home/README.md"
[[ -f $license ]] || die "missing LICENSE"

name="formalys-home-${version}-linux-x86_64"
archive="$name.tar.gz"

mkdir -p -- "$out_arg"
out_dir=$(cd -- "$out_arg" && pwd)

stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT

pkg="$stage/$name"
mkdir -- "$pkg"
cp -L -- "$binary" "$pkg/formalys-web"
cp -L -- "$launcher" "$pkg/formalys-home"
cp -L -- "$readme" "$pkg/README.md"
cp -L -- "$license" "$pkg/LICENSE"
chmod 0755 "$pkg/formalys-web" "$pkg/formalys-home"
chmod 0644 "$pkg/README.md" "$pkg/LICENSE"

# Deterministic archive: sorted names, root ownership, fixed mtime, no gzip name.
tar --sort=name --owner=0 --group=0 --numeric-owner \
  "--mtime=@${SOURCE_DATE_EPOCH:-0}" -C "$stage" -cf - "$name" \
  | gzip -n -9 > "$stage/$archive"

# Check the archive holds exactly the expected entries before publishing it.
expected=$(printf '%s\n' "$name/" "$name/LICENSE" "$name/README.md" "$name/formalys-home" "$name/formalys-web" | sort)
listed=$(tar -tzf "$stage/$archive" | sort)
[[ $listed == "$expected" ]] || die "archive contents are not the expected four files"

(cd -- "$stage" && sha256sum -- "$archive") > "$stage/$archive.sha256"

mv -f -- "$stage/$archive" "$out_dir/$archive"
mv -f -- "$stage/$archive.sha256" "$out_dir/$archive.sha256"

(cd -- "$out_dir" && sha256sum -c --quiet -- "$archive.sha256") \
  || die "checksum verification failed after writing"

echo "PACKAGE $out_dir/$archive"
echo "SHA256  $out_dir/$archive.sha256"
