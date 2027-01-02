#!/usr/bin/env python3
# Formalys 1.0 signed-release runner. Python 3 stdlib only.
# OpenSSL CLI verifies Ed25519. No environment or CLI key override.
from __future__ import print_function

import argparse
import contextlib
import ctypes
import errno
import fcntl
import gzip
import hashlib
import ipaddress
import json
import os
import re
import select
import shutil
import signal
import socket
import sqlite3
import stat
import struct
import subprocess
import sys
import tempfile
import threading
import time
from contextlib import contextmanager
from urllib.parse import quote, urlparse

RUNNER_VERSION = "1.0.0"
PROJECT = "formalys"
TARGET = "x86_64-unknown-linux-musl"
REPO = "emu479p01/formalys"
TRUSTED_KEYS = {
    "781da968342b1480": "781da968342b14803b90549c881e38b57b4570c65c771144a52e5b42c10943b8",
}
ALLOWED_HOSTS = frozenset(
    (
        "api.github.com",
        "github.com",
        "objects.githubusercontent.com",
        "release-assets.githubusercontent.com",
    )
)
MAX_MANIFEST = 64 * 1024
MAX_SIG = 64
MAX_BINARY = 64 * 1024 * 1024
MAX_BUNDLE = 80 * 1024 * 1024
MAX_META = 64 * 1024
MAX_NOTES = 4096
MAX_REDIRECTS = 5
CONNECT_TIMEOUT = 10
TOTAL_TIMEOUT = 120
VERSION_RE = re.compile(r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$")
HEX40_RE = re.compile(r"^[0-9a-f]{40}$")
HEX64_RE = re.compile(r"^[0-9a-f]{64}$")
KEY_ID_RE = re.compile(r"^[0-9a-f]{16}$")
TXID_RE = re.compile(r"^[0-9a-f]{16}$")
MANIFEST_KEYS = (
    "format",
    "project",
    "tag",
    "version",
    "commit",
    "target",
    "key_id",
    "min_runner",
    "schema",
    "notes",
    "files",
    "oci",
)
FILE_KEYS = ("name", "size", "sha256")
SCHEMA_KEYS = ("input_min", "input_max", "output")
OCI_KEYS = ("repository", "digest")
RELEASE_JSON_KEYS = ("version", "sha256", "source", "installed_at")
CURRENT_KEYS = ("format", "current", "previous", "highest_healthy", "pending")
PENDING_KEYS = ("txid", "phase", "target", "from", "snapshot")
PHASES = ("prepared", "trial", "restoring")
DIR_FLAGS = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
FILE_FLAGS = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
UPDATE_SOCK_NAME = "update.sock"
MAX_REQUEST = 4 * 1024
MAX_REPLY = 16 * 1024
ADMIT_TIMEOUT = 2
UPLOAD_IDLE = 10
UPLOAD_TOTAL = 120
ID_MAX_AGE = 600
ID_FUTURE = 60
PROBE_SECONDS = 30
STOP_SECONDS = 10
DISK_RESERVE = 64 * 1024 * 1024
# Held back while a transaction is pending and deleted when it has to be taken
# back, so a full disk still has room for the recovery record and log.
RECOVERY_RESERVE = 4 * 1024 * 1024
# A second copy of the old database, ready to be renamed over the live one.
WAY_BACK = "rollback.db"
RESERVE_FILE = "reserve"
STAGED_LIMIT = 20
BACKUP_NAME_RE = re.compile(r"^formalys-[0-9]{8}T[0-9]{6}Z(-[0-9]+)?$")
# One offline `instance backup-*` command: hashing and copying a large set.
INSTANCE_TIMEOUT = 3600
# `instance backup-create` wants this much free space beyond the data it copies.
BACKUP_RESERVE = 256 * 1024 * 1024
FEATURES = ("restore", "delete_staged")
# A release directory takes this name before it is removed, so it is never read again.
DELETED_PREFIX = ".delete-"
# The folders of data files that a backup set holds and a restore adds to.
DATA_TREES = ("files", "archive", "fonts")
ID_RE = re.compile(r"^(0|[1-9][0-9]*)-[0-9a-f]{32}$")
ACTOR_RE = re.compile(r"^[a-z][a-z0-9_-]{0,47}$")
REQUEST_KEYS = ("v", "id", "op", "actor", "args")
ACTOR_KEYS = ("account_id",)
JOB_OPS = ("check", "fetch", "upload", "apply", "rollback", "restore", "delete")
ALL_OPS = ("status",) + JOB_OPS
JOB_STATES = ("queued", "running", "succeeded", "failed", "restored")
JOB_PHASES = (
    "queued",
    "checking",
    "downloading",
    "verifying",
    "preparing",
    "stopping",
    "safety_backup",
    "snapshot",
    "trial",
    "restoring",
    "deleting",
    "done",
)
ERROR_CODES = frozenset(
    (
        "forbidden",
        "not_found",
        "too_large",
        "unsupported_media",
        "bad_request",
        "id_expired",
        "busy",
        "id_conflict",
        "stale_selection",
        "timeout",
        "unavailable",
        "unsupported_protocol",
        "storage",
        "network",
        "certificates",
        "rate_limited",
        "verification",
        "incompatible",
        "downgrade",
        "legacy_target",
        "no_space",
        "interrupted",
        "snapshot_failed",
        "trial_failed",
        "recovery_failed",
        "backup_invalid",
        "archive_conflict",
        "in_use",
    )
)
WORKER_CODES = frozenset(
    (
        "timeout",
        "network",
        "certificates",
        "rate_limited",
        "verification",
        "incompatible",
        "downgrade",
        "legacy_target",
        "stale_selection",
        "forbidden",
        "no_space",
        "storage",
        "interrupted",
        "snapshot_failed",
        "trial_failed",
        "recovery_failed",
        "backup_invalid",
        "archive_conflict",
        "unsupported_protocol",
        "busy",
        "in_use",
        "not_found",
    )
)
PEERCRED_FMT = "3i"
SO_PEERCRED = getattr(socket, "SO_PEERCRED", 17)


class RunnerError(Exception):
    def __init__(self, message, code=1):
        Exception.__init__(self, message)
        self.code = code


class NetworkError(RunnerError):
    def __init__(self, message, update_code="network"):
        RunnerError.__init__(self, message, 4)
        self.update_code = update_code


class VerifyError(RunnerError):
    def __init__(self, message):
        RunnerError.__init__(self, message, 5)


class ReleaseError(RunnerError):
    """A release that may not be deleted, with the code the page explains."""

    def __init__(self, message, update_code):
        RunnerError.__init__(self, message)
        self.update_code = update_code


def die(message, code=1):
    raise RunnerError(message, code)


def utc_now():
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())


def parse_version(text):
    if not isinstance(text, str) or not VERSION_RE.fullmatch(text):
        die("invalid version")
    parts = text.split(".")
    if any(len(p) > 9 for p in parts):
        die("invalid version")
    return tuple(int(p) for p in parts)


def version_gt(a, b):
    return parse_version(a) > parse_version(b)


def version_ge(a, b):
    return parse_version(a) >= parse_version(b)


def sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


def sha256_file(path):
    digest = hashlib.sha256()
    fd = os.open(path, FILE_FLAGS)
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode):
            die("not a regular file: %s" % path)
        while True:
            chunk = os.read(fd, 1024 * 1024)
            if not chunk:
                break
            digest.update(chunk)
    finally:
        os.close(fd)
    return digest.hexdigest()


def fsync_path(path):
    fd = os.open(path, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def fsync_dir(path):
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def ensure_dir(path, mode=0o700):
    if os.path.lexists(path):
        st = os.lstat(path)
        if stat.S_ISLNK(st.st_mode) or not stat.S_ISDIR(st.st_mode):
            die("unsafe directory: %s" % path)
    else:
        os.mkdir(path, mode)
    os.chmod(path, mode)


def refuse_symlink(path, what):
    if os.path.lexists(path) and os.path.islink(path):
        die("%s is a symlink" % what)


def read_regular(path, max_size, what):
    refuse_symlink(path, what)
    try:
        fd = os.open(path, FILE_FLAGS)
    except OSError:
        die("%s is missing or unreadable" % what)
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode):
            die("%s is not a regular file" % what)
        if st.st_size > max_size:
            die("%s exceeds size limit" % what)
        data = b""
        remaining = max_size + 1
        while remaining > 0:
            chunk = os.read(fd, min(1024 * 1024, remaining))
            if not chunk:
                break
            data += chunk
            remaining -= len(chunk)
        if len(data) > max_size:
            die("%s exceeds size limit" % what)
        return data
    finally:
        os.close(fd)


# Test builds only (FORMALYS_TEST_ENOSPC): the disk is full from a chosen point.
# Small records fit again once the reserve has been deleted; a log line never does.
_test_disk = {"full": False, "freed": False}


def test_disk_full(small=False):
    if _test_disk["full"] and not (small and _test_disk["freed"]):
        raise OSError(errno.ENOSPC, os.strerror(errno.ENOSPC))


def write_regular(path, data, mode):
    test_disk_full(small=True)
    tmp = path + ".tmp"
    if os.path.lexists(tmp):
        os.remove(tmp)
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, mode)
    try:
        with os.fdopen(os.dup(fd), "wb") as stream:
            stream.write(data)
            stream.flush()
        os.fsync(fd)
    finally:
        os.close(fd)
    os.chmod(tmp, mode)
    os.rename(tmp, path)
    os.chmod(path, mode)
    fsync_path(path)
    fsync_dir(os.path.dirname(path) or ".")


def copy_regular(src, dest, mode, max_size, expect_sha=None):
    test_disk_full()
    refuse_symlink(src, "source")
    fd_in = os.open(src, FILE_FLAGS)
    try:
        st = os.fstat(fd_in)
        if not stat.S_ISREG(st.st_mode):
            die("source is not a regular file")
        if st.st_size > max_size:
            die("source exceeds size limit")
        tmp = dest + ".tmp"
        if os.path.lexists(tmp):
            os.remove(tmp)
        fd_out = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, mode)
        digest = hashlib.sha256()
        total = 0
        with os.fdopen(fd_out, "wb") as target:
            while True:
                chunk = os.read(fd_in, 1024 * 1024)
                if not chunk:
                    break
                total += len(chunk)
                if total > max_size:
                    die("source exceeds size limit")
                digest.update(chunk)
                target.write(chunk)
            target.flush()
            os.fsync(target.fileno())
        got = digest.hexdigest()
        if expect_sha and got != expect_sha:
            os.remove(tmp)
            die("copied bytes do not match the recorded digest")
        os.chmod(tmp, mode)
        os.rename(tmp, dest)
        os.chmod(dest, mode)
        fsync_path(dest)
        fsync_dir(os.path.dirname(dest) or ".")
        return got, total
    finally:
        os.close(fd_in)


def no_duplicate_pairs(pairs):
    out = {}
    for key, value in pairs:
        if key in out:
            raise VerifyError("duplicate JSON key")
        out[key] = value
    return out


def load_json_strict(data, what):
    if not isinstance(data, (bytes, bytearray)):
        die("%s is not bytes" % what)
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        raise VerifyError("%s is not UTF-8" % what)
    try:
        return json.loads(text, object_pairs_hook=no_duplicate_pairs)
    except VerifyError:
        raise
    except (ValueError, RecursionError):
        raise VerifyError("%s is not valid JSON" % what)


def require_keys(obj, keys, what):
    if not isinstance(obj, dict):
        raise VerifyError("%s must be an object" % what)
    got = set(obj.keys())
    want = set(keys)
    if got != want:
        raise VerifyError("%s has missing or unknown keys" % what)


def require_int(value, what):
    if isinstance(value, bool) or not isinstance(value, int):
        raise VerifyError("%s must be an integer" % what)
    return value


def require_str(value, what):
    if not isinstance(value, str):
        raise VerifyError("%s must be a string" % what)
    return value


def pem_der_sha256(pem_bytes):
    lines = []
    for raw in pem_bytes.decode("ascii", "strict").splitlines():
        line = raw.strip()
        if not line or line.startswith("-----"):
            continue
        lines.append(line)
    if not lines:
        raise VerifyError("public key PEM is empty")
    import base64

    try:
        der = base64.b64decode("".join(lines), validate=True)
    except Exception:
        raise VerifyError("public key PEM is invalid")
    return hashlib.sha256(der).hexdigest(), der


def kit_paths(kit):
    kit = os.path.realpath(kit)
    return {
        "kit": kit,
        "runner": os.path.join(kit, "formalys-runner.py"),
        "bundled": os.path.join(kit, "formalys-web"),
        "keys": os.path.join(kit, "release-keys"),
        "build_info": os.path.join(kit, "build-info.json"),
    }


def load_allowlist(kit):
    paths = kit_paths(kit)
    allow = dict(TRUSTED_KEYS)
    info_path = paths["build_info"]
    if os.path.lexists(info_path):
        refuse_symlink(info_path, "build-info.json")
        st = os.lstat(info_path)
        if not stat.S_ISREG(st.st_mode):
            die("build-info.json is not a regular file")
        data = read_regular(info_path, MAX_META, "build-info.json")
        info = load_json_strict(data, "build-info.json")
        if not isinstance(info, dict):
            die("build-info.json must be an object")
        if info.get("test-build") is True:
            keys = info.get("test-keys")
            if not isinstance(keys, dict) or not keys:
                die("test-build is missing test-keys")
            for key_id, digest in keys.items():
                if not KEY_ID_RE.fullmatch(str(key_id)) or not HEX64_RE.fullmatch(str(digest)):
                    die("test-keys entry is invalid")
                allow[str(key_id)] = str(digest)
        elif "test-keys" in info:
            die("test-keys require test-build")
    return allow


def load_pubkey(kit, key_id, allow):
    if key_id not in allow:
        raise VerifyError("manifest key_id is not in the trusted allowlist")
    pem_path = os.path.join(kit_paths(kit)["keys"], key_id + ".pem")
    pem = read_regular(pem_path, 4096, "release public key")
    digest, _der = pem_der_sha256(pem)
    if digest != allow[key_id]:
        raise VerifyError("release public key fingerprint does not match the allowlist")
    if digest[:16] != key_id:
        raise VerifyError("release public key id does not match the fingerprint")
    return pem_path


