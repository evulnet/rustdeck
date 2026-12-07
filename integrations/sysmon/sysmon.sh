#!/bin/sh
# rustdeck sysmon: push this Linux machine's CPU, memory and disk use to a
# rustdeck deck, as the same values the deck's built-in CPU/memory/disk
# sources show (fields percent, used, total, free, detail, used_gb, …), so the same
# looks and rules style them. Run it from cron or a systemd timer; see
# README.md. Needs only sh, awk, df and curl.
#
#   RUSTDECK_URL=http://192.0.2.10:20520 RUSTDECK_TOKEN_FILE=~/.config/rustdeck-sysmon.token \
#     ./sysmon.sh
#
# Settings (environment):
#   RUSTDECK_URL         the deck's LAN API, e.g. http://192.0.2.10:20520 (required)
#   RUSTDECK_TOKEN_FILE  a file holding the token (preferred: keep it mode 600)
#   RUSTDECK_TOKEN       or the token itself
#   RUSTDECK_PIN         with an https:// URL and the deck's self-signed
#                        certificate: its pin (sha256//…, from
#                        `streamdeck-cli lan`); curl checks the key against it
#   SYSMON_PREFIX        tile id prefix (default: sys.<short hostname>)
#   SYSMON_DISKS         paths whose disks to report (default: "/"); the first
#                        is <prefix>.disk, the others <prefix>.disk-<name>
#   SYSMON_NAME          put this before the titles ("nas" → "nas CPU")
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
        -h|--help) sed -n '2,25p' "$0"; exit 0 ;;
        *) echo "sysmon: unknown option $1 (try --help)" >&2; exit 2 ;;
    esac
    shift
done
case "$loop" in
    ''|*[!0-9]*) echo "sysmon: --loop wants whole seconds" >&2; exit 2 ;;
esac

host=$(hostname 2>/dev/null || cat /proc/sys/kernel/hostname)
host=$(printf '%s' "${host%%.*}" | tr 'A-Z' 'a-z' | tr -c 'a-z0-9_-' '-')
prefix="${SYSMON_PREFIX:-sys.$host}"
disks="${SYSMON_DISKS:-/}"
name="${SYSMON_NAME:-}"
title() { if [ -n "$name" ]; then printf '%s %s' "$name" "$1"; else printf '%s' "$1"; fi; }

if [ "$print" = 0 ]; then
    : "${RUSTDECK_URL:?set RUSTDECK_URL, e.g. http://192.0.2.10:20520}"
    bearer="${RUSTDECK_TOKEN:-}"
    if [ -n "${RUSTDECK_TOKEN_FILE:-}" ]; then
        bearer=$(tr -d ' \r\n' < "$RUSTDECK_TOKEN_FILE") || exit 1
    fi
    [ -n "$bearer" ] || { echo "sysmon: set RUSTDECK_TOKEN_FILE or RUSTDECK_TOKEN" >&2; exit 2; }
fi

# JSON-escape a string (backslash and double quote; the rest is plain text).
esc() { printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'; }

# Bytes as the daemon writes them: decimal units, one decimal under 100.
human() {
    awk -v n="$1" 'BEGIN {
        if (n >= 1e12) { v = n / 1e12; u = "TB" } else if (n >= 1e9) { v = n / 1e9; u = "GB" } else { v = n / 1e6; u = "MB" }
        if (v >= 100) printf "%.0f %s", v, u; else printf "%.1f %s", v, u
    }'
}

# Bytes ($1, less $2 if given) as a number of GB with 3 decimals: the
# built-in sources' used_gb / total_gb / free_gb.
gbn() {
    awk -v a="$1" -v b="${2:-0}" 'BEGIN { printf "%.3f", (a - b) / 1e9 }'
}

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
    # A self-signed certificate is checked by its pin instead of a CA.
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
        echo "sysmon: $id: $why" >&2
        return 1
    fi
}

cpu_times() { awk '/^cpu / { idle = $5 + $6; t = 0; for (i = 2; i <= NF; i++) t += $i; print t, idle; exit }' /proc/stat; }

