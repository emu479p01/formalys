#!/usr/bin/env bash
# Isolated offline check of Home backup verify-backup and recover.
#
# Stages the repository launcher and the supplied formalys-web BINARY into a
# private temporary directory, initializes a synthetic stopped Home, and
# exercises success and negative recovery paths. Original live and backup
# databases stay unchanged. Sessions and import previews are cleared only in
# the recovered copy. The designer key is captured privately and never printed.
#
# This check does not start a Formalys server, use SSH or Docker, or write
# outside its scratch directory. If 127.0.0.1:18443 is already occupied, the
# script refuses to run and does not touch the listener.
#
# Usage: scripts/test-recovery.sh BINARY
set -euo pipefail
export LC_ALL=C

usage() {
  echo "usage: $0 BINARY" >&2
  exit 2
}

die() {
  echo "test-recovery: $*" >&2
  exit 1
}

pass() {
  echo "PASS $*"
}

[[ $# -eq 1 ]] || usage
binary_arg=$1
[[ -e $binary_arg ]] || die "BINARY not found"
[[ -f $binary_arg && -x $binary_arg ]] || die "BINARY must be an executable file"

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo=$(cd -- "$script_dir/.." && pwd)
launcher="$repo/deploy/home/formalys-home"
[[ -f $launcher && -x $launcher ]] || die "missing deploy/home/formalys-home"

binary=$(python3 -I -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$binary_arg")
[[ -f $binary && -x $binary ]] || die "BINARY must be an executable file"

PORT=18443
key=""
session_token=""
preview_token=""

umask 077
work=$(mktemp -d)
[[ -n $work && -d $work && ! -L $work ]] || die "could not create a temporary directory"
chmod 700 "$work"
[[ $(python3 -I -c 'import os,sys; print(oct(os.stat(sys.argv[1]).st_mode & 0o777)[2:])' "$work") == 700 ]] \
  || die "temporary directory is not private"

listener_pid=""
lock_pid=""
cleanup() {
  local rc=$?
  if [[ -n ${lock_pid:-} ]]; then
    kill "$lock_pid" >/dev/null 2>&1 || true
    wait "$lock_pid" >/dev/null 2>&1 || true
  fi
  if [[ -n ${listener_pid:-} ]]; then
    kill "$listener_pid" >/dev/null 2>&1 || true
    wait "$listener_pid" >/dev/null 2>&1 || true
  fi
  if [[ -n ${work:-} && -d $work ]]; then
    rm -rf -- "$work"
  fi
  exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

need_cmd() {
  command -v "$1" >/dev/null 2>&1 || die "missing required command: $1"
}

need_cmd python3
need_cmd openssl
need_cmd curl
need_cmd flock
need_cmd sha256sum
need_cmd timeout
need_cmd uname

[[ $(uname -s) == Linux ]] || die "this check supports Linux only"
[[ $(uname -m) == x86_64 ]] || die "this check supports Linux x86-64 only"

port_busy() {
  python3 -I - "$PORT" <<'PY'
import socket, sys
s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
s.settimeout(0.5)
try:
    s.connect(("127.0.0.1", int(sys.argv[1])))
except OSError:
    sys.exit(1)
finally:
    s.close()
PY
}

if port_busy; then
  die "127.0.0.1:$PORT is already in use; not touching it"
fi
pass "loopback port is free"
pass "private temporary directory"

export HOME="$work/home"
export FORMALYS_HOME="$work/state"
mkdir -p -- "$HOME"
chmod 700 "$HOME"
: > "$work/cmd.log"
chmod 600 "$work/cmd.log"

pkg="$work/kit"
mkdir -- "$pkg"
chmod 700 "$pkg"
cp -L -- "$launcher" "$pkg/formalys-home"
cp -L -- "$binary" "$pkg/formalys-web"
chmod 0755 "$pkg/formalys-home" "$pkg/formalys-web"
[[ -x $pkg/formalys-home && -x $pkg/formalys-web ]] || die "staged kit is incomplete"
pass "staged repo launcher and supplied binary"

file_mode() {
  python3 -I -c 'import os,sys; print(oct(os.stat(sys.argv[1]).st_mode & 0o777)[2:])' "$1"
}

sha_file() {
  sha256sum -- "$1" | awk '{print $1}'
}

secret_scan() {
  local f secret
  for f in "$@"; do
    [[ -f $f ]] || continue
    for secret in "$key" "$session_token" "$preview_token"; do
      [[ -n $secret ]] || continue
      if grep -F -q -- "$secret" "$f"; then
        die "command output contained a secret"
      fi
    done
  done
}

lr() {
  (cd -- "$pkg" && ./formalys-home "$@")
}

run_ok() {
  local label=$1
  shift
  if ! lr "$@" >"$work/out.txt" 2>"$work/err.txt"; then
    cat -- "$work/out.txt" "$work/err.txt" >>"$work/cmd.log"
    die "$label failed"
  fi
  cat -- "$work/out.txt" "$work/err.txt" >>"$work/cmd.log"
  secret_scan "$work/out.txt" "$work/err.txt"
  pass "$label"
}

run_fail() {
  local label=$1
  shift
  if lr "$@" >"$work/out.txt" 2>"$work/err.txt"; then
    cat -- "$work/out.txt" "$work/err.txt" >>"$work/cmd.log"
    die "$label unexpectedly succeeded"
  fi
  cat -- "$work/out.txt" "$work/err.txt" >>"$work/cmd.log"
  secret_scan "$work/out.txt" "$work/err.txt"
  pass "$label"
}

sqlite_exec() {
  local db=$1
  shift
  python3 -I - "$db" "$@" <<'PY'
import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
try:
    db.execute("PRAGMA foreign_keys=ON")
    db.executescript(sys.argv[2])
    db.commit()
finally:
    db.close()
PY
}

sqlite_query() {
  python3 -I - "$1" "$2" <<'PY'
import sqlite3, sys
db = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True)
try:
    rows = db.execute(sys.argv[2]).fetchall()
finally:
    db.close()
for row in rows:
    print("\t".join("" if v is None else str(v) for v in row))
PY
}

copy_backup() {
  local src=$1 dest_name=$2
  local dest="$FORMALYS_HOME/backups/$dest_name"
  mkdir -- "$dest"
  chmod 700 "$dest"
  cp -- "$src/formalys.db" "$dest/formalys.db"
  chmod 600 "$dest/formalys.db"
  printf '%s\n' "$dest"
}

ref_db="$work/reference.db"
"$pkg/formalys-web" init "$ref_db" home DEV "https://formalys.test:18443" >/dev/null \
  || die "could not create a reference database from the supplied binary"
chmod 600 "$ref_db"
schema_version=$(sqlite_query "$ref_db" "PRAGMA user_version")
[[ $schema_version =~ ^[1-9][0-9]*$ ]] || die "reference database has no schema version"
has_saved_views=$(sqlite_query "$ref_db" "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='saved_views'")
has_cores=$(sqlite_query "$ref_db" "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='cores'")
has_core_previews=$(sqlite_query "$ref_db" "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='change_previews'")
pass "reference schema version $schema_version from supplied binary"

# ---- uninitialised Home is rejected ----------------------------------------

run_fail "verify-backup before init" verify-backup formalys-20200101T000000Z
run_fail "recover before init" recover formalys-20200101T000000Z
[[ ! -e $FORMALYS_HOME/recovered ]] || die "recover created output before init"

# ---- init, synthetic rows, stopped backup ----------------------------------

run_ok "init" init
[[ -f $FORMALYS_HOME/formalys.db && ! -L $FORMALYS_HOME/formalys.db ]] \
  || die "init did not create a regular database"
[[ $(file_mode "$FORMALYS_HOME/formalys.db") == 600 ]] || die "live database mode is not 0600"

lr key > "$work/key.txt" 2>"$work/key.err" || die "key command failed"
chmod 600 "$work/key.txt" "$work/key.err"
key=$(tr -d '\r\n' < "$work/key.txt")
rm -f -- "$work/key.txt"
[[ $key =~ ^[0-9a-f]{64}$ ]] || die "key command did not return a 64-character key"
secret_scan "$work/key.err"
pass "key captured"

session_token=$(python3 -I -c 'import secrets; print(secrets.token_hex(32))')
preview_token=$(python3 -I -c 'import secrets; print(secrets.token_hex(32))')
viewer_key=$(python3 -I -c 'import secrets; print(secrets.token_hex(32))')

python3 -I - "$FORMALYS_HOME/formalys.db" "$session_token" "$preview_token" "$viewer_key" <<'PY'
import hashlib, json, sqlite3, sys
path, session, preview, viewer = sys.argv[1:]
db = sqlite3.connect(path)
try:
    db.execute("PRAGMA foreign_keys=ON")
    db.execute(
        "INSERT INTO principals(user,role,app,digest,app_admin,editor) VALUES(?,?,?,?,?,?)",
        ("bob", "viewer", "inventory", hashlib.sha256(viewer.encode()).digest(), 0, 1),
    )
    form_body = db.execute("SELECT body FROM forms WHERE app='inventory'").fetchone()[0]
    field = json.loads(form_body)["fields"][0]
    values = {field["id"]: "kept-item"} if "id" in field else ["kept-item"]
    db.execute(
        "INSERT INTO records(app,version,form_revision,body) VALUES(?,?,?,?)",
        ("inventory", 1, 1, json.dumps(values)),
    )
    db.execute(
        "INSERT INTO events(app,user,action,revision,ok,target) VALUES(?,?,?,?,?,?)",
        ("inventory", "alice", "record.create", 1, 1, "1"),
    )
    db.execute(
        "INSERT INTO sessions(digest,user,expires) VALUES(?,?,unixepoch()+1800)",
        (hashlib.sha256(session.encode()).digest(), "alice"),
    )
    db.execute(
        "INSERT INTO import_previews(user,token,app,package,revision,expires) VALUES(?,?,?,?,?,unixepoch()+600)",
        ("alice", hashlib.sha256(preview.encode()).digest(), "inventory", b"synthetic-preview", 1),
    )
    db.commit()
finally:
    db.close()
PY
pass "synthetic records, grants, sessions and previews"

if [[ $has_saved_views == 1 ]]; then
  python3 -I - "$FORMALYS_HOME/formalys.db" <<'PY'
import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
try:
    db.execute("PRAGMA foreign_keys=ON")
    db.execute(
        "INSERT INTO saved_views(id,app,name,query,revision,user,at) VALUES(?,?,?,?,?,?,?)",
        (
            1,
            "inventory",
            "kept-view",
            '{"q":"kept-view-query","sort":{"by":"id","dir":"asc"},"filter":null}',
            1,
            "alice",
            1700000000,
        ),
    )
    db.commit()
finally:
    db.close()
PY
  pass "synthetic saved view"
else
  echo "skip synthetic saved view (binary schema has no saved_views table)"
fi

if [[ $has_cores == 1 ]]; then
  cat >"$work/core.json" <<'JSON'
{"core":"assets","version":1,"title":"Asset information","fields":[{"key":"code","label":"Asset code","kind":"text","required":false}]}
JSON
  for cmd in publish apply grant; do
    case "$cmd" in
      publish) args=(core-publish "$work/core.json") ;;
      apply) args=(core-apply inventory assets 1 0 1) ;;
      grant) args=(layer-grant alice inventory LOC) ;;
    esac
    "$pkg/formalys-web" "${args[0]}" "$FORMALYS_HOME/formalys.db" home DEV \
      "https://formalys.test:18443" "${args[@]:1}" >"$work/core-out.txt" 2>"$work/core-err.txt" \
      || die "could not prepare bound app: $cmd"
  done
  pass "synthetic shared core, binding, overlays and layer grant"
