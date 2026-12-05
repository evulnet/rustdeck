# Stream Deck XL and Mini: protocol notes (our own)

The MK.2 is covered in [protocol-mk2.md](protocol-mk2.md), checked on hardware.
**Nothing on this page has run on a real XL or Mini yet.** The facts come from
the MIT-licensed
[python-elgato-streamdeck](https://github.com/abcminiuser/python-elgato-streamdeck)
(its `ProductIDs.py`, `StreamDeckXL.py`, `StreamDeckMini.py` and
`PILHelper.py`), read on 2026-12-05 and written up here in our own words. No
code was copied. The daemon prints a warning when one of these models connects.
Once someone runs `STREAMDECK_HW_TEST=1 cargo test -p sd-hw` on one, mark it
verified in `Kind::verified_on_hardware` and in this file.

The code: `crates/sd-hw/src/kind.rs` (ids, geometry), `codec.rs` (reports),
`crates/sd-render/src/device.rs` (orientation, BMP).

## Product ids (VID `0fd9`)

| Model | PIDs | Keys | Layout | Key px | Image |
|---|---|---|---|---|---|
| MK.2 | `0080`, `00a5` (ours), `00b9` | 15 | 5 × 3 | 72 | JPEG, rotated 180° |
| XL | `006c`, `008f`, `00ba` | 32 | 8 × 4 | 96 | JPEG, rotated 180° |
| Mini | `0063`, `0090`, `00b3`, `00b8` | 6 | 3 × 2 | 80 | BMP, transposed |

Detection uses the PID table first, then the product string ("Stream Deck
XL", "Stream Deck Mini") for revisions we haven't listed.

## XL: same protocol as the MK.2 ("gen 2")

Everything in protocol-mk2.md applies. Only the numbers change: 32 keys, so
the key-state input report counts 32 states after its 4-byte header, and
images are 96 × 96.

## Mini ("gen 1")

### Key images: output report `0x02`, 1024 bytes

```
[0] 0x02  [1] 0x01  [2] page index  [3] 0x00
[4] is_last (0/1)  [5] key + 1 (1-based!)  [6..16] zero
[16..1024] payload (≤ 1008 bytes), zero padded
```

There is no length field. The last page is just zero padded.

### Image format

An uncompressed 24-bit Windows BMP: a 54-byte header (BITMAPINFOHEADER,
BI_RGB), rows bottom-up, pixels B, G, R. 80 × 80 × 3 = 19 200 pixel bytes, so
19 254 bytes per key, or 20 pages.

Orientation: the reference rotates the image 90° counter-clockwise and then
flips it top to bottom. Together that is a transpose (the output pixel at
(x, y) is the input pixel at (y, x)).

### Feature reports, 17 bytes

| Purpose | Bytes |
|---|---|
| Brightness | `05 55 aa d1 01 <percent>` |
| Reset to logo | `0b 63` |
| Firmware string | get report `04`, ASCII from offset 5 |
| Serial string | get report `03`, ASCII from offset 5 (32-byte report except PID `0063`) |

### Key-state input report

`[0] 0x01`, then one byte per key (non-zero = pressed). No count header.

## Not covered

Stream Deck Original (v1/v2), Pedal, Plus and Neo are not supported. Their
image formats, key numbering or input reports differ again (the original v1
numbers keys right to left, for example). Add each one with notes here and a
`Kind` variant.
