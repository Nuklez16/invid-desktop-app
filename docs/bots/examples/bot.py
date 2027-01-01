"""A bot that answers /ping and /roll sides:<integer>, through invid-bot.

Python 3.9 or later, nothing to install:
    INVID_BOT_KEY_FILE=/var/lib/invid-bot/api-key python3 bot.py

Events is a small WebSocket client for invid-bot alone. In a larger program,
use the websockets package in its place, with the same Authorization header.
"""
import http.client
import json
import os
import random
import struct
import sys
import urllib.parse

URL = urllib.parse.urlsplit(os.environ.get("INVID_BOT_URL", "http://127.0.0.1:7087"))
with open(os.environ.get("INVID_BOT_KEY_FILE", "api-key"), encoding="ascii") as file:
    HEADERS = {"Authorization": "Bearer " + file.read().strip()}

COMMANDS = [
    {"name": "ping", "description": "Checks that the bot is there"},
    {"name": "roll", "description": "Rolls a die", "options": [
        {"name": "sides", "description": "How many sides, 2 to 1000", "type": "integer", "required": True}]},
]


def api(method, path, body=None):
    connection = http.client.HTTPConnection(URL.hostname, URL.port, timeout=100)
    try:
        connection.request(method, "/v1" + path, body and json.dumps(body), HEADERS)
        answer = connection.getresponse()
        text = answer.read()
        if answer.status >= 400:
            raise RuntimeError(f"{method} {path}: {answer.status} {text.decode()}")
        return json.loads(text) if text else None
    finally:
        connection.close()


class Events:
    """The events, one by one. It ends when invid-bot closes the connection."""

    def __init__(self):
        self.connection = http.client.HTTPConnection(URL.hostname, URL.port)
        self.connection.request("GET", "/v1/events", headers={
            **HEADERS, "Connection": "Upgrade", "Upgrade": "websocket",
            "Sec-WebSocket-Version": "13", "Sec-WebSocket-Key": "aW52aWQtYm90LWV4YW1wbA=="})
        self.socket = self.connection.sock
        # Not getresponse(), which would take the first events with it.
        self.stream = self.socket.makefile("rb")
        status = self.stream.readline()
        while self.stream.readline().strip():
            pass
        if b" 101 " not in status:
            raise RuntimeError("No events: " + status.decode().strip())

    def __iter__(self):
        while len(head := self.stream.read(2)) == 2:
            kind, size = head[0] & 15, head[1]
            if size == 126:
                size, = struct.unpack(">H", self.stream.read(2))
            elif size == 127:
                size, = struct.unpack(">Q", self.stream.read(8))
            data = self.stream.read(size)
            if kind == 1:
                yield json.loads(data)
            elif kind == 9:
                # A ping wants a pong, or the connection is ended. What a
                # client sends is masked, here with zeros.
                self.socket.sendall(bytes([0x8A, 0x80 | len(data)]) + bytes(4) + data)
            elif kind == 8:
                code = struct.unpack(">H", data[:2])[0] if data else 1005
                print("The events ended:", code, data[2:].decode(), file=sys.stderr)
                return


def answer(command):
    if command["outdated"]:
        return "That command has changed. Choose it again."
    if command["name"] == "ping":
        return "Pong!"
    sides = command["args"]["sides"]["value"]
    if not 2 <= sides <= 1000:
        return "A die has 2 to 1000 sides."
    return f"You rolled **{random.SystemRandom().randint(1, sides)}**."


for event in Events():
    data = event["data"]
    try:
        if event["type"] == "READY":
            # The same list again changes nothing on the server.
            api("PUT", "/commands", COMMANDS)
            print("Ready as", data["self"]["name"], flush=True)
        elif event["type"] == "COMMAND":
            channel = urllib.parse.quote(data["channel"], safe="")
            api("POST", f"/channels/{channel}/messages", {"content": answer(data), "reply_to": data["message"]})
    except (OSError, RuntimeError) as error:
        print(error, file=sys.stderr)
# Have systemd or another program start this again.
sys.exit(1)
