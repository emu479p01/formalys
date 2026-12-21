#!/usr/bin/env bash
# Usage: scripts/package-home.sh BINARY VERSION OUTPUT_DIR [--test-key PUB.pem]
# The Compose packager shares the archive assembly and release metadata below.
set -euo pipefail
export LC_ALL=C

die() {
  echo "package-${kit}: $*" >&2
  exit 1
}

package_kit() {
  if [[ -n ${FORMALYS_BUILD_VERSION+x} ]]; then
    die "refusing to run while FORMALYS_BUILD_VERSION is set"
  fi
  if [[ -n ${FORMALYS_BUILD_SCHEMA+x} ]]; then
    die "refusing to run while FORMALYS_BUILD_SCHEMA is set"
  fi
  local component='(0|[1-9][0-9]{0,8})'
  local test_key='' suffix='' binary version out_dir repo pkg name archive
  local commit runner pin pem hash id relative listed expected
  local -a pins=() members=()
  if [[ $# -eq 5 && $4 == --test-key && -n $5 ]]; then
    test_key=$5
    suffix=-test
    set -- "$1" "$2" "$3"
  fi
  if [[ $# -ne 3 ]]; then
    echo "usage: $0 BINARY VERSION OUTPUT_DIR [--test-key PUB.pem]" >&2
    exit 2
  fi
  binary=$1
  version=$2
  [[ $version =~ ^$component\.$component\.$component$ ]] || die "VERSION must be stable X.Y.Z"
  [[ -f $binary && -x $binary ]] || die "BINARY must be an executable file"
  local about
  about=$("$binary" --about 2>/dev/null) || die "BINARY does not support --about"
  python3 -I -c 'import json,sys; d=json.loads(sys.argv[1]); sys.exit(0 if d.get("version")==sys.argv[2] else 1)' "$about" "$version" \
    || die "BINARY reports a different version than $version"
  if [[ $kit == compose ]]; then
    local info
    info=$(file -bL -- "$binary")
    [[ $info == ELF\ 64-bit*x86-64* && ( $info == *statically\ linked* || $info == *static-pie\ linked* ) ]] \
      || die "BINARY must be a static Linux x86-64 executable"
  fi

  repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
  commit=$(git -C "$repo" rev-parse --verify HEAD)
  name="formalys-${kit}-${version}-linux-x86_64${suffix}"
  archive="$name.tar.gz"
  mkdir -p -- "$3"
  out_dir=$(cd -- "$3" && pwd)
  stage=$(mktemp -d)
  trap 'rm -rf -- "$stage"' EXIT

  pkg="$stage/$name"
  install -d -m 0755 -- "$pkg" "$pkg/release-keys"
  install -m 0755 -- "$binary" "$pkg/formalys-web"
  install -m 0755 -- "$repo/deploy/home/formalys-home" "$pkg/formalys-home"
  install -m 0644 -- "$repo/LICENSE" "$pkg/LICENSE"
  install -m 0644 -- "$repo/deploy/$kit/README.md" "$pkg/README.md"
  members=(LICENSE README.md formalys-home formalys-web build-info.json release-keys/)
  if [[ $kit == compose ]]; then
    for relative in compose.yaml Dockerfile .dockerignore .env.example; do
      install -m 0644 -- "$repo/deploy/compose/$relative" "$pkg/$relative"
      members+=("$relative")
    done
    install -m 0755 -- "$repo/deploy/compose/entrypoint.sh" "$pkg/entrypoint.sh"
    members+=(entrypoint.sh)
  fi

  runner="$repo/deploy/home/formalys-runner.py"
  if [[ -f $runner ]]; then
    install -m 0755 -- "$runner" "$pkg/formalys-runner.py"
    members+=(formalys-runner.py)
  else
    echo "package-${kit}: deploy/home/formalys-runner.py is absent; this kit omits the update runner" >&2
  fi

  if [[ -n $test_key ]]; then
    pins=("$test_key")
  else
    while IFS= read -r -d '' relative; do
      pins+=("$repo/$relative")
    done < <(git -C "$repo" ls-files -z -- 'deploy/home/release-keys/*.pem')
  fi
  (( ${#pins[@]} > 0 )) || die "no tracked release public keys"
  for pin in "${pins[@]}"; do
    # Emit only public SPKI, even if the supplied file has trailing data.
    openssl pkey -pubin -in "$pin" -outform DER -out "$stage/key.der"
    [[ $(stat -c %s -- "$stage/key.der") == 44 &&
       $(od -An -tx1 -N12 "$stage/key.der" | tr -d ' \n') == 302a300506032b6570032100 ]] \
      || die "release key must be an Ed25519 public key"
    hash=$(sha256sum < "$stage/key.der")
    hash=${hash%% *}
    id=${hash:0:16}
    pem="$id.pem"
    [[ -n $test_key || ${pin##*/} == "$pem" ]] || die "public pin filename must match its key ID"
    openssl pkey -pubin -inform DER -in "$stage/key.der" -pubout -out "$pkg/release-keys/$pem"
    chmod 0644 "$pkg/release-keys/$pem"
    members+=("release-keys/$pem")
  done

  if [[ -n $test_key ]]; then
    printf '{"version":"%s","commit":"%s","test-build":true,"test-keys":{"%s":"%s"}}\n' \
      "$version" "$commit" "$id" "$hash" > "$pkg/build-info.json"
  else
    printf '{"version":"%s","commit":"%s","test-build":false}\n' \
      "$version" "$commit" > "$pkg/build-info.json"
  fi
  chmod 0644 "$pkg/build-info.json"

  tar --sort=name --owner=0 --group=0 --numeric-owner \
    "--mtime=@${SOURCE_DATE_EPOCH:-0}" -C "$stage" -cf - "$name" \
    | gzip -n -9 > "$stage/$archive"

  expected=$({ printf '%s/\n' "$name"; printf "$name/%s\n" "${members[@]}"; } | sort)
  listed=$(tar -tzf "$stage/$archive" | sort)
  [[ $listed == "$expected" ]] || die "archive contents differ from the kit file list"

  (cd -- "$stage" && sha256sum -- "$archive") > "$stage/$archive.sha256"
  mv -f -- "$stage/$archive" "$out_dir/$archive"
  mv -f -- "$stage/$archive.sha256" "$out_dir/$archive.sha256"
  (cd -- "$out_dir" && sha256sum -c --quiet -- "$archive.sha256")
  echo "PACKAGE $out_dir/$archive"
  echo "SHA256  $out_dir/$archive.sha256"

  rm -rf -- "$stage"
  trap - EXIT
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
  kit=home
  package_kit "$@"
fi
