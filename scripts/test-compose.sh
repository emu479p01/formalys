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
cleanup() { rm -rf -- "$work"; }
trap cleanup EXIT

mkdir -- "$work/extract"
tar -xzf "$archive_dir/$base" -C "$work/extract"
pkg="$work/extract/$name"
for f in compose.yaml Dockerfile entrypoint.sh formalys-home formalys-web formalys-runner.py .env.example; do
  [[ -e $pkg/$f ]] || p2_die "kit missing $f"
done
grep -q 'FORMALYS_INSTANCE:?' "$pkg/compose.yaml" || p2_die "compose still has a default instance"
grep -q 'alice' "$pkg/compose.yaml" && p2_die "compose mentions alice"
p2_pass "static kit layout"

kind=$(p2_maybe_fake "$pkg/formalys-web" "$repo")
echo "binary: $kind"
if [[ $kind == fake ]]; then
  echo "NOTE: Compose instance commands were tested with the fake binary in tests/deploy"
fi

# Simulate a Compose volume as a temporary directory. Do not start Docker.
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
export FORMALYS_SIGNIN_MODE=local
export FORMALYS_OWNER_EMAIL=owner@example.test
password_file="$work/owner-password-test"
printf 'owner-password-test\n' >"$password_file"
chmod 600 "$password_file"
export FORMALYS_PASSWORD_FILE="$password_file"

# 0.32 volume refusal names the volume and leaves bytes unchanged.
printf 'legacy' >"$FORMALYS_HOME/formalys.db"
before=$(sha256sum "$FORMALYS_HOME/formalys.db")
if (cd -- "$pkg" && ./entrypoint.sh serve) >"$work/legacy.out" 2>"$work/legacy.err"; then
  p2_die "0.32 volume was accepted"
fi
grep -F -q "$volume" "$work/legacy.err" || p2_die "refusal did not name the volume"
[[ $(sha256sum "$FORMALYS_HOME/formalys.db") == "$before" ]] || p2_die "0.32 volume changed"
p2_pass "0.32 volume refused before write"
rm -f -- "$FORMALYS_HOME/formalys.db"

# Fresh unattended init through the same launcher Compose uses.
(cd -- "$pkg" && ./formalys-home init --unattended \
  --instance "$FORMALYS_INSTANCE" --env "$FORMALYS_ENV" --origin "$FORMALYS_ORIGIN" \
  --owner-email "$FORMALYS_OWNER_EMAIL" --mode local --password-file "$password_file") >/dev/null
[[ -f $FORMALYS_HOME/instance.json && -f $FORMALYS_HOME/web.db ]] || p2_die "compose init did not publish ready state"
[[ ! -e $FORMALYS_HOME/alice-designer.key ]] || p2_die "compose issued an access key"
p2_no_demo "$FORMALYS_HOME/web.db" >/dev/null
p2_pass "compose-layout fresh init"

(cd -- "$pkg" && ./formalys-home start) >/dev/null
(cd -- "$pkg" && ./formalys-home status) >/dev/null
(cd -- "$pkg" && ./formalys-home stop) >/dev/null
(cd -- "$pkg" && ./formalys-home backup) >/dev/null
p2_pass "compose-layout start, backup and stop"

echo "test-compose: ok (live Docker was not used)"
