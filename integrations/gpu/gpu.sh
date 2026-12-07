#!/bin/sh
# rustdeck gpu: push an NVIDIA machine's GPU load and GPU memory to a rustdeck
# deck, as the same values the deck's built-in GPU and GPU-memory sources show
# (fields percent, used, total, free, detail, name, used_gb, …), so the same
# looks (meter, graph) and rules style them. Needs sh, awk, curl and
# nvidia-smi.
#
#   RUSTDECK_URL=http://192.0.2.10:20520 RUSTDECK_TOKEN_FILE=~/.config/rustdeck/gpu.token \
#     ./gpu.sh --loop 2
#
# Boards whose GPU shares the system's memory (DGX Spark / GB10, Jetson) report
# no memory of their own: there "GPU memory" is what the GPU's processes hold,
# out of the machine's memory.
#
# Settings (environment):
#   RUSTDECK_URL         the deck's LAN API, e.g. http://192.0.2.10:20520 (required)
#   RUSTDECK_TOKEN_FILE  a file holding the token (preferred: keep it mode 600)
#   RUSTDECK_TOKEN       or the token itself
#   RUSTDECK_PIN         with an https:// URL and the deck's self-signed
#                        certificate: its pin (sha256//…, from `streamdeck-cli lan`)
#   GPU_PREFIX           tile id prefix (default: gpu.<short hostname>); tiles are
#                        <prefix>.gpu and <prefix>.vram, then .gpu-1, .vram-1, …
#                        for a second card
#   GPU_NAME             put this before the titles ("spark" → "spark GPU")
# Options:
#   --print              print each tile id and JSON body instead of pushing
#   --loop SECONDS       keep running, pushing every SECONDS (default: once)
#
# Exit status: 0 if every push worked, 1 if one failed (the error is printed).
set -u

print=0
loop=0
while [ $# -gt 0 ]; do
    case "$1" in
        --print) print=1 ;;
        --loop) shift; loop="${1:-}" ;;
        -h|--help) sed -n '2,28p' "$0"; exit 0 ;;
        *) echo "gpu: unknown option $1 (try --help)" >&2; exit 2 ;;
    esac
    shift
done
case "$loop" in
    ''|*[!0-9]*) echo "gpu: --loop wants whole seconds" >&2; exit 2 ;;
esac
command -v nvidia-smi > /dev/null || { echo "gpu: nvidia-smi not found" >&2; exit 2; }

host=$(hostname 2>/dev/null || cat /proc/sys/kernel/hostname)
host=$(printf '%s' "${host%%.*}" | tr 'A-Z' 'a-z' | tr -c 'a-z0-9_-' '-')
prefix="${GPU_PREFIX:-gpu.$host}"
name="${GPU_NAME:-}"
title() { if [ -n "$name" ]; then printf '%s %s' "$name" "$1"; else printf '%s' "$1"; fi; }

if [ "$print" = 0 ]; then
    : "${RUSTDECK_URL:?set RUSTDECK_URL, e.g. http://192.0.2.10:20520}"
    bearer="${RUSTDECK_TOKEN:-}"
    if [ -n "${RUSTDECK_TOKEN_FILE:-}" ]; then
        bearer=$(tr -d ' \r\n' < "$RUSTDECK_TOKEN_FILE") || exit 1
    fi
    [ -n "$bearer" ] || { echo "gpu: set RUSTDECK_TOKEN_FILE or RUSTDECK_TOKEN" >&2; exit 2; }
fi

# JSON-escape a string (backslash and double quote; the rest is plain text).
esc() { printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'; }

# Push (or print) one tile's state. $1: tile id suffix, $2: JSON body.
push() {
    id="$prefix.$1"
    if [ "$print" = 1 ]; then
        printf '%s %s\n' "$id" "$2"
        return 0
    fi
    body=$(mktemp) || return 1
    printf '%s' "$2" > "$body"
    # The token goes in through stdin (curl -K -), not the command line,
    # so other users can't read it in the process list.
    set --
    if [ -n "${RUSTDECK_PIN:-}" ]; then set -- -k --pinnedpubkey "$RUSTDECK_PIN"; fi
    out=$(printf 'header = "Authorization: Bearer %s"\n' "$bearer" |
        curl -sS -m 10 -K - "$@" -o /dev/null -w '%{http_code}' \
            -H 'Content-Type: application/json' --data-binary "@$body" \
            "${RUSTDECK_URL%/}/api/v1/tiles/$id/state" 2>&1)
    rc=$?
    rm -f "$body"
    if [ $rc -ne 0 ] || [ "$out" != 204 ]; then
        case "$out" in
            401) why="token rejected" ;;
            403) why="token scope doesn't cover $id, or this machine isn't on the deck's allow list" ;;
            409) why="a built-in source on the deck feeds $id" ;;
            429) why="pushing too often" ;;
            *) why="$out" ;;
        esac
        echo "gpu: $id: $why" >&2
        return 1
    fi
}

