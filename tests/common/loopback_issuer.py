#!/usr/bin/env python3
"""Loopback JWKS/OIDC issuer for Formalys auth tests. Synthetic keys only."""

from __future__ import annotations

import base64
import hashlib
import json
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any
from urllib.parse import parse_qs, urlparse

from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import padding, rsa


def b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def b64url_decode(text: str) -> bytes:
    pad = "=" * ((4 - len(text) % 4) % 4)
    return base64.urlsafe_b64decode(text + pad)


class Issuer:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.keys: dict[str, Any] = {}
        self.active_kid = "test-1"
        self.keys[self.active_kid] = rsa.generate_private_key(public_exponent=65537, key_size=2048)
        self.codes: dict[str, dict[str, str]] = {}
        self.down = False
        self.next_claims: dict[str, Any] = {}
        self.port = 0

    @property
    def issuer(self) -> str:
        return f"http://127.0.0.1:{self.port}"

    def public_jwk(self, kid: str) -> dict[str, str]:
        key = self.keys[kid]
        numbers = key.public_key().public_numbers()

        def int_b64(value: int) -> str:
            length = (value.bit_length() + 7) // 8
            return b64url(value.to_bytes(length, "big"))

        return {
            "kty": "RSA",
            "kid": kid,
            "use": "sig",
            "alg": "RS256",
            "n": int_b64(numbers.n),
            "e": int_b64(numbers.e),
        }

    def jwks(self) -> dict[str, Any]:
        return {"keys": [self.public_jwk(kid) for kid in self.keys]}

    def sign(self, claims: dict[str, Any], kid: str | None = None) -> str:
        use = kid or self.active_kid
        header = {"alg": "RS256", "typ": "JWT", "kid": use}
        signing = (
            f"{b64url(json.dumps(header, separators=(',', ':')).encode())}."
            f"{b64url(json.dumps(claims, separators=(',', ':')).encode())}"
        )
        signature = self.keys[use].sign(signing.encode("ascii"), padding.PKCS1v15(), hashes.SHA256())
        return f"{signing}.{b64url(signature)}"

    def discovery(self) -> dict[str, Any]:
        return {
            "issuer": self.issuer,
            "jwks_uri": f"{self.issuer}/jwks",
            "authorization_endpoint": f"{self.issuer}/authorize",
            "token_endpoint": f"{self.issuer}/token",
            "id_token_signing_alg_values_supported": ["RS256"],
            "response_types_supported": ["code"],
            "code_challenge_methods_supported": ["S256"],
        }


ISSUER = Issuer()


