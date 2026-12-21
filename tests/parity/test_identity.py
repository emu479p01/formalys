"""Loopback identity fixture checks. Product SSO enforcement stays pending."""

from __future__ import annotations

import json
import sys
import time
import unittest
from pathlib import Path
from urllib.request import urlopen

sys.path.insert(0, str(Path(__file__).resolve().parent))

from harness import FIXTURES_DIR, load_json
from identity.crypto import generate_rsa_key, verify_jwt
from identity.issuer import LoopbackIssuer


class IdentityFixtureTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.claims = load_json(FIXTURES_DIR / "identity" / "claims.json")
        cls.issuer = LoopbackIssuer()
        cls.issuer.start()

    @classmethod
    def tearDownClass(cls) -> None:
        cls.issuer.stop()

    def fetch(self, path: str) -> dict:
        with urlopen(f"{self.issuer.issuer}{path}", timeout=5) as response:
            return json.loads(response.read().decode("utf-8"))

    def access_claims(self, **overrides):
        now = int(time.time())
        payload = {
            "iss": self.claims["access"]["issuer"],
            "aud": [self.claims["access"]["audience"]],
            "email": self.claims["ownerEmail"],
            "sub": "access-owner",
            "iat": now,
            "exp": now + 300,
            "type": "app",
        }
        payload.update(overrides)
        return payload

    def oidc_claims(self, **overrides):
        now = int(time.time())
        payload = {
            "iss": self.issuer.issuer,
            "aud": self.claims["oidc"]["audience"],
            "email": self.claims["ownerEmail"],
            "email_verified": True,
            "sub": "oidc-owner",
            "nonce": "nonce-1",
            "iat": now,
            "exp": now + 300,
        }
        payload.update(overrides)
        return payload

    def test_issuer_binds_loopback_and_serves_discovery_and_jwks(self) -> None:
        self.assertEqual(self.issuer.host, "127.0.0.1")
        discovery = self.fetch("/.well-known/openid-configuration")
        jwks = self.fetch("/jwks")
        self.assertEqual(discovery["issuer"], self.issuer.issuer)
        self.assertEqual(discovery["jwks_uri"], f"{self.issuer.issuer}/jwks")
        self.assertEqual(jwks["keys"][0]["kid"], "parity-1")
        self.assertEqual(jwks["keys"][0]["alg"], "RS256")

    def test_non_loopback_bind_is_refused(self) -> None:
        with self.assertRaises(ValueError):
            LoopbackIssuer(host="0.0.0.0")

    def test_valid_access_and_oidc_tokens_verify(self) -> None:
        access = self.issuer.issue(self.access_claims())
        oidc = self.issuer.issue(self.oidc_claims())
        key = self.issuer._keys[self.issuer.active_kid].public_key()
        access_payload = verify_jwt(
            access,
            key,
            issuer=self.claims["access"]["issuer"],
            audience=self.claims["access"]["audience"],
        )
        oidc_payload = verify_jwt(
            oidc,
            key,
            issuer=self.issuer.issuer,
            audience=self.claims["oidc"]["audience"],
            nonce="nonce-1",
        )
        self.assertEqual(access_payload["email"], self.claims["ownerEmail"])
        self.assertTrue(oidc_payload["email_verified"])

    def test_expired_token_is_rejected(self) -> None:
        token = self.issuer.issue(self.access_claims(exp=int(time.time()) - 5))
        key = self.issuer._keys[self.issuer.active_kid].public_key()
        with self.assertRaisesRegex(ValueError, "expired"):
            verify_jwt(
                token,
                key,
                issuer=self.claims["access"]["issuer"],
                audience=self.claims["access"]["audience"],
            )

    def test_invalid_issuer_audience_nonce_and_signature_are_rejected(self) -> None:
        key = self.issuer._keys[self.issuer.active_kid].public_key()
        token = self.issuer.issue(self.oidc_claims())
        with self.assertRaisesRegex(ValueError, "issuer"):
            verify_jwt(token, key, issuer="https://wrong.example.test", audience=self.claims["oidc"]["audience"], nonce="nonce-1")
        with self.assertRaisesRegex(ValueError, "audience"):
            verify_jwt(token, key, issuer=self.issuer.issuer, audience="other-client", nonce="nonce-1")
        with self.assertRaisesRegex(ValueError, "nonce"):
            verify_jwt(token, key, issuer=self.issuer.issuer, audience=self.claims["oidc"]["audience"], nonce="other")
        other = generate_rsa_key().public_key()
        with self.assertRaisesRegex(ValueError, "signature"):
            verify_jwt(token, other, issuer=self.issuer.issuer, audience=self.claims["oidc"]["audience"], nonce="nonce-1")

    def test_service_token_is_rejected(self) -> None:
        claims = self.access_claims()
        claims.pop("email")
        claims["common_name"] = self.claims["serviceToken"]["common_name"]
        token = self.issuer.issue(claims)
        key = self.issuer._keys[self.issuer.active_kid].public_key()
        with self.assertRaisesRegex(ValueError, "service token"):
            verify_jwt(
                token,
                key,
                issuer=self.claims["access"]["issuer"],
                audience=self.claims["access"]["audience"],
            )

    def test_replayed_nonce_is_detected(self) -> None:
        self.issuer.consume_nonce("nonce-replay")
        with self.assertRaisesRegex(ValueError, "replay"):
            self.issuer.consume_nonce("nonce-replay")

    def test_key_rotation_keeps_old_kid_until_dropped(self) -> None:
        issuer = LoopbackIssuer()
        issuer.start()
        try:
            old_kid = issuer.active_kid
            old_token = issuer.issue(self.oidc_claims(iss=issuer.issuer), kid=old_kid)
            issuer.rotate("parity-2")
            with urlopen(f"{issuer.issuer}/jwks", timeout=5) as response:
                kids = {entry["kid"] for entry in json.loads(response.read().decode("utf-8"))["keys"]}
            self.assertEqual(kids, {"parity-1", "parity-2"})
            new_token = issuer.issue(self.oidc_claims(iss=issuer.issuer, nonce="nonce-2"))
            verify_jwt(
                old_token,
                issuer._keys[old_kid].public_key(),
                issuer=issuer.issuer,
                audience=self.claims["oidc"]["audience"],
                nonce="nonce-1",
            )
            verify_jwt(
                new_token,
                issuer._keys["parity-2"].public_key(),
                issuer=issuer.issuer,
                audience=self.claims["oidc"]["audience"],
                nonce="nonce-2",
            )
            issuer.drop_kid(old_kid)
            with urlopen(f"{issuer.issuer}/jwks", timeout=5) as response:
                kids_after = {entry["kid"] for entry in json.loads(response.read().decode("utf-8"))["keys"]}
            self.assertEqual(kids_after, {"parity-2"})
            with self.assertRaisesRegex(ValueError, "signature"):
                verify_jwt(
                    old_token,
                    issuer._keys["parity-2"].public_key(),
                    issuer=issuer.issuer,
                    audience=self.claims["oidc"]["audience"],
                    nonce="nonce-1",
                )
        finally:
            issuer.stop()

    def test_login_identity_switch_changes_subject_and_email(self) -> None:
        first = self.issuer.issue(self.access_claims())
        second = self.issuer.issue(
            self.access_claims(email=self.claims["otherEmail"], sub="access-other")
        )
        key = self.issuer._keys[self.issuer.active_kid].public_key()
        a = verify_jwt(first, key, issuer=self.claims["access"]["issuer"], audience=self.claims["access"]["audience"])
        b = verify_jwt(second, key, issuer=self.claims["access"]["issuer"], audience=self.claims["access"]["audience"])
        self.assertNotEqual(a["sub"], b["sub"])
        self.assertNotEqual(a["email"], b["email"])