once() {
    failed=0
    # CPU: busy share of two /proc/stat readings a second apart.
    a=$(cpu_times); sleep 1; b=$(cpu_times)
    cpu=$(printf '%s %s\n' "$a" "$b" | awk '{ dt = $3 - $1; di = $4 - $2; p = dt > 0 ? 100 * (dt - di) / dt : 0; if (p < 0) p = 0; if (p > 100) p = 100; printf "%.0f", p }')
    push cpu "{\"title\":\"$(esc "$(title CPU)")\",\"value\":$cpu,\"lines\":[{\"text\":\"$cpu%\"}],\"progress\":$(awk -v p="$cpu" 'BEGIN{printf "%.2f", p/100}'),\"fields\":{\"percent\":$cpu}}" || failed=1

    # Memory: in use = total - available.
    set -- $(awk '/^MemTotal:/ { t = $2 } /^MemAvailable:/ { a = $2 } END { printf "%.0f %.0f", t * 1024, (t - a) * 1024 }' /proc/meminfo)
    total=$1 used=$2
    pct=$(awk -v u="$used" -v t="$total" 'BEGIN { p = t > 0 ? 100 * u / t : 0; printf "%.0f", p }')
    u=$(human "$used") t=$(human "$total") f=$(human "$(awk -v u="$used" -v t="$total" 'BEGIN{printf "%.0f", t - u}')")
    push mem "{\"title\":\"$(esc "$(title RAM)")\",\"value\":$pct,\"lines\":[{\"text\":\"$pct%\"},{\"text\":\"$u of $t\"}],\"progress\":$(awk -v p="$pct" 'BEGIN{printf "%.2f", p/100}'),\"fields\":{\"percent\":$pct,\"used\":\"$u\",\"total\":\"$t\",\"free\":\"$f\",\"detail\":\"$u of $t\",\"used_gb\":$(gbn "$used"),\"total_gb\":$(gbn "$total"),\"free_gb\":$(gbn "$total" "$used")}}" || failed=1

    # Disks: free = what's available to users, as the built-in source reads it.
    first=1
    for path in $disks; do
        set -- $(df -P -k "$path" 2>/dev/null | awk 'NR == 2 { printf "%.0f %.0f", $2 * 1024, $4 * 1024 }')
        if [ $# -lt 2 ]; then
            echo "sysmon: can't read the disk holding $path" >&2
            failed=1
            continue
        fi
        total=$1 free=$2
        if [ $first = 1 ]; then suffix=disk; label=Disk; else
            n=$(printf '%s' "$path" | tr 'A-Z' 'a-z' | tr -c 'a-z0-9_-' '-' | sed 's/^-*//; s/-*$//')
            suffix="disk-${n:-root}"; label=$(basename "$path")
        fi
        first=0
        fp=$(awk -v f="$free" -v t="$total" 'BEGIN { p = t > 0 ? 100 * f / t : 0; printf "%.0f", p }')
        up=$(awk -v f="$free" -v t="$total" 'BEGIN { p = t > 0 ? 100 - 100 * f / t : 0; printf "%.0f", p }')
        fh=$(human "$free") th=$(human "$total") uh=$(human "$(awk -v f="$free" -v t="$total" 'BEGIN{printf "%.0f", t - f}')")
        push "$suffix" "{\"title\":\"$(esc "$(title "$label")")\",\"value\":$fp,\"lines\":[{\"text\":\"$fh free\"},{\"text\":\"$fp% free\"}],\"progress\":$(awk -v p="$up" 'BEGIN{printf "%.2f", p/100}'),\"fields\":{\"free\":\"$fh\",\"total\":\"$th\",\"used\":\"$uh\",\"free_percent\":$fp,\"used_percent\":$up,\"percent\":$up,\"detail\":\"$fh of $th\",\"free_gb\":$(gbn "$free"),\"total_gb\":$(gbn "$total"),\"used_gb\":$(gbn "$total" "$free")}}" || failed=1
    done
    return $failed
}

if [ "$loop" -gt 0 ] 2>/dev/null; then
    while :; do once; sleep "$loop"; done
fi
once
