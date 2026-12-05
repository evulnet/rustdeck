#!/usr/bin/env python3
"""A small rustdeck pusher (stdlib only): push on change, keepalive, quiet retries.

Copy the Pusher class into a project and call pusher.set(state) wherever the
state changes; it never blocks the caller. Run this file for a demo that
counts up once a second:

    RUSTDECK_URL=http://127.0.0.1:20520 RUSTDECK_TOKEN=test-token python3 push.py
"""

import json
import logging
import os
import threading
import time
import urllib.error
import urllib.request

log = logging.getLogger("rustdeck")

KEEPALIVE = 60.0  # re-send unchanged state this often
MIN_GAP = 1.0  # at most one push per second per tile


class Pusher:
    def __init__(self, url, token, tile):
        self.url = f"{url.rstrip('/')}/api/v1/tiles/{tile}/state"
        self.token = token
        self.tile = tile
        self._want = None
        self._sent = None
        self._sent_at = 0.0
        self._failing = False
        self._wake = threading.Event()
        threading.Thread(target=self._loop, daemon=True, name="rustdeck").start()

    @classmethod
    def from_env(cls, tile):
        url, token = os.environ.get("RUSTDECK_URL"), os.environ.get("RUSTDECK_TOKEN")
        if not url or not token:
            log.info("rustdeck: RUSTDECK_URL / RUSTDECK_TOKEN not set; not pushing")
            return None
        return cls(url, token, tile)

    def set(self, state):
        """Never blocks: the background thread pushes it."""
        self._want = state
        self._wake.set()

    def _loop(self):
        while True:
            self._wake.wait(timeout=KEEPALIVE)
            self._wake.clear()
            want = self._want
            if want is None:
                continue
            due = want != self._sent or time.monotonic() - self._sent_at >= KEEPALIVE
            if not due:
                continue
            gap = MIN_GAP - (time.monotonic() - self._sent_at)
            if gap > 0:
                time.sleep(gap)  # coalesce bursts
                want = self._want
            if self._push(want):
                self._sent, self._sent_at = want, time.monotonic()

    def _push(self, state):
        req = urllib.request.Request(
            self.url,
            data=json.dumps(state).encode(),
            method="POST",
            headers={"Authorization": f"Bearer {self.token}", "Content-Type": "application/json"},
        )
        try:
            urllib.request.urlopen(req, timeout=10).close()
            if self._failing:
                log.info("rustdeck: pushing again")
            self._failing = False
            return True
        except urllib.error.HTTPError as e:
            why = f"HTTP {e.code}: {e.read().decode(errors='replace')[:200]}"
        except OSError as e:
            why = str(e)
        if not self._failing:  # log once per outage, not every attempt
            log.warning("rustdeck: push to %s failed (%s); will keep trying", self.tile, why)
        self._failing = True
        return False


def unread_state(count):
    """Project state in, tile state out: the part worth unit-testing."""
    bg = "#a02020" if count > 50 else "#806010" if count > 0 else "#206030"
    return {"title": "RSS", "lines": [{"text": f"{count} unread"[:10]}],
            "value": count, "bg": bg, "fg": "#ffffff"}


if __name__ == "__main__":
    logging.basicConfig(level=logging.INFO, format="%(message)s")
    p = Pusher.from_env("rss.unread")
    if p:
        for n in range(1000):
            p.set(unread_state(n))
            time.sleep(1)
