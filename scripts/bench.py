#!/usr/bin/env python3
"""Local synthetic CLI benchmark. Linux stdlib only. No network, no existing DB."""

from __future__ import annotations

import json
import math
import os
import select
import signal
import statistics
import sys
import tempfile
import time
from pathlib import Path

TRIALS = 3
ACCESS_LOOPS = 20
TIMEOUT_S = 30
INSTANCE = "bench"
URL = "https://bench.test"
APP = "inventory"
ADMIN = "alice"
MEMBER = "bob"


def die(msg: str, code: int = 2) -> None:
    print(msg, file=sys.stderr)
    raise SystemExit(code)


def p95(values: list[float]) -> float:
    ordered = sorted(values)
    idx = min(len(ordered) - 1, max(0, math.ceil(0.95 * len(ordered)) - 1))
    return ordered[idx]


def run_proc(exe: str, args: list[str]) -> dict:
    out_r, out_w = os.pipe()
    err_r, err_w = os.pipe()
    t0 = time.perf_counter()
    pid = os.fork()
    if pid == 0:
        try:
            os.close(out_r)
            os.close(err_r)
            os.dup2(out_w, 1)
            os.dup2(err_w, 2)
            os.close(out_w)
            os.close(err_w)
            os.execv(exe, [exe, *args])
        except Exception:
            os._exit(127)
    os.close(out_w)
    os.close(err_w)
    stdout_buf = bytearray()
    stderr_buf = bytearray()
    open_fds = {out_r: stdout_buf, err_r: stderr_buf}
    deadline = t0 + TIMEOUT_S
    timed_out = False
    while open_fds:
        remain = deadline - time.perf_counter()
        if remain <= 0:
            timed_out = True
            os.kill(pid, signal.SIGKILL)
            break
        ready, _, _ = select.select(list(open_fds), [], [], min(remain, 0.2))
        for fd in ready:
            chunk = os.read(fd, 65536)
            if chunk:
                open_fds[fd].extend(chunk)
            else:
                os.close(fd)
                del open_fds[fd]
    for fd in list(open_fds):
        os.close(fd)
    _, status, ru = os.wait4(pid, 0)
    wall = time.perf_counter() - t0
    if os.WIFEXITED(status):
        code = os.WEXITSTATUS(status)
    elif os.WIFSIGNALED(status):
        code = 128 + os.WTERMSIG(status)
    else:
        code = 1
    if timed_out:
        code = 124
    return {
        "code": code,
        "stdout": stdout_buf.decode("utf-8", "replace"),
        "stderr": stderr_buf.decode("utf-8", "replace"),
        "wall": wall,
        "cpu": float(ru.ru_utime) + float(ru.ru_stime),
        "rss_kb": int(ru.ru_maxrss),
    }


def cli(exe: str, db: str, actor: str, command: str, app: str, extra: list[str] | None = None) -> dict:
    return run_proc(exe, [db, INSTANCE, URL, actor, command, app, *(extra or [])])


def write_pkg(path: Path, version: int, title: str) -> None:
    body = {"schema": 1, "app": APP, "version": version, "title": title}
    path.write_text(json.dumps(body, separators=(",", ":")), encoding="utf-8")


def expect(ok: bool, reason: str, failures: list[str]) -> None:
    if not ok:
        failures.append(reason)


def identity_ok(stderr: str) -> bool:
    return "DEV" in stderr and INSTANCE in stderr and "bench.test" in stderr


def audit_rejected(row: object, raw: str) -> bool:
    if isinstance(row, dict):
        if row.get("ok") in (False, 0, "0", "false", "rejected"):
            return True
        detail = str(row.get("detail", "")).lower()
        result = str(row.get("result", "")).lower()
        if detail == "rejected" or result in {"rejected", "fail", "error"}:
            return True
    return "rejected" in raw.lower()


