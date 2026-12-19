# Agent updates

Open **Settings → Agents → Agent updates → Check updates** to see the agents
PandaCode finds on this computer. PandaCode checks public release metadata in the
background every six hours and shows a popup when a newer version is available.
**Later** dismisses that release; a newer release can appear again.

Checking does not install anything. An installation starts only after choosing
**Update**. Finish running agents and Jev work, pause goals and teams, and close
terminals first. PandaCode checks the selected executable again before updating and
reads its version afterward. A successful updater exit alone does not mean that
the selected executable was updated.

**Manual update** means PandaCode cannot establish a supported update route for
that installation. Use its **Guide** link and the package manager or installer that
owns it. This includes custom wrappers, executables selected directly from a
version directory, and unrecognized package-manager installations. A network or
version-check failure appears as **Unavailable**, rather than **Up to date**.

Every agent PandaCode can start (`providers::PROVIDERS`) gets a row when it is
installed, including Pi, Oh My Pi, DeepSeek, Command Code, Cline, Kilo Code,
GitHub Copilot CLI and Muse Code. Agents with a supported route below check that
route's fixed release feed and show whether they are up to date or can update
with one click. Agents without a supported route show their installed version and
**Manual update**; PandaCode does not check a release feed for them.

Claude Code, GLM Coding Plan, and MiMo can use the same Claude installation. Update
that installation once. A relay configured to use a separate or pinned executable
still needs its own installation checked.

## Supported PandaCode routes

Every route also requires a recognized stable launcher or package-manager receipt.
The executable's name alone is insufficient.

| Installation | One-click updates |
| --- | --- |
| Recognized native Claude, Codex, Grok, OpenCode v1 or v2, Kimi Code, Antigravity CLI (`agy`), Pi managed install, or Hermes Agent git install | Official CLI updater. Codex requires version 0.154.0 or newer and a verified stable launcher pointing at its managed `current` release; Kimi Code requires 2.0.2 or newer. Pi requires a verified pi.dev `managed-install.json` marker; Hermes requires the official git checkout or its `~/.local/bin/hermes` launcher. |
| npm Claude, Codex, OpenCode v1 or v2, or Pi | Exact installed package and matching global npm prefix. |
| Muse Code official launcher | Launcher's synchronous self-update (`MUSE_SYNC_UPDATE=1`), verified at `~/.local/bin/muse` with its installed binary. The launcher also auto-updates itself in the background. |
| Homebrew Claude or Codex cask | Exact cask and stable Homebrew launcher. |
| Homebrew OpenCode v1 core formula | Verified `homebrew/core` receipt and stable launcher. |
| Legacy Python Kimi installed by uv | Verified `kimi-cli` tool receipt. |

Kimi npm/Homebrew installs, non-core Homebrew taps, other package managers, and
unrecognized custom locations need manual updates. Antigravity's legacy ACP server
stays manual: it is maintained separately from the `agy` CLI, so PandaCode shows
its official guide without probing its ACP server version or checking an update
feed. Pi installations owned by a system package manager, Nix or another wrapper
stay manual. Muse Code and Hermes installs outside their official layouts stay
manual.

Codex's optional background-update marker is not required for an explicit update.
Direct paths into a version directory stay manual; PandaCode never installs a
newer version in the background.

PandaCode reads the latest Kimi version from the canonical CDN's plain-text
`https://cdn.kimi.com/kimi-code/latest` feed but does not implement
Kimi's gradual-rollout timing. Its notification can therefore precede the
vendor's automatic update for that computer; installation still requires a click.

## Upstream updater reference

Verified against official documentation, source, public metadata, and local
help/version output on 2026-12-17. These are upstream capabilities; PandaCode only
enables **Update** when it recognizes the selected installation and can verify
that the command will update it.

