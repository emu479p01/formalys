#!/usr/bin/env python3
# Formalys 0.31 signed-release runner. Python 3 stdlib only.
# OpenSSL CLI verifies Ed25519. No environment or CLI key override.
from __future__ import print_function

import argparse
import errno
import fcntl
import gzip
import hashlib
import json
import os
import re
import shutil
import signal
import sqlite3
import stat
import subprocess
import sys
import tempfile
import time
from urllib.parse import quote, urlparse

RUNNER_VERSION = "0.31.0"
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


class RunnerError(Exception):
    def __init__(self, message, code=1):
        Exception.__init__(self, message)
        self.code = code


class NetworkError(RunnerError):
    def __init__(self, message):
        RunnerError.__init__(self, message, 4)


class VerifyError(RunnerError):
    def __init__(self, message):
        RunnerError.__init__(self, message, 5)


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


def write_regular(path, data, mode):
    tmp = path + ".tmp"
    if os.path.lexists(tmp):
        os.remove(tmp)
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, mode)
    try:
        os.write(fd, data)
        os.fsync(fd)
    finally:
        os.close(fd)
    os.chmod(tmp, mode)
    os.rename(tmp, path)
    os.chmod(path, mode)
    fsync_path(path)
    fsync_dir(os.path.dirname(path) or ".")


def copy_regular(src, dest, mode, max_size, expect_sha=None):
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
        try:
            while True:
                chunk = os.read(fd_in, 1024 * 1024)
                if not chunk:
                    break
                total += len(chunk)
                if total > max_size:
                    die("source exceeds size limit")
                digest.update(chunk)
                os.write(fd_out, chunk)
            os.fsync(fd_out)
        finally:
            os.close(fd_out)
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
                raise NetworkError("download failed")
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
                raise NetworkError("download returned HTTP %s" % code)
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
        self.mode = args.mode
        self.listen = args.listen
        self.listen_http = args.listen_http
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
        self.current_path = os.path.join(self.state, "current.json")
        self.backup_updates = os.path.join(self.state, "backups", "updates")
        self.log_dir = os.path.join(self.state, "log")
        self.update_log = os.path.join(self.log_dir, "update.log")
        self.run_dir = os.path.join(self.state, "run")
        self.lease_path = os.path.join(self.run_dir, "service.lease")
        self.staging = os.path.join(self.state, "staging")

    def release_dir(self, version):
        parse_version(version)
        return os.path.join(self.releases, version)

    def release_bin(self, version):
        return os.path.join(self.release_dir(version), "formalys-web")


def log_update(st, message):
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


def about_binary(path):
    refuse_symlink(path, "executable")
    st = os.lstat(path)
    if not stat.S_ISREG(st.st_mode) or not os.access(path, os.X_OK):
        die("executable is missing or not executable")
    proc = subprocess.run(
        [path, "--about"],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=10,
    )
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


def verify_release_files(st, version, rehash=True):
    rel = load_release_json(st, version)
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
    if rehash:
        digest = sha256_file(binary)
        if digest != rel["sha256"]:
            die("release executable digest mismatch")
    if rel["source"] == "signed":
        man = read_regular(
            os.path.join(st.release_dir(version), "manifest.json"), MAX_MANIFEST, "manifest.json"
        )
        sig = read_regular(
            os.path.join(st.release_dir(version), "manifest.sig"), MAX_SIG, "manifest.sig"
        )
        blob = read_regular(binary, MAX_BINARY, "release executable")
        parsed = verify_signed_release(st.kit, man, sig, blob, version)
        if parsed["binary"]["sha256"] != rel["sha256"]:
            die("signed release digest mismatch")
    about = about_binary(binary)
    if about["version"] != version:
        die("release --about version mismatch")
    return rel, about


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
    ensure_dir(dest_dir)
    bin_path = os.path.join(dest_dir, "formalys-web")
    write_regular(bin_path, binary_bytes, 0o500)
    if source == "signed":
        write_regular(os.path.join(dest_dir, "manifest.json"), manifest_bytes, 0o600)
        write_regular(os.path.join(dest_dir, "manifest.sig"), sig_bytes, 0o600)
    meta = {
        "version": version,
        "sha256": digest,
        "source": source,
        "installed_at": utc_now(),
    }
    write_regular(
        os.path.join(dest_dir, "release.json"),
        json.dumps(meta, separators=(",", ":"), sort_keys=True).encode("utf-8") + b"\n",
        0o600,
    )
    return meta


