#!/usr/bin/env python3
"""A stand-in for rustdeck's LAN API, for testing an integration without a deck.

It checks pushes the way the real daemon does (token, scope, tile id, body
limits, unknown fields, colours, rate limit) and prints each one. Stdlib only.

    python3 fake_rustdeck.py --token test-token --scope 'rss.*'
    # then point your integration at http://127.0.0.1:20520 with that token
"""

import argparse
import json
import re
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

MAX_BODY = 2 * 1024 * 1024
MAX_TEXT = 64
MAX_LINES = 4
MAX_IMAGE_B64 = 2_000_000
RATE_PER_SEC, RATE_BURST = 4.0, 8.0
TILE_ID = re.compile(r"^[A-Za-z0-9_-][A-Za-z0-9._-]{0,63}$")
COLOR = re.compile(r"^#[0-9A-Fa-f]{6}$")
FIELDS = {"image", "title", "lines", "progress", "bg", "fg", "value", "fields"}
MAX_FIELDS = 16
FIELD_NAME = re.compile(r"^[a-z][a-z0-9_]{0,31}$")

ARGS = None
BUCKETS = {}  # tile id -> (tokens, last time)
STARTED = time.monotonic()


def scope_matches(pattern, tile):
    if pattern == "*":
        return True
    if pattern.endswith(".*"):
        prefix = pattern[:-1]
        return tile.startswith(prefix) and len(tile) > len(prefix)
    return pattern == tile


def check_state(s):
    """The reason a body is invalid, or None."""
    if not isinstance(s, dict):
        return "body must be a JSON object"
    unknown = set(s) - FIELDS
    if unknown:
        return f"unknown field(s): {', '.join(sorted(unknown))}"
    title = s.get("title")
    if title is not None and (not isinstance(title, str) or len(title) > MAX_TEXT):
        return f"title must be a string of at most {MAX_TEXT} characters"
    lines = s.get("lines", [])
    if not isinstance(lines, list) or len(lines) > MAX_LINES:
        return f"lines: a list of at most {MAX_LINES}"
    for line in lines:
        if not isinstance(line, dict) or set(line) - {"text", "color"} or "text" not in line:
            return 'each line is {"text": "...", "color": "#rrggbb"?}'
        if not isinstance(line["text"], str) or len(line["text"]) > MAX_TEXT:
            return f"line longer than {MAX_TEXT} characters"
        if line.get("color") is not None and not COLOR.match(str(line["color"])):
            return "line colour must be #rrggbb"
    p = s.get("progress")
    if p is not None and (isinstance(p, bool) or not isinstance(p, (int, float)) or not 0 <= p <= 1):
        return "progress must be within 0..=1"
    for k in ("bg", "fg"):
        if s.get(k) is not None and not COLOR.match(str(s[k])):
            return f"{k} must be #rrggbb"
    v = s.get("value")
    if v is not None:
        if isinstance(v, bool) or not isinstance(v, (int, float, str)):
            return "value must be a number or a string"
        if isinstance(v, str) and len(v) > MAX_TEXT:
            return f"value longer than {MAX_TEXT} characters"
    fields = s.get("fields", {})
    if not isinstance(fields, dict) or len(fields) > MAX_FIELDS:
        return f"fields: an object with at most {MAX_FIELDS} entries"
    for k, fv in fields.items():
        if not FIELD_NAME.match(k):
            return f"value name {k!r}: use lowercase letters, digits or _, starting with a letter"
        if isinstance(fv, bool) or not isinstance(fv, (int, float, str)):
            return f"field {k} must be a number or a string"
        if isinstance(fv, str) and len(fv) > MAX_TEXT:
            return f"field {k} longer than {MAX_TEXT} characters"
    img = s.get("image")
    if img is not None and (not isinstance(img, str) or len(img) > MAX_IMAGE_B64):
        return "image must be base64, at most 2,000,000 characters"
    return None


def rate_ok(tile):
    now = time.monotonic()
    tokens, last = BUCKETS.get(tile, (RATE_BURST, now))
    tokens = min(RATE_BURST, tokens + (now - last) * RATE_PER_SEC)
    if tokens < 1:
        BUCKETS[tile] = (tokens, now)
        return False
    BUCKETS[tile] = (tokens - 1, now)
    return True


class Handler(BaseHTTPRequestHandler):
    def reply(self, code, body=None):
        data = b"" if body is None else json.dumps(body).encode()
        self.send_response(code)
        if body is not None:
            self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
        if code >= 400:
            print(f"  -> {code} {body['error']}", flush=True)

    def authed(self):
        auth = self.headers.get("authorization", "")
        if not auth.startswith("Bearer "):
            self.reply(401, {"error": "missing token (Authorization: Bearer <token>)"})
            return False
        if auth[len("Bearer "):] != ARGS.token:
            self.reply(401, {"error": "invalid token"})
            return False
        return True

    def do_GET(self):
        if self.path == "/api/v1/status":
            return self.reply(200, {"version": "fake", "device_connected": True,
                                    "key_count": 15, "uptime_secs": int(time.monotonic() - STARTED)})
        if self.path == "/api/v1/tiles":
            if self.authed():
                self.reply(200, [])
            return
        self.reply(404, {"error": "not found"})

    def do_POST(self):
        m = re.fullmatch(r"/api/v1/tiles/([^/]+)/state", self.path)
        if not m:
            return self.reply(404, {"error": "not found"})
        tile = m.group(1)
        print(f"POST {tile}", flush=True)
        if not self.authed():
            return
        length = int(self.headers.get("content-length") or 0)
        if length > MAX_BODY:
            return self.reply(413, {"error": f"body over {MAX_BODY} bytes"})
        if not TILE_ID.match(tile):
            return self.reply(400, {"error": "bad tile id"})
        if not scope_matches(ARGS.scope, tile):
            return self.reply(403, {"error": f"token scope doesn't cover {tile}"})
        try:
            state = json.loads(self.rfile.read(length) or b"null")
        except ValueError as e:
            return self.reply(422, {"error": f"bad JSON: {e}"})
        why = check_state(state)
        if why:
            return self.reply(422, {"error": why})
        if not rate_ok(tile):
            return self.reply(429, {"error": f"rate limit: {RATE_PER_SEC}/s per tile"})
        shown = dict(state)
        if "image" in shown:
            shown["image"] = f"<{len(shown['image'])} chars>"
        print(f"  -> 204 {json.dumps(shown)}", flush=True)
        self.reply(204)

    def log_message(self, *_):
        pass


def main():
    global ARGS
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--listen", default="127.0.0.1")
    ap.add_argument("--port", type=int, default=20520)
    ap.add_argument("--token", default="test-token")
    ap.add_argument("--scope", default="*", help="e.g. 'rss.*' (default: any tile)")
    ARGS = ap.parse_args()
    srv = ThreadingHTTPServer((ARGS.listen, ARGS.port), Handler)
    print(f"fake rustdeck on http://{ARGS.listen}:{ARGS.port}  token {ARGS.token!r}  scope {ARGS.scope!r}",
          flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        sys.exit(0)


if __name__ == "__main__":
    main()