| Agent/install family | Release metadata | Official update route and limits |
| --- | --- | --- |
| Claude Code native; GLM/MiMo using Claude | `https://downloads.claude.ai/claude-code-releases/{latest,stable}`; plain version | `claude update`. Preserve `autoUpdatesChannel` and managed version restrictions. A custom launcher may continue selecting an old version. |
| Codex native | `https://releases.openai.com/codex/channels/latest`; JSON `tag_name` with `rust-v` prefix | `codex update` on versions that expose it. The vendor command runs its official installer internally. A selected release file is distinct from the stable launcher. |
| Kimi Code native | `https://code.kimi.com/kimi-code/latest.json`; JSON `version` and rollout timing; `/latest` is a plain-version fallback | Current Kimi Code supports `kimi upgrade --yes`. Older native 0.26.0 lacks that noninteractive interface, so it needs manual updating. |
| Legacy Python Kimi CLI | `https://pypi.org/pypi/kimi-cli/json`; JSON `info.version` | `uv tool upgrade kimi-cli --no-cache` for a verified uv installation. This is a separate product/package from Kimi Code. |
| OpenCode v1 native or npm | npm `https://registry.npmjs.org/opencode-ai/latest`; JSON `version` | `opencode upgrade <version> --method curl` (native) or npm package `opencode-ai`. Feeds are versioned so v1 is never offered a v2 release. |
| OpenCode v2 native or npm | npm `https://registry.npmjs.org/@opencode/cli/latest`; JSON `version` | `opencode upgrade <version> --method curl` (native) or npm package `@opencode/cli`. This is a separate release line and package from v1. |
| Pi managed or npm | `https://pi.dev/api/latest-version`; JSON `version` | `pi update --self` for a verified pi.dev managed installation; npm package `@earendil-works/pi-coding-agent` via the matching global npm prefix. |
| Grok Build native | `https://x.ai/cli/{stable,alpha,enterprise}`; plain version | `grok --no-auto-update update` preserves the selected channel. `update --check --json` is also available, but a metadata request avoids starting the CLI for a background check. |
| Antigravity CLI (`agy`) | [google-antigravity/antigravity-cli](https://github.com/google-antigravity/antigravity-cli/releases/latest) latest release `tag_name` | `agy update`. Recognized default install at `~/.local/bin/agy` (Windows `%LOCALAPPDATA%\agy\bin\agy.exe`). The separate ACP server is not updated by this route. |
| Muse Code launcher | `https://api.meta.ai/muse-code/channels/{muse-stable,muse-canary}`; JSON `version` (`X.Y.Z-Rbuild`, compared by its public `X.Y.Z`) | The official launcher updates synchronously when run with `MUSE_SYNC_UPDATE=1`; it also checks and updates itself in the background on its own schedule. Requires the verified `~/.local/bin/muse` launcher and active `muse-bin-*` binary. |
| Hermes Agent git | [NousResearch/hermes-agent](https://github.com/NousResearch/hermes-agent/releases/latest) latest release `tag_name` | `hermes update --yes` for the official git install under `~/.hermes/hermes-agent` or its `~/.local/bin/hermes` launcher. |
| Antigravity ACP server | [Official ACP registry entry](https://raw.githubusercontent.com/agentclientprotocol/registry/refs/heads/main/antigravity-acp/agent.json); JSON `version` and platform archives | Update through its owning installer/editor. `agy update` updates the separate terminal CLI, not PandaCode's `agy_acp_server.par` or `agy_acp_server.exe`. No verified server self-updater is assumed. |

For npm installations, the package names are `@anthropic-ai/claude-code`,
`@openai/codex`, `@moonshot-ai/kimi-code`, `opencode-ai` (OpenCode v1),
`@opencode/cli` (OpenCode v2), and `@earendil-works/pi-coding-agent` (Pi).
Use the installed package's release feed and preserve the package manager;
matching a command's name is not enough to prove ownership. The general upstream
npm command for a checked version is `npm install -g <package>@<version>`.

Homebrew releases can lag upstream. Use the installed formula/cask's metadata:
Claude's `claude-code` cask follows stable, while `claude-code@latest` follows
latest; Codex uses the `codex` cask; Kimi Code uses the `kimi-code` formula.
OpenCode's core formula, official tap, and v2 formula are distinct. Windows
WinGet Claude installations use `winget upgrade Anthropic.ClaudeCode`. Linux
system-package installations should remain with their owning package manager.

## Check and execution boundaries

- Metadata requests use fixed official HTTPS endpoints, deadlines, bounded
  responses, and a cache. They do not require agent credentials or ACP startup.
- Version probes disable the provider's background updater where supported.
  Never invoke an updater merely to discover whether an update is available.
- Supported checks preserve release channels and product families. Prerelease
  installations use manual updating.
- A stable launcher and a path pinned directly to its current version are
  different update targets, even when they resolve to the same file today.
- PandaCode leaves the process's installer-home environment unchanged. A custom
  home or installation location that cannot be matched safely stays manual.
- PandaCode invokes a fixed official CLI or recognized package manager. It does
  not construct downloaded shell installers or request administrator passwords.
  Windows file locks and system-package permissions can require manual action.

## Sources

- [Claude setup, channels, and package-manager updates](https://code.claude.com/docs/en/setup),
  [official installer metadata source](https://claude.ai/install.sh).
- [Codex CLI](https://developers.openai.com/codex/cli/),
  [0.154.0 updater implementation](https://raw.githubusercontent.com/openai/codex/rust-v0.154.0/codex-rs/tui/src/update_action.rs),
  [official installer](https://chatgpt.com/codex/install.sh).
- [Kimi command reference](https://www.kimi.com/code/docs/en/kimi-code-cli/reference/kimi-command.html#kimi-upgrade),
  [legacy 0.26.0 native updater](https://raw.githubusercontent.com/MoonshotAI/kimi-code/%40moonshot-ai%2Fkimi-code%400.26.0/apps/kimi-code/src/cli/update/preflight.ts),
  [legacy Python installation guide](https://github.com/MoonshotAI/kimi-cli/blob/main/docs/en/guides/getting-started.md).
- [OpenCode 1.18.31 installer implementation](https://raw.githubusercontent.com/anomalyco/opencode/v1.18.31/packages/opencode/src/installation/index.ts),
  [OpenCode v2 documentation](https://opencode.ai/v2/docs).
- [Grok Build](https://docs.x.ai/build/overview),
  [official installer and channel metadata](https://x.ai/cli/install.sh).
- [Antigravity CLI reference](https://antigravity.google/docs/cli/reference)
  and [Antigravity CLI installation](https://antigravity.google/docs/getting-started).
- [Pi](https://github.com/earendil-works/pi), [Pi installer](https://pi.dev/install.sh)
  and [Pi CLI update commands](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/cli.md).
- [Hermes Agent](https://github.com/NousResearch/hermes-agent) and its
  [official installer](https://github.com/NousResearch/hermes-agent/blob/main/scripts/install.sh).
- [Antigravity CLI releases](https://github.com/google-antigravity/antigravity-cli/releases).
