# Local Models

Use Settings → **Local Models** to find a coding model, check whether it fits
your hardware and connect it to the **Local** provider in the composer.

## Connect a runtime

| Runtime | Setup |
| --- | --- |
| Ollama on this computer | Install Ollama and start its server. The built-in host uses `http://127.0.0.1:11434`. |
| MLX on this Mac | On Apple Silicon, install MLX LM so PandaCode can run `mlx_lm.server` or `python3 -m mlx_lm.server`. Loading a downloaded model starts a managed server at the built-in loopback endpoint, `http://127.0.0.1:8080` by default. |
| Ollama, MLX or OpenAI-compatible server on another computer | Make the server reachable from your local network. In **Local & LAN Endpoints**, above the catalog, choose **Connect LAN computer** and select the runtime. Enter a private IP such as `192.168.1.42` or a hostname such as `mac-studio.local`. PandaCode fills in port `11434` for Ollama, `8080` for MLX or `8000` for OpenAI-compatible servers when you enter just an address. You can also provide the full URL. Enter an API key if the server needs one, then test and save the connection. |

Choose **Use** on an installed model to set the default for the Local provider,
or choose a model in the composer. If a LAN host is unreachable, check the
server's bind address, port and firewall, then test it again. For a `.local`
name that fails to resolve, try the server's private IP.

## Choose and manage a model

The bundled catalog includes curated coding models and shows models discovered
on your configured hosts. Search or filter by runtime, host or tag. Sort by
**Popular**, **Trending**, **Fastest for this system**, **Smallest download** or
**Largest context**. Use **Show 40 more** to see the next set of matching models.
Click **Refresh MLX trending** to opt in to a live query
for public `mlx-community` model metadata on Hugging Face. The catalog uses
trending scores and download counts for matching entries and reports gaps in
refresh coverage. **Popular** uses live download counts when available.

Use **Install** to download an offered package and **Cancel** to stop an active
download. The Install row shows any required setup, such as enabling a built-in
host, installing `mlx-lm` or starting Ollama. Catalog rows stay visible when a
built-in host is disabled. Ollama shows install offers for the selected
destination based on that host's inventory. Filtering to a specific Ollama
host sets it as the destination. **Chat only** identifies catalog
models without tool calling. **Load** puts an installed model into memory,
**Unload** releases it, and **Remove** deletes the installed copy after confirmation. Ollama supports
these actions through its server, including for configured LAN Ollama hosts.
PandaCode blocks **Load** and **Unload** for Ollama Cloud models so those
actions stay local. PandaCode manages MLX downloads and load state on the
built-in MLX host. Complete snapshots already in your Hugging Face Hub cache
appear as installed with unverified cache status. Starting a conversation
with one asks for explicit approval. PandaCode verifies its own installs
against their manifests and excludes partial installs from the installed list.
Manage other MLX or OpenAI-compatible models on the server that hosts them.

The compatibility engine rates local models **Great**, **Good**, **Tight** or
**Incompatible**. A remote host that has not reported its hardware capacity
shows **Unknown fit**. The engine checks Apple Silicon support for local MLX and compares
model size and runtime memory needs with system RAM, unified memory or reported
VRAM, available memory and memory pressure. When GPU VRAM is undetected,
a **Tight** rating based on system RAM still allows installation.

For LAN hosts, enter optional system RAM, GPU VRAM and memory bandwidth.
Adding dedicated VRAM lets the estimate account for model layers that must run
from slower system RAM. Estimated generation speed appears when bandwidth and
model size are known. Hosts without reported memory show **Unknown fit**.

The first response byte has a prefill budget of three minutes plus one second
per 200 request characters. Once streaming starts, 90 seconds without generation
or reported prefill progress ends the round. The turn deadline is 15 minutes.

## Watch performance

