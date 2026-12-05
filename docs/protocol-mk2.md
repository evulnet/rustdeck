# Stream Deck MK.2 — protocol notes (our own)

Written from Elgato's public HID documentation as remembered, then checked on
real hardware during the M0 spike (2026-12-04): MK.2 `0fd9:00a5`, firmware
`1.00.009`, Windows 11, inbox `HidUsb` driver, `async-hid` 0.5.3 Win32 backend.
No GPL code was consulted for these notes. Lines marked **verified** were proven
on that device; anything else is still unverified.

## Device

| Item | Value | Status |
|---|---|---|
| VID:PID | `0fd9:00a5`, product string "Stream Deck MK.2" | **verified** |
| HID top-level collection | usage page `0x000c`, usage `0x0001` (Consumer Control) | **verified** |
| Other MK.2 PIDs | `0x0080` (commonly documented), `0x00b9` | unverified |
| Keys | 15, 5 cols × 3 rows, index 0 top-left, row-major | **verified** |
| Key image | 72×72 JPEG, rotated 180° before encoding | **verified** |

Elgato's Facecam MK.2 shares VID `0fd9` (PID `0x0094`), so match on PID or
product string, never on VID alone.

## Reports (every buffer starts with its report id)

### Key images: output report `0x02`, 1024 bytes

```
[0] 0x02  [1] 0x07  [2] key  [3] is_last (0/1)
[4..6] payload length, u16 LE   [6..8] page index, u16 LE
[8..1024] payload (≤ 1016 bytes), zero padded
```
Accepted by the device: **verified**. All 15 keys (JPEGs of 1.3–4.1 KiB, 2–5
pages each) took 6.5 ms on Windows.

### Commands: feature report `0x03`, 32 bytes

- Brightness: `03 08 <percent 0..100>`, visibly dims and brightens: **verified**
- Reset to idle/logo: `03 02`, accepted: **verified**

### Strings: get-feature `0x05` (firmware), `0x06` (serial), 32 bytes. **verified**

```
05 0c 74 b7 0a cd 31 2e 30 30 2e 30 30 39 00 …   -> "1.00.009" at offset 6
06 0e <14 ASCII bytes> 00 …                     -> 14-char serial at offset 2
```
Byte 1 is a length: 0x0e = 14 = the serial's length, and 0x0c = 12 = 4 unknown
bytes plus the 8-char version string. The 4 bytes before the firmware string are
unknown (perhaps a checksum).

### Key state: input report `0x01`, up to 512 bytes

```
[0] 0x01  [1] 0x00  [2..4] key count u16 LE (15)  [4..19] one byte per key, 1 = pressed
```
Each report carries the full state of every key; transitions come from diffing
successive reports. **verified**: Nick pressed the corners and centre and the
spike logged Down/Up for keys 0, 4, 10, 14 and 7.

## Spike results (2026-12-04, Nick watching the deck)

- The orientation marker drawn top-left appears top-left, so the 180° rotation is right.
- The dot counts read 1…15 left to right, top to bottom, so key numbering is right.
- The brightness sweep (100 → 10 → 100) was visible.
- Key presses decoded correctly (see above).
- `STREAMDECK_HW_TEST=1 cargo test -p sd-hw` passes on Windows 11.