def adopt_bundled(st):
    about = about_binary(st.bundled)
    version = about["version"]
    blob = read_regular(st.bundled, MAX_BINARY, "bundled executable")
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
            publish_release(st, version, blob, "bundled")
            log_update(st, "staged bundled %s" % version)
    return current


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
    ensure_dir(dest_dir)
    refuse_wal(st.db)
    info = read_db_info(st.db, st.instance, st.env, st.origin)
    sides = db_sidecars(st.db)
    scratch = tempfile.mkdtemp(prefix="formalys-snap-", dir=st.state)
    os.chmod(scratch, 0o700)
    try:
        source_db = st.db
        if os.path.lexists(sides["journal"]):
            refuse_symlink(sides["journal"], "journal")
            copy_regular(st.db, os.path.join(scratch, "formalys.db"), 0o600, MAX_BINARY * 4)
            copy_regular(
                sides["journal"],
                os.path.join(scratch, "formalys.db-journal"),
                0o600,
                MAX_BINARY * 4,
            )
            recover = sqlite3.connect(os.path.join(scratch, "formalys.db"))
            recover.close()
            source_db = os.path.join(scratch, "formalys.db")
        src = sqlite3.connect(source_db)
        dst_path = os.path.join(dest_dir, "formalys.db")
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
            os.path.join(dest_dir, "meta.json"),
            json.dumps(meta, separators=(",", ":"), sort_keys=True).encode("utf-8") + b"\n",
            0o600,
        )
        fsync_dir(dest_dir)
        return meta
    finally:
        shutil.rmtree(scratch, ignore_errors=True)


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
            read_db_info(os.path.join(st.backup_updates, name, "formalys.db"), st.instance, st.env, st.origin)
        except RunnerError:
            continue
        found = name
        newest = created
    return found


def restore_snapshot(st, txid):
    dest_dir = os.path.join(st.backup_updates, txid)
    snap = os.path.join(dest_dir, "formalys.db")
    meta = load_json_strict(read_regular(os.path.join(dest_dir, "meta.json"), MAX_META, "meta.json"), "meta.json")
    if sha256_file(snap) != meta["sha256"]:
        die("snapshot digest mismatch for transaction %s" % txid)
    # Check the snapshot before the live database is touched.
    read_db_info(snap, st.instance, st.env, st.origin)
    sides = db_sidecars(st.db)
    # Each restore keeps its own copy of the replaced database; none is overwritten.
    failed_dir = os.path.join(dest_dir, "failed-%d" % time.time_ns())
    if os.path.lexists(failed_dir):
        die("restore folder already exists: %s" % failed_dir)
    ensure_dir(failed_dir)
    moved = []
    try:
        for path, name in (
            (st.db, "formalys.db"),
            (sides["journal"], "formalys.db-journal"),
            (sides["wal"], "formalys.db-wal"),
            (sides["shm"], "formalys.db-shm"),
        ):
            if os.path.lexists(path):
                target = os.path.join(failed_dir, name)
                os.rename(path, target)
                moved.append((path, target))
        tmp = st.db + ".restore"
        copy_regular(snap, tmp, 0o600, MAX_BINARY * 4, meta["sha256"])
        os.rename(tmp, st.db)
        os.chmod(st.db, 0o600)
        fsync_path(st.db)
        fsync_dir(st.state)
        read_db_info(st.db, st.instance, st.env, st.origin)
    except BaseException:
        # Put the live database back as it was.
        leftovers = [st.db + ".restore"]
        if any(path == st.db for path, _ in moved):
            leftovers.append(st.db)
        for leftover in leftovers:
            if os.path.lexists(leftover):
                try:
                    os.remove(leftover)
                except OSError:
                    pass
        for path, target in reversed(moved):
            os.rename(target, path)
        fsync_dir(st.state)
        raise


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


