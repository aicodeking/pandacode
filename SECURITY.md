# Security policy

## Supported versions

Only the [latest release](https://github.com/aicodeking/pandacode/releases/latest)
receives security fixes. Please update before reporting.

## Reporting a vulnerability

Please do **not** open a public issue for security problems.

Report it privately through GitHub Security Advisories: open the repository's
[Security tab](https://github.com/aicodeking/pandacode/security) and click
**Report a vulnerability**. Include:

- the PandaCode version, OS and architecture (Settings → About can copy these),
- what an attacker can do and the steps to reproduce,
- any proof of concept, logs or screenshots (remove secrets and personal data).

We aim to acknowledge reports within a few days, keep you updated while we
investigate, and credit you in the advisory unless you prefer otherwise. Please
give us a reasonable time to release a fix before disclosing publicly.

## Computer use

Computer use on the host Mac (off by default; see
[docs/computer-use.md](docs/computer-use.md)) has these limits and safeguards:

- **Permissions are inherited unless agents are isolated.** macOS grants Accessibility and
  Screen Recording to PandaCode as a whole, and every process it starts (agents, their
  shells, scripts they write) inherits them by default. The per-app approval and deny list
  govern PandaCode's computer tools only: an agent shell can run `osascript` or
  `screencapture` (or any AppleScript or Accessibility client) to drive or read any app,
  with no approval. PandaCode can start each agent CLI, harness console and the run script
  (`pandacode-run.sh`, which an agent can write) through itself as a trampoline that execs
  it with `responsibility_spawnattrs_setdisclaim`, so macOS treats the process as
  responsible for itself and it no longer has PandaCode's grants. This isolation is **off
  by default**; once you opt in it applies whether or not computer use is on (the grants
  stay on PandaCode either way), and it fails closed: if the private macOS call is missing,
  any spawn step fails or PandaCode can't find its own executable, the process does not
  start, and is never started unisolated. While computer use is on, isolation is forced,
  whatever the setting says, for every agent run nobody at this Mac started (schedules,
  bots, Connect, web access tabs, agent tools), for terminals and harness consoles a web
  tab or paired device opens, for the checks, run script, commit message drafts and Git or
  Jujutsu changes (stage, commit, push, branch switch, worktree create, merge and removal,
  pull request create and merge) a web tab or paired device starts, for the run script and
  worktree an agent tool asks for from such a run, and for the automatic checks after an
  unattended run (such a run never adopts a prewarmed agent, so it starts cold); such a caller also
  can't type into a terminal opened at the Mac. Those in `~/Documents`, `~/Desktop` or
  `~/Downloads` are then blocked by macOS. Known limits: PandaCode's own background Git and
  Jujutsu reads (status, diff after any run), the window's own Run, Git and Jujutsu
  buttons, and the automatic worktree removal after a merge (auto-settle) follow only
  Isolate agents, so hooks or filters an agent wrote into the repository
  can run with PandaCode's grants unless Isolate agents is on; a terminal opened remotely
  while computer use was off stays unisolated (remote typing into it is refused once
  computer use is on). PandaCode's own short agent calls outside a run (catalogs, probes) are
  not isolated. Every request from a paired device runs inside one unattended scope
  (`remote::host::handle`), which reaches its Git, Jujutsu and `gh` reads too. A web tab's
  Git, Jujutsu and GitHub reads are isolated per command (the web server forces
  `attended: false`, `WEB_CHECKOUT_COMMANDS`/`WEB_READ_COMMANDS`), as is its Jev browser test.
  Tauri runs a tab's async command on a task no scope reaches, so while computer use is on
  the web server refuses every async command a tab sends unless its handler isolates (the
  forced lists) or it is on a reviewed list of commands that start no process
  (`WEB_ASYNC_NO_SPAWN`), or it only launches agent runs with an unattended origin
  (`WEB_ISOLATED_BY_ORIGIN`: the board's Start, bot and schedule deliveries, machine-thread
  wakes). The Codex controls, slash command and model catalogs and Antigravity's connection
  check isolate their harness CLI from a tab (`WEB_READ_COMMANDS`), as do Stop, delete,
  rename and the team read (whose wake is made unattended for a tab). A cloud task's sandbox
  CLI can't start isolated, so a tab never starts it: its Stop ends the local run and says the
  cloud run must be stopped on the Mac, and its delete of a cloud task is refused. The rest answer "Computer
  use is on, so a browser tab can't run this": among them agent updates and usage, Codex task
  settings, Skills installs, the Jev runtime install, local
  models, model routing, Connect and relay setup, simulator, VM and cloud control
  (`docs/computer-use.md` lists them; the rule, not that list, decides). The no-spawn list is a manual review, not a proof. A harness's or connection's executable, arguments
  and environment, and Jev's program paths, can only be set in the desktop app. An isolated process also loses PandaCode's file
  access: macOS refuses it `~/Documents` and `~/Desktop` without asking, where most
  projects live, and also `~/Downloads`, plus likely iCloud Drive and removable volumes. It
  does not restart processes already running, and leaves your own terminals as they are;
  `gh`, whose `git` runs in the checkout, is isolated like Git whenever its caller is. Commands that run programs the checkout names are isolated too, and refused
  rather than run unisolated: turn-end checks such as `npm test`, and every desktop Git call
  PandaCode makes through its workspace runner (status, diff, add, checkout, commit, merge,
  switch), since besides hooks Git runs the repository's `filter.*.clean`/`smudge` and
  textconv programs. If `computer-use.json` exists
  but cannot be read or parsed, computer use stays off, agents are isolated, and PandaCode
  refuses to save over the file until you fix or delete it; an always-allowed entry that
  does not parse is skipped alone. Until you isolate agents, revoke both grants in System
  Settings → Privacy & Security when you are not using computer use.
  The settings file, `computer-use.json` in the app data folder, is plain JSON. At launch
  PandaCode checks it as it checks a save (invalid or duplicate always-allowed apps are
  dropped, the list is capped at 200), but any process running as your user can edit it,
  an agent's shell included, **isolated or not**: it can turn Isolate agents off, allow
  terminal apps or add always-allowed apps, and PandaCode trusts the file at its next
  launch. Isolate agents only keeps agents from inheriting PandaCode's macOS permissions; it
  does not protect the settings file from tampering (no file a same-user process can reach
  can, and PandaCode does not use the Keychain). Treat it like the rest of the app data
  (keep the folder readable by your user only) and treat shell access as the stronger
  permission.
- **Audit log.** Each finished computer action is also appended to
  `computer-activity.jsonl` in the app data folder (0600, rotated at 1 MB to one `.1`
  file): time, agent, app, tool, outcome and a short summary. Typed, set and pasted text
  and screenshots are never written; quoted text in a summary is replaced by `“…”`. It
  never leaves the Mac. An agent with shell access can edit it like any other app data.
- **Browser extensions.** A password manager's popup or autofill panel in a Chrome-family
  browser or Safari runs in the browser's own process, so the app checks do not catch it.
  Any web area whose URL is `chrome-extension://`, `safari-web-extension://`,
  `moz-extension://` or `edge-extension://`, a browser's own page (`chrome://`, `brave://`,
  `edge://`, `vivaldi://`, `opera://`, `arc://`, `devtools://`, `view-source:` and every
  `about:` page except `about:blank`: settings, passwords, payments, history, Firefox's
  `about:logins`), or PandaCode's own webview (`tauri://localhost`,
  `http(s)://tauri.localhost`), or a page PandaCode serves itself (the bot web chat, and
  the web access UI walled the same way: its default, configured and bound ports on any
  loopback address, or on any host when bound beyond loopback, and its allowed host names),
  is left out of snapshots with its subtree, and refs and
  points that land inside one are refused. So is typing, a key or a paste without a ref
  while the app's focus is inside one (a ref click can move focus into an inline popup). A ref keeps its nearest web area from the
  snapshot, whose URL is read again before each action. A screenshot of a window that
  shows such a page is refused. The check fails closed: when it cannot see every web area
  of the window (its walk of at most 3000 elements and 400 ms is cut short, or an element
  or URL does not answer) the screenshot is refused too. Only an app that is not a known
  browser, refused the Electron/Chromium tree switch and never showed a web area in a read
  skips that walk.
