#!/usr/bin/env bash
# Offline backup verify and recover for a 1.0 Home state.
# Usage: scripts/test-recovery.sh BINARY
set -euo pipefail
export LC_ALL=C
P2_NAME=test-recovery
[[ $# -eq 1 ]] || { echo "usage: $0 BINARY" >&2; exit 2; }
binary_arg=$1
[[ -f $binary_arg && -x $binary_arg ]] || { echo "test-recovery: BINARY must be executable" >&2; exit 1; }

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo=$(cd -- "$script_dir/.." && pwd)
# shellcheck source=test-home-common.sh
source "$script_dir/test-home-common.sh"

umask 077
work=$(mktemp -d /tmp/formalys-recovery-test.XXXXXX)
chmod 700 "$work"
cleanup() { rm -rf -- "$work"; }
trap cleanup EXIT

pkg="$work/kit-test"
mkdir -- "$pkg"
install -m 0755 "$repo/deploy/home/formalys-home" "$pkg/formalys-home"
install -m 0755 "$binary_arg" "$pkg/formalys-web"
install -m 0755 "$repo/deploy/home/formalys-runner.py" "$pkg/formalys-runner.py"
kind=$(p2_maybe_fake "$pkg/formalys-web" "$repo")
echo "binary: $kind"
if [[ $kind == fake ]]; then
  echo "NOTE: recovery was tested with the fake binary in tests/deploy"
fi

export HOME="$work/home-test"
mkdir -p -- "$HOME"
export FORMALYS_HOME="$work/state-test"
port=$(p2_free_port)
export FORMALYS_ORIGIN="https://formalys.test:${port}"
export FORMALYS_LISTEN="127.0.0.1:${port}"
password_file="$work/owner-password-test"
printf 'owner-password-test\n' >"$password_file"
chmod 600 "$password_file"

"$pkg/formalys-home" init --unattended \
  --instance test --env DEV --origin "$FORMALYS_ORIGIN" \
  --owner-email owner@example.test --mode local --password-file "$password_file" >/dev/null

# Put a synthetic file in the backup set.
printf 'payload-test' >"$FORMALYS_HOME/files/note-test"
chmod 600 "$FORMALYS_HOME/files/note-test"
live_before=$(sha256sum "$FORMALYS_HOME/web.db")
"$pkg/formalys-home" backup >"$work/backup.out"
backup=$(awk '/^backup:/{print $2}' "$work/backup.out")
name=$(basename -- "$backup")
[[ -f $backup/files/note-test ]] || p2_die "backup omitted files/"
[[ ! -e $backup/encryption.key ]] || p2_die "backup contained the encryption key"
p2_pass "backup set includes files and key ID only"

"$pkg/formalys-home" verify-backup "$name" >/dev/null
p2_pass "verify-backup"

# Tamper checksum.
cp -- "$backup/web.db" "$work/web.db.bak"
printf 'x' >>"$backup/web.db"
if "$pkg/formalys-home" verify-backup "$name" >"$work/bad.out" 2>"$work/bad.err"; then
  p2_die "tampered backup verified"
fi
cp -- "$work/web.db.bak" "$backup/web.db"
chmod 600 "$backup/web.db"
p2_pass "tampered backup refused"

# Missing live key fails verify.
mv -- "$FORMALYS_HOME/encryption.key" "$work/encryption.key.saved"
if "$pkg/formalys-home" verify-backup "$name" >"$work/nokey.out" 2>"$work/nokey.err"; then
  p2_die "verify succeeded without the encryption key"
fi
mv -- "$work/encryption.key.saved" "$FORMALYS_HOME/encryption.key"
p2_pass "missing key refused"

"$pkg/formalys-home" recover "$name" >/dev/null
[[ -f $FORMALYS_HOME/recovered/$name/web.db ]] || p2_die "recover did not publish a copy"
[[ $(sha256sum "$FORMALYS_HOME/web.db") == "$live_before" ]] || p2_die "recover changed the live database"
p2_pass "recover leaves live database unchanged"

# alice-designer.key is not required.
[[ ! -e $FORMALYS_HOME/alice-designer.key ]] || p2_die "designer key exists"
p2_pass "no alice-designer.key"

echo "test-recovery: ok"