fi

if [[ $has_core_previews == 1 ]]; then
  studio() {
    "$pkg/formalys-web" "$1" "$FORMALYS_HOME/formalys.db" home DEV \
      "https://formalys.test:18443" "${@:2}"
  }
  python3 - "$work/core.json" "$work/core-v2.json" <<'PY'
import json, pathlib, sys
core = json.loads(pathlib.Path(sys.argv[1]).read_text())
core["version"] = 2
pathlib.Path(sys.argv[2]).write_text(json.dumps(core))
PY
  studio core-publish "$work/core-v2.json" >"$work/core-v2-out.txt"
  studio core-change-preview inventory assets 2 >"$work/core-preview.txt"
fi

run_ok "backup" backup
backup_line=$(tr -d '\r' < "$work/out.txt" | awk '/^backup: / {print substr($0, 9)}')
[[ -n $backup_line && -d $backup_line && ! -L $backup_line ]] || die "backup did not create a directory"
name=$(basename -- "$backup_line")
[[ $name =~ ^formalys-[0-9]{8}T[0-9]{6}Z(-[0-9]+)?$ ]] || die "backup name is not the expected basename"
[[ $backup_line == "$FORMALYS_HOME/backups/$name" ]] || die "backup path is outside the state backups directory"
src_db="$backup_line/formalys.db"
[[ -f $src_db && ! -L $src_db ]] || die "backup database is missing"
[[ $(file_mode "$src_db") == 600 ]] || die "backup database mode is not 0600"
pass "stopped backup $name"

