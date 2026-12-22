"""Shared helper to run Playwright E2E suites against the real `formalys-web` binary."""

import os
import shutil
import socket
import ssl
import subprocess
import tempfile
import time
import urllib.request
from pathlib import Path

OWNER_EMAIL = "owner@example.test"
OWNER_PASSWORD = "OwnerPassphrase123!"
DEFAULT_BIN = str(
    Path(os.environ.get("CARGO_TARGET_DIR", Path(__file__).resolve().parents[2] / "target"))
    / "debug/formalys-web"
)


def find_web_binary() -> str:
    env_bin = os.environ.get("FORMALYS_WEB_BIN")
    if env_bin and Path(env_bin).is_file():
        return env_bin
    if Path(DEFAULT_BIN).is_file():
        return DEFAULT_BIN
    raise RuntimeError(f"formalys-web binary not found at {DEFAULT_BIN}; build it with cargo build --locked --bin formalys-web")


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def generate_self_signed(cert_path: Path, key_path: Path, hostname: str = "formalys.localhost"):
    subprocess.run(
        [
            "openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
            "-keyout", str(key_path),
            "-out", str(cert_path),
            "-days", "1",
            "-subj", f"/CN={hostname}",
            "-addext", f"subjectAltName=DNS:{hostname},DNS:localhost,IP:127.0.0.1",
        ],
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )


def wait_health(origin: str, timeout: float = 15.0):
    ctx = ssl._create_unverified_context()
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            with urllib.request.urlopen(f"{origin}/api/health", context=ctx, timeout=2) as r:
                if r.status == 200:
                    return
        except Exception:
            time.sleep(0.15)
    raise RuntimeError(f"Server did not become healthy at {origin}")


class RealFormalysServer:
    """Starts a fresh real `formalys-web instance serve` process with TLS."""

    def __init__(self, binary: str | None = None, env_name: str = "DEV", instance: str = "e2e-test"):
        self.binary = binary or find_web_binary()
        self.env_name = env_name
        self.instance = instance
        self.tmp: Path | None = None
        self.proc: subprocess.Popen | None = None
        self.origin: str | None = None
        self.port: int | None = None

    def __enter__(self) -> str:
        self.tmp = Path(tempfile.mkdtemp(prefix=f"formalys-{self.instance}-"))
        state_dir = self.tmp / "state"
        cert = self.tmp / "cert.pem"
        key = self.tmp / "key.pem"
        pw_file = self.tmp / "owner.pw"
        pw_file.write_text(OWNER_PASSWORD)
        os.chmod(pw_file, 0o600)

        self.port = free_port()
        self.origin = f"https://formalys.localhost:{self.port}"
        generate_self_signed(cert, key, "formalys.localhost")

        subprocess.run(
            [
                self.binary, "instance", "init",
                "--state-dir", str(state_dir),
                "--instance", self.instance,
                "--env", self.env_name,
                "--origin", self.origin,
                "--owner-email", OWNER_EMAIL,
                "--password-file", str(pw_file),
            ],
            check=True,
        )
        self.proc = subprocess.Popen(
            [
                self.binary, "instance", "serve",
                "--state-dir", str(state_dir),
                "--listen", f"127.0.0.1:{self.port}",
                "--tls-cert", str(cert),
                "--tls-key", str(key),
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        wait_health(self.origin)
        return self.origin

    def __exit__(self, exc_type, exc, tb):
        if self.proc is not None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
        if self.tmp is not None:
            shutil.rmtree(self.tmp, ignore_errors=True)


def login_owner(page, origin: str):
    page.goto(f"{origin}/login")
    page.get_by_test_id("login-email").fill(OWNER_EMAIL)
    page.get_by_test_id("login-password").fill(OWNER_PASSWORD)
    page.get_by_test_id("login-submit").click()
    page.get_by_test_id("view-home").wait_for(timeout=10000)
