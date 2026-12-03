# Settings

Settings is a full page with nine sections in the left column, opening on Recommended. A section with several pages shows them in a segmented control at the top of the content. Preferences save automatically. Every page can also be opened from the command palette: search its name, such as "providers" or "skills".

| Section | Pages |
| --- | --- |
| Recommended | Recommended |
| General | General |
| Appearance | Appearance |
| Voice | Voice |
| Agents | Harnesses, Providers, Agent teams, Model routing |
| Schedules | Schedules |
| Tools | Add-ons, Skills, Rules & library |
| Git | Commits |
| Connections | Cloud sandboxes, Remote access, GitHub, PandaOS |
| About | About |

**Recommended** is the page Settings opens on: the settings worth having, each saying whether it is set and opening the page that owns it. It changes nothing itself. Installing an agent, automatic updates, agent telemetry and model routing count toward its `N of N set` line; project checks, Connect and GitHub sit apart under When you need them, since they fit some work, not everyone's, and project checks run with your credentials. A status it cannot read shows nothing.

**General** holds text size, compact conversations, expanded tool activity, the quick launcher, the running agents widget (off until you turn it on), **Restart automatically after a crash** (on by default) ("If PandaCode crashes, it restarts itself, pausing after repeated crashes. It won't restart if you force it to quit or the system ends it."; the switch shows neither state until its saved value has loaded) with **Show latest crash report** and, under the group, a note (not a row) "The text of unsent messages and the files attached to them (but not very long drafts) are saved locally, so a crash rarely loses them. A pasted secret is kept too, until the message is sent, cleared, or 30 days old." with **Clear saved drafts**, which removes every saved draft (text showing in an open message box stays there, and is saved again at its next change), and **Keep unsent drafts** (on by default; the choice is kept in the webview's local storage). Off, no draft is saved, every saved draft is removed at once and at each launch, none is restored, and text in open message boxes stays for the running session; the note then says "Unsent messages are not saved; a crash or quit loses them." (see [crash recovery](crash-recovery.md); searching crash, restart, recovery, report or drafts finds this page) and your projects.

**Appearance** holds the theme, the Wallpapers switch (off by default: the thread shows a live sky), colors and imported VS Code themes, and wallpaper customization: separate live visibility and blur controls, the scene sets, and a fixed favorite.

Turn on **Solid surfaces** to hide the live sky and wallpapers and replace glass effects with opaque surfaces in the workspace. The switch is off by default. Turning it off restores your usual appearance, including saved wallpaper choices, subject to your system accessibility preferences.

**Voice** sets up [voice input](voice-input.md) in three cards. **Input** picks the microphone, runs the microphone test and sets how the dictation shortcut records. **Transcription** chooses where audio goes (an on-device model, a speech service or off) and the language, and holds the on-device model browser: filter by language, sort, then download, select, test or delete a model. **Speech services** holds profiles for online or self-hosted transcription services and their keys.

**Agents → Harnesses** contains the default agent and model, agent updates, and compact installation status rows. Expand a harness to see its version and executable path. Refresh checks installations without resetting the selected tab, default agent control, or expanded details. Its Advanced fold holds harness privacy and OpenCode models.

**Agents → Harnesses → Project checks after turns** runs each folder's own fast check once per folder after runs there finish: the npm `test` script when package.json declares one, otherwise `cargo check` for a Rust checkout, with a two-minute limit. The project's commands run with your normal environment and write access. Only one check window runs per folder at a time: a turn that finishes while an earlier check in that folder is running is queued for one follow-up pass once that check finishes. Checks are skipped while another agent, shutting-down run, console or checkout operation is busy in that folder: the app shows one neutral notice while checks are pending there (stating that checks will run when the folder is free), runs at most one check for the folder when runs there finish — either the just-ended task's own check when due, or the first eligible pending session's — and, while no agent run is active in that folder, retries every ~20 s for up to three timed attempts so non-agent blockers also resolve automatically, sharing that single result with every pending session in that folder (giving up silently without a second notice once retries are exhausted). Tasks in plan mode or read-only are skipped, and if the checked task moved on (started running again, gained queued messages, had you send a message, or became ineligible) or the check call errored mid-check, only that task is cleared while remaining valid pending siblings in that folder still get a follow-up check once the folder is idle; turning the setting off clears pending checks. A check that cannot start (say, npm is missing) or finish in time is skipped, not reported as a failure, and nothing runs when the project declares no check. When the check fails and the setting is on, at most one fix-it message per folder with the bounded failure output joins the message queue of the first session among the checked task and pending siblings that is still eligible, not stale and not already repaired (using folder-neutral wording when that session is not the one whose turn just ended) — visible and editable like any queued message — and the idle task starts on it. A repair turn's own failure waits for the user instead of looping; each new message you send allows one more fix attempt. Teams, bot conversations, tasks on another computer and tasks with queued messages are not checked, and only the desktop window runs checks (not connected browser tabs). A running check holds the folder for up to 2 minutes and can write files while an agent uses the same checkout; dropping a late result leaves those writes in place. Warm Claude spares can still start and stay pooled. Merging, removing or recreating a worktree and switching branches wait for the running check: they are refused with "Wait for the project checks to finish first." while only checks hold the checkout, and with "Wait for the active operation in this folder to finish first." while another operation in that folder (a worktree operation, a Connect git write or a branch switch) does. Merging a worktree waits out other tasks' background exits (and warm spares still starting) there instead of refusing. The setting is off by default and kept per window.

**Agents → Warm Claude spares** shows this launch's local spare totals on its status line. Besides the per-pool counts it names starts that never happened and why: `N unavailable (Claude config too large or unreadable to fingerprint)` when the task's Claude settings, instructions or skills could not be read into a warm key (such a launch always starts cold), and `N skipped (worktree operation in progress)` when a merge, worktree removal or branch switch held the checkout as the spare was about to start. A Turn check never causes either.

**Agents → Harnesses** also holds these switches, each read when a run starts and kept as a marker file in PandaCode's app data:

- **Workers can use skills** (on by default; turning it off writes `worker-skills-off`). Off removes the Skill tool from Claude Code, GLM, MiMo and Alibaba Token Plan team workers on their next run; other harnesses keep their skills. An unreadable marker keeps it on.
- **Trim worker tools** (off by default; on writes `worker-trim-on`) gives team workers fewer tools. No saving has been measured yet. An unreadable marker keeps it off.
- **Local code explorer** (off by default; on writes `explore-on`) offers `pandacode_explore` to Claude Code on the next run, unless Claude's read rules withhold it. Every other harness opts in with its own row (`explore-on-<provider>`) while the main switch is on. OpenCode withholds the explorer when its native read, grep, glob or list rules restrict access. Claude's read-policy check also covers Claude Code relays such as GLM and MiMo, including applicable deny/ask rules, PreToolUse hooks, plugins and managed preferences. Other opt-in harnesses use the explorer's own file restrictions. An unreadable marker counts as off. See [agent tools](agent-tools.md).

**Background reaping** has no switch and applies to Claude-family harnesses only. It is on by default: after a clean run, PandaCode reports Done and finishes the agent's process in the background (managed team workers and cloud runs always finish theirs first). Creating a `background-reap-off` marker in app data turns it off from the next run, and an unreadable marker counts as off. A Claude Code macOS loopback probe without transcript persistence measured about 0.5 s saved to Done in the default environment and near zero with **Turn off agent telemetry**. See [worker tokens](worker-tokens.md).

**General → Quick launcher** enables the global overlay and changes its shortcut. The default is Command + Shift + Space on macOS (Control + Shift + Space elsewhere). Record a key combination or type one, then Save. PandaCode must remain running; clicking another app hides the overlay without stopping agents. Escape returns from a conversation to the active list, then hides the overlay on the next press. The lightweight overlay shows only currently active agents: running tasks, agents waiting for approval, coordinating architects, their workers, and provider subagents. Selecting an entry opens its streaming conversation inside the overlay, including worker and subagent responses. The back arrow returns to the list. Only the explicit **Open in app** button brings the full workspace forward; a conversation remains readable if its agent finishes while you are viewing it. Completed, idle, and stopped runs disappear automatically. The model button beside the project opens the same searchable harness/model picker as the workspace, with provider logos and discovered model names. An explicit overlay selection persists across restarts and workspace task changes. Until one is chosen, new work follows the workspace’s last harness/model/effort; permissions and project context continue to follow the workspace. Saved team workers are preserved, while an explicit overlay selection sets the architect for the new task only. Its project selector can change the launch project. Shortcut conflicts leave the previous binding intact.

**Agents → Providers** configures GLM Coding Plan and an optional executable location for each agent harness (GLM and MiMo use Claude Code's). Each provider is a card that opens to its settings. GLM requires Claude Code plus a Z.ai Coding Plan key; the saved key lives in PandaCode's 0600 `secrets.json` on macOS, the Secret Service on Linux and Credential Manager on Windows; you can also set `ZAI_API_KEY` in the application environment. OpenCode uses its own CLI login. Antigravity uses Google's official ACP server, or the `agy` CLI's `agy acp --process-per-session` server when the standalone server is not installed, and its sign-in. See [provider details](providers.md).

The **Claude Code** card reports inherited credential sources and checks the saved
Claude login. **Prefer saved Claude login** removes inherited API credentials and
provider routing overrides only from new Claude processes started by PandaCode.
Choose **Use current environment** to restore the default. Claude settings and
organization policies can still affect authentication; see
[Claude login details](providers.md#claude-login-and-environment-credentials).

**Agents → Agent teams** holds named teams and the classic Team setup switch. **Agents → Model routing** holds [Panda Router](model-routing.md) and the models teams may use.

**Schedules** lists every thread's [wake-ups and timed messages](schedules.md). **Tools → Add-ons** holds tools and integrations, Jev, **Agent-made tools** (off by default; on writes `custom-tools-on`, and an unreadable marker counts as off: agents save and run project scripts, with no measured gain yet; see [agent-made tools](custom-tools.md)), and the [capabilities and cache](capabilities.md) fold. **Tools → Skills** [manages installed skills](skill-manager.md) across agents and projects. **Tools → Rules & library** is the [skills library](skills-library.md). **Git → Commits** picks the agent and model that write commit messages (Claude Code, Codex, OpenCode, Antigravity and the Claude-compatible plans) and whether the agent reads the whole working tree or only the index; the preference stays in this window. The agent runs once, only when you ask for a message from the Changes view, with no tools (OpenCode with every permission denied; the Claude-compatible plans on their own endpoint and saved key), and never commits. **Connections** holds [cloud sandboxes](cloud-agents.md), [remote access](remote-access.md), GitHub and [PandaOS](pandaos.md) (set up and connect PandaOS boxes and `boat` servers). **About** holds the version, updates, resource usage and support details; **Third-party notices** opens the notices file bundled with the app.

**Connections → PandaOS** sets up PandaOS boxes and self-hosted `boat` servers; start with the
[Quick Start](pandaos.md#quick-start-which-setup-should-i-pick).

- **Wizard.** Choose setup → Configure → Walkthrough → Launch agent. With a blank SSH host,
  Virtual ISO starts at the provider console and offers **Launch ISO install agent**. **Test SSH
  reachability** with a blank host shows an error and focuses the field without probing.
  Configure and Launch show dismissible errors below the footer with 0 px shift or overlap.
  Delayed **Retry** and removal preserve focus when you move to another control. Removal
  failures appear on the affected card. Box confirmation scrolls the new focus into view.
  See [PandaOS](pandaos.md).
- **Install chats.** The SQLite `sessions` row and `pandaos_install_locked` marker commit
  together and the lock survives a missing legacy sidecar. **Auto** and **Full access** are
  disabled. `update_session` enforces Ask first, `configure_session` enforces the 12-provider
  allowlist, and run and harness console admission enforce both. Architect refuses team
  and worker dispatch. **Launch agent** and **Review in chat** require an allowed harness.
  **Copy prompt** remains enabled. See [PandaOS IPC](ipc.md#pandaos).
- **Storage.** `pandaos.json` holds non-secret setups. The `boat` key and effective API endpoint
  are saved together in the secret store. Legacy raw keys require an explicit, readable HTTPS
  endpoint. PandaCode screens Boat command output for reflected API keys. The wizard and
  checklist compare normalized API bases and labels show non-default paths so endpoints on
  the same host can be distinguished. See [PandaOS storage, validation and tests](pandaos-validation.md)
  and [IPC → PandaOS](ipc.md#pandaos).
- **Safety**: the setup agent's prompt carries only its mode's safety gates, and PandaCode asks
  before auto-sending a risky launch. Escape closes an open confirmation without closing Settings.

Section tabs move with the up and down arrows and page tabs with left and right; both support Home and End. The layout uses rem-based dimensions and stacks controls in narrow windows, including at 140–160% text size. System colors and reduced-motion preferences apply throughout. In Forced Colors, the selected Settings navigation item uses the system highlight and its focus outline uses CanvasText.

The Settings module and styles load when opened, and each page mounts the first time it is shown, so Model routing and other pages make no calls until then. A closed fold mounts what it holds on its first opening. General uses local state immediately; harness discovery starts only when Harnesses is opened or refreshed. A delayed discovery response cannot replace a different dialog or discard wallpaper edits. Closing or replacing a settings view removes its event handlers and contents.