live_hash=$(sha_file "$FORMALYS_HOME/formalys.db")
src_hash=$(sha_file "$src_db")
live_sessions=$(sqlite_query "$FORMALYS_HOME/formalys.db" "SELECT count(*) FROM sessions")
live_previews=$(sqlite_query "$FORMALYS_HOME/formalys.db" "SELECT count(*) FROM import_previews")
src_sessions=$(sqlite_query "$src_db" "SELECT count(*) FROM sessions")
src_previews=$(sqlite_query "$src_db" "SELECT count(*) FROM import_previews")
src_records=$(sqlite_query "$src_db" "SELECT id,app,version,form_revision,body FROM records ORDER BY id")
src_events=$(sqlite_query "$src_db" "SELECT id,app,user,action,revision,ok,ifnull(target,'') FROM events ORDER BY id")
src_grants=$(sqlite_query "$src_db" "SELECT user,role,app,hex(digest),app_admin,editor FROM principals ORDER BY user")
src_history=$(sqlite_query "$src_db" "SELECT app,revision,body,ifnull(user,''),ifnull(restored_from,'') FROM form_history ORDER BY app,revision")
src_saved_views=""
if [[ $has_saved_views == 1 ]]; then
  src_saved_views=$(sqlite_query "$src_db" "SELECT id,app,name,query,revision,ifnull(user,''),at FROM saved_views ORDER BY id")
  [[ -n $src_saved_views ]] || die "backup is missing the synthetic saved view"
