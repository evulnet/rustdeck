# vLLM → rustdeck

`vllm.sh` pushes a [vLLM](https://github.com/vllm-project/vllm) server's
throughput to a rustdeck deck, read from vLLM's Prometheus `/metrics`. It
needs `sh`, `awk` and `curl`, and runs anywhere that can reach the server: on
it, or beside the deck.

One tile (default id `vllm.<short hostname>`), with:

| Field | What |
|---|---|
| `tok_s` | generated tokens per second (also the tile's `value`) |
| `prompt_tok_s` | prompt tokens per second (prefill) |
| `running`, `waiting` | requests being served, and queued |
| `kv_cache`, `percent` | KV-cache use, % (also the tile's bar) |
| `model` | the served model's name |

The text lines are `36.4 tok/s` and `1 running, 0 waiting`. Rates are over the
time between two readings: with `--loop 2`, the last 2 s. Engines and models
are summed. A counter that goes down (the server restarted) counts as 0 for
that reading.

`llm.toml` is a look for it: tokens per second big, over a graph of the last 30
readings. Copy it into the deck's looks folder (Windows:
`%APPDATA%\rustdeck\looks`, Linux: `~/.config/rustdeck/looks`) and restart
rustdeck, or recreate it in the GUI's Looks tab. The built-in **big-number**
look works too: it shows the `value`.

## Set it up

1. On the deck's machine, make a token (shown once):

   ```sh
   streamdeck-cli token create --label vllm --scope 'vllm.*'
   ```

   The deck's LAN API must accept the machine that runs the script
   (`streamdeck-cli lan`).

2. Where it'll run, keep the token in a file only you can read, and try it:

   ```sh
   install -d -m 700 ~/.config/rustdeck
   printf '%s\n' 'sd1_…' > ~/.config/rustdeck/vllm.token && chmod 600 ~/.config/rustdeck/vllm.token
   VLLM_URL=http://localhost:8000 ./vllm.sh --print
   ```

3. Put the tile on a key: in the GUI, a *Live* key with the tile id, and the
   `llm` (or big-number) look.

4. Keep it running as a systemd user service:
   `~/.config/systemd/user/rustdeck-vllm.service`

   ```ini
   [Unit]
   Description=Push vLLM throughput to rustdeck
   After=network-online.target

   [Service]
   Environment=RUSTDECK_URL=http://192.0.2.10:20520
   Environment=RUSTDECK_TOKEN_FILE=%h/.config/rustdeck/vllm.token
   Environment=VLLM_URL=http://localhost:8000
   ExecStart=/bin/sh %h/.local/share/rustdeck/vllm.sh --loop 2
   Restart=always
   RestartSec=10

   [Install]
   WantedBy=default.target
   ```

   ```sh
   systemctl --user daemon-reload && systemctl --user enable --now rustdeck-vllm
   loginctl enable-linger "$USER"   # keep it running while you're logged out
   ```

## Options

`vllm.sh --help` lists them: `VLLM_URL`, `VLLM_TILE` (the tile id), `VLLM_TITLE`
(default `LLM`), `VLLM_SAMPLE` (seconds between a single run's two readings),
`RUSTDECK_PIN`, `--print` and `--loop SECONDS`. If vLLM can't be read, it says
so and pushes nothing, so the key goes grey once its tile is stale.

For a DGX Spark, run it with [gpu.sh](../gpu/README.md) to also show the GPU's
load and its share of the unified memory.
