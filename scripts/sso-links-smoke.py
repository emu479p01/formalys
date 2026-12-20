#!/usr/bin/env python3
"""Offline synthetic smoke for Formalys 0.28 sso-link-apply/list/revoke.

Runs the real formalys-web binary against a temporary schema-10 database
created by init + issue. Synthetic fixtures only. No network, no live
identity provider, no real data. Never prints issued keys. Checks apply,
redacted list fingerprints, idempotent re-apply, all-or-nothing failure,
preflight link codes, re-issue invalidation, revoke, and that stdout,
stderr and the events table never contain the synthetic issuer or subject.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

REPO = Path(__file__).resolve().parent.parent
LINK_PLAN = REPO / "examples" / "sso-link-plan.json"
REPORT_FORMAT = "formalys.sso-link-report.v1"
LIST_FORMAT = "formalys.sso-link-list.v1"
STORED = "Links stored. SSO login is not enabled in this release."
NOT_STORED = "No links were stored. Fix the failed rows and run sso-preflight again."
INSTANCE = "demo"
ORIGIN = "https://sso.test:8443"
APP = "inventory"
ISSUER = "https://idp.example.test"
SUBJECT_ALICE = "opaque-subject-0101"
SUBJECT_BOB = "opaque-subject-0102"
CLI_TIMEOUT_S = 20
HEX64_RE = re.compile(r"\b[0-9a-f]{64}\b")
FINGERPRINT_RE = re.compile(r"^[0-9a-f]{16}$")
IDENTITY_NEEDLES = (
    ISSUER,
    SUBJECT_ALICE,
    SUBJECT_BOB,
    "idp.example.test",
    "opaque-subject-",
)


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


def fingerprint(issuer: str, subject: str) -> str:
    return hashlib.sha256(issuer.encode("utf-8") + b"\x00" + subject.encode("utf-8")).hexdigest()[:16]


def record_output(
    proc: subprocess.CompletedProcess[bytes],
    outputs: list[tuple[str, str]],
) -> tuple[str, str]:
    stdout = decode(proc.stdout)
    stderr = decode(proc.stderr)
    outputs.append((stdout, stderr))
    return stdout, stderr


def assert_identity_absent(outputs: list[tuple[str, str]], failures: list[str]) -> None:
    for index, (stdout, stderr) in enumerate(outputs):
        combined = stdout + stderr
        expect(HEX64_RE.search(combined) is None, f"output {index}: leaked a 64-hex secret", failures)
        for needle in IDENTITY_NEEDLES:
            expect(
                needle not in combined,
                f"output {index}: leaked a synthetic issuer or subject",
                failures,
            )


def load_plan(path: Path) -> tuple[bytes, dict[str, Any]]:
    raw = path.read_bytes()
    payload = json.loads(raw.decode("utf-8"))
    if not isinstance(payload, dict):
        die(f"example plan is not an object: {path.name}")
    return raw, payload


def encode_plan(rows: list[dict[str, str]]) -> bytes:
    return json.dumps(
        {"format": "formalys.sso-mapping-plan.v1", "mappings": rows},
        separators=(",", ":"),
    ).encode("utf-8")


def cli_ok(proc: subprocess.CompletedProcess[bytes], label: str) -> None:
    if proc.returncode != 0:
        die(f"{label} failed")


def init_db(exe: str, db: Path, env: str, outputs: list[tuple[str, str]]) -> None:
    proc = run_cli(exe, ["init", str(db), INSTANCE, env, ORIGIN])
    record_output(proc, outputs)
    cli_ok(proc, f"init {env}")
    if not db.is_file():
        die(f"init {env} did not create the database")
    conn = sqlite3.connect(db)
    try:
        version = conn.execute("PRAGMA user_version").fetchone()[0]
        if version != 10:
            die(f"init {env} did not create schema 10")
        tables = {
            str(row[0])
            for row in conn.execute(
                "SELECT name FROM sqlite_master WHERE type='table' AND name='sso_links'"
            )
        }
        if "sso_links" not in tables:
            die(f"init {env} did not create sso_links")
    finally:
        conn.close()


def issue(
    exe: str,
    db: Path,
    env: str,
    user: str,
    role: str,
    app: str,
    outputs: list[tuple[str, str]],
) -> None:
    proc = run_cli(exe, ["issue", str(db), INSTANCE, env, ORIGIN, user, role, app])
    key = decode(proc.stdout).strip()
    # Discard the key; it must never be logged. Record only whether a key was issued.
    outputs.append(("", decode(proc.stderr)))
    if proc.returncode != 0 or not HEX64_RE.fullmatch(key):
        die(f"issue failed for a synthetic {role} fixture")


def seed_fixture(exe: str, db: Path, env: str, outputs: list[tuple[str, str]]) -> None:
    init_db(exe, db, env, outputs)
    issue(exe, db, env, "alice", "designer", APP, outputs)
    issue(exe, db, env, "bob", "viewer", APP, outputs)
    issue(exe, db, env, "carol", "viewer", APP, outputs)
    conn = sqlite3.connect(db)
    try:
        if conn.execute("PRAGMA journal_mode").fetchone() != ("delete",):
            die("expected a synthetic database in default rollback-journal mode")
    finally:
        conn.close()


def apply_plan(
    exe: str,
    db: Path,
    env: str,
    plan: bytes,
) -> subprocess.CompletedProcess[bytes]:
    return run_cli(exe, ["sso-link-apply", str(db), INSTANCE, env, ORIGIN], stdin=plan)


def list_links(exe: str, db: Path, env: str) -> subprocess.CompletedProcess[bytes]:
    return run_cli(exe, ["sso-link-list", str(db), INSTANCE, env, ORIGIN])


def revoke_link(exe: str, db: Path, env: str, user: str) -> subprocess.CompletedProcess[bytes]:
    return run_cli(exe, ["sso-link-revoke", str(db), INSTANCE, env, ORIGIN, user])


def preflight(exe: str, db: Path, env: str, plan: bytes) -> subprocess.CompletedProcess[bytes]:
    return run_cli(exe, ["sso-preflight", str(db), INSTANCE, env, ORIGIN], stdin=plan)


def parse_json(proc: subprocess.CompletedProcess[bytes], label: str, failures: list[str]) -> dict[str, Any]:
    try:
        payload = json.loads(decode(proc.stdout))
    except json.JSONDecodeError:
        failures.append(f"{label}: stdout was not JSON")
        return {}
    if not isinstance(payload, dict):
        failures.append(f"{label}: JSON root was not an object")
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


def link_count(db: Path) -> int:
    conn = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
    try:
        return int(conn.execute("SELECT count(*) FROM sso_links").fetchone()[0])
    finally:
        conn.close()


def event_rows(db: Path) -> list[tuple[Any, ...]]:
    conn = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
    try:
        return [tuple(row) for row in conn.execute("SELECT * FROM events ORDER BY id")]
    finally:
        conn.close()


def sso_event_count(db: Path, action: str | None = None) -> int:
    conn = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
    try:
        if action is None:
            return int(
                conn.execute("SELECT count(*) FROM events WHERE action LIKE 'sso.%'").fetchone()[0]
            )
        return int(conn.execute("SELECT count(*) FROM events WHERE action=?", (action,)).fetchone()[0])
    finally:
        conn.close()


def assert_events_redacted(db: Path, label: str, failures: list[str]) -> None:
    blob = json.dumps(event_rows(db), default=str)
    for needle in IDENTITY_NEEDLES:
        expect(needle not in blob, f"{label}: events table contained a synthetic issuer or subject", failures)


def check_apply_success(
    report: dict[str, Any],
    env: str,
    linked: int,
    unchanged: int,
    statuses: tuple[str, ...],
    label: str,
    failures: list[str],
) -> None:
    expect(report.get("ok") is True, f"{label}: ok was not true", failures)
    expect(report.get("format") == REPORT_FORMAT, f"{label}: unexpected report format", failures)
    expect(report.get("read_only") is False, f"{label}: read_only was not false", failures)
    expect(report.get("instance") == INSTANCE, f"{label}: instance mismatch", failures)
    expect(report.get("env") == env, f"{label}: env mismatch", failures)
    expect(report.get("rows_total") == len(statuses), f"{label}: rows_total mismatch", failures)
    expect(
        report.get("counts") == {"linked": linked, "unchanged": unchanged, "failed": 0},
        f"{label}: counts mismatch",
        failures,
    )
    expect(report.get("issue_counts") == {}, f"{label}: issue_counts was not empty", failures)
    expect(report.get("next_step") == STORED, f"{label}: next_step mismatch", failures)
    rows = report.get("rows")
    expect(isinstance(rows, list) and len(rows) == len(statuses), f"{label}: rows length mismatch", failures)
    if isinstance(rows, list):
        for index, status in enumerate(statuses):
            if index < len(rows) and isinstance(rows[index], dict):
                expect(rows[index].get("row") == index, f"{label}: row {index} index mismatch", failures)
                expect(rows[index].get("status") == status, f"{label}: row {index} was not {status}", failures)
                expect(rows[index].get("issues") == [], f"{label}: row {index} had issues", failures)
    dumped = json.dumps(report)
    for leaked in ("alice", "bob", APP, "designer", "viewer"):
        expect(leaked not in dumped, f"{label}: apply report named an account or app", failures)


def check_list(
    payload: dict[str, Any],
    expected: list[tuple[str, str, str]],
    label: str,
    failures: list[str],
) -> None:
    expect(payload.get("format") == LIST_FORMAT, f"{label}: unexpected list format", failures)
    links = payload.get("links")
    expect(isinstance(links, list), f"{label}: links was not a list", failures)
    if not isinstance(links, list):
        return
    expect(len(links) == len(expected), f"{label}: links length mismatch", failures)
    users = [row.get("user") for row in links if isinstance(row, dict)]
    expect(users == sorted(users), f"{label}: links were not sorted by user", failures)
    for index, (user, role, subject) in enumerate(expected):
        if index >= len(links) or not isinstance(links[index], dict):
            continue
        row = links[index]
        expect(row.get("user") == user, f"{label}: link {index} user mismatch", failures)
        expect(row.get("app") == APP, f"{label}: link {index} app mismatch", failures)
        expect(row.get("role") == role, f"{label}: link {index} role mismatch", failures)
        expect(isinstance(row.get("at"), int), f"{label}: link {index} at was not an integer", failures)
        fp = row.get("fingerprint")
        expect(isinstance(fp, str) and FINGERPRINT_RE.fullmatch(fp) is not None, f"{label}: link {index} fingerprint shape", failures)
        expect(fp == fingerprint(ISSUER, subject), f"{label}: link {index} fingerprint mismatch", failures)
        expect("issuer" not in row and "subject" not in row, f"{label}: link {index} exposed raw identity fields", failures)


def run_env(exe: str, root: Path, env: str, plan_bytes: bytes, failures: list[str]) -> None:
    work = root / env.lower()
    work.mkdir()
    outputs: list[tuple[str, str]] = []

    fail_db = work / "fail.db"
    seed_fixture(exe, fail_db, env, outputs)
    failing = encode_plan(
        [
            {
                "issuer": ISSUER,
                "subject": SUBJECT_ALICE,
                "user": "alice",
                "app": APP,
                "expected_role": "designer",
            },
            {
                "issuer": ISSUER,
                "subject": SUBJECT_BOB,
                "user": "bob",
                "app": APP,
                "expected_role": "editor",
            },
        ]
    )
    events_before = sso_event_count(fail_db)
    proc = apply_plan(exe, fail_db, env, failing)
    stdout, stderr = record_output(proc, outputs)
    label = f"{env} failing plan"
    expect(proc.returncode == 1, f"{label}: exit was not 1", failures)
    expect(stderr.strip() == "sso link apply failed", f"{label}: stderr was not the static failure line", failures)
    report = parse_json(proc, label, failures)
    expect(report.get("ok") is False, f"{label}: ok was not false", failures)
    expect(report.get("format") == REPORT_FORMAT, f"{label}: unexpected report format", failures)
    expect(report.get("read_only") is False, f"{label}: read_only was not false", failures)
    expect(
        report.get("counts") == {"linked": 0, "unchanged": 0, "failed": 1},
        f"{label}: counts mismatch",
        failures,
    )
    expect(report.get("next_step") == NOT_STORED, f"{label}: next_step mismatch", failures)
    rows = report.get("rows") if isinstance(report.get("rows"), list) else []
    expect(len(rows) == 2, f"{label}: rows length mismatch", failures)
    if len(rows) >= 1 and isinstance(rows[0], dict):
        expect(rows[0].get("status") == "ready", f"{label}: passing row was not ready", failures)
        expect(rows[0].get("issues") == [], f"{label}: passing row had issues", failures)
    if len(rows) >= 2 and isinstance(rows[1], dict):
        expect(rows[1].get("status") == "failed", f"{label}: failing row was not failed", failures)
    expect(issue_codes(report, 1) == ["role_mismatch"], f"{label}: failing row issue codes mismatch", failures)
    expect(link_count(fail_db) == 0, f"{label}: links were written", failures)
    expect(sso_event_count(fail_db) == events_before, f"{label}: sso events were written", failures)
    assert_events_redacted(fail_db, label, failures)

    db = work / "web.db"
    seed_fixture(exe, db, env, outputs)

    label = f"{env} apply example"
    proc = apply_plan(exe, db, env, plan_bytes)
    stdout, stderr = record_output(proc, outputs)
    expect(proc.returncode == 0, f"{label}: exit was not 0", failures)
    expect(stderr == "", f"{label}: stderr was not empty", failures)
    report = parse_json(proc, label, failures)
    check_apply_success(report, env, 2, 0, ("linked", "linked"), label, failures)
    expect(link_count(db) == 2, f"{label}: stored link count mismatch", failures)
    expect(sso_event_count(db, "sso.link") == 2, f"{label}: sso.link event count mismatch", failures)
    assert_events_redacted(db, label, failures)

    label = f"{env} list"
    proc = list_links(exe, db, env)
    stdout, stderr = record_output(proc, outputs)
    expect(proc.returncode == 0, f"{label}: exit was not 0", failures)
    expect(stderr == "", f"{label}: stderr was not empty", failures)
    listed = parse_json(proc, label, failures)
    check_list(
        listed,
        [("alice", "designer", SUBJECT_ALICE), ("bob", "viewer", SUBJECT_BOB)],
        label,
        failures,
    )

    events_before_rows = event_rows(db)
    label = f"{env} re-apply"
    proc = apply_plan(exe, db, env, plan_bytes)
    stdout, stderr = record_output(proc, outputs)
    expect(proc.returncode == 0, f"{label}: exit was not 0", failures)
    expect(stderr == "", f"{label}: stderr was not empty", failures)
    report = parse_json(proc, label, failures)
    check_apply_success(report, env, 0, 2, ("unchanged", "unchanged"), label, failures)
    expect(link_count(db) == 2, f"{label}: stored link count changed", failures)
    expect(event_rows(db) == events_before_rows, f"{label}: events table changed", failures)
    assert_events_redacted(db, label, failures)

    conflict_identity = encode_plan(
        [
            {
                "issuer": ISSUER,
                "subject": SUBJECT_ALICE,
                "user": "carol",
                "app": APP,
                "expected_role": "viewer",
            }
        ]
    )
    conflict_user = encode_plan(
        [
            {
                "issuer": ISSUER,
                "subject": "opaque-subject-0199",
                "user": "alice",
                "app": APP,
                "expected_role": "designer",
            }
        ]
    )
    extra_needles_outputs_start = len(outputs)
    label = f"{env} preflight identity_linked_elsewhere"
    proc = preflight(exe, db, env, conflict_identity)
    stdout, stderr = record_output(proc, outputs)
    expect(proc.returncode == 1, f"{label}: exit was not 1", failures)
    expect(stderr.strip() == "sso preflight failed", f"{label}: stderr was not the static failure line", failures)
    report = parse_json(proc, label, failures)
    expect(issue_codes(report, 0) == ["identity_linked_elsewhere"], f"{label}: issue codes mismatch", failures)
    expect(link_count(db) == 2, f"{label}: preflight changed stored links", failures)

    label = f"{env} preflight user_already_linked"
    proc = preflight(exe, db, env, conflict_user)
    stdout, stderr = record_output(proc, outputs)
    expect(proc.returncode == 1, f"{label}: exit was not 1", failures)
    expect(stderr.strip() == "sso preflight failed", f"{label}: stderr was not the static failure line", failures)
    report = parse_json(proc, label, failures)
    expect(issue_codes(report, 0) == ["user_already_linked"], f"{label}: issue codes mismatch", failures)
    expect(link_count(db) == 2, f"{label}: preflight changed stored links", failures)
    expect("opaque-subject-0199" not in "".join(stdout + stderr for stdout, stderr in outputs[extra_needles_outputs_start:]), f"{env} preflight leaked a synthetic subject", failures)

    label = f"{env} re-issue different role"
    issue(exe, db, env, "alice", "viewer", APP, outputs)
    conn = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
    try:
        remaining = [tuple(row) for row in conn.execute("SELECT user FROM sso_links ORDER BY user")]
        unlink = conn.execute(
            "SELECT count(*) FROM events WHERE action='sso.unlink' AND target='alice'"
        ).fetchone()[0]
    finally:
        conn.close()
    expect(remaining == [("bob",)], f"{label}: alice link was not removed", failures)
    expect(unlink == 1, f"{label}: sso.unlink event for alice was missing", failures)
    assert_events_redacted(db, label, failures)

    label = f"{env} revoke"
    proc = revoke_link(exe, db, env, "bob")
    stdout, stderr = record_output(proc, outputs)
    expect(proc.returncode == 0, f"{label}: exit was not 0", failures)
    expect(stderr == "", f"{label}: stderr was not empty", failures)
    revoked = parse_json(proc, label, failures)
    expect(revoked == {"ok": True, "user": "bob", "revoked": True}, f"{label}: JSON mismatch", failures)
    expect(link_count(db) == 0, f"{label}: link remained after revoke", failures)
    conn = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
    try:
        unlink_bob = conn.execute(
            "SELECT count(*) FROM events WHERE action='sso.unlink' AND target='bob'"
        ).fetchone()[0]
    finally:
        conn.close()
    expect(unlink_bob == 1, f"{label}: sso.unlink event for bob was missing", failures)

    label = f"{env} revoke repeat"
    proc = revoke_link(exe, db, env, "bob")
    stdout, stderr = record_output(proc, outputs)
    expect(proc.returncode == 1, f"{label}: exit was not 1", failures)
    expect(stdout == "", f"{label}: stdout was not empty", failures)
    expect(stderr.strip() == "no sso link for this user", f"{label}: stderr was not the 404 message", failures)

    label = f"{env} list empty"
    proc = list_links(exe, db, env)
    stdout, stderr = record_output(proc, outputs)
    expect(proc.returncode == 0, f"{label}: exit was not 0", failures)
    listed = parse_json(proc, label, failures)
    expect(listed == {"format": LIST_FORMAT, "links": []}, f"{label}: list was not empty", failures)
    assert_events_redacted(db, label, failures)
    assert_identity_absent(outputs, failures)


def main(argv: list[str] | None = None) -> int:
    if not __debug__:
        raise SystemExit("sso-links-smoke: run without -O")
    exe = parse_executable(argv)
    if not LINK_PLAN.is_file():
        die("synthetic example link plan was not found")
    plan_bytes, plan = load_plan(LINK_PLAN)
    mappings = plan.get("mappings")
    if not isinstance(mappings, list) or len(mappings) != 2:
        die("synthetic example link plan did not contain two mappings")
    failures: list[str] = []
    with tempfile.TemporaryDirectory(prefix="formalys-sso-links-") as tmp:
        root = Path(tmp)
        os.chmod(root, 0o700)
        try:
            for env in ("DEV", "UAT", "PROD"):
                run_env(exe, root, env, plan_bytes, failures)
        except sqlite3.Error:
            die("could not inspect or seed the synthetic database")
    if failures:
        print("summary: fail")
        for reason in failures:
            print(f"  check: {redact(reason)}")
        return 1
    print("PASS sso-links: apply/list/re-apply on DEV/UAT/PROD,")
    print("        failing plan stores nothing, preflight link codes,")
    print("        re-issue unlinks, revoke then 404, redacted events")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