class Handler(BaseHTTPRequestHandler):
    def log_message(self, format: str, *args: object) -> None:  # noqa: A003
        return

    def _read(self) -> bytes:
        length = int(self.headers.get("Content-Length") or "0")
        return self.rfile.read(length) if length else b""

    def _send(self, code: int, payload: Any, content_type: str = "application/json") -> None:
        body = payload if isinstance(payload, bytes) else json.dumps(payload).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self) -> None:  # noqa: N802
        if ISSUER.down:
            self._send(503, {"error": "unavailable"})
            return
        parsed = urlparse(self.path)
        if parsed.path in ("/jwks", "/cdn-cgi/access/certs"):
            with ISSUER.lock:
                self._send(200, ISSUER.jwks())
            return
        if parsed.path == "/.well-known/openid-configuration":
            self._send(200, ISSUER.discovery())
            return
        if parsed.path == "/authorize":
            query = parse_qs(parsed.query)
            code = b64url(hashlib.sha256(str(time.time()).encode()).digest())[:24]
            with ISSUER.lock:
                ISSUER.codes[code] = {
                    "nonce": (query.get("nonce") or [""])[0],
                    "challenge": (query.get("code_challenge") or [""])[0],
                    "redirect": (query.get("redirect_uri") or [""])[0],
                    "client_id": (query.get("client_id") or [""])[0],
                }
            self._send(200, {"code": code})
            return
        if parsed.path == "/test/status":
            self._send(200, {"issuer": ISSUER.issuer, "kid": ISSUER.active_kid})
            return
        self._send(404, {"error": "not found"})

    def do_POST(self) -> None:  # noqa: N802
        parsed = urlparse(self.path)
        raw = self._read()
        if parsed.path == "/test/issue":
            claims = json.loads(raw.decode("utf-8") or "{}")
            kid = claims.pop("_kid", None)
            with ISSUER.lock:
                token = ISSUER.sign(claims, kid)
            self._send(200, {"token": token})
            return
        if parsed.path == "/test/rotate":
            body = json.loads(raw.decode("utf-8") or "{}")
            kid = body.get("kid") or f"test-{int(time.time())}"
            with ISSUER.lock:
                ISSUER.keys[kid] = rsa.generate_private_key(public_exponent=65537, key_size=2048)
                ISSUER.active_kid = kid
            self._send(200, {"kid": kid})
            return
        if parsed.path == "/test/drop":
            body = json.loads(raw.decode("utf-8") or "{}")
            kid = body["kid"]
            with ISSUER.lock:
                if kid != ISSUER.active_kid:
                    ISSUER.keys.pop(kid, None)
            self._send(200, {"ok": True})
            return
        if parsed.path == "/test/down":
            body = json.loads(raw.decode("utf-8") or "{}")
            ISSUER.down = bool(body.get("down", True))
            self._send(200, {"down": ISSUER.down})
            return
        if parsed.path == "/test/claims":
            ISSUER.next_claims = json.loads(raw.decode("utf-8") or "{}")
            self._send(200, {"ok": True})
            return
        if parsed.path == "/test/authorize":
            query = json.loads(raw.decode("utf-8") or "{}")
            code = b64url(hashlib.sha256(json.dumps(query, sort_keys=True).encode()).digest())[:24]
            with ISSUER.lock:
                ISSUER.codes[code] = {
                    "nonce": query.get("nonce", ""),
                    "challenge": query.get("code_challenge", ""),
                    "redirect": query.get("redirect_uri", ""),
                    "client_id": query.get("client_id", ""),
                }
            self._send(200, {"code": code})
            return
        if ISSUER.down:
            self._send(503, {"error": "unavailable"})
            return
        if parsed.path == "/token":
            form = parse_qs(raw.decode("utf-8"))
            client_id = (form.get("client_id") or [""])[0]
            client_secret = (form.get("client_secret") or [""])[0]
            if client_id != "formalys-parity-client" or client_secret != "oidc-client-secret":
                self._send(401, {"error": "invalid_client"})
                return
            code = (form.get("code") or [""])[0]
            verifier = (form.get("code_verifier") or [""])[0]
            with ISSUER.lock:
                pending = ISSUER.codes.pop(code, None)
            if not pending:
                self._send(400, {"error": "invalid_grant"})
                return
            challenge = b64url(hashlib.sha256(verifier.encode("ascii")).digest())
            if pending["challenge"] and pending["challenge"] != challenge:
                self._send(400, {"error": "invalid_grant"})
                return
            now = int(time.time())
            claims = {
                "iss": ISSUER.issuer,
                "aud": pending["client_id"],
                "sub": "oidc-owner",
                "email": "owner@example.test",
                "email_verified": True,
                "nonce": pending["nonce"],
                "iat": now,
                "exp": now + 300,
            }
            claims.update(ISSUER.next_claims)
            bad_signature = claims.pop("_bad_signature", False)
            with ISSUER.lock:
                token = ISSUER.sign(claims)
            if bad_signature:
                head, body, signature = token.split(".")
                flipped = bytearray(b64url_decode(signature))
                flipped[0] ^= 1
                token = f"{head}.{body}.{b64url(bytes(flipped))}"
            self._send(200, {"id_token": token, "token_type": "Bearer"})
            return
        self._send(404, {"error": "not found"})


def main() -> None:
    httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    ISSUER.port = httpd.server_address[1]
    sys.stdout.write(json.dumps({"issuer": ISSUER.issuer, "port": ISSUER.port}) + "\n")
    sys.stdout.flush()
    httpd.serve_forever()


if __name__ == "__main__":
    main()