- **After a stop.** The stop hotkey or **Stop computer actions** forgets the per-task grants
  and makes "always" grants ask again, in every task, until computer use is turned off and
  on again or PandaCode restarts. A per-task grant the user gives after the stop is
  honored for that task. The composer, queue, /btw and overlay all start turns the same
  way, so a stop cannot be tied to one of them.
- **Hard denies.** Password managers, Keychain Access, Passwords, authorization prompts
  (SecurityAgent, loginwindow, LocalAuthentication, the password autofill panel and the
  "allow Accessibility" prompt), System Settings, the system-wide assistive control apps
  (Accessibility Inspector, the Accessibility Keyboard and Switch Control, Dwell Control,
  Voice Control, VoiceOver, Accessibility Shortcuts, Universal Control), which can press
  and type into any app, and PandaCode itself are never driven, and agents are not told about them in app lists; terminals, script
  runners, code editors with a built-in terminal (VS Code, Cursor, Zed, JetBrains IDEs…)
  launchers that run scripts (Raycast, Alfred, Keyboard Maestro, Hammerspoon) and agent
  desktop apps that run shell commands (Claude, Codex, ChatGPT, Conductor), and
  remote-desktop and VM clients that reach another machine's or a guest's terminals and
  password managers (Screen Sharing, Jump Desktop, TeamViewer, AnyDesk, Windows App /
  Microsoft Remote Desktop, Parsec, RealVNC Viewer, UTM, Parallels Desktop, VMware Fusion,
  VirtualBox) only with **Allow terminal apps**. Chrome Remote Desktop runs as a web page,
  so only the browser's per-app approval covers it. That list cannot be complete; the per-app approval covers
  other apps that can run commands. The check runs again before every action.
  An approved Finder (or any app with a file browser) can still open a `.command`,
  `.terminal`, `.tool` or script file, or use **Open With** on a gated app: the gate stops
  the computer tools from driving a terminal, not other apps from launching one. Approve
  Finder only when you would let the agent run what it can double-click.
  System Settings is denied as a whole on purpose (as in T3 Code): a per-pane rule would
  miss panes and languages.