fi
[[ $src_sessions -ge 1 && $src_previews -ge 1 ]] || die "backup is missing session or preview rows"
[[ $live_sessions -ge 1 && $live_previews -ge 1 ]] || die "live database is missing session or preview rows"

# ---- success: verify leaves originals and creates no recovered copy --------

run_ok "verify-backup" verify-backup "$name"
[[ $(sha_file "$FORMALYS_HOME/formalys.db") == "$live_hash" ]] || die "verify-backup changed the live database"
[[ $(sha_file "$src_db") == "$src_hash" ]] || die "verify-backup changed the backup database"
[[ ! -e $FORMALYS_HOME/recovered ]] || die "verify-backup created a recovered directory"
pass "verify-backup left originals unchanged"

# ---- success: recover publishes a private cleaned copy ---------------------

run_ok "recover" recover "$name"
recovered_dir="$FORMALYS_HOME/recovered/$name"
recovered_db="$recovered_dir/formalys.db"
[[ -d $FORMALYS_HOME/recovered && ! -L $FORMALYS_HOME/recovered ]] || die "recovered directory is missing"
[[ -d $recovered_dir && ! -L $recovered_dir ]] || die "recovered backup directory is missing"
[[ -f $recovered_db && ! -L $recovered_db ]] || die "recovered database is missing"
[[ $(file_mode "$FORMALYS_HOME/recovered") == 700 ]] || die "recovered directory mode is not 0700"
[[ $(file_mode "$recovered_dir") == 700 ]] || die "recovered backup directory mode is not 0700"
[[ $(file_mode "$recovered_db") == 600 ]] || die "recovered database mode is not 0600"
extra=$(find "$recovered_dir" -mindepth 1 -maxdepth 1 ! -name formalys.db | wc -l)
[[ $extra -eq 0 ]] || die "recover published an unexpected file"
pass "recover published a private database"

[[ $(sha_file "$FORMALYS_HOME/formalys.db") == "$live_hash" ]] || die "recover changed the live database"
[[ $(sha_file "$src_db") == "$src_hash" ]] || die "recover changed the backup database"
[[ $(sqlite_query "$FORMALYS_HOME/formalys.db" "SELECT count(*) FROM sessions") == "$live_sessions" ]] \
  || die "recover changed live sessions"
[[ $(sqlite_query "$src_db" "SELECT count(*) FROM sessions") == "$src_sessions" ]] \
  || die "recover changed backup sessions"
[[ $(sqlite_query "$src_db" "SELECT count(*) FROM import_previews") == "$src_previews" ]] \
  || die "recover changed backup previews"
pass "original live and backup databases stayed immutable"

[[ $(sqlite_query "$recovered_db" "SELECT count(*) FROM sessions") == 0 ]] \
  || die "recovered database still has sessions"
[[ $(sqlite_query "$recovered_db" "SELECT count(*) FROM import_previews") == 0 ]] \
  || die "recovered database still has import previews"