def trial(exe: str) -> dict:
    failures: list[str] = []
    samples: list[dict] = []
    with tempfile.TemporaryDirectory(prefix="formalys-bench-") as tmp:
        root = Path(tmp)
        db = str(root / "sandbox.sqlite")
        pkg1 = root / "v1.json"
        pkg2 = root / "v2.json"
        write_pkg(pkg1, 1, "Inventory")
        write_pkg(pkg2, 2, "Inventory v2")
        if Path(db).exists():
            die("refusing existing database path")

        def step(actor: str, command: str, app: str, extra: list[str] | None = None) -> dict:
            rec = cli(exe, db, actor, command, app, extra)
            samples.append(rec)
            expect(identity_ok(rec["stderr"]), f"{command}: missing DEV identity on stderr", failures)
            return rec

        init = step("operator", "init", "system")
        expect(init["code"] == 0, "init failed", failures)
        created = step("operator", "create", APP, [ADMIN])
        expect(created["code"] == 0, "create failed", failures)
        granted = step(ADMIN, "grant", APP, [MEMBER])
        expect(granted["code"] == 0, "grant failed", failures)
        self_grant = step(ADMIN, "grant", APP, [ADMIN])
        expect(self_grant["code"] != 0, "self-grant should fail", failures)
        access = step(ADMIN, "access", APP)
        expect(access["code"] == 0 and access["stdout"].strip() != "", "admin access failed", failures)
        member_access = step(MEMBER, "access", APP)
        expect(member_access["code"] == 0, "member access failed", failures)

        preview1 = step("deployer", "preview", APP, [str(pkg1)])
        token1 = preview1["stdout"].strip()
        expect(preview1["code"] == 0 and token1 and "\n" not in token1, "preview v1 failed", failures)
        apply1 = step("deployer", "apply", APP, [str(pkg1), token1])
        expect(apply1["code"] == 0, "apply v1 failed", failures)

        preview2 = step("deployer", "preview", APP, [str(pkg2)])
        token2 = preview2["stdout"].strip()
        expect(preview2["code"] == 0 and token2 and "\n" not in token2, "preview v2 failed", failures)
        apply2 = step("deployer", "apply", APP, [str(pkg2), token2])
        expect(apply2["code"] == 0, "apply v2 failed", failures)

        rev = "2"
        for token in apply2["stdout"].replace(",", " ").split():
            if token.isdigit():
                rev = token
        rolled = step("deployer", "rollback", APP, [rev])
        expect(rolled["code"] == 0, "rollback failed", failures)

        audit = step("auditor", "audit", APP)
        expect(audit["code"] == 0, "audit failed", failures)
        lines = [ln for ln in audit["stdout"].splitlines() if ln.strip()]
        parsed = []
        for ln in lines:
            try:
                parsed.append(json.loads(ln))
            except json.JSONDecodeError:
                failures.append("audit line is not JSON")
                break
        expect(len(parsed) >= 1, "audit produced no JSON lines", failures)
        expect(any(audit_rejected(row, ln) for row, ln in zip(parsed, lines)), "audit missing rejected command", failures)

        for _ in range(ACCESS_LOOPS):
            looped = step(MEMBER, "access", APP)
            expect(looped["code"] == 0, "looped access failed", failures)

        expect(Path(db).is_file(), "temp database was not created", failures)

    successes = [s for s in samples if s["code"] == 0]
    walls = [s["wall"] for s in successes]
    cpu_ok = sum(s["cpu"] for s in successes)
    rss_vals = [s["rss_kb"] for s in samples]
    wall_total = sum(s["wall"] for s in samples)
    n_ok = len(successes)
    return {
        "failures": failures,
        "successes": n_ok,
        "ops": len(samples),
        "wall_s": wall_total,
        "cpu_s_per_success": (cpu_ok / n_ok) if n_ok else None,
        "peak_rss_kb": max(rss_vals) if rss_vals else None,
        "p95_s": p95(walls) if walls else None,
        "throughput": (n_ok / wall_total) if wall_total else None,
        "ok": not failures and n_ok > 0,
    }


def fmt(value: float | None, digits: int = 6) -> str:
    return "n/a" if value is None else f"{value:.{digits}f}"


def main(argv: list[str]) -> int:
    if sys.platform != "linux":
        die("this benchmark runs on Linux only")
    if len(argv) != 2 or argv[1] in {"-h", "--help"}:
        print("usage: bench.py EXECUTABLE", file=sys.stderr)
        print("local synthetic tempdir CLI benchmark; 3 trials; no network; no existing DB", file=sys.stderr)
        return 2 if len(argv) != 2 else 0
    exe = os.path.abspath(argv[1])
    if not os.path.isfile(exe) or not os.access(exe, os.X_OK):
        die(f"executable not found or not executable: {exe}")

    print("formalys local synthetic benchmark")
    print("scope: local tempdir only; no network; no existing database")
    print(f"executable: {exe}")
    print(f"trials: {TRIALS}")

    results = []
    for i in range(1, TRIALS + 1):
        result = trial(exe)
        results.append(result)
        status = "pass" if result["ok"] else "fail"
        print(
            f"trial {i}: {status} successes={result['successes']}/{result['ops']} "
            f"wall_s={fmt(result['wall_s'])} cpu_s_per_success={fmt(result['cpu_s_per_success'])} "
            f"peak_rss_kb={result['peak_rss_kb']} p95_s={fmt(result['p95_s'])} "
            f"throughput_ops_s={fmt(result['throughput'])}"
        )
        for reason in result["failures"]:
            print(f"  correctness: {reason}")

    cpu = [r["cpu_s_per_success"] for r in results if r["cpu_s_per_success"] is not None]
    rss = [r["peak_rss_kb"] for r in results if r["peak_rss_kb"] is not None]
    p95s = [r["p95_s"] for r in results if r["p95_s"] is not None]
    thr = [r["throughput"] for r in results if r["throughput"] is not None]
    all_ok = all(r["ok"] for r in results)
    print("summary:")
    print(f"  correctness: {'pass' if all_ok else 'fail'}")
    if cpu:
        print(f"  cpu_seconds_per_success median={fmt(statistics.median(cpu))} range={fmt(min(cpu))}-{fmt(max(cpu))}")
    if rss:
        print(f"  peak_rss_kb_per_process median={statistics.median(rss):.0f} max={max(rss)}")
    if p95s:
        print(f"  p95_s median={fmt(statistics.median(p95s))} range={fmt(min(p95s))}-{fmt(max(p95s))}")
    if thr:
        print(f"  throughput_ops_s median={fmt(statistics.median(thr))} range={fmt(min(thr))}-{fmt(max(thr))}")
    return 0 if all_ok else 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
