"""Password and same-origin authentication for the temporary desktop proxy."""
import base64
import binascii
import hmac
import json
from pathlib import Path
from websockify.auth_plugins import AuthenticationError


class RemoteAuth:
    def __init__(self, src=None):
        self.configuration = Path(src)

    def authenticate(self, headers, target_host, target_port):
        settings = json.loads(self.configuration.read_text())
        value = headers.get("Authorization", "")
        try:
            supplied = base64.b64decode(value.removeprefix("Basic "), validate=True)
        except (binascii.Error, ValueError):
            supplied = b""
        expected = ("qa:" + settings["password"]).encode()
        if not value.startswith("Basic ") or not hmac.compare_digest(supplied, expected):
            raise AuthenticationError(response_code=401,
                                      response_headers={"WWW-Authenticate": 'Basic realm="Fedora QA"'})
        if headers.get("Upgrade", "").lower() == "websocket" and headers.get("Origin") != settings["origin"]:
            raise AuthenticationError(response_code=403)
