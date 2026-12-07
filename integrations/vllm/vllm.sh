#!/bin/sh
# rustdeck vllm: push a vLLM server's live throughput to a rustdeck deck:
# generated tokens per second (the tile's value, so a graph look charts it),
# prompt tokens per second, requests running and waiting, and KV-cache use,
# read from vLLM's Prometheus /metrics. Needs sh, awk and curl; runs anywhere
# that can reach the server (on it, or beside the deck).
#
#   RUSTDECK_URL=http://192.0.2.10:20520 RUSTDECK_TOKEN_FILE=~/.config/rustdeck/vllm.token \
#     VLLM_URL=http://localhost:8000 ./vllm.sh --loop 2
#
# Rates are over the time between two readings: with --loop, between pushes;
# once, over VLLM_SAMPLE seconds.
#
# Settings (environment):
#   RUSTDECK_URL         the deck's LAN API, e.g. http://192.0.2.10:20520 (required)
#   RUSTDECK_TOKEN_FILE  a file holding the token (preferred: keep it mode 600)
#   RUSTDECK_TOKEN       or the token itself
#   RUSTDECK_PIN         with an https:// URL and the deck's self-signed
#                        certificate: its pin (sha256//…, from `streamdeck-cli lan`)
#   VLLM_URL             the vLLM server (default http://localhost:8000)
#   VLLM_TILE            the tile id (default vllm.<short hostname>)
#   VLLM_TITLE           the key's title (default LLM)
#   VLLM_SAMPLE          seconds between the two readings of a single run (default 2)
# Options:
#   --print              print the tile id and JSON body instead of pushing
#   --loop SECONDS       keep running, pushing every SECONDS (default: once)
#
# Exit status: 0 if the push worked, 1 if it (or reading vLLM) failed.
set -u

print=0
loop=0
while [ $# -gt 0 ]; do
    case "$1" in
        --print) print=1 ;;
        --loop) shift; loop="${1:-}" ;;
        -h|--help) sed -n '2,27p' "$0"; exit 0 ;;
        *) echo "vllm: unknown option $1 (try --help)" >&2; exit 2 ;;
    esac
    shift
done
case "$loop" in
    ''|*[!0-9]*) echo "vllm: --loop wants whole seconds" >&2; exit 2 ;;
esac

host=$(hostname 2>/dev/null || cat /proc/sys/kernel/hostname)
host=$(printf '%s' "${host%%.*}" | tr 'A-Z' 'a-z' | tr -c 'a-z0-9_-' '-')
tile="${VLLM_TILE:-vllm.$host}"
server="${VLLM_URL:-http://localhost:8000}"
title="${VLLM_TITLE:-LLM}"
sample="${VLLM_SAMPLE:-2}"

if [ "$print" = 0 ]; then
    : "${RUSTDECK_URL:?set RUSTDECK_URL, e.g. http://192.0.2.10:20520}"
    bearer="${RUSTDECK_TOKEN:-}"
    if [ -n "${RUSTDECK_TOKEN_FILE:-}" ]; then
        bearer=$(tr -d ' \r\n' < "$RUSTDECK_TOKEN_FILE") || exit 1
    fi
    [ -n "$bearer" ] || { echo "vllm: set RUSTDECK_TOKEN_FILE or RUSTDECK_TOKEN" >&2; exit 2; }
fi