pass "sessions and previews removed from recovered copy only"

if [[ $has_core_previews == 1 ]]; then
  [[ $(sqlite_query "$src_db" "SELECT count(*) FROM change_previews") == 1 ]] \
    || die "backup is missing the pending core change preview"
  [[ $(sqlite_query "$recovered_db" "SELECT count(*) FROM change_previews") == 0 ]] \
    || die "recovered database still has a pending core change preview"
  original=$(sqlite_query "$src_db" "SELECT * FROM core_lineages ORDER BY name")
  [[ -n $original && $(sqlite_query "$recovered_db" "SELECT * FROM core_lineages ORDER BY name") == "$original" ]] \
    || die "recovery changed the stored core lineage"
  pass "core lineage retained and pending core change preview cleared"
fi

[[ $(sqlite_query "$recovered_db" "SELECT id,app,version,form_revision,body FROM records ORDER BY id") == "$src_records" ]] \
  || die "recovered database did not retain records"
[[ $(sqlite_query "$recovered_db" "SELECT id,app,user,action,revision,ok,ifnull(target,'') FROM events ORDER BY id") == "$src_events" ]] \
  || die "recovered database did not retain events"
[[ $(sqlite_query "$recovered_db" "SELECT user,role,app,hex(digest),app_admin,editor FROM principals ORDER BY user") == "$src_grants" ]] \
  || die "recovered database did not retain grants"
[[ $(sqlite_query "$recovered_db" "SELECT app,revision,body,ifnull(user,''),ifnull(restored_from,'') FROM form_history ORDER BY app,revision") == "$src_history" ]] \
  || die "recovered database did not retain form history"
[[ $(sqlite_query "$recovered_db" "PRAGMA user_version") == "$schema_version" ]] \
  || die "recovered database is not schema $schema_version"
[[ $(sqlite_query "$recovered_db" "PRAGMA integrity_check") == ok ]] || die "recovered database failed integrity_check"
pass "records, events, grants and history retained"

if [[ $has_cores == 1 ]]; then
  for table in cores bindings overlays layer_grants; do
    query="SELECT * FROM $table ORDER BY 1,2"
    original=$(sqlite_query "$src_db" "$query")
    [[ -n $original ]] || die "backup is missing $table rows"
    [[ $(sqlite_query "$recovered_db" "$query") == "$original" ]] \
      || die "recovered database changed $table rows"
  done
  pass "core definitions, bindings, overlays and layer grants retained"
fi

if [[ $has_saved_views == 1 ]]; then
  [[ $(sqlite_query "$recovered_db" "SELECT id,app,name,query,revision,ifnull(user,''),at FROM saved_views ORDER BY id") == "$src_saved_views" ]] \
    || die "recovered database did not retain the saved view"
  pass "saved view retained"
else
  echo "skip saved view recover check (binary schema has no saved_views table)"
fi

[[ -f $FORMALYS_HOME/formalys.db ]] || die "live database was swapped away"
[[ $(sha_file "$recovered_db") != "$live_hash" ]] || die "recovered database was not cleaned"
pass "no automatic swap of the live database"

recovered_hash=$(sha_file "$recovered_db")
run_fail "recover refuses overwrite" recover "$name"
[[ $(sha_file "$recovered_db") == "$recovered_hash" ]] || die "second recover overwrote the recovered database"
[[ $(sha_file "$src_db") == "$src_hash" ]] || die "failed overwrite changed the backup database"
pass "recover does not overwrite"

# ---- optional -digits suffix is accepted -----------------------------------

digit_name="formalys-20200102T000000Z-9"
copy_backup "$backup_line" "$digit_name" >/dev/null
run_ok "verify-backup digits suffix" verify-backup "$digit_name"
pass "optional digits suffix accepted"

# ---- path safety -----------------------------------------------------------

run_fail "reject empty name" verify-backup
run_fail "reject missing recover name" recover
run_fail "reject relative parent" verify-backup "../$name"
run_fail "reject nested path" recover "$name/formalys.db"
run_fail "reject absolute path" verify-backup "$backup_line"
run_fail "reject dotted name" recover "formalys-20200101T000000Z/.."
run_fail "reject short stamp" verify-backup "formalys-20200101"
run_fail "reject non-digit suffix" recover "formalys-20200101T000000Z-ab"
run_fail "reject unknown backup" verify-backup "formalys-19990101T000000Z"
[[ $(sha_file "$FORMALYS_HOME/formalys.db") == "$live_hash" ]] || die "path checks changed the live database"
[[ $(sha_file "$src_db") == "$src_hash" ]] || die "path checks changed the original backup"
pass "path safety left originals unchanged"