# The machine's memory in bytes, for boards whose GPU shares it.
mem_total() { awk '/^MemTotal:/ { printf "%.0f", $2 * 1024; exit }' /proc/meminfo; }

once() {
    cards=$(nvidia-smi --query-gpu=uuid,utilization.gpu,memory.used,memory.total,name \
        --format=csv,noheader,nounits 2>&1) || { echo "gpu: nvidia-smi: $cards" >&2; return 1; }
    apps=$(nvidia-smi --query-compute-apps=gpu_uuid,used_memory --format=csv,noheader,nounits 2>/dev/null)
    # The loop runs in a subshell (a pipe): it exits with whether all worked.
    printf '%s\n' "$cards" | {
    i=0 failed=0
    while IFS=, read -r uuid busy used total gname; do
        uuid=$(echo $uuid) busy=$(echo $busy) used=$(echo $used) total=$(echo $total) gname=$(echo $gname)
        if [ $i = 0 ]; then sfx=; else sfx="-$i"; fi
        i=$((i + 1))
        case "$busy" in ''|*[!0-9.]*) busy= ;; esac
        if [ -n "$busy" ]; then
            p=$(awk -v b="$busy" 'BEGIN { if (b > 100) b = 100; printf "%.0f", b }')
            push "gpu$sfx" "{\"title\":\"$(esc "$(title GPU)")\",\"value\":$p,\"lines\":[{\"text\":\"$p%\"}],\"progress\":$(awk -v p="$p" 'BEGIN{printf "%.2f", p/100}'),\"fields\":{\"percent\":$p,\"name\":\"$(esc "$gname")\"}}" || failed=1
        else
            echo "gpu: $gname reports no load" >&2
            failed=1
        fi
        # Memory in bytes. No figure of its own: the GPU's processes, of the
        # machine's memory.
        case "$used$total" in
            *[!0-9.]*|'')
                used=$(printf '%s\n' "$apps" | awk -F', *' -v u="$uuid" '$1 == u && $2 ~ /^[0-9]+$/ { s += $2 } END { printf "%.0f", s * 1048576 }')
                total=$(mem_total) ;;
            *)
                used=$(awk -v n="$used" 'BEGIN { printf "%.0f", n * 1048576 }')
                total=$(awk -v n="$total" 'BEGIN { printf "%.0f", n * 1048576 }') ;;
        esac
        # The daemon's VRAM text: binary units; the size rounded up to a whole
        # GB when within 5 % under it (what the box says), and the memory in use
        # as precise as the size.
        set -- $(awk -v u="$used" -v t="$total" '
            function gib(n,  v, unit) {
                if (n >= 1073741824) { v = n / 1073741824; unit = "GB" } else { v = n / 1048576; unit = "MB" }
                return (v >= 100) ? sprintf("%.0f_%s", v, unit) : sprintf("%.1f_%s", v, unit)
            }
            BEGIN {
                g = t / 1073741824; w = int(g); if (w < g) w++
                if (w >= 1 && (w - g) / w <= 0.05) { size = sprintf("%d_GB", w); whole = 1 } else { size = gib(t); whole = 0 }
                ug = u / 1073741824
                used = (whole && ug >= 1) ? sprintf("%.0f_GB", ug) : gib(u)
                f = t - u; if (f < 0) f = 0
                p = t > 0 ? 100 * u / t : 0; if (p > 100) p = 100
                printf "%.0f %s %s %s %.3f %.3f %.3f", p, used, size, gib(f), u / 1073741824, t / 1073741824, f / 1073741824
            }')
        p=$1 ut=$(echo "$2" | tr _ ' ') st=$(echo "$3" | tr _ ' ') ft=$(echo "$4" | tr _ ' ')
        push "vram$sfx" "{\"title\":\"$(esc "$(title VRAM)")\",\"value\":$p,\"lines\":[{\"text\":\"$p%\"},{\"text\":\"$ut of $st\"}],\"progress\":$(awk -v p="$p" 'BEGIN{printf "%.2f", p/100}'),\"fields\":{\"percent\":$p,\"used\":\"$ut\",\"total\":\"$st\",\"free\":\"$ft\",\"detail\":\"$ut of $st\",\"name\":\"$(esc "$gname")\",\"used_gb\":$5,\"total_gb\":$6,\"free_gb\":$7}}" || failed=1
    done
    exit $failed
    }
}

if [ "$loop" -gt 0 ] 2>/dev/null; then
    while :; do once; sleep "$loop"; done
fi
once