# JSON-escape a string (backslash and double quote; the rest is plain text).
esc() { printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'; }

# Push (or print) the tile's state. $1: JSON body.
push() {
    if [ "$print" = 1 ]; then
        printf '%s %s\n' "$tile" "$1"
        return 0
    fi
    body=$(mktemp) || return 1
    printf '%s' "$1" > "$body"
    # The token goes in through stdin (curl -K -), not the command line,
    # so other users can't read it in the process list.
    set --
    if [ -n "${RUSTDECK_PIN:-}" ]; then set -- -k --pinnedpubkey "$RUSTDECK_PIN"; fi
    out=$(printf 'header = "Authorization: Bearer %s"\n' "$bearer" |
        curl -sS -m 10 -K - "$@" -o /dev/null -w '%{http_code}' \
            -H 'Content-Type: application/json' --data-binary "@$body" \
            "${RUSTDECK_URL%/}/api/v1/tiles/$tile/state" 2>&1)
    rc=$?
    rm -f "$body"
    if [ $rc -ne 0 ] || [ "$out" != 204 ]; then
        case "$out" in
            401) why="token rejected" ;;
            403) why="token scope doesn't cover $tile, or this machine isn't on the deck's allow list" ;;
            409) why="a built-in source on the deck feeds $tile" ;;
            429) why="pushing too often" ;;
            *) why="$out" ;;
        esac
        echo "vllm: $tile: $why" >&2
        return 1
    fi
}

# Seconds since boot, to the hundredth (Linux), else whole seconds.
now() { cut -d' ' -f1 /proc/uptime 2>/dev/null || date +%s; }

# One reading: "time generated prompt running waiting kv% model", every
# engine and model summed (the model is the first one's name).
read_vllm() {
    t=$(now)
    m=$(curl -sS -m 5 "${server%/}/metrics" 2>&1) || { echo "vllm: can't read $server/metrics: $m" >&2; return 1; }
    printf '%s\n' "$m" | awk -v t="$t" '
        /^#/ { next }
        { split($1, a, "{"); n = a[1]; v = $NF + 0 }
        model == "" && match($0, /model_name="[^"]*"/) { model = substr($0, RSTART + 12, RLENGTH - 13) }
        n == "vllm:generation_tokens_total" { gen += v; seen = 1 }
        n == "vllm:prompt_tokens_total" { prompt += v }
        n == "vllm:num_requests_running" { run += v }
        n == "vllm:num_requests_waiting" { wait += v }
        n == "vllm:kv_cache_usage_perc" || n == "vllm:gpu_cache_usage_perc" { if (v > kv) kv = v }
        END {
            if (!seen) exit 1
            gsub(/[^A-Za-z0-9._\/:-]/, "_", model)
            printf "%s %.0f %.0f %.0f %.0f %.1f %s\n", t, gen, prompt, run, wait, kv * 100, (model == "" ? "-" : model)
        }' || { echo "vllm: $server/metrics has no vLLM token counters" >&2; return 1; }
}

# Push the rates between two readings ($1, $2).
report() {
    set -- $1 $2
    # $1..$7 the earlier reading, $8..$14 the later.
    body=$(awk -v t0="$1" -v g0="$2" -v p0="$3" -v t1="$8" -v g1="$9" -v p1="${10}" \
        -v run="${11}" -v wait="${12}" -v kv="${13}" -v model="${14}" -v title="$(esc "$title")" 'BEGIN {
        dt = t1 - t0; if (dt <= 0) dt = 1
        # A counter that went down: the server restarted.
        g = (g1 >= g0) ? (g1 - g0) / dt : 0
        p = (p1 >= p0) ? (p1 - p0) / dt : 0
        gs = (g >= 100) ? sprintf("%.0f", g) : sprintf("%.1f", g)
        printf "{\"title\":\"%s\",\"value\":%s,", title, gs
        printf "\"lines\":[{\"text\":\"%s tok/s\"},{\"text\":\"%d running, %d waiting\"}],", gs, run, wait
        printf "\"progress\":%.2f,", kv / 100
        printf "\"fields\":{\"tok_s\":%s,\"prompt_tok_s\":%.0f,\"running\":%d,\"waiting\":%d,\"kv_cache\":%s,\"percent\":%s,\"model\":\"%s\"}}", gs, p, run, wait, kv, kv, model
    }')
    push "$body"
}

prev=$(read_vllm) || exit 1
if [ "$loop" -gt 0 ] 2>/dev/null; then
    sleep "$loop"
    while :; do
        if cur=$(read_vllm); then
            report "$prev" "$cur"
            prev=$cur
        fi
        sleep "$loop"
    done
fi
sleep "$sample"
cur=$(read_vllm) || exit 1
report "$prev" "$cur"
