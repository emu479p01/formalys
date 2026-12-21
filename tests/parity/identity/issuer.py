"""Loopback JWKS/OIDC issuer used only by parity tests."""

from __future__ import annotations

import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any
from urllib.parse import parse_qs, urlparse

from .crypto import generate_rsa_key, public_jwk, sign_jwt


LOOPBACK_HOSTS = {"127.0.0.1", "::1", "localhost"}


class LoopbackIssuer:
    def __init__(self, host: str = "127.0.0.1") -> None:
        if host not in LOOPBACK_HOSTS:
            raise ValueError("identity issuer must bind a loopback address")
        self.host = host
        self._keys: dict[str, Any] = {}
        self.active_kid = "parity-1"
        self._keys[self.active_kid] = generate_rsa_key()
        self.nonces: set[str] = set()
        self.used_nonces: set[str] = set()
        self.httpd: ThreadingHTTPServer | None = None
        self.thread: threading.Thread | None = None
        self.port = 0

    @property
    def issuer(self) -> str:
        return f"http://{self.host}:{self.port}"

    def rotate(self, kid: str) -> None:
        self._keys[kid] = generate_rsa_key()
        self.active_kid = kid

    def drop_kid(self, kid: str) -> None:
        if kid == self.active_kid:
            raise ValueError("cannot drop the active signing key")
        self._keys.pop(kid, None)

    def jwks(self) -> dict[str, Any]:
        return {"keys": [public_jwk(key, kid) for kid, key in self._keys.items()]}

    def discovery(self) -> dict[str, Any]:
        return {
            "issuer": self.issuer,
            "jwks_uri": f"{self.issuer}/jwks",
            "authorization_endpoint": f"{self.issuer}/authorize",
            "token_endpoint": f"{self.issuer}/token",
            "id_token_signing_alg_values_supported": ["RS256"],
            "response_types_supported": ["code"],
            "subject_types_supported": ["public"],
            "code_challenge_methods_supported": ["S256"],
        }

    def issue(self, claims: dict[str, Any], kid: str | None = None) -> str:
        use_kid = kid or self.active_kid
        return sign_jwt(self._keys[use_kid], claims, use_kid)

    def consume_nonce(self, nonce: str) -> None:
        if not nonce:
            raise ValueError("nonce missing")
        if nonce in self.used_nonces:
            raise ValueError("replay")
        self.used_nonces.add(nonce)

    def start(self) -> None:
        issuer = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, format: str, *args: object) -> None:  # noqa: A003
                return

            def _send(self, code: int, payload: dict[str, Any]) -> None:
                body = json.dumps(payload).encode("utf-8")
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self) -> None:  # noqa: N802
                parsed = urlparse(self.path)
                if parsed.path == "/.well-known/openid-configuration":
                    self._send(200, issuer.discovery())
                    return
                if parsed.path == "/jwks":
                    self._send(200, issuer.jwks())
                    return
                if parsed.path == "/authorize":
                    query = parse_qs(parsed.query)
                    nonce = (query.get("nonce") or [""])[0]
                    if nonce:
                        issuer.nonces.add(nonce)
                    self._send(200, {"ok": True, "nonce": nonce})
                    return
                self._send(404, {"error": "not found"})

        self.httpd = ThreadingHTTPServer((self.host, 0), Handler)
        bound_host, self.port = self.httpd.server_address[:2]
        if bound_host not in LOOPBACK_HOSTS:
            self.httpd.server_close()
            raise RuntimeError(f"issuer bound non-loopback address {bound_host}")
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.thread.start()

    def stop(self) -> None:
        if self.httpd is not None:
            self.httpd.shutdown()
            self.httpd.server_close()
            self.httpd = None
        if self.thread is not None:
            self.thread.join(timeout=5)
            self.thread = None
