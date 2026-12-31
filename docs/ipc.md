# Native IPC contract

All command args use camelCase. Types are in src/types.ts. All return Promises via invoke; errors reject with a string. All native data is real; browser preview explicitly uses fixture mode.

`Session.mode` accepts `ask`, `auto`, `plan`, and `full`. The native provider maps
these to its own approval settings; the UI uses harness-specific labels and
descriptions (see [approval modes](approvals.md)). The mode is saved per task.
New tasks and harness changes start in `ask`. Model/permission updates are rejected
while an agent is active, and a new turn explicitly reapplies the selected policy
when resuming an existing harness conversation.

Schema version 14 adds the internal `context_recovery` table, keyed by task with a
message-ID boundary. Required Codex tool-catalog resets queue recovery in the same
transaction as clearing the native session ID. A one-time migration queues tasks
with the exact legacy architect reset notice. Preparation advances the boundary
before recording the new user prompt; the queue survives retries/restarts and is
cleared only for the successfully delivered boundary after turn persistence.
There is no public IPC/type change. See [conversation continuity](providers.md#conversation-continuity).

`Session.worktreePath` is the task's absolute checkout path, or `null` for a task
in its project's main folder. `projectId` always identifies the original project.
Git, files and terminal commands accept `sessionId` to resolve that checkout;
omitting it uses the project folder. A mismatched task/project or missing worktree
rejects instead of falling back to a different checkout. Agent turns use the same
resolver. Worktree tasks cannot change their project, even before the first message.

`create_worktree` creates a branch from the source task's checkout and saves a new,
empty task in the same project. It inherits the harness/model, starts with `ask`
approval behavior, and has no provider resume ID. It does not add a project.
Schema version 4 adds the nullable checkout column. Version 5 folds recognized legacy
app-created worktree projects, including nested worktrees, into their registered main project in one transaction,
preserving task IDs, history, settings and files. An empty legacy worktree receives
an empty task. Custom or ambiguous folder layouts are left intact.

`fork_session_at_message` creates a separate task with the saved conversation
through the selected user or assistant message, inclusive, for every harness.
The message must belong to the source task. Synthetic streaming messages and
internal coordination/change rows cannot be selected. Copying uses the complete
stored prefix across all history pages, independent of display truncation, and
is atomic; it can snapshot a running source without stopping or changing it.
Successful forks emit `sessions-changed` with no data to refresh every window.
The fork retains the source project, harness, model, effort, approval mode and
Codex preferences. It shares the source's existing checkout, including any
uncommitted changes; it does not rewind files or create a Git branch. A missing
checkout rejects instead of silently switching to the main project folder.

The new task starts idle and unarchived, in progress, with fresh message IDs and
no provider resume ID, goal, context-usage snapshot, subagents or team execution
state. A team worker can fork into a standalone task. Its first normal message
uses the existing bounded [conversation recovery](providers.md#conversation-continuity)
handoff (up to 200 recent user/assistant/coordination messages and 64 KiB), so a
provider cannot resume later source context. The complete prefix remains saved
even when that handoff is shortened. Historical tool IDs are regenerated and
unfinished tool snapshots become interrupted history. Source checkout change
records, hidden internal/change rows and execution durations are not copied.
Copying a transcript makes no provider request; starting the new task follows
the ordinary execution path.

`get_message_content` reads the complete saved text of one user message or
assistant response on demand for copying, without the history page's display
truncation. It validates that the message belongs to the selected task and
rejects internal coordination prompts, including recognized legacy user rows.
It is read-only and makes no provider request.

`Session.lastResponseAt` is the Unix-millisecond timestamp of its latest saved
nonempty assistant response, or `null` before the first response. It is independent
of `updatedAt`: prompts, tool/status/error messages and metadata edits do not change
it. Schema version 2 backfills existing responses once in a transaction and updates
the timestamp with subsequent assistant message inserts. Session listing reads the
stored column without loading transcripts. During a live stream, the UI preserves
the latest observed response time until the native transcript is flushed.

`Session.lastPromptAt` separately records the Unix-millisecond timestamp of the
latest nonempty user prompt, or `null` when none exists. Schema version 19
backfills saved user prompts and keeps the value in session metadata, so listing
tasks does not load their transcripts. Internal coordination prompts do not count
as user activity. The sidebar uses the later of `lastPromptAt` and `lastResponseAt`
for its 24-hour Active grouping, sorting, and age label. Sending a prompt updates
the UI immediately while the native send is pending.

`Message.turnDurationMs` is a nullable, nonnegative duration on the user message
that initiated a turn. Schema version 6 adds `messages.turn_duration_ms`. Native
execution measures elapsed time with a monotonic clock, stores it on the exact
initiating row for success, failure or cancellation, and emits `done` afterward.
Repeated completion cannot overwrite the first measurement. Other message rows,
legacy history and startup-interrupted turns retain `null`; no elapsed time is
fabricated during migration or recovery. This adds no transcript rows or polling.

`Session.reasoningEffort` is a nullable, provider-defined effort ID. Schema version 7
stores it with the latest `Session.contextUsage` snapshot (`usedTokens`, nullable
`contextWindow`). `set_reasoning_effort` returns the updated task and rejects active
tasks. Null delegates to the harness's saved settings. Changing a model or harness
resets effort and usage; changing only the project preserves effort. Worktree tasks
inherit effort and begin with no usage snapshot.

Model metadata may expose `reasoningEfforts` (`id`, `name`, `description`),
`defaultReasoningEffort`, and `contextWindow`. Missing metadata does not imply zero
capacity or an invented set of supported efforts. An `agent-event` with `kind: "usage"`
and `data: {usedTokens, contextWindow}` replaces the latest context snapshot without
changing response recency or creating a transcript message. Counts are bounded to
one billion tokens; capacity, when supplied, must be positive. This is current
context information, not accumulated billing usage.

Schema version 8 adds `Session.taskStage` (`pending`, `in_progress`, `review`,
`completed`), `taskDescription`, and nullable Unix-millisecond `completedAt`.
`list_sessions` caps descriptions at 512 Unicode characters; `get_task` returns
full details. `start_task` sends the saved description, falling back to the title.
Both start commands atomically claim the task and enter In progress. Successful
turns enter Review; failures and explicit cancellation remain In progress.
Only `set_task_stage` can mark completion. Completed or archived tasks reject
new turns until reopened or restored, and active tasks reject details/stage edits.
Nothing archives tasks any more: at startup every archived task becomes an
unarchived, completed (Settled) one.

| Command | Args | Return |
|---|---|---|
| architect_get | {sessionId} | TeamSnapshot or null |
| architect_configure | {sessionId, config: TeamConfig or null, architect?: ModelSelection, profileId?: string} | TeamSnapshot or null; configures this task's team only and never the default for new tasks (see `architect_set_team_default`); active parent turns queue a durable pendingSetup, applied after completion; existing assignments retain their selections |
| architect_set_council | {sessionId, council: CouncilConfig or null} | TeamSnapshot; errors when the task has no team. `CouncilConfig` is `{target: 1-10, maxRounds: 1-100 rounds that may start this cycle (default 10), reviewers: 0-8 (0 = the lead decides)}`. Takes effect at once, even during a run; it starts a lead turn only when it ends the `asking` state (see below); a task on another computer refuses it. The snapshot carries `config.council`, each reviewer's `council: {round, lens, score, startedAt}` (`startedAt` once it has run), `councilSince`, `changedAt`, and, while Council is on, `councilStatus: {state: "accepted" or "waiting" or "reviewing" or "dispatch" or "asking" or "fixing" or "passed" or "limit", round, lowest: number or null, target, stale, notice?: string}`, computed natively from the gate's checks and authoritative for the UI: `reviewing` only while a seat is live, `dispatch` when the latest round is incomplete with no live seat, `asking` when the team rests with its below-target refusal as its error, `accepted` when the user accepted this cycle's scores; `notice` is a plain sentence for the user whenever a Council refusal holds the team as its error (asking or paused), else absent. Its wordings: "The lead is asking how to continue: lowest score 8.3, target 9.5, after round 3."; "The team stopped before Council reviewed the work."; "The team stopped with Council round 2 unfinished."; "The team stopped: the work changed after Council round 2."; "The team stopped after Council round 2: lowest score 8.0, target 9.0." Scores print with one decimal. Never match refusal prose. `architect_get` returns it up to date too. Turning Council on while the team is ready or completed sets `councilSince` to now. Turning it off stops the cycle's reviewers that are still out (stopped, abandoned, with a note). A setting that ends `asking` queues one lead turn: with the refusal that now stands, else to verify and finish with each lens's first and final score. A setting that gives a resting team (`ready` or `completed`, Council passed or at its limit) a refusal again, such as a raised `maxRounds` after a round below the target, queues one lead turn quoting it ("The user raised the Council round limit to N, so Council refuses again: …") and the team returns to `running`; a paused team waits for Resume. A setup's `config.council` is never saved as the default or in a team profile. A `turn_changes` summary that rolled up workers' changes carries `ownFiles`, the count of files its own conversation changed, and any summary may carry `lastWriteAt`, when its turn's last write tool ran |
| architect_council_accept | {sessionId} | TeamSnapshot; errors when the task has no team or Council is off, and on a task run from another computer. Accepts this cycle's Council scores (Accept and finish on the Council card): `councilAccepted` holds this cycle's `councilSince`, the gate lets the lead finish, Council stays on, `councilStatus.state` reads `accepted` with `lowest` and `target` kept, the refusal leaves the team's error, the cycle's live reviewers stop, and, when it lifted a refusal, an idle lead is woken once to finish with the first-and-final table. `councilReopened` marks a cycle whose finish was reopened once; a second reopen rests the team. The next cycle reviews as usual |
| architect_profiles | none | TeamLibrary (default setup and named profiles) |
| architect_set_team_default | {setup: TeamSetup or null, profileId?: string or null} | TeamLibrary. Writes the default new tasks inherit: a `setup` stores it (with `council` and `designMode` stripped) and enables inheritance, `null` turns inheritance off and keeps the saved setup and profiles, and a matching `profileId` keeps the saved team's name. Errors when the setup is invalid or `profileId` names no profile or one that does not match. `architect_configure` never writes this; only this command and the Team menu's footer do |
| architect_save_profile | {id?: string, name, setup: TeamSetup} | TeamLibrary; saves template without applying it |
| architect_delete_profile | {id} | TeamLibrary; applied setup and histories retained |
| architect_start | {sessionId, text, imageIds?} | void (starts or queues architect) |
| architect_control | {sessionId, action: "pause", "resume", or "stop"} | TeamSnapshot |
| architect_worker_messages | {sessionId, workerId, beforeId?} | MessagePage (parent-scoped worker history) |
| list_projects | {} | Project[] |
| add_project | {path} | Project |
| remove_project | {projectId} | void |
| rename_project | {projectId, name} | Project; sets the in-app `displayName` (trimmed, at most 80 characters, empty clears it), never the folder `name` or `path` |
| project_icon | {projectId} | string or null; the project's icon as a `data:` URL: the one chosen with `set_project_icon`, else the one found in the folder (`project_icon::find`) |
| project_icon_choice | {projectId} | {kind: "auto", "image", "emoji" or "color", value?: string}; the emoji or `#rrggbb` color as value, never image bytes |
| set_project_icon | {projectId, icon: null or {kind: "image", path?: string, data?: string} or {kind: "emoji" or "color", value: string}} | same as `project_icon_choice`; null resets to Automatic. An image (exactly one of a native `path`, read once, or a base64 `data:` URL) must be PNG, ICO or SVG by content and at most 256 KB and is stored as a copy; an emoji must be one glyph of at most 32 bytes; a color must be `#rrggbb` |
| list_sessions | {} | Session[] (metadata, maximum 500) |
| sessions_missing | {ids: string[]} (at most 2000, each at most 128 characters) | string[]: the asked ids with no task row at all (archived tasks, draft sessions and architect workers have one), in the order given; errors past either limit. Main webview only; boot uses it to drop drafts of threads deleted while the app was closed (see [crash recovery](crash-recovery.md#what-a-launch-restores)) |
| get_task | {sessionId} | Session (full task description) |
| bootstrap_state | {initialSessionId?: string, messageLimit?: number, messageMaxBytes?: number} | {projects: Project[], sessions: Session[], queues: QueuedMessage[], activeSessionId: string or null, activeThread: OpenThreadPayload or null}: `list_projects`, `list_sessions`, `queue_list` (every task) and, for the thread the window last had open, `open_thread`, in one call before first paint. That thread is `initialSessionId` while listed, else the newest unarchived thread of a listed project; with no `initialSessionId`, none. A thread that cannot be read leaves `activeThread` null and the lists usable. A thread in a project with bots reads a full 100-row page at the default limit |
| open_thread | {sessionId, limit?: number, maxBytes?: number} | {page: MessagePage, task: Session, architect: TeamSnapshot or null}: `get_messages`, `get_task` (description capped as in `list_sessions`) and `architect_get` in one call. The tail page defaults to 50 rows within 512 KiB; `limit` is clamped to 1–100 and `maxBytes` to 160 KiB–2 MiB. A corrupt team row returns the page with `architect` null |
| set_visible_session | {sessionId?: string, generation?: number, secondarySessionId?: string, viewerId?: string} | void. The desktop window names the open thread and a second visible one (a tile); empty ids mean none. A `generation` not above the last one seen is ignored. Visible tasks stream at the frame-rate coalescing window, others at the longer background one; before the first report every task counts as visible. `viewerId` is accepted and ignored (web viewers report through the web server) |
| boot_painted | {marks: [name, epochMs][]} | void. The main window drew its first usable frame: the app menu (macOS) and the menu bar item are built now, off the launch path. `marks` (first 64, names cut to 64 characters) are printed only for boot traces |
| prewarm_claude | {sessionId, seq?: number} | number: milliseconds left on the spare, 0 when none was prepared. Starts the next turn's Claude process for an idle local task (not archived, no run or console running, not a worker, cloud or remote task) with the launch `send_message` will build, so Enter adopts it. One spare at a time, for 15 s; returns 0 when the rolling 60 s spawn budget is spent (at most 3 churned spawns and at most 10 unadopted spawns; an adopted spare or a reservation that never spawned gives its slot back). A `seq` claims a sequenced ticket; an older one than the latest request or cancel returns 0. Ids over 256 characters or a shutting-down app return 0 |
| cancel_prewarm | {sessionId?: string, seq?: number} | void. With `seq`, a sequenced cancel (for `sessionId`, or any task) that invalidates older `prewarm_claude` tickets; without it, discards the spare of `sessionId`, or every spare when no task is given |
| create_board_task | {projectId, provider, model, mode, title, description} | Session |
| update_task_details | {sessionId, title, description} | Session |
| set_task_stage | {sessionId, stage: "pending" or "review" or "completed"} | Session |
| start_task | {sessionId} | void (returns after task spawned) |
| configure_window_appearance | {reducedTransparency: boolean, increasedContrast: boolean, darkMode?: boolean, translucent?: boolean} | {platform: "macos" or "other", material: "liquidGlass", "vibrancy" or "solid"} |
| create_session | {projectId, provider, model, mode} | Session |
| fork_session_at_message | {sessionId, messageId: number} | Session (new standalone task, inclusive saved history) |
| configure_session | {sessionId, provider, model, projectId?} | Session |
| set_reasoning_effort | {sessionId, reasoningEffort: string or null} | Session |
| update_session | {sessionId, title?, archived?, model?, mode?} | void |
| get_messages | {sessionId, beforeId?: number} | {messages: Message[], hasOlder: boolean} (latest 100, chronological) |
| get_message_content | {sessionId, messageId: number} | string (complete saved user/assistant text) |
| send_message | {sessionId, text, imageIds?: string[]} | void (returns after task spawned) |
| stop_session | {sessionId} | void |
| respond_approval | {sessionId, requestId, approved} | void |
| list_providers | {} | Provider[] |
| list_slash_commands | {sessionId, force?: boolean} | {commands: SlashCommand[], warnings: string[]} |
| resolve_slash_command | {sessionId, text} | {action: string or null, arguments: string, acceptsAttachments: boolean} |
| list_provider_models | {provider} | ProviderModel[] (identity, supported effort choices, optional default effort/context window) |
| git_status | {projectId, sessionId?} | GitStatus |
| git_diff | {projectId, sessionId?, path?, staged?: boolean} | string (max 256 KiB) |
| git_stage | {projectId, sessionId?, paths: string[], staged: boolean} | void (true stage, false unstage) |
| git_commit | {projectId, sessionId?, message} | string |
| create_worktree | {sessionId, branch} | Session |
| list_files | {projectId, sessionId?, path?: string} | FileEntry[] (one folder, max 500) |
| search_files | {projectId, sessionId?, query: string, limit?: number} | FileEntry[] (project-relative filename matches; default 40, max 100) |
| read_file | {projectId, sessionId?, path} | string (max 128 KiB) |
| start_terminal | {projectId, sessionId?, cols, rows} | string (terminal ID) |
| write_terminal | {terminalId, data} | void |
| resize_terminal | {terminalId, cols, rows} | void |
| close_terminal | {terminalId} | void |
| get_metrics | {} | Metrics |
| list_local_servers | {} | {port, process, url}[] |
| browser_open | {url, bounds: {x,y,width,height}} | BrowserStatus |
| browser_bounds | {bounds: {x,y,width,height}, visible} | void |
| browser_action | {action: "back" or "forward" or "reload" or "stop"} | void |
| browser_pick | {enabled} | void |
| browser_capture | {} | BrowserScreenshot |
| browser_close | {} | void |

Browser commands are restricted to the trusted `main` webview. Events sent only
to that view are `browser-state` (URL/title/loading/navigation state) and
`browser-element` (bounded selected DOM context). BrowserStatus,
BrowserScreenshot, and BrowserElement are defined in src/types.ts. Screenshot
IDs resolve only inside the managed browser capture directory. See
[browser behavior and resource limits](browser.md).

Events: `agent-event`: AgentEvent; `terminal-event`: TerminalEvent. Text events are deltas. Tool events carry an activity label and an optional normalized `tool` snapshot. Approval includes an opaque requestId; respond exactly once. Done marks the end; error shows failure. Session carries the provider resume ID and is managed natively. Persist user+assistant+tool/error/status messages, not each token. Subscribe before send_message. Avoid dropping background thread events; refresh sessions on done.

Approval request IDs are scoped to their task and run. Native code rejects stale,
foreign, repeated, or stopped-run replies and keeps a task waiting while any other
approval remains outstanding. `approval_cancelled` removes only its matching
request; receiving it after completion cannot restart a UI stream. A run queues
its `done` event before releasing its execution slot for another start of that task.

`message_start` separates main assistant messages before their first nonempty text
delta. Its optional data contains a bounded `messageId` and `phase`; it creates no
history row. New tool calls also end the preceding text segment, while progress
and completion updates to existing tool IDs leave the current response intact.
`note` is PandaCode's own run-end line: it ends the current text segment and saves as a
`system` row, shown in the transcript but never counted as the agent's reply.

Conversation and Board share the same live response buffer. Incoming text is
painted on the next frame and sanitized Markdown updates are coalesced at 32 ms,
reusing existing nodes and completed blocks. Background tasks keep receiving text
without mounting additional transcripts. At `done`, the final buffer stays visible
until saved messages replace it. A failed history load retains that text and offers
an explicit retry rather than leaving a blank response or silently discarding it.

Submission preparation is locked per task, so file reads or a pending start cannot
block another task. Background token, tool-output and status events update bounded
buffers without rebuilding navigation. Running, recency and approval changes share
one navigation frame. Hidden transcripts pause rich rendering and elapsed-time
updates, then catch up when shown.

`get_messages` returns at most 100 messages for the requested session, strictly
before `beforeId` when supplied. `hasOlder` reports whether that session has
messages before the returned page. Message IDs are global across sessions, so
their numeric values do not indicate whether a task has older history. The UI
offers earlier messages only when `hasOlder` is true and replaces the visible
page when paging, keeping transcript memory bounded.

`configure_window_appearance` updates only the calling window on the AppKit main
thread. macOS accessibility settings override the requested preferences. The
frontend serializes updates and exposes transparency only after a successful reply;
failures, other platforms and browser preview retain opaque surfaces. The native
material is reused until its type changes and released when its window closes.
`darkMode` updates window chrome and the material's Aqua/DarkAqua appearance;
omitting it selects the dark default. Theme changes reuse the material.
`translucent` opts into the native glass or vibrancy (Settings → Appearance →
Window glass); absent or false keeps the window solid, which is the default.

`AgentEvent.tool` contains `{id, name, status, input, output}`. Status is `running`,
`completed`, or `failed`; input and output are plain text. Each snapshot replaces
the previous snapshot with the same ID. Native code prefixes provider IDs with a
per-run UUID so subsequent turns cannot overwrite earlier calls. Raw IDs and names
are limited to 256 UTF-8 bytes, input to 4 KiB, and output to 8 KiB, with explicit
truncation notices. Opaque provider payloads are not sent through IPC.

Schema version 3 adds a nullable `messages.tool_id` and a unique index on
`(session_id, tool_id)`. Tool start, progress and result update one row, retaining
its original message ID and position. Its content is versioned JSON:
`{type: "tool_activity", version: 1, ...tool}`. Storage permits up to 96 KiB of
serialized JSON to accommodate escaping without truncating valid records. Legacy
tool strings remain readable; missing historical details are identified in the UI.
Unfinished tools are settled with an explanatory failure note when a turn ends or
an interrupted session is recovered at startup. Tool updates do not change a task's
last assistant response timestamp.

`AgentEvent` kind `subagent` carries a full snapshot in `data` (per child, previews keep 64 tools, 4 KiB of tool input, 8 KiB of output and 256 KiB of response; there is no cap on children):
`{id, parentId, name, prompt, status, response, tools, startedAt, updatedAt}`.
Timestamps are Unix milliseconds; status is `running`, `waiting`, `completed`,
`failed`, or `stopped`. The run UUID scopes child and parent IDs, while nested
tool IDs also include the child ID. Snapshots replace by ID and never become
parent transcript messages. `list_subagents({sessionId})` returns a light row for
every child (no tools, a short response preview, `toolCount`), combining current
in-memory work with persisted history; `get_subagent({sessionId, agentId})` returns one full
snapshot. The UI must preserve events received after a history request started when
merging its reply, and a light row never replaces full data.

Schema version 9 stores child snapshots in a separate indexed `subagents` table,
independent of the parent message window. First sightings and status transitions
are saved immediately; intermediate text/tool snapshots checkpoint at most once
per second per child and flush when the parent turn ends. Stored history keeps
every child. A successful or
stopped parent settles children that never reported completion as `stopped`;
a failed parent marks them `failed`. Startup recovery settles leftover live
children as `stopped`, preserving their last saved work. Abrupt process loss can
lose updates since the latest checkpoint. Availability and detail depend on what
the installed provider protocol reports; the app does not infer unseen work.

`configure_session` rejects active turns and accepts supported provider IDs. PandaOS install
chats have an additional [provider restriction](#pandaos). Model IDs may contain at most 200
UTF-8 bytes. An existing conversation can change its model while retaining the same provider.
A different provider is allowed
only when the task has no persisted messages and no provider resume ID; this check
includes history outside the visible message page. Switching provider resets the
permission mode to `ask`. The optional `projectId` must identify a registered project;
changing projects requires the same empty-history and absent-resume-ID conditions.
Omitting it preserves the current project. A project-only change preserves the task
ID, provider, model, permission mode, title, archive state, status, creation time and
last-response timestamp. The command returns the updated session. The check and update occur
under the same agent/store locks as turn startup, with an atomic database condition.

`list_provider_models` loads metadata on demand; `list_providers` does not perform
this lookup. Keep invocation `id` separate from display `name` and `description`.
Claude projects SDK initialization metadata and resolves release names from the
supplied model ID; Codex retains `model/list` display names; Kimi projects only model
fields from its configured CLI catalog. No prompt or inference is needed. See
[provider integration details](providers.md) for sources, bounds and cleanup.

The UI caches catalogs for five minutes and refreshes on the next request, without
polling. Failed requests are retried on reopening. Unknown providers, unavailable
CLIs and failed catalogs reject with a string; default/current and custom model IDs
remain usable. Account and organization restrictions still apply at execution.


## Slash command dispatch

`SlashCommand` contains `id`, leading-slash `name`, `description`, nullable
`argumentHint`, `kind` (`prompt`, `action`, or `unsupported`), `source`, and
nullable `reason`. Native invocation metadata, including discovered skill paths,
is never serialized. `list_slash_commands` resolves the saved task's provider and
checkout; the frontend does not supply discovery paths or arbitrary executables.

`resolve_slash_command` validates the current draft and identifies app controls.
It returns no expanded prompt or private skill binding. `send_message` resolves
again natively and rechecks the provider, checkout, and original text under the
execution claim lock. Bypassing the UI cannot send an unsupported/unknown command
as ordinary model text or call an app-control command through a model run.

A parent-session `agent-event` with `kind: "commands_changed"` invalidates the
composer's metadata cache without creating a transcript row or modifying run
status. Raw metadata stays native. Native catalog changes replace existing
entries and cannot be overwritten by stale in-flight discovery.

`skill_manager_add`, `skill_manager_restore`, `skill_manager_uninstall` and
`skill_manager_undo_uninstall` forget the cached catalogs of the checkout they
changed, or of every checkout for a user-level change, so a skill's `/` command
is listed on the next `list_slash_commands` rather than after the five-minute
cache. Switches need no invalidation: they are applied when a catalog is read.

Maintenance commands such as compaction restore the previous board stage during
finalization. Normal task completion still moves development work to Review.

## Goals and command workflows

`task_goal(sessionId, request)` accepts a tagged `set` (objective, nullable
`tokenBudget`), `get`, `pause`, `resume`, or `clear` request. It derives the native
Codex ID from the saved task. Returned `GoalState` is the validated native goal:
`threadId`, `objective`, `status`, `tokenBudget`, `tokensUsed`, `timeUsedSeconds`,
`createdAt`, `updatedAt`. A missing/cleared goal is null. Get is observational and
never resumes a thread. Set/resume share the task execution limit and startup
admission checks; live controls use the existing provider connection.

`agent-event` adds `goal`, `goal_ready`, `goal_input`, `turn_start`, `turn_complete`,
and `task_settings`. Goal events carry authoritative state or null; `goal_ready`
acknowledges a startup operation only after persistence. `goal_input` records a
live goal edit as user input. Turn boundaries flush response segments and
namespace repeated tool IDs. `task_settings` persists normalized, acknowledged
Codex collaboration/service settings. None of these metadata events invents
assistant responses.

`codex_command(sessionId, request)` exposes only the typed usage, hooks,
preferences, selected imports, conversation inventory, and plugin operations.
`codex_jobs(sessionId, stopId?)` lists live background commands or stops one
verified process belonging to this running task. `set_task_preference` accepts
only Plan/Fast toggles; the selected model is resolved and Fast availability is
checked against its current native catalog.

`fork_codex_task(sessionId, remoteId?)` forks the saved Codex conversation or
adopts a verified conversation in this checkout. Adoption imports bounded history
and indicates truncation. `archive_codex_task` updates both native and local task
state. `export_task` returns at most 8 MiB of Markdown; `save_task_export` writes
the export to a selected absolute .md/.txt path.

`start_harness_terminal(sessionId, cols, rows)` derives the executable, checkout,
model, mode, and saved conversation natively. The UI never supplies an executable
or shell program. It starts the actual harness directly in a managed PTY. A task
cannot run in both an agent and a harness console. Terminal command text is
validated and inserted only after the user presses the visible button; Enter is
not sent automatically. Console-only interaction remains in the native console;
it is not presented as a synthetic assistant response.

## Saved turn changes

Schema 13 adds immutable `turn_changes` summary records and on-demand
`turn_change_files` patch bodies. Completion appends a message with `role: "changes"`,
empty content, and `turnChanges: {id, files, additions, deletions, truncated,
concurrent, attributed, error?}`. New captures set `attributed: true`; legacy
whole-checkout captures default to false and are not rendered as task changes.
Each file has `path`, optional `oldPath`, a status
(`added`, `modified`, `deleted`, `renamed`), nullable line counts, and
binary/truncation flags. The UI also accepts `turnChanges` on legacy user messages.

`agent-event` with `kind: "turn_changes"` contains
`data: {messageId, turnChanges}` after persistence and before the final `done`.
Native goal continuations emit a boundary for every completed turn. This event
does not mean the whole goal or team has finished. Transcript requests include
summary metadata in their existing bounded page; they never include patch bodies.

`turn_change_diff(sessionId, changeId, path)` verifies all three against saved
records and returns `{path, oldPath?, patch, binary, truncated, error?}`. It never
reads the current checkout. Removed historical bodies return an explicit retention
notice. Worker snapshots use the worker's session ID. See
[turn changes](turn-changes.md) for capture semantics and limits.

Task-scoped Run Script discovery, execution, and preview readiness commands are
documented in [Run and preview](run-project.md). Execution uses the existing
managed terminal event/lifecycle contract; it never interpolates shell commands.

## Crash recovery

Main webview only; see [crash recovery](crash-recovery.md).

- `crash_recovery_take()` returns `{ crashedAt, summary, hasReport, restarted, restartsPaused, agentsInterrupted } | null` (the stored notice's report file name is never sent): the notice for a launch that follows a crash, which `crash_guard::start` took out of `crash-guard.json` (the desktop state file; `serve` uses `crash-guard-serve.json`) during setup, after the single-instance plugin (so a duplicate instance never consumes it, and a guard still pausing before its relaunch sees it taken and starts nothing), and kept in memory; the same notice on every call until `crash_recovery_shown`, so a page that died or reloaded before showing it gets it again, and `null` after that for the rest of the run (a notice never reported shown is written back to `crash-guard.json` at a deliberate exit, for the next launch; it stays held, and if the page then shows it after all, `crash_recovery_shown` removes that copy again); `null` too when this run is not set up for a guard (the guard is off, or no relaunch target), in which case the notice was dropped at startup, and when the startup could not take it (lock not had within 2 s, or a notice that could be neither cleared nor removed). `crashedAt` is ms since the epoch; `summary` is `null` or one of a closed set of causes (`Panic`, `Crashed with <signal name>`, `Crashed with <Windows exception phrase>`; `policy::public_cause`), never panic text, and the frontend still only shows it through `plainCause`; `restarted` is true only when this launch is the guard's own relaunch for that crash (its `--crash-restart` mark matches; `Pending::confirmed`), or the notice was put back by such a launch (false when restarts were paused, the switch was off, the relaunch failed or died before taking the notice, or the user opened PandaCode meanwhile); `agentsInterrupted` is true when this launch's database recovery marked at least one non-archived task that was running when PandaCode stopped as Interrupted, or when the notice carried that from an earlier run that never showed it (a second crash or a quit before the page showed the notice; `Pending.agentsInterrupted`); the frontend treats it as optional: when present it alone decides, and only when it is absent does a task heuristic (a non-archived task Interrupted within a day before the crash) decide.
- `crash_recovery_shown()` returns nothing: the page reports that the crash notice is on screen, and `crash_recovery_take` answers `null` for the rest of the run (`crash_report_reveal` still knows the notice's report); the guard is told `shown`, and `interrupted` stops being sent, so stopped agents are never claimed by a later crash. The frontend calls it once, right after the notice is shown; a failure is logged.
- `crash_restart_enabled()` returns `boolean`: the switch as saved in `crash-restart.json` right now (another process on the same data directory, such as a desktop app beside a `serve` host, may have changed it), or, when that file is missing or cannot be read, the value this process loaded at startup or last set (on by default). Settings reads its switch from this call, and the crash notice asks it when the guard did not restart.
- `set_crash_restart_enabled({ enabled })` saves `crash-restart.json` and sends `arm`/`disarm` to the guard (a dropped line is resent with the next resync; with no guard in this run the saved value applies from the next launch). Rejects with "Could not save the setting: …" when the file cannot be written.
- `crash_report_reveal()` (the notice's Show crash report, which leaves the notice showing, and Settings' Show latest crash report) shows in the file manager the report of the notice this run took (its `report` file name, kept natively) while that file exists and is not dated more than a day ahead, otherwise the newest panic or crash report in `crash-reports/` (never a webview report); rejects with "There is no crash report on this computer." when there is none, also when the report was pruned before the file manager could show it. The path never reaches the webview.
- Event `app-quitting` (no payload), sent to the main webview by `on_run_event` on the first `ExitRequested` of a deliberate exit (Quit from the app menu, Cmd+Q, the menu bar item or a quitting window close, an update restart, the window dialog's Restart PandaCode), before shutdown and without waiting for the page, or at `RunEvent::Exit` when no such shutdown began (on macOS the Dock's Quit and logout, which skip `ExitRequested`; the page may not handle it by then): the page clears its restoring mark and window-death note (`leavePage` in `src/launch-restore.ts`; drafts need nothing, since each change is already written), since WKWebView may not fire `pagehide` on Cmd+Q.

## PandaOS

Settings → Connections → PandaOS; see [PandaOS](pandaos.md) for the page and [PandaOS storage,
validation and tests](pandaos-validation.md) for the storage, [locking](pandaos-validation.md#locking)
and [validation parity](pandaos-validation.md#validation-parity) summary. Implemented in
`src-tauri/src/pandaos.rs` (storage, commands, probes) with field validation in
`src-tauri/src/pandaos_validate.rs`. Targets hold no secrets; the `boat` API key goes through
`cloud_connect`. Target records use camelCase fields and refuse unknown fields
(`deny_unknown_fields`) both when saved and when `pandaos.json` is loaded. The file is `{
schemaVersion, targets }` (`Stored`, also `deny_unknown_fields`): every save writes `schemaVersion:
1` (`SCHEMA_VERSION`); a file without it loads as version 1, and `0` or a version above 1 rejects
with "Could not load PandaOS targets: pandaos.json uses schema version N which this version of
PandaCode does not support." (never rewritten). Optional `Target` fields default when missing
(`sshPort` 22, `installMethod` `kexec`, empty strings, `false`, empty lists), so older files load
cleanly while unknown or secret keys are still refused. `createdAt` and `updatedAt` must be nonnegative
JS safe integers (at most 2^53 − 1, `MAX_SAFE_JS_INT` = `9_007_199_254_740_991`): `validated_in_range`
enforces the bound on both load (`revalidate_one`) and save, rejecting with "Timestamp is out of
range.", and `upsert` clamps the timestamps it writes (`.min(MAX_SAFE_JS_INT)`, with `updated_at` =
`now.max(previous + 1)` via `saturating_add`) so a save never produces a value the settings cannot
read back. The store sits behind one mutex; a poisoned lock is recovered
(`PoisonError::into_inner`), since the list is only ever replaced whole.

Field rules (`validated`, shared by saves and loads; control characters are refused before trimming,
so `"box\n"` never passes as `"box"`, and only ASCII spaces are trimmed (`trim_matches(' ')`, the
wizard's and preview's `trimSpaces`), so an edge NBSP, U+3000 or U+2028 is refused by the field's
rule instead of being stripped as JS `trim()` would):

- `name` (`validate_name`, mode-aware): for `boat-server` a free-form label, checked for unsafe
  characters on the raw value before trimming (so an edge `Cf` or `Zs` character is refused, not
  trimmed away), of 1 to 60 Unicode code points (`chars().count()`; the wizard and preview count
  `[...value]` and `toWire` slices by code points, so an astral character never counts twice or
  splits) without quotes, `<`, `>`, control characters, or invisible, format and spacing characters
  (`is_unsafe_label_char`, mirrored by the wizard's and preview's `BIDI_RE`): every Unicode format
  character (general category `Cf`, including U+00AD soft hyphen, U+0600–U+0605, U+061C, U+06DD,
  U+070F, U+0890–U+0891, U+08E2, U+180E, U+200B–U+200F, U+202A–U+202E, the whole U+2060–U+206F block
  (including the unassigned U+2065, which the wizard's and preview's `BIDI_RE` refuse too for
  parity), U+FEFF BOM, U+FFF9–U+FFFB, U+110BD, U+110CD, U+13430–U+1343F, U+1BCA0–U+1BCA3,
  U+1D173–U+1D17A and the U+E0001/U+E0020–U+E007F tags), every non-ASCII space (`Zs`: U+00A0,
  U+1680, U+2000–U+200A, U+202F, U+205F, U+3000), U+2028–U+2029 line and paragraph separators, and
  invisible fillers (U+034F, U+115F–U+1160, U+3164 and U+FFA0 Hangul fillers, U+17B4–U+17B5,
  U+180B–U+180F, U+2800 Braille blank, U+FE00–U+FE0F and U+E0100–U+E01EF variation selectors,
  U+FFF0–U+FFFF specials); for every other mode a device name matching
  `^[A-Za-z0-9][A-Za-z0-9-]{0,59}$`, because it reaches shell commands.
- `host` (`is_strict_host`): empty, a host name (dot-separated 1 to 63 character labels of letters,
  digits and inner dashes, at most 253 characters, no `_`, empty label or trailing dot), an IPv4
  address (a host of only digits and dots must parse as `Ipv4Addr`, so `999.999.999.999` and `1.2.3`
  are refused, matching the wizard's `isValidHost`), or an IPv6 literal that parses as `Ipv6Addr`,
  bare or fully bracketed (no half brackets, ports or zone ids). It can never be an SSH option such
  as `-oProxyCommand=…`.
- `sshUser`: empty or up to 32 letters, digits, `.`, `_` or `-`, starting with a letter or `_`.
  `sshPort`: 1 to 65535 (default 22).
- `domain`: empty or lowercase ASCII dotted labels ending in a 2 to 63 letter top-level label, 4 to
  253 characters (the `panda-install.sh` rule; `DOMAIN_MAX` in the wizard and preview); uppercase is
  refused, not folded.
- `acmeEmail` (`validate_acme_email`): optional on every profile, `server` included; blank (after
  the ASCII-space trim) is stored as `""` and the walkthrough then omits `--acme-email`; otherwise
  `validate_email`: `local@domain` with exactly one `@`, a local part of `[A-Za-z0-9._%+-]` that may
  not start with `-` (Rust, the wizard's `isValidEmail` and the preview all refuse it), at most 254
  characters (`MAX_EMAIL`, `EMAIL_MAX`), and a domain passing the `domain` rule.
- `boatApiUrl` (`parse_boat_url`): empty, or at most 2048 characters (`MAX_URL`; `URL_MAX` in the
  wizard and preview) checked whole before parsing (no control characters or whitespace, ASCII only
  so look-alike letters are never turned into punycode, a literal `https://` or `http://` prefix
  (case-insensitive), so `https:host` and `https:/host`, which `Url` reads as `https://host`, are
  refused, nothing after `://` may start with `/`, so `https:///evil.com` and `https:///@evil.com`,
  which `Url` reads as `https://evil.com`, are refused, no `@` or `%` in the raw authority (the text
  before the first `/` after the scheme), so `https://@evil.com` and `https://:@evil.com`, whose
  empty user info `Url` drops, and percent-encoded hosts such as `https://exa%6dple.com`, which
  `Url` decodes, are refused (`%` stays allowed in the path); the wizard and preview run the same
  raw checks in `boatAuthorityError`, no `?` or `#`, and none of `URL_SHELL_CHARS`: `'`, `"`, `` `
  ``, `$`, `\`, `;`, `|`, `&`, `<`, `>`, `(`, `)`, `{`, `}`, `*`, `!`, `^`), then a parseable URL
  with no user name, password, query string or fragment, a host that passes the strict `host` rule
  (so shell metacharacters such as `&`, `;`, `$`, `(`, `{`, `!` or `*` that `Url` would keep in a
  host name are refused), and `https://`, or `http://` only to `localhost`, `127.0.0.1` or `[::1]`.
  `validate_boat_url` (saves and loads) stores the canonical form (`canonical_boat_url`): the
  WHATWG/`Url` serialization (lowercase scheme and host, default port dropped, `1.2.3` → `1.2.0.3`,
  dot segments resolved) without the lone `/` of an empty path, so `https://API.Example.com:443` is
  stored as `https://api.example.com`; the wizard's `toWire` and the preview store the same string
  (`canonicalBoatUrl`). All three enforce the same 2,048-character cap on the canonical URL, so
  expanding abbreviated IPv4 or encoding the path cannot exceed it.
- `mode`, `profile`, `installMethod` and `agentClis` come from fixed vocabularies (`agentClis` and
  `checkedSteps` are de-duplicated in order, after a raw pre-dedup cap: more than 16 `agentClis`
  (`MAX_CLIS_RAW`, "Choose up to 16 agent CLIs.") or 32 `checkedSteps` (`MAX_STEPS`, "Track up to 32
  checklist steps.") are refused before any per-item work, so a huge array of repeats never passes).
  `one_of` (`mode`, `profile`, `installMethod`) runs `trimmed`: a control character anywhere is
  refused before trimming and only ASCII spaces are trimmed, so `"connect\n"` and a NBSP-padded
  `"\u00a0connect"` are refused with "Choose a valid …". `validate_agent_clis` trims only ASCII
  spaces and leaves a value containing a control character untrimmed, so `"claude-code\r"` is
  refused as unknown ("“…” is not a supported agent CLI.", showing at most 40 characters with
  control characters dropped); `checkedSteps` holds up to 32 ids of up to 64 lowercase letters,
  digits, `-` or `_`; `id` (`validate_id`, on loads and on saves that send one) must match
  `^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$`, so it can never carry markup or quotes into the settings; new
  ids are UUIDs.
- Cross-field rules (`cross_check`, after every field passed on its own, enforced on both save and
  load; mirrored by the preview's `crossCheck` and the wizard's `validateTarget` / `toWire`): `host`
  and `sshUser` are required for kexec remote installs and on `connect` with `t3Direct` ("Enter
  the SSH host for this setup." / "Enter the SSH user for this setup."). For `install-remote` with
  `iso` the host is optional and the user is optional when the host is blank. on `install-usb` with `t3Direct`
  the host stays optional until first boot and is validated only when given (the wizard and
  preview then also require `sshUser`); `boatApiUrl` is
  required on `boat-server` ("Enter the boat API address, such as https://boat.example.com.");
  `domain` is required on `server`-profile installs only (`install-remote`, `install-usb`; not
  `connect` with `server`, "Enter the domain for this server install."); and box setups
  need at least one access method (`connectPandaCode`, `connectT3Code` or `t3Direct`; "Pick a way to
  reach the box to continue."). A `connect` setup with the `server` profile can select at least one
  agent CLI instead. A `server` install (`install-remote` or `install-usb`) can omit both. A stored target that
  breaks one fails the load like any invalid field.

`parse_boat_url` is the one URL check for `pandaos_save_target`, `pandaos_probe_boat` and
`cloud_connect` (through `validate_https_boat_url`, which also returns the `canonical_boat_url`
form, so `cloud_connect` saves the same canonical address a PandaOS target stores), and
`Boat::connected()` (`src-tauri/src/cloud/boat.rs`) revalidates the endpoint before use. The
connection list reads and validates the same effective endpoint (see below).

The fixture `tests/fixtures/pandaos-validation.json` contains 150 entries: 136 field cases, eight
`crossField` cases and six rejected `malformedWireCases`. Rust tests all three groups. The wizard
and browser preview test compares the 144 field and cross-field cases and separately rejects
each malformed case in the preview. The preview checks strict wire types before field validation
and enforces Rust's timestamp bounds on seeded targets.
For the empty `boatLabel` `""`, `toWire` fills in a default name. The Rust fixture test treats
that input as accepted directly because `validate_name` expects the stored name.

Reading: `pandaos.json` is read only when it is a regular file. `symlink_metadata` refuses a
symlink, directory or FIFO (named pipe) before opening; on Unix the file is opened with `O_NOFOLLOW
| O_NONBLOCK`, so a symlink swapped in after the check is not followed and a FIFO never blocks while
the store mutex is held; the opened handle's metadata is checked again. On Windows (stdlib only, no
extra native crates) every open of `pandaos.json`, its temp file and `pandaos.lock` passes
`FILE_FLAG_OPEN_REPARSE_POINT` (`windows_no_follow`), so a symlink or junction is opened itself
rather than followed, and the opened handle is refused when its attributes carry
`FILE_ATTRIBUTE_REPARSE_POINT` or it is not a regular file (`is_plain_file`, `ensure_plain_file`:
"is a link, junction or folder, not a plain file"), closing the same check-then-open race as Unix
`O_NOFOLLOW` plus `0o600`. Anything else rejects with "The PandaOS targets file is not a regular
file (a link, folder or pipe); replace pandaos.json with a plain file." (a load error, so saves and
deletes refuse too).

`pandaos_save_target` and `pandaos_delete_target` hold an exclusive cross-process lock across
refresh → change → write → rename. `lock_for_write` tries the advisory lock on `pandaos.lock`
first (`open_lock_file`, read-write and never truncated, mode `0o600` and
`O_NOFOLLOW | O_NONBLOCK` on Unix). On filesystems where advisory `flock` is unsupported
(`ErrorKind::Unsupported`, or Unix `ENOLCK`, `ENOSYS`, `ENOTSUP` or `EOPNOTSUPP`), writers
serialize through the sibling `pandaos.json.dotlock`. A sibling temp file (mode `0o600` on
Unix) records `pid=`, `ts=` (Unix milliseconds), `token=`, `host=` and `start=` when
process start identity is available. Then `hard_link` publishes it
atomically with an atomic exclusive rename fallback on filesystems without hard links.
Dropping the advisory handle unlocks it and leaves its file on disk. `DotLock` cleanup on drop
removes a regular lock file only if its identity and original `token=` still match.
The sibling `.reclaim` lock serializes recovery. Acquisition can recover a regular orphan
file after rechecking that it still matches the inspected file. Recovery requires
`owner_is_gone == Some(true)`. Foreign-host and unverifiable locks are retained regardless of age.
See [Locking](pandaos-validation.md#locking) for the fallback rules.

Both methods poll every 15 ms (`LOCK_POLL`) and fail closed if still held after 3 s
(`LOCK_TIMEOUT`). `LOCK_TIMEOUT_ERROR` reads "Timed out waiting for the PandaOS settings lock;
another PandaCode window may be saving.". An advisory file that cannot be opened for writing or
any other lock error rejects with "Could not lock PandaOS targets: …". `pandaos_load` takes a
shared advisory lock and reads unlocked if opening the advisory file fails or advisory locking
is unsupported. The atomic rename keeps these reads consistent.

Persistence: each save or delete first sweeps `pandaos.*.tmp` files older than 1 hour
(`STALE_TEMP_AGE`, left by a crashed save; best effort, regular files only, never the current temp
file), then serializes the whole list to a fresh `pandaos.<uuid>.tmp` beside `pandaos.json`, opened
with `create_new(true)` (never following a planted symlink) and mode `0o600` on Unix, writes it,
calls `sync_all()`, then atomically `rename()`s it over `pandaos.json`; on Unix the parent directory
is then opened and `sync_all()`ed (a failure there is logged, not returned, since the new file is
already in place). Immediately before the `rename()`, `replace_unchanged` re-reads `pandaos.json`
and compares it with the bytes last read or written (`disk`); if they differ, nothing is replaced
and the call rejects with "PandaOS targets were changed outside PandaCode; retry your change.". If
the write, this check or the rename fails, the temp file is removed; write and rename failures
reject with "Could not save PandaOS targets: …". On non-Unix platforms there is no POSIX `0o600`
mode and no directory fsync (`sync_dir` is a no-op); that is acceptable because `pandaos.json` holds
no secrets.

External edits: the store keeps the bytes it last read from or wrote to `pandaos.json` (`disk`), and
`pandaos_load`, `pandaos_save_target` and `pandaos_delete_target` all read the file first
(`refresh`). Unchanged bytes reuse the loaded list; changed bytes (a hand edit, a second instance)
are parsed and re-validated, so a valid outside change is reloaded and the save or delete applies on
top of it, while an outside change that makes the file invalid becomes the load error and the save
or delete refuses without overwriting it.

- `pandaos_load()` returns `{ targets, sshInstalled }`: the saved targets from `pandaos.json` and
  whether an `ssh` client file is on `PATH` or a common install folder (nothing is run). Loading
  re-validates every stored target with the same checks as a save and refuses repeated ids, so a
  hand-edited bad value never loads. A missing file is an empty list. When the file is over 512 KiB,
  lists more than 50 targets, is not valid JSON or holds an invalid target, it rejects with that
  error (for example "PandaOS target 2 in pandaos.json is not valid: …"); a JSON error from
  `parse_file` reads "Could not load PandaOS targets: pandaos.json is not valid (…)." with the serde
  message capped at 300 characters (`MAX_PARSE_ERROR_CHARS`, `cap_chars` never splits a character
  and appends `…` when cut), so a huge hand-edited value is never echoed back whole; the file is
  never overwritten while damaged (saves and deletes reject with the same error), and each later
  `pandaos_load` reads it again, so the page's **Retry** recovers once the file is fixed or removed
  without restarting PandaCode.
- `pandaos_create_install_chat({ provider, model, title?, host, operation })` returns a `Session`
  in Ask first mode (`ask`). `operation` must be `install-remote` or `install-usb`.
  The SQLite transaction creates the session and persists `pandaos_install_locked`,
  `pandaos_install_host` and `pandaos_install_op` on its `sessions` row before commit.
  Readable legacy `pandaos-install-locks.json` entries are backfilled in the schema migration.
  A database-backed lock survives a missing sidecar. The fallback for older entries treats
  sidecar read or parse errors as locked.
  Trade-off: the three lock columns are additive (`storage/pandaos_lock.rs`), so `PRAGMA
  user_version` stays at schema 37 and an older PandaCode release can still open the database
  after a rollback. That older release does not know the columns (and the sidecar is no longer
  written), so it ignores the lock: there a locked OS-install chat can be switched out of Ask
  first. Coming back to this build restores the lock, since locks only turn on. Bumping the
  schema version instead would have made every older release refuse the whole database.
  `update_session` refuses any other mode for a locked chat with
  “PandaOS OS-install chats stay locked in Ask first mode so every disk-writing command requires your approval.”
  Creation and `configure_session` enforce `PROMPTING_STANDARD_HARNESSES`
  (`claude`, `glm`, `mimo`, `alibaba`, `grok`, `pi`, `omp`, `cline`, `kilo`, `hermes`, `antigravity`,
  `github-copilot`). Run admission checks both mode and provider, as do `start_harness_terminal`
  and `write_terminal` for running harness terminals. Architect refuses Agent Teams, Council,
  team start or resume, and background worker dispatch for locked install sessions.
  The UI disables **Auto** and **Full access** for OS installs and disables both **Launch agent**
  and **Review in chat** for other harnesses. **Copy prompt** remains enabled.
- `pandaos_save_target({ target })` takes `{ id?, name, mode, profile, host, sshUser, sshPort,
  installMethod, domain, acmeEmail, untrustedTenants, connectPandaCode, connectT3Code, t3Direct,
  agentClis, boatApiUrl, remoteDeviceId?, checkedSteps }` (unknown fields rejected; `mode` is `connect`,
  `install-remote`, `install-usb` or `boat-server`; `profile` is `headless`, `desktop` or `server`;
  `installMethod` is `kexec` (default) or `iso`; `connectT3Code` and `t3Direct` cannot both be
  `true`). Omitting `id` (or sending an empty one) creates a new target with a fresh id; an `id`
  updates that target. Returns `{ snapshot, saved }`, persisted as above. Rejects with a user-facing
  message for an invalid field, both T3 options ("Choose either T3 Code Connect or Direct T3 Code,
  not both."), an invalid `id` ("This PandaOS target id is not valid."), an unknown `id` ("This
  PandaOS target no longer exists."), or a 51st target ("Use up to 50 PandaOS targets.").
  Optional `PandaOsTarget.remoteDeviceId` binds the target to a Connect device. The trimmed value
  accepts up to 128 printable non-space ASCII characters (0x21–0x7E). Saved targets omit the
  field when empty.
- `pandaos_delete_target({ id })` returns the new snapshot, persisted the same way; rejects with
  "This PandaOS target no longer exists." for an unknown `id`.

The Settings wizard reflows at 320 CSS px (WCAG 1.4.10). If focus leaves the wizard during a
delayed **Continue** save, advancement preserves external focus. The **Launch** controls shift
by 0 px across busy and error states.

Probe throttle: `pandaos_probe_ssh` and `pandaos_probe_boat` share one `tokio::sync::Semaphore` of 4
permits (`MAX_CONCURRENT_PROBES`, `PROBE_SEMAPHORE`), held for the whole probe; a call that cannot
get a permit within 2 s (`PROBE_WAIT`, `probe_permit`) rejects with "Too many PandaOS connection
probes are running; try again.", so a burst of clicks or scripted calls never floods the network.
The permit is a `tokio::sync::OwnedSemaphorePermit` shared as `Arc<OwnedSemaphorePermit>`
(`ProbePermit`). Every DNS lookup runs through `spawn_lookup`, which moves a clone of that `Arc`
into a `spawn_blocking` thread and drops it only after the blocking lookup (`resolve_blocking`,
`to_socket_addrs`) returns: `pandaos_probe_ssh` calls it directly, and `pandaos_probe_boat`'s
`reqwest` client supplies a permit-aware lookup to the shared Boat resolver, which does the
same for every name it resolves. A timeout abandons the task but not the OS thread stuck in
`getaddrinfo`, so the slot stays taken until that lookup really finishes, and slow lookups can never
pile up past 4.

- `pandaos_probe_ssh({ host, port })` returns `{ reachable, latencyMs, banner, sshInstalled, error
  }`: a plain TCP connect with no shell execution at all (3 s for lookup and connect together), then
  a read for up to 2 s into a 1024-byte buffer that stops at a complete (newline-terminated) `SSH-`
  line, 1024 bytes or end of stream. RFC 4253 §4.2 lets servers send other lines before the
  identification line, so `banner` is the first `SSH-` line (`sanitize_banner`), sanitized to
  printable ASCII (`0x20`–`0x7e`) and cut to 120 characters; it is `null` when no `SSH-` line
  arrived, so another service's text is never returned. Then `error` is "The port answered, but not
  with an SSH greeting." (some other text arrived) or "The port is open but sent no SSH greeting."
  (nothing did). It never runs `ssh` or a shell and never passes a user value to a command. An
  unreachable host resolves with `reachable: false` and `error`; only an invalid or empty host or an
  invalid port rejects input validation. SSH returns `reachable: false` if the IP literal
  or any resolved address fails the same exclusions as Boat HTTPS below. Preview mirrors
  the native IP-literal
  refusals for both SSH and Boat.
- `pandaos_probe_boat({ apiUrl })` returns `{ reachable, statusCode, latencyMs, healthUrl, error }`
  after one GET of `<scheme>://<host>[:port]/healthz` (the saved path is dropped).
  It uses `redirect::Policy::none()`, 5 s connect and total timeouts and HTTPS-only mode for HTTPS
  URLs. The probe and authenticated `Boat` requests (`cloud/boat.rs`) share the destination
  guard in `cloud/http.rs`. Both disable redirects, check IP literals and every DNS result, and
  use `.no_proxy()` to connect directly to checked addresses. Plain HTTP requires an explicit
  loopback URL host and all resolved addresses to be
  loopback. HTTPS blocks link-local ranges (`169.254.0.0/16`, `fe80::/10`), AWS EC2 IPv6
  IMDS (`fd00:ec2::254`),
  unspecified (`0.0.0.0`, `::`), IPv4 broadcast and multicast addresses, including IPv4-mapped
  equivalents. IP literals are checked directly. Private LAN and VPN HTTPS endpoints are allowed
  (RFC1918, general LAN ULA and Tailscale CGNAT). Invalid URL syntax or scheme rejects the call.
  Non-loopback HTTP is rejected by `parse_boat_url` before a request, and preview `probeBoat`
  throws for the same input. A refused
  destination or network failure resolves with `reachable: false` and `error`. Only HTTP 200 gives
  `reachable: true`. A redirect asks for the final HTTPS address.
- `cloud_connect({ provider: 'boat', key, options: { apiUrl } })` trims and canonicalizes a
  custom HTTPS base. Omitted, null or blank `apiUrl` selects the default. Other non-string values
  are rejected before any request, including in browser preview. `Boat::login()` requires
  HTTP 200 from authenticated `GET <apiBase>/me` with zero redirects and a nonblank
  `user.login`. Before saving, it also requires HTTP 200 from authenticated read-only
  `GET <apiBase>/sandboxes?limit=1` with a `sandboxes` array, checking `vms:read`.
  An explicit `ok: false` fails either check. PandaOS native `/v1/me` omits `user.login`
  and its API lacks `/sandboxes`, so a native account response triggers a hint to use the
  `/api/v1` compatibility base. Sign-in failures omit the response body.
- Authenticated boat calls suppress errors that reflect the key. Reflection checks ignore
  case and cover the full key and fragments of eight consecutive ASCII letters, digits,
  underscores or hyphens from the key. Displayed account detail uses the login and falls
  back to `boat account` for oversized values. Login verification rejects identity components containing control
  characters or reflecting credentials. Stored detail is also sanitized. If Boat command stdout
  or stderr reflects the API key, PandaCode replaces the combined command output with
  `[redacted]`. Detached commands are screened after reassembling stdout and stderr across
  polls, including on timeout.
- The authoritative secret-store entry `boat_key` is one atomic JSON record
  (`{ v: 1, key, apiUrl, detail, account }`). `apiUrl: null` selects `https://boat.dev/api/v1`.
  The verified `account` comes from `user.id` and trimmed `user.login` (login alone when ID
  is absent or empty). When the compatibility response supplies a team ID, it adds
  `team:<id>` to `BoatRecord.account`. Otherwise `Boat::login()` probes authenticated
  `{origin}/v1/me` for bases ending in `/api/v1`. HTTP 404 or 405 falls back to user
  identity plus a key-scope fingerprint. The account includes the verified user ID when present,
  the verified login and `key:<fingerprint>`, the first 32 hex characters of SHA-256 over
  `pandacode-boat-key-scope-v1:` followed by the key bytes. A user-only legacy binding cannot
  authorize a task after a key switch. Authenticated requests take their key and endpoint from this record.
  A process mutex and exclusive `boat.lock` serialize connection changes and protect reads.
  The lock waits up to 3 s and falls back to `boat.lock.dotlock` if advisory locking is
  unsupported. Dot-lock owner records include `pid=`, `ts=`, `token=`, `host=` and
  `start=` when process start identity is available. A local start mismatch identifies PID
  reuse. Reclamation requires proof that the owner is dead on the local host. `DotLock`
  removes a file on drop only when its identity and ownership token still match.
- Connect and disconnect strip legacy `apiUrl` and `detail` from `settings.json`, preserving
  `inheritEnvironment`. Boat migration and `cloud/commands.rs` settings writers share the atomic
  `cloud::update_settings` read-modify-write transaction. It holds a process mutex and the
  cross-process `cloud-settings.lock` while it reads and saves the record. Cleanup migrates any usable legacy plaintext connection first so
  failure during a later write leaves it usable. `cloud_disconnect({ provider: 'boat' })`
  removes `boat_key` through `try_remove` after cleanup. On macOS, `try_remove` deletes legacy
  Keychain entries first and propagates errors other than `errSecItemNotFound` before
  modifying `secrets.json`. If key deletion fails, disconnect reports the error and Boat
  stays connected. `secret_store::update` holds the process mutex and cross-process lock through
  read, update and atomic replacement. On macOS, `legacy::TRIED` tracks attempted Keychain
  key names in a `HashSet<String>` without caching raw secret values. After migration,
  `secrets.json` is authoritative across processes. File-backed reads in `secret_store.rs`
  reject symlinks, FIFOs and other non-regular files. Unix opens with
  `O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC` and checks the opened file with `fstat`.
  Windows opens with `FILE_FLAG_OPEN_REPARSE_POINT` and rejects reparse points. Reads are
  bounded to 4 MiB.
- Boat cloud tasks record the authorized `apiUrl` and verified `boatAccount` in
  `sessions.cloud` (`State.apiUrl`, `State.boatAccount`) and the bridge specification
  (`Spec.apiUrl`, `Spec.boatAccount`). Both must match the current connection. An account
  switch, a rebuilt instance with a different identity at the same URL, an endpoint change
  or an unbound legacy task fails closed before sending checkouts or credentials.
  This includes same-user team switches and legacy user-only bindings against a team-scoped connection.
- `cloud_connections()` and the lists returned from connect and disconnect use the effective
  endpoint from `boat_key` for a connected boat's `apiUrl`. A legacy raw key requires an
  explicit, readable settings URL that passes HTTPS endpoint validation. The hosted default
  applies to v1 records with `apiUrl: null`. On a missing, blank, unreadable or invalid legacy
  endpoint, or a malformed record, status returns `connected: false`, omits `apiUrl` and puts
  the error in `detail`.

## Connect to PandaOS (relay switch)

A PandaOS server can run its own PandaCode relay (`pandaos-relay`, `relay/selfhost`).
Connecting to it **switches** this PandaCode's relay: the GitHub / PandaCode Connect sign-in
ends (this device is removed from that account's device list, best effort) and every relay
call, the socket and token refreshes go to the PandaOS relay. One relay at a time; there is no
multi-relay. Code: `src-tauri/src/remote/relay_connect.rs`, `remote/tunnel.rs`,
`remote/config.rs`, `remote/auth.rs`.

- `remote_relay_connect_start({ endpoint, attemptId?, openBrowser? })` takes `{ kind: "url", url }` or
  `{ kind: "ssh", host, user, port, socket? }`. It opens the approval page in this computer's
  browser unless `openBrowser` is false; from a browser tab (the web UI) the web server always sets
  it false, since this computer's desktop is not the tab's, and the reply then has `opened: false`
  and `openInTab: true`, so the tab shows `url` to open itself. `attemptId` (1-64 of `[A-Za-z0-9_-]`; one is
  made when absent) names this attempt: finish and cancel must pass it, and a call naming an
  attempt that is no longer the current one changes nothing. Starting ends any other attempt.
  - A `url` must be `https://host[:port]` with no credentials, path, query or fragment. A
    bare host means https. Plain `http://` is accepted only for `127.0.0.1` and `[::1]`.
  - `ssh` targets use the PandaOS target rules (`validate_host`, `validate_ssh_user`,
    `validate_port`), and a host starting with `-` is refused. `socket` is the relay's tunnel
    socket on the server (`--tunnel-socket`); it defaults to `/run/panda-relay/tunnel.sock`
    and must pass `validate_socket_path` (absolute, at most 104 bytes, only `[A-Za-z0-9._/-]`,
    no empty, `.` or `..` segments), so it is safe on `ssh -L` and in `cat`.
  - On Unix PandaCode runs `ssh -N -o BatchMode=yes -o ExitOnForwardFailure=yes -o
    ServerAliveInterval=15 -o ServerAliveCountMax=3 -o ConnectTimeout=15 -L
    <private dir>/relay.sock:<socket> -p <port> -- user@host` (sanitized environment,
    `kill_on_drop`, killed at app exit): one forward, to a local Unix socket in a fresh `0700`
    directory (`pandacode-ssh-<random>` in the temp dir, or `/tmp` when the path would not fit
    `sun_path`), removed when the tunnel ends. Every relay API call and the WebSocket (the
    connect secret, the pairing verifier, the token) go over that Unix socket; nothing is
    forwarded to TCP 8790. Relay calls and the socket go through the tunnel only while that
    `ssh` is alive, restarting it when it is not. No password prompt is possible: your
    SSH key must already be set up. An unknown server host key stops `ssh` (never accepted
    silently); the UI confirms it with the host-key commands below.
  - The browser needs a TCP port: while a pairing waits (from start until finish or cancel)
    PandaCode listens on a fresh `127.0.0.1:<port>` and pipes each connection to the Unix end;
    the port closes when the attempt ends. At most 32 connections are served at once; more wait
    in the listen backlog (never dropped) and a connection idle for 30 s is closed. A failing
    `ssh` start behind that port is retried after 1 s, then 2 s, 4 s … up to 30 s. Any local user could open that port, so the relay
    approves without a code only requests started with a proof of its **connect secret**:
    PandaCode reads it with `ssh … -- user@host env LC_ALL=C cat -- <socket dir>/relay-secret`
    (the relay's `--secret-file`, readable by the connect group; `LC_ALL=C` keeps `cat`'s
    "No such file" / "Permission denied" in English whatever the server's language, so a missing
    file (an older relay: pair with a code) is told from a refused one (`relay_permission:`)).
    The secret never leaves this computer and is never logged: PandaCode asks the relay for a
    nonce (`POST /v1/pair/nonce`, tunnel only, single use, 60 s) and sends `POST /v1/pair/start`
    `secretProof: { nonce, mac }`, `mac = base64url(HMAC-SHA256(secret, "pandaos-relay
    connect-secret v1|<nonce>|<challenge>"))` bound to that request's PKCE challenge; the relay
    compares in constant time (`auth.rs` `connect_proof_mac`, `relay/selfhost/connect-proof.ts`).
    A stale nonce is retried once with a fresh one. A relay without a secret file or without the
    nonce route (404) still pairs, with a code.
  - Where reqwest has no Unix sockets (Windows) `ssh` forwards `-L 127.0.0.1:<port>:<socket>`
    for everything. Relay calls use it only after its `GET /v1/relay` `id` equals the id read
    over SSH with `ssh … -- user@host cat <socket dir>/relay-id` (the relay's `--id-file`;
    `/run/panda-relay/relay-id` by default); a reconnect tries the previous port first. The
    connect-secret proof is still required for codeless approval, and a program that took the
    port learns only a MAC bound to its own nonce, never the secret. Right before the proof is
    sent, PandaCode checks again that this `ssh` is still running and that its port still answers
    with the same relay id (another local program could take a port `ssh` lost); otherwise
    nothing is sent. The same re-check (`tunnel::secret_route`) runs before every call that
    carries a secret over that TCP end: the token (relay calls, the WebSocket) and the pairing
    verifier (the approval poll, a cancel). OpenSSH cannot choose the port itself, so PandaCode
    picks one that was free; when `ssh` cannot bind it (another process got there first) or
    something other than this relay answers there, a fresh port is tried and checked again, up to
    3 times. The relay id is public, so these checks catch mix-ups, not a local process that
    copies it: see [Remote access → Windows](remote-access.md#windows-the-tunnels-local-port).
    macOS and Linux use the private Unix socket and none of this. TLS is not used inside the tunnel;
    frames stay end-to-end encrypted.
  - One `ssh` starts per destination at a time; the tunnel list is never locked while `ssh`
    signs in (up to 20 s), so Cancel and the settle after it never wait for a start. A start
    that finishes after its attempt was cancelled is dropped, unless the latest settle kept its
    destination (a quick retry to the same host reuses it).
  - Errors the UI tells apart start with a kind: `ssh_missing: …` (no `ssh` command),
    `relay_permission: …` (SSH signed in, but reading the relay files or opening the relay
    socket was refused: the user is not in `services.panda-relay.connectUsers`),
    `host_key_unknown: …` (this computer has no host key for the server yet) and
    `host_key_changed: …` (a different or revoked key is saved). User-facing messages never
    name relay command-line flags.
  - Each step of a start (the relay check, the secret read, its re-check, `pair/start`, the
    browser port) checks afterwards that its attempt is still the current one, and stops if not,
    withdrawing an https request it already made. `pair/start` runs under a per-relay gate with
    that check just before it: the relay keeps one pending request per device, so a stale start
    landing after a quick retry's would replace it. A newer start or `remote_relay_reset` that
    drops an attempt withdraws its https request (`POST /v1/pair/cancel`, best effort, 5 s), so
    its approval page says it was cancelled. A switch rolled back by a cancel removes its new
    device entry only through a tunnel still running (`auth::relay_if_live`), then settles the
    tunnels again; it never starts `ssh` for it.
  - The approval wait (`remote_relay_connect_finish`) survives a relay briefly out of reach: a
    connection refused or reset, a timeout, a reply cut off, the tunnel restarting (but not a
    stop such as a host key, a refused SSH key or user, or a port that changed hands) and HTTP
    502-504 are retried with a growing pause (2 s doubling, at most 15 s) until the request
    expires, which then reports what kept it away. Every other answer (a deny, 403, 409, 410,
    any other 4xx but 428/429) still ends it at once.
  - The command checks that `GET /v1/relay` answers `kind: "pandaos-relay"`. It then calls
    `POST /v1/pair/start` with this device, `challenge = base64url(sha256(verifier))` and,
    over SSH, the connect-secret proof. The 32-byte verifier stays in memory. On a 409 (the relay has
    another key for this device id) it pairs as a new device id, saved only on success.
  - It opens `<relay>/connect?request=<id>` in the browser through `open_external_url`, with
    the URL built by PandaCode from the relay base (over SSH, the approval port) and the
    validated request id. Returns `{ attemptId, requestId, url, expiresIn, name, via, relayId,
    fingerprint, deviceFingerprint, deviceName, codeless, confirmation, opened }`. `deviceFingerprint` is this
    computer's key fingerprint (`AB12 CD34 …`, 16 bytes of SHA-256 over the public key the request
    carried) and `deviceName` the name it carried, shown as "Key fingerprint" and "Device" on the
    approval page: the user approves only if both match.
    `relayId` is the relay's `GET /v1/relay` `id`; `fingerprint` is a short label of that public
    id, shown as "Relay ID" on the approval page (the dialog shows it as "Relay ID (for
    information)"): it names the relay but authenticates nothing (only TLS or the SSH host key
    does).
    `codeless` says whether the page approves without a code; the UI decides what to ask for by
    it, never by `via` (an SSH request whose connect secret could not be read needs a code).
    `confirmation` (`ABC-DEF`, null unless codeless) is what the codeless page asks for: the
    relay's `POST /v1/pair/start` returns it to the starter only, and the dialog shows it. When
    `opened` is false, the UI shows `url`. A cancel that arrives while the start is still talking
    to the relay ends the attempt; the start, which can then no longer install its pairing,
    withdraws an https request at the relay itself (`POST /v1/pair/cancel`).
- `remote_relay_connect_finish({ attemptId })` polls `POST /v1/auth/pair { requestId, verifier }`
  every 2 s. 428 means still pending; 429 waits longer; 410 with the relay's `pairing request
  was denied` fails with "The pairing request was denied on the approval page" (the UI then
  says not to retry if the fingerprint didn't match), any other 410 with "The pairing request
  expired or was declined"; 403 `device limit reached` fails with the device-limit message, any
  other 403 with "The relay refused this pairing request"; 409 fails with `KEY_CHANGED`. On 200, the token's `dev` must be the paired device id, and the attempt
  must still be current. The token is then saved in `connect-secrets.json` (0600) before the
  switch. The switch saves the relay as `remote.json` `relay: { name, endpoint }`, clears the
  old account's devices, links and mirrors, starts the socket and emits `remote://status`. It
  returns the new status plus `serverHost` (`{ id, name, granted }` or null): the server's own
  PandaCode host as the approval reply named it (`host`), and whether the approval bound Control
  on it (`hostGrant: "control"`: root's `panda-connect approve <id> --grant control`; no page grants). The Done step names
  it under Run on and offers a button that chooses it. A stale `attemptId` is refused with
  "Connecting to PandaOS was cancelled."
- `remote_relay_connect_cancel({ attemptId })` ends that attempt if it is still current (its
  finish call rejects with "Connecting to PandaOS was cancelled.") and stops a tunnel neither
  the active relay nor a current attempt uses; a stale id changes nothing. Over HTTPS it also
  withdraws the request at the relay (`POST /v1/pair/cancel { requestId, verifier }`, best
  effort, at most 5 s), so the approval page, still reachable there, says it was cancelled;
  over SSH the page's port closes with the attempt. A poll already at the relay is never dropped:
  finish reads it to the end and checks the cancel only between polls; if it brought back a token
  after the cancel, finish removes that device at the relay again (`DELETE /v1/devices/<id>` with
  that token, through the attempt's tunnel, which a cancel during finish leaves for finish to
  settle), so neither the registration nor a Control grant offer the approval bound outlives it.
  It returns the status plus `cancelled`: true when it ended the attempt, false when there was
  nothing to end (the switch had already committed, or the attempt had finished); the dialog then
  shows finish's own outcome (the Done step) instead of "cancelled". The pairing has its own cancel, separate from the GitHub sign-in's: cancelling one
  never ends the other's poll.

### SSH host keys

The tunnel's `ssh` always runs with `BatchMode=yes` and never accepts a host key on its own
(PandaCode never uses `StrictHostKeyChecking=accept-new`), so a fresh or reinstalled server stops
with `host_key_unknown:` or `host_key_changed:`. The dialog (`src/pandaos-host-key.ts`, a pure
state machine; `src/pandaos-connect-relay.ts` drives it) then uses these commands
(`src-tauri/src/remote/host_key.rs`):

- `remote_relay_host_key_scan({ endpoint: { kind: "ssh", host, user, port } })` fetches the
  server's SSH host key; nothing is written. It runs `ssh -G -p <port> -- user@host` (no
  connection) for the real host name, port, `HostKeyAlias`, known_hosts files, `HashKnownHosts`,
  `ProxyJump` and `ProxyCommand`. When either proxy option is set it stops with an error naming
  it: `ssh-keyscan` cannot go through the proxy and would ask another machine (or none). Otherwise
  it runs `ssh-keyscan -T 10 -p <port> -- <host>`, and keeps the key `ssh` would
  negotiate (ed25519, ECDSA, then RSA; each blob must name its own type). Returns `{ status,
  scanId, host, keyType, algorithm, fingerprint, knownHostsFile, conflicts, removeCommand,
  expiresIn, replaceable, replaceBlocker }`: `status` is `unknown` (no known_hosts entry for
  `host`; `scanId` is set for Trust), `known` (an entry already holds the key), `changed`
  (entries hold other keys; `conflicts` lists them as `file:line`; `replaceable` with a `scanId`
  for Replace, or `replaceBlocker` saying why not: an entry in a system-wide file, or a wildcard
  entry that also names other hosts) or `revoked` (`@revoked`, never trusted or replaced).
  Hashed (`|1|…`), wildcard and negated entries are matched; `@cert-authority` lines are skipped.
  `fingerprint` is `SHA256:<base64>` as `ssh-keygen -l` prints it; `removeCommand` is
  `ssh-keygen -R "<host>"` for the manual steps when replacing is not possible.
  Errors: `ssh_missing:` without `ssh`/`ssh-keyscan`, a proxy in the SSH config, or no key fetched
  in time.
- `remote_relay_host_key_trust({ scanId })` trusts exactly the key that scan showed (kept in
  memory for 10 minutes, at most 8 scans, each usable once; never a key sent by the page). It
  re-reads every known_hosts file: a matching entry is a no-op; no entry appends `host kind
  base64` (hashed with a fresh 20-byte salt when `HashKnownHosts yes`) to the first
  `UserKnownHostsFile`, creating `~/.ssh` (`0700`) and the file (`0600`) when missing; another
  key fails with `host_key_changed:` and changes nothing. Returns `{ host, keyType, fingerprint,
  knownHostsFile }`. The UI calls it only after the user compares the fingerprint and chooses
  **Trust and connect**, then starts the connect again. It never takes a `changed` scan.
- `remote_relay_host_key_replace({ scanId, typed })` replaces the saved keys of a host a
  `changed` scan showed with exactly the scanned key. `typed` is what the user typed (or pasted) on
  a second screen: at least the last 8 characters of the new fingerprint as `panda-connect info`
  prints it on the server (spaces and a leading `SHA256:` ignored, case-sensitive). It must be the
  end of the scanned key's fingerprint, or nothing is written and the error starts with
  `host_key_mismatch:` (the scan stays usable, so the user can type again). It re-reads every known_hosts file, refuses (with
  `host_key_changed:`) a revoked key, an entry in a `GlobalKnownHostsFile` or a wildcard entry,
  then removes that host's entries from the user's known_hosts files as `ssh-keygen -R` does
  (hashed entries for it are dropped; in a plain entry only the exact name leaves its host list;
  `@revoked` and `@cert-authority` lines stay), saving each file's previous content as
  `<file>.old` (`0600`) and writing the new one through a temporary file and a rename (its
  permissions kept, a symlink written where it points). It then appends the key as Trust does.
  Returns Trust's reply plus `removed` (`file:line` of each entry removed). Scans for Trust and
  Replace are separate: an id works only for the action its scan offered, once, within 10 minutes.

### Set up this server

The dialog's setup step and the Done step's Grant panel (docs/pandaos.md [Set up this
server](pandaos.md#set-up-this-server); `src/pandaos-server-setup.ts`,
`src-tauri/src/remote/server_setup.rs`). Each takes the SSH `endpoint` as
`remote_relay_host_key_scan` does. Every `ssh` uses `StrictHostKeyChecking=yes`, so an unknown or
changed host key fails with `host_key_unknown:` / `host_key_changed:` and the dialog runs the
host-key flow above, then the setup again. Errors start with a kind the dialog words
(`classifySetupFailure` in `src/pandaos-server-setup-markup.ts`): `setup_password_needed`,
`setup_password_refused` (the server takes keys only), `setup_password_wrong`,
`sudo_password_wrong`, `sudo_password_needed`, `sudo_denied`, `own_relay_unsupported` (the
server's PandaCode needs a newer build), `own_relay_missing` (no `panda-connect own-relay`),
`own_relay_failed`, `grant_not_seen`, `setup_failed`, and tunnel.rs's `ssh_missing`.

- `remote_relay_setup_key()` returns `{ publicKey, fingerprint }` of PandaCode's own ed25519 key
  for PandaOS servers, made once with `ssh-keygen` (no passphrase) in the app data directory
  (`pandaos-ssh/id_ed25519`, directory `0700`, key `0600`). Once it exists, every setup `ssh` and the
  relay tunnel's `ssh` (and its `cat` of the relay id and secret) pass `-o IdentitiesOnly=yes -i <key>`
  plus `-i` for each of the user's default key files that exists (`~/.ssh/id_ed25519`, `id_ecdsa`,
  `id_ed25519_sk`, `id_ecdsa_sk`, `id_rsa`; keys named for the host in `~/.ssh/config` still count), so
  an agent holding many keys cannot use up the server's `MaxAuthTries` first. Keys that live only in
  the agent under other names are no longer offered once PandaCode's key exists.
- `remote_relay_setup_install({ endpoint, password? })` appends that key to the SSH user's
  `~/.ssh/authorized_keys` once (matched by its key blob; `~/.ssh` `0700` and the file `0600` made
  when missing; a last line without a newline gets one first). It signs in with keys first
  (`BatchMode=yes`): PandaCode's key and the default key files with `IdentitiesOnly`, then, only if
  those were refused, every key the agent holds too. "Permission denied" and "Too many
  authentication failures" both count as refused (`setup_password_needed`). Only then does it use
  `password`, typed at `ssh`'s own prompt on a private pseudo-terminal (`PubkeyAuthentication=no`,
  `NumberOfPasswordPrompts=1`). Returns `{ key: "added" | "present", signedInWith: "key" |
  "password", publicKey, fingerprint }`.
- `remote_relay_setup_relay({ endpoint, sudoPassword? })` runs `env LC_ALL=C panda-connect
  own-relay check` as the user, then `env LC_ALL=C sudo -k -S -p '' -- sh -c '<script>'` (`sudo -n`
  without a password), signed in with the key. The script (`src-tauri/src/remote/setup_commands.rs`
  `detached_script`) runs `panda-connect own-relay on --user <login>` apart from the SSH session, so a dropped
  connection cannot kill `nixos-rebuild`: as a transient unit `systemd-run
  --unit=panda-own-relay-<id> --wait --collect` whose output goes to a private `mktemp` log (`nohup`
  into that log where there is no `systemd-run`), while `tail -f` streams the log back and the shell
  exits with the command's exit code. `<login>` is the endpoint's SSH user when it is a plain login
  name (`connect_login`: `[a-z_][a-z0-9_-]*`, at most 32, not root), else sudo's own `SUDO_USER`
  under the same check in the root shell; with neither, no `--user` is passed. A systemd unit starts
  with a clean environment, so the login is also set as the unit's `SUDO_USER`; `own-relay on` adds
  that user to the relay's connect users. While the server rebuilds it emits `remote://relay-setup`
  `{ line }` for each `Step n/3:` line (`Step 0/3` once the check passed) and each warning line.
  Returns `{ relay: "on" | "already-on", warnings: [line…] }`: `warnings` are lines that are not
  steps but matter at this step (`relay_warnings`, today those with "was not added": the SSH user
  is not one of the relay's connect users), shown with the ready message.
- `remote_relay_setup_grant({ endpoint, deviceId, hostId?, level?, sudoPassword? })` runs `sudo -S
  panda-connect grant <deviceId> <level>` the same way (the id checked as `pandacode serve --grant`
  checks it; `level` is `control`, the default, or `full`, the Done step's choice, and anything else
  is refused before any `ssh`). Returns `{ granted: <level> }`; `grant_not_seen` when the server's
  host has no key on record for this computer yet.
- Over the web UI (`web_server.rs` `insecure_password_call`), `remote_relay_setup_install`,
  `_relay` and `_grant` carrying a non-empty `password` or `sudoPassword` are refused (403) unless
  the tab is on HTTPS (its `Origin` is `https://…`, e.g. behind Tailscale Serve) or on this
  computer (a loopback peer naming a loopback `Host`, which includes an `ssh -L` tunnel). Plain
  HTTP across the network never carries a server password; the same calls without one still work.
- Secrets: `password` and `sudoPassword` are read into a type whose `Debug` prints
  `<redacted>` and which is wiped when dropped. They reach only `ssh`'s password prompt (the
  pseudo-terminal, after `ssh` turned echo off) and `sudo -S` on standard input; never an argument,
  an environment variable, a file or a log (diagnostics record fixed strings), and any copy in what
  comes back is replaced with `••••`. The dialog holds the password in memory until it closes,
  never in its fields or in storage. Tests: `server_setup_tests.rs` runs a fake `ssh`, `sudo` and
  `panda-connect` and checks their logged arguments and environment for the password;
  `tests/pandaos-server-setup.test.mjs` and `tests/pandaos-server-setup.spec.ts` (the preview's
  `src/preview-relay-setup.ts`).

### Leaving the relay and status

- `remote_relay_reset()` leaves the PandaOS relay: it removes this device there (best
  effort), drops the token and the `relay` override, and stops the tunnel. This PandaCode is
  then on PandaCode Connect, signed out.
- `remote_status()` gains `relay: { kind: "connect" | "pandaos", name, via: "https" | "http" |
  "ssh", address }` and `relayConnecting` (true for a whole Connect attempt: checking the relay,
  the browser approval wait and the switch). `remote_sign_in_start` / `_finish` (the GitHub device
  flow) reject on a PandaOS relay: "This computer is connected to a PandaOS relay, which signs
  in by pairing…".
- The override is read from `remote.json` at startup into a process-wide setting that
  `config::build()` checks first. An unreadable `relay` field reads as none (the rest of the
  file is kept). A saved override that no longer validates means "not configured". It never
  falls back to another relay with this relay's token. Sockets use `wss` (WebPKI roots) for
  https relays and `ws` only for the loopback tunnel. Frames stay end-to-end encrypted either
  way.

### Connect errors, approvals and grants (internals)

- The dialog's error table (docs/pandaos.md "When connecting fails") is `classifyFailure` in
  `src/pandaos-connect-relay-markup.ts`, pinned by `tests/pandaos-relay-card.test.mjs`. It keys on
  the native kind prefixes (`ssh_missing:`, `relay_permission:`, `host_key_unknown:`,
  `host_key_changed:`) and on the `auth.rs` messages `PAIR_FAILED` (the page stopped a request that
  needs a code after five wrong codes; a codeless request's misses count per browser session and never
  end it), `PAIR_CANCELLED`, `PAIR_DENIED`, `TIMED_OUT` ("The
  relay did not answer in time.", checked before the SSH "relay did not answer on <socket>" case,
  so it is a timeout over HTTPS too) and
  `ALREADY_REGISTERED` (the relay lists this device id and got no valid proof of its key, which
  PandaCode computes from the relay's `proofKey`, `relay/selfhost/proof.ts`). The prefixes are
  never shown, and no relay command-line flag is ever part of a message.
- Deny on the approval page needs the same proof as Approve: the confirmation on the SSH page, a
  code bound to the request (or, off the tunnel, an unbound `pair` code) on the code page. A wrong
  one counts as a miss either way: toward the request's five on a request that needs a code, toward
  that browser session's five on a codeless one (also when its code page is opened off the tunnel;
  the session is locked, the request stays open); an empty field only asks for it. The
  CSRF token alone (anyone who can load the page gets one) cannot end a request.
- Root's `sudo panda-connect approve <request id> --grant control` (relay admin `approve`; never an approval page) makes the relay list this device with a one-time
  Control grant offer (`hostGrant` in `GET /v1/devices` and presence, for an hour; the
  `POST /v1/auth/pair` reply carries `hostGrant: "control"` and `host: { id, name }`). The
  server's host applies it only because it was enrolled at that very relay through the relay's
  root-only admin socket (`pandacode serve --sign-in --relay-token-file`), only for a device it has
  no decision for yet (never over a block, an approved scope, or a key it knows under another
  fingerprint), and once per offer (`src-tauri/src/remote/grants.rs`).
- A grant made with `sudo panda-connect grant` is applied by the running host on the device's next
  request (`grants.rs`); `ungrant` is not durable against the server's own tasks, which run as the
  agent user that owns the grants file. After `sudo panda-connect revoke`, the host drops its grant
  when the device leaves the relay's list.
- Tests: `tests/pandaos-connect-relay.spec.ts` and `tests/pandaos-host-key.spec.ts` (Chromium and
  WebKit, against the browser preview), `tests/pandaos-relay-approval.spec.ts` (the real relay
  bundle's approval page in real browsers), `tests/pandaos-host-key.test.mjs` (the host-key state
  machine), `tests/pandaos-relay-commands.test.mjs` (keeps the preview's `remote_relay_*` commands
  and the native invoke handler in step), `src-tauri/src/remote/relay_live_tests.rs` (the
  production client against the real bundle), and for Set up this server
  `src-tauri/src/remote/server_setup_tests.rs`, `tests/pandaos-server-setup.test.mjs` and
  `tests/pandaos-server-setup.spec.ts`.
