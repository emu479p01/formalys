#!/usr/bin/env bash
# Offline backup verify and recover for a 1.0 Home state, including archived
# documents and encrypted fields (backup set format 2 and format 1).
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
started=0
pkg=""
cleanup() {
  if (( started )) && [[ -n $pkg ]]; then
    (cd -- "$pkg" && ./formalys-home stop) >/dev/null 2>&1 || true
  fi
  rm -rf -- "$work"
}
trap cleanup EXIT

limited_email="bob.limited@example.test"
limited_password="limited-password-test"

# A second account made through the real invite flow. It is not an owner, so
# /api/me reports no invite capability and owner-only routes refuse it. This
# branch has no app records or roles yet, so the test cannot check those.
# Prints the account ID from /api/me.
check_limited_account() {
  local cookies=$1 cacert=$2 label=$3 code id
  code=$(p2_curl "$FORMALYS_ORIGIN" "$cacert" -b "$cookies" -o "$work/limited-me.json" -w '%{http_code}' \
    "$FORMALYS_ORIGIN/api/me")
  [[ $code == 200 ]] || p2_die "$label: limited account session failed ($code)"
  id=$(python3 - "$work/limited-me.json" "$limited_email" <<'PY' || p2_die "$label: limited account has the wrong access"
import json, sys
me = json.load(open(sys.argv[1]))
assert me["email"] == sys.argv[2]
assert me["isMasterAdmin"] is False
granted = {name for name, value in me["capabilities"].items() if value}
assert granted == {"changePassword"}, granted
print(me["id"])
PY
) || exit 1
  code=$(p2_curl "$FORMALYS_ORIGIN" "$cacert" -b "$cookies" -o /dev/null -w '%{http_code}' \
    -H 'Content-Type: application/json' -H "Origin: $FORMALYS_ORIGIN" \
    --data '{"email":"carol.other@example.test"}' "$FORMALYS_ORIGIN/api/invites")
  [[ $code == 403 ]] || p2_die "$label: limited account could invite someone ($code)"
  printf '%s\n' "$id"
}

# api CACERT COOKIES METHOD PATH EXPECTED [JSON]: the reply is left in $work/api.json.
api() {
  local cacert=$1 cookies=$2 method=$3 path=$4 expected=$5 body=${6:-} code
  local -a args=(-b "$cookies" -X "$method" -H "Origin: $FORMALYS_ORIGIN" -o "$work/api.json" -w '%{http_code}')
  [[ -z $body ]] || args+=(-H 'Content-Type: application/json' --data "$body")
  code=$(p2_curl "$FORMALYS_ORIGIN" "$cacert" "${args[@]}" "$FORMALYS_ORIGIN$path")
  [[ $code == "$expected" ]] || p2_die "$method $path answered $code, expected $expected: $(head -c 400 "$work/api.json")"
}

# json EXPRESSION: evaluate a Python expression over the last reply, named d.
json() {
  python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(eval(sys.argv[2]))' "$work/api.json" "$1"
}

# One encrypted field and one archived document with an attachment, made through
# the running product.
secret_value="field-secret-test-4471"
seed_protected_data() {
  local ca=$FORMALYS_HOME/tls/ca.crt jar=$work/old-cookies artifact order_id customer_id
  local base='"app":"sales","model":"Custom","layer":"CUS"'
  for artifact in \
    '{"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}' \
    "{\"kind\":\"table\",\"name\":\"SALES_Customer\",$base,\"fields\":[{\"name\":\"name\",\"type\":\"string\"},{\"name\":\"secret\",\"type\":\"string\",\"encrypted\":true}]}" \
    "{\"kind\":\"table\",\"name\":\"SALES_Order\",$base,\"titleField\":\"code\",\"fields\":[{\"name\":\"code\",\"type\":\"string\",\"mandatory\":true},{\"name\":\"orderDate\",\"type\":\"date\"}]}" \
    "{\"kind\":\"dataEntity\",\"name\":\"SALES_OrderEntity\",$base,\"rootTable\":\"SALES_Order\",\"businessKey\":[\"code\"],\"fields\":[\"code\",\"orderDate\"],\"archiveEligible\":true,\"businessDateField\":\"orderDate\"}"
  do
    api "$ca" "$jar" POST /api/designer/artifacts 201 "$artifact"
  done
  api "$ca" "$jar" POST /api/data/SALES_Customer 201 "{\"name\":\"Acme\",\"secret\":\"$secret_value\"}"
  customer_id=$(json 'd["id"]')
  printf '%s\n' "$customer_id" >"$work/customer-id"
  api "$ca" "$jar" POST /api/data/SALES_Order 201 '{"code":"OLD-1","orderDate":"2000-01-01"}'
  order_id=$(json 'd["id"]')
  printf 'archived attachment' >"$work/attachment.txt"
  local code
  code=$(p2_curl "$FORMALYS_ORIGIN" "$ca" -b "$jar" -o "$work/api.json" -w '%{http_code}' \
    -H "Origin: $FORMALYS_ORIGIN" -F "file=@$work/attachment.txt;type=text/plain" \
    "$FORMALYS_ORIGIN/api/attachments/SALES_Order/$order_id/file")
  [[ $code == 201 ]] || p2_die "attachment upload failed ($code)"
  api "$ca" "$jar" PUT /api/system/archive/policies/SALES_OrderEntity 200 '{"ageDays":0}'
  api "$ca" "$jar" POST /api/system/archive/SALES_OrderEntity/run 200
  api "$ca" "$jar" GET /api/system/archive/documents 200
  json '(d.get("documents") or d.get("items"))[0]["archiveId"]' >"$work/archive-id"
  api "$ca" "$jar" GET /api/data/SALES_Order 200
  [[ $(json 'd["total"]') == 0 ]] || p2_die "the order was not archived"
}