# ---- symlink, nonregular, unexpected files, sidecars -----------------------

link_name="formalys-20200103T000000Z"
ln -s -- "$name" "$FORMALYS_HOME/backups/$link_name"
run_fail "reject symlink backup directory" verify-backup "$link_name"
run_fail "reject symlink backup recover" recover "$link_name"
rm -f -- "$FORMALYS_HOME/backups/$link_name"

db_link_name="formalys-20200104T000000Z"
mkdir -- "$FORMALYS_HOME/backups/$db_link_name"
chmod 700 "$FORMALYS_HOME/backups/$db_link_name"
ln -s -- "$src_db" "$FORMALYS_HOME/backups/$db_link_name/formalys.db"
run_fail "reject symlink database" verify-backup "$db_link_name"
run_fail "reject symlink database recover" recover "$db_link_name"

dir_db_name="formalys-20200105T000000Z"
mkdir -- "$FORMALYS_HOME/backups/$dir_db_name"
chmod 700 "$FORMALYS_HOME/backups/$dir_db_name"
mkdir -- "$FORMALYS_HOME/backups/$dir_db_name/formalys.db"
run_fail "reject nonregular database" recover "$dir_db_name"

extra_name="formalys-20200106T000000Z"
copy_backup "$backup_line" "$extra_name" >/dev/null
printf 'unexpected\n' > "$FORMALYS_HOME/backups/$extra_name/notes.txt"
chmod 600 "$FORMALYS_HOME/backups/$extra_name/notes.txt"
run_fail "reject unexpected backup file" verify-backup "$extra_name"

sidecar_name="formalys-20200107T000000Z"
copy_backup "$backup_line" "$sidecar_name" >/dev/null
: > "$FORMALYS_HOME/backups/$sidecar_name/formalys.db-wal"
chmod 600 "$FORMALYS_HOME/backups/$sidecar_name/formalys.db-wal"
run_fail "reject wal sidecar" recover "$sidecar_name"

shm_name="formalys-20200108T000000Z"
copy_backup "$backup_line" "$shm_name" >/dev/null
: > "$FORMALYS_HOME/backups/$shm_name/formalys.db-shm"
chmod 600 "$FORMALYS_HOME/backups/$shm_name/formalys.db-shm"
run_fail "reject shm sidecar" verify-backup "$shm_name"

journal_name="formalys-20200109T000000Z"
copy_backup "$backup_line" "$journal_name" >/dev/null
: > "$FORMALYS_HOME/backups/$journal_name/formalys.db-journal"
chmod 600 "$FORMALYS_HOME/backups/$journal_name/formalys.db-journal"
run_fail "reject journal sidecar" recover "$journal_name"

[[ $(sha_file "$src_db") == "$src_hash" ]] || die "layout checks changed the original backup"
[[ ! -e $FORMALYS_HOME/recovered/$link_name ]] || die "symlink directory recover published output"
[[ ! -e $FORMALYS_HOME/recovered/$db_link_name ]] || die "symlink database recover published output"
pass "symlink, nonregular, unexpected files and sidecars rejected"

# ---- corruption, missing tables, schema, history ---------------------------

corrupt_name="formalys-20200110T000000Z"
copy_backup "$backup_line" "$corrupt_name" >/dev/null
printf 'not-a-sqlite-database\n' > "$FORMALYS_HOME/backups/$corrupt_name/formalys.db"
chmod 600 "$FORMALYS_HOME/backups/$corrupt_name/formalys.db"
run_fail "reject corrupt database" verify-backup "$corrupt_name"
run_fail "reject corrupt recover" recover "$corrupt_name"
[[ ! -e $FORMALYS_HOME/recovered/$corrupt_name ]] || die "corrupt recover published output"

missing_name="formalys-20200111T000000Z"
copy_backup "$backup_line" "$missing_name" >/dev/null
sqlite_exec "$FORMALYS_HOME/backups/$missing_name/formalys.db" "DROP TABLE records;"
run_fail "reject missing tables" verify-backup "$missing_name"
grep -F -q "database tables do not match schema version $schema_version" "$work/err.txt" \
  || die "missing tables error was not reported"
