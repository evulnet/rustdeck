# gpu → rustdeck

`gpu.sh` pushes an NVIDIA machine's GPU load and GPU memory to a rustdeck deck.
It sends the same values as the deck's built-in *GPU use* and *GPU memory use*
sources: `percent`, `name`, and for memory `used`, `total`, `free`, `detail`,
`used_gb`, `total_gb` and `free_gb`. So the same looks (meter, graph) and rules
work on a GPU in another machine. It needs `sh`, `awk`, `curl` and `nvidia-smi`.

Each card gives two tiles: `<prefix>.gpu` (load) and `<prefix>.vram` (memory).
A second card adds `.gpu-1` and `.vram-1`, and so on. The prefix defaults to
`gpu.<short hostname>`.

**Unified memory** (DGX Spark / GB10, Jetson): these GPUs share the machine's
memory, and `nvidia-smi` reports no memory of their own. There `.vram` is what
the GPU's processes hold (from `nvidia-smi --query-compute-apps`), out of the
machine's memory. A DGX Spark shows about `92 GB of 122 GB` while vLLM is loaded:
of its 128 GB, the system keeps about 6 GB back.

## Set it up

1. On the deck's machine, make a token for the GPU machine's tiles (it's shown
   once):

   ```sh
   streamdeck-cli token create --label gpu-box --scope 'gpu.*'
   ```

   The deck's LAN API must accept that machine: `streamdeck-cli lan` shows the
   listener and its allow list (by default it listens on this machine only).

2. On the GPU machine, keep the token in a file only you can read, and try it:

   ```sh
   install -d -m 700 ~/.config/rustdeck
   printf '%s\n' 'sd1_…' > ~/.config/rustdeck/gpu.token && chmod 600 ~/.config/rustdeck/gpu.token
   ./gpu.sh --print        # what it would push
   RUSTDECK_URL=http://192.0.2.10:20520 RUSTDECK_TOKEN_FILE=~/.config/rustdeck/gpu.token ./gpu.sh
   ```

3. Put the tiles on keys: in the GUI, select a key, set it to *Live*, type the
   tile id (`gpu.<host>.vram`), and pick the **meter** or **graph** look.

4. Keep it running, every 2 s, as a systemd user service:
   `~/.config/systemd/user/rustdeck-gpu.service`

   ```ini
   [Unit]
   Description=Push GPU load and memory to rustdeck
   After=network-online.target

   [Service]
   Environment=RUSTDECK_URL=http://192.0.2.10:20520
   Environment=RUSTDECK_TOKEN_FILE=%h/.config/rustdeck/gpu.token
   ExecStart=/bin/sh %h/.local/share/rustdeck/gpu.sh --loop 2
   Restart=always
   RestartSec=10

   [Install]
   WantedBy=default.target
   ```

   ```sh
   systemctl --user daemon-reload && systemctl --user enable --now rustdeck-gpu
   loginctl enable-linger "$USER"   # keep it running while you're logged out
   ```

## Options

`gpu.sh --help` lists them: `GPU_PREFIX` (tile id prefix), `GPU_NAME` (put
before the titles: `spark` → `spark GPU`), `RUSTDECK_PIN` (for the deck's
HTTPS with its self-signed certificate), `--print` and `--loop SECONDS`.
A failed push says why (token rejected, scope, allow list, rate limit) and the
script exits 1; with `--loop` it carries on and tries again next time.