- **Unattended turns.** Scheduled turns, messages from a paired device (Connect), bot
  threads (with every worker of a team a bot thread leads, however the team was started)
  and a `pandacode serve` host get no computer tools; for a team task that holds
  for every turn of the run they start (lead follow-ups, workers), and turns an agent starts
  in another task (`start_task`, `send_message`) get none either. An agent's or Connect's
  steer into a run that has computer tools is refused, so the text queues as an unattended
  turn. Every turn a web access tab sends, queues, edits or steers is unattended, and so is a
  goal turn it starts or resumes. Turns that slip past that
  flag (listed in docs/computer-use.md) still meet the presence gate: an app marked
  "always" or allowed for the task is driven without asking only when there was input in
  the last 5 minutes, the screen is not locked and the session is the one on the console
  (not a fast-user-switched one in the background); otherwise the prompt shows and times
  out to deny. "Input in the last 5 minutes" is the system idle time, which any local
  process can reset (for example `caffeinate -u`), so the presence check is a backstop,
  not a boundary: shell access stays the stronger permission. A paired device, a bot or a
  web access tab may decline but never approve a computer tool, or answer a question in a run
  that has computer tools.
- **Teams.** In a team someone at this Mac started, workers' harness approvals are
  approved automatically (`worker_approvals.rs`), so for their computer calls only the
  per-app approval applies.
- **Locked screen.** While the screen is locked or the session is not on the console,
  actions and app actions (launch, activate, hide, quit) are refused, also mid-batch;
  reads stay allowed.
