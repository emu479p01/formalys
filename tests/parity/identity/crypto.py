"""RS256 helpers for synthetic Access and OIDC tokens."""

from __future__ import annotations

import base64
import json
import time
from typing import Any

from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import padding, rsa
from cryptography.exceptions import InvalidSignature


def b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def b64url_decode(text: str) -> bytes:
    padding_len = "=" * ((4 - len(text) % 4) % 4)
    return base64.urlsafe_b64decode(text + padding_len)


def generate_rsa_key() -> rsa.RSAPrivateKey:
    return rsa.generate_private_key(public_exponent=65537, key_size=2048)


def public_jwk(private_key: rsa.RSAPrivateKey, kid: str) -> dict[str, str]:
    numbers = private_key.public_key().public_numbers()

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


def sign_jwt(private_key: rsa.RSAPrivateKey, claims: dict[str, Any], kid: str) -> str:
    header = {"alg": "RS256", "typ": "JWT", "kid": kid}
    signing_input = f"{b64url(json.dumps(header, separators=(',', ':')).encode())}.{b64url(json.dumps(claims, separators=(',', ':')).encode())}"
    signature = private_key.sign(signing_input.encode("ascii"), padding.PKCS1v15(), hashes.SHA256())
    return f"{signing_input}.{b64url(signature)}"


def decode_unverified(token: str) -> tuple[dict[str, Any], dict[str, Any], str]:
    header_b64, payload_b64, signature_b64 = token.split(".")
    header = json.loads(b64url_decode(header_b64))
    payload = json.loads(b64url_decode(payload_b64))
    return header, payload, f"{header_b64}.{payload_b64}"


def verify_jwt(
    token: str,
    public_key: rsa.RSAPublicKey,
    *,
    issuer: str,
    audience: str,
    nonce: str | None = None,
    now: int | None = None,
    require_email: bool = True,
) -> dict[str, Any]:
    header, payload, signing_input = decode_unverified(token)
    if header.get("alg") != "RS256":
        raise ValueError("unexpected algorithm")
    signature = b64url_decode(token.split(".")[2])
    try:
        public_key.verify(signature, signing_input.encode("ascii"), padding.PKCS1v15(), hashes.SHA256())
    except InvalidSignature as exc:
        raise ValueError("invalid signature") from exc
    current = int(time.time() if now is None else now)
    if int(payload.get("exp", 0)) <= current:
        raise ValueError("token expired")
    if payload.get("iss") != issuer:
        raise ValueError("invalid issuer")
    aud = payload.get("aud")
    audiences = aud if isinstance(aud, list) else [aud]
    if audience not in audiences:
        raise ValueError("invalid audience")
    if nonce is not None and payload.get("nonce") != nonce:
        raise ValueError("invalid nonce")
    if require_email:
        if payload.get("common_name") and not payload.get("email"):
            raise ValueError("service token rejected")
        if not payload.get("email"):
            raise ValueError("email missing")
        if payload.get("email_verified") is False:
            raise ValueError("email not verified")
    return payload


def pem_public(private_key: rsa.RSAPrivateKey) -> bytes:
    return private_key.public_key().public_bytes(
        encoding=serialization.Encoding.PEM,
        format=serialization.PublicFormat.SubjectPublicKeyInfo,
    )
