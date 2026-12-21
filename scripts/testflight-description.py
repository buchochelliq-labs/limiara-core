#!/usr/bin/env python3
"""Sets the app's description in TestFlight from apps/device-shell/app-description.txt.

Testers read it in TestFlight under the app's name. The App Store Connect API
calls it the beta app description, one per language. This script updates every
existing language's description, or adds an English (UK) one when there is
none.

Usage:
    testflight-description.py <description file> <bundle id>
    testflight-description.py self-test

It reads the API key from the environment, as the upload step does:
APP_STORE_CONNECT_API_KEY_ID, APP_STORE_CONNECT_API_ISSUER_ID and
APP_STORE_CONNECT_API_KEY_PATH (the .p8 file), plus APP_STORE_APP_ID when it
is set. The token is signed with `openssl` and never printed.

Only the standard library and the `openssl` command are used, so nothing is
installed on the runner.
"""

from __future__ import annotations

import base64
import json
import os
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

API = "https://api.appstoreconnect.apple.com"
# App Store Connect's limit for a beta app description.
MAX_LENGTH = 4000
NEW_LOCALE = "en-GB"


class Failure(Exception):
    """A step that did not work, said in a sentence with no secret in it."""


def b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def der_to_raw(der: bytes, size: int = 32) -> bytes:
    """An ECDSA signature as `openssl dgst` writes it (DER) to the JWS form: r and s, each `size` bytes."""
    if len(der) < 8 or der[0] != 0x30:
        raise Failure("the signature is not a DER sequence")
    at = 2 if der[1] < 0x80 else 2 + (der[1] & 0x7F)
    parts = []
    for _ in range(2):
        if der[at] != 0x02:
            raise Failure("the signature is not two DER integers")
        length = der[at + 1]
        value = der[at + 2 : at + 2 + length].lstrip(b"\x00")
        if len(value) > size:
            raise Failure("a signature integer is too long")
        parts.append(value.rjust(size, b"\x00"))
        at += 2 + length
    return parts[0] + parts[1]


def raw_to_der(raw: bytes) -> bytes:
    """The reverse of der_to_raw, for the self-test."""
    def integer(value: bytes) -> bytes:
        value = value.lstrip(b"\x00") or b"\x00"
        if value[0] & 0x80:
            value = b"\x00" + value
        return bytes([0x02, len(value)]) + value
    body = integer(raw[:32]) + integer(raw[32:])
    return bytes([0x30, len(body)]) + body


def sign(key_path: str, message: bytes) -> bytes:
    result = subprocess.run(
        ["openssl", "dgst", "-sha256", "-sign", key_path],
        input=message, capture_output=True, check=False,
    )
    if result.returncode != 0:
        raise Failure("openssl could not sign the token with the API key")
    return der_to_raw(result.stdout)


def token(key_id: str, issuer: str, key_path: str, now: int | None = None) -> str:
    now = int(time.time()) if now is None else now
    header = {"alg": "ES256", "kid": key_id, "typ": "JWT"}
    # App Store Connect accepts tokens that live up to 20 minutes.
    claims = {"iss": issuer, "iat": now, "exp": now + 600, "aud": "appstoreconnect-v1"}
    signing_input = f"{b64url(json.dumps(header).encode())}.{b64url(json.dumps(claims).encode())}"
    return f"{signing_input}.{b64url(sign(key_path, signing_input.encode('ascii')))}"