- **Approval.** The first use of an app in a task asks the user (once, this task, always or
  deny), separately for reading it (snapshots) and using it (actions; this covers reading);
  no answer in 120 s refuses the call. "Always" grants are keyed by bundle id, not by
  name, and the prompt shows the bundle id next to the app's name (control, bidi and
  zero-width characters removed from the name, as from the agent's purpose and a handoff
  reason), so an app named like another cannot borrow its grant. If saving an "always" answer fails, the decision
  still applies, no `computer-approval-done` is sent and the window settles the request
  after showing the error. Pasting is refused while the clipboard holds a concealed item,
  also through a menu item or Paste button pressed by ref, a menu item by position in a
  context menu, or one found by its localized Paste title; Services menus (localized titles
  too), the Apple menu and submenus of the application menu are refused. While a menu of
  the app is open, keys that would move through it and any typed text are refused (choose
  items by ref). Known limit: Services items placed flat in a context menu without a
  Services parent (Finder has some) are not recognised; the per-app approval covers them.
  A session or always grant to use an app also answers that task's open prompt to read
  it, so the user is not asked twice. While the main window is hidden or minimized an
  approval or handoff shows the window (without taking focus) and bounces the Dock icon
  until PandaCode is activated. Removing an app from the always-allowed list in Settings,
  or narrowing it from using to reading, also forgets that app's per-task grants.
- **Key chords.** A key chord that fires an Apple menu item, a Services item or an item in
  a submenu of the application menu (up to two levels deep) is refused, matched against
  the app's menu bar by key equivalent. Log Out (⇧⌘Q, ⌥⇧⌘Q), Lock Screen (⌃⌘Q) and
  Force Quit (⌥⌘⎋) are refused even when the menu bar cannot be read. The menu bar walk
  has a 300 ms deadline and stops on a stop; a walk cut short refuses those four and
  whatever it matched.
- **Password fields.** Typing, pasting or setting text in a password field
  (`AXSecureTextField`, the target or the focused element) is refused, and while one has
  focus `key` sends only Tab, Shift+Tab and Escape; a Paste menu item or Paste button
  (by path, ref or point) is refused too. The agent is told to hand the step to the user.
  When the focused element cannot be read, `type` and `paste` without a ref and character
  keys are refused ("couldn't confirm the focused field isn't a password field"). A
  password field's value is never put in the tree. Focus is checked again after a typed or
  pressed Tab, after a Return outside a multi-line text area, and before typing into a ref
  that could not be focused. Known limit: focus is read 100 ms after such a key, so an app
  slower to move focus could take one piece of text into a password field.
- **Drags and pastes.** A drag must end on one of the app's own visible windows: a drop
  onto another app, a terminal or PandaCode is refused. After a paste the clipboard is
  put back only if nobody copied something new in the meantime. Known limit: an agent can
  press ⌘V in a field of an app it may use and then read the user's clipboard (one not
  marked concealed) back in a snapshot, the same access `pbpaste` gives a shell.
- **No launching to read.** A snapshot never starts an app; `pandacode_computer_app
  launch` does, hidden and in the background, after the deny list (checked first, also
  for an app already running) and the user's OK to use it.
- **One task per app.** An act batch or app action holds a lease on the app; another task
  acting in the same app at the same time is refused until the batch ends.
- **Stop.** Control+Option+Command+Escape, **Stop computer actions** in the menu bar item's
  menu, stopping the task, or turning computer use off stops every batch and ends pending
  approvals as not done and handoffs as stopped; turning it off also forgets the per-task grants. A batch
  also stops 10 s before its tool call would time out, when the host drops the call, and
  within 290 s of the call's arrival, the harness's approval wait included.

A way around these safeguards through the computer tools is in scope; what an agent does
with the inherited macOS permissions outside them is not.

## Scope

In scope: the desktop app in this repository (Rust core, webview frontend,
IPC boundary, local servers such as the bots web chat, credential storage) and
the release workflow.

Out of scope: vulnerabilities in third-party coding CLIs or provider services
that PandaCode launches or connects to — report those to their vendors. Actions
an agent takes after you grant it Full access, or approve them, are expected
behavior.