# The stored value decrypts with the field key file of STATE. AES-GCM encrypts in
# counter mode starting at block 2, which the openssl command can undo.
field_decrypts() {
  local state=$1 iv body
  [[ -f $state/field-encryption.key ]] || return 1
  read -r iv body < <(python3 - "$state/web.db" "$(<"$work/customer-id")" "$work/field-body" <<'PY'
import base64, sqlite3, sys
db = sqlite3.connect("file:%s?mode=ro" % sys.argv[1], uri=True)
_, iv, _, body = db.execute("SELECT secret FROM SALES_Customer WHERE id=?", (sys.argv[2],)).fetchone()[0].split(":")
open(sys.argv[3], "wb").write(base64.b64decode(body))
print(base64.b64decode(iv).hex() + "00000002", sys.argv[3])
PY
)
  [[ $(openssl enc -d -aes-256-ctr -K "$(<"$state/field-encryption.key")" -iv "$iv" -in "$body") == "$secret_value" ]]
}

# Both must be readable on the running instance. Every loss is reported.
check_protected_data() {
  local label=$1 ca=$2 jar=$3 state=$4 lost=0 code archive
  archive=$(<"$work/archive-id")
  code=$(p2_curl "$FORMALYS_ORIGIN" "$ca" -b "$jar" -o "$work/api.json" -w '%{http_code}' \
    "$FORMALYS_ORIGIN/api/system/archive/documents/$archive")
  if [[ $code != 200 ]] || [[ $(json 'd["header"]["code"]') != OLD-1 ]]; then
    echo "test-recovery: LOST $label: the archived document cannot be read ($code)" >&2
    lost=1
  fi
  # The server opens the field key for every record read.
  code=$(p2_curl "$FORMALYS_ORIGIN" "$ca" -b "$jar" -o "$work/api.json" -w '%{http_code}' \
    "$FORMALYS_ORIGIN/api/data/SALES_Customer/$(<"$work/customer-id")")
  if [[ $code != 200 ]] || ! field_decrypts "$state"; then
    echo "test-recovery: LOST $label: the encrypted field cannot be read ($code)" >&2
    lost=1
  fi
  (( ! lost )) || p2_die "$label: protected data did not survive"
  p2_pass "$label: the archived document and the encrypted field are readable"
}

# make_format1 SET: turn a format 2 set into what a 1.2 kit wrote.
make_format1() {
  python3 - "$1" <<'PY'
import json, shutil, sys
from pathlib import Path
root = Path(sys.argv[1])
shutil.rmtree(root / "archive")
shutil.rmtree(root / "fonts")
manifest = json.loads((root / "manifest.json").read_text())
manifest["format"] = 1
del manifest["field_key_id"]
manifest["files"] = [e for e in manifest["files"] if not e["path"].startswith(("archive/", "fonts/"))]
(root / "manifest.json").write_text(json.dumps(manifest, separators=(",", ":"), sort_keys=True) + "\n")
PY
}

# no_field_key TEXT_FILE...: the key in $field_hex must not appear in any of them.
no_field_key() {
  p2_secret_scan "$field_hex" "$@"
}

pkg="$work/kit-test"
mkdir -- "$pkg"
install -m 0755 "$repo/deploy/home/formalys-home" "$pkg/formalys-home"
install -m 0755 "$binary_arg" "$pkg/formalys-web"
install -m 0755 "$repo/deploy/home/formalys-runner.py" "$pkg/formalys-runner.py"
p2_require_real "$pkg/formalys-web"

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
  --owner-email alice.owner@example.test --password-file "$password_file" >/dev/null
p2_no_demo "$FORMALYS_HOME/web.db" >/dev/null

printf 'payload-test' >"$FORMALYS_HOME/files/note-test"
chmod 600 "$FORMALYS_HOME/files/note-test"
printf 'provider-secret-test\n' >"$FORMALYS_HOME/oidc-secret"
chmod 600 "$FORMALYS_HOME/oidc-secret"
printf 'private order note' | openssl enc -aes-256-cbc -pbkdf2 \
  -pass "file:$FORMALYS_HOME/encryption.key" -out "$work/encrypted-field"
