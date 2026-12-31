# Provider integrations

PandaCode launches each installed CLI directly. Claude, Codex, Kimi, OpenCode,
Antigravity, Grok Build, Devin CLI, ZCode, Hermes Agent, Cursor CLI and Mistral Vibe own their authentication; sign in using their official
CLI or extension.
The optional Z.AI Coding Plan and MiMo Token Plan API keys are stored as separate
entries in PandaCode's secrets store (see [secret storage](#secret-storage)) and injected only into their isolated Claude subprocesses. The app discovers executable paths
from PATH and common per-user installation folders; provider settings report the
actual path and version. The `default` model delegates model selection to the CLI.

### Pi

Pi's managed Windows installation is supported without a separate global npm
installation, including launchers that leave the `node` command unquoted.

A one-click update of Pi's managed install runs `pi update --self`, which installs
the latest version pi.dev serves at that moment. The version the update check
showed ([agent-updates.md](agent-updates.md)) is not pinned, so the installed
version can be newer than the one offered. Hermes Agent (`hermes update --yes`) and
the Antigravity CLI (`agy update`) update the same way.

To use a local Unsloth model, start Unsloth and load the model. In Pi's
`~/.pi/agent/models.json` (or `models.json` in the Pi connection's config folder),
add a provider with `api` set to `openai-completions`, `baseUrl` set to the
running server's `/v1` URL, `apiKey` set to its API key, and `models` containing
the served model's `id`. Select that model under Pi in the PandaCode composer.
See [Unsloth Start](https://unsloth.ai/docs/integrations/unsloth-start) and
[Pi model configuration](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/models.md#configure-a-compatible-endpoint).

### Mistral Vibe

Install and configure [Mistral Vibe](https://github.com/mistralai/mistral-vibe),
then select **Mistral Vibe** in Settings → Providers. PandaCode starts its
`vibe-acp` executable over ACP and uses the model choices advertised by Vibe;
**Default** leaves model selection to Vibe. Model discovery opens a temporary
session and switches between the advertised models to read each one's thinking
levels; it sends no prompt and deletes the session afterward. The effort picker
also offers the current Vibe model's levels when **Default** is selected. Standard, Accept edits and Full
access map to Vibe's `ask`, `accept-edits` and `auto-approve` policies. Plan
mode is unavailable because Vibe does not advertise a verified read-only
policy. Vibe's ACP server accepts HTTP MCP servers even though current versions
omit the HTTP MCP capability from `initialize`; PandaCode recognizes the
official server and still passes its per-session tool bridge. An explicit
negative capability remains authoritative. Vibe does not currently expose a
verified account-usage interface in its documented ACP contract, so PandaCode
does not probe private account or identity methods; the Agent usage panel links
to Mistral AI Studio instead.
Known Mistral Vibe model IDs are mapped to Panda Router cards, so the router can
select Vibe models instead of leaving its advertised catalog unrated.

PandaCode sets `VIBE_ENABLE_TELEMETRY=false` for Vibe processes it starts. Vibe's
documented opt-out is `enable_telemetry = false` in its configuration file;
PandaCode does not edit that file. PandaCode's Skills Manager installs Vibe
skills with the Skills CLI's `mistral-vibe` target and honors `VIBE_HOME` for
configured Vibe skill roots.

Model menus load metadata on demand from the installed CLI. Each choice keeps its
invocation ID separate from its display name and description, so choosing a named
model does not rewrite an alias or change the provider's configuration. Codex uses
`model/list` and preserves its `displayName` and description. Claude uses the SDK's
initialization `models` response (`value`, `displayName`, `description`, and, when
available, `resolvedModel`). Its resolved model ID supplies the release version
even when the CLI's display name is only “Sonnet”; unresolved aliases stay generic
instead of claiming a guessed version. See [SDK model metadata](https://code.claude.com/docs/en/agent-sdk/typescript#modelinfo).

Claude discovery sends only an initialization control request, with conversation
persistence, hooks, and MCP startup disabled. It sends no user prompt and performs
no inference. Codex discovery creates no thread. Both processes have bounded output
(1 MiB total, 256 KiB per frame), deadlines (15 seconds for Claude, 8 for Codex), and
process-group cleanup on completion, cancellation, or failure. Only picker metadata
crosses the desktop bridge; account information in initialization is discarded.
For harnesses that accept arbitrary model IDs, select the harness in the picker
and use its custom model option to enter the exact ID. The harness resolves the
ID at runtime. If catalog discovery fails, the configured model, **Default**,
and manual ID entry remain available where supported. Advertised-only harnesses
such as GitHub Copilot CLI, Devin CLI, and Antigravity restrict explicit
selections to advertised IDs.
The frontend caches successful catalogs for five minutes without a background poll.

Kimi reads `provider list --json` without creating an ACP session. A typed whitelist
extracts only the configured aliases, model IDs, and display names; provider
configuration and credentials are discarded rather than sent to the UI. Its process
is limited to 8 seconds and 1 MiB of output. Provider-supplied `displayName` values
take precedence; entries without display metadata show the exact wire model name.
See [Kimi model configuration](https://www.kimi.com/code/docs/en/kimi-code-cli/configuration/config-files#models).

## How providers relate to agents

Settings → Agents lists the agent harnesses installed on this computer (Claude
Code, Codex, OpenCode, Pi and the rest). Settings → Providers holds what those
harnesses sign in with: Claude's connection mode, executable locations, optional
API keys (DeepSeek, Command Code), and the key-based plans **GLM Coding Plan** and
**MiMo Token Plan**. The plans are not separate harnesses: each runs your
installed Claude Code with its own key and endpoint, and appears as its own group
in the model selector. They are set up only under Providers.

Nothing on the Providers page is applied to every agent, with one exception:
the **global environment variables** at the top of the page (below) travel with
every harness. A key or plan is used only by the harness it belongs to, and only
for tasks where you pick it in the model selector. Named connections (below) are
extra setups of one harness that a task opts into. Each harness's own models
stay in that harness; OpenCode's model list is chosen once, in Settings → Agents
→ OpenCode models.

### What PandaCode uses itself

PandaCode needs no provider or model of its own:

- **Thread titles** come from the agent already running the task, through the
  `pandacode_title` tool, or from the first line of your prompt
  (`session_titles.rs`). No extra model session is started.
- **Project checks after turns** run the checkout's own `npm test` or
  `cargo check` (`checks.rs`); no model is called.
- **Jev** (optional) uses the keys entered in its own settings for its decision
  and text-model services (`jev.rs`, `jev_decisions/`), not your agents' logins.
- **Codex**, when installed, is also started as `codex app-server` to list its
  integrations and skills, read Codex usage, import Codex
  conversations and run Codex task commands (`integrations.rs`). None of this is
  needed to use other agents.

## Named connections

Settings → Providers → Connections adds named setups of one harness, such as
`Claude Work` and `Claude Personal`, or two Pi profiles. Each connection has a
name, an optional executable, extra launch arguments (one per line; at most 32,
each under 1024 characters, no NUL), environment variables and, for harnesses
that read one, a config folder: `CLAUDE_CONFIG_DIR` (Claude Code, GLM, MiMo),
`CODEX_HOME` (Codex), `PI_CODING_AGENT_DIR` (Pi) or `OPENCODE_CONFIG_DIR`
(OpenCode). Other harnesses take their folder variable under Environment.

Connections live in `connections.json` beside the provider settings
(`src-tauri/src/connections.rs`). Variables marked Secret are stored in PandaCode's
secrets store (service `app.pandacode.connections`, one account per connection
and variable); the file and the webview only see their names, and an edit that
leaves a secret empty keeps the saved value. Deleting a connection removes its
secrets and returns its tasks to the harness's own setup.

The model picker offers each installed harness once, with one set of models.
Named accounts are managed in Settings → Agents → Providers; they never add
account tabs, duplicate model choices or search results, whether pooling is on
or off. Selecting another model in the same harness keeps the task's account
and resumable conversation. Existing per-task assignments remain saved in the
connections file; a task without one, or whose harness no longer matches its
connection, uses the harness's global setup unless its account pool is enabled.

At launch (`run_inner` in `providers.rs`, and warm Claude agents in
`providers/warm.rs`) the connection's executable replaces the discovered one,
its arguments are appended and its environment, including the config folder
variable, is set after the harness's own configuration. Secret values are
removed from any error the run returns. The warm-agent key includes the
connection id and its revision, so another connection, or a saved change to the
same one, never adopts an idle process. Agent usage reads each Claude Code and
Codex connection through its own config folder and environment (see
[agent-usage.md](agent-usage.md)); model catalogs and slash command discovery
still use the global setup. Tasks running on another computer use that
computer's setup.

Changing a task's connection starts a fresh harness session, because a session
lives in its connection's config folder: `connection_assign` clears the resume
ID and queues context recovery, so the next message carries the conversation
forward, as a harness switch does. When a run stops at its plan limit and the
harness has other connections, the usage-limit banner offers **Continue on
<connection>** for each. It assigns that connection and sends “Continue where
you left off.” with a note naming the new connection and the one that reached
its limit, so the transcript shows the move. PandaCode never switches on its own
unless the harness's account pool is on (below).

## Account pools

Claude Code and Codex can treat several accounts as one pool. Settings →
Agents → Providers has a **Claude Code accounts** and a **Codex accounts** card,
each with an **Account pool** switch in its header, and every member row has its
own **In pool** switch. The members are the harness's own setup
plus its named connections; each is its own account through its config folder
(`CLAUDE_CONFIG_DIR`, `CODEX_HOME`) or a token (`CLAUDE_CODE_OAUTH_TOKEN` from
`claude setup-token`, or `CODEX_API_KEY`). A member with the same config folder
as an earlier one and no token of its own is the same login: it counts as that
earlier member, so a limit holds the login under every name. Settings lists the
members and warns about same-login connections even while the pool is off. The
config folder is a folder, not a secret: a Secret variable with that name is
rejected. Pool only accounts you own; each must be your own subscription, and
Settings says so beside **Add account**.

Each row shows the account's email, plan and how many tasks it runs, a status
icon (**Ready**, **Near limit**, **5-hour limit · until 3:00 PM** or **Weekly
limit · until Sat 10:32 AM** when the CLI said which limit ran out, **Not signed
in**, **Same login**, **Left out**) and up to two usage meters (such as the
5-hour and weekly windows) with when each resets; a meter turns amber at 70 %
and red when full or held by a limit; fresh usage at 90 % or more makes the status read
Near limit. Default accounts remain visible while pooling is off, even without named connections. Status icons expose their full state as an accessible label and tooltip. The email and plan are read locally from the CLI's own login files in the
account's config folder and are only shown in the app; they are never sent
anywhere. A missing local email can fall back to the same Codex account's `account/read` email returned with usage. Refresh re-reads local identity; unavailable limits retain known identity. Config-folder overrides use the same resolved path for identity and usage. External tokens and shared-login aliases never supply a fabricated identity. Usage comes from the same per-account limit check as the Usage view:
once when the card first shows, then at most every 5 minutes when the window
regains focus, or when you click the card's refresh button (the minute timer
only re-reads PandaCode's own pool status). **Usage not available** means the
harness did not report limits for that login. The **⋯** menu on a row holds
**Try now** (clears a held limit), **Copy sign-in command**, **Edit…** (opens the
connection form under the row) and **Delete…**, which asks first; the
account's sign-in stays in its folder.
Connections of other harnesses stay in the **Connections** card below.

To add an account, click **Add account** in the Claude Code or Codex accounts
card. One click creates a private folder
(`~/.claude-pandacode-N` or `~/.codex-pandacode-N`), adds a connection for it
and starts the harness's own login with that folder (`claude auth login
--claudeai` or `codex login`, no terminal). The provider's sign-in page opens in
your default browser, because the sign-in pages need a real browser and the
credentials stay with the CLI: PandaCode only sees whether the login finished,
never the token. The row shows **Waiting for you to sign in in your browser…**
with a link to the page (in case it did not open) and **Cancel**. Claude's
fallback page may show a code instead; paste it into the code field and press
Enter. When the login is saved the row is signed in and joins the pool; turn
on **Account pool** if it is off. A sign-in stops after 10 minutes. An account
that is still signed out has a **Sign in** button, and **Copy sign-in
command** in its **⋯** menu as a fallback to run in a terminal (on Windows a PowerShell line that
clears the variable afterwards, so that terminal keeps the main account).

A connection joins the pool only once it has a saved login: its own
`CLAUDE_CODE_OAUTH_TOKEN` or `CODEX_API_KEY`, or the login file its harness
writes on sign-in in its config folder (Claude: `.claude.json` with the
signed-in account, or `.credentials.json`; Codex: `auth.json`). A Codex
`auth.json` counts only while the login is still usable: its ChatGPT access
token must not have expired, so a stale or revoked login shows **Not signed
in** and is skipped instead of being run and failing. An API-key login has no
expiry and always counts. The harness's own setup is checked the same way for
Codex; Claude Code's own setup always counts, because on macOS its credentials
may be held in the Keychain rather than a login file, and a missing file proves
nothing. Until then Settings shows the member as **Not signed
in** with a **Sign in** button. Pools are for subscription logins:
a connection that only sets `ANTHROPIC_API_KEY` or `OPENAI_API_KEY` is not a
member.

To do it by hand instead (**Set up an account by hand** at the bottom of each
card), sign in each extra account in its own folder and add a connection with
that config folder:

```sh
CLAUDE_CONFIG_DIR=~/.claude-work claude auth login
CODEX_HOME=~/.codex-2 codex login
```

Choosing an account: accounts out of quota are skipped, accounts near a limit
come last, and among the rest the one running the fewest tasks wins (ties go in
pool order after the current one). The choice is claimed under one lock, so
tasks switching at the same moment take different accounts. An account is
near a limit on a Claude `rate_limit_event` with `allowed_warning`, a Codex
window at 90 % or more, or a model-family limit (`seven_day_opus`,
`seven_day_sonnet`), which never marks the whole account out. Before a turn, a
task leaves an account that is out or taken out of the pool, or one that is near
its limit while another has room, so most switches happen between turns. A new
conversation (nothing to resume yet) with no saved account binding also starts
on a quieter account when the default runs more tasks; this is how parallel tasks
and team workers spread over the pool. New pooled tasks do not explicitly inherit
another task's named account; native routing chooses their account. Existing
conversations keep their account while it has room, until pool policy needs to
move them. Choosing a harness or model never changes the Account pool switch;
pooling is opt-in in Settings and supports only Claude Code and Codex.

Only a turn that fails at its limit moves; a limit inside a turn that still
finished (a fallback model, overage) does not. A login that can no longer be
refreshed (Codex `unauthorized` / `authenticationRequired`) moves the same way,
because another account can still run the task; that account is held like a
spent one so it is not picked again, and the note says its login could not be
refreshed rather than claiming a usage limit. Then PandaCode holds the account
until its reset (an hour when the reset time is unknown, at most 8 days),
copies the harness session file into the next account's config folder (Claude:
`projects/<slug>/<id>.jsonl`; Codex: `sessions/YYYY/MM/DD/rollout-*-<id>.jsonl`;
folders it creates are 0700), moves the task there and resumes the session
with “Continue where you left off.” inside the same run. A first turn that has
no session yet is sent again as is. The transcript shows a compact **Account
switched** disclosure, closed by default; opening it shows the full explanation
and account names. It appears during the run and in saved history, including
side threads. The composer keeps the harness/model label; there is no banner. Stop pressed before the
first attempt runs nothing, and Stop during a switch ends the run before the
next account starts. Other messages sent meanwhile wait for the next account; a
steer is acknowledged at once as a next-turn message and delivered there. If
every account is out, or the session cannot be
carried, the usual usage-limit banner appears.

Holds are saved to `account-holds.json` in the app data folder, so a restart
does not retry a spent account. **Try now** beside a held member in Settings
clears its holds (`account_pool_clear`), for when it has room again. Deleting a
connection is refused while one of its tasks runs; otherwise its tasks start
fresh on the harness's own setup, with context recovery, because the copy of
their session there may be stale. The pool sends no network requests of its own. It
applies to every path that runs a task (desktop, team workers, headless, bots,
schedules) but not to cloud runs or goal operations. The ignored live tests in
`src-tauri/src/providers/pool_live_tests.rs` resume a real session from a moved
transcript (`claude --resume`, verified) and from a rollout Codex must find by
scanning its sessions folder, which is how it finds one copied into another
`CODEX_HOME` (run it with `cargo test --lib pool_live -- --ignored`).
Code: `src-tauri/src/account_pool.rs` and `src-tauri/src/providers/pool.rs`.

## Environment variables

Some networks and some providers need environment variables on the harness — a
proxy behind `HTTP_PROXY`, `HTTPS_PROXY` and `NO_PROXY` is the common case.
Settings → Providers has two places for them (`provider_settings.rs`):

- **Global environment variables** are added to every harness PandaCode starts.
- Each provider's card has its own **Environment variables** list, plus a
  **Use global environment variables** switch (on by default) that leaves the
  global set out for just that harness.

Variable names use letters, digits and underscores and cannot start with a
digit (the same rule named connections use), values stay under 4096 characters
with no NUL, and there are at most 64 variables per provider and in the global
set, counting plain and secret names together. Both lists offer the same
**Secret** tickbox when adding a variable:

- **Plain (the default).** The value is saved in `provider-settings.json` on
  this computer and stays visible in the list after it is added. **Replace**
  edits it in place; the page never pre-fills the saved value, so the new one
  is typed in full.
- **Secret.** Tick **Secret** and the value goes to PandaCode's secrets store
  (`secret_store.rs`) under the provider settings service, accounts
  `env/<provider>/<name>` and `env/*/<name>` for the global set — names only
  stay in `provider-settings.json`, in `secretEnvironment` and
  `secretGlobalEnvironment`. The page shows the variable masked (`••••••••`)
  and never receives the value. **Replace** overwrites it without revealing
  the old one. If a secret's stored value cannot be read at launch it is
  skipped, so one broken secret never blocks the harness.

A name is plain or secret, never both: replacing a variable with the other
kind moves it. A platform without a secure store (and the browser preview)
cannot add secrets — the tickbox is disabled and explained there, and a plain
variable still works. A variable that carries a credential the harness itself
signs in with more naturally belongs to a [named connection](#named-connections),
whose Secret values go to the same store.

At launch the layers are applied in order, each winning over the last: the
environment PandaCode inherited, then the global set (unless the provider opted
out), then the provider's own variables, then the harness's sign-in and
endpoint configuration (a GLM or MiMo key always configures its Claude Code
process, and "Prefer saved Claude login" scrubs inherited credential variables
at this point), then a named connection's environment, whose variables land
after the scrub. An active proxy (below) fills `HTTP_PROXY`, `HTTPS_PROXY` and
`NO_PROXY` only when no earlier layer set them, so saved variables and a named
connection's environment still win.

Claude's model selection is the one thing PandaCode keeps for itself, in every
mode. A Claude Code launch always names its model, so the inherited
`ANTHROPIC_MODEL`, `ANTHROPIC_DEFAULT_{OPUS,SONNET,HAIKU,FABLE}_MODEL`,
`ANTHROPIC_SMALL_FAST_MODEL` and `CLAUDE_CODE_SUBAGENT_MODEL` are removed from
the child before it starts. Left in place, an alias redirection such as
`ANTHROPIC_DEFAULT_HAIKU_MODEL=auto/claude-sonnet` silently replaces the chosen
model, and the API rejects the run as `unrecognized_model`. Credentials and
`ANTHROPIC_BASE_URL` are untouched in "Inherit" mode, so a gateway keeps
working.

The global and per-provider sets are applied to everything that spawns the
harness: tasks
(`run_inner` in `providers.rs`), warm Claude agents (`providers/warm.rs`, whose
adoption key carries a fingerprint of the saved variables, so an edit always
starts the next turn cold), the harness console in the terminal panel
(`terminal.rs`), model catalogs and slash command discovery, Claude login and
usage probes, and Codex integration discovery. A named connection's environment
is added only where a task runs with that connection (`run_inner` in
`providers.rs` and `providers/warm.rs`), not to catalogs, discovery or usage
checks. Tasks running on another computer use that computer's environment
instead. Saving a variable refreshes
the affected provider's cached catalogs and usage, so the next query runs with
the new setting.

On cloud machines nothing is inherited by default. Settings → Agents → Cloud
sandboxes has a per-provider **Include provider environment variables** switch
(off), and when it is on, a task on that cloud carries the harness's saved
variables with it — a proxy the cloud machine can reach, for example, such as a
corporate proxy reachable from an AWS VPC. A proxy pointing at this computer
(`127.0.0.1`, `localhost`) refuses to start the task: the machine cannot reach
it, and the harness would lose all its API traffic. The harness's own
credentials and endpoints still win over inherited variables, and mirroring a
task to another computer stays untouched — that computer uses its own settings.

The per-provider list and the opt-out switch live on each provider's card here.
Every harness has one: those with sign-in specifics are written by hand, and the
rest of the roster (Codex and Kimi Code today) gets a generated card with an
executable location and these environment settings.

A saved executable location must be an absolute path to an existing executable
file; it is started directly, never through a shell. The path is stored exactly
as entered, so a symlink stays a link: its target is checked for existence and
the executable bit, not substituted into the setting. An upgrade that repoints
the link (a Homebrew Caskroom link or a Volta shim, say) therefore keeps working
without editing the setting. GLM Coding Plan and MiMo Token Plan run the Claude
executable, so they have no location of their own and use the one on the Claude
Code card.

### Proxies

Settings → Providers also holds named proxies, one active at a time, so a proxy
shared by every harness is saved once instead of retyped as variables. A proxy
is a name, a URL (`http://` or `https://`, which may carry `user:pass@`
userinfo) and an optional **No proxy for** list; up to 16 can be saved, and
names are unique and 1–64 characters. The active proxy supplies `HTTP_PROXY`,
`HTTPS_PROXY` and `NO_PROXY` to every harness PandaCode starts: task runs, model
catalogs, slash-command and integration discovery, the harness console, and
usage checks.

`NO_PROXY` is built from three lists, merged in this order with duplicates
dropped: the proxy's own **No proxy for** list, the card's **Never proxy these
hosts** list (shared by every harness), then the loopback and private ranges
below. The global list saves retyping a corporate
domain on every proxy. An explicit non-empty `NO_PROXY` variable saved in an
environment list still wins over all of them and is reported in the override
warning.

Loopback and private ranges are always left off the proxy — `localhost`,
`127.0.0.1`, `::1`, `10/8`, `172.16/12`, `192.168/16`, `169.254/16` and
`100.64/10` — merged with the proxy's own no-proxy list, so local MCP and ACP
servers on this computer are never sent through it.

Each harness card can turn the active proxy off and pick its own saved proxy,
or none. An environment variable saved in a card is explicit and wins over the
proxy, and PandaCode warns on that card when `HTTP_PROXY`, `HTTPS_PROXY` or
`NO_PROXY` is set there explicitly while a proxy applies.

Proxy URLs live in PandaCode's secure store — the same 0600 secrets file or OS
store as API keys — never in `provider-settings.json`, and are never sent back
to the interface: the page shows the URL with its userinfo masked
(`http://***@host:port`), and an edit always requires re-entering it. Code:
`src-tauri/src/provider_settings.rs`; the layered order above still holds, with
the proxy filling `HTTP_PROXY`, `HTTPS_PROXY` and `NO_PROXY` below explicitly
saved variables and below a named connection's environment.

A proxy URL must include its scheme (`http://`), which is why the URL field
requires one: a scheme-less value makes the proxy unusable — Codex reports
“Proxy URL scheme not supported” and falls back.

**Test** checks a proxy without starting an agent. On a saved proxy, or on a URL
typed into the form before saving, it opens one bounded connection (8 seconds)
and asks the proxy for a small public page. The proxy answering at all means it
is reachable and forwarding; a 407 means it wants different credentials, and any
other error status means it could not reach the target. The probe asks for a
plain HTTP page to avoid testing TLS interception, but uses TLS to reach an
`https://` proxy itself. The result never includes the proxy URL or password. Every harness already keeps `localhost`, `127.0.0.1`, `::1`,
`10/8`, `172.16/12`, `192.168/16`, `169.254/16` and `100.64/10` off the proxy,
so the test says nothing about whether a *local* server works — it only checks
the internet path through the proxy.

## GitHub Copilot CLI

Install GitHub Copilot CLI using [GitHub's installation guide](https://docs.github.com/en/copilot/how-tos/set-up/install-copilot-cli), then sign in in a terminal with `copilot login`. PandaCode discovers or uses the configured `copilot` executable and starts its local ACP stdio server with `copilot --no-auto-update --acp --stdio`. The CLI owns GitHub authentication; PandaCode does not store GitHub credentials or add a separate login flow. ACP support is a public preview; see [GitHub's ACP reference](https://docs.github.com/en/copilot/reference/copilot-cli-reference/acp-server).

The model picker reads only ACP metadata. It offers the models Copilot advertises and keeps **Default** available if the catalog is empty or unavailable. A model override is sent only when Copilot advertises that setting; the picker does not accept arbitrary model IDs for this provider. Copilot CLI 1.0.82 advertised task modes Agent, Plan and Autopilot, plus an Allow All setting, but no model catalog. PandaCode maps Agent with Allow All off to **Standard**, Plan with Allow All off to **Plan mode**, and Agent with Allow All on to **Full access**. Autopilot is not exposed because it does not map to a PandaCode permission mode. In Plan mode, read, search and think requests can proceed while other permission requests are declined. No prompt is sent during catalog discovery.

## Claude questions

Claude's `AskUserQuestion` tool arrives as a `can_use_tool` request that only takes allow or deny, so PandaCode shows it in the shared question form (multi-select supported, plus a typed Other answer) and returns the answers to Claude. Dismissing the form, Stop, or Claude withdrawing the request denies the call. More than three questions fall back to Claude asking in its reply.

## Claude login and environment credentials

Open **Settings → Agents → Set up → Claude Code** to see the credential source
detected in PandaCode's environment. **Check login** separately checks Claude's
saved login using `claude auth status --json`; it sends no prompt. The card shows
credential variable names and the origin of a custom endpoint, never keys,
tokens, account details, URL paths, or URL query values.

**Use current environment** is the default and preserves existing setups. To
prefer the account saved by `claude auth login`, choose **Prefer saved Claude
login**. New Claude turns, model/command discovery, and harness consoles then
remove inherited `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`,
`CLAUDE_CODE_OAUTH_TOKEN`, custom API endpoints/headers, cloud-provider switches,
Anthropic profile/federation selectors, and model-routing overrides. The
preference does not change the system environment, saved Claude credentials,
active processes, GLM, or MiMo. Switch back to **Use current environment** to
restore inherited configuration for newly launched Claude processes.

Claude settings files, `apiKeyHelper`, active profiles, and organization policies
can still affect the credential used. Check `/status` in a newly opened Claude
console to confirm the account and login method. A detected saved login does not
verify its plan, quota, expiry, or access to a particular model. See Claude's
[authentication precedence](https://code.claude.com/docs/en/authentication#authentication-precedence)
and [environment variable reference](https://code.claude.com/docs/en/env-vars).

### Background Claude warm-up

In the desktop app, background Claude warm-up is on by default; turn off
**Settings → Agents → Warm up Claude ahead of time** (saved as `'0'`) to disable
it. An eligible idle local Claude thread can warm after a short dwell
(including when you open a new draft) or when it remains visible after its run
ends. Clicking to focus the prompt, typing, pasting or moving the pointer onto
Send can also start a warm-up. This starts Claude Code and your configured MCP
servers before you send a message. Claude Code may contact your configured
model provider at startup, and the MCP servers may contact their own providers.
At most one warm process waits, with a 15-second idle timeout that a matching
warm-up request renews. Save-Data and `prefers-reduced-data` skip dwell and
run-end requests. In macOS Low Power Mode, those requests can only renew a
matching process already waiting. `providers/warm_budget.rs` bounds spawns. Turning the setting off cancels
pending warm-up and retires the waiting spare. The browser app does not offer
this setting.

### Claude Code launch defaults

PandaCode trims Claude Code's launch configuration to keep the first model
request smaller. These defaults apply to task launches, including background
warm-up. GLM, MiMo and Alibaba share the feature trims.

| Launch default | Effect |
| --- | --- |
| `CLAUDE_CODE_DISABLE_WORKFLOWS=1` | Disables Claude Code workflows and omits their tool schema. PandaCode handles team orchestration. |
| `CLAUDE_CODE_DISABLE_CLAUDE_API_SKILL=1` | Omits the bundled `claude-api` skill listing. |
| `CLAUDE_CODE_DISABLE_CRON=1` | Disables session-scoped scheduling, including `/loop`. Claude Code's scheduler needs a session that stays open between turns. |
| `--disallowedTools` includes `ReportFindings` and `DesignSync` | Omits two tools whose results require Claude's findings panel or design sync UI. Their schemas would otherwise be sent with each request. |
| `ENABLE_TOOL_SEARCH=true` | Defers MCP tool schemas until Claude searches for them. PandaCode sets this default only for the Claude Code provider. Relays keep their own defaults for endpoint compatibility. |

To remove an environment-based trim, open **Settings → Providers**, find the
provider's **Environment variables** list, and set the relevant
`CLAUDE_CODE_DISABLE_*` variable above to `0`. For tool search, use
`ENABLE_TOOL_SEARCH=auto` for threshold-based loading or `false` to load schemas
up front. Saved provider values win (`set_unless_user_set` in `providers.rs`).
The separate `--disallowedTools` list still applies, including `CronCreate`,
`ReportFindings` and `DesignSync`. See [Claude Code's environment variable reference](https://code.claude.com/docs/en/env-vars).

## Failed turns: retry and sign-in

When a run's turn fails, PandaCode classifies the error once (`providers/failure.rs`)
into one of three classes, and the thread's error row offers the action each one
needs.

- **Auth** — a login the user must refresh: PandaCode's own sign-in messages, a
  harness reporting itself signed out, an invalid or expired API key, and quota
  or credit wording is matched first and belongs to limits, not here. An auth
  failure with a known login command shows **Sign in** beside **Retry**. Sign in
  opens a plain project terminal in the task's project, types that harness's login
  command there and presses Enter (for example `claude auth login`, `codex login`,
  `muse login`). Known commands exist for Claude Code, Codex, GitHub Copilot CLI
  (`copilot login`), Muse, Grok, Antigravity (`agy acp --login`), Command Code
  (`command-code login`), Cline (`cline auth`), Kilo (`kilo auth login`), Devin
  (`devin auth login`) and Cursor (`cursor-agent login`). Key-based relays (GLM,
  MiMo, Alibaba Token Plan) and unknown harnesses have none: their keys live in
  Settings → Providers.
- **Transient** — a provider or network hiccup: 5xx and overloaded servers,
  timeouts, broken connections. The error row shows **Retry**.
- **Other** — anything else (a prompt too long, invalid tool input). The row is
  a plain error as before, with **Retry**.

**Retry** runs the thread's last failed turn again (`retry_last_turn` in
`lib.rs`). With a saved harness session it resumes that session and asks to
continue (the way an account-pool rotation does); with no session established it
resends the original message. The turn's saved prompt row is reused, so the
thread keeps one row for the turn — no duplicate prompt appears. Only the last
failed turn of a thread gets the buttons: a user message sent after the failure
clears it, and a team's turns are retried by its architect, while a mirror task
must be resumed from the computer that runs it.

Transient failures also retry themselves: when nothing was emitted yet — no
text, thinking, tool or subagent output, so running the turn again cannot
duplicate side effects — the run retries up to 2 times with 2 s, then 8 s
backoff before its error surfaces. This never applies to account-pool runs
(which already spread a turn across accounts), cloud tasks, goal or team
sessions, auth or limit failures, or a run that stopped or produced output. A
usage limit is never treated as a hiccup: it keeps its reset-based resume
([Claude Code logins](agent-usage.md#claude-code-logins)).

## Model selections in task exports

The desktop task export includes the harness, requested model ID and requested effort for
turns run after this update. An export for a team lead also includes turns run
by its managed workers. The export adds the last model ID reported in the
Claude response for each turn, when one is available. A turn without a reported
ID is marked as unreported. Older turns have no model selection history.
The model section excludes connection credentials and account details.
## Claude Code Mode

Settings → Agents → Providers → Claude Code has an **Enable Claude Code Mode**
switch, off by default. Use [Claude Code 2.1.332 or newer](https://github.com/anthropics/claude-code/releases/tag/v2.1.332).
PandaCode opts in by passing `CLAUDE_CODE_EXPERIMENTAL_CODE_MODE=1` in the
`env` block of `--settings` when it launches a Claude Code task. The switch
applies on the next turn, including when a Claude process was prestarted.
GLM, MiMo and Alibaba Token Plan have separate launch settings.
If a named connection supplies its own `--settings`, Claude uses that option.

Claude applies its [Code Mode requirements and settings precedence](https://code.claude.com/docs/en/code-mode).
For PandaCode's non-interactive launch, use a supported model on Anthropic's own service.
Turning the switch off removes PandaCode's opt-in. Keep it enabled to resume
a session started in Code Mode. Sessions started before enabling it resume in
their original mode. PandaCode passes the setting for each process without
editing Claude's settings files.

## Conversation continuity

An idle task can switch harnesses from the model picker without changing its
project, checkout, or saved transcript. PandaCode starts a fresh native session for
the chosen harness and transfers bounded text history with the next normal
message, using the recovery mechanism below. A **Conversation carried forward**
disclosure explains the transfer. Earlier replies retain their original provider
labels, including in paginated history, conversation forks, and the quick overlay.
Private reasoning, tool execution state, and earlier image bytes do not transfer.
Running tasks and active architect/worker configurations retain their existing
configuration guards. Provider-specific goal/settings state and a previous
harness's native resume ID are not reused by a different harness.

The saved provider session ID is reused across ordinary turns and app restarts.
Changing a task's team settings retains Claude/Kimi's native context. Codex only
supports registering dynamic tools when a thread is created; enabling or disabling
its team therefore queues a conversation transfer before replacing its native ID.
Saving the same setup or selecting single-agent mode again does not reset anything.

If a task has history but lacks a native session ID, PandaCode also queues that
history automatically. Schema 14 repairs tasks affected by the earlier architect
reset notice, including tasks that already received a replacement native ID.
The next normal prompt includes the earlier user/assistant messages as historical
JSON, followed by the current request. The visible transcript is unchanged. Tool,
system, and diff records are excluded; history is limited to the newest 200
messages and 64 KiB encoded, and truncation is disclosed in the handoff.

Recovery is acknowledged only after a successful, persisted turn with a saved
native session ID. Startup failures, cancellation, and app restarts keep the
transfer pending. Once delivered, later prompts use native resumption without
resending the transcript. Native slash commands, goal start/resume, harness
console launch, and forking require a normal message first when recovery is
pending because those paths cannot deliver a historical prompt. Goal inspection,
pause, and clear remain available without acknowledging the transfer.

## Reasoning effort and context

Effort choices come from the selected model's reported capabilities. Claude's
initialization `supportedEffortLevels` supplies the choices, and explicit selections
are passed with `--effort` on new and resumed runs. Codex supplies
`supportedReasoningEfforts` and `defaultReasoningEffort`; the selected ID is applied
in thread configuration and `turn/start.effort`. Catalog validation runs before
sending the prompt. The installed app-server's generated v2 JSON schemas were used
to verify these fields; see [app-server reference](https://developers.openai.com/codex/app-server).

The installed Kimi ACP adapter exposes a `thinking` configuration option with
on/off values. Only those advertised settings are offered; a model declaring
`always_thinking` cannot select Off. Although Kimi configuration can name numeric
effort levels, this adapter cannot apply them. The app waits for configuration
acknowledgement before prompting. See [Kimi ACP](https://moonshotai.github.io/kimi-code/en/reference/kimi-acp)
and [model configuration](https://moonshotai.github.io/kimi-code/en/configuration/config-files).

**Default** sends no PandaCode override. The harness retains control, including any
saved effort in a resumed session. It does not promise to reset external harness
settings. Claude can resolve capabilities for its default alias; an unresolved
Codex/Kimi default requires choosing a catalog model to expose effort choices.

Context capacity is shown only when explicitly reported. Codex usage uses
`tokenUsage.last.totalTokens` with `modelContextWindow`, not cumulative totals.
Claude counts the latest main-agent message's input, cache reads, cache creation
and output; its result may supply that model's context-window size. Subagent and
cumulative per-model billing totals are excluded. Kimi configured `maxContextSize`
supplies capacity; ACP `usage_update` can supply current usage when emitted by the
installed version. Unknown usage is hidden. Counts are last reported snapshots and
may decrease after compaction; the UI does not estimate them from conversation text.

Each active turn owns one process. Completed turns close stdin and release that
process; the next turn resumes the saved provider session. Stop sends the provider's
interruption message, then terminates its process group after a short grace period.
Closing the app also drops the input channel and stops the group. Runtime output
uses bounded frames (4 MiB maximum) and a 16 KiB stderr tail. No Node/Python SDK host
or network bridge runs inside PandaCode.

## Response streaming

Complete newline-delimited JSON events are forwarded as soon as stdout supplies
them; the adapter does not wait for the turn to finish. Claude launches with
`--include-partial-messages`; Codex app-server and Kimi ACP stream by default.
`message_start` precedes the first nonempty `text` delta of each main assistant
message, with bounded `data.messageId` and optional `data.phase` (Codex commentary
or final answer). Native persistence flushes the preceding assistant message at
this boundary without storing a marker row.
`note` is PandaCode's own line at a run's end (a subagent's report lost, a background
command stopped). It saves as a `system` row after the flushed reply: both clients show
it outside the fold, and it is never the agent's reply, a worker's report or harness context.
If message IDs interleave, a resumed ID starts a new contiguous display segment;
text never appends silently to another message's live buffer.

The latest assistant message stays visible outside the activity disclosure while
tools run. A tool call or `message_start` records its place in history without
clearing that visible message. The next nonempty text delta replaces it in the
same live message element, then subsequent deltas append normally. Only then does
the previous message appear in activity history (or as an earlier Board comment).
Repeated boundaries and empty deltas do not create duplicates or blank the slot;
completion materializes the retained response once before loading saved history.

Claude and Codex completion snapshots supply only a missing suffix whose prefix
matches the emitted stream. Replayed snapshots and empty deltas do not duplicate
text or open empty messages. Tracking retains at most 128 message IDs, byte counts,
and incremental digests; it does not keep another copy of response bodies. A
completion that changes an already-emitted prefix is not appended as unrelated
replacement text. Claude excludes child-agent transcript frames while retaining
top-level Agent/Task tools, their results, and child permission requests. Codex
filters notifications by active thread and turn so child events cannot contaminate
or prematurely finish the parent response.

Kimi honors ACP `messageId` when supplied. The installed Kimi 0.26 adapter omits it
and already filters child-agent events, so PandaCode derives boundaries when text
resumes after a new tool call or thinking segment. Late updates to an existing tool
do not split subsequent text; history replay during session loading is excluded.
See [Claude streaming](https://code.claude.com/docs/en/agent-sdk/streaming-output),
[Codex app-server events](https://developers.openai.com/codex/app-server), and
[ACP message IDs and prompt turns](https://agentclientprotocol.com/protocol/v1/prompt-turn#message-ids).

Tool events send a bounded snapshot containing the tool's name, status, input and
output across the desktop bridge. Input previews are limited to 4 KiB and output
previews to 8 KiB, with UTF-8-safe truncation notices. Each adapter keeps at most 64
tool snapshots to join starts, sparse updates and results. The UI shows separate
Input and Output sections and preserves one tool row through completion and reload.
Opaque event metadata still uses a small scalar allowlist; pending approval requests
remain native until answered so the provider receives its complete input correctly.

Each active task owns its protocol state, input channel, process group and stderr
reader. Stopping or aborting a run cleans up that group and its reader without
interrupting other tasks. Newline detection scans each stdout byte once, avoiding
quadratic rescans when several providers emit large tool-result frames together.
Admission has no global simultaneous-task limit. It rejects duplicate starts for
the same task before adding another user message or spawning another process.

Claude joins `tool_use` and `tool_result` by call ID and assembles bounded partial
tool input before emitting it. Codex extracts command, working directory, exit code,
output, file changes and MCP results from item notifications. Kimi merges ACP tool
updates, retaining input previews until terminal result content arrives. Already
saved label-only entries cannot recover details that earlier versions discarded.

| Provider | Entry point | Persistence | Interruption |
| --- | --- | --- | --- |
| Codex | `codex app-server` | `thread/start`, then `thread/resume` | `turn/interrupt` |
| Claude Code | `claude -p --input-format stream-json --output-format stream-json --include-partial-messages --verbose --permission-prompt-tool stdio` | CLI session ID, `--resume=<id>` | control request subtype `interrupt` |
| Kimi Code | `kimi acp` | `session/new`, then advertised `session/resume` or `session/load` | `session/cancel` |

Codex uses newline-delimited app-server requests and item notifications. The native
adapter covers thread creation/resumption, text streaming, tool events, and file,
command, and permission approval requests. Ask and Auto both use `workspace-write`
with `on-request` approvals routed to the user: operations allowed by Codex's sandbox
can run, while escalation requests appear in PandaCode. Neither mode disables its
sandbox. Codex's own rules still apply. The protocol was checked against the installed
CLI's generated schemas, version 0.150.1. See [official app-server documentation](https://developers.openai.com/codex/app-server).

Claude uses the installed executable's bidirectional control protocol. Ask retains
print mode's normal manual permissions; Auto selects `acceptEdits`, which approves
workspace edits while other protected actions still request permission. The adapter
waits for the initialization response, streams text deltas, and avoids repeating the
final full assistant message. The raw control protocol is an implementation interface
used by Anthropic's SDK and should be tested when upgrading Claude. See
[headless usage](https://code.claude.com/docs/en/headless),
[stream events](https://code.claude.com/docs/en/agent-sdk/streaming-output), and
[the official SDK's control transport](https://github.com/anthropics/claude-agent-sdk-python/blob/main/src/claude_agent_sdk/_internal/query.py).

Kimi uses ACP version 1 with no client filesystem/terminal capabilities advertised;
Kimi performs those operations through its own tools. The adapter explicitly selects
ACP's `default` mode, which maps to manual permissions, before each prompt; it fails
if that mode is unavailable. Auto currently keeps Kimi's manual
approval behavior: its `--auto` flag enables unattended approval of far more than
file edits, so PandaCode does not map to it. Permission responses select an option ID
actually offered by the server. Kimi 0.26.0 is the newer Kimi Code executable, distinct
from the legacy Python Kimi CLI and its Wire protocol. See
[Kimi ACP](https://moonshotai.github.io/kimi-code/en/reference/kimi-acp),
[permission modes](https://moonshotai.github.io/kimi-code/en/guides/interaction.html),
[ACP mode mapping](https://github.com/MoonshotAI/kimi-code/blob/main/packages/acp-server/src/modes.ts),
[ACP initialization](https://agentclientprotocol.com/protocol/v1/initialization),
[prompt turns](https://agentclientprotocol.com/protocol/v1/prompt-turn), and
[permission requests](https://agentclientprotocol.com/protocol/v1/tool-calls).

The first release supports boolean tool approvals. Structured provider questions
and custom elicitation forms are not implemented. Kimi's multiple-choice questions
are cancelled rather than selecting an answer through a generic Approve button.
Other unsupported reverse requests receive explicit errors; Claude is asked to put
questions in its text response so the user can answer in the next turn. Existing CLI hooks, MCP configuration, and
provider rules remain provider-owned and can affect startup time and memory.

Run `cargo test` for parser and permission tests. Live integration tests are ignored
by default because they consume provider usage. To explicitly exercise a provider:

```sh
PANDACODE_SMOKE_PROVIDER=codex cargo test smoke_provider_from_env -- --ignored --nocapture
```

Use `claude` or `kimi` for the other providers. The test creates a temporary Git
repository, asks for one fixed token, resumes the conversation, and checks that the
provider remembers that token. It rejects all tool approval requests and validates
that the same provider session is reused. Successful output prints only the fixed
token, event count, and presence of a session ID.

Set `PANDACODE_SMOKE_MODEL` to test a specific model without modifying the user's
provider settings. Live checks on September 12, 2026 verified successful Claude
`sonnet` and Codex `gpt-5.6-sol` generation and resumption across both turns. The
configured Codex default required a newer CLI. Claude's configured default reported
unavailable usage credits. Explicit model overrides worked without changing those
settings. Kimi required authentication; that response verifies startup and error
handling but does not establish successful Kimi generation or resumption.

A read-only `model/list` query against Codex 0.150.1 returned `gpt-5.6-sol`
(catalog default), `gpt-5.6-terra`, `gpt-5.6-luna`, `gpt-5.5`, and
`gpt-5.3-codex-spark`. This catalog differs from the user's configured default;
PandaCode leaves that configuration intact and accepts explicit model IDs.

Read-only catalog checks do not consume model inference usage:

```sh
cargo test installed_claude_catalog -- --ignored --nocapture
cargo test installed_codex_catalog -- --ignored --nocapture
cargo test installed_kimi_catalog -- --ignored --nocapture
```

## Subagent activity

Delegation snapshots use `kind: "subagent"`, empty `text`, and `data` containing
`id`, `parentId`, `name`, `prompt`, `status`, `response`, `tools`, `startedAt`, and
`updatedAt`. Times are Unix milliseconds. Status is `running`, `waiting`,
`completed`, `failed`, or `stopped`. Native code namespaces provider identities by
parent run and persists child history separately from the parent's messages.

- **Codex:** the installed executable's generated app-server schema includes
  `collabAgentToolCall`, `subAgentActivity`, and child `thread/started` source
  linkage. PandaCode records those identities, routes their text/tool notifications
  into isolated parsers, and uses `agentsStates.message` to recover results when
  child notifications are absent. Completing a spawn call does not complete its
  child. Child failures/completions never terminate the parent's turn. Source:
  `codex app-server generate-json-schema --experimental --out <temporary-directory>`
  (`ItemStartedNotification`, `ThreadStartedNotification`, and
  `ThreadStatusChangedNotification`), plus the
  [official app-server documentation](https://developers.openai.com/codex/app-server).
- **Claude:** `Agent` (and legacy `Task`) tool calls establish children;
  `parent_tool_use_id` routes their streamed text and tool results. Background
  `task_started`, `task_progress`, `task_notification`, and terminal
  `task_updated.patch.status` events update the same child. Background Bash tasks
  are excluded. Final result snapshots reconcile with previously streamed text.
  Sources: [subagent protocol guidance](https://code.claude.com/docs/en/agent-sdk/subagents)
  and [official SDK lifecycle types](https://github.com/anthropics/claude-agent-sdk-python/blob/main/src/claude_agent_sdk/types.py).
- **Kimi:** identifiable `Agent` calls expose their prompt, progress, and returned
  result. The current Kimi Code ACP implementation subscribes only to the main
  agent, so live child-internal messages/tools and independent background-child
  completion are unavailable through this transport. PandaCode does not invent
  those details, parse terminal text for fake identities, or start another server.
  Calls remain correlated after ACP replaces the tool title with its description.
  Sources: [ACP session subscriptions](https://github.com/MoonshotAI/kimi-code/blob/main/packages/acp-server/src/session.ts),
  [tool notification mapping](https://github.com/MoonshotAI/kimi-code/blob/main/packages/acp-server/src/events-map.ts),
  and [Agent tool parameters](https://github.com/MoonshotAI/kimi-code/blob/main/docs/en/reference/tools.md).

A run tracks every child; there is no cap on children, and nothing is evicted. Codex
has its own limit per session (`agents.max_concurrent_threads_per_session`; past it,
spawns fail with `AgentLimitReached`), so PandaCode launches it with
`-c agents.max_threads=1024` (the older name, which every version reads; 0.144 and older
refuse to start on the new one) unless the `config.toml` in your Codex home or in `<task folder>/.codex/` sets either name
(other layers Codex reads, such as a parent folder's `.codex/` or a system config, are not checked); then your value stands, and subagents past it are refused by Codex. Each
child's preview keeps its latest 256 KiB of response and 64 tools (4 KiB input / 8 KiB
output per tool). The harness's own result to the parent is not affected by these
bounds. Consumed child frames move into the parser instead of copying potentially
multi-megabyte envelopes. Snapshots reach the window at most every 250 ms per child, a
status change at once, and storage checkpoints ongoing updates at most once per second.
Parent exit/stop and app recovery settle children still marked active.

Saved history keeps every child. `list_subagents` returns light rows (no tools, about
1 KiB of prompt and response, and `toolCount`), so opening a thread stays cheap whatever
its children weigh; `get_subagent` returns one full snapshot when a row is opened. Live
events carry full data, and a list row never replaces it. `pandacode_list_subagents`
pages by `offset` and `nextOffset`.

Claude Code keeps the run open for its background agents: while any runs, with no time
limit (known from `background_tasks_changed`, or `task_started` with `is_backgrounded`
on a CLI that sends no list; a terminal `task_notification` or `task_updated` settles
one even if no list follows). An inner agent that settles while its parent subagent is open,
foreground or background, reports to that subagent and is owed nothing; one that outlives its
parent gets its own hand-back turn. After the parent's `result`, the run waits for what is
still owed: 10 s for a settled agent's hand-back (120 s over the cloud bridge, whose
polling backs off in a network blip), the same after an empty notification `result` (no turns,
no text: Claude merged it with another notification and the turn answering both follows, recorded
2 s later; if none comes the run ends cleanly) and 15 minutes for a prompt or steer Claude has not
taken, because hooks run before that turn's first frame. `--include-hook-events` (passed
when the CLI's `--help` lists it, never over the cloud bridge) shows a UserPromptSubmit hook
starting, and the same 15 minutes apply while it runs. A background command a subagent owns
(`parent_task_id`) holds the run too, for up to 5 minutes from when it first does (a steer never restarts them, and the thread's status line says what it is waiting on), because the subagent is woken
when it ends and reports then; when it ends the short wait starts over, and the parent's own
background commands never hold. At the 5 minutes the main agent gets one plain-text turn on
stream input, naming the subagent and command and saying the report will not arrive; that
turn's `result` ends the run and the transcript notes the command was stopped, so a dev server
can never hold a run twice. If no turn starts within 120 s the run ends with the same note.
Stop works throughout. A
child's `task_progress` counts as activity for the team watchdog's silence limit.

Deterministic protocol tests cover interleaved child identities, nested linkage,
permission waiting/resumption, final-suffix recovery and replay deduplication,
background lifecycle, unrelated/stale turn exclusion, and output/count bounds.
No provider inference requests are required by these tests.

## OpenCode, GLM Coding Plan, and Antigravity

OpenCode launches `opencode acp` using ACP v1. Models come from its installed
`models --verbose` catalog with real display names, provider/model IDs, context
limits, and variant IDs. Catalog output is bounded and whitelisted so provider
headers and arbitrary options never reach the UI. Live `configOptions` are
authoritative: PandaCode selects mode, then model, then advertised reasoning effort,
waiting for each acknowledgement before sending the prompt. Session loading
suppresses replayed history, and resumption uses the advertised `resume` or
`loadSession` capability. Unsupported capabilities fail before prompting.

OpenCode's process-local `OPENCODE_CONFIG_CONTENT` sets Standard to approval for
actions with read/search allowed; Auto edits also allows edits; Plan denies
non-read actions; Full access allows actions. The selected built-in `build` or
`plan` agent gets the same policy override, including on resumed sessions. No
OpenCode configuration files are rewritten.

GLM uses Claude Code's existing bidirectional streaming protocol with Z.AI's
`https://api.z.ai/api/anthropic` endpoint. Its default is `glm-5.3`; the other
choices are documented Coding Plan model IDs, not fictional Claude aliases.
Legacy Coding Plan IDs (`glm-5.2`, `glm-5.1`, `glm-4.7`) are routed server-side
to current models, so the picker lists the current lineup — `glm-5.3`,
`glm-5.3-flash`, their `[1m]` variants, and the still-advertised
`glm-5-turbo`. Model
availability depends on the user's Z.AI plan; custom IDs remain available. Claude's
normal model catalog cannot advertise Z.AI plan entitlements, so this picker uses
the published Coding Plan list and does not claim measured context/effort metadata.
Explicit `--model` choices override the default environment value.

**GLM settings isolation:** Claude settings-file environment values override
inherited shell environment. Therefore GLM uses `--setting-sources ""` and
non-secret command-line settings to prevent user/project Claude credentials or
endpoints replacing the Coding Plan connection. It does not inherit those settings
files' hooks/plugins/permissions; PandaCode's explicitly supplied MCP tools remain
available. Claude-managed enterprise policies still apply. The key is never
written into argv or a settings file; it is resolved from PandaCode's secrets store or
`ZAI_API_KEY`. Competing Anthropic/cloud auth variables are removed, and Claude's
subprocess credential scrubbing is enabled.

Antigravity prefers Google's standalone `agy` CLI (1.4+, currently 1.5.x) and
starts its ACP server with `agy acp --process-per-session` to enable HTTP MCP
for PandaCode tools. When `agy` is not found, PandaCode falls back to the legacy
`agy_acp_server.par` (`agy_acp_server.exe` on Windows) from the old ACP registry
zip. Either executable can be selected in Settings; an executable override named
`agy` starts the same way, and the override always wins. The executable and
provider sign-in must already be installed. ACP initialization/session metadata
supplies its model labels and supported controls; image, HTTP MCP, resume, and
planning support are checked explicitly. No private API, unofficial adapter, or
browser-cookie authentication is used. Antigravity's own policy applies, with ACP approval
requests shown in Standard; Auto edits approves explicit edit requests and Full
access runs the `agy` CLI in its Auto mode (passing `--dangerously-skip-permissions`)
and approves offered one-time permissions. When resuming a session fails because
the server no longer has it, PandaCode retries with `session/load` (when
advertised), then starts a fresh session and notes that in the task's status.
Structured questions are not
auto-selected. Modes not advertised by the server are not invented. A task
whose approval mode the server does not advertise does not start: agy 1.5.7+
opens new sessions in Auto, so running it in agy's own default mode would
approve more than the task allows. The task reports that and what to do: run
`agy update` in a terminal outside PandaCode (or use its official installer), or
select the agy CLI instead of the standalone ACP server, which is older and
advertises no mode. A one-click update in Settings also runs `agy update`, which
installs the latest version Google serves rather than the release the update check
showed ([agent-updates.md](agent-updates.md)). On the other ACP harnesses, when the server advertises no Plan counterpart, a Plan task
still runs in the server's current mode, with PandaCode prefixing the read-only
brief, declining state-changing permission requests and naming that mode in the
status line; Accept edits and Full access fall back the same way with the same
note. A fallback is refused when the server's current mode looks more
permissive than the chosen one (an edit or bypass mode for Plan or Standard, a
bypass mode for Accept edits).

### Antigravity MCP tool schemas

Antigravity's model-facing translator cannot represent long enums, arrays of
objects, or some validator keywords, and a tool whose schema carries them is
dropped from the model's list silently. PandaCode serves it a reduced subset:
long enums become strings with the choices in the description and object arrays
become string arrays whose descriptions name the fields. PandaCode still
validates every argument against the full catalog, and only the wire schema is
reduced. A status line names the tools whose schemas were simplified, so nothing
goes missing unnoticed. Because `pandacode_dispatch_workers` and the other team
tools no longer disappear, worker dispatch and Council reviews work in
Antigravity sessions. Other harnesses receive the catalog unchanged.

**Connection check.** In Settings, expand Antigravity's installation details and
choose **Check connection**. This separately verifies ACP initialization and an
empty session, reports a required sign-in or failed startup, and allows retry. It
does not send a prompt, sign in automatically, or verify model quota. A detected
executable alone is never presented as a verified connection. Like the model
list, the check runs on the default account; a named connection is checked by a
task that uses it.

ACP model discovery allows up to 60 seconds for cold startup. Successful metadata
is cached for five minutes by executable identity and shared with slash-command
discovery. Default-only results do not overwrite a known catalog; explicit
refresh invalidates both native and UI caches, including older pending results.
During an Antigravity turn, startup, session creation/resumption, setting changes,
and waiting for the response have separate status messages.

Both ACP adapters stream text/tool/usage updates, publish available slash commands,
route explicit approval responses using offered option IDs, and preserve task
context across restart. They advertise no client filesystem or terminal capabilities:
those actions run through each harness's own tools. Provider metadata discovery
sends no inference request; ACP-only metadata discovery can create an empty
harness session.

Verified interfaces (2026-09-16): [OpenCode ACP](https://opencode.ai/v2/docs/cli/acp/),
[OpenCode models CLI](https://dev.opencode.ai/docs/cli/#models),
[OpenCode permissions](https://opencode.ai/docs/permissions/),
[ACP session configuration](https://agentclientprotocol.com/protocol/v1/session-config-options),
[Z.AI Claude setup](https://docs.z.ai/devpack/tool/claude),
[Claude environment precedence](https://code.claude.com/docs/en/env-vars#precedence),
[official Google ACP registry entry](https://raw.githubusercontent.com/agentclientprotocol/registry/refs/heads/main/antigravity-acp/agent.json),
and [Antigravity authentication](https://antigravity.google/docs/ide/extensions).

## MiMo Token Plan

Xiaomi's MiMo models reach PandaCode the same way GLM does: through the installed
Claude Code, pointed at MiMo's Anthropic-compatible endpoint with a MiMo key
(documented at https://mimo.mi.com/docs/en-US/tokenplan/integration/claudecode).
The Token Plan is a fixed subscription with a dedicated cluster per account —
`https://token-plan-{cn|sgp|ams}.xiaomimimo.com/anthropic`, keys `tp-…` (individual) or
`ttp-…` (team); the pay-as-you-go API is `https://api.xiaomimimo.com/anthropic` with
`sk-…` keys. Settings → Agents → Provider connections has one MiMo card: a cluster
picker (the four endpoints above, nothing free-form — the URL is shown for the chosen
one) and the key. The key goes into PandaCode's secrets store under its own account
(`mimo-token-plan`) or comes from `MIMO_API_KEY`; the cluster choice is a plain
setting (`mimoEndpoint`). Unknown cluster IDs are dropped on load and refused on save.

A MiMo task cannot start until a cluster is chosen and a key exists; both errors name
the setting to fix. The launch mirrors GLM's isolation: `--setting-sources ""` plus a
process-local `--settings` block that fixes `ANTHROPIC_BASE_URL`, blanks
`ANTHROPIC_API_KEY`/OAuth/cloud variables, sets the Sonnet/Opus slots to
`mimo-v2.6-pro` and the Haiku slot to `mimo-v2.6-flash` (background work at a third of
the credit cost), and enables `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC` as MiMo's
guide recommends. The key travels only in `ANTHROPIC_AUTH_TOKEN`, never in argv, and
`ZAI_API_KEY`/`MIMO_API_KEY` are scrubbed from the child. Slash-command discovery and
the harness console use the same flags. Everything else — streaming, approvals,
`--permission-mode`, effort, resume, MCP tools, image blocks — is Claude Code's normal
stream-json protocol.

The picker lists the documented plan models (`mimo-v2.6-pro`, its `[1m]` 1M-context
variant, `mimo-v2.6-flash`, and the V2.5 pair that retires on October 21, 2026) with
descriptions only; MiMo publishes no per-plan entitlements, so no context or effort
metadata is claimed and custom IDs stay usable. Endpoints and models verified against
the MiMo docs on 2026-09-22.

## DeepSeek Harness

DeepSeek Harness reports one `reasoning_effort` option in ACP's `thought_level`
category. PandaCode offers those reported choices for every named DeepSeek model,
including API-key and DeepSeek Account models. The picker preserves each model's
full invocation ID. Before prompting, PandaCode selects the model, then applies
the effort from the session's updated `configOptions`.

## Grok Build

xAI's Grok Build CLI (`grok`, installed with `curl -fsSL https://x.ai/cli/install.sh | bash`)
exposes ACP v1 on `grok agent stdio`, which PandaCode drives with the shared ACP
adapter. The launch line is `grok --no-auto-update --permission-mode <mode> agent
[--always-approve] [--model ID] [--reasoning-effort E] stdio`: global flags precede
`agent`, agent flags precede the `stdio` transport, and the permission mode
overrides whatever the user's `~/.grok/config.toml` saved for the TUI (a saved
`always-approve` would otherwise silence every prompt).

**Sign-in.** Grok Build requires `authenticate` before any session call, even with
cached credentials. PandaCode picks the advertised `defaultAuthMethodId` (normally
`cached_token`, backed by `~/.grok/auth.json`) and only then sends `session/new`
or `session/resume`. Without a cached method, or when it fails, the turn stops with
“Grok Build is not signed in. Run `grok login` in a terminal, then send again.” No
browser sign-in is ever triggered from the app.

**Models and effort.** `initialize` returns `_meta.modelState` with every model, its
`totalContextTokens`, and its reasoning efforts (`low`…`xhigh`, with the default
marked), so discovery never creates a session. `session/new` also returns
`configOptions` (`model`, `reasoning_effort` in the `thought_level` category), and the
adapter applies the chosen model and effort through `session/set_config_option`
before prompting; the same values ride the launch flags so a resumed session that
does not re-advertise options keeps them. Custom models from `config.toml` appear
with their configured names.

**Approvals.** Standard → `--permission-mode default` (Grok asks through
`session/request_permission`; PandaCode shows the request). Accept edits →
`acceptEdits` plus automatic approval of `edit` requests. Full access →
`bypassPermissions` with `--always-approve`. Grok's ACP agent has no read-only
session mode, so **Plan mode** launches in `default` mode, prefixes the prompt with a
read-only instruction, allows requests the agent marks `read_only` (or of kind
`read`/`search`/`fetch`/`think`), and declines everything else with the offered
`reject_once` option, noting “Plan mode declined: …” in the activity stream.

**Turn data.** Streaming text arrives as `agent_message_chunk`; reasoning arrives as
`agent_thought_chunk` and is summarized as a single “Reasoning” status per stretch
rather than echoed. Every `session/update` carries `_meta.totalTokens` (the context
currently held), which feeds the context indicator against the active model's
`totalContextTokens`; `_x.ai/session_notification` `model_changed` keeps the active
model current, and the `session/prompt` result's `_meta.totalTokens` closes the turn.
Other `_x.ai/*` notifications (queue, settings, announcements, hooks) are ignored.
Tool calls, diffs, slash commands (`available_commands_update`, including installed
skills), HTTP MCP for PandaCode tools, cancel, and resume all use the common ACP paths.

**Not yet.** The agent advertises `promptCapabilities.image: false`, so the composer
offers documents and folders but refuses images for Grok tasks with a note; the
mockup sketcher is hidden for them. Slash-command discovery and the harness console
(`grok --resume <id> --permission-mode …`) follow the same flags; `plan` maps to the
TUI's native plan mode there.

Verified against `grok` 1.0.30/1.0.40 on 2026-09-21 by driving `grok agent stdio`
directly; the recorded frames back the unit tests in `providers/acp.rs`, and an
ignored smoke test (`installed_grok_negotiates_settings_without_prompt`) replays the
real handshake up to the prompt boundary without spending tokens.

## Command Code

Command Code (`command-code`, installed with `npm i -g command-code`, Node 22 or
newer) exposes ACP v1 on `command-code acp` — the transport OpenCode also uses — so
PandaCode drives it with the shared ACP adapter. The launch line is
`command-code acp`. Its npm package also ships the aliases `cmd`, `commandcode` and,
on Windows, `cmdc`; PandaCode looks for `command-code`.

**Sign-in.** Command Code keeps its own login (`command-code login`, stored in
`~/.commandcode/auth.json`). A key saved in Settings → Agents, or
`COMMAND_CODE_API_KEY`, authenticates the same account and is injected into the ACP
process; the CLI reads the environment variable ahead of its own file, so a key-only
setup never needs the CLI login. The same key also authenticates Command Code's
Provider API. With neither, `session/new` fails with ACP `-32000` and the turn stops
with “Command Code is not signed in. Run `command-code login` in a terminal, or save
an API key in Settings → Agents, then send again.”

**Multiple accounts.** Command Code has an **accounts** card in Settings → Agents →
Providers, the same shape as Claude Code's and Codex's: one row per account with its
own usage, **Add account** to create one, and a per-task account choice in the task's
actions menu. An account is a named connection, and **Add account** opens the
connection form rather than creating a folder. The form has a **Command Code API key**
field; the value is stored as a Secret and is what makes the account distinct. Exactly
one Command Code account may use the default `command-code login`. Saving a second
account without its own key is refused with “Only one Command Code account can use the
default command-code login. Give this account its own Command Code API key.”
`command-code login` is a browser OAuth flow, but it always writes
`$HOME/.commandcode/auth.json` and Command Code has no config-folder override, so
PandaCode cannot give two accounts separate CLI logins; a second account needs its own
key. A task uses its connection's account; the globally saved key is only the fallback
for tasks without a connection key.

Command Code accounts are **not pooled**. The card has no pool switch and no browser
sign-in, because pooling needs a mid-run usage-limit event and a local harness session
to carry to another account, and Command Code provides neither. `MULTI_ACCOUNT` in
`account_pool.rs` lists the harnesses that show accounts; `POOLED` lists the two that
may also rotate automatically.

**Usage.** With a key saved in Settings → Agents or `COMMAND_CODE_API_KEY`, the Usage
dialog reads Command Code's own billing endpoints (`/alpha/billing/credits` and
`/alpha/usage/summary` on `api.commandcode.ai`) and shows the rolling 5-hour and
weekly limits with their reset times. Each limit states its absolute amounts, not
only the percentage — `1.30 of 14.00 used · 12.70 left`.

**One account, two credit buckets.** Command Code bills a single account from two
buckets, always in this order: the plan's included allowance (`monthlyCredits`,
covered by the subscription) is drawn first at no extra cost, then pay-as-you-go
top-up credits (`purchasedCredits`) cover overflow — a run past a rolling cap, or a
model the plan does not include. Both flow through the same account and the same API
key, with no endpoint or setting to switch, so this is **not** several accounts and
needs no switching in PandaCode. The Usage dialog keeps them apart (`Included
credits`, `Top-up credits`) instead of summing them, because the summed figure hides
the state that matters: when the allowance is spent and a top-up is now paying. When
the allowance is nearly gone and no top-up is available, the card says so — a run
past the cap will pause until credits are added in Command Code Studio. Usage is read
per connection with that connection's key.
The key is the only thing sent, both requests are read-only, and no response text
is echoed. A CLI-only login (`~/.commandcode/auth.json`) is not read, so that setup asks for a key; the API's
alpha endpoints may change without notice.

**Plans.** The plan is a property of one account, read from the billing API
(`planId`), not a separate credential: Go (10 credits), GOAT (70), Pro (30/80),
Provider (15), Max (150), Ultra (300) and Teams Pro (40). Go and GOAT reach
open-source models only; the other plans also reach premium ones. PandaCode does not
show the tier beside Command Code accounts. A GOAT account is one account in a named
connection, so several accounts each keep their own key and their own usage.

**Models and effort.** `session/new` returns `configOptions` (`model`, and `effort`
in the `thought_level` category) with display names and descriptions, so discovery
opens an empty session and never prompts. The adapter applies the mode, then the
model, then the advertised reasoning effort, waiting for each acknowledgement before
sending the prompt. ACP reports reasoning efforts for the model the session currently
holds, so they are attached to that model only, and the catalog is whatever the
account's plan can reach (Command Code's own models plus any BYOK providers).

**Approvals.** Command Code's ACP modes are its permission modes, so each PandaCode
choice maps onto one directly: Standard → `default`, Accept edits → `auto-accept`,
Plan → `plan` (read-only: no edits or commands), Full access → `bypass`. A mode the
server stops advertising fails the turn instead of silently running in a different
one; plan mode needs no prompt prefix, because the harness enforces it. When the model
ends a plan with `exit_plan_mode`, PandaCode shows the harness's approval as
"Implement the plan?"; approving switches the task back to the permission mode it had
before Plan mode. A harness mode update (`current_mode_update`) is mirrored into the
task's stored mode.

Leaving plan mode is a permission request, not a tool call: `exit_plan_mode` asks
`session/request_permission` with a `kind: "other"` call and offers two options that
are both `kind: "allow_once"` ("Yes, auto-accept edits" and "Cancel"). That shape is
indistinguishable from a structured question by option kind alone, so PandaCode
recognises it only from the exact question text the CLI sends for this prompt
(`Exit plan mode and begin implementation?`, or `Plan ready for review. Begin
implementation?` for `plan_review`), with the `Exit Plan:` / `Plan Review:` header and
that Yes/Cancel pair. Approving selects the "Yes" option and declining selects
"Cancel". A real `ask_user_question` keeps the generic handling even if a model titles
it "Plan Review" and offers "Yes, …" and "Cancel" options.

**Turn data.** Streaming text, tool calls, context usage (`usage_update`), slash
commands (`available_commands_update`, including installed skills), cancel, resume
(`session/resume`) and HTTP MCP for PandaCode tools all use the common ACP paths.
`loadSession` is advertised, so a task keeps its native session across turns.

**Not yet.** The harness console is not offered for Command Code, and a mid-turn
message stays queued: its ACP server refuses a second prompt while a turn is running,
so there is no steering path to hook into.

Verified against `command-code` 1.87.1 on 2026-10-22 by driving `command-code acp`
directly; the recorded frames back the unit tests in `providers/commandcode.rs`, and
an ignored smoke test (`live_command_code_lists_models`) reads the real catalog
without spending tokens.

## Cline

Cline (`cline`, installed with `npm i -g cline`) exposes ACP v1 with
`cline --acp`, so PandaCode drives it with the shared ACP adapter. The npm package's
`bin/cline` is a Node launcher for a bundled native binary. On Windows the npm
`cline.cmd` shim resolves to that declared entry. Official docs: [CLI overview](https://docs.cline.bot/usage/cli-overview), [TUI](https://docs.cline.bot/usage/tui), and [ACP](https://docs.cline.bot/usage/acp).

**Sign-in.** Cline keeps its own sign-in (`cline auth`: Cline, ClinePass or a ChatGPT
subscription), or reads `CLINE_API_KEY` from the environment. Without either,
`session/new` fails with ACP `-32000` (“Authentication required: Call authenticate
before starting a session”), and the turn stops with “Cline is not signed in. Run
`cline auth` in a terminal, then send again.” PandaCode never starts Cline's browser
OAuth itself.

**Models and effort.** `session/new` returns `configOptions` (`provider`, `model`,
`mode`, boolean `auto_approve`), so discovery opens an empty session and never
prompts. The `provider` option shares the model category, so the adapter matches
options by ID first. There is no ACP effort option. The effort is the launch flag
`--thinking none|low|medium|high|xhigh`, offered for every model.

**Approvals.** See [approvals](approvals.md): Plan → `plan`, everything else → `act`.
Full access adds `--auto-approve true`.

**Terminal console.** Opening the terminal console launches Cline's interactive TUI (`cline -i`), preserving the task's model, mode (`--plan`, `--auto-approve true` for Full access, or `--auto-approve false` for approval modes), and reasoning effort (`--thinking <level>`). Resuming an existing task in the console passes `--id <session-id>`.

**Capabilities and MCP.** Settings → Tools & add-ons inspects Cline's MCP configurations from `~/.cline/data/settings/cline_mcp_settings.json`, `~/.cline/cline_mcp_settings.json`, `~/.cline/mcp_settings.json`, and project-level `.cline/cline_mcp_settings.json` and `.cline/mcp_settings.json`. Custom skills are detected from `~/.cline/skills`, `.cline/skills`, and compatibility roots (`.clinerules/skills`, `.claude/skills`).

**Updates.** Checked through the official npm registry (`npm:cline`).

**Turn data.** Streaming text, thoughts, tool calls with `rawInput`/`rawOutput`,
cancel and `session/load` (resume) use the common ACP paths. Cline can load a
session only after it has received a prompt. It has no `session/resume`.

**Not available from Cline's ACP server (3.0.73).** Images: `image: true` is
advertised, but the prompt keeps only text blocks, so screenshots are sent as
file paths that its `read_files` tool opens. Cline ignores the ACP `mcpServers`
list and does not advertise HTTP MCP, so PandaCode tools reach it another way (below).
There are also no `available_commands_update` (slash commands), no `usage_update`
(context meter) and no usage limits. Mid-turn messages stay queued.

**PandaCode tools.** For a run that has PandaCode tools (titles, run/preview, team
tools), PandaCode writes a per-run settings file and points `CLINE_MCP_SETTINGS_PATH`
at it. The file holds your Cline MCP servers (read from where Cline looks, unchanged;
a file that can't be parsed counts as empty, and those servers are then missing for
that run) with PandaCode's own server over them, as direct HTTP to its loopback host
(`http://127.0.0.1:<port>/mcp`). No package is downloaded. Your own settings file is
never written, and anything Cline saves to its MCP settings during the run is
discarded with the copy. The run's bearer token is only in that file: mode 0600, in
a private `cline-mcp/<uuid>/` folder under PandaCode's app data, never in arguments
or environment values. The folder is removed at run end; one a crash leaves behind
is swept at a later startup once it is a day old, and its token died with the run.
Cloud runs can't reach the loopback host, so they keep the startup error when they
require the tools. Tools limited to the task's own state (titles, change tracking,
team and schedule tools) skip Cline's permission prompt, as they do on Claude; others
keep the normal approval. `CLINE_MCP_SETTINGS_PATH` is undocumented Cline behaviour:
a Cline that stops reading it would run without PandaCode tools rather than fail at
startup. To check it: `cargo test --lib live_cline_calls_pandacode_tools -- --ignored`
(sends one short prompt on a free model).

Verified against `cline` 3.0.73 on 2026-10-22 by driving `cline --acp`
directly, and the tools route against 3.0.74 on 2026-11-04. The recorded frames back the unit tests in `providers/cline.rs`, and
an ignored smoke test (`live_cline_lists_models`) reads the real catalog without
spending tokens.

## Devin CLI

Devin CLI (`devin`; install with `curl -fsSL https://cli.devin.ai/install.sh | bash`
or `brew install --cask devin-cli`) serves ACP v1 with `devin acp`, so PandaCode
drives it with the shared ACP adapter (`providers/devin.rs` holds its quirks). When
`devin` is not on PATH, PandaCode also finds the copy bundled with Devin Desktop
(`Devin.app/Contents/Resources/app/extensions/windsurf/devin/bin/devin`). Official
docs: [quickstart](https://docs.devin.ai/cli) and [`devin acp`](https://docs.devin.ai/cli/reference/commands).

**Sign-in.** Devin keeps its own sign-in (`devin auth login`, or `WINDSURF_API_KEY`).
PandaCode never calls ACP `authenticate` and never starts Devin's browser login.
Devin Desktop's terminals export `ACP_BACKEND`, which makes `devin acp` ignore the
CLI sign-in and wait for host credentials, so PandaCode removes it from the
environment of every Devin process (tasks, discovery and the console). Without a
sign-in, `session/new` fails with ACP `-32000` (“ACP host has not authenticated…”)
and the turn stops with “Devin is not signed in. Run `devin auth login` in a
terminal, then send again.”

**Models and effort.** `session/new` returns `configOptions`: `mode`, `model`
(about 110 models, about 60 of them Fusion pairs, each with
`_meta["cognition.ai/supportsImages"]`), `thought_level` and sometimes `speed`. The
efforts belong to the current model only and differ per model (for example
`medium/high/max` for SWE-2, `none`…`max` for GPT-6 Sol), so discovery opens two
processes with four empty sessions each, switches every regular model once to read
its `thought_level`, and then deletes the sessions so they never appear in Devin's
history. That takes about 2.5 s for the whole catalog, sends no prompt and runs no
inference; the result is cached for five minutes. Fusion pairs are listed without
an effort slider: switching to one takes about a second, and their efforts do not
always match either model's, so a run keeps the effort Devin has saved. A model
marked text-only shows “Text only”, and a task with images on such a model stops
before the prompt. The picker shows the task's model, recent models and Devin's own
top entries; search covers the whole catalog. Custom model IDs are not offered,
because Devin accepts only the values it advertises.

**Approvals.** Standard → Devin's Code mode (`accept-edits`: edits inside the project
apply, commands Devin does not judge safe ask). Devin has no mode that asks before
edits, so Accept edits is not offered separately (a task already in it also runs in
Code mode). Plan mode → `plan`: Devin investigates, writes its plan to
`~/.devin/plans/` and ends with an `exit_plan_mode` request, which PandaCode shows as
“Implement this plan?”; approving chooses `plan_accept_edits`, never
`plan_bypass`. Full access → `bypass`, and any request that still arrives is answered
`allow_once`. Approving a request always chooses `allow_once`: the standing grants
Devin offers (this session, this project, all projects, switch to bypass) are never
chosen. Devin's permission requests carry only the tool call ID, so the approval text
is built from `_meta["cognition.ai/editableCommand"]` (“Run `…`?”) or the tool's title.

**Fewer round trips.** Devin saves the mode, model and effort on its session, and
`session/load` reports them, so a resumed task sends `session/set_config_option`
only for a setting that changed. A follow-up on the same model usually goes straight
to `session/prompt`. `session/load` replays the conversation before it answers; that
replay is ignored, because the transcript already holds it.

**Steering.** Devin advertises `cognition.ai/midTurnPrompts`: a second
`session/prompt` during a turn joins it, and both requests answer when the turn
ends. Steering is therefore live, as for OpenCode.

**Turn data.** Text, thoughts, tool calls (kind `execute`, `edit`, `switch_mode`…),
cancel, images (`promptCapabilities.image`), HTTP MCP for PandaCode tools, and
`usage_update` for the context meter use the common ACP paths. Usage frames tagged
`_meta["cognition.ai/subagent_context"]` describe a subagent's context and are
ignored. Devin's `cognition.ai/*` notifications (titles, status, turn stats) are not
used. Plan limits are not exposed over ACP.

**Commands.** Devin advertises its slash commands and skills with
`available_commands_update`. `/login`, `/logout`, `/ask`, `/plan`, `/code`, `/bypass`
and `/normal` are hidden: the account stays with the CLI, and modes with PandaCode's
mode picker (`/bypass` would widen approvals). Command discovery deletes its session
too.

**Terminal console.** The console opens Devin's REPL with `--permission-mode
accept-edits` (Standard) or `dangerous` (Full access), the task's `--model`, and
`--resume <session-id>` for an existing task: ACP sessions and REPL sessions are the
same. The REPL has no Plan permission mode, so a Plan task asks you to use task chat
or `/plan`.

**Updates.** Devin updates itself (`devin update`, Homebrew, or with Devin Desktop),
so Settings shows a manual update link.

Verified against `devin` 3000.11.216 on 2026-10-25 by driving `devin acp` directly
(initialize, `session/new`, `session/load`, model switches, a Code turn, a rejected
command, a Plan turn and a live steer). The recorded frames back the unit tests in
`providers/devin.rs`, and an ignored smoke test
(`installed_devin_lists_models_with_efforts`) reads the real catalog and command list
without sending a prompt.

## ZCode

ZCode (z.ai's coding CLI, installed to `~/.local/bin/zcode` by its install script;
without it on PATH, PandaCode uses the CLI bundled with the ZCode desktop app —
`/Applications/ZCode.app` on macOS, `%LOCALAPPDATA%\Programs\ZCode` or
`%ProgramFiles%\ZCode` on Windows, `/opt/ZCode` on Linux)
has no ACP mode; PandaCode drives its own `zcode app-server` protocol instead —
newline-delimited JSON on stdio with no handshake and no transport auth, so the
process is trusted like any local CLI. Each run spawns one `zcode app-server` and
speaks `session/create` → `session/subscribe` → `session/send`, mirroring how the
ZCode desktop app drives the same binary.

**Launch.** When running the desktop app's bundled CLI (`…/glm/zcode.cjs`),
PandaCode launches it on the app's own Electron binary (`ELECTRON_RUN_AS_NODE=1`).
Since ZCode 3.18.2 moved `zcode-builtin.json` out of the CLI's default lookup
paths (`provider/` beside the script, or five directories up), PandaCode checks
those paths first and, when neither exists, locates the app's `zcode-builtin.json`
(first `<resources>/config/provider/`, then a bounded search three directory
levels below `<resources>` that visits at most 512 directories per level in sorted
order, skips `node_modules` and does not follow symlinks)
and passes it as `ZCODE_BUILTIN_PROVIDER_CONFIG_FILE`. A non-empty value already
present in the inherited environment or in Settings → ZCode → environment wins.
Since ZCode 4.0 the built-in and personal provider config paths must be supplied
as a pair — its runtime refuses to start with exactly one of them — so PandaCode
pairs the builtin variable with `ZCODE_PERSONAL_PROVIDER_CONFIG_FILE` whenever
the builtin side is set (by PandaCode or by the environment): the personal file
is looked up under the same data base dir the desktop app resolves (the
`dataBaseDir` it saves in `~/.zcode/v2/setting.json`, then `ZCODE_DATA_BASE_DIR`,
then home — first base that holds `.zcode/v2/provider_config.json`), falling back
to `~/.zcode/v2/provider_config.json` itself so a fresh install still gets the
pair. An inherited personal value is never overridden, and when neither side is
set (older CLI layouts whose own lookups work) both variables stay unset.

**Sign-in.** ZCode owns its authentication; sign in once with `zcode` in a terminal.
PandaCode never handles credentials. If the account is not signed in, the turn stops
with “ZCode requires sign-in. Run `zcode` in a terminal and sign in, then send again.”

**Models and effort.** Model discovery opens a throwaway session and reads the
catalog from the `session/create` snapshot (`settings.model.available`), never
sending a prompt. Positive catalogs are cached for five minutes and cleared by
Refresh. Discovery drains stderr from spawn and reports cleaned causes on early
exit or timeout (ANSI stripped, credential-looking lines omitted, and values of
8+ characters from Settings → ZCode → environment redacted, or 4+ for secret-like
variable names), with a dedicated
message when `zcode-builtin.json` / `Built-in Provider Config` is missing, and a
failure that points at ZCode's provider configuration and sign-in when the
create snapshot lists no available models at all — that empty catalog is the
symptom of a misconfigured provider setup, not a working default. Up to
50 stray non-JSON stdout lines are skipped; a pre-JSON early exit (other than
that missing-config cause) retries once within one shared 20 s deadline. A unique
entry label stays the model id, while labels that repeat across providers get the
id `providerId/modelId` and the name `label (provider label)`; a saved bare label
resolves to the entry the session already uses when it carries that label, else
the first match. The `default` choice delegates to whatever the CLI has
configured, and a configured thinking level is sent with `default` only when the
session's current model lists it (or is absent from the catalog). Selected model and thinking level are applied
with `session/setModel` / `session/setThoughtLevel` and verified against the
returned snapshot — a model the server refuses fails the turn instead of silently
running in a different one.

**Approvals.** See [approvals](approvals.md): Plan → `plan`, Standard → `build`,
Accept edits → `edit`, Full access → `yolo`. On CLI 3.18.2 `"plan"` is no longer
a session mode value (its execution state is `build`, `edit`, `yolo`, `guarded`,
or `auto` plus a plan flag the snapshot does not expose), so an error-free
`session/setMode` reply reporting `build` for a `plan` request counts as applied;
any other mismatch still fails the run. A resumed Standard session re-applies
`build` to clear that hidden plan flag. Permission requests arrive as
`interaction/requestPermission` reverse requests with ready-made response objects;
PandaCode answers with the offered `allow`/`deny` response, never inventing a
standing grant. In Full access, a request that offers a one-time allow is answered
with it automatically; one that offers only a lasting allow (such as `allow_project`)
asks a person instead, and a team worker declines it with a plain deny (no offered
deny option is needed). Sessions use deferred persistence, so captures and failed starts
leave nothing in the user's ZCode history; `session/resume` keeps a task's session
across turns.

**Turn data.** Streaming text and reasoning deltas (`model.streaming`), tool calls
(`tool.updated`), per-turn token usage (`turn.completed`) and titles all come from
the `session/event` stream; the event type is read from `params.type` (with
`payload.type` as fallback for older builds). On 3.18.2 `tool.updated`/`scheduled`
omits tool arguments, so tool rows take their input from `model.streaming` with
kind `tool_call`. In `turn.completed`, `usage.inputTokens` already includes
`cacheReadTokens`, so context used is `inputTokens`. A busy session queues a
second message server-side, so steering holds for the next turn.

**Subagents and checkpoints.** `subagent.lifecycle` (spawned/stopped) is shown
in the existing subagent panel via the Agent-tool observer. `checkpoint.created`
is a status line with the checkpoint id. Compaction is the discovered `/compact`
command (see slash-command discovery). Extra folders (`additionalDirectories` on
create) wait on a task having extra roots to pass; this checkout has none yet.

**Slash commands.** Discovery opens a throwaway deferred session and reads
`slashCommands` from the `session/create` snapshot (builtins include `/goal` and
`/compact`, plus the user's custom commands). A live create or resume publishes
the same list so the composer `/` menu stays in sync. `/compact` is sent as an
ordinary prompt, which the server already handles.

**Usage.** Per-turn token totals come from `turn.completed` and show in the
transcript. Coding Plan quota (Lite, Pro, Max credits) is desktop account state
and is not on the session protocol; the Settings usage card says so.

**Images.** Image input is per model (`properties.inputFormat.supportsImage` on
the catalog entry). GLM-5.3-Flash reports it; GLM-5.3 does not. The composer
refuses images on a text-only model with a note, and the run checks the same
catalog flag before reading any image (`providers/attachments.rs::check_model_input`),
so a phone, remote or scheduled send cannot bypass it; the Default choice, an
unknown model id or an unreadable catalog refuse images too. `session/send` carries
accepted captures as `attachments` (`kind: image`, PNG `dataBase64`). Disabled
catalog entries stay in the picker, greyed out, with their `disabledReason`.

**Not yet.** Interactive questions (`interaction/requestUserInput`) decline with a
note so the turn continues; the harness console is not offered. The protocol is
ZCode's private surface and evolves with the CLI — frames are parsed defensively
(unknown events ignored, unknown reverse requests answered `-32601`) and pinned
per recorded version.

ZCode can lead and join agent teams. A fresh session carries the host-tools MCP
server inline in `session/create` (`mcpServers`, one entry from
`mcp_host::zcode_config`: loopback HTTP, the same bearer the other harnesses use,
`isolation: "session"`, `alwaysLoad: true` so ZCode does not defer the tools
behind its tool search). The `session/resume` schema accepts `mcpServers` but
its handler ignores them (verified on 0.18.3), and `session/update` is not
implemented, so a resumed session still pushes the run's fresh
server through `mcp/list` in `connect` mode (recorded 2026-11-13 against CLI
0.17.1). A required fresh session — a team worker, or a solo task whose tools
are required — sends that same check before the prompt. An unreachable server
does not fail `session/create`, and a subscribe reply can arrive first, so the
prompt waits until the check settles. An optional fresh bridge (title
suggestions) stays inline and does not wait on `mcp/list`. When the check
fails, a required run stops with a clear message and an optional bridge drops
out quietly.

ZCode negotiates MCP revision 2026-07-28. It probes HTTP servers with
`server/discover`, and `tools/list` / `tools/call` results must carry
`resultType: "complete"` plus `ttlMs` and `cacheScope`. `mcp_host` answers
accordingly for every harness, including those fields on `server/discover`.
`ttlMs: 0` means immediately stale, so a client does not replay a host-tool
call. The listed tools are this run's host catalog (name, description and input
schema only) — the same catalog the other harnesses receive, not a wider one.
A request may send `MCP-Protocol-Version: 2026-07-28`; that header is accepted
alongside `2025-06-18` and `2025-03-26`, and `initialize` echoes it. The CLI
bundled with an older ZCode.app may reject the create's `mcpServers` key with
its own schema error — the bridge is recorded from 0.17.1, and the CLI tracks
the installed app.

Verified against the CLI bundled with ZCode.app (user-agent `ZCode/3.16.3`) on
2026-10-25 by driving `zcode app-server` directly (create, subscribe, two turns,
a permission round-trip, mode/thought switches, usage and resume). The recorded
frames back the unit tests in `providers/zcode.rs`, and an ignored smoke test
(`installed_zcode_lists_models`) reads the real catalog without sending a prompt.

Re-verified without a prompt against the CLI bundled with ZCode.app 3.17.2 on
2026-11-03 (`installed_zcode_snapshot_capabilities`, also ignored): the create
snapshot now also carries `slashCommands` (name, description, input hint,
source; builtins include `/goal` and `/compact`), `todos` and a `projection`
(live context use against the window, pending permissions, active tool calls).
Catalog entries carry `description`, `maxOutputTokens`, a `disabledReason` and
`properties.inputFormat` (`supportsText`/`supportsImage`/`supportsVideo`/
`supportsAudio`/`supportsPdf`); PandaCode reads only `supportsImage` from it
(`supportsPdf` is not consumed — there is no PDF input). Image support is per
model (GLM-5.3-Flash reports it, GLM-5.3 does not). The entry schema is strict and has no speed or
service-tier field: the GLM Coding Plan sells speed per plan, never per model, so there is no
ZCode equivalent of Codex's per-model speed tiers to select. `session/create`
also accepts `mcpServers` (stdio or http/sse entries), `additionalDirectories`
and tool allow/deny lists, and `session/usage` answers session token totals
(input, output, reasoning, cache creation and read, request and error counts);
a fresh deferred session may answer session-not-found there until its first
send. Coding Plan quota itself is the desktop app's account state and is not
exposed on this protocol. Event names during a real turn were not re-recorded
(no prompt was sent), so streaming frames stay pinned to the 3.16.3 recordings.

Re-verified on 2026-11-21 against the CLI bundled with ZCode.app 3.18.2 by driving
`zcode app-server` directly (create, `setMode`, `setModel` on two providers that
share a label, `setThoughtLevel`, subscribe, one short turn with a shell tool
call, `session/resume` on a fresh process, `mcp/list` connect with an unreachable
server) and through PandaCode's ignored live tests (`installed_zcode_lists_models`,
`installed_zcode_snapshot_capabilities`, `installed_zcode_connects_the_native_bridge`).
No `interaction/requestPermission` frame was observed on 3.18.2 (the plain `echo`
command ran in `build` mode without asking), so the approval round-trip stays
pinned to the 3.16.3 recordings.

Re-verified on 2026-12-01 against the CLI bundled with ZCode.app 4.1.2 (CLI
0.18.3; ZCode source tree at 4.0.0) through PandaCode's ignored live tests
(`installed_zcode_lists_models`, `installed_zcode_snapshot_capabilities`,
`installed_zcode_connects_the_native_bridge`), never sending a prompt. The wire
protocol is additive against 3.18.2 — the legacy `session/*` surface is intact,
so no adapter schema change was needed. New reverse requests
`interaction/requestOfficialMcpAuthHeaders` and `interaction/requestCredentialCipher`
arrived and are answered `-32601` like other unknown methods; unknown
notifications are ignored. `session/usage` answers a zero-state fresh session,
and `session/setMode` accepts `"guarded"` on 0.18.3. Issue #553 was 4.x's pair
rule: without the personal provider config half of the launch pair, the create
snapshot reported `settings.model.available: []` and discovery degraded to a
lone `default`; discovery now reports the provider-configuration failure above,
and with the pair set the installed CLI lists the account's catalog (36 models
observed).

## Hermes Agent

Hermes Agent (`hermes`; install with `curl -fsSL https://raw.githubusercontent.com/NousResearch/hermes-agent/main/scripts/install.sh | bash`
or from [NousResearch/hermes-agent](https://github.com/NousResearch/hermes-agent)) serves ACP v1 with `hermes acp`, so PandaCode
drives it with the shared ACP adapter (`providers/hermes.rs`). Official docs: [hermes-agent.org](https://hermes-agent.org) and [GitHub repository](https://github.com/NousResearch/hermes-agent).

**Configuration and sign-in.** Hermes stores its credentials and LLM provider settings in `~/.hermes/config.yaml` or `.env` (configure with `hermes acp --setup` or by editing `~/.hermes/config.yaml`). The agent supports Nous, OpenRouter, OpenAI, Anthropic, Together, Fireworks, and local endpoints. If `session/new` returns ACP `-32000`, PandaCode reports that Hermes is not configured and suggests running `hermes acp --setup`.

**Models.** Hermes is model-agnostic. The model picker offers **Default** (which delegates model selection to Hermes' own `~/.hermes/config.yaml` configuration) alongside any models Hermes advertises through ACP `configOptions`. Custom model identifiers (such as `nous/hermes-3-llama-3.1-405b` or `anthropic/claude-sonnet-4`) can also be entered directly.

**PandaCode tools.** `hermes acp` accepts the HTTP MCP bridge PandaCode sends in `session/new`, but its `initialize` omits `mcpCapabilities` even though the session supports it. PandaCode recovers that one missing field for this agent only (`providers/hermes.rs::supports_unadvertised_http_mcp`), so the bridge stays instead of being dropped; a build that advertises `mcpCapabilities.http: false` is still refused.

**Approvals.** Standard (`ask`) requests approval for shell commands and dangerous actions; Accept edits (`auto`) automatically allows file edits while prompting for commands; Plan mode (`plan`) enforces read-only investigation and declines state-changing actions; Full access (`full`) skips approvals (equivalent to Hermes' `--yolo` flag).

**Interactive console.** Click Open terminal to start `hermes` in an interactive terminal session. PandaCode passes `--resume <session>` when continuing a task, and `--yolo` when the task is in Full access mode.

**Updates.** A one-click update runs `hermes update --yes` for the official git install, which installs the latest version Nous Research serves, not pinned to the release the update check showed ([agent-updates.md](agent-updates.md)).

## Cursor CLI

Cursor CLI (install with `curl https://cursor.com/install -fsS | bash`) serves ACP v1
with `agent acp`. Older installs and the current installer also expose `cursor-agent`;
PandaCode launches whichever it finds first. The generic `agent` name is used only
when that path resolves inside a Cursor install (the resolved path contains
`cursor-agent`). A copy installed somewhere else can be selected in Settings.
PandaCode drives it with the shared ACP adapter (`providers/cursor.rs` holds its
quirks). Official docs: [CLI overview](https://cursor.com/docs/cli/overview) and
[ACP](https://cursor.com/docs/cli/acp).

**Sign-in.** Cursor keeps its own sign-in. Run `agent login` (or `cursor-agent login`)
once, or set `CURSOR_API_KEY` or `CURSOR_AUTH_TOKEN` in the harness's environment
variables. PandaCode does not put the key on the command line. After `initialize`,
when the CLI advertises `cursor_login`, PandaCode calls `authenticate` with that
method and then opens or resumes the session. A missing sign-in fails that call
(or the session call) with ACP `-32000`, and the turn stops with “Cursor is not
signed in. Run `agent login` (or `cursor-agent login`) in a terminal, or set
CURSOR_API_KEY, then send again.” Prompts and model calls go to Cursor under your
Cursor plan.

**Models and effort.** PandaCode sets `_meta.parameterizedModelPicker` in
`initialize`, so the `model` option lists base models (`claude-opus-5`, `gpt-5.5`,
`composer-2.5`…), and each model's effort, context size and speed arrive as separate
options. Discovery sends `authenticate` (when advertised) and then Cursor's own
`cursor/list_available_models` request once (about 4 s, in an empty scratch folder):
it returns every model with its options, opens no session, leaves nothing in
Cursor's chat history and does not change Cursor's saved model. The result is
cached like other ACP catalogs. Each model's efforts are its own `thought_level`
values, named as Cursor names them. Some models offer both a Thinking switch and an
Effort level; the picker shows the Effort level. **Default** keeps the model last
chosen in Cursor. Choosing a model in a task sets it with `session/set_config_option`,
and Cursor saves that choice as its own default too. Cursor's per-model Fast switch
stays on the value saved in Cursor; PandaCode's Speed row is for Codex and Claude.

**Approvals.** Cursor's Agent mode applies file edits without asking, and asks before
shell commands outside your Cursor allowlist. Standard runs in Agent mode and shows
those requests as approvals; Accept edits is not offered (a task already in it also
runs in Agent mode). Plan mode → Cursor's `plan`, which is read-only on Cursor's side;
any read, search, fetch or think request is allowed and anything else is declined.
Full access runs in Agent mode and approves every request. Approving always chooses
`allow-once`.

**Plans and questions.** In Plan mode, Cursor ends with a `cursor/create_plan`
request. PandaCode shows the plan as its own message and accepts it, and Cursor keeps
it in its data folder. Edits stay declined for that mode, so accepting the plan does
not start implementation. Cursor's `cursor/ask_question` tool is answered “skipped”
with a note that includes the question, so the agent asks it in its reply instead.
`cursor/update_todos`, `cursor/task` and `cursor/generate_image` are acknowledged.
An image notice is not opened and its bytes are not sent back. Any other `cursor/*`
request gets the shared unsupported-request answer.

**Fewer round trips.** `session/new` and `session/load` report the mode, model and
effort, so a setting that is already in place is not sent again. `session/load`
replays the conversation before it answers; that replay is ignored.

**Turn data.** Text, thoughts, tool calls, cancel, images
(`promptCapabilities.image`) and steering (held for the next turn) use the common
ACP paths. When Cursor advertises HTTP MCP, `session/new` and `session/load` include
PandaCode's per-run tool server, the same way as other ACP harnesses. Servers in a
project or user `.cursor/mcp.json` stay Cursor's; team MCP from the Cursor dashboard
is not available over ACP. Cursor does not report plan usage over ACP, so the Usage
dialog points to the Cursor dashboard.

**Commands.** Cursor has no ACP session delete, so PandaCode does not open a session
just to read the slash commands; they appear once a task has run.

**Terminal console.** The console opens Cursor's interactive CLI with the task's
`--model`, `--resume <chat-id>` for an existing task (ACP sessions and CLI chats are
the same), `--plan` for Plan mode and `--force` for Full access.

**Updates.** Cursor updates itself (`agent update`), so Settings shows a manual
update link.

Recorded frames from `cursor-agent` 2026.10.22 (2026-11-10) back the unit tests in
`providers/cursor.rs`: initialize advertises `cursor_login`, and the catalog, session,
permission, plan and question shapes are from that CLI. `authenticate` runs before
the session because that is the flow in [Cursor's ACP docs](https://cursor.com/docs/cli/acp)
and in the sign-in error those frames record. Live tests, which need a signed-in
CLI: `cargo test --lib installed_cursor -- --ignored`
(`installed_cursor_lists_models` reads the catalog without a prompt;
`installed_cursor_runs_and_resumes_a_task` sends two short prompts to `composer-2.5`).

## Kilo Code

Kilo Code (`npm i -g @kilocode/cli`) exposes ACP v1 with `kilo acp`, so PandaCode
uses its shared ACP adapter. Sign in with `kilo auth login` (or `/connect` in
Kilo). Credentials and provider configuration stay with Kilo; PandaCode adds no
separate account or key store. See the [official CLI docs](https://kilo.ai/docs/code-with-ai/platforms/cli).

**Models and effort.** Discovery opens an empty session without sending a prompt
or spending model tokens. Kilo advertises `model`, `effort` and `mode` config
options; the current model's effort choices belong only to that model. Default
leaves selection to Kilo. Mode, model and effort changes must be acknowledged
before the prompt is sent. Missing advertised choices fail the turn.

**Approvals.** Standard, Accept edits and Full access select Kilo's `code` agent;
Plan selects `plan`. A process-local `KILO_CONFIG_CONTENT` sets global and
code/plan wildcard permissions to `ask` in both `agent` and legacy `mode`
settings; the inherited `KILO_PERMISSION` override is removed. PandaCode allows read/search/fetch/think
requests, approves edits in Accept edits, and declines all other requests in Plan
(cancelling if no rejection option is offered). Full access uses `allow` instead.
Kilo's own configuration and managed restrictions still apply. These are tool
permissions, not an OS sandbox. Kilo auto-updates are disabled for
these subprocesses; update the CLI yourself.

**Turn data.** Images, streaming text, tool calls, HTTP MCP for PandaCode tools,
advertised slash commands, cancellation and session resume use the shared ACP
paths. Kilo advertises both `session/resume` and `session/load`; older servers
with only `loadSession` use `session/load`. Mid-turn messages remain queued for
the next turn. Named connections accept `KILO_CONFIG_DIR` as their config folder.
Their inline model/provider settings are retained, but the task's permission
policy is applied after connection overrides.

**Not integrated.** The interactive harness console, cloud-agent installation,
automatic CLI updates and account balance/limits are not offered for Kilo. Check
your Kilo or connected provider dashboard for credits and limits.

Verified against `kilo` 7.3.41 on 2026-10-24 with real ACP metadata. Recorded
frames back `providers/kilo.rs` tests; `live_kilo_lists_models` is an ignored,
opt-in smoke test that reads the installed CLI's catalog without prompting.

## Goose

Goose (AAIF/Block; install with `brew install block-goose-cli` or the official
installer, https://github.com/aaif-goose/goose) exposes ACP v1 with `goose acp`,
so PandaCode uses its shared ACP adapter. Sign in and choose a model provider
with `goose configure`; credentials, provider settings and extensions stay in
Goose's own configuration, and PandaCode passes no key on the command line.
Provider keys can also come from the provider environment settings. ACP has
shipped in Goose since v1.8.0.

**Models and effort.** Discovery opens an empty session without sending a
prompt. Goose advertises `provider`, `mode`, `model` and `thinking_effort`
config options; models and efforts come from the configured provider's
metadata, and effort choices belong to the current model only. Default leaves
selection to Goose. Session creation loads the user's configured extensions
and can take a while when one is slow or failing. A missing provider key may
only surface when the first prompt runs.

**Approvals.** Goose's own default is `auto` (every tool call approved), so
PandaCode always sets the mode explicitly: Standard and Accept edits select
`approve` (edits are then approved on PandaCode's side in Accept edits), Plan
selects `approve` and declines state-changing requests, and Full access
selects `auto`. In Plan, PandaCode allows read/search/fetch/think requests and
declines the rest, cancelling a declined request when no rejection option is
offered; in every other mode each request Goose submits reaches the usual
PandaCode approval path.
Goose's `smart_approve` and `chat` modes are never selected. These are tool
permissions, not an OS sandbox.

**Turn data.** Images, streaming text, tool calls, HTTP MCP for PandaCode
tools, advertised slash commands, cancellation and session resume use the
shared ACP paths. Mid-turn messages remain queued for the next turn.

**Not integrated.** The interactive harness console, cloud-agent installation,
automatic CLI updates and account balance/limits are not offered for Goose.
Check your Goose provider's dashboard for credits and limits. Goose has no
bundled logo asset in PandaCode yet, so it shows a lettered tile.

Verified against `goose` 1.38.0 with real ACP metadata. Recorded frames back
`providers/goose.rs` tests; `installed_goose_lists_models` is an ignored,
opt-in smoke test that reads the installed CLI's catalog without prompting.

## Qwen Code

Qwen Code (`npm install -g @qwen-code/qwen-code`) exposes ACP v1 with
`qwen --acp`, so PandaCode uses its shared ACP adapter. This is the Qwen Code
harness itself; the separate Alibaba Token Plan provider runs Qwen models
through Claude Code instead. Sign in inside Qwen Code (run `qwen` and use
`/auth`); credentials and provider configuration stay with Qwen Code, and
PandaCode passes no key on the command line. An OpenAI-compatible key can be
supplied through the provider environment settings (`OPENAI_API_KEY`). See the
[Qwen Code docs](https://qwenlm.github.io/qwen-code-docs/).

**Models and effort.** Discovery opens an empty session without sending a
prompt or spending model tokens. Qwen advertises `mode`, `model` and
`reasoning_effort` config options; the reasoning choice is a thinking on/off
toggle (`none`/`default`), and only what the session reports is offered. With
OpenAI-compatible auth Qwen may report no model list, so discovery falls back
to the session's current model. Default leaves model selection to Qwen Code.
Mode, model and effort changes must be acknowledged before the prompt is sent.

**Approvals.** Plan selects Qwen's `plan`, Standard `default`, Accept edits
`auto-edit` and Full access `yolo`; Qwen's classifier-reviewed `auto` mode is
never selected. In Plan, PandaCode allows read/search/fetch/think requests and
declines all other requests (cancelling if no rejection option is offered); in
every other mode Qwen's own mode decides what to ask, and each request it
submits reaches the usual PandaCode approval path.
These are tool permissions, not an OS sandbox. A signed-out Qwen Code answers
`-32000` Authentication required; PandaCode shows its sign-in guidance instead.

**Turn data.** Images, streaming text, tool calls, HTTP MCP for PandaCode
tools, advertised slash commands, cancellation and session resume use the
shared ACP paths. Mid-turn messages remain queued for the next turn.

**Not integrated.** The interactive harness console, cloud-agent installation,
automatic CLI updates and account balance/limits are not offered for Qwen Code.
Check your Qwen account or connected provider dashboard for credits and limits.
Qwen Code has no bundled logo asset in PandaCode yet, so it shows a lettered
tile.

Verified against `qwen` 0.29.0 with real ACP metadata. Recorded frames back
`providers/qwen.rs` tests; `installed_qwen_lists_models` is an ignored, opt-in
smoke test that reads the installed CLI's catalog without prompting.

## Letta Code

Letta Code reaches PandaCode through Letta's official ACP adapter
(`npm i -g @letta-ai/letta-acp`, https://github.com/letta-ai/letta-acp); the
`letta` CLI itself has no ACP mode. PandaCode looks for the `letta-acp` binary
only and never launches it through `npx`. Sign in by running `letta` and using
`/login`, or set `LETTA_API_KEY` in the provider environment settings for the
cloud backend. Verified against adapter 0.1.11; the adapter pins its own
Letta Code version, which can trail the installed `letta`.

**Backends and agent state.** `LETTA_ACP_BACKEND` (provider environment
settings) picks the backend: `local` (default) auto-starts a private local
App Server, `cloud-oauth` uses the CLI login with local tools, `cloud` uses
`LETTA_API_KEY` with tools in a Letta cloud sandbox, and `remote` connects to
your own App Server. A task's session id is a Letta conversation id; resume
goes through `session/load` and works across processes. Agent memory lives
outside the project, in the backend. Without `LETTA_AGENT_ID`, the adapter
creates a fresh agent for a process's first session (model discovery
included), so tasks do not share memory by default; set `LETTA_AGENT_ID` to an
existing agent (see `letta agents`) in the provider environment settings to
pin one agent whose memory every Letta task shares. A made-up id fails with
"Agent ... not found", it is not created for you.

**Models.** Discovery opens an empty session without sending a prompt. The
adapter advertises `permissions` and `model` config options; the model list is
the account's live catalog, and there is no reasoning-effort option (some
model handles encode an effort suffix). `LETTA_ACP_MODEL` overrides the model
for new agents.

**Approvals.** Plan and Standard select `standard`, Accept edits
`acceptEdits`, and Full access `unrestricted`. Letta has no read-only mode, so
Plan also declines state-changing requests on PandaCode's side and allows
read, search, fetch and think requests; in every other mode each request Letta
submits reaches the usual PandaCode approval path. These are tool
permissions, not an OS sandbox, and in the `cloud` backend tools run in
Letta's sandbox rather than on this machine.

**Turn data.** Images, streaming text, tool calls, HTTP/SSE MCP for PandaCode
tools, advertised slash commands, cancellation and session load use the shared
ACP paths. Mid-turn messages remain queued for the next turn.

**Not integrated.** The interactive harness console, cloud-agent installation,
automatic adapter updates and account balance/limits are not offered for Letta
Code; `letta usage` shows plan and credits. The skills CLI has no Letta
target, so skill installs into Letta are not offered (the agent still finds
shared `.agents/skills`). Letta Code has no bundled logo asset in PandaCode
yet, so it shows a lettered tile.

Verified against `letta-acp` 0.1.11 with real ACP metadata (local backend).
Recorded frames back `providers/letta.rs` tests; `installed_letta_lists_models`
is an ignored, opt-in smoke test that reads the catalog without prompting.

## fx

fx (`curl -fsSL https://fx.sh/setup.sh | bash`, from
[vercel-labs/fx](https://github.com/vercel-labs/fx)) is a small native
terminal coding agent that exposes ACP v1 with `fx acp`, so PandaCode uses its
shared ACP adapter. fx is 0.0.x and marked experimental upstream; this is a
thin adapter, and its protocol details may still move between releases. Sign
in with `fx login` (a Vercel AI Gateway, Codex or Grok login, or
`AI_GATEWAY_API_KEY` in the provider environment settings). Credentials stay
with fx; PandaCode passes no key on the command line.

**Models and effort.** Discovery opens an empty session without sending a
prompt or spending model tokens. fx advertises `provider`, `model`, `mode`
and `effort` config options; the catalog comes from the `model` option (267
gateway models at verification time) and efforts are
auto/low/medium/high/xhigh, only as the session reports them. PandaCode does
not switch fx's `provider` option. Signed out, fx refuses `initialize` itself
with its gateway guidance, so discovery fails fast and PandaCode shows the
sign-in message instead of a raw protocol error.

**Approvals.** Plan, Standard and Accept edits select fx's `ask` mode; Full
access selects `full-access`. fx's `auto` mode (its own safety review) is
never selected. In Plan, PandaCode allows read/search/fetch/think requests and
declines all other requests (cancelling if no rejection option is offered); in
every other mode each request fx submits reaches the usual PandaCode approval
path.
These are tool permissions, not an OS sandbox.

**Turn data.** Images, streaming text, tool calls, HTTP MCP for PandaCode
tools, advertised slash commands, cancellation and session resume use the
shared ACP paths. fx advertises live steering; mid-turn messages still follow
the shared ACP rules.

**Not integrated.** The interactive harness console, cloud-agent installation,
automatic CLI updates and account balance/limits are not offered for fx. Use
`fx usage` or your gateway dashboard for credits and limits. fx has no bundled
logo asset in PandaCode yet, so it shows a lettered tile.

Verified against `fx` 0.0.18 with real ACP metadata. Recorded frames back
`providers/fx.rs` tests; `installed_fx_lists_models` is an ignored, opt-in
smoke test that reads the installed CLI's catalog without prompting.

## Muse Code

Muse Code (Meta's coding agent CLI, `muse`, installed by its launcher into
`~/.local/bin`) has no ACP mode. Its machine interface is MSP, a newline-delimited
JSON-RPC protocol served by `muse serve` over stdio, so `providers/muse.rs` is a
native MSP client (the schema comes from `muse schema generate-ts --out DIR`). The
launch line is `muse serve`, plus the sandbox flags below; `MUSE_LOGIN=0` keeps the
launcher from starting a device login on PandaCode's pipes. MSP commands carry a
client-minted UUIDv7 `commandId`; Muse refuses any other version.

**Sign-in.** Muse keeps its own login (`muse login`, `~/.config/muse/auth.json`).
Without it the turn ends `failed` with error kind `authRequired`, and PandaCode stops
with “Muse Code is not signed in. Run `muse login` in a terminal, then send again.”
followed by Muse's own reason (up to 400 characters), since an upstream auth failure
is not always a missing login. Muse's sandbox-profile warning and its
`exit reason recorded: stdin_closed` line are cleanup noise and are never shown as
the error's Details.

**Session flow.** `initialize` (requesting the `sessionMcp` capability) →
`initialized` → `model/list` on the same host → `session/start` with the workspace
root, approval mode, model and PandaCode's tool server as a per-session
`streamableHttp` MCP server, or `session/resume` with the saved MSP session ID
followed by `session/setApprovalMode` and `session/setModel`. The catalog answer
drives the model: `default` pins the catalog's own `isDefault` model (`modelId` on
start, `session/setModel` on resume) instead of trusting Muse's internal
resolution, and a saved model the catalog no longer lists falls back to that
default with a status note; a refused or unreadable catalog keeps the configured
model as before. Full access also sends `permissionProfile: ":unrestricted"` on
`session/start` and `session/resume`, which overrides Muse's own default profile
on the wire — something the `--disable-sandbox` process flag alone does not reach;
a Muse that refuses the profile (error `-32030`, `permission_profile_*`) retries
the same request once without it. A `session/resume` Muse refuses (its session
files are gone, say) starts a fresh `session/start` with the same setup and says
so, instead of failing the run. The session ID is the task's resume ID.
`turn/start` carries the prompt parts and the reasoning effort; starting or
resuming subscribes the connection, so no `view/subscribe` is needed. A run ends
at `turn/completed` for its turn, after Muse's blocking reminder agents finish
(`turn/foregroundCompleted` comes earlier and is not the end) — and stays open
while Muse reports subagents still running (a Workflow's background work), ending
when the last one settles (a tool call left running never holds the run) or when Muse's background work starts its own followed turn.

**Turn data.** `item/delta` (field `text`) streams `agentMessage` text and
`item/completed` snapshots it (`messagePhase` `commentary` / `finalAnswer`).
`reasoning` items show a Reasoning status. `toolCall`, `webSearch`, `subagent` and
`userShell` items become tool activity with their arguments and visible output;
`write_file`/`edit_file`/`apply_patch` arguments and `bash` calls feed change
tracking. `session/contextUsage` reports context usage, and a turn that fails with a
quota (`error.quota.resetsAtMs`) reports the usage limit and its reset time.
Images ride the turn as `image` parts (`base64Data`, `mediaType`). A leading
`/name` that matches `skill/list` is sent as a `skill` part with the rest as its
arguments; the `/` menu lists those skills, read from a memory-only host
(`muse serve --no-session-log`) in the task folder. Model discovery reads
`model/list` the same way (models, their effort `variants`, default effort and
context limit) and never prompts.

**Approvals and questions.** `approval/request` and `userInput/request` are
server requests: PandaCode acknowledges presentation at once (`{}`), then answers
with `approval/decide` (the offered `approved` choice, or `denied`/`abort` to
decline) or `userInput/answer` (an offered label as `selectedLabel`, anything else as
`freeText`; an empty or stopped form sends `userInput/cancel`). Questions use the
shared structured-input form. `approval/resolved` and `userInput/settled` close a
prompt that Muse's LLM approval judge, a rule or another client settled first.

**Steering and stop.** A mid-turn message goes to `turn/steer` with the running
`expectedTurnId`. Once Muse accepts it, the steer is reported `pending` (mode `live`);
it is `delivered` when Muse echoes it as a `userMessage` carrying its `commandId`
(`steered: true`) or, when the turn finished before the model read it, when Muse
starts it as its own turn (`turnId` is the steer's `commandId`); the run stays open
for that turn. The echo can arrive before the acknowledgement, so either order counts.
With no turn running (startup, or between turns) or when Muse refuses the steer
because its turn just ended, the run holds it (mode `next-turn`) and sends it as the
next `turn/start` of the same MSP session when the current turn ends. Steers the run
never delivered are reported `failed` when it ends, so the app queues them again.
Stop sends `turn/interrupt`, and the run ends at the cancelled `turn/completed`.

**Approval modes.** Approval mode is selected on the wire; sandbox posture is fixed
by process flags, so both are set for each run:

| PandaCode | MSP approval mode | `muse serve` flags |
| --- | --- | --- |
| Standard | `promptUnmatched` | — (sandbox on, network proxy-only) |
| Accept edits | `onRequest` | — |
| Plan mode | `denyUnmatched` | `--disable-write --disable-shell` |
| Full access | `allowAll` | `--disable-sandbox` |

**What Muse cannot express.** Muse's LLM approval judge reviews prompt-bound calls
before they reach PandaCode and approves those it considers safe; `muse serve` has no
flag to turn it off (only `muse exec --approval-judge off`), so Standard and Accept
edits show only the calls the judge escalates and sandbox escalations. Plan mode has
no native equivalent: PandaCode makes the host read-only and prefixes the prompt with
the plan instruction. Muse does not load a workspace's own skills and rules unless the
workspace is trusted in Muse (PandaCode does not pass `--trust-workspace`). Account
usage windows (`usage/read`) are known only inside a running host, so Agent usage
shows Muse as unsupported. Subagent transcripts, goals, workflows and `/compact`
are not wired, nor is starting Muse background tasks: a run only stays open while
Muse's own items still run, without following their detail. `muse exec --json`
is not used.

**Console.** The harness console runs the Muse TUI (`muse resume <id>`) with
`--approval-mode untrusted|on-request|never`, the same sandbox flags,
`--disable-approval` for Full access, `--model` and `--reasoning-effort`.

Verified against Muse Code 1.4.7 (launcher; the host reported 1.4.12) on 2026-10-22
by driving `muse serve` directly; the pre-session `model/list` catalog and the
`:unrestricted` permission profile were verified against Muse Code 1.4.25 on
2026-11-30 the same way. The recorded frames back the unit tests in
`providers/muse.rs` and `slash_commands/muse.rs`; an ignored test
(`installed_muse_catalog`) reads the real catalog without prompting, and
`PANDACODE_SMOKE_PROVIDER=muse cargo test smoke_provider_from_env -- --ignored` runs
two real turns (start, then resume).

## omp (Oh My Pi)

omp (`omp`, from `@oh-my-pi/pi-coding-agent`, a Bun program) is a fork of Pi and
speaks the same JSONL RPC (`--mode rpc`), so `providers/pi.rs` drives both. The
differences, read from omp 18.12's `modes/rpc/rpc-types.ts` and CLI flag table:

- A run ends with `prompt_result` (`status` completed/aborted/error) once the
  session is settled, or with a later `session_settled` when `sessionSettled` is
  false. Pi's `agent_settled` is never sent.
- Resume uses `--resume <id>` (omp has no `--session-id`); it looks in the task
  folder first and fails rather than prompting when stdin is not a terminal.
- `--approval-mode yolo` turns omp's own approvals off: the same bridge extension
  as Pi enforces PandaCode's modes, and registers app tools as `essential` so
  omp does not hide them behind tool discovery.
- Model discovery skips Pi-only flags (`--offline`, `--no-mcp`, …); slash
  commands come from `get_available_commands`.
- A mid-turn message steers the running turn, exactly as it does for Pi, so a
  recipe step that requires a steer is supported on omp too.

Accounts, models and thinking levels are omp's own. Live check:
`cargo test installed_omp -- --ignored`.

## Custom OpenAI-compatible endpoints (Ollama, FreeLLMAPI, local models)

PandaCode has no "custom provider" box; it launches harnesses, and a harness
brings its own model list. For any server that speaks the OpenAI chat API
(Ollama, LM Studio, [FreeLLMAPI](https://github.com/tashfeenahmed/freellmapi),
a self-hosted gateway), add it to OpenCode's own config and pick its models in
PandaCode.

1. Add the provider to `~/.config/opencode/opencode.json` (or a project
   `opencode.json`). Ollama:

   ```json
   {
     "$schema": "https://opencode.ai/config.json",
     "provider": {
       "ollama": {
         "npm": "@ai-sdk/openai-compatible",
         "name": "Ollama (local)",
         "options": { "baseURL": "http://localhost:11434/v1" },
         "models": { "qwen3-coder": { "name": "Qwen3 Coder" } }
       }
     }
   }
   ```

   For FreeLLMAPI or another hosted gateway, use the same shape with its URL
   and key; `{env:NAME}` reads the key from the environment:

   ```json
   "freellmapi": {
     "npm": "@ai-sdk/openai-compatible",
     "name": "FreeLLMAPI",
     "options": { "baseURL": "https://YOUR-HOST/v1", "apiKey": "{env:FREELLMAPI_KEY}" },
     "models": { "YOUR-MODEL-ID": { "name": "My model" } }
   }
   ```

2. Open Settings → Agents → OpenCode → **Choose models** (the OpenCode card's
   button), refresh, tick the new models and save.
3. Pick the model from the composer's OpenCode group.

PandaCode only lists what `opencode models --verbose` reports, so a model that
is missing there is a config problem; check it with `opencode models` in a
terminal. At launch PandaCode sets only the permission policy through
`OPENCODE_CONFIG_CONTENT` (`providers/acp.rs`); your `opencode.json` is read by
OpenCode as usual and never rewritten. To keep a separate config per setup, add
a [named connection](#named-connections) for OpenCode with its config folder
(`OPENCODE_CONFIG_DIR`) pointing at a folder holding that `opencode.json`.

For gateways that speak the Anthropic protocol instead, add a connection for
Claude Code and set `ANTHROPIC_BASE_URL` (and a Secret `ANTHROPIC_AUTH_TOKEN`)
under Environment; the model name comes from that gateway.

## Secret storage

`src-tauri/src/secret_store.rs` holds every app secret: provider keys
(`app.pandacode.providers`), connection secrets (`app.pandacode.connections`), cloud keys
and settings (`app.pandacode.cloud`) and bot channel tokens (`app.pandacode.bots`).

- **macOS:** one JSON file, `secrets.json` in the app data folder, keyed
  `"<service>/<account>"`, mode 0600, written atomically (0600 temp file in the same folder,
  fsync, rename) under a process lock and a `secrets.lock` advisory lock. Never the Keychain:
  without an Apple Team ID each item is pinned to the build that made it, so every update
  asked for the login password. A corrupt or unreadable file reads as none and is never
  overwritten. An item saved in the Keychain by an older version is found with an
  attributes-only query (no data, no prompt), read once, written to the file and deleted,
  so each item can prompt at most once, ever; a denied read is not retried until the next
  launch. Cloud agent bridge processes get the folder in their run spec. The usage check's
  GLM read uses the file, else the noninteractive helper (`usage_keychain.rs`).
- **Linux:** the Secret Service. **Windows:** Credential Manager. Neither prompts after an
  update.

## Alibaba Token Plan

Alibaba Cloud Model Studio's Token Plan runs the same way as MiMo: the installed
Claude Code, pointed at the plan's Anthropic-compatible endpoint
`https://token-plan.ap-southeast-1.maas.aliyuncs.com/apps/anthropic` with the plan's
own key (`sk-sp-…`), sent as `ANTHROPIC_AUTH_TOKEN` (documented at
https://www.alibabacloud.com/help/en/model-studio/claude-code-token-plan). The plan is
sold in Singapore only, so there is no endpoint choice. Keys and base URLs of Token
Plan, Coding Plan and pay-as-you-go are isolated: a Coding Plan or `sk-` key gets 401,
which the missing-key error and the Settings card both say.

The key lives in the secure store (`alibaba-token-plan`) or comes from
`ALIBABA_TOKEN_PLAN_API_KEY`, which is scrubbed from the child with the other relay keys.
Isolation is MiMo's: `--setting-sources ""`, the endpoint and model slots in `--settings`.
Every Claude Code slot must name a plan model or requests fail, so main and Opus are
`qwen3.8-max` and Sonnet and Haiku `qwen3.8-flash` (the documented mapping).

The model picker and team editor list stable `qwen4-max` and the October 17 snapshot
`deepseek-v4.1-flash-1017` as distinct choices, alongside `qwen4-max-preview` and
`deepseek-v4.1-flash`. Qwen4-Max offers Low, High (default), and Extra high reasoning effort.
See the [Personal Edition supported models](https://www.alibabacloud.com/help/en/model-studio/token-plan-personal-overview#supported-models)
and [Anthropic-compatible API reference](https://www.alibabacloud.com/help/en/model-studio/anthropic-api-messages).

Existing tasks and teams keep their saved `qwen4-max-preview` ID. Alibaba retires it after
November 25, 2026 (UTC+8). Select `qwen4-max` to continue using Qwen4-Max after retirement.
Cloud machines do not run Alibaba Token Plan yet.
