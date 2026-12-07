<#
.SYNOPSIS
rustdeck sysmon: push this Windows machine's CPU, memory and disk use to a
rustdeck deck, as the same values the deck's built-in CPU/memory/disk sources
show (fields percent, used, total, free, detail, used_gb, ...), so the same looks and
rules style them. Run it from Task Scheduler; see README.md.

.EXAMPLE
.\sysmon.ps1 -Url http://192.0.2.10:20520 -TokenFile $env:USERPROFILE\.rustdeck-sysmon.token

.EXAMPLE
.\sysmon.ps1 -Print -Disks C:,D:
#>
param(
    # The deck's LAN API, e.g. http://192.0.2.10:20520.
    [string]$Url = $env:RUSTDECK_URL,
    # A file holding the token (keep it readable by you only).
    [string]$TokenFile = $env:RUSTDECK_TOKEN_FILE,
    # Or the token itself.
    [string]$Token = $env:RUSTDECK_TOKEN,
    # Tile id prefix. Default: sys.<computer name, lowercase>.
    [string]$Prefix = '',
    # Drives to report. The first is <prefix>.disk, the others <prefix>.disk-<letter>.
    [string[]]$Disks = @('C:'),
    # Put this before the titles ("nas" -> "nas CPU").
    [string]$Name = '',
    # Print each tile id and JSON body instead of pushing.
    [switch]$Print,
    # Keep running, pushing every this many seconds (0: once).
    [int]$Every = 0
)

$ErrorActionPreference = 'Stop'
# Numbers in JSON and in "9.8 GB" always use a dot, whatever the locale.
$inv = [Globalization.CultureInfo]::InvariantCulture

if (-not $Prefix) {
    $h = ($env:COMPUTERNAME).ToLowerInvariant() -replace '[^a-z0-9_-]', '-'
    $Prefix = "sys.$h"
}
if (-not $Print) {
    if (-not $Url) { throw 'set -Url (or RUSTDECK_URL), e.g. http://192.0.2.10:20520' }
    if ($TokenFile) { $Token = (Get-Content -Raw -LiteralPath $TokenFile).Trim() }
    if (-not $Token) { throw 'set -TokenFile (or RUSTDECK_TOKEN_FILE) or -Token' }
}

function Title([string]$t) { if ($Name) { "$Name $t" } else { $t } }

# Bytes as the daemon writes them: decimal units, one decimal under 100.
function Human([double]$n) {
    if ($n -ge 1e12) { $v = $n / 1e12; $u = 'TB' }
    elseif ($n -ge 1e9) { $v = $n / 1e9; $u = 'GB' }
    else { $v = $n / 1e6; $u = 'MB' }
    if ($v -ge 100) { $v.ToString('0', $inv) + " $u" } else { $v.ToString('0.0', $inv) + " $u" }
}

# Bytes as a number of GB (3 decimals): the built-in sources' *_gb fields.
function Gbn([double]$n) { [math]::Round($n / 1e9, 3) }

function Push([string]$suffix, [hashtable]$state) {
    $id = "$Prefix.$suffix"
    $json = $state | ConvertTo-Json -Depth 4 -Compress
    # Write-Host: function output would end up in the return value.
    if ($Print) { Write-Host "$id $json"; return $true }
    try {
        $uri = "$($Url.TrimEnd('/'))/api/v1/tiles/$id/state"
        $body = [Text.Encoding]::UTF8.GetBytes($json)
        Invoke-RestMethod -Method Post -Uri $uri -Body $body -TimeoutSec 10 `
            -ContentType 'application/json' -Headers @{ Authorization = "Bearer $Token" } | Out-Null
        return $true
    } catch {
        $code = $null
        if ($_.Exception.Response) { $code = [int]$_.Exception.Response.StatusCode }
        $why = switch ($code) {
            401 { 'token rejected' }
            403 { "token scope doesn't cover $id, or this machine isn't on the deck's allow list" }
            409 { "a built-in source on the deck feeds $id" }
            429 { 'pushing too often' }
            default { $_.Exception.Message }
        }
        Write-Error "sysmon: ${id}: $why" -ErrorAction Continue
        return $false
    }
}

function Once {
    $ok = $true
    # CPU: the performance class isn't localised, unlike counter paths.
    $cpu = [math]::Round([double](Get-CimInstance Win32_PerfFormattedData_PerfOS_Processor -Filter "Name='_Total'").PercentProcessorTime)
    $cpu = [math]::Min([double]100, [math]::Max([double]0, $cpu))
    $ok = (Push 'cpu' @{
        title = (Title 'CPU'); value = $cpu; lines = @(@{ text = "$cpu%" })
        progress = $cpu / 100; fields = @{ percent = $cpu }
    }) -and $ok

    $os = Get-CimInstance Win32_OperatingSystem
    $total = [double]$os.TotalVisibleMemorySize * 1024
    $free = [double]$os.FreePhysicalMemory * 1024
    $used = $total - $free
    $pct = [math]::Round(100 * $used / [math]::Max([double]1, $total))
    $u = Human $used; $t = Human $total
    $ok = (Push 'mem' @{
        title = (Title 'RAM'); value = $pct; lines = @(@{ text = "$pct%" }, @{ text = "$u of $t" })
        progress = $pct / 100
        fields = @{ percent = $pct; used = $u; total = $t; free = (Human $free); detail = "$u of $t"
            used_gb = (Gbn $used); total_gb = (Gbn $total); free_gb = (Gbn $free) }
    }) -and $ok

    $first = $true
    foreach ($d in $Disks) {
        $letter = $d.TrimEnd('\').TrimEnd(':').ToUpperInvariant()
        $disk = Get-CimInstance Win32_LogicalDisk -Filter "DeviceID='${letter}:'"
        if (-not $disk -or -not $disk.Size) {
            Write-Error "sysmon: can't read drive ${letter}:" -ErrorAction Continue
            $ok = $false
            continue
        }
        $total = [double]$disk.Size; $free = [double]$disk.FreeSpace
        $fp = [math]::Round(100 * $free / $total)
        $up = [math]::Round(100 - 100 * $free / $total)
        $fh = Human $free; $th = Human $total
        if ($first) { $suffix = 'disk'; $label = 'Disk' } else { $suffix = "disk-$($letter.ToLowerInvariant())"; $label = "${letter}:" }
        $first = $false
        $ok = (Push $suffix @{
            title = (Title $label); value = $fp
            lines = @(@{ text = "$fh free" }, @{ text = "$fp% free" }); progress = $up / 100
            fields = @{
                free = $fh; total = $th; used = (Human ($total - $free))
                free_percent = $fp; used_percent = $up; percent = $up; detail = "$fh of $th"
                free_gb = (Gbn $free); total_gb = (Gbn $total); used_gb = (Gbn ($total - $free))
            }
        }) -and $ok
    }
    return $ok
}

if ($Every -gt 0) {
    while ($true) {
        # One failed reading (a CIM hiccup) mustn't end the loop.
        try { Once | Out-Null } catch { Write-Error "sysmon: $_" -ErrorAction Continue }
        Start-Sleep -Seconds $Every
    }
}
if (-not (Once)) { exit 1 }