"$pkg/formalys-home" start >/dev/null
started=1
code=$(p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" \
  -c "$work/old-cookies" -o /dev/null -w '%{http_code}' \
  -H 'Content-Type: application/json' -H "Origin: $FORMALYS_ORIGIN" \
  --data '{"email":"alice.owner@example.test","password":"owner-password-test"}' \
  "$FORMALYS_ORIGIN/api/login")
[[ $code == 200 ]] || p2_die "source owner sign-in failed"
code=$(p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" -b "$work/old-cookies" \
  -o "$work/owner-me.json" -w '%{http_code}' "$FORMALYS_ORIGIN/api/me")
[[ $code == 200 ]] || p2_die "source owner session failed ($code)"
python3 -c 'import json,sys; sys.exit(0 if json.load(open(sys.argv[1]))["capabilities"]["invite"] is True else 1)' \
  "$work/owner-me.json" || p2_die "owner does not have the invite capability"
code=$(p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" -b "$work/old-cookies" \
  -o "$work/invite.json" -w '%{http_code}' \
  -H 'Content-Type: application/json' -H "Origin: $FORMALYS_ORIGIN" \
  --data "{\"email\":\"$limited_email\"}" "$FORMALYS_ORIGIN/api/invites")
[[ $code == 200 ]] || p2_die "owner could not invite a second account ($code)"
invite_token=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["token"])' "$work/invite.json")
code=$(p2_curl "$FORMALYS_ORIGIN" "$FORMALYS_HOME/tls/ca.crt" -c "$work/limited-cookies" \
  -o /dev/null -w '%{http_code}' \
  -H 'Content-Type: application/json' -H "Origin: $FORMALYS_ORIGIN" \
  --data "$(python3 -c 'import json,sys; print(json.dumps({"token": sys.argv[1], "email": sys.argv[2], "password": sys.argv[3]}))' \
    "$invite_token" "$limited_email" "$limited_password")" \
  "$FORMALYS_ORIGIN/api/invites/accept")
[[ $code == 200 ]] || p2_die "invited account could not accept its invite ($code)"
source_limited_id=$(check_limited_account "$work/limited-cookies" "$FORMALYS_HOME/tls/ca.crt" "source")
p2_pass "owner invited a second account; it has limited access on the source"
seed_protected_data
check_protected_data source "$FORMALYS_HOME/tls/ca.crt" "$work/old-cookies" "$FORMALYS_HOME"
"$pkg/formalys-home" stop >/dev/null
started=0
python3 - "$FORMALYS_HOME/web.db" "$work/encrypted-field" <<'PY'
import sqlite3,sys
db=sqlite3.connect(sys.argv[1])
assert db.execute("SELECT count(*) FROM FW_Session").fetchone()[0] >= 1
db.execute("CREATE TABLE recovery_test_orders(id INTEGER PRIMARY KEY, note BLOB)")
db.execute("CREATE TABLE recovery_test_history(order_id INTEGER, status TEXT)")
with open(sys.argv[2], "rb") as note:
    db.execute("INSERT INTO recovery_test_orders VALUES (1, ?)", (note.read(),))
db.execute("INSERT INTO recovery_test_history VALUES (1, 'order placed')")
db.execute("UPDATE FW_AuthConfig SET oidc_enabled=1, oidc_issuer='https://idp.example.test', oidc_client_id='formalys-test'")
# An installed font, stored the way the server stores one (installing needs the internet).
import hashlib, json, os
font = b"recovery test font"
digest = hashlib.sha256(font).hexdigest()
fonts = os.path.join(os.path.dirname(sys.argv[1]), "fonts")
os.mkdir(fonts, 0o700)
with os.fdopen(os.open(os.path.join(fonts, digest + ".ttf"), os.O_WRONLY | os.O_CREAT, 0o600), "wb") as stream:
    stream.write(font)
db.execute("INSERT INTO FW_Font(family, json) VALUES('Test', ?)", (json.dumps({"variants": {"regular": digest}}),))
db.commit()
PY
font_file=$(basename -- "$FORMALYS_HOME"/fonts/*.ttf)
live_before=$(sha256sum "$FORMALYS_HOME/web.db")
"$pkg/formalys-home" backup >"$work/backup.out"
backup=$(awk '/^backup:/{print $2}' "$work/backup.out")
name=$(basename -- "$backup")
[[ -f $backup/files/note-test ]] || p2_die "backup omitted files/"
[[ -f $backup/fonts/$font_file ]] || p2_die "backup omitted fonts/"
[[ ! -e $backup/encryption.key ]] || p2_die "backup contained the encryption key"
grep -q provider_secret_files "$backup/manifest.json" || p2_die "manifest omitted provider secret exclusion"
[[ ! -e $backup/oidc-secret ]] || p2_die "backup contained a provider secret file"
p2_secret_scan "owner-password-test" "$backup/manifest.json" "$backup/web.db" "$work/backup.out"
p2_secret_scan "provider-secret-test" "$backup/manifest.json" "$backup/web.db" "$backup/config"
p2_pass "backup set includes files and key ID only"

field_hex=$(<"$FORMALYS_HOME/field-encryption.key")
python3 - "$backup" "$FORMALYS_HOME/web.db" <<'PY' || p2_die "the backup is not a complete format 2 set"
import json, sqlite3, sys
from pathlib import Path
root = Path(sys.argv[1])
text = (root / "manifest.json").read_text()
manifest = json.loads(text)
db = sqlite3.connect("file:%s?mode=ro" % sys.argv[2], uri=True)
assert manifest["format"] == 2
assert manifest["field_key_id"] == db.execute("SELECT key_id FROM FW_EncryptionKey WHERE id=1").fetchone()[0]
assert text == json.dumps(manifest, separators=(",", ":"), sort_keys=True) + "\n"
listed = {entry["path"] for entry in manifest["files"]}
document = db.execute("SELECT payloadPath FROM FW_ArchiveDocument").fetchone()[0]
assert "archive/" + document in listed
assert any(path.startswith("archive/blobs/") for path in listed)
assert not any(path.startswith("files/tmp/") or "encryption.key" in path for path in listed)
PY
no_field_key "$work/backup.out"
while IFS= read -r -d '' file_path; do
  no_field_key "$file_path"
done < <(find "$backup" -type f -print0)
p2_pass "format 2 set carries the archive and names the field key without holding it"

"$pkg/formalys-home" verify-backup "$name" >/dev/null
p2_pass "verify-backup accepts an owner email containing alice"

mv "$backup/config" "$work/config.saved"
if "$pkg/formalys-home" verify-backup "$name" >"$work/bad.out" 2>"$work/bad.err"; then
  p2_die "backup with no config verified"
fi
mv "$work/config.saved" "$backup/config"
printf 'unlisted attachment' >"$backup/files/unlisted"
if "$pkg/formalys-home" recover "$name" >"$work/bad.out" 2>"$work/bad.err"; then
  p2_die "backup with an unlisted attachment recovered"
fi
rm "$backup/files/unlisted"
chmod 644 "$backup/files/note-test"
if "$pkg/formalys-home" verify-backup "$name" >"$work/bad.out" 2>"$work/bad.err"; then
  p2_die "non-private attachment verified"
fi
chmod 600 "$backup/files/note-test"
p2_pass "incomplete, unlisted and non-private payloads refused"

cp -- "$backup/web.db" "$work/web.db.bak"
printf 'x' >>"$backup/web.db"
if "$pkg/formalys-home" verify-backup "$name" >"$work/bad.out" 2>"$work/bad.err"; then
  p2_die "tampered backup verified"
fi
cp -- "$work/web.db.bak" "$backup/web.db"
chmod 600 "$backup/web.db"
p2_pass "tampered backup refused"

mv -- "$FORMALYS_HOME/encryption.key" "$work/encryption.key.saved"
if "$pkg/formalys-home" verify-backup "$name" >"$work/nokey.out" 2>"$work/nokey.err"; then
  p2_die "verify succeeded without the encryption key"
fi
mv -- "$work/encryption.key.saved" "$FORMALYS_HOME/encryption.key"
p2_pass "missing key refused"

# Each negative copies the good backup, breaks one protection, and must fail
# verify-backup. Names follow the backup-name rule.
neg_index=0
expect_neg_refused() {
  local label=$1 neg
  neg_index=$((neg_index + 1))
  neg="formalys-20000101T00000${neg_index}Z"
  rm -rf -- "$FORMALYS_HOME/backups/$neg"
  cp -a -- "$backup" "$FORMALYS_HOME/backups/$neg"
  "${neg_mutate[@]}" "$FORMALYS_HOME/backups/$neg"
  if "$pkg/formalys-home" verify-backup "$neg" >"$work/neg.out" 2>&1; then
    p2_die "$label verified"
  fi
  rm -rf -- "$FORMALYS_HOME/backups/$neg"
}

neg_symlink() {
  rm -- "$1/files/note-test"
  ln -s -- "$work/outside-note" "$1/files/note-test"
  # Same bytes as the listed file, so only the symlink itself can cause a refusal.
  printf 'payload-test' >"$work/outside-note"
}
neg_hardlink() {
  ln -- "$1/config" "$work/outside-config"
}
neg_traversal() {
  python3 - "$1/manifest.json" <<'PY'
import json, sys
path = sys.argv[1]
manifest = json.load(open(path))
for entry in manifest["files"]:
    if entry["path"] == "files/note-test":
        entry["path"] = "../note-test"
json.dump(manifest, open(path, "w"), separators=(",", ":"), sort_keys=True)
PY
}
neg_identity() {
  python3 - "$1" <<'PY'
import hashlib, json, sys
from pathlib import Path
root = Path(sys.argv[1])
(root / "instance.json").write_text(json.dumps({"schema": 11, "instance": "other", "env": "DEV", "origin": "https://formalys.test:1"}))
manifest = json.loads((root / "manifest.json").read_text())
for entry in manifest["files"]:
    if entry["path"] == "instance.json":
        entry["sha256"] = hashlib.sha256((root / "instance.json").read_bytes()).hexdigest()
(root / "manifest.json").write_text(json.dumps(manifest, separators=(",", ":"), sort_keys=True))
PY
}
# The set stays consistent with its manifest, but the database still refers to the document.
neg_incomplete() {
  python3 - "$1" <<'PY'
import json, sys
from pathlib import Path
root = Path(sys.argv[1])
manifest = json.loads((root / "manifest.json").read_text())
gone = next(e for e in manifest["files"] if e["path"].startswith("archive/documents/"))
manifest["files"].remove(gone)
(root / gone["path"]).unlink()
(root / "manifest.json").write_text(json.dumps(manifest, separators=(",", ":"), sort_keys=True) + "\n")
PY
}
neg_mutate=(neg_incomplete); expect_neg_refused "backup without an archived document of its database"
# Removes the copy of the archived attachment under files/ or archive/blobs/ from a set.
drop_archived_blob() {
  python3 - "$2" "$1" <<'PY'
import json, sqlite3, sys
from pathlib import Path
root, top = Path(sys.argv[1]), sys.argv[2]
db = sqlite3.connect("file:%s?mode=ro" % (root / "web.db"), uri=True)
(sha,) = db.execute("SELECT sha256 FROM FW_ArchiveBlobRef").fetchone()
assert not db.execute("SELECT 1 FROM FW_Attachment WHERE sha256=?", (sha,)).fetchone()
path = "%s/%s/%s" % (top, sha[:2], sha)
manifest = json.loads((root / "manifest.json").read_text())
manifest["files"] = [e for e in manifest["files"] if e["path"] != path]
(root / path).unlink(missing_ok=True)
(root / "manifest.json").write_text(json.dumps(manifest, separators=(",", ":"), sort_keys=True) + "\n")
PY
}
neg_mutate=(drop_archived_blob archive/blobs); expect_neg_refused "backup without the archive copy of an archived attachment"
only_archive=formalys-20000102T000000Z
cp -a -- "$backup" "$FORMALYS_HOME/backups/$only_archive"
drop_archived_blob files "$FORMALYS_HOME/backups/$only_archive"
"$pkg/formalys-home" verify-backup "$only_archive" >/dev/null || p2_die "a set with only the archive copy was refused"
rm -rf -- "$FORMALYS_HOME/backups/$only_archive"
p2_pass "an archived attachment needs its archive copy and no files/ copy"
neg_mutate=(neg_symlink); expect_neg_refused "backup with a symlinked attachment"
neg_mutate=(neg_hardlink); expect_neg_refused "backup with a hardlinked config"
neg_mutate=(neg_traversal); expect_neg_refused "backup manifest with a ../ path"
neg_mutate=(neg_identity); expect_neg_refused "backup whose instance marker disagrees with its config"
p2_pass "symlinked, hardlinked, traversal and mismatched-identity backups refused"

mv -- "$FORMALYS_HOME/field-encryption.key" "$work/field.key.saved"
if "$pkg/formalys-home" verify-backup "$name" >"$work/nokey.out" 2>&1; then
  p2_die "verify succeeded without the field key"
fi
grep -q 'field-encryption.key is missing' "$work/nokey.out" || p2_die "verify did not name the missing field key"
head -c 32 /dev/urandom | od -An -tx1 -v | tr -d ' \n' >"$FORMALYS_HOME/field-encryption.key"
chmod 600 "$FORMALYS_HOME/field-encryption.key"
if "$pkg/formalys-home" verify-backup "$name" >"$work/nokey.out" 2>&1; then
  p2_die "verify succeeded with another field key"
fi
grep -q 'does not match' "$work/nokey.out" || p2_die "verify did not report the field key mismatch"
if "$pkg/formalys-home" key-export --file "$work/wrong-export" >"$work/nokey.out" 2>&1; then
  p2_die "key-export exported a field key the database does not record"
fi
[[ ! -e $work/wrong-export && ! -e $work/wrong-export.fields ]] || p2_die "refused key-export left a file"
cp -- "$work/field.key.saved" "$FORMALYS_HOME/field-encryption.key"
p2_pass "verify-backup and key-export refuse a missing or different field key"

legacy_name=formalys-20000102T000000Z
cp -a -- "$backup" "$FORMALYS_HOME/backups/$legacy_name"
make_format1 "$FORMALYS_HOME/backups/$legacy_name"
"$pkg/formalys-home" verify-backup "$legacy_name" >"$work/legacy.out" 2>&1 || p2_die "a format 1 set was refused"
grep -q 'WARNING: THIS BACKUP DOES NOT INCLUDE THE ARCHIVE' "$work/legacy.out" \
  || p2_die "a format 1 set with archived documents gave no warning"
grep -q 'WARNING: THIS BACKUP DOES NOT INCLUDE THE INSTALLED FONTS' "$work/legacy.out" \
  || p2_die "a format 1 set with installed fonts gave no warning"
"$pkg/formalys-home" recover "$legacy_name" >"$work/legacy.out" 2>&1 || p2_die "a format 1 set was not recovered"
grep -q '"format":1' "$FORMALYS_HOME/recovered/$legacy_name/manifest.json" \
  || p2_die "recover relabelled a format 1 set"
cp -a -- "$FORMALYS_HOME/backups/$legacy_name" "$work/legacy-set"
rm -rf -- "$FORMALYS_HOME/backups/$legacy_name"
p2_pass "format 1 set verifies and recovers with a warning about the archive"

"$pkg/formalys-home" recover "$name" >"$work/recover.out"
grep -q 'SSO is off after recovery' "$work/recover.out" || p2_die "recovery did not explain that SSO is off"
[[ -f $FORMALYS_HOME/recovered/$name/web.db ]] || p2_die "recover did not publish a copy"
[[ $(sha256sum "$FORMALYS_HOME/web.db") == "$live_before" ]] || p2_die "recover changed the live database"
python3 - "$FORMALYS_HOME/recovered/$name/web.db" <<'PY'
import sqlite3,sys
db=sqlite3.connect(sys.argv[1])
tables={r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
assert "FW_Session" in tables
assert db.execute("SELECT count(*) FROM FW_Session").fetchone()[0]==0
row=db.execute("SELECT access_enabled, oidc_enabled FROM FW_AuthConfig WHERE id=1").fetchone()
assert row==(0,0)
PY
p2_pass "recover leaves live database unchanged"

# Restore the original backup to a second machine directory using the supported commands.
machine_b="$work/machine-b-test"
source_state=$FORMALYS_HOME
"$pkg/formalys-home" key-export --file "$work/transfer-key" >"$work/export.out"
[[ $(stat -c '%a' "$work/transfer-key") == 600 ]] || p2_die "exported key is not 0600"
[[ $(stat -c '%a' "$work/transfer-key.fields") == 600 ]] || p2_die "exported field key is not 0600"
[[ $(<"$work/transfer-key.fields") == "$field_hex" ]] || p2_die "exported field key differs"
grep -q '\.fields' "$work/export.out" || p2_die "key-export did not mention the .fields file"
printf 'taken' >"$work/taken.fields"
if "$pkg/formalys-home" key-export --file "$work/taken" >>"$work/export.out" 2>&1; then
  p2_die "key-export overwrote a .fields file"
fi
[[ ! -e $work/taken && $(<"$work/taken.fields") == taken ]] || p2_die "refused key-export changed files"
"$pkg/formalys-home" key-export >>"$work/export.out"
grep -q '^field encryption key ID: [0-9a-f]\{16\}$' "$work/export.out" || p2_die "key-export did not print the field key ID"
no_field_key "$work/export.out"
p2_pass "key-export writes both keys privately and prints only IDs"
# A write that fails while the second file is flushed leaves neither file.
sed -n '/^recovery() {$/,/^PY$/p' "$pkg/formalys-home" | sed '1,2d;$d' >"$work/recovery.py"
mkdir -- "$work/export-fail"
if python3 -I - "$work/recovery.py" key-export "$work/export-fail/key" "$source_state" "$pkg/formalys-web" \
  >"$work/export-fail.out" 2>&1 <<'PY'
import os, runpy, sys
real = os.fsync
def fsync(fd):
    name = os.path.basename(os.readlink("/proc/self/fd/%d" % fd))
    if name == "key" or (name.startswith("key.") and not name.startswith("key.fields")):
        raise OSError(28, "No space left on device")
    real(fd)
os.fsync = fsync
sys.argv = sys.argv[1:]
runpy.run_path(sys.argv[0], run_name="__main__")
PY
then
  p2_die "key-export reported success on a full disk"
fi
[[ -z $(ls -A -- "$work/export-fail") ]] || p2_die "a failed key-export left files: $(ls -A -- "$work/export-fail")"
p2_pass "a failed key-export leaves no partial or temporary file"
export FORMALYS_HOME="$machine_b"
# Review finding 2: a wrong key can be replaced until restore starts. The key ID
# is printed (never the key) so the operator can compare it with the backup.
key_hex=$(od -An -tx1 -v "$work/transfer-key" | tr -d ' \n')
head -c 32 /dev/urandom >"$work/wrong-key"
chmod 600 "$work/wrong-key"
"$pkg/formalys-home" key-import "$work/wrong-key" >"$work/wrong-import.out"
grep -q '^encryption key ID: [0-9a-f]\{16\}$' "$work/wrong-import.out" || p2_die "key-import did not print a key ID"
! grep -qF "$key_hex" "$work/wrong-import.out" || p2_die "key-import printed the key"
[[ $(stat -c '%a' "$machine_b.restore-key") == 600 ]] || p2_die "imported key is not 0600"
if "$pkg/formalys-home" restore "$backup" >"$work/wrong-restore.out" 2>&1; then
  p2_die "restore accepted a wrong key"
fi
grep -q 'key ID' "$work/wrong-restore.out" || p2_die "restore did not refuse the key ID mismatch"
[[ -f $machine_b.restore-key ]] || p2_die "refused restore removed the imported key"
[[ ! -e $machine_b ]] || p2_die "refused restore created the destination"
# A restore that holds the destination's lock blocks any replacement.
python3 -c '
import fcntl, os, sys, time
fd = os.open(sys.argv[1], os.O_RDONLY | os.O_NOFOLLOW)
fcntl.flock(fd, fcntl.LOCK_EX)
print("held", flush=True)
time.sleep(600)
' "$machine_b.restore-lock" >"$work/restore-holder.out" 2>&1 &
holder_pid=$!
for _ in $(seq 1 100); do grep -q '^held$' "$work/restore-holder.out" 2>/dev/null && break; sleep 0.05; done
grep -q '^held$' "$work/restore-holder.out" || p2_die "restore lock holder did not start"
if "$pkg/formalys-home" key-import "$work/transfer-key" >"$work/locked-import.out" 2>&1; then
  p2_die "key-import replaced a key while a restore held its lock"
fi
grep -q 'restore is in progress' "$work/locked-import.out" || p2_die "locked key-import did not explain the lock"
if "$pkg/formalys-home" restore "$backup" >"$work/locked-restore.out" 2>&1; then
  p2_die "restore ran while the destination was locked"
fi
grep -q 'in progress' "$work/locked-restore.out" || p2_die "locked restore did not explain the lock"
kill "$holder_pid" 2>/dev/null || true
wait "$holder_pid" 2>/dev/null || true
# Owner-only and read-only (0400) key files are accepted; any other mode is refused.
chmod 644 "$work/transfer-key"
if "$pkg/formalys-home" key-import "$work/transfer-key" >/dev/null 2>&1; then
  p2_die "key file with mode 0644 was accepted"
fi
chmod 400 "$work/transfer-key"
"$pkg/formalys-home" key-import "$work/transfer-key" >/dev/null
[[ $(stat -c '%a' "$machine_b.restore-key") == 600 ]] || p2_die "replaced key is not 0600"
p2_pass "key-import replaces a wrong key, refuses during restore, and accepts 0400 keys"

refused_restore() {
  local label=$1 pattern=$2 set=${3:-$backup}
  if "$pkg/formalys-home" restore "$set" >"$work/field-restore.out" 2>&1; then
    p2_die "restore accepted $label"
  fi
  grep -q "$pattern" "$work/field-restore.out" || p2_die "restore did not explain $label: $(<"$work/field-restore.out")"
  [[ ! -e $machine_b ]] || p2_die "restore of $label created the destination"
  [[ -z $(find "$work" -maxdepth 1 -name '.formalys-restore.*') ]] || p2_die "restore of $label left a staging folder"
  [[ -f $machine_b.restore-key ]] || p2_die "refused restore removed the imported key"
  no_field_key "$work/field-restore.out"
}

# The crash between the two keys leaves only the launcher key imported.
rm -- "$machine_b.restore-field-key"
refused_restore "a half import" 'field-encryption.key of the source'
cp -- "$work/transfer-key" "$work/other-key"
head -c 32 /dev/urandom | od -An -tx1 -v | tr -d ' \n' >"$work/other-key.fields"
chmod 600 "$work/other-key" "$work/other-key.fields"
"$pkg/formalys-home" key-import "$work/other-key" >"$work/other-import.out"
! grep -qF "$(<"$work/other-key.fields")" "$work/other-import.out" || p2_die "key-import printed the field key"
[[ $(stat -c '%a' "$machine_b.restore-field-key") == 600 ]] || p2_die "imported field key is not 0600"
refused_restore "a wrong field key" 'field encryption key ID [0-9a-f]* does not match'
refused_restore "a wrong field key for a format 1 set" 'does not match' "$work/legacy-set"
# A bad .fields file changes nothing.
before_import=$(sha256sum "$machine_b.restore-key" "$machine_b.restore-field-key")
printf 'not hex' >"$work/other-key.fields"
if "$pkg/formalys-home" key-import "$work/other-key" >"$work/other-import.out" 2>&1; then
  p2_die "key-import accepted an invalid field key"
fi
cp -- "$work/transfer-key.fields" "$work/other-key.fields"
chmod 644 "$work/other-key.fields"
if "$pkg/formalys-home" key-import "$work/other-key" >"$work/other-import.out" 2>&1; then
  p2_die "key-import accepted a field key with mode 0644"
fi
[[ $(sha256sum "$machine_b.restore-key" "$machine_b.restore-field-key") == "$before_import" ]] \
  || p2_die "refused key-import changed the imported keys"
# A second import without a .fields file removes the earlier field key.
rm -- "$work/other-key.fields"
"$pkg/formalys-home" key-import "$work/other-key" >"$work/other-import.out"
grep -q 'was removed' "$work/other-import.out" || p2_die "key-import did not report the removed field key"
[[ ! -e $machine_b.restore-field-key ]] || p2_die "a stale field key was kept"
refused_restore "a missing field key" 'KEYFILE.fields'
"$pkg/formalys-home" key-import "$work/transfer-key" >/dev/null
p2_pass "restore refuses a wrong, missing or half-imported field key before it creates anything"
"$pkg/formalys-home" restore "$backup" >/dev/null
[[ ! -e $machine_b.restore-key && ! -e $machine_b.restore-field-key ]] \
  || p2_die "restore left an imported key behind"
[[ $(stat -c '%a' "$machine_b/field-encryption.key") == 600 ]] || p2_die "restored field key is not 0600"
# Once an instance exists, key-import is refused outright.
if "$pkg/formalys-home" key-import "$work/wrong-key" >"$work/late-import.out" 2>&1; then
  p2_die "key-import ran into an existing instance"
fi
# Restore refuses a destination that already holds an instance and leaves it alone.
if "$pkg/formalys-home" restore "$backup" >"$work/nonempty.out" 2>&1; then
  p2_die "restore ran over an existing instance"
fi
grep -q 'restore destination must be empty' "$work/nonempty.out" || p2_die "restore did not explain the existing instance"
[[ $(cat "$machine_b/files/note-test") == payload-test ]] || p2_die "refused restore changed the existing instance"
p2_pass "restore refuses an existing instance and leaves it unchanged"
p2_pass "restore refuses a wrong key and works with the right one"
p2_pass "key-import refused once an instance exists"
# Review finding 5: key-import also needs a writable parent (it writes ${STATE}.restore-key there).
if [[ $(id -u) == 0 ]]; then
  p2_pass "parent-writable check not exercised for key-import: root ignores directory permissions"
else
  mkdir -- "$work/ro-import-parent"
  chmod 500 "$work/ro-import-parent"
  if FORMALYS_HOME="$work/ro-import-parent/home" "$pkg/formalys-home" key-import "$work/transfer-key" \
    >"$work/ro-import.out" 2>"$work/ro-import.err"; then
    p2_die "key-import ran with a parent directory it cannot write"
  fi
  chmod 700 "$work/ro-import-parent"
  grep -q 'must be writable by this user' "$work/ro-import.err" || p2_die "key-import did not explain the unwritable parent"
  p2_pass "key-import refuses a parent directory this user cannot write"
fi
[[ ! -e $machine_b/oidc-secret ]] || p2_die "restored machine still has a provider secret"
[[ $(stat -c '%a' "$machine_b/files") == 700 ]] || p2_die "restored attachments folder is not private"
[[ $(stat -c '%a' "$machine_b/files/note-test") == 600 ]] || p2_die "restored attachment is not private"
[[ $(stat -c '%a' "$machine_b/web.db") == 600 ]] || p2_die "restored DB is not private"
[[ $(cat "$machine_b/files/note-test") == payload-test ]] || p2_die "restored attachment differs"
cmp -s "$source_state/fonts/$font_file" "$machine_b/fonts/$font_file" || p2_die "restored font differs"
# Modes of the key, key ID, config and TLS key, and of the directories that hold them,
# on the source and on the restored machine.
for file_path in encryption.key encryption.key-id config tls/server.key; do
  [[ $(stat -c '%a' "$source_state/$file_path") == 600 ]] || p2_die "source $file_path is not 0600"
  [[ $(stat -c '%a' "$machine_b/$file_path") == 600 ]] || p2_die "restored $file_path is not 0600"
done
for dir_path in "$source_state" "$source_state/tls" "$machine_b" "$machine_b/tls"; do
  [[ $(stat -c '%a' "$dir_path") == 700 ]] || p2_die "$dir_path is not 0700"
done
p2_pass "restored key, key ID, config, TLS key and directories keep private modes"
! cmp -s "$source_state/tls/ca.crt" "$machine_b/tls/ca.crt" || p2_die "old CA reused"
python3 - "$machine_b/web.db" "$work/restored-encrypted-field" <<'PY'
import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
assert db.execute("SELECT count(*) FROM FW_Session").fetchone() == (0,)
assert db.execute("SELECT status FROM recovery_test_history WHERE order_id=1").fetchone() == ("order placed",)
with open(sys.argv[2], "wb") as output:
    output.write(db.execute("SELECT note FROM recovery_test_orders WHERE id=1").fetchone()[0])
PY
note=$(openssl enc -d -aes-256-cbc -pbkdf2 -pass "file:$machine_b/encryption.key" -in "$work/restored-encrypted-field")
[[ $note == "private order note" ]] || p2_die "restored encrypted field did not decrypt"
started=1
"$pkg/formalys-home" start >/dev/null
code=$(p2_curl "$FORMALYS_ORIGIN" "$machine_b/tls/ca.crt" \
  -c "$work/cookies" -o "$work/login.json" -w '%{http_code}' \
  -H 'Content-Type: application/json' -H "Origin: $FORMALYS_ORIGIN" \
  --data '{"email":"alice.owner@example.test","password":"owner-password-test"}' \
  "$FORMALYS_ORIGIN/api/login")
[[ $code == 200 ]] || p2_die "restored owner login failed ($code)"
code=$(p2_curl "$FORMALYS_ORIGIN" "$machine_b/tls/ca.crt" \
  -b "$work/cookies" -o "$work/me.json" -w '%{http_code}' \
  "$FORMALYS_ORIGIN/api/me")
[[ $code == 200 ]] || p2_die "restored owner session failed ($code)"
code=$(p2_curl "$FORMALYS_ORIGIN" "$machine_b/tls/ca.crt" -c "$work/limited-restored-cookies" \
  -o /dev/null -w '%{http_code}' \
  -H 'Content-Type: application/json' -H "Origin: $FORMALYS_ORIGIN" \
  --data "{\"email\":\"$limited_email\",\"password\":\"$limited_password\"}" \
  "$FORMALYS_ORIGIN/api/login")
[[ $code == 200 ]] || p2_die "restored limited account sign-in failed ($code)"
restored_limited_id=$(check_limited_account "$work/limited-restored-cookies" "$machine_b/tls/ca.crt" "restored")
[[ $restored_limited_id == "$source_limited_id" ]] || p2_die "restored limited account has a different ID"
p2_pass "restored limited account keeps its access and is still refused owner routes"
check_protected_data restored "$machine_b/tls/ca.crt" "$work/cookies" "$machine_b"
code=$(p2_curl "$FORMALYS_ORIGIN" "$machine_b/tls/ca.crt" \
  -o "$work/oidc.json" -w '%{http_code}' \
  "$FORMALYS_ORIGIN/api/auth/oidc/start")
[[ $code == 409 ]] || p2_die "SSO was not refused after recovery ($code)"
python3 - "$work/oidc.json" <<'PY'
import json,sys
d=json.load(open(sys.argv[1]))
assert d.get("code")=="sso_disabled"
assert "not enabled" in d.get("error","")
PY
"$pkg/formalys-home" stop >/dev/null
started=0
p2_pass "backup restored on a second machine signs in with the same owner"

# A format 1 set restores with both keys, and says that the archive is not in it.
export FORMALYS_HOME="$work/machine-c-test"
"$pkg/formalys-home" key-import "$work/transfer-key" >/dev/null
"$pkg/formalys-home" restore "$work/legacy-set" >"$work/legacy.out" 2>&1 || p2_die "format 1 restore failed"
grep -q 'WARNING: THIS BACKUP DOES NOT INCLUDE THE ARCHIVE' "$work/legacy.out" || p2_die "format 1 restore gave no warning"
[[ $(<"$FORMALYS_HOME/field-encryption.key") == "$field_hex" ]] || p2_die "format 1 restore lost the field key"
p2_pass "format 1 set restores with a warning"

# An instance that never had a field key needs only the one key file, as before.
export FORMALYS_HOME="$work/plain-state"
"$pkg/formalys-home" init --unattended \
  --instance plain --env DEV --origin "$FORMALYS_ORIGIN" \
  --owner-email alice.owner@example.test --password-file "$password_file" >/dev/null
[[ ! -e $FORMALYS_HOME/field-encryption.key ]] || p2_die "a new instance has a field key"
"$pkg/formalys-home" backup >"$work/plain.out"
plain=$(awk '/^backup:/{print $2}' "$work/plain.out")
grep -q '"field_key_id":null' "$plain/manifest.json" || p2_die "plain backup names a field key"
"$pkg/formalys-home" verify-backup "$(basename -- "$plain")" >/dev/null
"$pkg/formalys-home" key-export --file "$work/plain-key" >/dev/null
[[ ! -e $work/plain-key.fields ]] || p2_die "key-export invented a field key"
export FORMALYS_HOME="$work/plain-b"
"$pkg/formalys-home" key-import "$work/plain-key" >/dev/null
"$pkg/formalys-home" restore "$plain" >/dev/null
[[ -f $FORMALYS_HOME/ready && ! -e $FORMALYS_HOME/field-encryption.key ]] || p2_die "plain restore failed"
p2_pass "an instance without a field key moves with one key file"
export FORMALYS_HOME="$machine_b"

[[ ! -e $FORMALYS_HOME/alice-designer.key ]] || p2_die "designer key exists"
p2_pass "no alice-designer.key"

echo "test-recovery: ok"