run_fail "reject missing tables recover" recover "$missing_name"
grep -F -q "database tables do not match schema version $schema_version" "$work/err.txt" \
  || die "missing tables recover error was not reported"

schema_name="formalys-20200112T000000Z"
copy_backup "$backup_line" "$schema_name" >/dev/null
wrong_version=$((schema_version - 1))
sqlite_exec "$FORMALYS_HOME/backups/$schema_name/formalys.db" "PRAGMA user_version=${wrong_version};"
run_fail "reject schema other than $schema_version" recover "$schema_name"
grep -F -q "database is not schema version $schema_version" "$work/err.txt" \
  || die "wrong schema version error was not reported"

history_name="formalys-20200113T000000Z"
copy_backup "$backup_line" "$history_name" >/dev/null
sqlite_exec "$FORMALYS_HOME/backups/$history_name/formalys.db" \
  "UPDATE forms SET body='{\"revision\":1,\"title\":\"Changed\",\"fields\":[{\"label\":\"Item\",\"kind\":\"text\",\"required\":true}]}' WHERE app='inventory';"
run_fail "reject form history mismatch" verify-backup "$history_name"
run_fail "reject form history mismatch recover" recover "$history_name"

[[ $(sha_file "$src_db") == "$src_hash" ]] || die "corruption checks changed the original backup"
[[ $(sha_file "$FORMALYS_HOME/formalys.db") == "$live_hash" ]] || die "corruption checks changed the live database"
pass "corruption, missing tables, schema and history rejected"

# ---- wrong identity and key ------------------------------------------------

ident_name="formalys-20200114T000000Z"
copy_backup "$backup_line" "$ident_name" >/dev/null
sqlite_exec "$FORMALYS_HOME/backups/$ident_name/formalys.db" \
  "UPDATE web_identity SET instance='other', env='DEV', origin='https://formalys.test:18443' WHERE id=1;"
run_fail "reject wrong instance" verify-backup "$ident_name"
run_fail "reject wrong instance recover" recover "$ident_name"

env_name="formalys-20200115T000000Z"
copy_backup "$backup_line" "$env_name" >/dev/null
sqlite_exec "$FORMALYS_HOME/backups/$env_name/formalys.db" \
  "UPDATE web_identity SET env='UAT' WHERE id=1;"
run_fail "reject wrong environment" recover "$env_name"

origin_name="formalys-20200116T000000Z"
copy_backup "$backup_line" "$origin_name" >/dev/null
sqlite_exec "$FORMALYS_HOME/backups/$origin_name/formalys.db" \
  "UPDATE web_identity SET origin='https://other.test:18443' WHERE id=1;"
# 0.29: a backup taken before move-origin keeps its old origin. It still
# verifies, with a note; instance and env differences are refused above.
run_ok "accept old origin with a note" verify-backup "$origin_name"
grep -q 'differs from the current origin' "$work/err.txt" \
  || die "old-origin backup verified without a note"

key_name="formalys-20200117T000000Z"
copy_backup "$backup_line" "$key_name" >/dev/null
python3 -I - "$FORMALYS_HOME/backups/$key_name/formalys.db" <<'PY'
import hashlib, sqlite3, sys
db = sqlite3.connect(sys.argv[1])
try:
    db.execute(
        "UPDATE principals SET digest=? WHERE user='alice'",
        (hashlib.sha256(b"wrong-designer-key").digest(),),
    )
    db.commit()
finally:
    db.close()
PY
run_fail "reject wrong designer key digest" verify-backup "$key_name"
run_fail "reject wrong designer key recover" recover "$key_name"

role_name="formalys-20200118T000000Z"
copy_backup "$backup_line" "$role_name" >/dev/null
sqlite_exec "$FORMALYS_HOME/backups/$role_name/formalys.db" \
  "UPDATE principals SET role='viewer' WHERE user='alice';"
run_fail "reject alice not designer" recover "$role_name"

app_name="formalys-20200119T000000Z"
copy_backup "$backup_line" "$app_name" >/dev/null
sqlite_exec "$FORMALYS_HOME/backups/$app_name/formalys.db" \
  "INSERT INTO forms(app,body) VALUES('other','{\"revision\":1,\"title\":\"Other\",\"fields\":[{\"label\":\"Item\",\"kind\":\"text\",\"required\":true}]}');
   UPDATE principals SET app='other' WHERE user='alice';"
run_fail "reject alice not inventory" verify-backup "$app_name"