def child_env(activation_fd):
    env = os.environ.copy()
    env["FORMALYS_ACTIVATION_FD"] = str(activation_fd)
    # Drop any inherited key override attempts; runner never reads them.
    for name in list(env):
        if name.startswith("FORMALYS_RELEASE_KEY") or name.startswith("FORMALYS_TRUST"):
            env.pop(name, None)
    return env


def serve_args(st, binary, pass_listen):
    if st.mode == "proxy":
        args = [binary, "serve-proxy", st.db, st.instance, st.env, st.origin]
    else:
        args = [binary, "serve", st.db, st.instance, st.env, st.origin, st.cert, st.key]
    if pass_listen:
        args.extend(["--listen", st.listen])
    return args


def pass_listen_flag(st):
    if not st.origin_port:
        return True
    return st.listen != "127.0.0.1:%s" % st.origin_port


def probe_context(st):
    curl = shutil.which("curl")
    if st.mode == "proxy":
        cmd = [
            curl,
            "--silent",
            "--show-error",
            "--fail",
            "--noproxy",
            "*",
            "--connect-timeout",
            "2",
            "--max-time",
            "5",
            "-H",
            "Host: %s" % st.authority,
            "http://%s/api/context" % st.listen_http,
        ]
    else:
        resolve_port = st.origin_port or "443"
        cmd = [
            curl,
            "--silent",
            "--show-error",
            "--fail",
            "--proto",
            "=https",
            "--resolve",
            "%s:%s:%s" % (st.host, resolve_port, st.listen_host),
            "--noproxy",
            "*",
            "--cacert",
            st.ca,
            "--connect-timeout",
            "2",
            "--max-time",
            "5",
        ]
        if st.listen_port != resolve_port:
            cmd.extend(
                [
                    "--connect-to",
                    "%s:%s:%s:%s" % (st.host, resolve_port, st.listen_host, st.listen_port),
                ]
            )
        cmd.append("%s/api/context" % st.origin)
    proc = subprocess.run(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if proc.returncode != 0:
        return False
    try:
        got = json.loads(proc.stdout.decode("utf-8"))
    except ValueError:
        return False
    return got == {"env": st.env, "instance": st.instance, "origin": st.origin}


def wait_health(st, proc, version):
    for _ in range(40):
        if proc.poll() is not None:
            return False
        if probe_context(st):
            try:
                about = about_binary(st.release_bin(version))
            except RunnerError:
                return False
            if about["version"] != version:
                return False
            try:
                info = read_db_info(st.db, st.instance, st.env, st.origin)
            except RunnerError:
                time.sleep(0.25)
                continue
            if info["schema"] < 1:
                return False
            return True
        time.sleep(0.25)
    return False


def stop_child(proc):
    if proc.poll() is not None:
        return
    proc.send_signal(signal.SIGTERM)
    for _ in range(40):
        if proc.poll() is not None:
            return
        time.sleep(0.25)
    proc.kill()
    proc.wait()


def launch_gated(st, version, lease_fd, log_fd=None, detach=False):
    rel, about = verify_release_files(st, version)
    binary = st.release_bin(version)
    digest = sha256_file(binary)
    if digest != rel["sha256"]:
        die("release executable digest mismatch")
    rfd, wfd = os.pipe()
    os.set_inheritable(rfd, True)
    os.set_inheritable(wfd, False)
    os.set_inheritable(lease_fd, True)
    args = serve_args(st, binary, pass_listen_flag(st))
    stdout = log_fd if log_fd is not None else None
    proc = subprocess.Popen(
        args,
        stdin=subprocess.DEVNULL,
        stdout=stdout,
        stderr=stdout,
        env=child_env(rfd),
        pass_fds=(rfd, lease_fd),
        close_fds=True,
        start_new_session=detach,
    )
    os.close(rfd)
    return proc, wfd, about


def activate(wfd):
    os.write(wfd, b"A")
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


def run_candidate(st, version, lease_fd, log_fd=None, detach=False):
    proc, wfd, _about = launch_gated(st, version, lease_fd, log_fd, detach)
    ok = wait_health(st, proc, version)
    return proc, wfd, ok


def commit_success(st, current, target, previous, highest):
    current["current"] = target
    current["previous"] = previous
    current["highest_healthy"] = highest
    current["pending"] = None
    save_current(st, current)


def execute_pending(st, lease_fd, log_fd=None, detach=False):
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
    if phase in ("trial", "restoring"):
        current["pending"] = pending_obj(txid, "restoring", target, frm, snapshot)
        current["pending"]["restore"] = restore
        save_current(st, current)
        restore_snapshot(st, txid)
        proc, wfd, ok = run_candidate(st, frm, lease_fd, log_fd, detach)
        if not ok:
            stop_child(proc)
            close_gate(wfd)
            die("failed to restore the previous version after an interrupted update")
        current["last"] = {
            "txid": txid,
            "result": "failed",
            "from": frm,
            "target": target,
            "at": utc_now(),
        }
        commit_success(st, current, frm, current.get("previous"), current["highest_healthy"])
        activate(wfd)
        log_update(st, "interrupted update %s restored %s" % (txid, frm))
        return {"proc": proc, "wfd": None, "failed": True, "version": frm, "txid": txid}

    # prepared
    if restore:
        source = find_snapshot_for(st, target, frm) or txid
        try:
            restore_snapshot(st, source)
        except RunnerError as exc:
            # Cancel the transaction so the next start runs the current version.
            current["pending"] = None
            current["last"] = {
                "txid": txid,
                "result": "failed",
                "from": frm,
                "target": target,
                "at": utc_now(),
            }
            save_current(st, current)
            log_update(st, "rollback %s cancelled: %s" % (txid, exc))
            die("rollback cancelled, the database is unchanged (%s); start again to run %s" % (exc, frm))
    current["pending"] = pending_obj(txid, "trial", target, frm, snapshot)
    current["pending"]["restore"] = restore
    save_current(st, current)
    proc, wfd, ok = run_candidate(st, target, lease_fd, log_fd, detach)
    if ok:
        highest = current["highest_healthy"]
        if version_gt(target, highest):
            highest = target
        previous = frm
        current["last"] = {
            "txid": txid,
            "result": "success",
            "from": frm,
            "target": target,
            "at": utc_now(),
        }
        commit_success(st, current, target, previous, highest)
        activate(wfd)
        log_update(st, "update %s committed %s" % (txid, target))
        return {"proc": proc, "wfd": None, "failed": False, "version": target, "txid": txid}

    stop_child(proc)
    close_gate(wfd)
    current["pending"] = pending_obj(txid, "restoring", target, frm, snapshot)
    current["pending"]["restore"] = restore
    save_current(st, current)
    restore_snapshot(st, txid)
    proc, wfd, ok = run_candidate(st, frm, lease_fd, log_fd, detach)
    if not ok:
        stop_child(proc)
        close_gate(wfd)
        die("update failed and the previous version did not become healthy")
    current["last"] = {
        "txid": txid,
        "result": "failed",
        "from": frm,
        "target": target,
        "at": utc_now(),
    }
    commit_success(st, current, frm, current.get("previous"), current["highest_healthy"])
    activate(wfd)
    log_update(st, "update %s failed; restored %s" % (txid, frm))
    return {"proc": proc, "wfd": None, "failed": True, "version": frm, "txid": txid}


def start_selected(st, lease_fd, log_fd=None, detach=False):
    current = adopt_bundled(st)
    pending_result = execute_pending(st, lease_fd, log_fd, detach)
    if pending_result is not None:
        return pending_result
    version = current["current"]
    proc, wfd, ok = run_candidate(st, version, lease_fd, log_fd, detach)
    if not ok:
        stop_child(proc)
        close_gate(wfd)
        die("server started but did not become healthy")
    activate(wfd)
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


def cmd_update_check(st):
    adopt_bundled(st)
    current = load_current(st)
    ensure_dir(st.staging)
    meta_path = os.path.join(st.staging, "latest.json")
    url = "https://api.github.com/repos/%s/releases/latest" % REPO
    raw = curl_fetch(url, meta_path, MAX_META)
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
    man = curl_fetch(man_url, os.path.join(st.staging, "manifest.json"), MAX_MANIFEST)
    sig = curl_fetch(sig_url, os.path.join(st.staging, "manifest.sig"), MAX_SIG)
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
    return 0


def publish_verified(st, manifest, sig, binary, version):
    parsed = verify_signed_release(st.kit, manifest, sig, binary, version)
    about_tmp = None
    # Write the binary privately, run --about, then publish.
    ensure_dir(st.staging)
    tmp_bin = os.path.join(st.staging, "candidate-web")
    write_regular(tmp_bin, binary, 0o500)
    try:
        about = about_binary(tmp_bin)
        if about["version"] != parsed["version"]:
            raise VerifyError("executable --about version does not match the manifest")
        db_schema = read_db_info(st.db, st.instance, st.env, st.origin)["schema"]
        schema_compatible(about, db_schema, parsed["schema"])
    finally:
        if os.path.lexists(tmp_bin):
            os.chmod(tmp_bin, 0o700)
            os.remove(tmp_bin)
    publish_release(st, parsed["version"], binary, "signed", manifest, sig)
    print("staged: %s" % parsed["version"])
    return 0


def cmd_update_fetch(st, version, file_path):
    adopt_bundled(st)
    ensure_dir(st.staging)
    if file_path is not None:
        if file_path == "-":
            raw = read_stdin_bounded(MAX_BUNDLE)
        else:
            raw = read_regular(os.path.abspath(file_path), MAX_BUNDLE, "offline bundle")
        manifest, sig, binary, bundle_version = parse_ustar_bundle(raw)
        return publish_verified(st, manifest, sig, binary, bundle_version)
    parse_version(version)
    tag = "v" + version
    man = curl_fetch(
        "https://github.com/%s/releases/download/%s/manifest.json" % (REPO, tag),
        os.path.join(st.staging, "manifest.json"),
        MAX_MANIFEST,
    )
    sig = curl_fetch(
        "https://github.com/%s/releases/download/%s/manifest.sig" % (REPO, tag),
        os.path.join(st.staging, "manifest.sig"),
        MAX_SIG,
    )
    binary = curl_fetch(
        "https://github.com/%s/releases/download/%s/%s"
        % (REPO, tag, expected_binary_name(version)),
        os.path.join(st.staging, "formalys-web"),
        MAX_BINARY,
    )
    return publish_verified(st, man, sig, binary, version)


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
    verify_release_files(st, version)
    rel = load_release_json(st, version)
    if rel["source"] != "signed" and version != current["current"]:
        # Bundled newer kits may be applied after they were staged.
        about_binary(st.release_bin(version))
    db_schema = read_db_info(st.db, st.instance, st.env, st.origin)["schema"]
    about = about_binary(st.release_bin(version))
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
    usage = shutil.disk_usage(st.state)
    if usage.free < 64 * 1024 * 1024:
        die("not enough free disk space for an update snapshot")
    txid = os.urandom(8).hex()
    snapshot_db(st, txid, current["current"], version)
    current["pending"] = pending_obj(
        txid, "prepared", version, current["current"], "backups/updates/%s/formalys.db" % txid
    )
    save_current(st, current)
    log_update(st, "pending update %s to %s" % (txid, version))
    print("pending: %s" % txid)
    print("target: %s" % version)
    return 0


def cmd_rollback(st, restore_backup):
    current = adopt_bundled(st)
    if current.get("pending"):
        die("a transaction is already pending")
    previous = current.get("previous")
    if not previous:
        die("no previous version to roll back to")
    verify_release_files(st, previous)
    db_info = read_db_info(st.db, st.instance, st.env, st.origin)
    # A release without --about and the readiness gate (0.30 and older) cannot
    # be run by the runner; that path is a 0.30 kit reinstall plus a backup.
    try:
        about = about_binary(st.release_bin(previous))
    except RunnerError:
        die("rollback to 0.30 is not supported; reinstall the 0.30 kit and restore a backup")
    schema_changed = about["schema"] != db_info["schema"]
    if schema_changed and not restore_backup:
        die("schema-changing rollback requires --restore-backup")
    if schema_changed and find_snapshot_for(st, previous, current["current"]) is None:
        die("no usable update snapshot for this rollback; restore a backup instead")
    txid = os.urandom(8).hex()
    snapshot_db(st, txid, current["current"], previous)
    current["pending"] = pending_obj(
        txid, "prepared", previous, current["current"], "backups/updates/%s/formalys.db" % txid
    )
    current["pending"]["restore"] = bool(schema_changed or restore_backup)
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
    lease_fd = acquire_lease(st, True)
    log_fd = os.open(st.log, os.O_WRONLY | os.O_CREAT | os.O_APPEND | os.O_NOFOLLOW, 0o600)
    try:
        result = start_selected(st, lease_fd, log_fd, detach=True)
    except Exception:
        os.close(log_fd)
        os.close(lease_fd)
        raise
    os.close(log_fd)
    proc = result["proc"]
    # Child inherited the lease. Parent closes its copy after the child is up.
    os.close(lease_fd)
    print(proc.pid)
    if result["failed"]:
        return 3
    return 0


def cmd_serve(st):
    lease_fd = acquire_lease(st, True)
    log_fd = None
    child = {"proc": None}

    def handle(signum, _frame):
        proc = child["proc"]
        if proc is not None and proc.poll() is None:
            proc.send_signal(signum)

    signal.signal(signal.SIGTERM, handle)
    signal.signal(signal.SIGINT, handle)
    try:
        result = start_selected(st, lease_fd, log_fd, detach=False)
        child["proc"] = result["proc"]
        rc = result["proc"].wait()
        if result["failed"]:
            return 3 if rc == 0 else rc
        return rc
    finally:
        proc = child["proc"]
        if proc is not None and proc.poll() is None:
            stop_child(proc)
        os.close(lease_fd)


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
    parser.add_argument("--mode", required=True)
    parser.add_argument("--listen", required=True)
    parser.add_argument("--listen-http", required=True)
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
    p_roll = sub.add_parser("rollback")
    p_roll.add_argument("--restore-backup", action="store_true")
    sub.add_parser("start-native")
    sub.add_parser("serve")
    sub.add_parser("activation-ready")
    sub.add_parser("require-idle")
    sub.add_parser("adopt")
    return parser


def main(argv):
    parser = build_parser()
    args = parser.parse_args(argv)
    if not args.cmd:
        parser.print_help()
        return 2
    st = State(args)
    os.umask(0o077)
    if args.cmd == "versions":
        return cmd_versions(st, args.json)
    if args.cmd == "update-check":
        return cmd_update_check(st)
    if args.cmd == "update-fetch":
        if args.file and args.version:
            die("update-fetch accepts VERSION or --file, not both")
        if not args.file and not args.version:
            die("update-fetch requires VERSION or --file")
        if args.file and args.file != "-" and not args.file:
            die("update-fetch --file PATH is empty")
        return cmd_update_fetch(st, args.version, args.file)
    if args.cmd == "update-apply":
        return cmd_update_apply(st, args.version)
    if args.cmd == "rollback":
        return cmd_rollback(st, args.restore_backup)
    if args.cmd == "start-native":
        return cmd_start_native(st)
    if args.cmd == "serve":
        return cmd_serve(st)
    if args.cmd == "activation-ready":
        return cmd_activation_ready(st)
    if args.cmd == "require-idle":
        return cmd_require_idle(st)
    if args.cmd == "adopt":
        adopt_bundled(st)
        return 0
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
