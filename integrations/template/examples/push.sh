#!/bin/sh
# One push to a rustdeck live tile. Usage:
#   RUSTDECK_URL=http://deck-host:20520 RUSTDECK_TOKEN=sd1_… ./push.sh rss.unread 12
set -eu
: "${RUSTDECK_URL:?set RUSTDECK_URL}" "${RUSTDECK_TOKEN:?set RUSTDECK_TOKEN}"
tile=$1 count=$2
if [ "$count" -gt 50 ]; then bg='#a02020'; elif [ "$count" -gt 0 ]; then bg='#806010'; else bg='#206030'; fi
# The token goes in a header, never in the URL.
curl -fsS -m 10 -X POST "$RUSTDECK_URL/api/v1/tiles/$tile/state" \
  -H "Authorization: Bearer $RUSTDECK_TOKEN" -H 'Content-Type: application/json' \
  -d "{\"title\":\"RSS\",\"lines\":[{\"text\":\"$count unread\"}],\"value\":$count,\"bg\":\"$bg\",\"fg\":\"#ffffff\"}"