In **System & Telemetry**, **Show HUD in header** controls the compact workspace
pill. **Pin Monitor** controls the separate always-on-top window. Either can be
visible on its own, or you can use both. Expand the popup to see live
generation speed and its sparkline, time to first token (TTFT), prompt
evaluation speed and context window fill. The monitor also shows this
computer's RAM or unified memory use, memory pressure and when each host was
last checked. **Refresh** checks enabled local and LAN hosts and reports when
a check is incomplete. Use
**Unload** where the runtime supports it. Models managed by another server are
labeled **Managed on host**. Estimated generation rates carry an **est.** label.
The monitor shows **Sampling…** until a generation rate is available, and
**Stalled** with **0.0 tok/s** when a stream stalls. An idle monitor marks the
previous turn's retained speed with **Last**. When the server's context window
is unknown, the monitor shows the token count and labels the limit unknown.

## Network, privacy and workspace access

- Startup and thread restore read the saved model catalog and inventory from
  cache. The monitor, including a restored pinned window, reads local hardware
  and cached host state. Opening Local Models settings checks enabled loopback
  endpoints. LAN probes happen only when you take a host or model action in
  Settings, send a prompt to a model on that host, or click **Refresh** in the
  header HUD or pinned monitor. **Refresh** contacts enabled local and LAN
  hosts. **Unload** contacts the configured host that serves the model when
  unloading uses the host's API.
- **Install** asks the selected Ollama server to pull from the Ollama registry,
  or downloads the selected MLX files from Hugging Face. **Refresh MLX trending**
  is an opt-in live query to the Hugging Face API for public `mlx-community`
  model metadata, including trending scores and download counts.
- Host scope is shown as **Local**, **LAN** or **External**. These destinations
  include public model servers you explicitly configure. The selected server
  receives the inference prompt, relevant conversation context and tool results,
  and any API key you configured for that server.
  Ollama models reported with `remote_host` are marked **External** and
  **Ollama Cloud** because Ollama forwards inference to a remote server.
  PandaCode prompts for explicit confirmation before sending conversation
  content to a newly detected Ollama Cloud model.
  External hosts require HTTPS when using an API key. Plain HTTP sends data
  without encryption and is available on loopback and trusted LAN hosts.
- Native endpoint validation blocks cloud metadata addresses, checks that DNS
  results match the configured network scope and connects to the validated
  addresses without redirects or proxies. Saved API keys live in PandaCode's
  native `secret_store`. The host list exposes only whether a key is saved.
- The Local provider runs its workspace tools in PandaCode. File tools reject
  paths outside the workspace. Permission modes control write and shell
  approval. Shell commands require a network-disabled sandbox with workspace
  writes on macOS or Linux (Bubblewrap on Linux). If the sandbox is unavailable,
  shell execution fails. PandaCode rejects hidden Unicode in commands, Run
  Scripts and protected script changes, and renders it visibly in approval previews.

## Implementation reference

- `src-tauri/src/local_models/` contains the catalog (`catalog.json`,
  `catalog.rs`), compatibility checks (`hardware.rs`), endpoint validation and
  inventory (`hosts.rs`), model lifecycle (`installer.rs`, `mlx_runtime.rs`),
  and the `local` provider loop and workspace tools (`runner.rs`, `tools.rs`).
  Ollama uses its native API. MLX and OpenAI-compatible hosts use `/v1/models`
  for discovery and `/v1/chat/completions` for generation.
- `src/local-models-*.ts` calls `local_models_overview`,
  `local_models_refresh_catalog`, `local_models_test_host`,
  `local_models_save_host` and `local_models_delete_host`. Model controls use
  `local_models_install`, `local_models_cancel_install`, `local_models_remove`,
  `local_models_load`, `local_models_unload` and `local_models_set_default`.
- `monitor_window.rs` serves `local_monitor_snapshot` and `local_monitor_refresh`
  and emits `local-monitor-changed`. The UI in `src/local-monitor-*.ts` and
  `local-monitor.html` shares rendering between the header and the floating
  window. Preferences and window position live in `local-monitor.json`.