[[ $(sha_file "$src_db") == "$src_hash" ]] || die "identity checks changed the original backup"
[[ $(sha_file "$FORMALYS_HOME/formalys.db") == "$live_hash" ]] || die "identity checks changed the live database"
[[ ! -e $FORMALYS_HOME/recovered/$ident_name ]] || die "wrong identity recover published output"
[[ ! -e $FORMALYS_HOME/recovered/$key_name ]] || die "wrong key recover published output"
pass "wrong identity and key rejected"

# ---- stored non-home identity ----------------------------------------------

alt_home="$work/alt-state"
FORMALYS_HOME="$alt_home" FORMALYS_INSTANCE=lab FORMALYS_ENV=PROD \
  lr init >"$work/out.txt" 2>"$work/err.txt" || die "non-home init failed"
secret_scan "$work/out.txt" "$work/err.txt"
grep -qx 'instance=lab' "$alt_home/config" || die "non-home config instance mismatch"
grep -qx 'env=PROD' "$alt_home/config" || die "non-home config env mismatch"
FORMALYS_HOME="$alt_home" lr backup >"$work/out.txt" 2>"$work/err.txt" || die "non-home backup failed"
alt_backup=$(tr -d '\r' < "$work/out.txt" | awk '/^backup: / {print substr($0, 9)}')
alt_name=$(basename -- "$alt_backup")
FORMALYS_HOME="$alt_home" lr verify-backup "$alt_name" >"$work/out.txt" 2>"$work/err.txt" \
  || die "non-home backup did not verify against stored identity"
if FORMALYS_HOME="$FORMALYS_HOME" lr verify-backup "$name" >/dev/null 2>&1; then
  :
else
  die "default home backup no longer verifies"
fi
# Copy the lab backup into the default home backups and refuse it there.
copy_backup "$alt_backup" "formalys-20200120T000000Z" >/dev/null
run_fail "reject backup from another instance" verify-backup formalys-20200120T000000Z
grep -q 'different instance' "$work/err.txt" || die "cross-instance refusal did not name the identity"
pass "recovery uses the stored instance and env"

# ---- stopped Home, listener and lock ---------------------------------------

python3 -I - "$PORT" <<'PY' &
import socket, sys, time
s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", int(sys.argv[1])))
s.listen(1)
time.sleep(30)
PY
listener_pid=$!
for _ in $(seq 1 40); do
  port_busy && break
  sleep 0.05
done
port_busy || die "could not occupy the loopback port for the listener check"
run_fail "reject active 18443 listener" verify-backup "$name"
run_fail "reject recover while port busy" recover "$name"
kill "$listener_pid" >/dev/null 2>&1 || true
wait "$listener_pid" >/dev/null 2>&1 || true
listener_pid=""
for _ in $(seq 1 40); do
  port_busy || break
  sleep 0.05
done
port_busy && die "loopback port stayed busy after the listener check"
pass "listener refusal released the port"

flock -x -F "$FORMALYS_HOME/lock" sleep 30 &
lock_pid=$!
sleep 0.2
set +e
timeout 3 bash -c 'cd -- "$1" && ./formalys-home verify-backup "$2"' _ "$pkg" "$name" \
  >"$work/out.txt" 2>"$work/err.txt"
lock_rc=$?
set -e
cat -- "$work/out.txt" "$work/err.txt" >>"$work/cmd.log"
secret_scan "$work/out.txt" "$work/err.txt"
[[ $lock_rc -ne 0 ]] || die "verify-backup succeeded while the launcher lock was held"
kill "$lock_pid" >/dev/null 2>&1 || true
wait "$lock_pid" >/dev/null 2>&1 || true
lock_pid=""
pass "launcher lock is required"

# ---- backup command unchanged, secrets never printed -----------------------

run_ok "backup still works" backup
[[ $(sha_file "$FORMALYS_HOME/formalys.db") == "$live_hash" ]] || die "later backup changed the live database"
[[ $(sha_file "$src_db") == "$src_hash" ]] || die "later backup changed the original backup"
pass "backup command unchanged"

secret_scan "$work/cmd.log" "$work/out.txt" "$work/err.txt"
if grep -E -q 'kept-item|kept-view|kept-view-query|synthetic-preview|BEGIN (RSA |EC )?PRIVATE KEY' "$work/cmd.log"; then
  die "command output contained raw database or secret material"
fi
pass "secrets and raw database details were not printed"

unset key session_token preview_token viewer_key
echo "PASS home recovery test"