def openssl_verify(pem_path, manifest_path, sig_path):
    openssl = shutil.which("openssl")
    if not openssl:
        die("missing required command: openssl")
    proc = subprocess.run(
        [
            openssl,
            "pkeyutl",
            "-verify",
            "-rawin",
            "-pubin",
            "-inkey",
            pem_path,
            "-in",
            manifest_path,
            "-sigfile",
            sig_path,
        ],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    if proc.returncode != 0:
        raise VerifyError("manifest signature verification failed")


def expected_binary_name(version):
    return "formalys-web-%s-linux-x86_64" % version


def expected_kit_names(version):
    return (
        expected_binary_name(version),
        "formalys-home-%s-linux-x86_64.tar.gz" % version,
        "formalys-compose-%s-linux-x86_64.tar.gz" % version,
        "SHA256SUMS",
        "formalys-home-%s-linux-x86_64.tar.gz.sha256" % version,
        "formalys-compose-%s-linux-x86_64.tar.gz.sha256" % version,
    )


def parse_manifest(data, expect_version=None):
    obj = load_json_strict(data, "manifest")
    require_keys(obj, MANIFEST_KEYS, "manifest")
    if require_int(obj["format"], "format") != 1:
        raise VerifyError("unsupported manifest format")
    if require_str(obj["project"], "project") != PROJECT:
        raise VerifyError("manifest project mismatch")
    version = require_str(obj["version"], "version")
    parse_version(version)
    tag = require_str(obj["tag"], "tag")
    if tag != "v" + version:
        raise VerifyError("manifest tag does not match version")
    if expect_version and version != expect_version:
        raise VerifyError("manifest version mismatch")
    commit = require_str(obj["commit"], "commit")
    if not HEX40_RE.fullmatch(commit):
        raise VerifyError("manifest commit is invalid")
    if require_str(obj["target"], "target") != TARGET:
        raise VerifyError("manifest target mismatch")
    key_id = require_str(obj["key_id"], "key_id")
    if not KEY_ID_RE.fullmatch(key_id):
        raise VerifyError("manifest key_id is invalid")
    min_runner = require_str(obj["min_runner"], "min_runner")
    parse_version(min_runner)
    if version_gt(min_runner, RUNNER_VERSION):
        raise VerifyError("release requires a newer runner")
    schema = obj["schema"]
    require_keys(schema, SCHEMA_KEYS, "schema")
    input_min = require_int(schema["input_min"], "schema.input_min")
    input_max = require_int(schema["input_max"], "schema.input_max")
    output = require_int(schema["output"], "schema.output")
    if input_min < 1 or input_max < input_min or output < 1:
        raise VerifyError("manifest schema range is invalid")
    notes = require_str(obj["notes"], "notes")
    if len(notes) > MAX_NOTES or "\x00" in notes:
        raise VerifyError("manifest notes are invalid")
    files = obj["files"]
    if not isinstance(files, list) or not files:
        raise VerifyError("manifest files must be a non-empty array")
    seen = set()
    binary = None
    allowed_names = set(expected_kit_names(version))
    for entry in files:
        require_keys(entry, FILE_KEYS, "manifest file")
        name = require_str(entry["name"], "file name")
        if name != os.path.basename(name) or name in (".", "..") or "/" in name:
            raise VerifyError("manifest file name is invalid")
        if name not in allowed_names:
            raise VerifyError("manifest file name is not constructed by the runner")
        if name in seen:
            raise VerifyError("duplicate manifest file name")
        seen.add(name)
        size = require_int(entry["size"], "file size")
        digest = require_str(entry["sha256"], "file sha256")
        if name == expected_binary_name(version):
            if size < 1 or size > MAX_BINARY:
                raise VerifyError("manifest file size is invalid")
        elif size < 1 or size > MAX_BUNDLE:
            raise VerifyError("manifest file size is invalid")
        if not HEX64_RE.fullmatch(digest):
            raise VerifyError("manifest file sha256 is invalid")
        if name == expected_binary_name(version):
            binary = {"name": name, "size": size, "sha256": digest}
    if binary is None:
        raise VerifyError("manifest is missing the application binary")
    oci = obj["oci"]
    if oci is not None:
        require_keys(oci, OCI_KEYS, "oci")
        repo = require_str(oci["repository"], "oci.repository")
        digest = require_str(oci["digest"], "oci.digest")
        if repo != "ghcr.io/emu479p01/formalys":
            raise VerifyError("manifest oci repository mismatch")
        if not digest.startswith("sha256:") or not HEX64_RE.fullmatch(digest[7:]):
            raise VerifyError("manifest oci digest is invalid")
    return {
        "raw": data,
        "obj": obj,
        "version": version,
        "key_id": key_id,
        "schema": schema,
        "binary": binary,
        "min_runner": min_runner,
    }


def verify_signed_release(kit, manifest_bytes, sig_bytes, binary_bytes, expect_version=None):
    if len(sig_bytes) != MAX_SIG:
        raise VerifyError("signature must be 64 bytes")
    if len(manifest_bytes) > MAX_MANIFEST:
        raise VerifyError("manifest exceeds size limit")
    if len(binary_bytes) > MAX_BINARY:
        raise VerifyError("executable exceeds size limit")
    parsed = parse_manifest(manifest_bytes, expect_version)
    allow = load_allowlist(kit)
    pem_path = load_pubkey(kit, parsed["key_id"], allow)
    tmp = tempfile.mkdtemp(prefix="formalys-verify-")
    try:
        os.chmod(tmp, 0o700)
        man_path = os.path.join(tmp, "manifest.json")
        sig_path = os.path.join(tmp, "manifest.sig")
        write_regular(man_path, manifest_bytes, 0o600)
        write_regular(sig_path, sig_bytes, 0o600)
        openssl_verify(pem_path, man_path, sig_path)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    binary = parsed["binary"]
    if len(binary_bytes) != binary["size"]:
        raise VerifyError("executable size does not match the manifest")
    if sha256_bytes(binary_bytes) != binary["sha256"]:
        raise VerifyError("executable digest does not match the manifest")
    return parsed


def host_allowed(url):
    parsed = urlparse(url)
    if parsed.scheme != "https":
        return False
    if parsed.username or parsed.password or parsed.port not in (None, 443):
        return False
    host = (parsed.hostname or "").lower()
    return host in ALLOWED_HOSTS


# curl exit codes: 60 = the server certificate could not be verified,
# 77 = the CA certificate file is missing or unreadable.
CURL_CERTIFICATE_EXITS = (60, 77)


def curl_failure(returncode, stderr, host):
    code = "certificates" if returncode in CURL_CERTIFICATE_EXITS else "network"
    detail = " ".join(stderr.decode("utf-8", "replace").split())[:200]
    return NetworkError("download failed from %s: curl exit %s %s" % (host, returncode, detail), code)


def http_failure(status, headers, host):
    # GitHub answers 429, or 403 with no requests left, when this address asked too often.
    spent = re.search(r"(?im)^x-ratelimit-remaining:\s*0\s*$|^retry-after:", headers) is not None
    limited = status == "429" or (status == "403" and spent)
    return NetworkError(
        "download returned HTTP %s from %s" % (status, host),
        "rate_limited" if limited else "network",
    )


def curl_fetch(url, dest, max_size):
    if not host_allowed(url):
        raise NetworkError("download URL host is not allowed")
    curl = shutil.which("curl")
    if not curl:
        die("missing required command: curl")
    current = url
    for _hop in range(MAX_REDIRECTS + 1):
        if not host_allowed(current):
            raise NetworkError("redirect host is not allowed")
        header_fd, header_path = tempfile.mkstemp(prefix="formalys-hdr-")
        os.close(header_fd)
        body_tmp = dest + ".part"
        try:
            proc = subprocess.run(
                [
                    curl,
                    "-q",
                    "--proto",
                    "=https",
                    "--proto-redir",
                    "=https",
                    "--max-redirs",
                    "0",
                    "--silent",
                    "--show-error",
                    "--connect-timeout",
                    str(CONNECT_TIMEOUT),
                    "--max-time",
                    str(TOTAL_TIMEOUT),
                    "--max-filesize",
                    str(max_size),
                    "-D",
                    header_path,
                    "-o",
                    body_tmp,
                    "-w",
                    "%{http_code}",
                    "--",
                    current,
                ],
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            if proc.returncode != 0:
                raise curl_failure(proc.returncode, proc.stderr, urlparse(current).hostname)
            code = proc.stdout.decode("ascii", "replace").strip()
            headers = read_regular(header_path, MAX_META, "response headers")
            if code in ("301", "302", "303", "307", "308"):
                location = None
                for line in headers.decode("iso-8859-1", "replace").splitlines():
                    if line.lower().startswith("location:"):
                        location = line.split(":", 1)[1].strip()
                        break
                if not location:
                    raise NetworkError("redirect is missing Location")
                if location.startswith("/"):
                    parsed = urlparse(current)
                    location = "https://%s%s" % (parsed.hostname, location)
                current = location
                if os.path.lexists(body_tmp):
                    os.remove(body_tmp)
                continue
            if code != "200":
                raise http_failure(
                    code, headers.decode("iso-8859-1", "replace"), urlparse(current).hostname
                )
            data = read_regular(body_tmp, max_size, "download")
            write_regular(dest, data, 0o600)
            return data
        finally:
            if os.path.lexists(header_path):
                os.remove(header_path)
            if os.path.lexists(body_tmp):
                os.remove(body_tmp)
    raise NetworkError("too many redirects")


def read_stdin_bounded(max_size):
    data = b""
    while True:
        chunk = sys.stdin.buffer.read(1024 * 1024)
        if not chunk:
            break
        data += chunk
        if len(data) > max_size:
            die("stdin exceeds size limit")
    return data


def gunzip_bounded(data, max_out):
    if len(data) > MAX_BUNDLE:
        die("offline bundle exceeds size limit")
    tmp_in = tempfile.NamedTemporaryFile(prefix="formalys-gz-", delete=False)
    try:
        tmp_in.write(data)
        tmp_in.close()
        with gzip.open(tmp_in.name, "rb") as gz:
            out = gz.read(max_out + 1)
        if len(out) > max_out:
            die("decompressed bundle exceeds size limit")
        return out
    except (OSError, EOFError, gzip.BadGzipFile):
        die("offline bundle is not valid gzip")
    finally:
        os.remove(tmp_in.name)


def parse_octal(field, what):
    text = field.split(b"\x00", 1)[0].strip()
    if not text:
        return 0
    if any(c not in b"01234567" for c in text):
        die("ustar %s is invalid" % what)
    return int(text, 8)


def parse_ustar_bundle(raw):
    max_plain = MAX_MANIFEST + MAX_SIG + MAX_BINARY + 512 * 8
    data = gunzip_bounded(raw, max_plain)
    if len(data) < 512 * 5:
        die("offline bundle is truncated")
    offset = 0
    members = []
    while offset + 512 <= len(data):
        header = data[offset : offset + 512]
        offset += 512
        if header == b"\x00" * 512:
            if offset + 512 <= len(data) and data[offset : offset + 512] == b"\x00" * 512:
                rest = data[offset + 512 :]
                if rest.strip(b"\x00"):
                    die("offline bundle has trailing data")
                break
            die("offline bundle is truncated")
        if header[257:263] != b"ustar\x00" and header[257:263] != b"ustar ":
            die("offline bundle is not ustar")
        try:
            name = header[0:100].split(b"\x00", 1)[0].decode("ascii", "strict")
        except UnicodeDecodeError:
            raise VerifyError("offline bundle member name is not ASCII")
        prefix = header[345:500].split(b"\x00", 1)[0]
        if prefix:
            die("ustar prefix is not allowed")
        typeflag = header[156:157]
        if typeflag not in (b"0", b"\x00"):
            die("offline bundle member is not a regular file")
        size = parse_octal(header[124:136], "size")
        stored = parse_octal(header[148:156], "checksum")
        chk = 0
        for i, byte in enumerate(header):
            chk += 32 if 148 <= i < 156 else byte
        if chk != stored:
            die("ustar checksum mismatch")
        if name in ("", ".", "..") or "/" in name or name.startswith("."):
            die("ustar member name is invalid")
        padded = (size + 511) // 512 * 512
        if offset + padded > len(data):
            die("offline bundle is truncated")
        payload = data[offset : offset + size]
        offset += padded
        members.append((name, payload))
        if len(members) > 3:
            die("offline bundle has extra members")
    if len(members) != 3:
        die("offline bundle must contain exactly three members")
    names = [m[0] for m in members]
    if names[0] != "manifest.json" or names[1] != "manifest.sig":
        die("offline bundle member order is invalid")
    manifest, sig, binary = members[0][1], members[1][1], members[2][1]
    if len(manifest) > MAX_MANIFEST or len(sig) != MAX_SIG or len(binary) > MAX_BINARY:
        die("offline bundle member exceeds size limit")
    parsed = parse_manifest(manifest)
    expect = expected_binary_name(parsed["version"])
    if names[2] != expect:
        die("offline bundle executable name mismatch")
    return manifest, sig, binary, parsed["version"]


class State(object):
    def __init__(self, args):
        self.kit = os.path.realpath(args.kit)
        self.state = os.path.abspath(args.state)
        self.db = os.path.abspath(args.db)
        self.instance = args.instance
        self.env = args.env
        self.origin = args.origin
        self.listen = args.listen
        self.listen_host = args.listen_host
        self.listen_port = args.listen_port
        self.host = args.host
        self.authority = args.authority
        self.origin_port = args.origin_port
        self.ca = args.ca
        self.cert = args.cert
        self.key = args.key
        self.log = args.log
        self.bundled = os.path.abspath(args.bundled)
        self.releases = os.path.join(self.state, "releases")
        # Keep the 1.0 update pointer out of the state root. P1 refuses a
        # root current.json as 0.32 legacy state, even after instance.json exists.
        self.current_path = os.path.join(self.state, "releases", "current.json")
        self.backup_updates = os.path.join(self.state, "backups", "updates")
        self.backup_sets = os.path.join(self.state, "backups")
        # Prepared copies of a browser restore. Nothing here survives a start.
        self.restore_work = os.path.join(self.state, "restore-work")
        self.log_dir = os.path.join(self.state, "log")
        self.update_log = os.path.join(self.log_dir, "update.log")
        self.run_dir = os.path.join(self.state, "run")
        self.lease_path = os.path.join(self.run_dir, "service.lease")
        self.staging = os.path.join(self.state, "staging")
        self.lock_path = os.path.join(self.state, "lock")
        self.update_sock = os.path.join(self.run_dir, UPDATE_SOCK_NAME)
        self.updater_dir = os.path.join(self.state, "updater")
        self.updater_db = os.path.join(self.updater_dir, "state.sqlite3")
        self.child_pid_path = os.path.join(self.run_dir, "child.pid")
        self.child_start_path = os.path.join(self.run_dir, "child.starttime")
        self.quiet = False
        self.last_check = None

    def release_dir(self, version):
        parse_version(version)
        return os.path.join(self.releases, version)

    def release_bin(self, version):
        return os.path.join(self.release_dir(version), "formalys-web")


def log_update(st, message):
    """Best effort: a line that cannot be written must never stop an operation."""
    try:
        append_log(st, message)
    except (OSError, RunnerError):
        pass


def append_log(st, message):
    test_disk_full()
    ensure_dir(st.log_dir)
    line = "%s %s\n" % (utc_now(), message)
    fd = os.open(st.update_log, os.O_WRONLY | os.O_CREAT | os.O_APPEND | os.O_NOFOLLOW, 0o600)
    try:
        os.write(fd, line.encode("utf-8"))
        os.fsync(fd)
    finally:
        os.close(fd)
    os.chmod(st.update_log, 0o600)
    # Bound the log.
    try:
        size = os.path.getsize(st.update_log)
    except OSError:
        return
    if size > 256 * 1024:
        data = read_regular(st.update_log, 512 * 1024, "update log")
        write_regular(st.update_log, data[-128 * 1024 :], 0o600)


def log_restore(st, job_id, phase, code=None, state=None):
    """One line about a browser restore: ids, phase and stable codes, no paths."""
    line = "restore job %s phase %s" % (job_id, phase)
    if state:
        line += " state %s" % state
    if code:
        line += " code %s" % code
    log_update(st, line)


def failure_text(exc):
    """The code of a failed job and the reason behind it, on one line."""
    cause = exc.__cause__
    text = str(exc) if cause is None else "%s: %s" % (exc, cause)
    return " ".join(text.split())[:500]


def load_current(st):
    if not os.path.lexists(st.current_path):
        return None
    data = read_regular(st.current_path, MAX_META, "current.json")
    obj = load_json_strict(data, "current.json")
    if not isinstance(obj, dict) or obj.get("format") != 1:
        die("current.json is invalid")
    for key in ("current", "highest_healthy"):
        parse_version(require_str(obj.get(key), key))
    previous = obj.get("previous")
    if previous is not None:
        parse_version(require_str(previous, "previous"))
    pending = obj.get("pending")
    if pending is not None:
        if not isinstance(pending, dict):
            die("current.json pending is invalid")
        if pending.get("phase") not in PHASES:
            die("current.json pending phase is invalid")
        if not TXID_RE.fullmatch(str(pending.get("txid", ""))):
            die("current.json pending txid is invalid")
        parse_version(require_str(pending.get("target"), "pending.target"))
        parse_version(require_str(pending.get("from"), "pending.from"))
    return obj


def save_current(st, obj):
    ensure_dir(st.releases)
    payload = json.dumps(obj, separators=(",", ":"), sort_keys=True).encode("utf-8") + b"\n"
    write_regular(st.current_path, payload, 0o600)


def load_release_json(st, version):
    path = os.path.join(st.release_dir(version), "release.json")
    data = read_regular(path, MAX_META, "release.json")
    obj = load_json_strict(data, "release.json")
    require_keys(obj, RELEASE_JSON_KEYS, "release.json")
    if obj["version"] != version:
        die("release.json version mismatch")
    if obj["source"] not in ("signed", "bundled"):
        die("release.json source is invalid")
    if not HEX64_RE.fullmatch(obj["sha256"]):
        die("release.json sha256 is invalid")
    return obj


_LIBC = ctypes.CDLL(None, use_errno=True)
PR_SET_PDEATHSIG = 1


def die_with_runner():
    """preexec_fn: the kernel kills the helper when the runner dies, so none of
    them keeps working on the instance after a new runner has taken over."""
    parent = os.getpid()

    def hook():
        _LIBC.prctl(PR_SET_PDEATHSIG, signal.SIGKILL, 0, 0, 0)
        if os.getppid() != parent:
            os._exit(127)

    return hook


@contextmanager
def sealed_executable(blob):
    # Every probe and launch uses the same immutable bytes.
    fd = os.memfd_create("formalys-web", os.MFD_CLOEXEC | os.MFD_ALLOW_SEALING)
    try:
        with os.fdopen(os.dup(fd), "wb") as stream:
            stream.write(blob)
        os.fchmod(fd, 0o500)
        fcntl.fcntl(fd, fcntl.F_ADD_SEALS,
                    fcntl.F_SEAL_WRITE | fcntl.F_SEAL_SHRINK | fcntl.F_SEAL_GROW | fcntl.F_SEAL_SEAL)
        yield fd
    finally:
        os.close(fd)


def probe_executable(fd, flag):
    return subprocess.run(
        ["formalys-web", flag],
        executable="/proc/self/fd/%d" % fd,
        pass_fds=(fd,),
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        preexec_fn=die_with_runner(),
        timeout=10,
    )


def about_binary(fd):
    proc = probe_executable(fd, "--about")
    if proc.returncode != 0:
        die("executable does not support --about")
    line = proc.stdout.decode("utf-8", "replace").strip().splitlines()
    if len(line) != 1:
        die("executable --about output is invalid")
    info = load_json_strict(line[0].encode("utf-8"), "--about")
    if not isinstance(info, dict):
        die("executable --about output is invalid")
    version = info.get("version")
    schema = info.get("schema")
    gate = info.get("gate")
    parse_version(require_str(version, "about.version"))
    if isinstance(schema, bool) or not isinstance(schema, int):
        die("executable --about schema is invalid")
    if gate != 1:
        die("executable does not support the readiness gate")
    return {"version": version, "schema": schema, "gate": gate}


@contextmanager
def verified_release(st, version):
    binary = st.release_bin(version)
    refuse_symlink(st.release_dir(version), "release directory")
    refuse_symlink(binary, "release executable")
    st_mode = os.lstat(binary)
    if not stat.S_ISREG(st_mode.st_mode):
        die("release executable is not a regular file")
    if (st_mode.st_mode & 0o777) != 0o500:
        die("release executable mode is not 0500")
    dir_mode = os.lstat(st.release_dir(version))
    if (dir_mode.st_mode & 0o777) != 0o700:
        die("release directory mode is not 0700")
    rel = load_release_json(st, version)
    blob = read_regular(binary, MAX_BINARY, "release executable")
    if sha256_bytes(blob) != rel["sha256"]:
        die("release executable digest mismatch")
    if rel["source"] == "signed":
        man = read_regular(
            os.path.join(st.release_dir(version), "manifest.json"), MAX_MANIFEST, "manifest.json"
        )
        sig = read_regular(
            os.path.join(st.release_dir(version), "manifest.sig"), MAX_SIG, "manifest.sig"
        )
        parsed = verify_signed_release(st.kit, man, sig, blob, version)
        if parsed["binary"]["sha256"] != rel["sha256"]:
            die("signed release digest mismatch")
    with sealed_executable(blob) as fd:
        yield rel, fd


def release_about(fd, version):
    about = about_binary(fd)
    if about["version"] != version:
        die("release --about version mismatch")
    return about


def verify_release_files(st, version):
    with verified_release(st, version) as (rel, fd):
        return rel, release_about(fd, version)


def publish_release(st, version, binary_bytes, source, manifest_bytes=None, sig_bytes=None):
    parse_version(version)
    ensure_dir(st.releases)
    dest_dir = st.release_dir(version)
    digest = sha256_bytes(binary_bytes)
    if os.path.lexists(dest_dir):
        existing = load_release_json(st, version)
        if existing["sha256"] != digest:
            die("version %s is already installed with a different digest" % version)
        verify_release_files(st, version)
        return existing
    scratch = tempfile.mkdtemp(prefix=".release-", dir=st.releases)
    try:
        bin_path = os.path.join(scratch, "formalys-web")
        write_regular(bin_path, binary_bytes, 0o500)
        if source == "signed":
            write_regular(os.path.join(scratch, "manifest.json"), manifest_bytes, 0o600)
            write_regular(os.path.join(scratch, "manifest.sig"), sig_bytes, 0o600)
        meta = {
            "version": version,
            "sha256": digest,
            "source": source,
            "installed_at": utc_now(),
        }
        write_regular(
            os.path.join(scratch, "release.json"),
            json.dumps(meta, separators=(",", ":"), sort_keys=True).encode("utf-8") + b"\n",
            0o600,
        )
        maybe_test_crash(st, "release-staging")
        os.rename(scratch, dest_dir)
        fsync_dir(st.releases)
    finally:
        shutil.rmtree(scratch, ignore_errors=True)
    return meta


def adopt_bundled(st):
    # The host operator trusts the installed kit.
    blob = read_regular(st.bundled, MAX_BINARY, "bundled executable")
    with sealed_executable(blob) as fd:
        version = about_binary(fd)["version"]
    current = load_current(st)
    if current is None:
        publish_release(st, version, blob, "bundled")
        save_current(
            st,
            {
                "format": 1,
                "current": version,
                "previous": None,
                "highest_healthy": version,
                "pending": None,
                "last": None,
            },
        )
        log_update(st, "adopted bundled %s" % version)
        return load_current(st)
    # Changing the kit/image never overrides current. A newer bundled binary
    # is registered as staged only.
    bundled_digest = sha256_bytes(blob)
    if os.path.lexists(st.release_dir(version)):
        existing = load_release_json(st, version)
        if existing["sha256"] != bundled_digest and existing["source"] == "bundled":
            die("bundled executable digest changed for version %s" % version)
    else:
        if version != current["current"]:
            try:
                publish_release(st, version, blob, "bundled")
            except OSError:
                log_update(st, "bundled %s could not be staged" % version)
            else:
                log_update(st, "staged bundled %s" % version)
    return current


_BUNDLED_CACHE = {}


def bundled_version(st):
    """The version of the executable of the kit or image. Each start stages it again.

    Kept until the file changes, because the status page asks at every poll.
    """
    info = os.lstat(st.bundled)
    identity = (info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns)
    known = _BUNDLED_CACHE.get(st.bundled)
    if known is not None and known[0] == identity:
        return known[1]
    blob = read_regular(st.bundled, MAX_BINARY, "bundled executable")
    with sealed_executable(blob) as fd:
        version = about_binary(fd)["version"]
    _BUNDLED_CACHE[st.bundled] = (identity, version)
    return version


def delete_refusal(st, current, version, bundled):
    """Why a release may not be deleted, as (code, message), or None.

    A roll back needs the previous release, an unfinished transaction needs both
    of its releases, and highest_healthy is read after every switch.
    """
    path = st.release_dir(version)
    pending = current.get("pending") or {}
    if version == current.get("current"):
        return "in_use", "version %s is the running version" % version
    if version == current.get("previous"):
        return "in_use", "version %s is kept for a roll back" % version
    if version in (pending.get("target"), pending.get("from")):
        return "in_use", "version %s is needed by an unfinished update" % version
    if version == current.get("highest_healthy"):
        return "in_use", "version %s is the highest version that has run here" % version
    if version == bundled:
        return "in_use", "version %s comes with the image or kit and would be staged again" % version
    for directory in (st.releases, path):
        try:
            info = os.lstat(directory)
        except FileNotFoundError:
            # Also when a deletion finishes while the status is being read.
            return "not_found", "version %s is not staged" % version
        if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid():
            return "storage", "the release directory of %s is not a plain directory of this user" % version
    return None


def own_directory(path):
    """A directory of this user, and not a link to one."""
    try:
        info = os.lstat(path)
    except OSError:
        return False
    return stat.S_ISDIR(info.st_mode) and info.st_uid == os.getuid()


def remove_leftovers(base, prefixes):
    """Remove directories that an interrupted operation left behind."""
    if not own_directory(base):
        return
    try:
        names = os.listdir(base)
    except OSError:
        return
    for name in names:
        path = os.path.join(base, name)
        if name.startswith(prefixes) and os.path.isdir(path) and not os.path.islink(path):
            shutil.rmtree(path, ignore_errors=True)


def delete_release(st, current, version):
    """Delete one staged release. The caller holds the control lock."""
    refusal = delete_refusal(st, current, version, bundled_version(st))
    if refusal:
        raise ReleaseError(refusal[1], refusal[0])
    remove_leftovers(st.releases, DELETED_PREFIX)
    # Renamed first: the version is then wholly there or wholly gone.
    trash = os.path.join(st.releases, DELETED_PREFIX + os.urandom(8).hex())
    if not own_directory(st.releases):
        raise ReleaseError("the releases directory is not a plain directory of this user", "storage")
    os.rename(st.release_dir(version), trash)
    fsync_dir(st.releases)
    maybe_test_crash(st, "delete-renamed")
    shutil.rmtree(trash, ignore_errors=True)
    fsync_dir(st.releases)
    log_update(st, "deleted staged %s" % version)


def db_sidecars(db):
    return {
        "journal": db + "-journal",
        "wal": db + "-wal",
        "shm": db + "-shm",
    }


def refuse_wal(db):
    sides = db_sidecars(db)
    if os.path.lexists(sides["wal"]) or os.path.lexists(sides["shm"]):
        die("WAL databases are not supported; recover the instance first")
    if os.path.lexists(db):
        refuse_symlink(db, "database")
        conn = sqlite3.connect("file:%s?mode=ro" % quote(db), uri=True)
        try:
            mode = conn.execute("PRAGMA journal_mode").fetchone()[0]
        finally:
            conn.close()
        if str(mode).lower() == "wal":
            die("WAL databases are not supported; recover the instance first")


def read_db_info(path, instance, env, origin):
    refuse_wal(path)
    conn = sqlite3.connect("file:%s?mode=ro" % quote(path), uri=True)
    try:
        conn.execute("PRAGMA trusted_schema=OFF")
        schema = conn.execute("PRAGMA user_version").fetchone()[0]
        integrity = conn.execute("PRAGMA integrity_check").fetchall()
        if integrity != [("ok",)]:
            die("database failed the integrity check")
        rows = conn.execute("SELECT id,instance,env,origin FROM web_identity").fetchall()
        if len(rows) != 1 or rows[0][0] != 1:
            die("database identity is invalid")
        if rows[0][1] != instance or rows[0][2] != env:
            die("database belongs to a different instance")
        if rows[0][3] != origin:
            die("database origin does not match the stored origin")
        return {"schema": schema, "origin": rows[0][3]}
    finally:
        conn.close()


def snapshot_db(st, txid, source_version, target_version):
    ensure_dir(os.path.join(st.state, "backups"))
    ensure_dir(st.backup_updates)
    dest_dir = os.path.join(st.backup_updates, txid)
    if os.path.lexists(dest_dir):
        die("snapshot directory already exists")
    refuse_wal(st.db)
    info = read_db_info(st.db, st.instance, st.env, st.origin)
    sides = db_sidecars(st.db)
    scratch = tempfile.mkdtemp(prefix="formalys-snap-", dir=st.state)
    staged = os.path.join(scratch, "snapshot")
    os.mkdir(staged, 0o700)
    try:
        source_db = st.db
        if os.path.lexists(sides["journal"]):
            refuse_symlink(sides["journal"], "journal")
            copy_regular(st.db, os.path.join(scratch, "web.db"), 0o600, MAX_BINARY * 4)
            copy_regular(
                sides["journal"],
                os.path.join(scratch, "web.db-journal"),
                0o600,
                MAX_BINARY * 4,
            )
            recover = sqlite3.connect(os.path.join(scratch, "web.db"))
            recover.close()
            source_db = os.path.join(scratch, "web.db")
        src = sqlite3.connect(source_db)
        dst_path = os.path.join(staged, "web.db")
        dst = sqlite3.connect(dst_path)
        try:
            src.backup(dst)
        finally:
            dst.close()
            src.close()
        os.chmod(dst_path, 0o600)
        fsync_path(dst_path)
        snap_info = read_db_info(dst_path, st.instance, st.env, st.origin)
        digest = sha256_file(dst_path)
        meta = {
            "txid": txid,
            "sha256": digest,
            "from": source_version,
            "target": target_version,
            "schema": snap_info["schema"],
            "source_schema": info["schema"],
            "created": time.time_ns(),
        }
        write_regular(
            os.path.join(staged, "meta.json"),
            json.dumps(meta, separators=(",", ":"), sort_keys=True).encode("utf-8") + b"\n",
            0o600,
        )
        fsync_dir(staged)
        require_disk(st, os.path.getsize(dst_path) + DISK_RESERVE)
        maybe_test_crash(st, "snapshot")
        os.rename(staged, dest_dir)
        fsync_dir(st.backup_updates)
        fsync_dir(os.path.dirname(st.backup_updates))
        fsync_dir(st.state)
        return meta
    finally:
        shutil.rmtree(scratch, ignore_errors=True)


def prepare_way_back(st, txid):
    """Everything going back needs, made before the pending record is published.

    A complete, checked copy of the old database waits beside the snapshot, so
    going back is a rename and needs no new space.
    """
    drop_way_back(st)
    base = os.path.join(st.backup_updates, txid)
    meta = load_json_strict(read_regular(os.path.join(base, "meta.json"), MAX_META, "meta.json"), "meta.json")
    snap = os.path.join(base, "web.db")
    copy = os.path.join(base, WAY_BACK)
    copy_regular(snap, copy, 0o600, os.stat(snap, follow_symlinks=False).st_size, meta["sha256"])
    read_db_info(copy, st.instance, st.env, st.origin)
    # Random bytes, so no file system stores the reserve as a hole.
    write_regular(os.path.join(base, RESERVE_FILE), os.urandom(RECOVERY_RESERVE), 0o600)
    maybe_test_crash(st, "way-back")
    return {"ino": os.lstat(copy).st_ino, "sha256": meta["sha256"]}


def release_reserve(st, txid):
    try:
        os.unlink(os.path.join(st.backup_updates, txid, RESERVE_FILE))
    except OSError:
        return
    _test_disk["freed"] = True


def drop_way_back(st, keep=None):
    """Remove the copies and reserves that no pending transaction needs."""
    try:
        names = os.listdir(st.backup_updates)
    except OSError:
        return
    for txid in names:
        if txid == keep:
            continue
        for name in (WAY_BACK, WAY_BACK + ".tmp", RESERVE_FILE, RESERVE_FILE + ".tmp"):
            try:
                os.unlink(os.path.join(st.backup_updates, txid, name))
            except OSError:
                pass


def go_back(st, txid, back):
    """Put the database from before the transaction back.

    It may run again after any interruption. Once the prepared copy carries the
    live name, the live database is the old one, with whatever the old release
    wrote since, and is left alone. A record without a prepared copy, from an
    older runner, is restored by copying the snapshot.
    """
    if not back:
        return restore_snapshot(st, txid)
    copy = os.path.join(st.backup_updates, txid, WAY_BACK)
    if os.path.lexists(copy):
        if sha256_file(copy) != back["sha256"]:
            return restore_snapshot(st, txid)
        for path in db_sidecars(st.db).values():
            if os.path.lexists(path):
                refuse_symlink(path, "database sidecar")
                os.unlink(path)
        os.replace(copy, st.db)
        fsync_dir(st.state)
        return
    if os.lstat(st.db).st_ino != back["ino"]:
        return restore_snapshot(st, txid)
    # A journal here belongs to this database: opening it for writing recovers it.
    with contextlib.closing(sqlite3.connect(st.db)) as conn:
        conn.execute("PRAGMA schema_version").fetchone()


def find_snapshot_for(st, frm, target):
    if not os.path.isdir(st.backup_updates):
        return None
    # The newest matching snapshot whose identity still matches this
    # instance (a move-origin makes older snapshots unusable).
    found = None
    newest = -1
    for name in sorted(os.listdir(st.backup_updates)):
        meta_path = os.path.join(st.backup_updates, name, "meta.json")
        if not os.path.isfile(meta_path) or os.path.islink(meta_path):
            continue
        try:
            meta = load_json_strict(read_regular(meta_path, MAX_META, "meta.json"), "meta.json")
        except RunnerError:
            continue
        if meta.get("from") != frm or meta.get("target") != target:
            continue
        created = meta.get("created")
        if isinstance(created, bool) or not isinstance(created, int):
            created = 0
        if created <= newest:
            continue
        try:
            read_db_info(os.path.join(st.backup_updates, name, "web.db"), st.instance, st.env, st.origin)
        except RunnerError:
            continue
        found = name
        newest = created
    return found


def restore_snapshot(st, txid):
    dest_dir = os.path.join(st.backup_updates, txid)
    snap = os.path.join(dest_dir, "web.db")
    meta = load_json_strict(read_regular(os.path.join(dest_dir, "meta.json"), MAX_META, "meta.json"), "meta.json")
    if sha256_file(snap) != meta["sha256"]:
        die("snapshot digest mismatch for transaction %s" % txid)
    size = os.stat(snap, follow_symlinks=False).st_size
    require_disk(st, size + DISK_RESERVE)
    with tempfile.TemporaryDirectory(prefix=".restore-", dir=st.state) as scratch:
        staged = os.path.join(scratch, "web.db")
        copy_regular(snap, staged, 0o600, size, meta["sha256"])
        read_db_info(staged, st.instance, st.env, st.origin)
        # A durable trial/restoring record exists before sidecars are removed.
        # The main database path always names a complete file.
        for path in db_sidecars(st.db).values():
            if os.path.lexists(path):
                refuse_symlink(path, "database sidecar")
                os.unlink(path)
        os.replace(staged, st.db)
        fsync_dir(st.state)


BROWSER_SCHEMA_MESSAGE = (
    "Browser updates require schema 11. Run formalys-home update-apply VERSION on the host "
    "for a schema-changing update or formalys-home rollback --restore-backup for a schema-changing rollback."
)


def browser_schema_ok(schema):
    return schema["input_min"] <= 11 <= schema["input_max"] and schema["output"] == 11


def schema_compatible(about, db_schema, manifest_schema=None):
    if manifest_schema is not None:
        if db_schema < manifest_schema["input_min"] or db_schema > manifest_schema["input_max"]:
            die("database schema is outside the release input range")
        if about["schema"] != manifest_schema["output"]:
            die("release --about schema does not match the manifest")
    if about["schema"] < db_schema:
        die("release schema is older than the database")


def acquire_lease(st, nonblock):
    ensure_dir(st.run_dir)
    refuse_symlink(st.lease_path, "service lease")
    fd = os.open(st.lease_path, os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    os.chmod(st.lease_path, 0o600)
    flags = fcntl.LOCK_EX
    if nonblock:
        flags |= fcntl.LOCK_NB
    try:
        fcntl.flock(fd, flags)
    except IOError as exc:
        os.close(fd)
        if exc.errno in (errno.EAGAIN, errno.EWOULDBLOCK, errno.EACCES):
            die("server is running")
        raise
    return fd


def child_env(activation_fd, update_socket=None):
    env = os.environ.copy()
    env["FORMALYS_ACTIVATION_FD"] = str(activation_fd)
    if update_socket:
        env["FORMALYS_UPDATE_SOCKET"] = update_socket
    else:
        env.pop("FORMALYS_UPDATE_SOCKET", None)
    env.pop("FORMALYS_TEST_CRASH", None)
    env.pop("FORMALYS_TEST_UNACKNOWLEDGED", None)
    env.pop("FORMALYS_TEST_RELEASE_DIR", None)
    env.pop("FORMALYS_TEST_FREE_BYTES", None)
    env.pop("FORMALYS_TEST_ENOSPC", None)
    # Drop any inherited key override attempts; runner never reads them.
    for name in list(env):
        if name.startswith("FORMALYS_RELEASE_KEY") or name.startswith("FORMALYS_TRUST"):
            env.pop(name, None)
    return env


PROXY_HEADERS = ("cf-connecting-ip", "x-forwarded-for")


def proxy_args():
    """Reverse-proxy or tunnel trust, passed only when the operator set it.

    FORMALYS_TRUSTED_PROXY is a comma-separated list of IP addresses or CIDR
    ranges that the proxy connects from. FORMALYS_CLIENT_ADDRESS_HEADER names the
    header the proxy sets with the visitor's address. Both are needed together.
    A wrong value lets visitors fake the address they appear to come from.
    """
    ranges = os.environ.get("FORMALYS_TRUSTED_PROXY", "").strip()
    header = os.environ.get("FORMALYS_CLIENT_ADDRESS_HEADER", "").strip()
    if not ranges and not header:
        return []
    if not ranges or not header:
        die("FORMALYS_TRUSTED_PROXY and FORMALYS_CLIENT_ADDRESS_HEADER must be set together")
    if header not in PROXY_HEADERS:
        die("FORMALYS_CLIENT_ADDRESS_HEADER must be cf-connecting-ip or x-forwarded-for")
    args = []
    for item in ranges.split(","):
        item = item.strip()
        try:
            ipaddress.ip_network(item, strict=True)
        except ValueError:
            die("FORMALYS_TRUSTED_PROXY entry is not an IP address or CIDR range: %s" % item)
        args += ["--trusted-proxy", item]
    return args + ["--client-address-header", header]


def serve_args(st, binary):
    return [
        binary, "instance", "serve", "--state-dir", st.state, "--listen", st.listen,
        "--tls-cert", st.cert, "--tls-key", st.key,
    ] + proxy_args()


def https_probe(st, path):
    port = st.origin_port or "443"
    host = "[%s]" % st.listen_host if ":" in st.listen_host else st.listen_host
    cmd = [
        "curl", "--silent", "--show-error", "--fail", "--proto", "=https",
        "--connect-to", "%s:%s:%s:%s" % (st.host, port, host, st.listen_port),
        "--noproxy", "*", "--cacert", st.ca, "--connect-timeout", "2", "--max-time", "5",
        st.origin + path,
    ]
    proc = subprocess.run(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if proc.returncode != 0:
        return None
    try:
        return json.loads(proc.stdout)
    except ValueError:
        return None


def probe_context(st):
    return https_probe(st, "/api/context") == {"env": st.env, "instance": st.instance, "origin": st.origin}


def probe_root(st, activation=None):
    health = https_probe(st, "/api/health")
    return isinstance(health, dict) and health.get("ok") is True and health.get("activation") == activation


def listener_free(st):
    host = st.listen_host
    family = socket.AF_INET6 if host.count(":") >= 2 else socket.AF_INET
    sock = None
    try:
        sock = socket.socket(family, socket.SOCK_STREAM)
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        sock.bind((host, int(st.listen_port)))
        return True
    except OSError:
        return False
    finally:
        if sock is not None:
            sock.close()


def wait_active_health(st, proc):
    deadline = time.time() + PROBE_SECONDS
    while time.time() < deadline:
        if proc.poll() is not None:
            return False
        if probe_context(st) and probe_root(st):
            return True
        time.sleep(0.25)
    return False


def wait_health(st, proc, expect_schema):
    deadline = time.monotonic() + PROBE_SECONDS
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            return False
        if probe_root(st, "trial"):
            try:
                info = read_db_info(st.db, st.instance, st.env, st.origin)
            except RunnerError:
                return False
            return info["schema"] == expect_schema
        time.sleep(0.25)
    return False


def stop_child(proc):
    if proc is None:
        return
    if proc.poll() is not None:
        return
    proc.send_signal(signal.SIGTERM)
    deadline = time.time() + STOP_SECONDS
    while time.time() < deadline:
        if proc.poll() is not None:
            return
        time.sleep(0.25)
    proc.kill()
    proc.wait()


def launch_gated(st, version, lease_fd, log_fd=None, detach=False, update_socket=None):
    with verified_release(st, version) as (_, executable):
        about = release_about(executable, version)
        rfd, wfd = os.pipe()
        try:
            proc = subprocess.Popen(
                serve_args(st, st.release_bin(version)),
                executable="/proc/self/fd/%d" % executable,
                stdin=subprocess.DEVNULL,
                stdout=log_fd,
                stderr=log_fd,
                env=child_env(rfd, update_socket),
                pass_fds=(rfd, lease_fd, executable),
                start_new_session=detach,
            )
        except Exception:
            close_gate(wfd)
            raise
        finally:
            os.close(rfd)
    return proc, wfd, about


def arm_activation(st, proc, wfd):
    try:
        os.write(wfd, b"A")
    except BrokenPipeError:
        return False
    deadline = time.monotonic() + PROBE_SECONDS
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            return False
        if probe_root(st, "armed"):
            return True
        time.sleep(0.25)
    return False


def activate(wfd):
    try:
        os.write(wfd, b"B")
    finally:
        os.close(wfd)


def close_gate(wfd):
    try:
        os.close(wfd)
    except OSError:
        pass


def pending_obj(txid, phase, target, frm, snapshot):
    return {
        "txid": txid,
        "phase": phase,
        "target": target,
        "from": frm,
        "snapshot": snapshot,
    }


def run_candidate(st, version, lease_fd, log_fd=None, detach=False, update_socket=None, expect_schema=None):
    proc, wfd, about = launch_gated(st, version, lease_fd, log_fd, detach, update_socket)
    try:
        ok = wait_health(st, proc, expect_schema if expect_schema is not None else about["schema"])
        if ok and test_build_enabled(st.kit) and os.environ.get("FORMALYS_TEST_UNACKNOWLEDGED") == version:
            stop_child(proc)
            ok = False
        return proc, wfd, ok and arm_activation(st, proc, wfd)
    except Exception:
        close_gate(wfd)
        stop_child(proc)
        raise


def commit_success(st, current, target, previous, highest):
    current["current"] = target
    current["previous"] = previous
    current["highest_healthy"] = highest
    current["pending"] = None
    save_current(st, current)
    drop_way_back(st)


def recover_pending(st, current, pending, lease_fd, log_fd, detach, update_socket, on_child, error=None):
    txid, target, frm, snapshot = (pending[key] for key in ("txid", "target", "from", "snapshot"))
    restore = bool(pending.get("restore"))
    # "backup" marks a restore of a backup set ("restore" is rollback --restore-backup).
    backup = pending.get("backup")
    back = pending.get("back")
    release_reserve(st, txid)
    current["pending"] = pending_obj(txid, "restoring", target, frm, snapshot)
    current["pending"]["restore"] = restore
    if back:
        current["pending"]["back"] = back
    if backup:
        # Without a cause from this process, the transaction was interrupted.
        backup = dict(backup, error=error or backup.get("error") or "interrupted")
        current["pending"]["backup"] = backup
    try:
        save_current(st, current)
    except OSError:
        # The record on disk already leads back; only the cause is not noted.
        log_update(st, "transaction %s: the recovery record could not be written" % txid)
    maybe_test_crash(st, "restoring")
    go_back(st, txid, back)
    if backup:
        maybe_test_crash(st, "restore-back")
    proc, wfd, ok = run_candidate(st, frm, lease_fd, log_fd, detach, update_socket)
    if on_child:
        on_child(proc)
    if not ok:
        stop_child(proc)
        close_gate(wfd)
        die("failed to restore the previous version after an interrupted update")
    if backup:
        # Not "last": the status must not show a restore as a version switch.
        current["last_restore"] = {
            "txid": txid, "result": "failed", "error": backup["error"], "at": utc_now(),
        }
    else:
        current["last"] = {
            "txid": txid,
            "result": "failed",
            "from": frm,
            "target": target,
            "at": utc_now(),
        }
    commit_success(st, current, frm, current.get("previous"), current["highest_healthy"])
    activate(wfd)
    if not wait_active_health(st, proc):
        stop_child(proc)
        die("restored release did not become healthy")
    if backup:
        log_update(st, "restore job %s went back to the database from before it, code %s"
                   % (backup.get("job"), backup["error"]))
    else:
        log_update(st, "interrupted update %s restored %s" % (txid, frm))
    return {"proc": proc, "wfd": None, "failed": True, "version": frm, "txid": txid}


def execute_pending(st, lease_fd, log_fd=None, detach=False, update_socket=None, on_child=None):
    current = load_current(st)
    pending = current.get("pending") if current else None
    if not pending:
        return None
    txid = pending["txid"]
    phase = pending["phase"]
    target = pending["target"]
    frm = pending["from"]
    snapshot = pending["snapshot"]
    restore = bool(pending.get("restore"))
    # A restore of a backup set is never resumed after a restart: go back.
    if phase in ("trial", "restoring") or pending.get("backup"):
        return recover_pending(st, current, pending, lease_fd, log_fd, detach, update_socket, on_child)

    maybe_test_crash(st, "prepared")
    proc = wfd = None
    try:
        current["pending"] = pending_obj(txid, "trial", target, frm, snapshot)
        current["pending"]["restore"] = restore
        if pending.get("back"):
            current["pending"]["back"] = pending["back"]
        if restore:
            source = pending.get("restore_source") or find_snapshot_for(st, target, frm)
            if source:
                current["pending"]["restore_source"] = source
        save_current(st, current)
        if restore and source:
            restore_snapshot(st, source)
        maybe_test_crash(st, "trial")
        proc, wfd, ok = run_candidate(st, target, lease_fd, log_fd, detach, update_socket)
        if on_child:
            on_child(proc)
        if not ok:
            die("candidate did not acknowledge activation")
        committed = dict(current)
        committed["last"] = {
            "txid": txid, "result": "success", "from": frm, "target": target, "at": utc_now(),
        }
        highest = current["highest_healthy"]
        if version_gt(target, highest):
            highest = target
        commit_success(st, committed, target, frm, highest)
        maybe_test_crash(st, "after-commit")
        try:
            activate(wfd)
        finally:
            wfd = None
    except Exception:
        stop_child(proc)
        if wfd is not None:
            close_gate(wfd)
        return recover_pending(st, current, pending, lease_fd, log_fd, detach, update_socket, on_child)
    # A child that received B may already have accepted durable writes. If
    # it crashes, restart the selected release against its live state.
    if not wait_active_health(st, proc):
        stop_child(proc)
        die("the selected release did not become healthy after opening its gate")
    log_update(st, "update %s committed %s" % (txid, target))
    return {"proc": proc, "wfd": None, "failed": False, "version": target, "txid": txid}


def start_selected(st, lease_fd, log_fd=None, detach=False, update_socket=None, on_child=None):
    current = adopt_bundled(st)
    pending_result = execute_pending(st, lease_fd, log_fd, detach, update_socket, on_child)
    if pending_result is not None:
        return pending_result
    version = current["current"]
    proc, wfd, ok = run_candidate(st, version, lease_fd, log_fd, detach, update_socket)
    if on_child:
        on_child(proc)
    if not ok:
        stop_child(proc)
        close_gate(wfd)
        die("server started but did not become healthy")
    activate(wfd)
    if not wait_active_health(st, proc):
        stop_child(proc)
        die("server activation did not become healthy")
    return {"proc": proc, "wfd": None, "failed": False, "version": version, "txid": None}


def cmd_versions(st, as_json):
    current = adopt_bundled(st)
    releases = []
    if os.path.isdir(st.releases):
        for name in sorted(os.listdir(st.releases)):
            if not VERSION_RE.fullmatch(name):
                continue
            try:
                rel = load_release_json(st, name)
            except RunnerError:
                continue
            releases.append(
                {
                    "version": name,
                    "sha256": rel["sha256"],
                    "source": rel["source"],
                    "selected": name == current["current"],
                    "previous": name == current.get("previous"),
                }
            )
    report = {
        "runner": RUNNER_VERSION,
        "current": current["current"],
        "previous": current.get("previous"),
        "highest_healthy": current["highest_healthy"],
        "pending": current.get("pending"),
        "last": current.get("last"),
        "releases": releases,
        "update_job": load_update_job_receipt(st),
    }
    if as_json:
        sys.stdout.write(json.dumps(report, separators=(",", ":"), sort_keys=True) + "\n")
        return 0
    print("runner: %s" % RUNNER_VERSION)
    print("current: %s" % current["current"])
    print("previous: %s" % (current.get("previous") or "-"))
    print("highest_healthy: %s" % current["highest_healthy"])
    pending = current.get("pending")
    if pending:
        print(
            "pending: %s phase=%s target=%s from=%s"
            % (pending["txid"], pending["phase"], pending["target"], pending["from"])
        )
    else:
        print("pending: none")
    last = current.get("last")
    if last:
        print(
            "last: %s result=%s from=%s target=%s"
            % (last.get("txid"), last.get("result"), last.get("from"), last.get("target"))
        )
    else:
        print("last: none")
    for rel in releases:
        flags = []
        if rel["selected"]:
            flags.append("selected")
        if rel["previous"]:
            flags.append("previous")
        if not flags:
            flags.append("staged")
        print(
            "release: %s source=%s sha256=%s %s"
            % (rel["version"], rel["source"], rel["sha256"], ",".join(flags))
        )
    return 0


def fetch_release_file(st, url, dest, limit):
    fixture = os.environ.get("FORMALYS_TEST_RELEASE_DIR")
    if fixture and test_build_enabled(st.kit):
        name = os.path.basename(dest)
        if name == "formalys-web":
            name = url.rsplit("/", 1)[-1]
        path = os.path.join(fixture, name)
        raw = read_regular(path, limit, "test release file")
        write_regular(dest, raw, 0o600)
        return raw
    return curl_fetch(url, dest, limit)


def cmd_update_check(st):
    adopt_bundled(st)
    current = load_current(st)
    ensure_dir(st.staging)
    meta_path = os.path.join(st.staging, "latest.json")
    url = "https://api.github.com/repos/%s/releases/latest" % REPO
    raw = fetch_release_file(st, url, meta_path, MAX_META)
    meta = load_json_strict(raw, "release metadata")
    if not isinstance(meta, dict):
        raise NetworkError("release metadata is invalid")
    tag = meta.get("tag_name")
    if not isinstance(tag, str) or not tag.startswith("v"):
        raise NetworkError("release metadata tag is invalid")
    version = tag[1:]
    parse_version(version)
    man_url = "https://github.com/%s/releases/download/%s/manifest.json" % (REPO, tag)
    sig_url = "https://github.com/%s/releases/download/%s/manifest.sig" % (REPO, tag)
    man = fetch_release_file(st, man_url, os.path.join(st.staging, "manifest.json"), MAX_MANIFEST)
    sig = fetch_release_file(st, sig_url, os.path.join(st.staging, "manifest.sig"), MAX_SIG)
    if len(sig) != MAX_SIG:
        raise VerifyError("signature must be 64 bytes")
    parsed = parse_manifest(man, version)
    allow = load_allowlist(st.kit)
    pem_path = load_pubkey(st.kit, parsed["key_id"], allow)
    openssl_verify(
        pem_path,
        os.path.join(st.staging, "manifest.json"),
        os.path.join(st.staging, "manifest.sig"),
    )
    if not st.quiet:
        print("selected: %s" % current["current"])
        print("candidate: %s" % version)
        print("runner: %s" % RUNNER_VERSION)
        print("min_runner: %s" % parsed["min_runner"])
        print(
            "schema: input %s-%s output %s"
            % (
                parsed["schema"]["input_min"],
                parsed["schema"]["input_max"],
                parsed["schema"]["output"],
            )
        )
        if version_gt(version, current["current"]):
            print("update available")
        else:
            print("no newer release")
    st.last_check = parsed
    return 0


def publish_verified(st, manifest, sig, binary, version, browser=False):
    parsed = verify_signed_release(st.kit, manifest, sig, binary, version)
    if browser and not browser_schema_ok(parsed["schema"]):
        die(BROWSER_SCHEMA_MESSAGE)
    with sealed_executable(binary) as fd:
        about = release_about(fd, parsed["version"])
    db_schema = read_db_info(st.db, st.instance, st.env, st.origin)["schema"]
    schema_compatible(about, db_schema, parsed["schema"])
    dest_dir = st.release_dir(parsed["version"])
    if os.path.lexists(dest_dir):
        existing = load_release_json(st, parsed["version"])
        digest = sha256_bytes(binary)
        if existing["sha256"] != digest:
            die("version %s is already installed with a different digest" % parsed["version"])
        if existing["source"] == "bundled":
            write_regular(os.path.join(dest_dir, "manifest.json"), manifest, 0o600)
            write_regular(os.path.join(dest_dir, "manifest.sig"), sig, 0o600)
            existing["source"] = "signed"
            write_regular(
                os.path.join(dest_dir, "release.json"),
                json.dumps(existing, separators=(",", ":"), sort_keys=True).encode("utf-8") + b"\n",
                0o600,
            )
            verify_release_files(st, parsed["version"])
            if not st.quiet:
                print("staged: %s" % parsed["version"])
            return 0
    publish_release(st, parsed["version"], binary, "signed", manifest, sig)
    if not st.quiet:
        print("staged: %s" % parsed["version"])
    return 0


def cmd_update_fetch(st, version, file_path, browser=False):
    adopt_bundled(st)
    ensure_dir(st.staging)
    if file_path is not None:
        if file_path == "-":
            raw = read_stdin_bounded(MAX_BUNDLE)
        else:
            raw = read_regular(os.path.abspath(file_path), MAX_BUNDLE, "offline bundle")
        manifest, sig, binary, bundle_version = parse_ustar_bundle(raw)
        return publish_verified(st, manifest, sig, binary, bundle_version, browser=browser)
    parse_version(version)
    tag = "v" + version
    man = fetch_release_file(
        st,
        "https://github.com/%s/releases/download/%s/manifest.json" % (REPO, tag),
        os.path.join(st.staging, "manifest.json"),
        MAX_MANIFEST,
    )
    sig = fetch_release_file(
        st,
        "https://github.com/%s/releases/download/%s/manifest.sig" % (REPO, tag),
        os.path.join(st.staging, "manifest.sig"),
        MAX_SIG,
    )
    binary = fetch_release_file(
        st,
        "https://github.com/%s/releases/download/%s/%s"
        % (REPO, tag, expected_binary_name(version)),
        os.path.join(st.staging, "formalys-web"),
        MAX_BINARY,
    )
    return publish_verified(st, man, sig, binary, version, browser=browser)


def cmd_update_apply(st, version):
    parse_version(version)
    current = adopt_bundled(st)
    if current.get("pending"):
        die("a transaction is already pending")
    if version == current["current"]:
        rel = load_release_json(st, version)
        verify_release_files(st, version)
        print("already selected: %s" % version)
        print("sha256: %s" % rel["sha256"])
        return 0
    if version_gt(current["highest_healthy"], version):
        die("refusing downgrade below highest_healthy; use rollback")
    rel, about = verify_release_files(st, version)
    db_schema = read_db_info(st.db, st.instance, st.env, st.origin)["schema"]
    if rel["source"] == "signed":
        man = parse_manifest(
            read_regular(
                os.path.join(st.release_dir(version), "manifest.json"),
                MAX_MANIFEST,
                "manifest.json",
            ),
            version,
        )
        schema_compatible(about, db_schema, man["schema"])
    else:
        schema_compatible(about, db_schema)
    require_disk(st, snapshot_need(st))
    txid = os.urandom(8).hex()
    snapshot_db(st, txid, current["current"], version)
    back = prepare_way_back(st, txid)
    current["pending"] = pending_obj(
        txid, "prepared", version, current["current"], "backups/updates/%s/web.db" % txid
    )
    current["pending"]["back"] = back
    save_current(st, current)
    log_update(st, "pending update %s to %s" % (txid, version))
    print("pending: %s" % txid)
    print("target: %s" % version)
    return 0


def cmd_update_delete(st, version):
    parse_version(version)
    current = adopt_bundled(st)
    delete_release(st, current, version)
    print("deleted: %s" % version)
    return 0


def cmd_rollback(st, restore_backup):
    current = adopt_bundled(st)
    if current.get("pending"):
        die("a transaction is already pending")
    previous = current.get("previous")
    if not previous:
        die("no previous version to roll back to")
    _, about = verify_release_files(st, previous)
    db_info = read_db_info(st.db, st.instance, st.env, st.origin)
    schema_changed = about["schema"] != db_info["schema"]
    if schema_changed and not restore_backup:
        die("schema-changing rollback requires --restore-backup")
    restore_source = None
    if restore_backup:
        restore_source = find_snapshot_for(st, previous, current["current"])
        if restore_source is None:
            die("no usable update snapshot for this rollback; restore a backup instead")
    require_disk(st, snapshot_need(st))
    txid = os.urandom(8).hex()
    snapshot_db(st, txid, current["current"], previous)
    back = prepare_way_back(st, txid)
    current["pending"] = pending_obj(
        txid, "prepared", previous, current["current"], "backups/updates/%s/web.db" % txid
    )
    current["pending"]["back"] = back
    current["pending"]["restore"] = restore_source is not None
    if restore_source:
        current["pending"]["restore_source"] = restore_source
    save_current(st, current)
    log_update(st, "pending rollback %s to %s" % (txid, previous))
    print("pending: %s" % txid)
    print("target: %s" % previous)
    if schema_changed or restore_backup:
        print("restore-backup: yes")
        print("point-in-time: records written after the snapshot will be reverted")
    else:
        print("restore-backup: no")
    return 0


def cmd_start_native(st):
    return spawn_supervisor(st)


def cmd_serve(st):
    return run_supervisor(st, detach=False, ready_fd=None)


def cmd_activation_ready(st):
    current = load_current(st)
    if current is None:
        return 1
    if current.get("pending"):
        return 1
    return 0


def cmd_require_idle(st):
    current = load_current(st)
    if current and current.get("pending"):
        die("a transaction is pending; start the server to finish it")
    return 0


def build_parser():
    parser = argparse.ArgumentParser(prog="formalys-runner.py")
    parser.add_argument("--kit", required=True)
    parser.add_argument("--state", required=True)
    parser.add_argument("--db", required=True)
    parser.add_argument("--instance", required=True)
    parser.add_argument("--env", required=True)
    parser.add_argument("--origin", required=True)
    parser.add_argument("--listen", required=True)
    parser.add_argument("--listen-host", required=True)
    parser.add_argument("--listen-port", required=True)
    parser.add_argument("--host", required=True)
    parser.add_argument("--authority", required=True)
    parser.add_argument("--origin-port", required=True)
    parser.add_argument("--ca", required=True)
    parser.add_argument("--cert", required=True)
    parser.add_argument("--key", required=True)
    parser.add_argument("--log", required=True)
    parser.add_argument("--bundled", required=True)
    sub = parser.add_subparsers(dest="cmd")
    p_versions = sub.add_parser("versions")
    p_versions.add_argument("--json", action="store_true")
    sub.add_parser("update-check")
    p_fetch = sub.add_parser("update-fetch")
    p_fetch.add_argument("version", nargs="?")
    p_fetch.add_argument("--file")
    p_apply = sub.add_parser("update-apply")
    p_apply.add_argument("version")
    p_delete = sub.add_parser("update-delete")
    p_delete.add_argument("version")
    p_roll = sub.add_parser("rollback")
    p_roll.add_argument("--restore-backup", action="store_true")
    sub.add_parser("start-native")
    sub.add_parser("serve")
    sub.add_parser("supervise")
    sub.add_parser("activation-ready")
    sub.add_parser("require-idle")
    sub.add_parser("adopt")
    sub.add_parser("recover-orphan")
    p_op = sub.add_parser("update-operator")
    p_op.add_argument("action", choices=("grant", "revoke", "list"))
    p_op.add_argument("account_id", nargs="?")
    return parser


def snapshot_need(st):
    size = 0
    if os.path.lexists(st.db) and not os.path.islink(st.db):
        try:
            size = os.path.getsize(st.db)
        except OSError:
            size = 0
    return 2 * size + DISK_RESERVE


def free_bytes(st):
    # Test builds only: a stubbed free-space value, so no test fills a real disk.
    stub = os.environ.get("FORMALYS_TEST_FREE_BYTES")
    if stub is not None and test_build_enabled(st.kit):
        try:
            return int(stub)
        except ValueError:
            die("FORMALYS_TEST_FREE_BYTES must be an integer")
    try:
        return shutil.disk_usage(st.state).free
    except OSError:
        die("not enough free disk space")


def require_disk(st, need):
    if free_bytes(st) < need:
        die("not enough free disk space")


def test_build_enabled(kit):
    path = kit_paths(kit)["build_info"]
    if not os.path.lexists(path) or os.path.islink(path):
        return False
    try:
        info = load_json_strict(read_regular(path, MAX_META, "build-info.json"), "build-info.json")
    except RunnerError:
        return False
    return isinstance(info, dict) and info.get("test-build") is True


def maybe_test_crash(st, point):
    if os.environ.get("FORMALYS_TEST_ENOSPC") == point and test_build_enabled(st.kit):
        _test_disk["full"] = True
    if os.environ.get("FORMALYS_TEST_CRASH") != point:
        return
    if not test_build_enabled(st.kit):
        return
    os._exit(99)


def canonical_json(obj):
    return json.dumps(obj, separators=(",", ":"), sort_keys=True)


def proc_starttime(pid):
    try:
        with open("/proc/%s/stat" % pid, "r", encoding="utf-8") as fh:
            data = fh.read()
        fields = data[data.rfind(")") + 2 :].split()
        return fields[19]
    except (OSError, IndexError):
        return None


def proc_uid(pid):
    try:
        with open("/proc/%s/status" % pid, "r", encoding="utf-8") as fh:
            for line in fh:
                if line.startswith("Uid:"):
                    return int(line.split()[1])
    except (OSError, ValueError, IndexError):
        return None
    return None


def proc_cmdline(pid):
    try:
        with open("/proc/%s/cmdline" % pid, "rb") as fh:
            return [a.decode("utf-8", "surrogateescape") for a in fh.read().split(b"\0") if a]
    except OSError:
        return []


def write_child_identity(st, proc):
    """Best effort while writing: an unrecorded server is still found by its
    command line, and a full disk must not stop it from being started."""
    if proc is None:
        for path in (st.child_pid_path, st.child_start_path):
            if os.path.lexists(path):
                try:
                    os.remove(path)
                except OSError:
                    pass
        return
    start = proc_starttime(proc.pid) or ""
    try:
        write_regular(st.child_pid_path, ("%s\n" % proc.pid).encode("ascii"), 0o600)
        write_regular(st.child_start_path, ("%s\n" % start).encode("ascii"), 0o600)
    except OSError:
        log_update(st, "the server process could not be recorded")


def web_process_matches(st, pid, expect_start=None):
    if proc_uid(pid) != os.getuid():
        return False
    start = proc_starttime(pid)
    if start is None:
        return False
    if expect_start and start != expect_start:
        return False
    args = proc_cmdline(pid)
    if len(args) < 4 or args[1] != "instance" or args[2] != "serve":
        return False
    try:
        idx = args.index("--state-dir")
        state = os.path.realpath(args[idx + 1])
    except (ValueError, IndexError, OSError):
        return False
    return state == os.path.realpath(st.state)


def find_web_pids(st):
    found = []
    try:
        names = os.listdir("/proc")
    except OSError:
        return found
    for name in names:
        if not name.isdigit():
            continue
        pid = int(name)
        if web_process_matches(st, pid):
            found.append(pid)
    return found


def stop_pid(pid):
    try:
        os.kill(pid, signal.SIGTERM)
    except OSError:
        return
    deadline = time.time() + STOP_SECONDS
    while time.time() < deadline:
        if not os.path.exists("/proc/%s" % pid):
            return
        time.sleep(0.25)
    try:
        os.kill(pid, signal.SIGKILL)
    except OSError:
        return
    deadline = time.time() + 2
    while time.time() < deadline:
        if not os.path.exists("/proc/%s" % pid):
            return
        time.sleep(0.1)


def open_supervisor_lock(st):
    """Held by a live supervisor for its whole life and never passed to the
    web child, so it tells a running supervisor from an orphaned child."""
    ensure_dir(st.run_dir)
    path = os.path.join(st.run_dir, "supervisor.lock")
    refuse_symlink(path, "supervisor lock")
    fd = os.open(path, os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW | os.O_CLOEXEC, 0o600)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        os.close(fd)
        die("another supervisor is running for this instance")
    return fd


def recover_orphan(st, held=False):
    ensure_dir(st.run_dir)
    if not held:
        fd = open_supervisor_lock(st)
        try:
            return _recover_orphan(st)
        finally:
            os.close(fd)
    return _recover_orphan(st)


def _recover_orphan(st):
    recorded = None
    start = None
    if os.path.isfile(st.child_pid_path) and not os.path.islink(st.child_pid_path):
        try:
            recorded = int(read_regular(st.child_pid_path, 32, "child.pid").decode("ascii").strip())
        except (RunnerError, ValueError):
            recorded = None
    if os.path.isfile(st.child_start_path) and not os.path.islink(st.child_start_path):
        try:
            start = read_regular(st.child_start_path, 32, "child.starttime").decode("ascii").strip()
        except RunnerError:
            start = None
    targets = []
    if recorded and web_process_matches(st, recorded, start):
        targets.append(recorded)
    for pid in find_web_pids(st):
        if pid not in targets:
            targets.append(pid)
    for pid in targets:
        if not web_process_matches(st, pid):
            die("refusing to stop pid %s: orphan identity did not match" % pid)
        stop_pid(pid)
    write_child_identity(st, None)
    if os.path.lexists(st.update_sock):
        try:
            os.unlink(st.update_sock)
        except OSError:
            pass


def acquire_lease_recovering(st):
    # Only the supervisor calls this, while it holds the supervisor lock.
    try:
        return acquire_lease(st, True)
    except RunnerError:
        recover_orphan(st, held=True)
        return acquire_lease(st, True)


def acquire_control_lock(st, wait=True):
    """Serializes every writer of staging/ and releases/. Browser jobs wait for
    it; CLI callers pass wait=False and are refused at once when it is held."""
    refuse_symlink(st.lock_path, "lock")
    fd = os.open(st.lock_path, os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    os.chmod(st.lock_path, 0o600)
    flags = fcntl.LOCK_EX if wait else fcntl.LOCK_EX | fcntl.LOCK_NB
    try:
        fcntl.flock(fd, flags)
    except BlockingIOError:
        os.close(fd)
        die("another update is running")
    return fd


def updater_connect(st):
    ensure_dir(st.updater_dir, 0o700)
    created = not os.path.lexists(st.updater_db)
    if os.path.lexists(st.updater_db):
        refuse_symlink(st.updater_db, "updater database")
    conn = sqlite3.connect(st.updater_db, timeout=5, check_same_thread=False)
    conn.row_factory = sqlite3.Row
    conn.execute("PRAGMA foreign_keys=ON")
    conn.execute("PRAGMA journal_mode=DELETE")
    conn.execute("PRAGMA synchronous=FULL")
    if created or not conn.execute(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name='meta'"
    ).fetchone():
        conn.executescript(
            """
            CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS grants(
                account_id INTEGER NOT NULL PRIMARY KEY,
                generation INTEGER NOT NULL,
                granted_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS jobs(
                id TEXT PRIMARY KEY,
                op TEXT NOT NULL,
                actor TEXT NOT NULL,
                args TEXT NOT NULL,
                upload_sha256 TEXT,
                state TEXT NOT NULL,
                phase TEXT NOT NULL,
                from_ver TEXT,
                target TEXT,
                txid TEXT,
                at TEXT NOT NULL,
                error TEXT,
                active_version TEXT,
                grant_generation INTEGER,
                created_unix INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS requests(
                id TEXT PRIMARY KEY,
                actor TEXT NOT NULL,
                op TEXT NOT NULL,
                args TEXT NOT NULL,
                upload_sha256 TEXT,
                result TEXT NOT NULL,
                created_unix INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS audit(
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                at TEXT NOT NULL,
                id TEXT,
                instance TEXT NOT NULL,
                env TEXT NOT NULL,
                actor TEXT NOT NULL,
                op TEXT,
                phase TEXT,
                from_ver TEXT,
                target TEXT,
                txid TEXT,
                error TEXT
            );
            """
        )
        conn.commit()
        seed_high_water(st, conn)
    if "safety_backup" not in [row[1] for row in conn.execute("PRAGMA table_info(jobs)")]:
        try:
            conn.execute("ALTER TABLE jobs ADD COLUMN safety_backup TEXT")
            conn.commit()
        except sqlite3.OperationalError as exc:
            # Another thread added it between the check and here.
            if "duplicate column" not in str(exc):
                raise
    os.chmod(st.updater_db, 0o600)
    os.chmod(st.updater_dir, 0o700)
    return conn


def seed_high_water(st, conn):
    row = conn.execute("SELECT value FROM meta WHERE key='high_water_digest'").fetchone()
    if row is not None:
        return
    digest = ""
    current = None
    try:
        current = load_current(st)
    except RunnerError:
        current = None
    if current:
        try:
            rel, _about = verify_release_files(st, current["highest_healthy"])
            digest = rel["sha256"]
        except RunnerError:
            digest = ""
    conn.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES('high_water_digest', ?)",
        (digest,),
    )
    conn.commit()


def high_water_digest(st, conn):
    seed_high_water(st, conn)
    row = conn.execute("SELECT value FROM meta WHERE key='high_water_digest'").fetchone()
    return row["value"] if row else ""


def set_high_water_digest(st, conn, digest):
    conn.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES('high_water_digest', ?)",
        (digest,),
    )


def audit_write(st, conn, event):
    actor = event.get("actor")
    conn.execute(
        """
        INSERT INTO audit(at, id, instance, env, actor, op, phase, from_ver, target, txid, error)
        VALUES(?,?,?,?,?,?,?,?,?,?,?)
        """,
        (
            event.get("at") or utc_now(),
            event.get("id"),
            st.instance,
            st.env,
            canonical_json(actor) if not isinstance(actor, str) else actor,
            event.get("op"),
            event.get("phase"),
            event.get("from"),
            event.get("target"),
            event.get("txid"),
            event.get("error"),
        ),
    )


def cli_actor():
    return {"kind": "cli", "uid": os.getuid(), "user": None, "app": None}


def web_actor(account_id):
    return {"kind": "web", "uid": None, "account_id": account_id}


FORBIDDEN_AUDIT_INTERVAL = 60
_forbidden_seen = {}
_forbidden_lock = threading.Lock()


def audit_forbidden(st, conn, req_id, actor, op, target):
    """Record a refused request, at most once a minute per actor and op, so
    a signed-in user without a grant cannot flood the audit table."""
    key = (actor.get("account_id"), op)
    now = time.monotonic()
    with _forbidden_lock:
        last = _forbidden_seen.get(key)
        if last is not None and now - last < FORBIDDEN_AUDIT_INTERVAL:
            return
        _forbidden_seen[key] = now
        if len(_forbidden_seen) > 4096:
            _forbidden_seen.clear()
    try:
        audit_write(
            st,
            conn,
            {
                "id": req_id,
                "actor": web_actor(actor.get("account_id")),
                "op": op,
                "phase": "queued",
                "from": None,
                "target": target,
                "txid": None,
                "error": "forbidden",
            },
        )
        conn.commit()
    except sqlite3.Error:
        raise ProtocolError("storage", req_id)


def audit_job_outcome(st, conn, job_id):
    """Make sure every finished browser job has a final audit row."""
    row = conn.execute("SELECT * FROM jobs WHERE id=?", (job_id,)).fetchone()
    if row is None or row["state"] in ("queued", "running"):
        return
    done = conn.execute(
        "SELECT 1 FROM audit WHERE id=? AND phase='done' LIMIT 1", (job_id,)
    ).fetchone()
    if done is not None:
        return
    try:
        actor = json.loads(row["actor"])
    except (TypeError, ValueError):
        actor = {}
    if not isinstance(actor, dict):
        actor = {}
    audit_write(
        st,
        conn,
        {
            "id": job_id,
            "actor": web_actor(actor.get("account_id")),
            "op": row["op"],
            "phase": "done",
            "from": row["from_ver"],
            "target": row["target"] or restore_fields(row).get("name"),
            "txid": row["txid"],
            "error": row["error"],
        },
    )
    conn.commit()


def audit_cli(st, op, frm, target, txid, error=None, phase="done"):
    conn = updater_connect(st)
    try:
        audit_write(
            st,
            conn,
            {
                "id": None,
                "actor": cli_actor(),
                "op": op,
                "phase": phase,
                "from": frm,
                "target": target,
                "txid": txid,
                "error": error,
            },
        )
        conn.commit()
    finally:
        conn.close()


def owner_account_id(st):
    refuse_wal(st.db)
    conn = sqlite3.connect("file:%s?mode=ro" % quote(st.db), uri=True)
    try:
        conn.execute("PRAGMA trusted_schema=OFF")
        row = conn.execute(
            "SELECT account_id FROM FW_InstanceOwner WHERE id=1"
        ).fetchone()
    except sqlite3.Error as exc:
        die("owner account lookup failed: %s" % exc)
    finally:
        conn.close()
    if row is None or row[0] is None:
        return None
    try:
        account_id = int(row[0])
    except (TypeError, ValueError):
        return None
    if account_id < 1:
        return None
    return account_id


def acquire_grant_lock(st):
    """Held while the grant changes, and by a restore from its last grant check
    until the change it allows is on its way, so neither can slip past the other."""
    ensure_dir(st.updater_dir, 0o700)
    path = os.path.join(st.updater_dir, "grant.lock")
    fd = os.open(path, os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW | os.O_CLOEXEC, 0o600)
    fcntl.flock(fd, fcntl.LOCK_EX)
    return fd


def require_grant(st, conn, job_id, account_id):
    """The account is still the owner and holds the grant the job was admitted with."""
    generation = live_grant(st, conn, account_id)
    row = conn.execute("SELECT grant_generation FROM jobs WHERE id=?", (job_id,)).fetchone()
    if generation is None or row is None or int(row["grant_generation"]) != generation:
        raise ProtocolError("forbidden")


def cmd_update_operator(st, action, account_id):
    lock_fd = None if action == "list" else acquire_grant_lock(st)
    try:
        return update_operator(st, action, account_id)
    finally:
        if lock_fd is not None:
            os.close(lock_fd)


def update_operator(st, action, account_id):
    conn = updater_connect(st)
    try:
        if action == "list":
            rows = conn.execute(
                "SELECT account_id, generation, granted_at FROM grants ORDER BY account_id"
            ).fetchall()
            if not rows:
                print("no update operators")
                return 0
            for row in rows:
                print(
                    "account_id=%s generation=%s granted_at=%s"
                    % (row["account_id"], row["generation"], row["granted_at"])
                )
            return 0
        owner = owner_account_id(st)
        if owner is None:
            die("grant requires a claimed owner account")
        if account_id is None or account_id == "":
            account_id = owner
        try:
            account_id = int(account_id)
        except (TypeError, ValueError):
            die("update-operator %s requires the owner account ID" % action)
        if account_id != owner:
            die("update rights belong to the owner account ID")
        if action == "grant":
            prev = conn.execute("SELECT value FROM meta WHERE key='grant_generation'").fetchone()
            top = conn.execute("SELECT MAX(generation) AS g FROM grants").fetchone()
            generation = max(int(prev["value"]) if prev else 0, int(top["g"] or 0)) + 1
            conn.execute(
                "INSERT INTO meta(key, value) VALUES('grant_generation', ?) "
                "ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                (str(generation),),
            )
            conn.execute("DELETE FROM grants")
            conn.execute(
                "INSERT INTO grants(account_id, generation, granted_at) VALUES(?,?,?)",
                (account_id, generation, utc_now()),
            )
            audit_write(
                st,
                conn,
                {
                    "id": None,
                    "actor": cli_actor(),
                    "op": "grant",
                    "phase": "done",
                    "from": None,
                    "target": str(account_id),
                    "txid": None,
                    "error": None,
                },
            )
            conn.commit()
            print("granted: account_id=%s generation=%s" % (account_id, generation))
            return 0
        if action == "revoke":
            conn.execute("DELETE FROM grants WHERE account_id=?", (account_id,))
            audit_write(
                st,
                conn,
                {
                    "id": None,
                    "actor": cli_actor(),
                    "op": "revoke",
                    "phase": "done",
                    "from": None,
                    "target": str(account_id),
                    "txid": None,
                    "error": None,
                },
            )
            conn.commit()
            print("revoked: account_id=%s" % account_id)
            return 0
        die("unknown update-operator action")
    finally:
        conn.close()
    return 2


def live_grant(st, conn, account_id):
    owner = owner_account_id(st)
    if owner is None or int(account_id) != owner:
        return None
    row = conn.execute(
        "SELECT account_id, generation FROM grants WHERE account_id=?",
        (owner,),
    ).fetchone()
    if row is None:
        return None
    return int(row["generation"])


def update_protocol_ok(st, version, signed_only=False):
    try:
        with verified_release(st, version) as (rel, fd):
            if signed_only and rel["source"] != "signed":
                return False
            proc = probe_executable(fd, "--update-protocol")
            return proc.returncode == 0 and proc.stdout.strip() == b'{"v":1}'
    except (RunnerError, OSError, subprocess.TimeoutExpired):
        return False


_PROTOCOL_CACHE = {}
_PROTOCOL_CACHE_LOCK = threading.Lock()


def release_identity(st, version):
    """Changes whenever a file of the release is replaced or written."""
    parts = []
    for name in ("formalys-web", "release.json", "manifest.json", "manifest.sig"):
        try:
            info = os.lstat(os.path.join(st.release_dir(version), name))
        except OSError:
            parts.append(None)
            continue
        parts.append((info.st_dev, info.st_ino, info.st_mode, info.st_size, info.st_mtime_ns, info.st_ctime_ns))
    return tuple(parts)


def update_protocol_shown(st, version, signed_only=False):
    """update_protocol_ok for the status page, which is polled.

    A full check reads, hashes and starts the whole executable, too slow for
    every poll. The answer is kept until a file of the release changes; a refusal
    is kept for a minute, since a slow machine can cause one. Only what is shown depends on it: apply and rollback always check in full.
    """
    key = (st.release_dir(version), signed_only)
    with _PROTOCOL_CACHE_LOCK:
        identity = release_identity(st, version)
        known = _PROTOCOL_CACHE.get(key)
        if known is not None and known[0] == identity and (known[1] or time.monotonic() < known[2]):
            return known[1]
        answer = update_protocol_ok(st, version, signed_only)
        _PROTOCOL_CACHE[key] = (identity, answer, time.monotonic() + 60)
        return answer


def version_eligible(st, version, current, for_rollback=False, check=update_protocol_ok):
    if not check(st, version, signed_only=True):
        return False
    if current and not check(st, current["current"]):
        return False
    if for_rollback:
        return current and version == current.get("previous")
    if current and version_gt(current["highest_healthy"], version):
        return False
    return True


def job_from_row(row):
    if row is None:
        return None
    return {
        "id": row["id"],
        "op": row["op"],
        "state": row["state"],
        "phase": row["phase"],
        "from": row["from_ver"],
        "target": row["target"],
        "txid": row["txid"],
        "at": row["at"],
        "error": row["error"],
        "message": BROWSER_SCHEMA_MESSAGE if row["error"] == "incompatible" else None,
        "active_version": row["active_version"],
        **restore_fields(row),
    }


def restore_fields(row):
    if row["op"] != "restore":
        return {}
    try:
        name = json.loads(row["args"]).get("name")
    except (ValueError, AttributeError):
        name = None
    return {"name": name, "safety_backup": row["safety_backup"]}


def load_update_job_receipt(st):
    if not os.path.lexists(st.updater_db):
        current = None
        try:
            current = load_current(st)
        except RunnerError:
            return None
        return legacy_switch(current)
    conn = updater_connect(st)
    try:
        row = conn.execute(
            "SELECT * FROM jobs ORDER BY created_unix DESC, id DESC LIMIT 1"
        ).fetchone()
        if row is not None:
            return job_from_row(row)
    finally:
        conn.close()
    try:
        return legacy_switch(load_current(st))
    except RunnerError:
        return None


def legacy_switch(current):
    if not current:
        return None
    last = current.get("last")
    if not last:
        return None
    state = "succeeded" if last.get("result") == "success" else "failed"
    return {
        "id": None,
        "op": None,
        "state": state,
        "phase": "done",
        "from": last.get("from"),
        "target": last.get("target"),
        "txid": last.get("txid"),
        "at": last.get("at"),
        "error": None if state == "succeeded" else "trial_failed",
        "active_version": current.get("current"),
    }


def staged_list(st, current):
    items = []
    if not os.path.isdir(st.releases):
        return items
    names = [name for name in os.listdir(st.releases) if VERSION_RE.fullmatch(name)]
    names.sort(key=parse_version, reverse=True)
    try:
        bundled = bundled_version(st)
    except (RunnerError, OSError, subprocess.TimeoutExpired):
        bundled = None
    for name in names:
        if current and name == current.get("current"):
            continue
        try:
            rel = load_release_json(st, name)
        except RunnerError:
            continue
        items.append(
            {
                "version": name,
                "source": rel["source"],
                "eligible": version_eligible(st, name, current, check=update_protocol_shown),
                # Without the bundled version nothing is offered: a deletion would refuse.
                "removable": bool(current) and bundled is not None
                and delete_refusal(st, current, name, bundled) is None,
            }
        )
        if len(items) >= STAGED_LIMIT:
            break
    return items


def previous_obj(st, current):
    previous = current.get("previous") if current else None
    if not previous:
        return None
    try:
        rel = load_release_json(st, previous)
        source = rel["source"]
    except RunnerError:
        source = "bundled"
    return {
        "version": previous,
        "source": source,
        "eligible": version_eligible(
            st, previous, current, for_rollback=True, check=update_protocol_shown
        ),
    }


def latest_obj(st, current):
    path = os.path.join(st.staging, "latest-cache.json")
    if not os.path.isfile(path) or os.path.islink(path):
        return None
    try:
        obj = load_json_strict(read_regular(path, MAX_META, "latest-cache.json"), "latest-cache.json")
    except RunnerError:
        return None
    if not isinstance(obj, dict):
        return None
    version = obj.get("version")
    try:
        parse_version(version)
    except RunnerError:
        return None
    eligible = False
    if current:
        if os.path.isdir(st.release_dir(version)):
            eligible = version_eligible(st, version, current, check=update_protocol_shown)
        else:
            eligible = not version_gt(current["highest_healthy"], version)
        try:
            if version_gt(str(obj.get("min_runner") or "0.0.0"), RUNNER_VERSION):
                eligible = False
        except RunnerError:
            eligible = False
    return {
        "version": version,
        "min_runner": obj.get("min_runner"),
        "input_min": obj.get("input_min"),
        "input_max": obj.get("input_max"),
        "output": obj.get("output"),
        "notes": obj.get("notes"),
        "eligible": bool(eligible),
    }


def save_latest_cache(st, parsed):
    ensure_dir(st.staging)
    obj = {
        "version": parsed["version"],
        "min_runner": parsed["min_runner"],
        "input_min": parsed["schema"]["input_min"],
        "input_max": parsed["schema"]["input_max"],
        "output": parsed["schema"]["output"],
        "notes": parsed["obj"]["notes"],
    }
    write_regular(
        os.path.join(st.staging, "latest-cache.json"),
        canonical_json(obj).encode("utf-8") + b"\n",
        0o600,
    )


def status_payload(st, conn, receipt_id=None):
    current = load_current(st) or {
        "current": None,
        "previous": None,
        "highest_healthy": None,
    }
    job = None
    if receipt_id:
        row = conn.execute("SELECT * FROM jobs WHERE id=?", (receipt_id,)).fetchone()
        if row is None:
            req = conn.execute("SELECT result FROM requests WHERE id=?", (receipt_id,)).fetchone()
            if req is None:
                return None
            try:
                stored = json.loads(req["result"])
            except ValueError:
                stored = None
            job = stored
        else:
            job = job_from_row(row)
    else:
        row = conn.execute(
            "SELECT * FROM jobs WHERE state IN ('queued','running') ORDER BY created_unix DESC LIMIT 1"
        ).fetchone()
        if row is None:
            row = conn.execute(
                "SELECT * FROM jobs ORDER BY created_unix DESC, id DESC LIMIT 1"
            ).fetchone()
        job = job_from_row(row)
    last_row = conn.execute(
        """
        SELECT * FROM jobs
        WHERE op IN ('apply','rollback') AND state IN ('succeeded','failed','restored')
        ORDER BY created_unix DESC, id DESC LIMIT 1
        """
    ).fetchone()
    last_switch = job_from_row(last_row) if last_row is not None else legacy_switch(current)
    return {
        "runner": RUNNER_VERSION,
        "current": current.get("current"),
        "previous": previous_obj(st, current) if current.get("current") else None,
        "highest_healthy": current.get("highest_healthy"),
        "latest": latest_obj(st, current) if current.get("current") else None,
        "staged": staged_list(st, current) if current.get("current") else [],
        "last_switch": last_switch,
        "job": job,
        "now": int(time.time()),
        "features": list(FEATURES),
    }


def map_runner_error(exc):
    text = str(exc).lower()
    if isinstance(exc, (NetworkError, ReleaseError)):
        return exc.update_code
    if "download" in text or "network" in text:
        return "network"
    if isinstance(exc, VerifyError) or "signature" in text or "digest" in text or "manifest" in text:
        return "verification"
    if "disk" in text or "space" in text:
        return "no_space"
    if "downgrade" in text or "highest_healthy" in text:
        return "downgrade"
    if "schema" in text or "incompatible" in text:
        return "incompatible"
    if "timeout" in text:
        return "timeout"
    if "wal" in text or "storage" in text or "integrity" in text:
        return "storage"
    return "storage"


class ProtocolError(Exception):
    def __init__(self, code, req_id=None):
        Exception.__init__(self, code)
        self.code = code
        self.req_id = req_id


def reply_ok(req_id, result):
    return {"v": 1, "id": req_id, "ok": True, "result": result, "error": None}


def reply_err(req_id, code):
    if code not in ERROR_CODES:
        code = "bad_request"
    return {"v": 1, "id": req_id, "ok": False, "result": None, "error": {"code": code}}


def send_reply(conn, obj):
    payload = canonical_json(obj).encode("utf-8") + b"\n"
    if len(payload) > MAX_REPLY:
        payload = canonical_json(reply_err(obj.get("id"), "storage")).encode("utf-8") + b"\n"
    conn.sendall(payload)


def read_exact(conn, size, idle, total):
    deadline = time.time() + total
    data = bytearray(size)
    view = memoryview(data)
    got = 0
    while got < size:
        remaining = deadline - time.time()
        if remaining <= 0:
            raise ProtocolError("timeout")
        wait = min(idle, remaining)
        ready, _, _ = select.select([conn], [], [], wait)
        if not ready:
            raise ProtocolError("timeout")
        n = conn.recv_into(view[got:], min(1024 * 1024, size - got))
        if not n:
            raise ProtocolError("bad_request")
        got += n
    return bytes(data)


def read_request_line(conn):
    deadline = time.time() + ADMIT_TIMEOUT
    data = b""
    while b"\n" not in data:
        remaining = deadline - time.time()
        if remaining <= 0:
            raise ProtocolError("timeout")
        ready, _, _ = select.select([conn], [], [], remaining)
        if not ready:
            raise ProtocolError("timeout")
        chunk = conn.recv(min(1024, MAX_REQUEST + 1 - len(data)))
        if not chunk:
            raise ProtocolError("bad_request")
        data += chunk
        if len(data) > MAX_REQUEST:
            raise ProtocolError("bad_request")
    line, rest = data.split(b"\n", 1)
    if rest:
        raise ProtocolError("bad_request")
    if len(line) > MAX_REQUEST:
        raise ProtocolError("bad_request")
    return line


def parse_request(line):
    try:
        obj = load_json_strict(line, "request")
    except RunnerError:
        raise ProtocolError("bad_request")
    try:
        require_keys(obj, REQUEST_KEYS, "request")
    except RunnerError:
        raise ProtocolError("bad_request")
    if obj.get("v") != 1:
        raise ProtocolError("bad_request", obj.get("id") if isinstance(obj.get("id"), str) else None)
    req_id = obj.get("id")
    if not isinstance(req_id, str) or not ID_RE.fullmatch(req_id):
        raise ProtocolError("bad_request")
    op = obj.get("op")
    if op not in ALL_OPS:
        raise ProtocolError("bad_request", req_id)
    actor = obj.get("actor")
    try:
        require_keys(actor, ACTOR_KEYS, "actor")
    except RunnerError:
        raise ProtocolError("bad_request", req_id)
    account_id = actor.get("account_id")
    if isinstance(account_id, bool) or not isinstance(account_id, int) or account_id < 1:
        raise ProtocolError("bad_request", req_id)
    args = obj.get("args")
    if not isinstance(args, dict):
        raise ProtocolError("bad_request", req_id)
    parse_op_args(op, args, req_id)
    return {"v": 1, "id": req_id, "op": op, "actor": {"account_id": account_id}, "args": args}


def parse_op_args(op, args, req_id):
    if op == "status":
        try:
            require_keys(args, ("id",), "args")
        except RunnerError:
            raise ProtocolError("bad_request", req_id)
        rid = args.get("id")
        if rid is not None and (not isinstance(rid, str) or not ID_RE.fullmatch(rid)):
            raise ProtocolError("bad_request", req_id)
        return
    if op == "check":
        try:
            require_keys(args, (), "args")
        except RunnerError:
            raise ProtocolError("bad_request", req_id)
        return
    if op == "fetch":
        try:
            require_keys(args, ("version",), "args")
            parse_version(require_str(args.get("version"), "version"))
        except RunnerError:
            raise ProtocolError("bad_request", req_id)
        return
    if op == "upload":
        try:
            require_keys(args, ("size",), "args")
            size = require_int(args.get("size"), "size")
        except RunnerError:
            raise ProtocolError("bad_request", req_id)
        if size < 1:
            raise ProtocolError("bad_request", req_id)
        if size > MAX_BUNDLE:
            raise ProtocolError("too_large", req_id)
        return
    if op == "restore":
        try:
            require_keys(args, ("name", "confirm"), "args")
        except RunnerError:
            raise ProtocolError("bad_request", req_id)
        if not valid_backup_name(args.get("name")) or args.get("confirm") is not True:
            raise ProtocolError("bad_request", req_id)
        return
    if op in ("apply", "rollback", "delete"):
        try:
            require_keys(args, ("version", "if_current", "confirm"), "args")
            parse_version(require_str(args.get("version"), "version"))
            parse_version(require_str(args.get("if_current"), "if_current"))
        except RunnerError:
            raise ProtocolError("bad_request", req_id)
        if args.get("confirm") is not True:
            raise ProtocolError("bad_request", req_id)
        return
    raise ProtocolError("bad_request", req_id)


def id_in_window(req_id):
    stamp = int(req_id.split("-", 1)[0])
    now = int(time.time())
    if stamp > now + ID_FUTURE:
        return False
    if stamp < now - ID_MAX_AGE:
        return False
    return True


def lookup_dedup(conn, req, upload_sha):
    row = conn.execute("SELECT * FROM requests WHERE id=?", (req["id"],)).fetchone()
    if row is None:
        return None
    actor = canonical_json(req["actor"])
    args = canonical_json(req["args"])
    same = (
        row["actor"] == actor
        and row["op"] == req["op"]
        and row["args"] == args
        and (row["upload_sha256"] or "") == (upload_sha or "")
    )
    if not same:
        raise ProtocolError("id_conflict", req["id"])
    try:
        return json.loads(row["result"])
    except ValueError:
        raise ProtocolError("storage", req["id"])


def store_request(conn, req, upload_sha, result):
    conn.execute(
        """
        INSERT INTO requests(id, actor, op, args, upload_sha256, result, created_unix)
        VALUES(?,?,?,?,?,?,?)
        """,
        (
            req["id"],
            canonical_json(req["actor"]),
            req["op"],
            canonical_json(req["args"]),
            upload_sha,
            canonical_json(result),
            int(time.time()),
        ),
    )


def insert_job(conn, req, generation, frm, target):
    now = utc_now()
    conn.execute(
        """
        INSERT INTO jobs(id, op, actor, args, upload_sha256, state, phase, from_ver, target,
                         txid, at, error, active_version, grant_generation, created_unix)
        VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
        """,
        (
            req["id"],
            req["op"],
            canonical_json(req["actor"]),
            canonical_json(req["args"]),
            None,
            "queued",
            "queued",
            frm,
            target,
            None,
            now,
            None,
            frm,
            generation,
            int(time.time()),
        ),
    )
    row = conn.execute("SELECT * FROM jobs WHERE id=?", (req["id"],)).fetchone()
    return job_from_row(row)


def update_job(conn, job_id, **fields):
    if not fields:
        return
    cols = []
    vals = []
    mapping = {
        "state": "state",
        "phase": "phase",
        "from": "from_ver",
        "from_ver": "from_ver",
        "target": "target",
        "txid": "txid",
        "at": "at",
        "error": "error",
        "active_version": "active_version",
        "upload_sha256": "upload_sha256",
        "safety_backup": "safety_backup",
    }
    for key, value in fields.items():
        cols.append("%s=?" % mapping[key])
        vals.append(value)
    vals.append(job_id)
    conn.execute("UPDATE jobs SET %s WHERE id=?" % ",".join(cols), vals)


def current_job(conn, job_id):
    return job_from_row(conn.execute("SELECT * FROM jobs WHERE id=?", (job_id,)).fetchone())


class Supervisor(object):
    def __init__(self, st):
        self.st = st
        self.lease_fd = None
        self.log_fd = None
        self.child = None
        self.listen = None
        self.lock = threading.RLock()
        self.job_busy = False
        self.stop_flag = False
        self.blocked = False
        self.failed_start = False
        self.db_lock = threading.Lock()
        self.job_lock = threading.Lock()

    def reserve_job(self):
        with self.job_lock:
            if self.job_busy:
                return False
            self.job_busy = True
            return True

    def release_job(self):
        with self.job_lock:
            self.job_busy = False

    def set_child(self, proc):
        with self.lock:
            self.child = proc
            write_child_identity(self.st, proc)

    def child_pid(self):
        with self.lock:
            proc = self.child
            if proc is None or proc.poll() is not None:
                return None
            return proc.pid

    def peer_allowed(self, conn):
        try:
            raw = conn.getsockopt(socket.SOL_SOCKET, SO_PEERCRED, struct.calcsize(PEERCRED_FMT))
            pid, uid, _gid = struct.unpack(PEERCRED_FMT, raw)
        except (OSError, struct.error):
            return False
        if uid != os.getuid():
            return False
        expect = self.child_pid()
        return expect is not None and pid == expect


def bind_update_socket(st):
    encoded = os.fsencode(st.update_sock)
    if len(encoded) > 107:
        die("update socket pathname exceeds 107 bytes")
    ensure_dir(st.run_dir, 0o700)
    st_run = os.lstat(st.run_dir)
    if not stat.S_ISDIR(st_run.st_mode) or st_run.st_uid != os.getuid():
        die("run directory ownership or type is invalid")
    if (st_run.st_mode & 0o777) != 0o700:
        os.chmod(st.run_dir, 0o700)
    if os.path.lexists(st.update_sock):
        st_sock = os.lstat(st.update_sock)
        if stat.S_ISLNK(st_sock.st_mode) or not stat.S_ISSOCK(st_sock.st_mode):
            die("update socket path is not a socket")
        os.unlink(st.update_sock)
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock.bind(st.update_sock)
    os.chmod(st.update_sock, 0o600)
    sock.listen(16)
    sock.setblocking(False)
    return sock


def clean_spool(st):
    ensure_dir(st.staging)
    for name in os.listdir(st.staging):
        if name.startswith("job-") or name.endswith(".part") or name.endswith(".tmp"):
            path = os.path.join(st.staging, name)
            try:
                if os.path.isdir(path) and not os.path.islink(path):
                    shutil.rmtree(path, ignore_errors=True)
                elif os.path.lexists(path):
                    os.remove(path)
            except OSError:
                pass


def close_job(st, conn, row, current, fallback):
    """Finish the receipt of a job that nobody is working on any more.

    The update pointer says what became of its transaction. A transaction that
    is still pending is left for the start that finishes it.
    """
    pending = current.get("pending") if current else None
    last = current.get("last") if current else None
    txid = row["txid"]
    if pending and txid and pending.get("txid") == txid:
        return
    restored = restore_outcome(current, txid)
    if restored:
        state, error = restored
    elif last and txid and last.get("txid") == txid:
        state = "succeeded" if last.get("result") == "success" else "restored"
        error = None if state == "succeeded" else "trial_failed"
    else:
        state, error = "failed", fallback
    update_job(
        conn,
        row["id"],
        state=state,
        phase="done",
        error=error,
        active_version=current.get("current") if current else None,
        at=utc_now(),
    )
    if row["op"] == "restore":
        log_restore(st, row["id"], "done", error, state)


def clean_leftovers(st):
    """Scratch directories of a killed runner or helper. Only at supervisor
    start: the server is stopped then, so no backup job owns any of them."""
    for base, prefixes in (
        (st.backup_sets, (".scratch-", ".delete-")),
        (st.state, ("formalys-snap-", ".restore-")),
        (st.releases, (DELETED_PREFIX,)),
    ):
        remove_leftovers(base, prefixes)


def reconcile_jobs(st, conn):
    current = load_current(st)
    rows = conn.execute(
        "SELECT * FROM jobs WHERE state IN ('queued','running')"
    ).fetchall()
    for row in rows:
        close_job(st, conn, row, current, "interrupted")
    conn.commit()
    unaudited = conn.execute(
        "SELECT id FROM jobs WHERE state NOT IN ('queued','running') AND id NOT IN "
        "(SELECT id FROM audit WHERE phase='done' AND id IS NOT NULL)"
    ).fetchall()
    for row in unaudited:
        audit_job_outcome(st, conn, row["id"])


def reconcile_at_start(st):
    """Job receipts can wait for a later start; recovering the server cannot."""
    try:
        db = updater_connect(st)
        try:
            reconcile_jobs(st, db)
        finally:
            db.close()
    except (OSError, sqlite3.Error):
        log_update(st, "the update jobs could not be reconciled")


def browser_switch_guard(st, current, target, rollback=False):
    if not update_protocol_ok(st, current["current"]):
        raise ProtocolError("unsupported_protocol")
    try:
        rel = load_release_json(st, target)
    except RunnerError:
        raise ProtocolError("not_found")
    if rel["source"] != "signed":
        raise ProtocolError("legacy_target")
    if not update_protocol_ok(st, target):
        raise ProtocolError("legacy_target")
    _, about = verify_release_files(st, target)
    db_schema = read_db_info(st.db, st.instance, st.env, st.origin)["schema"]
    man = None
    if rel["source"] == "signed":
        man = parse_manifest(
            read_regular(
                os.path.join(st.release_dir(target), "manifest.json"),
                MAX_MANIFEST,
                "manifest.json",
            ),
            target,
        )
        if not browser_schema_ok(man["schema"]):
            raise ProtocolError("incompatible")
    if db_schema != 11 or about["schema"] != 11:
        raise ProtocolError("incompatible")
    schema_compatible(about, db_schema, man["schema"] if man else None)
    if rollback:
        if target != current.get("previous"):
            raise ProtocolError("stale_selection")
        return
    if version_gt(current["highest_healthy"], target):
        raise ProtocolError("downgrade")
    if target == current["current"]:
        conn = updater_connect(st)
        try:
            recorded = high_water_digest(st, conn)
        finally:
            conn.close()
        if not recorded or recorded != rel["sha256"]:
            raise ProtocolError("downgrade")


def supervisor_stop_child(sup):
    with sup.lock:
        proc = sup.child
        sup.child = None
    stop_child(proc)
    write_child_identity(sup.st, None)
    deadline = time.time() + 5
    while time.time() < deadline:
        if listener_free(sup.st):
            return
        time.sleep(0.1)
    die("listener is still busy after stopping the server")


def run_apply_job(sup, conn, req, rollback=False):
    st = sup.st
    current = load_current(st)
    target = req["args"]["version"]
    frm = current["current"]
    update_job(conn, req["id"], state="running", phase="stopping", at=utc_now(), from_ver=frm, target=target)
    conn.commit()
    lock_fd = acquire_control_lock(st)
    txid = None
    stopped = False
    try:
        generation = live_grant(st, conn, req["actor"]["account_id"])
        row = conn.execute("SELECT grant_generation FROM jobs WHERE id=?", (req["id"],)).fetchone()
        if generation is None or row is None or int(row["grant_generation"]) != generation:
            raise ProtocolError("forbidden")
        current = load_current(st)
        if current.get("pending"):
            raise ProtocolError("busy")
        frm = current["current"]
        if req["args"]["if_current"] != frm:
            raise ProtocolError("stale_selection")
        browser_switch_guard(st, current, target, rollback=rollback)
        require_disk(st, snapshot_need(st))
        stopped = True
        supervisor_stop_child(sup)
        txid = os.urandom(8).hex()
        update_job(conn, req["id"], phase="snapshot", txid=txid, at=utc_now())
        conn.commit()
        snapshot_db(st, txid, frm, target)
        back = prepare_way_back(st, txid)
        current["pending"] = pending_obj(
            txid, "prepared", target, frm, "backups/updates/%s/web.db" % txid
        )
        current["pending"]["back"] = back
        save_current(st, current)
        update_job(conn, req["id"], phase="trial", txid=txid, at=utc_now())
        conn.commit()
        result = execute_pending(st, sup.lease_fd, sup.log_fd, False, st.update_sock, sup.set_child)
        stopped = False
        version = result["version"]
        error = "trial_failed" if result["failed"] else None
        if not error:
            rel = load_release_json(st, load_current(st)["highest_healthy"])
            set_high_water_digest(st, conn, rel["sha256"])
        update_job(
            conn, req["id"], state="restored" if error else "succeeded", phase="done",
            error=error, active_version=version, at=utc_now(),
        )
        audit_write(st, conn, {
            "id": req["id"], "actor": web_actor(req["actor"]["account_id"]), "op": req["op"],
            "phase": "done", "from": frm, "target": target, "txid": txid, "error": error,
        })
        conn.commit()
    except Exception as exc:
        code = exc.code if isinstance(exc, ProtocolError) else "storage"
        if isinstance(exc, RunnerError):
            code = map_runner_error(exc)
        if stopped:
            try:
                supervisor_stop_child(sup)
                # Before pending is published the original database is intact.
                # After publication use the same restart path as a new supervisor.
                start_selected(st, sup.lease_fd, sup.log_fd, False, st.update_sock, sup.set_child)
            except Exception:
                sup.blocked = True
                code = "recovery_failed"
        update_job(
            conn, req["id"], state="failed", phase="done",
            error=code if code in ERROR_CODES else "storage",
            active_version=(load_current(st) or {}).get("current") if not sup.blocked else None,
            at=utc_now(),
        )
        conn.commit()
        raise ProtocolError(code) from exc
    finally:
        os.close(lock_fd)


def valid_backup_name(name):
    return isinstance(name, str) and BACKUP_NAME_RE.fullmatch(name) is not None


def backup_set_dir(st, name):
    """The directory of one backup set, or None. Symlinks are not followed."""
    if not valid_backup_name(name):
        return None
    for path in (st.backup_sets, os.path.join(st.backup_sets, name)):
        try:
            if not stat.S_ISDIR(os.lstat(path).st_mode):
                return None
        except OSError:
            return None
    return path


def tree_size(path):
    try:
        info = os.lstat(path)
    except OSError:
        return 0
    if stat.S_ISREG(info.st_mode):
        return info.st_size
    if not stat.S_ISDIR(info.st_mode):
        return 0
    return sum(tree_size(os.path.join(path, name)) for name in os.listdir(path))


def live_data_size(st):
    return tree_size(st.db) + sum(tree_size(os.path.join(st.state, top)) for top in DATA_TREES)


def clean_restore_work(st):
    if os.path.islink(st.restore_work):
        os.unlink(st.restore_work)
    elif os.path.lexists(st.restore_work):
        shutil.rmtree(st.restore_work)


INSTANCE_ERRORS = {
    "no_space": "no_space",
    "storage": "storage",
    "busy": "busy",
    "incomplete": "backup_invalid",
    "corrupt": "backup_invalid",
    "wrong_instance": "backup_invalid",
    "key_mismatch": "backup_invalid",
    "backup_invalid": "backup_invalid",
    "archive_conflict": "archive_conflict",
}


def instance_command(st, fd, args, tmpdir=None):
    """Run `formalys-web instance ...` from the sealed, verified executable.

    The child gets none of the runner's environment. Its last output line is
    one JSON object; its error output is dropped, so no path or key is logged.
    """
    env = {"PATH": os.defpath, "LC_ALL": "C.UTF-8"}
    if tmpdir:
        env["TMPDIR"] = tmpdir
    try:
        proc = subprocess.run(
            ["formalys-web", "instance"] + args,
            executable="/proc/self/fd/%d" % fd,
            pass_fds=(fd,),
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            env=env,
            cwd="/",
            preexec_fn=die_with_runner(),
            timeout=INSTANCE_TIMEOUT,
        )
    except subprocess.TimeoutExpired:
        raise ProtocolError("timeout")
    lines = proc.stdout.strip().splitlines()
    try:
        result = json.loads(lines[-1].decode("utf-8")) if lines else None
    except ValueError:
        result = None
    if proc.returncode == 0 and isinstance(result, dict) and "error" not in result:
        return result
    code = result.get("error") if isinstance(result, dict) else None
    log_update(st, "instance %s failed with exit %s" % (args[0], proc.returncode))
    raise ProtocolError(INSTANCE_ERRORS.get(code if isinstance(code, str) else None, "storage"))


def is_blob_path(parts):
    """True for a file named by the digest of its content: a blob or a font."""
    if parts[0] == "fonts":
        name = parts[-1]
        return len(parts) == 2 and name.endswith(".ttf") and HEX64_RE.fullmatch(name[:-4]) is not None
    if parts[:2] == ["archive", "blobs"]:
        parts = parts[2:]
    elif parts[0] == "files":
        parts = parts[1:]
    else:
        return False
    return len(parts) == 2 and HEX64_RE.fullmatch(parts[1]) is not None and parts[0] == parts[1][:2]


def pin_tree(work):
    """The digest of the prepared database and of every staged file, by path."""
    pins = {}

    def walk(parts):
        path = os.path.join(work, *parts)
        info = os.lstat(path)
        if stat.S_ISDIR(info.st_mode):
            for name in os.listdir(path):
                walk(parts + [name])
        elif stat.S_ISREG(info.st_mode):
            pins["/".join(parts)] = sha256_file(path)
        else:
            raise ProtocolError("backup_invalid")

    walk([])
    return pins


def restore_plan(st, work):
    """The prepared files that are to be added to the instance.

    A missing file is added and a damaged blob or font is replaced. Any other file that
    exists with other content stops the restore. Nothing live is removed.
    """
    plan = []

    def walk(parts):
        source = os.path.join(work, *parts)
        dest = os.path.join(st.state, *parts)
        info = os.lstat(source)
        try:
            live = os.lstat(dest)
        except FileNotFoundError:
            live = None
        if stat.S_ISDIR(info.st_mode):
            # A link here would send later files outside the instance.
            if live is not None and not stat.S_ISDIR(live.st_mode):
                raise ProtocolError("storage")
            for name in sorted(os.listdir(source)):
                walk(parts + [name])
            return
        if not stat.S_ISREG(info.st_mode):
            raise ProtocolError("backup_invalid")
        digest = sha256_file(source)
        blob = is_blob_path(parts)
        if blob and digest != parts[-1].split(".")[0]:
            raise ProtocolError("backup_invalid")
        if live is not None:
            if not stat.S_ISREG(live.st_mode):
                raise ProtocolError("storage")
            if sha256_file(dest) == digest:
                return
            if not blob:
                raise ProtocolError("archive_conflict")
        plan.append((source, dest))

    for top in DATA_TREES:
        if os.path.lexists(os.path.join(work, top)):
            walk([top])
    return plan


def make_private_dirs(path, root):
    if path == root or os.path.isdir(path):
        return
    make_private_dirs(os.path.dirname(path), root)
    os.mkdir(path, 0o700)
    fsync_dir(os.path.dirname(path))


def add_restore_files(st, plan):
    changed = set()
    for source, dest in plan:
        parent = os.path.dirname(dest)
        make_private_dirs(parent, st.state)
        os.chmod(source, 0o600)
        fsync_path(source)
        # A rename needs no space and never leaves half a file.
        os.replace(source, dest)
        changed.add(parent)
        maybe_test_crash(st, "restore-file")
    for path in sorted(changed):
        fsync_dir(path)


def swap_database(st, source, expect_sha):
    if sha256_file(source) != expect_sha:
        raise ProtocolError("backup_invalid")
    read_db_info(source, st.instance, st.env, st.origin)
    os.chmod(source, 0o600)
    fsync_path(source)
    # The pending record and the snapshot are durable before sidecars are removed.
    for path in db_sidecars(st.db).values():
        if os.path.lexists(path):
            refuse_symlink(path, "database sidecar")
            os.unlink(path)
    os.replace(source, st.db)
    fsync_dir(st.state)


def error_code(exc):
    if isinstance(exc, ProtocolError):
        return exc.code
    if isinstance(exc, OSError) and exc.errno in (errno.ENOSPC, errno.EDQUOT):
        return "no_space"
    if isinstance(exc, RunnerError):
        return map_runner_error(exc)
    return "storage"


def create_safety_backup(st, fd, work):
    """Back up the current state before it is replaced. Returns the set name.

    A backup refuses an instance that lost or damaged a file its database names,
    which is one reason to restore. The files of the prepared copy are then put
    back first (only adding, so the database still decides what is live) and the
    backup is taken again. A file the set does not have stops the restore.
    """
    command = ["backup-create", "--state-dir", st.state]
    try:
        return instance_command(st, fd, command).get("name")
    except ProtocolError as exc:
        if exc.code != "backup_invalid":
            raise
    add_restore_files(st, restore_plan(st, work))
    try:
        return instance_command(st, fd, command).get("name")
    except ProtocolError as exc:
        if exc.code != "backup_invalid":
            raise
        # The fault is in the live data, not in the set that was chosen.
        log_update(st, "the current data is incomplete and the chosen backup cannot repair it")
        raise ProtocolError("storage")


def execute_restore(st, current, work, database_sha, lease_fd, log_fd, update_socket, on_child):
    """Apply a prepared copy while the server is stopped and pending is published."""
    pending = current["pending"]
    txid, version = pending["txid"], pending["from"]
    proc = wfd = None
    try:
        add_restore_files(st, restore_plan(st, work))
        maybe_test_crash(st, "restore-files")
        swap_database(st, os.path.join(work, "web.db"), database_sha)
        maybe_test_crash(st, "restore-swapped")
        proc, wfd, ok = run_candidate(st, version, lease_fd, log_fd, False, update_socket)
        if on_child:
            on_child(proc)
        if not ok:
            raise ProtocolError("trial_failed")
        maybe_test_crash(st, "restore-trial")
        committed = dict(current)
        committed["last_restore"] = {"txid": txid, "result": "success", "error": None, "at": utc_now()}
        # The version, the previous version and the high-water mark stay.
        commit_success(st, committed, version, current.get("previous"), current["highest_healthy"])
    except Exception as exc:
        log_restore(st, pending["backup"].get("job"), "trial", error_code(exc))
        stop_child(proc)
        if wfd is not None:
            close_gate(wfd)
        recover_pending(
            st, current, pending, lease_fd, log_fd, False, update_socket, on_child, error_code(exc)
        )
        return
    maybe_test_crash(st, "restore-committed")
    activate(wfd)
    if not wait_active_health(st, proc):
        stop_child(proc)
        die("the restored release did not become healthy after opening its gate")
    log_update(st, "restore job %s committed transaction %s" % (pending["backup"].get("job"), txid))


def restore_outcome(current, txid):
    """(state, error) of a finished restore transaction, or None."""
    last = current.get("last_restore") if current else None
    if not last or not txid or last.get("txid") != txid or current.get("pending"):
        return None
    if last.get("result") == "success":
        return "succeeded", None
    code = last.get("error")
    return "restored", code if code in ERROR_CODES else "storage"


def run_restore_job(sup, conn, req):
    st = sup.st
    job_id = req["id"]
    name = req["args"]["name"]
    account_id = req["actor"]["account_id"]

    at = "queued"

    def phase(value, **fields):
        nonlocal at
        at = value
        log_restore(st, job_id, value)
        update_job(conn, job_id, state="running", phase=value, at=utc_now(), **fields)
        conn.commit()

    def finish(state, error):
        log_restore(st, job_id, "done", error, state)
        update_job(
            conn, job_id, state=state, phase="done", error=error,
            active_version=None if sup.blocked else (load_current(st) or {}).get("current"),
            at=utc_now(),
        )
        audit_write(st, conn, {
            "id": job_id, "actor": web_actor(account_id), "op": "restore", "phase": "done",
            "from": frm, "target": name, "txid": txid, "error": error,
        })
        conn.commit()

    frm = txid = work = grant_fd = None
    stopped = False
    lock_fd = acquire_control_lock(st)
    try:
        frm = load_current(st)["current"]
        phase("verifying", from_ver=frm)
        require_grant(st, conn, job_id, account_id)
        if load_current(st).get("pending"):
            raise ProtocolError("busy")
        source = backup_set_dir(st, name)
        if source is None:
            raise ProtocolError("backup_invalid")
        with verified_release(st, frm) as (_, fd):
            if not probe_restore_protocol(fd):
                raise ProtocolError("unsupported_protocol")
            # Prepared copy and its VACUUM, safety backup, snapshot, reserve.
            safety = live_data_size(st) + BACKUP_RESERVE
            set_db = tree_size(os.path.join(source, "web.db"))
            require_disk(st, tree_size(source) + set_db + safety + snapshot_need(st))
            instance_command(st, fd, ["backup-verify", "--state-dir", st.state, "--name", name])
            txid = os.urandom(8).hex()
            phase("preparing", txid=txid)
            clean_restore_work(st)
            ensure_dir(st.restore_work)
            work = os.path.join(st.restore_work, txid)
            instance_command(
                st, fd,
                ["backup-prepare", "--state-dir", st.state, "--name", name, "--out", work,
                 "--account", str(account_id)],
                st.restore_work,
            )
            # Refuse what can be seen now, before the server is stopped.
            read_db_info(os.path.join(work, "web.db"), st.instance, st.env, st.origin)
            restore_plan(st, work)
            pins = pin_tree(work)
            require_disk(st, live_data_size(st) + BACKUP_RESERVE + snapshot_need(st))
            maybe_test_crash(st, "restore-prepared")
            phase("stopping")
            stopped = True
            supervisor_stop_child(sup)
            maybe_test_crash(st, "restore-stopped")
            # Checked again with the server stopped and nothing live changed yet.
            # The account may be missing from the restored database, so this is
            # the last check; nothing below depends on the account.
            grant_fd = acquire_grant_lock(st)
            require_grant(st, conn, job_id, account_id)
            # Only what was prepared while the server ran may reach the instance.
            if pin_tree(work) != pins:
                raise ProtocolError("backup_invalid")
            phase("safety_backup")
            saved = create_safety_backup(st, fd, work)
            if backup_set_dir(st, saved) is None:
                raise ProtocolError("storage")
        phase("snapshot", safety_backup=saved)
        maybe_test_crash(st, "restore-safety")
        snapshot_db(st, txid, frm, frm)
        back = prepare_way_back(st, txid)
        current = load_current(st)
        # "trial" from the start: a runner without restore support then goes back too.
        current["pending"] = pending_obj(
            txid, "trial", frm, frm, "backups/updates/%s/web.db" % txid
        )
        current["pending"]["backup"] = {"name": name, "job": job_id}
        current["pending"]["back"] = back
        save_current(st, current)
        maybe_test_crash(st, "restore-pending")
        os.close(grant_fd)
        grant_fd = None
        phase("trial")
        execute_restore(st, current, work, pins["web.db"], sup.lease_fd, sup.log_fd, st.update_sock, sup.set_child)
        stopped = False
        outcome = restore_outcome(load_current(st), txid)
        if outcome is None:
            die("restore ended without a result")
        finish(*outcome)
    except Exception as exc:
        code = error_code(exc)
        log_restore(st, job_id, at, code)
        if stopped:
            try:
                supervisor_stop_child(sup)
                # A published pending record is taken back by the start path.
                start_selected(st, sup.lease_fd, sup.log_fd, False, st.update_sock, sup.set_child)
            except Exception:
                sup.blocked = True
                code = "recovery_failed"
        outcome = None if sup.blocked else restore_outcome(load_current(st), txid)
        if outcome:
            finish(*outcome)
        else:
            finish("failed", code if code in ERROR_CODES else "storage")
        raise ProtocolError(code) from exc
    finally:
        if work is not None:
            shutil.rmtree(st.restore_work, ignore_errors=True)
        if grant_fd is not None:
            os.close(grant_fd)
        os.close(lock_fd)


def probe_restore_protocol(fd):
    try:
        proc = subprocess.run(
            ["formalys-web", "instance", "restore-protocol"],
            executable="/proc/self/fd/%d" % fd,
            pass_fds=(fd,),
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            env={"PATH": os.defpath, "LC_ALL": "C.UTF-8"},
            cwd="/",
            preexec_fn=die_with_runner(),
            timeout=10,
        )
    except subprocess.TimeoutExpired:
        return False
    lines = proc.stdout.strip().splitlines()
    return proc.returncode == 0 and bool(lines) and lines[-1] == b'{"v":1}'


def run_stage_job(sup, conn, req, upload_bytes=None):
    st = sup.st
    st.quiet = True
    lock_fd = acquire_control_lock(st)
    try:
        generation = live_grant(st, conn, req["actor"]["account_id"])
        row = conn.execute("SELECT grant_generation FROM jobs WHERE id=?", (req["id"],)).fetchone()
        if generation is None or row is None or int(row["grant_generation"]) != generation:
            raise ProtocolError("forbidden")
        current = load_current(st)
        frm = current["current"] if current else None
        if req["op"] == "check":
            update_job(conn, req["id"], state="running", phase="checking", at=utc_now())
            conn.commit()
            cmd_update_check(st)
            if st.last_check:
                save_latest_cache(st, st.last_check)
            target = st.last_check["version"] if st.last_check else None
        elif req["op"] == "fetch":
            update_job(conn, req["id"], state="running", phase="downloading", at=utc_now(), target=req["args"]["version"])
            conn.commit()
            require_disk(st, MAX_BUNDLE + DISK_RESERVE)
            cmd_update_fetch(st, req["args"]["version"], None, browser=True)
            target = req["args"]["version"]
        elif req["op"] == "delete":
            target = req["args"]["version"]
            update_job(conn, req["id"], state="running", phase="deleting", at=utc_now(), target=target)
            conn.commit()
            if req["args"]["if_current"] != frm:
                raise ProtocolError("stale_selection")
            # A revoke waits from this check until the release is gone. The control
            # lock is taken first, as in a restore; a revoke takes only this one.
            grant_fd = acquire_grant_lock(st)
            try:
                require_grant(st, conn, req["id"], req["actor"]["account_id"])
                delete_release(st, current, target)
            finally:
                os.close(grant_fd)
        else:
            update_job(conn, req["id"], state="running", phase="verifying", at=utc_now())
            conn.commit()
            require_disk(st, len(upload_bytes) + DISK_RESERVE)
            manifest, sig, binary, version = parse_ustar_bundle(upload_bytes)
            publish_verified(st, manifest, sig, binary, version, browser=True)
            target = version
        update_job(
            conn,
            req["id"],
            state="succeeded",
            phase="done",
            target=target,
            error=None,
            active_version=frm,
            at=utc_now(),
        )
        audit_write(
            st,
            conn,
            {
                "id": req["id"],
                "actor": web_actor(req["actor"]["account_id"]),
                "op": req["op"],
                "phase": "done",
                "from": frm,
                "target": target,
                "txid": None,
                "error": None,
            },
        )
        conn.commit()
    except (ProtocolError, RunnerError) as exc:
        code = exc.code if isinstance(exc, ProtocolError) else map_runner_error(exc)
        update_job(
            conn,
            req["id"],
            state="failed",
            phase="done",
            error=code if code in WORKER_CODES else "storage",
            at=utc_now(),
        )
        conn.commit()
        raise ProtocolError(code) from exc
    finally:
        st.quiet = False
        os.close(lock_fd)


def request_target(req):
    return req["args"].get("version") or req["args"].get("name")


def admit_job(sup, conn, req, upload_sha=None):
    existing = lookup_dedup(conn, req, upload_sha)
    if existing is not None:
        return existing
    if not id_in_window(req["id"]):
        # Lost acknowledgement lookup is status-only; a new mutating id must be fresh.
        stored = conn.execute("SELECT result FROM requests WHERE id=?", (req["id"],)).fetchone()
        if stored is None:
            raise ProtocolError("id_expired", req["id"])
    generation = live_grant(sup.st, conn, req["actor"]["account_id"])
    if generation is None:
        audit_forbidden(sup.st, conn, req["id"], req["actor"], req["op"], request_target(req))
        raise ProtocolError("forbidden", req["id"])
    if req["op"] == "restore" and backup_set_dir(sup.st, req["args"]["name"]) is None:
        raise ProtocolError("not_found", req["id"])
    current = load_current(sup.st)
    frm = current["current"] if current else None
    target = req["args"].get("version")
    try:
        job = insert_job(conn, req, generation, frm, target)
        store_request(conn, req, upload_sha, job)
        audit_write(
            sup.st,
            conn,
            {
                "id": req["id"],
                "actor": web_actor(req["actor"]["account_id"]),
                "op": req["op"],
                "phase": "queued",
                "from": frm,
                "target": request_target(req),
                "txid": None,
                "error": None,
            },
        )
        conn.commit()
    except sqlite3.Error:
        conn.rollback()
        raise ProtocolError("storage", req["id"])
    return job


def handle_status(sup, conn_db, req):
    generation = live_grant(sup.st, conn_db, req["actor"]["account_id"])
    if generation is None:
        raise ProtocolError("forbidden", req["id"])
    payload = status_payload(sup.st, conn_db, req["args"].get("id"))
    if payload is None:
        raise ProtocolError("not_found", req["id"])
    return payload


def close_receipt(sup, conn, job_id):
    """A job whose worker is gone must not stay open."""
    own = conn is None
    if own:
        conn = updater_connect(sup.st)
    try:
        conn.rollback()
        row = conn.execute("SELECT * FROM jobs WHERE id=?", (job_id,)).fetchone()
        if row is not None and row["state"] in ("queued", "running"):
            close_job(sup.st, conn, row, load_current(sup.st), "storage")
            conn.commit()
        audit_job_outcome(sup.st, conn, job_id)
    finally:
        if own:
            conn.close()


def run_worker(sup, req, label, run):
    db = None
    try:
        db = updater_connect(sup.st)
        run(db)
    except Exception as exc:
        try:
            # The reason behind a restore can name local paths; only its code is kept.
            reason = error_code(exc) if req.get("op") == "restore" else failure_text(exc)
            log_update(sup.st, "%s %s failed: %s" % (label, req.get("id"), reason))
        except Exception:
            pass
    finally:
        try:
            close_receipt(sup, db, req.get("id"))
        except Exception:
            # The next start reconciles what could not be written now.
            pass
        finally:
            if db is not None:
                db.close()
            sup.release_job()


def worker_job(sup, req):
    def run(db):
        if req["op"] == "restore":
            run_restore_job(sup, db, req)
        elif req["op"] in ("apply", "rollback"):
            run_apply_job(sup, db, req, rollback=(req["op"] == "rollback"))
        else:
            run_stage_job(sup, db, req, None)

    run_worker(sup, req, "job", run)


def hand_over(sup, conn, req, job, target, args):
    """Start the worker of an admitted job, whether or not the reply can be sent.

    True when the worker now owns the job slot. The caller releases it otherwise.
    """
    try:
        send_reply(conn, reply_ok(req["id"], job))
    except OSError:
        pass
    if job.get("state") != "queued":
        return False
    try:
        threading.Thread(target=target, args=args, daemon=True).start()
    except Exception:
        try:
            close_receipt(sup, None, req["id"])
        except Exception:
            pass
        return False
    return True


def dispatch_connection(sup, conn):
    conn.settimeout(ADMIT_TIMEOUT)
    req_id = None
    # True while this thread holds the job slot.
    slot = False
    try:
        if not sup.peer_allowed(conn):
            raise ProtocolError("forbidden")
        if sup.blocked:
            raise ProtocolError("unavailable")
        line = read_request_line(conn)
        req = parse_request(line)
        req_id = req["id"]
        db = updater_connect(sup.st)
        try:
            if req["op"] == "status":
                result = handle_status(sup, db, req)
                send_reply(conn, reply_ok(req_id, result))
                return
            if req["op"] == "upload":
                row = db.execute("SELECT * FROM requests WHERE id=?", (req["id"],)).fetchone()
                if row is not None:
                    if (
                        row["actor"] != canonical_json(req["actor"])
                        or row["op"] != req["op"]
                        or row["args"] != canonical_json(req["args"])
                    ):
                        raise ProtocolError("id_conflict", req_id)
                generation = live_grant(sup.st, db, req["actor"]["account_id"])
                if generation is None:
                    audit_forbidden(sup.st, db, req_id, req["actor"], "upload", None)
                    raise ProtocolError("forbidden", req_id)
                if row is None and not id_in_window(req_id):
                    raise ProtocolError("id_expired", req_id)
                if row is None:
                    if not sup.reserve_job():
                        raise ProtocolError("busy", req_id)
                    slot = True
                send_reply(conn, reply_ok(req_id, {"ready": True}))
                try:
                    blob = read_exact(conn, req["args"]["size"], UPLOAD_IDLE, UPLOAD_TOTAL)
                except ProtocolError as exc:
                    if row is None:
                        try:
                            audit_write(
                                sup.st,
                                db,
                                {
                                    "id": req_id,
                                    "actor": web_actor(req["actor"]["account_id"]),
                                    "op": "upload",
                                    "phase": "done",
                                    "from": None,
                                    "target": None,
                                    "txid": None,
                                    "error": exc.code,
                                },
                            )
                            db.commit()
                        except sqlite3.Error:
                            pass
                    raise
                digest = sha256_bytes(blob)
                if row is not None:
                    if (row["upload_sha256"] or "") != digest:
                        raise ProtocolError("id_conflict", req_id)
                    send_reply(conn, reply_ok(req_id, json.loads(row["result"])))
                    return
                generation = live_grant(sup.st, db, req["actor"]["account_id"])
                if generation is None:
                    raise ProtocolError("forbidden", req_id)
                job = admit_job(sup, db, req, digest)
                if hand_over(sup, conn, req, job, _upload_worker, (sup, req, blob)):
                    slot = False
                return
            if live_grant(sup.st, db, req["actor"]["account_id"]) is None:
                audit_forbidden(sup.st, db, req_id, req["actor"], req["op"], request_target(req))
                raise ProtocolError("forbidden", req_id)
            existing = lookup_dedup(db, req, None)
            if existing is not None:
                send_reply(conn, reply_ok(req_id, existing))
                return
            if not sup.reserve_job():
                raise ProtocolError("busy", req_id)
            slot = True
            job = admit_job(sup, db, req, None)
            if hand_over(sup, conn, req, job, worker_job, (sup, req)):
                slot = False
            return
        finally:
            db.close()
    except ProtocolError as exc:
        try:
            send_reply(conn, reply_err(exc.req_id or req_id, exc.code))
        except OSError:
            pass
    except Exception:
        try:
            send_reply(conn, reply_err(req_id, "storage"))
        except OSError:
            pass
    finally:
        if slot:
            sup.release_job()
        try:
            conn.close()
        except OSError:
            pass


def _upload_worker(sup, req, blob):
    run_worker(sup, req, "upload job", lambda db: run_stage_job(sup, db, req, blob))


def run_supervisor(st, detach=False, ready_fd=None):
    os.umask(0o077)
    if len(os.fsencode(st.update_sock)) > 107:
        die("update socket pathname exceeds 107 bytes")
    sup = Supervisor(st)
    ready_fd_env = os.environ.get("FORMALYS_READY_FD")
    if ready_fd is None and ready_fd_env and ready_fd_env.isdigit():
        ready_fd = int(ready_fd_env)

    def handle(signum, _frame):
        # During an apply or rollback, let the job reach its end instead of
        # killing the trial child (a healthy update would be reported as
        # failed). A second signal stops at once; a kill falls back to
        # startup recovery from current.json.
        if (sup.job_busy or sup.job_lock.locked()) and not getattr(sup, "stop_requested", False):
            sup.stop_requested = True
            return
        sup.stop_flag = True
        proc = sup.child
        if proc is not None and proc.poll() is None:
            try:
                proc.send_signal(signal.SIGTERM)
            except OSError:
                pass

    signal.signal(signal.SIGTERM, handle)
    signal.signal(signal.SIGINT, handle)
    failed = False
    try:
        sup.supervisor_lock_fd = open_supervisor_lock(st)
        recover_orphan(st, held=True)
        sup.lease_fd = acquire_lease_recovering(st)
        clean_spool(st)
        clean_restore_work(st)
        clean_leftovers(st)
        ensure_dir(st.log_dir)
        maybe_test_crash(st, "start")
        if st.log:
            sup.log_fd = os.open(st.log, os.O_WRONLY | os.O_CREAT | os.O_APPEND | os.O_NOFOLLOW, 0o600)
        current = load_current(st)
        drop_way_back(st, keep=((current or {}).get("pending") or {}).get("txid"))
        reconcile_at_start(st)
        sup.listen = bind_update_socket(st)
        result = start_selected(
            st,
            sup.lease_fd,
            sup.log_fd,
            detach=False,
            update_socket=st.update_sock,
            on_child=sup.set_child,
        )
        failed = bool(result["failed"])
        # start_selected may have finished or undone an interrupted
        # transaction; close the browser receipts linked to it.
        reconcile_at_start(st)
        if ready_fd is not None:
            os.write(ready_fd, b"ok 3\n" if failed else b"ok 0\n")
            os.close(ready_fd)
            ready_fd = None
        while not sup.stop_flag:
            if getattr(sup, "stop_requested", False) and not sup.job_busy and not sup.job_lock.locked():
                break
            child = sup.child
            if child is not None and child.poll() is not None and not sup.job_lock.locked() and not sup.job_busy and not sup.blocked:
                break
            readers = [sup.listen] if sup.listen is not None else []
            try:
                ready, _, _ = select.select(readers, [], [], 0.25)
            except InterruptedError:
                continue
            if sup.listen in ready:
                try:
                    conn, _addr = sup.listen.accept()
                except OSError:
                    continue
                thread = threading.Thread(target=dispatch_connection, args=(sup, conn), daemon=True)
                thread.start()
        return 3 if failed else 0
    except Exception:
        if ready_fd is not None:
            try:
                os.write(ready_fd, b"fail\n")
                os.close(ready_fd)
            except OSError:
                pass
        raise
    finally:
        sup.stop_flag = True
        if sup.listen is not None:
            try:
                sup.listen.close()
            except OSError:
                pass
        if os.path.lexists(st.update_sock):
            try:
                os.unlink(st.update_sock)
            except OSError:
                pass
        proc = sup.child
        if proc is not None and proc.poll() is None:
            stop_child(proc)
        write_child_identity(st, None)
        if sup.log_fd is not None:
            try:
                os.close(sup.log_fd)
            except OSError:
                pass
        if sup.lease_fd is not None:
            try:
                os.close(sup.lease_fd)
            except OSError:
                pass


def spawn_supervisor(st):
    recover_orphan(st)
    ready_r, ready_w = os.pipe()
    pid = os.fork()
    if pid > 0:
        os.close(ready_w)
        data = b""
        deadline = time.time() + 90
        while time.time() < deadline and b"\n" not in data:
            remain = deadline - time.time()
            ready, _, _ = select.select([ready_r], [], [], max(remain, 0))
            if not ready:
                break
            chunk = os.read(ready_r, 64)
            if not chunk:
                break
            data += chunk
        os.close(ready_r)
        line = data.decode("ascii", "replace").strip()
        if not line.startswith("ok"):
            die("failed to start the update supervisor")
        print(pid)
        if line.endswith("3"):
            return 3
        return 0
    os.close(ready_r)
    os.setsid()
    os.chdir("/")
    maxfd = os.sysconf("SC_OPEN_MAX")
    for fd in range(3, min(int(maxfd), 1024)):
        if fd == ready_w:
            continue
        try:
            os.close(fd)
        except OSError:
            pass
    log_fd = os.open(st.log, os.O_WRONLY | os.O_CREAT | os.O_APPEND | os.O_NOFOLLOW, 0o600)
    null_fd = os.open("/dev/null", os.O_RDONLY)
    os.dup2(null_fd, 0)
    os.dup2(log_fd, 1)
    os.dup2(log_fd, 2)
    os.close(null_fd)
    os.close(log_fd)
    rc = 1
    try:
        rc = run_supervisor(st, detach=True, ready_fd=ready_w)
    except Exception as exc:
        try:
            os.write(ready_w, b"fail\n")
        except OSError:
            pass
        sys.stderr.write("%s\n" % exc)
        rc = 1
    os._exit(rc if isinstance(rc, int) else 1)


def main(argv):
    parser = build_parser()
    args = parser.parse_args(argv)
    if not args.cmd:
        parser.print_help()
        return 2
    st = State(args)
    os.umask(0o077)
    try:
        return dispatch_cli(st, args)
    except RunnerError as exc:
        if args.cmd in UPDATE_CLI_COMMANDS + ("update-operator",):
            try:
                audit_cli(st, args.cmd.replace("update-", ""), None, None, None, error="storage", phase="done")
            except Exception:
                pass
        raise exc


UPDATE_CLI_COMMANDS = ("update-check", "update-fetch", "update-apply", "update-delete", "rollback")


def dispatch_cli(st, args):
    if args.cmd == "versions":
        return cmd_versions(st, args.json)
    if args.cmd in UPDATE_CLI_COMMANDS:
        # The shell already holds instance.lock and the service lease for
        # update-apply and rollback. This is a different file (state/lock), and
        # no code below takes it again, so nothing here waits on itself.
        lock_fd = acquire_control_lock(st, wait=False)
        try:
            return dispatch_update_cli(st, args)
        finally:
            os.close(lock_fd)
    if args.cmd == "start-native":
        return cmd_start_native(st)
    if args.cmd in ("serve", "supervise"):
        return cmd_serve(st)
    if args.cmd == "activation-ready":
        return cmd_activation_ready(st)
    if args.cmd == "require-idle":
        return cmd_require_idle(st)
    if args.cmd == "adopt":
        adopt_bundled(st)
        return 0
    if args.cmd == "recover-orphan":
        recover_orphan(st)
        return 0
    if args.cmd == "update-operator":
        return cmd_update_operator(st, args.action, args.account_id)
    die("unknown command")
    return 2


def dispatch_update_cli(st, args):
    if args.cmd == "update-check":
        rc = cmd_update_check(st)
        audit_cli(st, "check", None, None, None)
        return rc
    if args.cmd == "update-fetch":
        if args.file and args.version:
            die("update-fetch accepts VERSION or --file, not both")
        if not args.file and not args.version:
            die("update-fetch requires VERSION or --file")
        if args.file and args.file != "-" and not args.file:
            die("update-fetch --file PATH is empty")
        rc = cmd_update_fetch(st, args.version, args.file)
        audit_cli(st, "fetch", None, args.version, None)
        return rc
    if args.cmd == "update-apply":
        rc = cmd_update_apply(st, args.version)
        current = load_current(st)
        txid = None
        if current and current.get("pending"):
            txid = current["pending"].get("txid")
        audit_cli(st, "apply", current.get("current") if current else None, args.version, txid)
        return rc
    if args.cmd == "update-delete":
        rc = cmd_update_delete(st, args.version)
        audit_cli(st, "delete", None, args.version, None)
        return rc
    if args.cmd == "rollback":
        rc = cmd_rollback(st, args.restore_backup)
        current = load_current(st)
        txid = None
        target = current.get("previous") if current else None
        frm = current.get("current") if current else None
        if current and current.get("pending"):
            txid = current["pending"].get("txid")
            target = current["pending"].get("target")
            frm = current["pending"].get("from")
        audit_cli(st, "rollback", frm, target, txid)
        return rc
    die("unknown command")
    return 2


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except RunnerError as exc:
        sys.stderr.write("%s\n" % exc)
        sys.exit(exc.code)
    except KeyboardInterrupt:
        sys.exit(130)