def call(bearer: str, method: str, path: str, body: dict | None = None) -> dict:
    request = urllib.request.Request(
        API + path, method=method,
        data=None if body is None else json.dumps(body).encode("utf-8"),
        headers={"Authorization": f"Bearer {bearer}", "Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            text = response.read()
    except urllib.error.HTTPError as error:
        # Apple's error titles name the problem without echoing the token.
        detail = ""
        try:
            errors = json.loads(error.read()).get("errors", [])
            detail = "; ".join(item.get("detail") or item.get("title", "") for item in errors)[:300]
        except (ValueError, AttributeError):
            pass
        raise Failure(f"{method} {path.split('?')[0]} answered {error.code}{': ' + detail if detail else ''}") from None
    except urllib.error.URLError as error:
        raise Failure(f"{method} {path.split('?')[0]} failed: {error.reason}") from None
    return json.loads(text) if text else {}


def read_description(path: str) -> str:
    try:
        with open(path, encoding="utf-8") as handle:
            text = handle.read().strip()
    except (OSError, UnicodeDecodeError) as error:
        raise Failure(f"cannot read {path}: {error.strerror if isinstance(error, OSError) else 'not UTF-8'}") from None
    if not text:
        raise Failure(f"{path} is empty")
    if len(text) > MAX_LENGTH:
        raise Failure(f"{path} has {len(text)} characters; TestFlight takes at most {MAX_LENGTH}")
    return text


def run(description_path: str, bundle_id: str) -> None:
    description = read_description(description_path)
    env = os.environ
    missing = [name for name in ("APP_STORE_CONNECT_API_KEY_ID", "APP_STORE_CONNECT_API_ISSUER_ID", "APP_STORE_CONNECT_API_KEY_PATH") if not env.get(name)]
    if missing:
        raise Failure("missing " + ", ".join(missing))
    bearer = token(env["APP_STORE_CONNECT_API_KEY_ID"], env["APP_STORE_CONNECT_API_ISSUER_ID"], env["APP_STORE_CONNECT_API_KEY_PATH"])

    app_id = env.get("APP_STORE_APP_ID", "")
    if not app_id:
        found = call(bearer, "GET", "/v1/apps?" + urllib.parse.urlencode({"filter[bundleId]": bundle_id, "fields[apps]": "bundleId"}))
        matches = [item["id"] for item in found.get("data", []) if item.get("attributes", {}).get("bundleId") == bundle_id]
        if not matches:
            raise Failure(f"App Store Connect has no app with the bundle identifier {bundle_id}")
        app_id = matches[0]
    elif not app_id.isdigit():
        raise Failure("APP_STORE_APP_ID is not a number")

    existing = call(bearer, "GET", f"/v1/apps/{app_id}/betaAppLocalizations?limit=50").get("data", [])
    if not existing:
        call(bearer, "POST", "/v1/betaAppLocalizations", {"data": {
            "type": "betaAppLocalizations",
            "attributes": {"locale": NEW_LOCALE, "description": description},
            "relationships": {"app": {"data": {"type": "apps", "id": app_id}}},
        }})
        print(f"TestFlight description added ({NEW_LOCALE}).")
        return
    for item in existing:
        locale = item.get("attributes", {}).get("locale", "?")
        if item.get("attributes", {}).get("description") == description:
            print(f"TestFlight description ({locale}) is already up to date.")
            continue
        call(bearer, "PATCH", f"/v1/betaAppLocalizations/{item['id']}", {"data": {
            "type": "betaAppLocalizations", "id": item["id"], "attributes": {"description": description},
        }})
        print(f"TestFlight description ({locale}) updated.")


def self_test() -> None:
    """Signs a token with a throwaway key and checks openssl accepts the signature."""
    with tempfile.TemporaryDirectory() as folder:
        key = os.path.join(folder, "key.p8")
        public = os.path.join(folder, "key.pub")
        # `ecparam` works with both OpenSSL and the LibreSSL macOS ships.
        sec1 = os.path.join(folder, "key.pem")
        subprocess.run(["openssl", "ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", sec1], check=True, capture_output=True)
        subprocess.run(["openssl", "pkcs8", "-topk8", "-nocrypt", "-in", sec1, "-out", key], check=True, capture_output=True)
        subprocess.run(["openssl", "pkey", "-in", key, "-pubout", "-out", public], check=True, capture_output=True)
        made = token("KEY123", "issuer-0", key, now=1_700_000_000)
        head, claims, signature = made.split(".")
        padded = signature + "=" * (-len(signature) % 4)
        raw = base64.urlsafe_b64decode(padded)
        assert len(raw) == 64, "an ES256 signature is 64 bytes"
        assert json.loads(base64.urlsafe_b64decode(head + "==")) == {"alg": "ES256", "kid": "KEY123", "typ": "JWT"}
        body = json.loads(base64.urlsafe_b64decode(claims + "=" * (-len(claims) % 4)))
        assert body["aud"] == "appstoreconnect-v1" and body["exp"] - body["iat"] == 600
        der = os.path.join(folder, "sig.der")
        with open(der, "wb") as handle:
            handle.write(raw_to_der(raw))
        check = subprocess.run(["openssl", "dgst", "-sha256", "-verify", public, "-signature", der],
                               input=f"{head}.{claims}".encode(), capture_output=True, check=False)
        assert check.returncode == 0, "openssl rejects the signature"
        # Short integers are padded on the left, so r and s stay 32 bytes each.
        assert der_to_raw(bytes([0x30, 6, 2, 1, 5, 2, 1, 7])) == b"\x00" * 31 + b"\x05" + b"\x00" * 31 + b"\x07"
        description = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "apps", "device-shell", "app-description.txt")
        read_description(description)
    print("self-test passed")


def main(argv: list[str]) -> int:
    try:
        if argv[1:] == ["self-test"]:
            self_test()
        elif len(argv) == 3:
            run(argv[1], argv[2])
        else:
            print(__doc__, file=sys.stderr)
            return 2
    except Failure as failure:
        print(f"TestFlight description not set: {failure}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
