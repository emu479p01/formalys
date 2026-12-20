#!/usr/bin/env python3
"""Offline synthetic smoke for Formalys 0.27/0.28 sso-preflight.

Runs the real formalys-web binary against a temporary schema-10 database
created by init. Preflight also accepts schema 9. Synthetic fixtures only.
No network, no live identity provider, no real data. Never prints issued
keys. Checks the documented valid and invalid example plans, strict
redaction, schema 9 acceptance, schema 10 link codes, and that the fixture
database and SQLite sidecars stay unchanged.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import sqlite3
import stat
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

REPO = Path(__file__).resolve().parent.parent
VALID_PLAN = REPO / "examples" / "sso-mapping-plan-valid.json"
INVALID_PLAN = REPO / "examples" / "sso-mapping-plan-invalid.json"
REPORT_FORMAT = "formalys.sso-preflight-report.v1"
NEXT_STEP = (
    "Read only. Preflight only checks existing accounts; no SSO login, "
    "linking or database changes were performed."
)
INSTANCE = "demo"
ORIGIN = "https://sso.test:8443"
APP = "inventory"
OTHER_APP = "ledger"
CLI_TIMEOUT_S = 20
HEX64_RE = re.compile(r"\b[0-9a-f]{64}\b")
SIDECAR_SUFFIXES = ("-wal", "-shm", "-journal")
SNAPSHOT_TABLES = (
    "web_identity",
    "forms",
    "principals",
    "sessions",
    "events",
    "sso_links",
)
INVALID_ROW_CODES = (
    ("duplicate_identity",),
    ("duplicate_identity",),
    ("duplicate_target",),
    ("duplicate_target",),
    ("unknown_user",),
    ("app_mismatch",),
    ("role_mismatch",),
)
INVALID_ISSUE_COUNTS = {
    "app_mismatch": 1,
    "duplicate_identity": 2,
    "duplicate_target": 2,
    "role_mismatch": 1,
    "unknown_user": 1,
}


def die(msg: str, code: int = 2) -> None:
    print(redact(msg), file=sys.stderr)
    raise SystemExit(code)


def redact(text: str) -> str:
    return HEX64_RE.sub("[redacted-key]", text)


def expect(ok: bool, reason: str, failures: list[str]) -> None:
    if not ok:
        failures.append(reason)


def parse_executable(argv: list[str] | None = None) -> str:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--bin",
        dest="bin_path",
        type=lambda path: str(Path(path).resolve()),
        help="formalys-web binary",
    )
    parser.add_argument(
        "executable",
        nargs="?",
        type=lambda path: str(Path(path).resolve()),
        help="formalys-web binary (positional fallback)",
    )
    args = parser.parse_args(argv)
    executable = args.bin_path or args.executable
    if not executable:
        parser.error("formalys-web binary is required")
    path = Path(executable)
    if not path.is_file() or not os.access(path, os.X_OK):
        die("formalys-web binary was not found")
    return str(path)


def run_cli(
    exe: str,
    args: list[str],
    stdin: bytes | None = None,
) -> subprocess.CompletedProcess[bytes]:
    try:
        return subprocess.run(
            [exe, *args],
            input=stdin,
            capture_output=True,
            timeout=CLI_TIMEOUT_S,
            check=False,
        )
    except subprocess.TimeoutExpired:
        die(f"synthetic {args[0]} command timed out")
    except OSError:
        die(f"could not run synthetic {args[0]} command")


def decode(data: bytes) -> str:
    return data.decode("utf-8", "replace")


def sidecar_paths(db: Path) -> list[Path]:
    return [Path(str(db) + suffix) for suffix in SIDECAR_SUFFIXES]


def file_digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def table_names(conn: sqlite3.Connection) -> set[str]:
    rows = conn.execute(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'"
    ).fetchall()
    return {str(row[0]) for row in rows}


def dump_tables(db: Path) -> dict[str, list[tuple[Any, ...]]]:
    conn = sqlite3.connect(f"file:{db}?mode=ro&immutable=1", uri=True)
    try:
        present = table_names(conn)
        dumped: dict[str, list[tuple[Any, ...]]] = {}
        for name in SNAPSHOT_TABLES:
            if name not in present:
                dumped[name] = []
                continue
            dumped[name] = [tuple(row) for row in conn.execute(f"SELECT * FROM {name} ORDER BY 1")]
        extras = sorted(present - set(SNAPSHOT_TABLES))
        for name in extras:
            dumped[name] = [tuple(row) for row in conn.execute(f"SELECT * FROM {name}")]
        dumped["__user_version__"] = [(conn.execute("PRAGMA user_version").fetchone()[0],)]
        return dumped
    finally:
        conn.close()


def snapshot(db: Path) -> dict[str, Any]:
    sidecars = {
        path.name: path.read_bytes() if path.is_file() else None for path in sidecar_paths(db)
    }
    return {
        "digest": file_digest(db),
        "size": db.stat().st_size,
        "mode": stat.S_IMODE(db.stat().st_mode),
        "tables": dump_tables(db),
        "sidecars": sidecars,
        "dir_names": sorted(p.name for p in db.parent.iterdir()),
    }


def assert_unchanged(before: dict[str, Any], after: dict[str, Any], label: str, failures: list[str]) -> None:
    expect(before["digest"] == after["digest"], f"{label}: database bytes changed", failures)
    expect(before["size"] == after["size"], f"{label}: database size changed", failures)
    expect(before["tables"] == after["tables"], f"{label}: database contents changed", failures)
    expect(before["sidecars"] == after["sidecars"], f"{label}: SQLite sidecars changed", failures)
    expect(
        before["dir_names"] == after["dir_names"],
        f"{label}: fixture directory listing changed",
        failures,
    )
    for name, payload in after["sidecars"].items():
        created = before["sidecars"].get(name) is None and payload is not None
        expect(not created, f"{label}: sidecar {name} was created", failures)


def plan_needles(plan: dict[str, Any]) -> list[str]:
    needles: list[str] = []
    for row in plan.get("mappings", []):
        if not isinstance(row, dict):
            continue
        for key in ("issuer", "subject", "user", "app", "expected_role"):
            value = row.get(key)
            if isinstance(value, str) and value:
                needles.append(value)
    needles.extend(
        [
            "idp.example.test",
            "opaque-subject-",
            OTHER_APP,
            ORIGIN,
        ]
    )
    # Keep unique, longest first so a leak is reported with the most specific value.
    unique = sorted(set(needles), key=lambda item: (-len(item), item))
    return unique


def assert_redacted(stdout: str, stderr: str, needles: list[str], label: str, failures: list[str]) -> None:
    combined = stdout + stderr
    expect(HEX64_RE.search(combined) is None, f"{label}: output leaked a 64-hex secret", failures)
    for needle in needles:
        expect(needle not in combined, f"{label}: output leaked a redacted fixture value", failures)


def load_plan(path: Path) -> tuple[bytes, dict[str, Any]]:
    raw = path.read_bytes()
    payload = json.loads(raw.decode("utf-8"))
    if not isinstance(payload, dict):
        die(f"example plan is not an object: {path.name}")
    return raw, payload


def cli_ok(proc: subprocess.CompletedProcess[bytes], label: str) -> None:
    if proc.returncode != 0:
        die(f"{label} failed")


def init_db(exe: str, db: Path, env: str) -> None:
    proc = run_cli(exe, ["init", str(db), INSTANCE, env, ORIGIN])
    cli_ok(proc, f"init {env}")
    if not db.is_file():
        die(f"init {env} did not create the database")


def issue(exe: str, db: Path, env: str, user: str, role: str, app: str) -> None:
    proc = run_cli(exe, ["issue", str(db), INSTANCE, env, ORIGIN, user, role, app])
    key = decode(proc.stdout).strip()
    if proc.returncode != 0 or not HEX64_RE.fullmatch(key):
        die(f"issue failed for a synthetic {role} fixture")
    # Discard the key; it must never be logged.


def seed_fixture(exe: str, db: Path, env: str) -> None:
    init_db(exe, db, env)
    issue(exe, db, env, "alice", "designer", APP)
    issue(exe, db, env, "bob", "viewer", APP)
    issue(exe, db, env, "erin", "viewer", APP)
    issue(exe, db, env, "admin", "app-admin", APP)
    if env == "DEV":
        issue(exe, db, env, "dave", "designer", OTHER_APP)
    else:
        issue(exe, db, env, "dave", "viewer", APP)
    conn = sqlite3.connect(db)
    try:
        conn.execute("UPDATE principals SET editor=1 WHERE user='erin'")
        if env != "DEV":
            body = conn.execute("SELECT body FROM forms WHERE app=?", (APP,)).fetchone()
            if body is None:
                die(f"{env} fixture is missing the inventory form")
            conn.execute(
                "INSERT OR IGNORE INTO forms(app, body) VALUES(?, ?)",
                (OTHER_APP, body[0]),
            )
            conn.execute("UPDATE principals SET app=? WHERE user='dave'", (OTHER_APP,))
        conn.commit()
        if conn.execute("PRAGMA journal_mode").fetchone() != ("delete",):
            die("expected a synthetic database in default rollback-journal mode")
        if conn.execute("PRAGMA user_version").fetchone()[0] != 10:
            die(f"init {env} did not create schema 10")
    finally:
        conn.close()


def preflight(
    exe: str,
    db: Path,
    env: str,
    plan: bytes,
    instance: str = INSTANCE,
    origin: str = ORIGIN,
) -> subprocess.CompletedProcess[bytes]:
    return run_cli(exe, ["sso-preflight", str(db), instance, env, origin], stdin=plan)


def parse_report(proc: subprocess.CompletedProcess[bytes], label: str, failures: list[str]) -> dict[str, Any]:
    try:
        payload = json.loads(decode(proc.stdout))
    except json.JSONDecodeError:
        failures.append(f"{label}: stdout was not JSON")
        return {}
    if not isinstance(payload, dict):
        failures.append(f"{label}: report root was not an object")
        return {}
    return payload


def issue_codes(report: dict[str, Any], index: int) -> list[str]:
    rows = report.get("rows")
    if not isinstance(rows, list) or index >= len(rows) or not isinstance(rows[index], dict):
        return []
    issues = rows[index].get("issues")
    if not isinstance(issues, list):
        return []
    codes: list[str] = []
    for item in issues:
        if isinstance(item, dict) and isinstance(item.get("code"), str):
            codes.append(item["code"])
        elif isinstance(item, str):
            codes.append(item)
    return codes


def check_report_shape(
    report: dict[str, Any],
    env: str,
    rows_total: int,
    ready: int,
    failed: int,
    label: str,
    failures: list[str],
) -> None:
    expect(report.get("format") == REPORT_FORMAT, f"{label}: unexpected report format", failures)
    expect(report.get("read_only") is True, f"{label}: read_only was not true", failures)
    expect(report.get("instance") == INSTANCE, f"{label}: instance mismatch", failures)
    expect(report.get("env") == env, f"{label}: env mismatch", failures)
    expect(report.get("rows_total") == rows_total, f"{label}: rows_total mismatch", failures)
    expect(report.get("counts") == {"ready": ready, "failed": failed}, f"{label}: counts mismatch", failures)
    expect(report.get("next_step") == NEXT_STEP, f"{label}: next_step mismatch", failures)
    rows = report.get("rows")
    expect(isinstance(rows, list) and len(rows) == rows_total, f"{label}: rows length mismatch", failures)
    if isinstance(rows, list):
        for index, row in enumerate(rows):
            expect(isinstance(row, dict) and row.get("row") == index, f"{label}: row {index} index mismatch", failures)


def check_valid_example(
    exe: str,
    db: Path,
    env: str,
    plan_bytes: bytes,
    needles: list[str],
    failures: list[str],
) -> None:
    label = f"{env} valid example"
    before = snapshot(db)
    proc = preflight(exe, db, env, plan_bytes)
    after = snapshot(db)
    stdout = decode(proc.stdout)
    stderr = decode(proc.stderr)
    expect(proc.returncode == 0, f"{label}: exit was not 0", failures)
    expect(stderr == "", f"{label}: stderr was not empty", failures)
    report = parse_report(proc, label, failures)
    check_report_shape(report, env, 4, 4, 0, label, failures)
    expect(report.get("ok") is True, f"{label}: ok was not true", failures)
    expect(report.get("issue_counts") == {}, f"{label}: issue_counts was not empty", failures)
    rows = report.get("rows") if isinstance(report.get("rows"), list) else []
    for index, row in enumerate(rows):
        if isinstance(row, dict):
            expect(row.get("status") == "ready", f"{label}: row {index} was not ready", failures)
            expect(row.get("issues") == [], f"{label}: row {index} had issues", failures)
    assert_redacted(stdout, stderr, needles, label, failures)
    assert_unchanged(before, after, label, failures)


def check_invalid_example(
    exe: str,
    db: Path,
    env: str,
    plan_bytes: bytes,
    needles: list[str],
    failures: list[str],
) -> None:
    label = f"{env} invalid example"
    before = snapshot(db)
    proc = preflight(exe, db, env, plan_bytes)
    after = snapshot(db)
    stdout = decode(proc.stdout)
    stderr = decode(proc.stderr)
    expect(proc.returncode == 1, f"{label}: exit was not 1", failures)
    expect(stderr.strip() == "sso preflight failed", f"{label}: stderr was not the static failure line", failures)
    report = parse_report(proc, label, failures)
    check_report_shape(report, env, 7, 0, 7, label, failures)
    expect(report.get("ok") is False, f"{label}: ok was not false", failures)
    counts = report.get("issue_counts")
    expect(counts == INVALID_ISSUE_COUNTS, f"{label}: issue_counts mismatch", failures)
    if isinstance(counts, dict):
        expect(list(counts) == sorted(counts), f"{label}: issue_counts keys were not sorted", failures)
    rows = report.get("rows") if isinstance(report.get("rows"), list) else []
    for index, expected in enumerate(INVALID_ROW_CODES):
        if index < len(rows) and isinstance(rows[index], dict):
            expect(rows[index].get("status") == "failed", f"{label}: row {index} was not failed", failures)
        expect(tuple(issue_codes(report, index)) == expected, f"{label}: row {index} issue codes mismatch", failures)
    expect(OTHER_APP not in stdout, f"{label}: report named the other app", failures)
    assert_redacted(stdout, stderr, needles, label, failures)
    assert_unchanged(before, after, label, failures)


def check_strict_and_identity(
    exe: str,
    db: Path,
    env: str,
    valid_bytes: bytes,
    needles: list[str],
    failures: list[str],
) -> None:
    cases = (
        (b"", "empty mapping plan", "empty stdin"),
        (
            b'{"format":"formalys.sso-mapping-plan.v1","mappings":[],"token":"secret-sentinel-token-42"}',
            "invalid mapping plan",
            "unknown token field",
        ),
        (
            valid_bytes + b" trailing",
            "invalid mapping plan",
            "trailing bytes",
        ),
    )
    extra_needles = needles + ["secret-sentinel-token-42"]
    for payload, message, name in cases:
        label = f"{env} {name}"
        before = snapshot(db)
        proc = preflight(exe, db, env, payload)
        after = snapshot(db)
        stdout = decode(proc.stdout)
        stderr = decode(proc.stderr)
        expect(proc.returncode == 1, f"{label}: exit was not 1", failures)
        expect(stdout == "", f"{label}: stdout was not empty", failures)
        expect(stderr.strip() == message, f"{label}: stderr was not the static message", failures)
        assert_redacted(stdout, stderr, extra_needles, label, failures)
        assert_unchanged(before, after, label, failures)

    label = f"{env} identity mismatch"
    before = snapshot(db)
    proc = preflight(exe, db, env, valid_bytes, instance="other")
    after = snapshot(db)
    stdout = decode(proc.stdout)
    stderr = decode(proc.stderr)
    expect(proc.returncode == 1, f"{label}: exit was not 1", failures)
    expect(stdout == "", f"{label}: stdout was not empty", failures)
    expect(stderr.strip() == "web database identity mismatch", f"{label}: stderr mismatch", failures)
    assert_redacted(stdout, stderr, needles, label, failures)
    assert_unchanged(before, after, label, failures)


def check_existing_sidecar(
    exe: str,
    db: Path,
    env: str,
    valid_bytes: bytes,
    needles: list[str],
    failures: list[str],
) -> None:
    label = f"{env} existing journal sidecar"
    journal = Path(str(db) + "-journal")
    journal.write_bytes(b"synthetic journal")
    try:
        before = snapshot(db)
        proc = preflight(exe, db, env, valid_bytes)
        stdout, stderr = decode(proc.stdout), decode(proc.stderr)
        expect(proc.returncode == 1, f"{label}: exit was not 1", failures)
        expect(stdout == "", f"{label}: stdout was not empty", failures)
        expect(
            stderr.strip() == "expected database without SQLite sidecars",
            f"{label}: stderr mismatch",
            failures,
        )
        assert_redacted(stdout, stderr, needles, label, failures)
        assert_unchanged(before, snapshot(db), label, failures)
    finally:
        journal.unlink(missing_ok=True)


def check_readonly(
    exe: str,
    db: Path,
    env: str,
    plan_bytes: bytes,
    needles: list[str],
    failures: list[str],
) -> None:
    label = f"{env} read-only file and directory"
    original_file = stat.S_IMODE(db.stat().st_mode)
    original_dir = stat.S_IMODE(db.parent.stat().st_mode)
    os.chmod(db, 0o444)
    os.chmod(db.parent, 0o555)
    try:
        before = snapshot(db)
        proc = preflight(exe, db, env, plan_bytes)
        after = snapshot(db)
        stdout = decode(proc.stdout)
        stderr = decode(proc.stderr)
        expect(proc.returncode == 0, f"{label}: exit was not 0", failures)
        expect(stderr == "", f"{label}: stderr was not empty", failures)
        report = parse_report(proc, label, failures)
        expect(report.get("ok") is True, f"{label}: ok was not true", failures)
        assert_redacted(stdout, stderr, needles, label, failures)
        assert_unchanged(before, after, label, failures)
    finally:
        os.chmod(db.parent, original_dir)
        os.chmod(db, original_file)


def encode_plan(rows: list[dict[str, str]]) -> bytes:
    return json.dumps(
        {"format": "formalys.sso-mapping-plan.v1", "mappings": rows},
        separators=(",", ":"),
    ).encode("utf-8")


def check_schema9(
    exe: str,
    db: Path,
    env: str,
    plan_bytes: bytes,
    needles: list[str],
    failures: list[str],
) -> None:
    label = f"{env} schema 9 preflight"
    conn = sqlite3.connect(db)
    try:
        conn.execute("DROP TABLE sso_links")
        conn.execute("PRAGMA user_version=9")
        conn.commit()
        if conn.execute("PRAGMA user_version").fetchone()[0] != 9:
            die(f"{label}: could not set schema 9")
    finally:
        conn.close()
    before = snapshot(db)
    proc = preflight(exe, db, env, plan_bytes)
    after = snapshot(db)
    stdout = decode(proc.stdout)
    stderr = decode(proc.stderr)
    expect(proc.returncode == 0, f"{label}: exit was not 0", failures)
    expect(stderr == "", f"{label}: stderr was not empty", failures)
    report = parse_report(proc, label, failures)
    check_report_shape(report, env, 4, 4, 0, label, failures)
    expect(report.get("ok") is True, f"{label}: ok was not true", failures)
    assert_redacted(stdout, stderr, needles, label, failures)
    assert_unchanged(before, after, label, failures)


def check_schema10_link_codes(
    exe: str,
    db: Path,
    env: str,
    needles: list[str],
    failures: list[str],
) -> None:
    conn = sqlite3.connect(db)
    try:
        conn.execute(
            "INSERT INTO sso_links(user,issuer,subject,app,role) VALUES(?,?,?,?,?)",
            ("alice", "https://idp.example.test", "opaque-subject-0001", APP, "designer"),
        )
        conn.commit()
    finally:
        conn.close()
    extra_needles = needles + ["opaque-subject-0001", "opaque-subject-0999"]
    cases = (
        (
            encode_plan(
                [
                    {
                        "issuer": "https://idp.example.test",
                        "subject": "opaque-subject-0001",
                        "user": "bob",
                        "app": APP,
                        "expected_role": "viewer",
                    }
                ]
            ),
            "identity_linked_elsewhere",
            f"{env} identity_linked_elsewhere",
        ),
        (
            encode_plan(
                [
                    {
                        "issuer": "https://idp.example.test",
                        "subject": "opaque-subject-0999",
                        "user": "alice",
                        "app": APP,
                        "expected_role": "designer",
                    }
                ]
            ),
            "user_already_linked",
            f"{env} user_already_linked",
        ),
    )
    for plan_bytes, code, label in cases:
        before = snapshot(db)
        proc = preflight(exe, db, env, plan_bytes)
        after = snapshot(db)
        stdout = decode(proc.stdout)
        stderr = decode(proc.stderr)
        expect(proc.returncode == 1, f"{label}: exit was not 1", failures)
        expect(stderr.strip() == "sso preflight failed", f"{label}: stderr was not the static failure line", failures)
        report = parse_report(proc, label, failures)
        expect(report.get("ok") is False, f"{label}: ok was not false", failures)
        expect(issue_codes(report, 0) == [code], f"{label}: issue codes mismatch", failures)
        assert_redacted(stdout, stderr, extra_needles, label, failures)
        assert_unchanged(before, after, label, failures)


def run_env(exe: str, root: Path, env: str, valid: tuple[bytes, dict[str, Any]], invalid: tuple[bytes, dict[str, Any]], failures: list[str]) -> None:
    work = root / env.lower()
    work.mkdir()
    db = work / "web.db"
    seed_fixture(exe, db, env)
    valid_needles = plan_needles(valid[1])
    invalid_needles = plan_needles(invalid[1])
    check_valid_example(exe, db, env, valid[0], valid_needles, failures)
    check_invalid_example(exe, db, env, invalid[0], invalid_needles, failures)
    if env == "DEV":
        check_strict_and_identity(exe, db, env, valid[0], valid_needles, failures)
        check_existing_sidecar(exe, db, env, valid[0], valid_needles, failures)
        if os.geteuid() != 0:
            check_readonly(exe, db, env, valid[0], valid_needles, failures)
    check_schema10_link_codes(exe, db, env, valid_needles, failures)
    schema9 = work / "schema9.db"
    seed_fixture(exe, schema9, env)
    check_schema9(exe, schema9, env, valid[0], valid_needles, failures)


def main(argv: list[str] | None = None) -> int:
    if not __debug__:
        raise SystemExit("sso-preflight-smoke: run without -O")
    exe = parse_executable(argv)
    if not VALID_PLAN.is_file() or not INVALID_PLAN.is_file():
        die("synthetic example plans were not found")
    valid = load_plan(VALID_PLAN)
    invalid = load_plan(INVALID_PLAN)
    failures: list[str] = []
    with tempfile.TemporaryDirectory(prefix="formalys-sso-preflight-") as tmp:
        root = Path(tmp)
        os.chmod(root, 0o700)
        try:
            for env in ("DEV", "UAT", "PROD"):
                run_env(exe, root, env, valid, invalid, failures)
        except sqlite3.Error:
            die("could not inspect or seed the synthetic database")
    if failures:
        print("summary: fail")
        for reason in failures:
            print(f"  check: {redact(reason)}")
        return 1
    print("PASS sso-preflight: valid/invalid synthetic examples on DEV/UAT/PROD,")
    print("        schema 9 and 10, schema 10 link codes, strict redaction,")
    print("        unchanged fixture DB and sidecars, empty/unknown/trailing input,")
    print("        identity mismatch, sidecar refusal")
    if os.geteuid() == 0:
        print("SKIP permission check while running as root")
    else:
        print("PASS 0444 database in a 0555 directory")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
