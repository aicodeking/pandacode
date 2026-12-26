import { copyToClipboard } from './clipboard.ts';
import { decodeHandoff, historicalProvider } from './provider-handoff';
import { ACCOUNT_SWITCH_PREFIX, accountSwitchDetail } from './account-switch-note';
import { revealSetting } from './settings-reveal';
import { bindThreadReordering, syncRovingFocus, threadGroupRows } from './thread-order';
import { readCollapsed, shownTasks } from './sidebar-tree';
import { COLLAPSED_SECTIONS_KEY, COMPLETED_OPEN_KEY, UNREVIEWED_KEY, readOpen, sectionOf, sidebarSections, type HeldSection } from './sidebar-sections';
import { PER_PROJECT, SORT_KEY, activityAt, compareManual, matchesFilter, readSort, taskComparator, type SidebarSort } from './sidebar-sort';
import './styles.css';
import { voiceButtonHtml } from './voice-pill';
import './design-system.css';
import './model-picker.css';
import './smooth.css';
import './wallpapers.css';
import './turn-changes.css';
import './team-progress.css';
import './council.css';
import './design-mode.css';
import './motion.css';
import './sidebar-tree.css';
import './inspector-bar.css';
import './message-queue.css';
import './schedules.css';
import './bot-shared-channels.css';
import './bots.css';
import './usage-limit.css';
import './document-viewer.css';
import './tool-trace.css';
import './design-board-embed.css';
import './tool-cards.css';
import './tool-images.css';
import './trace-motion.css';
import './action-dock.css';
import './inset-shell.css';
import './redesign/sidebar.css';
import './redesign/conversation.css';
import './redesign/inspector.css';
import './redesign/settings.css';
import './redesign/board.css';
import './redesign/bots.css';
import './voice-dictation.css';
import { mountActionDock, mountAgents, snapDockDuring } from './action-dock';
import { watchErrorDockOverlap } from './error-dock-overlap';
import { createPendingChoiceOpen, openChoiceMenu } from './choice-menu';
// document-viewer.ts loads lazily via file-tabs.ts and open_file.
import { queuePanel, waitingStatus, type HoldReason, type QueuedMessage } from './message-queue';
import { createQueueOps } from './message-queue-ops';
import { createPendingDrafts, type PendingDraft } from './pending-draft';
import { createBootSnapshot } from './boot-snapshot';
import { createBootReplay, createBootWork, focusPromptOnBoot } from './boot-replay';
import { TRACE_HEADER } from './schedules-trace';
import { afterRun as turnChecksAfterRun, enabled as turnChecksEnabled, noteManualSend, setEnabled as turnChecksSetEnabled } from './turn-checks';
import { limitActive, limitBanner, resetLabel } from './usage-limit';
import { cancelRequest, cancelSession, notifyEvent } from './notifications';
import { cascade, enterView, glideIn, glideOut, hidePanel, hideToast, holdDim, installDialogMotion, materializeIn, materializeOut, publishSpringEasings, releaseHold, syncPulses, revealIn, settleIn, showPanel, showToast, trackSegment } from './motion';
import { teamSignature, updateTeamProgress } from './team-progress';
import { installedCatalog, setTeamRecency, TEAM_MODELS_EVENT } from './team-catalog';
import { classicTeamSetup, isTeam, namedTeams, sameTeamSetup, teamDetail, TEAM_MODE_EVENT } from './team-mode';
import { renderCoordination } from './coordination-message';
import { renderTurnChanges, turnChangesFoot, changeRequest, captureChangeCards, restoreChangeCards, isCombined, mountCombinedReview } from './turn-changes';
import { SKELETON_HTML, bridgeCard, fadeInFoot, fadeInReply, holdCard, keepReplyOpen, onReplyCollapse, openReply, measureReplies, replyHtml, replyOpen, syncReplyClamp, timeHtml, watchReplies } from './turn-card';
import { mountWallpapers } from './wallpapers';
import { mountThreadTiles, paintTileReply, releaseTileReply } from './thread-tiles';
import { parseSkyTime } from './sky-math';
import { TASK_DESCRIPTION_PREVIEW_LENGTH, type AgentEvent, type BranchList, type BrowserAttachment, type ContextUsage, type FileEntry, type GitCompare, type GitStatus, type JournalWatermark, type LiveTextSnapshot, type Message, type MessagePage, type Mode, type OpenThreadPayload, type Project, type Provider, type ProviderId, type ProviderModel, type Session, type TaskLink, type TaskStage, type ToolActivity, type TurnChanges, type TurnChangeDiff, type WorkspaceFolderValidation, type WorkspaceRepoStatus, type WorktreeRemoval, type WorktreeStatus } from './types';
import type { BrowserPanel } from './browser';
import { call, chooseFolder, getToolOutput, loomSearchCold, loomSetObservedSessions, nativeDesktop, preview, subscribe, webMode } from './bridge';
// Take the access token out of the address bar as early as possible.
if (webMode) void import('./web-bridge');
/** Opens a link for the person at this screen; in a browser tab `call` opens it there (bridge.ts). */
function openExternalUrl(url: string): Promise<void> {
  return call<void>('open_external_url', { url });
}
import { bindToolImages, hydrateToolImages, isNetworkPath, MAX_RETRIES, NETWORK_PATH_ERROR, retryLater, toolImageCache, type ToolImageLoader } from './tool-images';
import type { JjStatus } from './jj';
import { createBootPrompt, type BootCaret, type BootPrompt } from './boot-prompt';
import { bootMark, canSendStartupPrompt, markStartupFrame, runStartup } from './startup-coordination';
import { launchComposition } from './startup/launch-input';
import { nativeBootReady, syncNativeBootPreferences, takeLaunchNewTask, watchNativeBootPreferences } from './startup/native-boot';
import { installCaretPark } from './caret-park';
import { installFlatLookFade } from './flat-look-fade';
import { installPrewarm } from './prewarm';
import { afterTypingQuiet, cancelStreamWork, endTypingBurst, scheduleStreamWork, typingQuietWait, typingRecently, typingSessionWait } from './stream-priority';
import { $, button, escape, fileIcon, fileIconsReady, icon, isImeKey, markdown, markdownCache, markdownHtml, morph, showsHtml, type MarkdownOptions } from './dom';
import { MORE_TURNS, PREFETCH_TURNS, ROWS_MARGIN, ROW_BUDGET, olderMargin, drawRows, markupCache, parseRow, rowsIntact, swapRowNodes, turnIds, untouchedFields, viewIndex, windowAnchor, windowShort, windowStart, type DrawnRow } from './transcript-rows';
import { LAZY_REPLY_CHARS, drawnFrom, lazyMarkdown, prepareMarkdown, touchedRows } from './transcript-window';
import { leftRowsCache, leftViews, mountTileWindows, mountTranscriptView, turnGrouping } from './transcript-view';
import { botAvatarHtml } from './bot-avatars';
import type { BotMessageMarker } from './bot-thread';
import type { Activity as BotActivity, FailoverAsk } from './bots';
import { mountExternalLinks } from './external-links';
import { mountDesktopBrand } from './brand-mark';
import { starPanda } from './star-panda';
import { PROJECT_LINKS } from './project-links';
import { bindMessageActions, messageActionsHtml } from './message-actions';
import { providerLogo } from './provider-logos';
import { decodeToolActivity, groupToolRuns, renderToolActivity, renderToolGroup, renderToolStatus, setTracePath, toolStackHtml } from './tool-activity';
import { mergeSavedActivity, savedHasTool } from './live-restore';
import { readLatest } from './queued-backstop';
import { recordTool } from './tool-failure-stats';
import { computerDrawnEarly, describeTool, whenComputerDrawn, kindIcon, summarizeTools, toolKind, traceRowHtml } from './tool-trace';
import { galleryCheckoutReaders, OWNER_ATTRIBUTES } from './design-board-owner';
import type { DesignChange } from './design-host';
import { choreograph, enterHeader, enterText, foldTurn, foldWait, readingTrace, revealRow } from './trace-motion';
import { groupTurns, normalizeCardTurns, mergeLeadTurns, splitLiveExchange, combineChanges, formatDuration, turnLabel, type TranscriptTurn } from './turn-activity';
import { initializeNativeAppearance } from './appearance';
import { restoreSolidSurfaces, setSolidSurfacesEnabled, solidSurfacesEnabled } from './solid-surfaces';
import { restoreUserStylesheet } from './user-stylesheet';
import { animateMotion, prefersReducedMotion, restoreReducedMotion } from './reduced-motion';
import { markSoftwareRenderer } from './gpu-renderer';
import { currentTheme, setTheme } from './theme';
import { palette, SKY_SCENE } from './palette';
import { contextFill, contextSummary, fallbackModel, parseContextUsage } from './model-catalog';
import { chooseThreadPaneClosed, syncThreadPane, THREAD_PANE_SHORTCUT, threadPaneTip } from './thread-pane';
import type { OpenCodeModels } from './preview-opencode';
import { SECTIONS } from './settings-sections';
import { MODE_TONES, approvalMode, approvalModes, toned, type ApprovalMode } from './approval-modes';
import { PANDAOS_INSTALL_MODE_LOCKED, PANDAOS_INSTALL_TEAM_LOCKED } from './pandaos-locks';
import { syncTrayState } from './tray-motion';
/** Matches task-board.ts `taskStage` so board rendering stays out of startup. */
function taskStage(task: Session): TaskStage {
  if (task.archived) return 'completed';
  return task.taskStage ?? (['running', 'waiting', 'interrupted'].includes(task.status) ? 'in_progress' : task.lastResponseAt ? 'review' : 'pending');
}
let taskBoardModule: typeof import('./task-board') | undefined;
const ensureTaskBoard = lazyModule(() => import('./task-board').then(mod => taskBoardModule = mod));
import { MEMORY_SHED, shedDetachedStreams, streamMarkdown } from './streaming-markdown';
import { notePaneSession, observeThreadViews, shedHiddenThreads, visibleThreads, visibleTileIds } from './transcript-view-memory';
import { createDraftRestoreLedger, createResponseHandoff, paintRetryRow, type FinishingStream } from './response-handoff';
import { setPageStreamCount, watchPageState } from './scenes/page-state';
import { CROWD_STREAMS } from './sky-still';
import { ProjectRunner } from './run-project';
import { canNestedScrollerConsume, captureTranscriptAnchor, createSmoothScroller, decideScrollTransition, followTranscriptBottom, onAnchorRestore, shouldWheelRestick } from './transcript-scroll';
import type { ThreadScrollIndicator, ThreadScrollSnapshot } from './thread-scroll-indicator';
import type { ScrollTurnSummary } from './thread-scroll-model';
// subagents.ts loads lazily via createLazySubagents.
import { JevActivity } from './jev-activity';
import { initializeSidebarResizing } from './sidebar-resize';
import { changeUiScale, initializeUiSizing, setUiScale } from './ui-size';
// Applies the saved reading width before Settings (a lazy import) ever renders it.
import './reading-width';
import { approvalBarHtml, focusApprovalDetails, hasReviewedApproval, recordVisibleApprovalRows, updateApprovalBar, type ApprovalReview } from './approval-bar';
import { createThreadFind } from './thread-find';
import { captureAccountSwitches, captureTools, fillMatchingToolBodies, hydrateToolBody, dispatchHeld, findCounter, lastHandoff, markupShared, mergeTaskDetails, restoreAccountSwitches, restoreToolViews, rowViews, takeAccountSwitch, turnMessages, type AccountSwitchView, type HeldQueueHost, type ToolView } from './transcript-host';
import { installPointerDrag } from './pointer-drag';
import type { RemoteHost, RemoteRepoCheck, RemoteStatus, RemoteTarget } from './remote-types';
import type { RemoteStart } from './remote-progress';
import type { RoutingMode, RoutingStatus } from './model-routing';
import { CONNECT_SETUP, LOCAL, PANDAOS_CONNECT, behindDialog, behindText, cancelledRemoteStart, clearRemoteStart, computerControl, computerItems, lastSeenText, remoteStart, remoteStartAttached, remoteStartStrip, startStageText, trackRemoteStart } from './remote-target';
import './cloud-agents.css';
import { SETUP_CHOICE, cloudActionItems, cloudIcon, cloudProvider, cloudStrip, deleteMachineDialog, harnessRefusal, type CloudStage, type CloudTarget } from './cloud-agents';
import { botsBarHtml, botsListHtml, botsPanelHeadHtml, markAllBotsRead, moveBot, pinnedBots, setBotPinned, storedSidebarView, storeSidebarView, syncSeen, type BotSignals, type SidebarView } from './sidebar-bots';
import type { SharedChannelDetail, SharedChannelSummary, SharedChannelUiOptions } from './bot-shared-channels';
let sharedChannelsModule: typeof import('./bot-shared-channels') | undefined;
const loadSharedChannels = lazyModule(() => import('./bot-shared-channels').then(mod => sharedChannelsModule = mod));
const sharedChannelThreadHtml = (channel: SharedChannelDetail, bots: typeof sidebarBots): string => {
  if (sharedChannelsModule) return sharedChannelsModule.sharedChannelThreadHtml(channel, bots);
  void loadSharedChannels().then(() => { if (state.sharedChannelId) render(); }).catch(report);
  return '<p class="history-notice" role="status">Loading channel…</p>';
};
const sharedChannelActionsHtml = (channel: SharedChannelDetail, bots: typeof sidebarBots): string =>
  sharedChannelsModule?.sharedChannelActionsHtml(channel, bots) ?? '';
const sharedChannelComposerHtml = (channel: SharedChannelDetail): string =>
  sharedChannelsModule?.sharedChannelComposerHtml(channel) ?? '';
import { connectAgentUiActions, type AgentUiAction } from './agent-ui-actions';
import type { AgentInput } from './agent-input';
import type { SlashCommand } from './slash-commands';
/** Matches skill-manager-model.ts `SKILLS_CHANGED_EVENT` without pulling that module into startup. */
const SKILLS_CHANGED_EVENT = 'pandacode:skill-manager-changed';
import type { MentionEntry } from './file-mentions';
import { useComputerTrace } from './tool-trace-summary';
import { computerTraceReady } from './tool-trace-pandacode-catalog';
import { holdsComputerCall } from './computer-calls';
import { APPS_AVAILABLE_EVENT, appsAvailable, computerUseHost } from './app-mentions';
// file-tabs.ts loads lazily via createLazyFileTabs.
import { createFileExplorer, noteFilePollActivity, noteFilePollChange, setFilePollMounted } from './file-explorer';
import { bindFileLinkContext, configureFileLinks, isPreviewableFile, refreshFileLinks, type FileLinkContext, type ResolvedFile } from './file-links';
import './worktrees.css';
import { githubEnabled, referenceNumbers } from './github-links';
// The board heading draws GitHub's Import button, so its sheet stays in the shell.
import './github.css';
import { autoSettleEnabled, autoSettleRemoveEnabled, mergedTransition, shouldAutoSettle, shouldRemoveWorktree } from './auto-settle';
import { mountUpdatePill, startAppUpdates } from './app-updates';
import { addToastClose, labelToastShortcut, wireToastKeys } from './toast-keys';
import { keepToastClear, onTranscriptClearanceChange, setTranscriptRoom, transcriptRoom, transcriptTailSpacer } from './toast-clearance';
import { createTailEase } from './tail-room';
import { NEW_TASK_DRAFT, PersistedDrafts, browserDraftTimer, flushDraftsOnLeave, channelDraftKey, dropRemovedChannelDrafts, WINDOW_STABLE_AFTER, beginThreadRestore, dropDeletedDrafts, dropRemovedProjectDrafts, expireDraftsWhileRunning, finishThreadRestore, finishThreadRestoreAfterPaint, leavePage, rememberOpenThread, windowContentDied, windowStable } from './launch-restore';
import { mountTextUndo } from './text-undo';
import { forgetProjectIcon, projectIconHtml } from './project-icons';
import './token-saver.css';
import { projectRoots, projectTitle, workspaceRootKey } from './project-title';
import { councilNotice } from './council';
// design-mode-panel.ts and design-mode.ts load lazily via createLazyDesignMode.
// No CSS of its own (architect.css arrives with ./architect): safe in the always-loaded bundle.
import { MAX_IMAGES, mountPromptAttachments, type PromptAttachment, type PromptImage } from './attachments';
import { attachmentChips, parseAttachments } from './message-attachments';
import { createSentImageCache } from './sent-image-cache';
import { OPEN_PAGE_BYTES, OPEN_PAGE_LIMIT, TEAM_SNAPSHOTS, createThreadPageCache } from './thread-page-cache';
import { compactSublines, infoMark, installTooltips } from './tooltip';
import { isMac, isWindows, shortcut } from './platform';
import type { GoalState, GoalAction, CommandPanel } from './command-center';
import { LEAD_RETRY, teamActive, teamHeldUntil, workerActive, type DesignDocPayload, type DesignModeConfig, type TeamSnapshot, type TeamEvent, type TeamLibrary, type TeamProfile, type TeamConfig, type WorkerProfile } from './architect-types';
import type { ArchitectView } from './architect';
import type { LaunchContext } from './overlay-client';
import { initializeAgentUpdates } from './agent-updates';
// Composer renders before the launcher's post-paint import coalesce to the latest context.
let pendingOverlayContext: LaunchContext | undefined;
let syncOverlayContext = (context: LaunchContext): void => { pendingOverlayContext = context; };
import { isChatProject, NO_PROJECT } from './chats';
import { CONTEXT_LIMIT, mainContext, parseBtw, readLinks, sideTitle, writeLink, type BtwLink } from './btw';
import { mountAgentsDock } from './agents-dock';
// local-monitor-hud.ts mounts in afterBootPaint so local-models-catalog stays out of startup.
import type { LocalMonitorPreferences } from './local-models-types';
import type { ChangesView } from './changes-view';
import { COMMIT_PROVIDERS, includeUnstaged, readChoice, supportsCommitMessages } from './commit-message';
import { INSPECTOR_VIEWS, closeTab, closedViews, loadTabs, openTab, sameTabs, saveTabs, threadDefault, type InspectorView } from './inspector-tabs';
import { TailText } from './tail-text';
import { noteChangedPaths, noteDiffThread, preloadDiffsAfterPaint, preloadDiffsWhenWanted } from './diff-prefetch';
import { applyRestoredDraft } from './composer-restore';
import { errorText } from './error-text';
import { escapeClosesToast, globalErrorText, isBenignGlobalError, nextToastCount, queueToast, shouldShowGlobalError, shouldToastLiveError, toastTitle, type ToastTone } from './toast-model';
import { DISMISS_BATCH, dismissJournal, errorKey, errorText as errorRowText, foldErrorTurns, hiddenRunErrors, parseDismissJournal, errorSummary, groupErrors, parseTurnFailure, savedErrorId, shouldAnnounce, stripErrorPrefix, turnFailureOfData, type ErrorGroup, type RunHide, type ShownTurn, type TurnFailure } from './thread-errors';
import { createLazyAgentInput, createLazyBotThread, createLazyBtwPanel, createLazyCommandCenter, createLazyCouncil, createLazyCrashRecovery, createLazyDesignHost, createLazyDesignMode, createLazyFileMentions, createLazyFileTabs, createLazyGithub, createLazyOrchestration, createLazyPullView, createLazySearchPanel, createLazySlashCommands, createLazySubagents, createLazyTerminalPanel, createLazyTokenSaver, createLazyVoiceDictation, createLazyWakeups, createLazyWorktrees, featureUnavailable, lazyModule, lazySky, skyFailed } from './lazy-features';

bootMark('main-eval');
const { loadOrchestration, decorateTranscript, syncOrchestration, lineageSource } = createLazyOrchestration();
const { loadWakeups, wakeStrip, wakeGlyph, scheduledMark, schedulesVersion } = createLazyWakeups(report);
const crashRecovery = createLazyCrashRecovery();
function worktreeMissing(task: Session | undefined, gitError: string): boolean { return Boolean(task?.worktreePath) && /worktree/i.test(gitError); }

/* Visual thesis: calm surfaces, system typography, yellow selection, and bamboo details.
 * Content: project navigation → conversation → contextual source review.
 * Interaction: quick drawer reveals, calm dialog entrances, coalesced text updates. */
type WorkspaceView = 'conversation' | 'board' | 'github';
/** `count`: how many identical error events this one row stands for; `dismissed`: hidden by Dismiss, Undo shows it again;
 * `savedIds`: the saved rows of those events (the event's `messageId`; an event never saved has none). A classified
 * failure keeps its class and sign-in command (the saved row's envelope, providers/failure.rs) for its row's actions. */
type LiveTool = { key: string; content: string | ToolActivity; statusOnly?: boolean; commentary?: boolean; count?: number; dismissed?: boolean; savedIds?: number[]; failure?: string; loginCommand?: string };
type LiveAccountSwitch = Message & { eventSeen?: boolean };
type Stream = { body: TailText; bodyWritten: number; bodyEpoch?: object; liveMsgSeq?: number; retiredMsgSeq?: number; liveGap?: AgentEvent; thought: TailText; readonly text: string; readonly thinking?: string; retainedMessageKey?: string; tools: LiveTool[]; accountSwitches: LiveAccountSwitch[]; status: string; approvals: Map<string, string>; inputs: Map<string, AgentInput>; revision: number; lastPromptAt?: number; lastResponseAt: number | null; startedAt: number; turnKey: string; omittedActivity: boolean; droppedActivity?: boolean; droppedTool?: string; contextUsage?: ContextUsage; pendingChanges?: TurnChanges; earlier?: LiveEarlier };
/** The exchange a lead's wake run continues, drawn inside its live card (renderTranscript). */
type LiveEarlier = { turn: TranscriptTurn; tools: ToolActivity[] };
/** Views this platform can show; the inspector's open tabs and selection persist across launches. */
const INSPECTOR_AVAILABLE = INSPECTOR_VIEWS.filter(view => view !== 'vm' || isMac);
let inspectorTabs = loadTabs(localStorage, INSPECTOR_AVAILABLE);
/** Inspector tabs only. Open files live in the floating editor, not in this strip. */
type PanelView = InspectorView;
const INSPECTOR_TITLES: Record<InspectorView, string> = { files: 'Files', search: 'Search', changes: 'Changes', browser: 'Browser', pull: 'Pull request', simulator: 'Simulators', vm: 'Virtual machines', design: 'Design', btw: 'By the way' };
const INSPECTOR_TIPS: Partial<Record<InspectorView, string>> = { simulator: 'iOS & Android simulators', btw: 'By the way: a side thread' };
const INSPECTOR_ICONS: Record<InspectorView, string> = { files: 'file', search: 'search', changes: 'branch', browser: 'globe', pull: 'pull', simulator: 'phone', vm: 'monitor', design: 'sketch', btw: 'chat' };
const INSPECTOR_ACTIONS: Record<InspectorView, string> = { files: 'tab-files', search: 'tab-search', changes: 'tab-changes', browser: 'browser', pull: 'tab-pull', simulator: 'tab-simulator', vm: 'tab-vm', design: 'tab-design', btw: 'tab-btw' };
const state = {
  projects: [] as Project[], sessions: [] as Session[], providers: [] as Provider[],
  projectId: '', sessionId: '', messages: [] as Message[], messagesLoading: false, messagesError: '', streams: new Map<string, Stream>(),
  view: (({ board: 'board', github: 'github' } as Record<string, 'board' | 'github'>)[localStorage.getItem('pandacode.view') ?? ''] ?? 'conversation') as WorkspaceView, boardPanel: false,
  sidebarCollapsed: localStorage.getItem('pandacode.sidebarCollapsed') === 'true',
  query: '', inspector: false, inspectorTab: threadDefault(inspectorTabs) as PanelView,
  projectFilter: localStorage.getItem('pandacode.projectFilter') ?? '', collapsedFolders: readCollapsed(localStorage, 'pandacode.collapsedFolders'), expandedFolders: new Set<string>(),
  /** Follow-ups typed while an agent works, per task, in delivery order; mirrored from native storage. */
  queues: new Map<string, QueuedMessage[]>(), queueHolds: new Map<string, HoldReason>(), queueEditing: '', queueBusy: new Set<string>(),
  git: null as GitStatus | null, repoStatuses: [] as WorkspaceRepoStatus[], selectedRepoRoot: '', jj: null as JjStatus | null, files: [] as FileEntry[], rootFiles: new Map<string, FileEntry[]>(), openRootFolders: new Set<string>(), rootOpenKey: '', openFolders: new Set<string>(), folderFiles: new Map<string, FileEntry[]>(), gitError: '', filesError: '', inspectorLoading: false,
  selectedFile: '', selectedContent: '', selectedKind: '' as '' | 'diff', selectedStaged: false, filePreviewLoading: false,
  browserUrl: '',
  attachments: [] as string[], drafts: new PersistedDrafts(localStorage, Date.now, browserDraftTimer), defaultProvider: (localStorage.getItem('pandacode.defaultProvider') ?? localStorage.getItem('pandacode.provider') ?? 'claude') as ProviderId,
  browserAttachments: new Map<string, BrowserAttachment[]>(),
  moodboardAttachments: new Map<string, { id: string; projectId: string; name: string }[]>(),
  generation: 0, hasOlder: false,
  sharedChannelId: '', sharedChannelDetail: null as SharedChannelDetail | null, sharedChannelRequest: 0,
  sharedChannelLimits: new Map<string, number>(), sharedChannelFromBottom: null as number | null, sharedChannelScrollTop: 0, sharedChannelAtBottom: true, sharedChannelPosting: new Set<string>(),
};
setPageStreamCount(state.streams.size);
const STREAM_PAINT_KEY = Symbol('stream-paint');
let pendingStreamPaint: StreamPaint | undefined;
/** Shows the open thread's scene behind the conversation (set once the sky mounts; `renderTranscript` calls it). */
let showThreadScene: (id: string | null) => void = () => {};
let navigationFrame = 0;
let pendingNavigation: Promise<void> | undefined;
let streamNavigationTimer = 0, lastStreamNavigationAt = -Infinity;
const STREAM_NAVIGATION_MS = 500;
let settledDock: HTMLElement | null = null;
const settledResize = new ResizeObserver(() => { if (settledDock) $('#navigation').style.setProperty('--settled-height', `${settledDock.offsetHeight}px`); });
const finishingStreams = new Map<string, FinishingStream<Stream>>();
/* Thread error state (declared early: the first render reads it). */
/** Disclosures the reader opened are remembered by scope and key, up to this many, across the live region's redraws. */
const OPEN_ERRORS_MAX = 200;
const openErrors = new Set<string>();
/** Live disclosures the reader opened, by `sessionId|key`: the saved ids of that live row (addLiveError adds later
 * ones), so its saved rows (or transient ones) open too when the live card hands off to the saved one. */
const openLiveErrors = new Map<string, Set<number>>();
/** Saved error rows a dismissal hid (deleted natively, or waiting on it); transient negative ids too. */
const hiddenErrors = new Set<number>();
/** Bumped whenever hiddenErrors changes, so a tile's cached rows redraw (drawTile). */
let hiddenErrorsRevision = 0;
/** Live errors dismissed in threads mirrored from another computer, by thread (RunHide): their events carry no saved id,
 * and the run's copies arrive with new ids when it ends, so those copies are hidden by key (hiddenRunErrors) for the
 * rest of the app session. At most RUN_HIDES_MAX in all; the oldest goes first. */
const runHides = new Map<string, RunHide[]>();
const RUN_HIDES_MAX = 200;
/** The dismissal whose Undo the toast offers; its native delete runs when the toast settles (commitDismiss). */
type PendingDismiss = { sessionId: string; saved: number[]; transient: number[]; liveTools: string[]; runHides: RunHide[]; focus: { key: string; scope: string; action: string } };
let pendingDismiss: PendingDismiss | null = null;
/** When each thread last announced each live error, by `sessionId|errorKey` (shouldAnnounce); the oldest goes past
 * OPEN_ERRORS_MAX entries. Per thread, so the same error in another thread is still told. */
const lastErrorToasts = new Map<string, number>();
// Ignore late snapshots/events for IDs removed during this window's lifetime.
const deletedSessions = new Set<string>();
let inspectorRequest = 0;
let fileRequest = 0;
let selectedFileContext: FileLinkContext | undefined;
let inspectorDiff: import('./diff-viewer').DiffViewerController | undefined;
let inspectorDiffEpoch = 0;
let transientId = -1;
const savedMarkdownSources = new WeakMap<HTMLElement, string>();
let olderMessagesRequest: { sessionId: string; generation: number; beforeId: number } | undefined;
const pendingApprovals = new Set<string>();
const configuringSessions = new Set<string>();
const teamToggles = new Set<string>();
/* ⌘N draws its empty draft on the first frame, before create_session answers: a placeholder task (this id prefix)
 * stands in, is never named to native code, and the created draft takes over its typed text and attachments
 * (openPendingDraft, bindPendingDraft). */
const PENDING_DRAFT_PREFIX = 'pending-draft:';
function isPendingDraft(id: string | undefined): boolean { return Boolean(id?.startsWith(PENDING_DRAFT_PREFIX)); }
/** True while a non-provisional session mutation or Team toggle is in flight, or while the task is ⌘N's placeholder. */
const taskBusyConfiguring = (id: string): boolean => configuringSessions.has(id) || teamToggles.has(id) || isPendingDraft(id);
/** True while either a non-provisional session mutation, a Team toggle, or an automatic provisional harness correction is in flight. */
const configuringSession = (id: string): boolean => taskBusyConfiguring(id) || provisionalCorrections.has(id);
const modelCatalogs = new Map<ProviderId, { expires: number; pending: Promise<ProviderModel[]> }>();
let slashPicker: ReturnType<typeof mountSlashCommands> | undefined;
let fileMentionPicker: ReturnType<typeof mountFileMentions> | undefined;
let boardMentionPicker: ReturnType<typeof mountFileMentions> | undefined;
let modelPickerCleanup: (ReturnType<typeof import('./model-picker').openModelPicker> & { taskId?: string }) | undefined;
let projectPickerCleanup: (() => void) | undefined;
let choiceMenuCleanup: (() => void) | undefined;
let choiceMenuAnchor: HTMLElement | undefined;
let menuEpoch = 0;
const pendingChoiceOpen = createPendingChoiceOpen();
let pendingMenuOpen: { anchor: HTMLElement; release: () => void } | undefined;
let openingProjectForTask: { id: string; generation: number } | undefined;
let creatingTask = false;
let openingSupport = false;
let activityTimer = 0;
let cancelWorkTimer: (() => void) | undefined;
let workTimerParked = false;
let navParked = false;
let idleShed = false;
let cancelIdleWake: (() => void) | undefined;
let channelWorkingLabelTimer = 0;
let browserPanel: BrowserPanel | undefined, browserWanted = false;
let simulatorPanel: ReturnType<typeof import('./simulator').mountSimulator> | undefined, simulatorLoading: Promise<void> | undefined;
let vmPanel: ReturnType<typeof import('./vm-panel').mountVmPanel> | undefined, vmLoading: Promise<void> | undefined;
/** Design Studio's app side: its tab, Full View and the tool rows' "Open full view" (design-host.ts). The inspector stays
 *  main.ts's: Design reads and writes it only through these hooks. */
const { loadDesignHost, design } = createLazyDesignHost({
  call, notify: text => notify(text), notifyError: text => notifyError(text), report: error => report(error), run: work => run(work),
  state,
  inspector: {
    suppressed: () => inspectorSuppressed, setSuppressed: on => { inspectorSuppressed = on; },
    tabs: () => inspectorTabs, setTabs: tabs => { inspectorTabs = tabs; }, persistTabs: () => persistInspectorTabs(),
    render: () => renderInspector(),
  },
  session: () => session(), projectPath: () => project()?.path,
  designAvailable: INSPECTOR_AVAILABLE.includes('design'),
  newTaskView: () => newTaskView(),
  openFile: path => run(openFile(path, 'file')),
}, report);
const refreshBoardEmbeds = design.refreshBoardEmbeds;
let progressPip: import('./progress-pip').ProgressPip | undefined, progressPipLoading: Promise<void> | undefined;
/** The thread's Colab runtimes pip (colab-pip.ts). `colabInUse`: Colab is connected or a `colab-runtime` event arrived. */
let colabPip: import('./colab-pip').ColabPip | undefined, colabPipLoading: Promise<void> | undefined, colabInUse = false;
let browserLifecycle = Promise.resolve();
let browserOwner = '', browserRevision = 0, inspectorSuppressed = false;
/** The user's last explicit inspector show or hide, kept across launches. Visibility is global across tasks, while each
 * task remembers its own tab, folders, selected diff/file, and browser URL. */
const INSPECTOR_CHOSEN_KEY = 'pandacode.inspector.chosen';
let inspectorChosen = (() => {
  try { return localStorage.getItem(INSPECTOR_CHOSEN_KEY) !== 'false'; } catch (cause) { console.warn('Could not read the inspector choice', cause); return true; }
})();
/** Whether the inspector column shows by the saved choice: in the Conversation view, wider than the overlay breakpoint.
 *  Decided at launch, before the first render, as well as on every thread open (restoreThreadPanel), so the column
 *  never appears between the boot field's park and adopt and the composer never moves sideways on a relaunch. */
function inspectorShown(): boolean { return inspectorChosen && state.view === 'conversation' && !matchMedia('(max-width: 920px)').matches; }
state.inspector = inspectorShown();
function chooseInspector(open: boolean): boolean {
  inspectorChosen = open;
  try { localStorage.setItem(INSPECTOR_CHOSEN_KEY, String(open)); } catch (cause) { console.warn('Could not save the inspector choice', cause); }
  syncNativeBootPreferences();
  return open;
}
type ThreadPanel = { workspace: string; tab: typeof state.inspectorTab; folders: string[]; file: string; kind: typeof state.selectedKind; staged: boolean; context?: FileLinkContext; browserUrl: string };
const threadPanels = new Map<string, ThreadPanel>();
const teams = new Map<string, TeamSnapshot | null>();
let teamEventsDuringBoot: Set<string> | undefined = new Set();
const teamReads = new Map<string, symbol>();
/** Rereads a team and applies it only if no newer snapshot, removal or later read landed meanwhile (readLatest). A task
 *  on another computer reads the team its host runs; a failed read is left to the next event. */
function rereadTeam(sessionId: string): void {
  const read = () => taskOf(sessionId)?.remoteDevice ? call<TeamSnapshot | null>('remote_team', { sessionId }) : call<TeamSnapshot | null>('architect_get', { sessionId, attended: true });
  void readLatest(teamReads, sessionId, () => teams.get(sessionId), read, team => {
    if (team?.sessionId === sessionId) onArchitect(team);
  });
}
function refreshDesignTeam(sessionId: string): void {
  // architect_get recomputes the design status from the checkout, even for paused teams.
  if (teams.get(sessionId)?.config.designMode) rereadTeam(sessionId);
}
let architectView: ArchitectView | undefined;
let architectLoading: Promise<ArchitectView> | undefined;
let architectSetupCleanup: (() => void) | undefined;
let jevTestCleanup: (() => void) | undefined;
let jevTestRequest = 0;
let architectSetupRequest = 0;
/** Explicit choices supersede pending picks. Automatic thread changes only advance state.generation. */
let overlayOpenRequest = 0, lastOpenAt = 0, openCount = 0;
/** Recent turns, oldest first. Each one ends `opened`, holding its place with `open` while a later one is undecided, or
 *  refused: the turn before it counts again and its `open` runs. The first turn stands for launch, before any choice. */
type OpenTurn = { request: number; at: number; open?: () => Promise<unknown>; opened?: boolean; refused?: number[] };
let openTurns: OpenTurn[] = [{ request: 0, at: 0 }];
function superseded(at: number): boolean {
  // Prefer a delivered click on a millisecond tie or a backwards wall-clock step.
  return at < lastOpenAt && Date.now() >= lastOpenAt;
}
// Claim navigation at the action, before any listing, creation or other await.
function beginOpen(expected = overlayOpenRequest, at = Date.now()): number {
  // A send claims only once it is validated. Its place is right after the turn it was sent in, or the one that turn went back to.
  const sent = Math.max(0, openTurns.findIndex(turn => turn.request === expected || turn.refused?.includes(expected)));
  if (sent < openTurns.length - 1) {
    const request = ++openCount;
    openTurns = [...openTurns.slice(0, sent + 1), { request, at: openTurns[sent].at }, ...openTurns.slice(sent + 1)];
    return request;
  }
  const queued = queuedOverlayTask, turn = overlayOpenRequest;
  if (queued) holdOpen(turn, async () => { if (overlayReady) await openOverlayTask(queued, turn); else queuedOverlayTask = queued; });
  queuedOverlayTask = undefined;
  lastOpenAt = at;
  overlayOpenRequest = ++openCount;
  // Only waiting actions need their turn, so a short history is enough.
  openTurns = [openTurns[0], ...openTurns.slice(1).slice(-20), { request: overlayOpenRequest, at }];
  return overlayOpenRequest;
}
/** What `request` opens if every later action turns out to be refused. */
function holdOpen(request: number, open: () => Promise<unknown>): void {
  openTurns = openTurns.map(turn => turn.request === request ? { ...turn, open } : turn);
}
/** `request` opened nothing (no agent, a bad path, a failed creation): the choice before it counts again. */
function refuseOpen(request: number): void {
  const index = openTurns.findIndex(turn => turn.request === request);
  if (index < 1) return; // Given back already, or launch itself.
  const { open, ...before } = openTurns[index - 1], latest = request === overlayOpenRequest;
  const kept = { ...before, ...(open && !latest ? { open } : {}), refused: [...before.refused ?? [], request, ...openTurns[index].refused ?? []] };
  openTurns = [...openTurns.slice(0, index - 1), kept, ...openTurns.slice(index + 1)];
  if (!latest) return;
  overlayOpenRequest = before.request; lastOpenAt = before.at;
  if (open) run(open());
}
/** `request` is on screen, so nothing gives its turn back any more. */
function markOpened(request: number): void {
  openTurns = openTurns.map(turn => turn.request === request ? { request, at: turn.at, opened: true, refused: turn.refused } : turn);
}
/** The end of every action that took a turn: one that neither opened anything nor holds its place gives the turn back. */
function endOpen(request: number): void {
  if (openTurns.some(turn => turn.request === request && !turn.opened && !turn.open)) refuseOpen(request);
}
async function settleOpen<T>(request: number, work: () => Promise<T>): Promise<T> {
  try { return await work(); } finally { endOpen(request); }
}
/** Takes a turn now, before anything is awaited, and ends it with `work`. */
function takeTurn<T>(work: (request: number) => Promise<T>, expected?: number): Promise<T> {
  const request = beginOpen(expected);
  return settleOpen(request, () => work(request));
}
/** Opens what `request` chose, or holds it while a later action is undecided. True when it opened now. */
async function openOrHold(request: number, open: () => Promise<unknown>): Promise<boolean> {
  if (request !== overlayOpenRequest) { holdOpen(request, () => settleOpen(request, open)); return false; }
  await open();
  return true;
}
let jevDecisionsEnabled = false;
function setJevAvailability(enabled: boolean): void {
  jevDecisionsEnabled = enabled;
  architectView?.setAssistEnabled(enabled);
}
void call<import('./jev').JevConfiguration>('jev_configuration').then(config => setJevAvailability(Boolean(config.decisionsEnabled))).catch(() => { /* Optional integrations never block startup. */ });
window.addEventListener('pandacode:jev-settings', event => setJevAvailability(Boolean((event as CustomEvent<import('./jev').JevConfiguration>).detail.decisionsEnabled)));
async function ensureArchitectView(): Promise<ArchitectView> {
  return architectLoading ??= import('./architect').then(({ ArchitectView }) => {
    architectView = new ArchitectView({ setup: anchor => run(showArchitectSetup(anchor)), loadModels, updated: onArchitect, report, onVisibleWorkerChange: reportVisibleSessions, onFork: forkAtMessage, fileContext: sessionId => ({ projectId: state.projectId, sessionId }), assist: (sessionId, kind) => run(openJevAssist(kind, sessionId)), remote: sessionId => Boolean(taskOf(sessionId)?.remoteDevice), leadMode: sessionId => taskOf(sessionId)?.mode ?? null, refetchTeam: rereadTeam });
    architectView.setAssistEnabled(jevDecisionsEnabled);
    $('#subagents-host').before(architectView.host);
    architectView.setTask(state.sessionId, teams.get(state.sessionId) ?? null, state.providers);
    return architectView;
  });
}
function onArchitect(team: TeamEvent): void {
  if (deletedSessions.has(team.sessionId)) return;
  teamEventsDuringBoot?.add(team.sessionId);
  if ('removed' in team) { teams.set(team.sessionId, null); pendingTeamEnds.delete(team.sessionId); cancelRequest('input', team.sessionId); if (team.sessionId === state.sessionId) { architectView?.setTask(team.sessionId, null, state.providers); renderComposer(); syncTeamRows(); } return; }
  const current = teams.get(team.sessionId);
  if (current && current.revision > team.revision) return;
  // Pauses and failures the user did not ask for would otherwise only show inside the panel.
  // A Council refusal is written for the lead; the user gets its plain notice (and the card), never the refusal itself.
  const task = taskOf(team.sessionId), taskState = `${task?.status}:${task?.taskStage}`;
  const designNotice = designMode.notice(team);
  const inlineDesignNotice = designNotice && team.config.designMode && task && designModeAvailable(task) && taskStage(task) !== 'completed';
  // Council asks and Design mode notices are announced by the composer's live region.
  if (team.sessionId === state.sessionId && team.error && team.error !== current?.error && team.councilStatus?.state !== 'asking' && !inlineDesignNotice && !/^Team (paused|stopped)\./.test(team.error) && !LEAD_RETRY.test(team.error)) notify(councilNotice(team) ?? designNotice ?? team.error);
  const wasActive = teamActive(current);
  teams.set(team.sessionId, team);
  // Ready also rests a finished answer without delegation, but Council asking is not a finish.
  const heldEnd = pendingTeamEnds.get(team.sessionId);
  if (heldEnd && (team.status === 'paused' || team.status === 'interrupted' || team.councilStatus?.state === 'asking')) pendingTeamEnds.delete(team.sessionId);
  else if (heldEnd && (team.status === 'ready' || team.status === 'completed' || team.status === 'failed') && !state.streams.has(team.sessionId) && !team.workers.some(worker => workerActive(worker))) {
    pendingTeamEnds.delete(team.sessionId);
    notifyEvent(team.status === 'failed' ? 'failed' : heldEnd.kind, team.sessionId, heldEnd.title);
  }
  // Council's ask is an architect event, not an agent input: it follows the input preference and
  // coalescing here, and its end withdraws a still-waiting entry.
  if (team.councilStatus?.state === 'asking' && current?.councilStatus?.state !== 'asking') notifyEvent('input', team.sessionId, (task?.title ?? 'Task').replace(/ · You$/, ''));
  if (current?.councilStatus?.state === 'asking' && team.councilStatus?.state !== 'asking') cancelRequest('input', team.sessionId);
  if (task && teamActive(team)) { task.status = 'running'; task.taskStage = 'in_progress'; }
  if (task && !teamActive(team) && !state.streams.has(task.id)) task.status = 'idle';
  void ensureArchitectView().then(view => { if (!deletedSessions.has(team.sessionId)) view.update(team); }).catch(report);
  // A snapshot that only moved its revision shows nothing new: no composer, thread or sidebar paint.
  if (current && teamSignature(current) === teamSignature(team) && taskState === `${task?.status}:${task?.taskStage}`) return;
  if (team.sessionId === state.sessionId) {
    scheduleTeamRender(wasActive !== teamActive(team));
    if (!current || current.workers.length !== team.workers.length || team.workers.some((worker, index) => worker.createdAt !== current.workers[index].createdAt)) syncTeamRows();
  }
  scheduleNavigation();
}
/** Team snapshots can arrive many times a frame: the composer (and thread worker lines) paint once per frame. */
let teamFrame = 0, teamComposer = false;
function scheduleTeamRender(composer: boolean): void {
  teamComposer ||= composer;
  teamFrame ||= requestAnimationFrame(() => {
    const full = teamComposer; teamFrame = 0; teamComposer = false;
    if (full) renderComposer(); else refreshModelLabels();
  });
}
/** `preloaded`: the snapshot a combined read (`open_thread`, `bootstrap_state`) already asked for, instead of `architect_get`. */
async function loadTeam(id: string, preloaded?: Promise<TeamSnapshot | null>): Promise<TeamSnapshot | null> {
  const known = teams.has(id), before = teams.get(id);
  // A task on another computer shows the team its host runs; older hosts have none to show.
  const loaded = preloaded ? await preloaded : taskOf(id)?.remoteDevice ? await call<TeamSnapshot | null>('remote_team', { sessionId: id }).catch(() => null) : await call<TeamSnapshot | null>('architect_get', { attended: true, sessionId: id });
  if (deletedSessions.has(id)) return null;
  // An update or a removal that arrived during the fetch is newer than this snapshot.
  if (teams.has(id) !== known || teams.get(id) !== before) return teams.get(id) ?? null;
  teams.set(id, loaded);
  // A remembered thread keeps its answer: coming back to it must not wait for its team again (selectSession).
  // Bounded like the pages: snapshots of idle threads that keep no page go first (they reload with open_thread).
  for (const [key, value] of teams) { if (teams.size <= TEAM_SNAPSHOTS) break; if (key !== state.sessionId && !threadPages.has(key) && !teamActive(value)) teams.delete(key); }
  if (loaded) await ensureArchitectView();
  if (id === state.sessionId) architectView?.setTask(id, loaded, state.providers);
  return loaded;
}
/** Saved default team config for newly created tasks (`create_session`), cached so ⌘N needs no `open_thread` read. */
let defaultTeamConfig: TeamConfig | null | undefined, defaultTeamRead: Promise<void> | undefined;
function noteTeamLibrary(library: TeamLibrary | null | undefined): void {
  if (!library) return;
  defaultTeamConfig = library.enabled && library.lastSetup ? { ...structuredClone(library.lastSetup.config), council: undefined } : null;
}
function noteConfiguredDefaultTeam(saved: TeamSnapshot | null): void {
  const config = saved?.pendingSetup?.config ?? saved?.config;
  defaultTeamConfig = config ? { ...structuredClone(config), council: undefined } : null;
}
function ensureDefaultTeam(): Promise<void> | undefined {
  if (defaultTeamConfig !== undefined) return undefined;
  return defaultTeamRead ??= call<TeamLibrary>('architect_profiles')
    .then(noteTeamLibrary, () => { defaultTeamConfig ??= null; })
    .finally(() => { defaultTeamRead = undefined; });
}
/** A mirror's host reports changed worker rows (`team` events) and run ends: reread its team. */
const mirrorTeamReads = new Map<string, number>();
function refreshMirrorTeam(id: string): void {
  if (mirrorTeamReads.has(id)) return;
  mirrorTeamReads.set(id, window.setTimeout(() => {
    mirrorTeamReads.delete(id);
    void call<TeamSnapshot | null>('remote_team', { sessionId: id }).then(team => {
      if (team) onArchitect(team); else if (teams.get(id)) onArchitect({ sessionId: id, removed: true });
    }).catch(() => undefined);
  }, 300));
}
async function showArchitectSetup(anchor: HTMLElement, pendingDesignMode?: DesignModeConfig): Promise<void> {
  if (pendingMenuOpen?.anchor === anchor) { cancelPendingMenu(); if (!pendingDesignMode) return; }
  if (architectSetupCleanup) { architectSetupCleanup(); if (!pendingDesignMode) return; }
  const task = session(); if (!task || taskBusyConfiguring(task.id)) return;
  if (pandaOsInstallLocked(task.id)) { notifyError(PANDAOS_INSTALL_TEAM_LOCKED); return; }
  if (task.remoteDevice) { notify(mirrorTeamNote(task)); return; }
  closeMenus();
  const request = ++architectSetupRequest;
  const { epoch, release } = beginMenuOpen(anchor);
  const { openArchitectSetup } = await import('./architect').finally(release);
  const live = liveAnchor(anchor);
  if (epoch !== menuEpoch || request !== architectSetupRequest || architectSetupCleanup || !live || task.id !== state.sessionId || taskBusyConfiguring(task.id)) return;
  architectSetupCleanup = openArchitectSetup(live, async () => {
    const [team, library, providers] = await Promise.all([loadTeam(task.id), call<TeamLibrary>('architect_profiles').then(lib => { noteTeamLibrary(lib); return lib; }), knownProviders()]);
    while (provisionalCorrections.has(task.id) || (providersKnown && provisionalTasks.has(task.id) && !taskBusyConfiguring(task.id))) {
      const pending = provisionalCorrections.get(task.id);
      if (pending) {
        const outcome = await pending.catch(() => 'stale' as const);
        if (outcome !== 'ok') break;
        continue;
      }
      const liveTask = taskOf(task.id);
      if (!liveTask || deletedSessions.has(task.id) || liveTask.lastPromptAt != null || isRunning(task.id)) {
        provisionalTasks.delete(task.id);
        break;
      }
      const outcome = await correctProvisionalTask(liveTask).catch(() => 'stale' as const);
      if (outcome !== 'ok') break;
    }
    const currentTask = taskOf(task.id) ?? task;
    return { task: currentTask, team, library, providers, loadModels,
      save: (config, architect, profileId) => saveExplicitHarness(task.id, async () => {
        if (task.id !== state.sessionId) throw new Error('Select this task again to change its team.');
        while (provisionalCorrections.has(task.id)) await provisionalCorrections.get(task.id)?.catch(() => undefined);
        if (task.id !== state.sessionId || deletedSessions.has(task.id) || taskBusyConfiguring(task.id)) throw new Error('Select this task again to change its team.');
        configuringSessions.add(task.id);
        try {
          const nextConfig = config && pendingDesignMode
            ? { ...config, designMode: config.designMode ?? pendingDesignMode }
            : config;
          const saved = await configureTaskTeam(task.id, nextConfig, architect, profileId);
          if (nextConfig) provisionalTasks.delete(task.id);
          // Completion may already have applied the pending setup before this IPC
          // reply arrives. Honor the newer event instead of restoring stale state.
          onArchitect(saved ?? { sessionId: task.id, removed: true });
          if (task.id === state.sessionId) architectSetupCleanup?.();
          await reloadSessions();
          if (task.id === state.sessionId) {
            renderComposer();
            notify(teams.get(task.id)?.pendingSetup ? 'Team switch queued for the next architect turn. Existing workers keep their models.' : config ? 'Team setup saved for this and new tasks.' : 'New tasks will use a single agent. Saved profiles are kept.');
          }
        } finally { configuringSessions.delete(task.id); }
      }),
    };
  }, () => { architectSetupCleanup = undefined; });
}
/** Team mode needs no setup: the task's selected model leads, and the lead (or the user's prompt) picks worker models. */
const TEAM_TIP = 'Your model leads and starts agents. Name workers in your prompt to pick them.';
const routeIcon = (path: string) => `<svg class="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${path}</svg>`;
/** The Team menu's team kinds. Each one is Panda Router's global mode, so the next task pre-checks the kind used last. */
/** The kinds are one global setting: every automatic team follows it, and new tasks start with it. */
const TEAM_KINDS_HINT = 'Worker models for every team · remembered', TEAM_KINDS_OFF_HINT = 'Worker models for every team · turns routing on';
const TEAM_KINDS: { id: RoutingMode; label: string; description: string; leading: string }[] = [
  { id: 'cheapest', label: 'Cheap team', description: 'Cheapest model likely to pass', leading: routeIcon('<path d="M3 12V4a1 1 0 0 1 1-1h8l9 9-9 9z"/><circle cx="7.5" cy="7.5" r="1.2"/>') },
  { id: 'balanced', label: 'Balanced team', description: 'Best value for the cost', leading: routeIcon('<path d="M12 4v16M7 20h10M5 8h14M5 8l-3 6a3 3 0 0 0 6 0zM19 8l-3 6a3 3 0 0 0 6 0z"/>') },
  { id: 'quality', label: 'Best team', description: 'Strongest model for each worker', leading: icon('spark') },
];
/** The task's team as the Team button names it: off, a named agent team, a routed kind, or a team whose lead picks models. */
function teamState(s: Session): { id: string; label: string } {
  const team = teams.get(s.id);
  if (!team) return { id: 'off', label: 'Team' };
  if (team.config.rosterOnly) return { id: 'named', label: team.config.name?.trim() || 'Team' };
  if (!team.config.auto) return { id: 'classic', label: 'Team' };
  const kind = routing?.enabled ? TEAM_KINDS.find(k => k.id === routing?.mode) : undefined;
  return kind ?? { id: 'lead', label: 'Team' };
}
const teamButtonHtml = (s: Session) => `${teamToggles.has(s.id) ? '<span class="support-spinner" aria-hidden="true"></span>' : icon('team')}<span class="sr-only">${escape(teamState(s).label)}</span>${icon('down')}`;
/** The Team button's tooltip leads with its state, since the button is only an icon. */
const teamName = (s: Session) => teams.get(s.id) ? `${teamState(s).label}: on` : 'Team: off';
const teamTip = (s: Session) => pandaOsInstallLocked(s.id) ? PANDAOS_INSTALL_TEAM_LOCKED : `${teamName(s)}. ${TEAM_TIP}`;
/** A tray icon's one tip, state first; the description also reaches assistive tech. */
const modeTip = (mode: ApprovalMode) => `${mode.label}: ${mode.description}`;
/** The mode button's name says what it is; its visible (sr-only) label stays the mode alone. */
const modeName = (mode: ApprovalMode) => `Mode: ${mode.label}`;
const pandaOsInstallLocks = new Set<string>();
const pandaOsLockKey = (id: string) => `pandacode.pandaosInstallLock.${id}`;
function rememberPandaOsInstallLock(id: string): void {
  pandaOsInstallLocks.add(id);
  try { localStorage.setItem(pandaOsLockKey(id), '1'); } catch { /* This window still knows the lock. */ }
}
function pandaOsInstallLocked(id: string): boolean {
  if (pandaOsInstallLocks.has(id)) return true;
  try { return localStorage.getItem(pandaOsLockKey(id)) === '1'; } catch { return false; }
}
function requirePandaOsTeamAllowed(id: string): void {
  if (pandaOsInstallLocked(id)) throw new Error(PANDAOS_INSTALL_TEAM_LOCKED);
}
async function configureTaskTeam(sessionId: string, config: TeamConfig | null, architect: TeamProfile['setup']['architect'] | null = null, profileId: string | null = null): Promise<TeamSnapshot | null> {
  requirePandaOsTeamAllowed(sessionId);
  try {
    const saved = await call<TeamSnapshot | null>('architect_configure', { sessionId, config, architect, profileId });
    noteConfiguredDefaultTeam(saved);
    return saved;
  }
  catch (error) {
    if (errorText(error) === PANDAOS_INSTALL_TEAM_LOCKED) {
      rememberPandaOsInstallLock(sessionId);
      if (sessionId === state.sessionId) { syncTeamButton(); refreshModelLabels(); }
    }
    throw error;
  }
}
function composerApprovalMode(s: Session): ApprovalMode {
  return pandaOsInstallLocked(s.id)
    ? { id: 'ask', label: 'Ask first (locked)', description: PANDAOS_INSTALL_MODE_LOCKED, icon: 'lock' }
    : approvalMode(s.provider, s.mode);
}
const modeFaceHtml = (mode: ApprovalMode) => `${icon(mode.icon)}<span class="sr-only">${escape(mode.label)}</span>${icon('down')}`;
const trayStateChanged = () => { const id = state.sessionId; if (id) syncTrayState(id, teams.has(id)); };
/** Team always opens the menu. Classic team setup also adds a shortcut to the setup panel. */
function teamButton(s: Session): string {
  if (s.remoteDevice) return '';
  const on = Boolean(teams.get(s.id)), busy = teamToggles.has(s.id), installLocked = pandaOsInstallLocked(s.id);
  const menu = `<button type="button" id="team-trigger" class="composer-team-button" data-action="team-menu" aria-description="${escape(teamTip(s))}" data-tip="${escape(teamTip(s))}" aria-label="${escape(teamName(s))}" aria-haspopup="dialog" aria-expanded="false" aria-busy="${busy}" ${installLocked ? 'disabled' : ''} ${on ? 'data-on' : ''}>${teamButtonHtml(s)}</button>`;
  return menu + (classicTeamSetup()
    ? `<button type="button" id="architect-setup-trigger" class="composer-team-button" data-action="architect-setup" aria-label="Architect & workers" aria-description="${installLocked ? PANDAOS_INSTALL_TEAM_LOCKED : on ? 'On' : 'Off'}" aria-pressed="${on}" aria-busy="${busy}" ${busy || installLocked ? 'disabled' : ''} data-tip="${installLocked ? PANDAOS_INSTALL_TEAM_LOCKED : `Architect & workers: ${on ? 'on' : 'off'}`}">${icon('team')}<span class="sr-only">Team</span></button>`
    : '');
}
/** Panda Router's global mode, cached for the Team button and menu; Settings announces every status it shows. */
let routing: RoutingStatus | null = null;
/** Every change of `routing` (a Team menu pick, a Settings status) takes a ticket; a reply lands only
 * while no newer change has started. Reads (status, prepare) take none: they land only if no change
 * started after them and none is pending, so a read never overrides a change. */
let routingTicket = 0, routingConfiguring = 0, routingFailedAt = 0;
let routingLoad: Promise<RoutingStatus | null> | null = null;
/** A Settings status that arrived during a Team menu configure; applied if that configure fails. */
let routingMissed: RoutingStatus | null = null;
const ROUTING_RETRY_MS = 3000;
/** Redraws only the Team button's label and composer busy state, so the prompt keeps its focus and caret. */
function syncTeamButton(): void {
  const s = session(); if (!s) return;
  const toggling = teamToggles.has(s.id), running = isRunning(s.id), team = teams.get(s.id);
  const installLocked = pandaOsInstallLocked(s.id);
  const trigger = document.querySelector<HTMLButtonElement>('#team-trigger');
  if (trigger) {
    const html = teamButtonHtml(s);
    if (trigger.innerHTML !== html) trigger.innerHTML = html;
    trigger.setAttribute('aria-label', teamName(s));
    trigger.disabled = installLocked;
    trigger.toggleAttribute('data-on', Boolean(team));
    if (pendingMenuOpen?.anchor !== trigger) trigger.setAttribute('aria-busy', String(toggling));
    trigger.dataset.tip = teamTip(s); trigger.setAttribute('aria-description', teamTip(s));
  }
  const classic = document.querySelector<HTMLButtonElement>('#architect-setup-trigger');
  if (classic) {
    const on = Boolean(team);
    classic.setAttribute('aria-description', installLocked ? PANDAOS_INSTALL_TEAM_LOCKED : on ? 'On' : 'Off');
    classic.setAttribute('aria-pressed', String(on));
    if (pendingMenuOpen?.anchor !== classic) classic.setAttribute('aria-busy', String(toggling));
    classic.disabled = toggling || installLocked;
    classic.dataset.tip = installLocked ? PANDAOS_INSTALL_TEAM_LOCKED : `Architect & workers: ${on ? 'on' : 'off'}`;
  }
  const send = document.querySelector<HTMLButtonElement>('#composer button[type="submit"].send-button');
  if (send) send.disabled = toggling || threadLoading() || Boolean(composerRetryReason());
  const model = document.querySelector<HTMLButtonElement>('#model-picker-trigger');
  if (model) model.disabled = (running && !team && !botForThread()) || toggling;
  const mode = document.querySelector<HTMLButtonElement>('#mode-picker-trigger');
  if (mode) mode.disabled = running || toggling;
  trayStateChanged();
}
function applyRouting(ticket: number, next: RoutingStatus): boolean {
  if (ticket !== routingTicket) return false;
  routing = next; syncTeamButton(); return true;
}
/** A read started at `ticket` lands only if no change started since and none is pending. */
function applyRead(ticket: number, next: RoutingStatus): void {
  if (!routingConfiguring) applyRouting(ticket, next);
}
/** Reads the status once at a time; every caller shares the request in flight. */
function loadRouting(): Promise<RoutingStatus | null> {
  return routingLoad ??= (async () => {
    const ticket = routingTicket;
    try {
      const next = await call<RoutingStatus>('model_routing_status');
      routingFailedAt = 0; applyRead(ticket, next); return next;
    } catch (cause) { routingFailedAt = Date.now(); console.warn('Model routing status is unavailable', cause); return null; }
    finally { routingLoad = null; }
  })();
}
/** Until a status has loaded, a local task asks again when it renders (no request once loaded). */
function retryRouting(s: Session | undefined): void {
  if (!routing && s && !s.remoteDevice && Date.now() - routingFailedAt >= ROUTING_RETRY_MS) void loadRouting();
}
// Settings' status is newer than anything in flight, except a configure started here, whose reply follows.
window.addEventListener('pandacode:routing', event => {
  const next = (event as CustomEvent<RoutingStatus>).detail;
  if (routingConfiguring) routingMissed = next; else applyRouting(++routingTicket, next);
});
window.addEventListener('focus', () => void loadRouting());
void loadRouting();
/** Turns routing on in `mode`; a refusal throws, so the menu shows it. */
async function configureRouting(mode: RoutingMode): Promise<void> {
  if (routing?.enabled && routing.mode === mode) return;
  const ticket = ++routingTicket;
  routingConfiguring++;
  let saved = false;
  try { applyRouting(ticket, await call<RoutingStatus>('model_routing_configure', { enabled: true, mode })); saved = true; }
  finally {
    routingConfiguring--;
    // A Settings status that arrived meanwhile: re-read after a save (it may be newer), apply it after a failure.
    if (!routingConfiguring && routingMissed) {
      const missed = routingMissed; routingMissed = null;
      if (saved) void loadRouting(); else applyRouting(++routingTicket, missed);
    }
  }
}
/** Selects the task's team or opens the Classic setup panel. */
async function showTeamMenu(anchor: HTMLElement): Promise<void> {
  if (pendingMenuOpen && liveAnchor(pendingMenuOpen.anchor) === anchor) { cancelPendingMenu(); return; }
  if (choiceMenuCleanup && choiceMenuAnchor === anchor) { closeChoiceMenu(); return; }
  const task = session(); if (!task || taskBusyConfiguring(task.id)) return;
  if (pandaOsInstallLocked(task.id)) { notifyError(PANDAOS_INSTALL_TEAM_LOCKED); return; }
  if (task.remoteDevice) { notify(mirrorTeamNote(task)); return; }
  closeMenus();
  const generation = state.generation;
  const { epoch, release } = beginMenuOpen(anchor);
  const [library] = await Promise.all([
    call<TeamLibrary>('architect_profiles').then(lib => { noteTeamLibrary(lib); return lib; }, () => null),
    teams.has(task.id) ? null : loadTeam(task.id),
  ]).finally(release);
  const live = liveAnchor(anchor);
  const canChange = () => task.id === state.sessionId && state.generation === generation;
  if (epoch !== menuEpoch || !live || !canChange() || taskBusyConfiguring(task.id)) return;
  const { id: current, label } = teamState(task), team = teams.get(task.id);
  const routed = routing?.enabled === true;
  const profiles = library?.profiles ?? [];
  const selectedProfile = team && profiles.find(profile => {
    const config = profile.setup.config;
    if (config.rosterOnly) return isTeam(team.config, profile);
    return Boolean(config.auto) === Boolean(team.config.auto) && !team.config.rosterOnly
      && sameTeamSetup({ architect: session() ?? task, config: team.config }, profile.setup);
  });
  const selected = selectedProfile ? `profile:${selectedProfile.id}` : current;
  // A kind replaces a named agent team, and turns routing on when it is off (or its status is unknown).
  const note = current === 'named' ? `Replaces ${label}` : '';
  const items = [
    { id: 'off', label: 'No team', description: 'A single agent', leading: icon('bot') },
    ...(current === 'named' && !selectedProfile ? [{ id: 'named', label, description: 'Agent team', leading: toned(icon('team'), 'team') }] : []),
    ...(!routed || current === 'lead' ? [{ id: 'lead', label: 'Team', description: 'The lead picks models', leading: toned(icon('team'), 'team') }] : []),
    ...TEAM_KINDS.map((k, index) => ({ id: k.id, label: k.label, description: note || k.description, leading: toned(k.leading, 'team'), heading: index ? undefined : routed ? TEAM_KINDS_HINT : TEAM_KINDS_OFF_HINT })),
    ...(classicTeamSetup() ? [{ id: 'setup', label: 'Architect & workers…', leading: icon('team'), separator: true }] : []),
    ...profiles.map((profile, index) => ({ id: `profile:${profile.id}`, label: profile.name, description: profile.setup.config.rosterOnly ? 'Agent team' : pickerTeamDetail(profile), leading: toned(icon('team'), 'team'), heading: index ? undefined : 'Saved teams' })),
  ].map(item => ({ ...item, selected: item.id === selected }));
  // A team turned on here redraws the composer once the menu closes, so a routing error can still show in it.
  let turnedOn = false, openSetup = false;
  await showChoices(live, { title: 'Team', width: 320, items, searchPlaceholder: items.length > 100 ? 'Find a team…' : undefined, afterClose: () => {
    if (!canChange()) return;
    if (openSetup) { const trigger = liveAnchor(live); if (trigger) run(showArchitectSetup(trigger)); }
    if (turnedOn) { renderComposer(); renderHeader(); }
  }, onSelect: async id => {
    requirePandaOsTeamAllowed(task.id);
    if (id === 'setup') { openSetup = true; return; }
    if (id === selected || id === 'named') return;
    const profile = profiles.find(item => `profile:${item.id}` === id);
    if (profile) { await saveTeamProfile(task, profile, canChange); turnedOn = true; return; }
    if (id === 'off') { await setTeam(task, false); return; }
    // The team turns on first, so a refusal leaves the global mode alone; an automatic team only changes kind.
    const keep = team && !team.config.rosterOnly && team.config.auto;
    if (!keep) { if (!await setTeam(task, true, false)) return; turnedOn = true; }
    if (id === 'lead') return;
    await configureRouting(id as RoutingMode);
    if (!routed) prepareModelRouting();
  } });
}
/** An automatic team's config with the current installed models (the capped roster for the lead,
 * the full catalog for Panda Router), keeping the limits of `base` or the last saved setup. */
async function autoTeamConfig(base?: TeamConfig): Promise<TeamConfig> {
  const [library, { roster, catalog }] = await Promise.all([base ? Promise.resolve(null) : call<TeamLibrary>('architect_profiles').then(lib => { noteTeamLibrary(lib); return lib; }), Promise.resolve(knownProviders()).then(providers => installedCatalog(providers, loadModels))]);
  const limits = base ?? library?.lastSetup?.config;
  return { auto: true, workers: roster, catalog, maxParallel: limits?.maxParallel ?? 0, maxRounds: limits?.maxRounds ?? 8, maxAssignments: limits?.maxAssignments ?? 24, workspace: 'shared', summaryLimit: limits?.summaryLimit ?? 3072 };
}
/** Warms Panda Router's profiler when a team starts; failures only reach the console. */
function prepareModelRouting(): void {
  void loadRouting()
    .then(status => {
      // The cached status may be newer than the shared read this joined.
      if (!(routing ?? status)?.enabled) return;
      const ticket = routingTicket;
      return call<RoutingStatus>('model_routing_prepare').then(next => applyRead(ticket, next));
    })
    .catch(cause => console.warn('Model routing could not prepare', cause));
}
const mirrorTeamNote = (task: Session) => `Teams for this task are set up on ${task.remoteDevice?.name ?? 'the other computer'}.`;
/** Turns an automatic team on (replacing any other team) or the task's team off; false when nothing changed.
 * While it saves, the task is configuring: the Team button shows it, and sending and queue dispatch wait. */
async function setTeam(task: Session, on: boolean, render = true): Promise<boolean> {
  requirePandaOsTeamAllowed(task.id);
  if (taskBusyConfiguring(task.id)) return false;
  const wasRunning = isRunning(task.id);
  teamToggles.add(task.id);
  let locked = false;
  try {
    // In place: the Team menu stays anchored to the button while it applies.
    if (task.id === state.sessionId) syncTeamButton();
    if (on || provisionalCorrections.has(task.id)) {
      if (on || provisionalTasks.has(task.id)) await knownProviders();
      while (provisionalCorrections.has(task.id) || (on && providersKnown && provisionalTasks.has(task.id))) {
        const pending = provisionalCorrections.get(task.id);
        let outcome: 'ok' | 'missing' | 'stale';
        if (pending) {
          outcome = on ? await pending : await pending.catch(() => 'stale' as const);
        } else {
          const live = taskOf(task.id);
          if (!live || deletedSessions.has(task.id) || live.lastPromptAt != null || isRunning(task.id)) {
            provisionalTasks.delete(task.id);
            break;
          }
          outcome = await correctProvisionalTask(live);
        }
        if (outcome === 'missing' && on) {
          const live = taskOf(task.id) ?? task;
          if (live.id === state.sessionId) showMissingHarness(live);
          notify('Open Settings to check your installed agents.');
          return false;
        }
        if (outcome !== 'ok') break;
      }
      while (explicitHarnessSaves.has(task.id)) await explicitHarnessSaves.get(task.id)?.catch(() => undefined);
    }
    if (task.id !== state.sessionId || deletedSessions.has(task.id) || configuringSessions.has(task.id) || (!wasRunning && isRunning(task.id))) return false;
    configuringSessions.add(task.id); locked = true;
    let config: TeamConfig | null = null;
    if (on) {
      prepareModelRouting();
      config = await autoTeamConfig();
    }
    if (task.id !== state.sessionId || deletedSessions.has(task.id) || (!wasRunning && isRunning(task.id))) return false;
    const saved = await configureTaskTeam(task.id, config);
    onArchitect(saved ?? { sessionId: task.id, removed: true });
    await reloadSessions();
    teamToggles.delete(task.id); configuringSessions.delete(task.id); locked = false;
    // "Turn on for new threads": a team starting on a thread with no messages yet starts Council and Design mode with it.
    if (on && saved && task.id === state.sessionId && !state.messages.length) {
      void council.enableForNewThread(task.id);
      if (!task.remoteDevice && !task.cloud && !chatTask(task)) void designMode.enableForNewThread(task.id);
    }
    if (task.id === state.sessionId) { if (render) renderComposer(); else syncTeamButton(); }
    return true;
  } finally {
    // A failed save keeps the menu open with its error, so only the button is redrawn.
    if (locked) configuringSessions.delete(task.id);
    if (teamToggles.delete(task.id) && task.id === state.sessionId) syncTeamButton();
    run(dispatchQueue(task.id));
    if (!on && providersKnown && provisionalTasks.has(task.id)) run(correctProvisionalTasks());
  }
}
const ACTIVITY_WINDOW = 24 * 60 * 60 * 1000;
const FILTER_ICON = '<svg class="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" aria-hidden="true"><path d="M4 6h16M7 12h10M10 18h4"/></svg>';
/** Sort arrows for the sidebar's sort and view menu. */
const SORT_ICON = '<svg class="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M7 4v16m-3-3 3 3 3-3M17 20V4m-3 3 3-3 3 3"/></svg>';
restoreSolidSurfaces();
restoreUserStylesheet();
restoreReducedMotion();
// The app menu's Solid Surfaces checkbox: the way back when the page cannot be read (#556). Not a web client's
// choice, which follows its own Settings.
if (!webMode) void subscribe('app-menu://solid-surfaces', ({ enabled }) => setSolidSurfacesEnabled(enabled === true))
  .catch(error => console.warn('Could not listen for the Solid Surfaces menu:', error));
/** A CPU-rasterized WebGL (#522): solid glass from the first paint and no sky. The browser preview checks only with
 * `?gpu=probe`, since headless Chromium on Linux renders with SwiftShader; macOS skips the pre-paint WebGL probe
 * (unless `?gpu=probe`) so WKWebView does not initialize ANGLE/Metal on the boot critical path. */
const softwareRenderer = (new URLSearchParams(location.search).get('gpu') === 'probe' || (!preview && !isMac)) && markSoftwareRenderer();
const $app = document.querySelector<HTMLDivElement>('#app')!;
$app.innerHTML = `<div class="workspace${state.inspector ? '' : ' inspector-closed'}" data-tauri-drag-region>
  <aside id="workspace-sidebar" class="sidebar" aria-label="Projects and tasks">
    <div class="brand" data-tauri-drag-region><button type="button" class="brand-name" aria-label="Replay PandaCode animation" data-tauri-drag-region="false">PandaCode</button>${button('view-menu', 'Workspace view: Conversation', 'thread', 'view-menu', 'id="view-menu" data-tip="Workspace view: Conversation" aria-haspopup="menu" aria-expanded="false"')}</div>
    <div class="sidebar-actions"><button class="new-task-button" data-action="new-task" aria-label="New task ${shortcut('N')}" aria-keyshortcuts="Meta+N Control+N" data-tip="New task (${shortcut('N')})">${icon('plus')}<span>New task</span><kbd>${shortcut('N')}</kbd></button><button class="new-chat-button" data-action="new-chat" aria-label="New chat" data-tip="New chat (no project)">${icon('chat')}<span>New chat</span></button><button class="search-trigger" data-action="search" aria-label="Search everything" aria-keyshortcuts="Meta+K Control+K" data-tip="Search everything (${shortcut('K')})">${icon('search')}<span>Search</span><kbd>${shortcut('K')}</kbd></button></div>
    <div class="sidebar-projects"><button id="project-filter" class="project-filter" data-action="filter-projects" aria-label="Filter projects" aria-haspopup="dialog" aria-expanded="false"><span data-filter-label>All projects</span>${icon('down')}</button><button id="sidebar-sort" class="icon-button sidebar-sort" data-action="sidebar-sort" aria-label="Sort and view" data-tip="Sort and view" aria-haspopup="menu" aria-expanded="false">${SORT_ICON}</button>${button('import-conversations', 'Import conversations', 'download', 'import-trigger', 'data-tip="Import conversations"')}${button('add-project', 'Open project', 'plus', '', 'data-tip="Open project"')}</div>
    <div class="sidebar-search">${FILTER_ICON}<input id="sidebar-filter" type="search" aria-label="Filter tasks" placeholder="Filter tasks" autocomplete="off" spellcheck="false" maxlength="200" aria-keyshortcuts="/"><button type="button" class="sidebar-search-clear" data-action="clear-sidebar-filter" tabindex="-1" aria-label="Clear filter" data-tip="Clear filter">${icon('close')}</button></div>
    <div class="navigation-frame"><div id="navigation" class="navigation"></div></div>
    <section id="sidebar-bots-panel" class="bots-panel" aria-label="Bots"></section>
    <div id="sidebar-bots" class="sidebar-bots"></div>
    <div class="sidebar-bottom">${button('support', 'Help & support', 'help', 'support-button', 'id="support-button"')}${button('agent-usage', 'Agent usage', 'activity', '', 'id="agent-usage-button"')}<button data-action="settings" title="Settings (${shortcut(',')})" aria-label="Settings">${icon('settings')}</button>${starPanda()}<button data-action="toggle-theme" id="theme-toggle" aria-label="Dark mode" aria-pressed="false"></button></div>
  </aside>
  <main id="main-pane" class="main-pane">
    <header class="workspace-header" data-tauri-drag-region="deep"><div class="header-leading" data-tauri-drag-region>${button('toggle-sidebar', 'Hide sidebar', 'sidebar', 'sidebar-toggle', 'id="sidebar-toggle" aria-controls="workspace-sidebar" aria-expanded="true" aria-keyshortcuts="Meta+B Control+B"')}<span id="view-divider" class="header-divider" aria-hidden="true" hidden></span><div id="breadcrumb" class="breadcrumb" data-tauri-drag-region></div></div><div class="header-actions">${preview ? '<span class="preview-status">Browser preview · sample data</span>' : ''}</div><div id="agents-dock-host"></div><div id="local-monitor-hud-host" class="local-hud-host" hidden></div><div id="action-dock" class="action-dock" role="toolbar" aria-label="Workspace actions" aria-orientation="vertical" data-tauri-drag-region="false"><div class="action-dock-group" data-group="panels">${button('toggle-inspector', 'Toggle inspector', 'panel', 'active', 'id="inspector-toggle" aria-keyshortcuts="Meta+Shift+B Control+Shift+B"', `Toggle inspector (${shortcut('B', true)})`)}${button('toggle-thread-pane', 'Hide thread', 'thread', '', `id="thread-pane-toggle" aria-controls="main-pane" aria-expanded="true" aria-keyshortcuts="${THREAD_PANE_SHORTCUT}"`, threadPaneTip('Hide thread'))}${button('terminal', 'Toggle terminal', 'terminal', '', 'id="terminal-toggle" aria-controls="terminal-drawer" aria-expanded="false" aria-keyshortcuts="Meta+J Control+J"', `Toggle terminal (${shortcut('J')})`)}${button('browser', 'Open browser', 'globe', '', 'id="browser-toggle"')}${button('toggle-files', 'Toggle file explorer', 'folder', '', 'id="files-toggle" aria-controls="inspector" aria-pressed="false"')}${button('toggle-file-editor', 'Toggle editor', 'edit', '', 'id="file-editor-toggle" aria-controls="file-panel" aria-expanded="false" hidden')}${button('moodboards', 'Project moodboards', 'images')}<button type="button" id="agents-toggle" class="agents-toggle" aria-label="Agents" aria-haspopup="dialog" aria-expanded="false" aria-controls="agents-flyout" data-dock-notip hidden>${icon('team')}<b class="dock-badge" aria-hidden="true" hidden></b></button></div><div class="action-dock-group" data-group="actions"><button type="button" class="header-run" id="run-project-button" data-action="run-project" aria-label="Run project" title="Run pandacode-run.sh" hidden>${icon('play')}<span>Run</span></button>${button('deploy', 'Deploy', 'upload', '', 'id="deploy-button" aria-haspopup="dialog"')}${button('task-menu', 'Task actions', 'more', '', 'id="task-menu-trigger" aria-haspopup="dialog" aria-expanded="false"')}</div><div class="action-dock-group" data-group="status"><button type="button" id="update-status" class="update-status" hidden>${icon('refresh')}<span>Restart to update</span></button></div></div><div id="agents-flyout" class="agents-flyout" data-tauri-drag-region="false" hidden><div id="subagents-host" class="subagents-host" hidden></div><div id="lineage-host" class="lineage-host"></div></div></header>
    <div class="work-area"><section id="project-board" class="project-board" aria-label="Project board" hidden></section><section id="github-hub" aria-label="GitHub" hidden></section><section class="conversation-pane"><div id="task-details-heading" class="task-details-heading" hidden></div><aside id="progress-pip" class="progress-pip" aria-label="Visual progress" hidden></aside><aside id="colab-pip" class="colab-pip" aria-label="Google Colab runtimes" hidden></aside><div id="transcript" class="transcript" role="log" aria-label="Conversation" aria-live="off"></div><div id="composer-area" class="composer-area"></div><div id="composer-live" class="sr-only" role="status" aria-live="polite"></div></section></div>
    <div id="terminal-drawer" class="terminal-drawer" hidden><div class="drawer-heading"><span>${icon('terminal')}<span id="terminal-project" class="muted"></span></span><div class="terminal-tabs" role="tablist" aria-label="Terminal tabs"></div><div class="terminal-heading-actions"><button class="icon-button" data-terminal-action="new" aria-label="New terminal" title="New terminal">${icon('plus')}</button><button class="icon-button" data-terminal-action="maximize" aria-label="Maximize terminal" title="Maximize terminal">${icon('maximize')}</button><button class="icon-button" data-terminal-action="minimize" aria-label="Minimize terminal" title="Minimize terminal">${icon('minimize')}</button><button class="icon-button" data-terminal-action="close" aria-label="Close terminal" title="Close terminal" aria-haspopup="dialog">${icon('close')}</button></div></div><div id="terminal-host"></div></div>
  </main>
  <section id="settings-page" aria-label="Settings" hidden></section>
  <aside id="inspector" class="inspector" aria-label="Project inspector"${state.inspector ? '' : ' hidden'}><div class="inspector-strip"><nav class="inspector-tabs" role="tablist" aria-label="Panel views">${INSPECTOR_AVAILABLE.map(view => `<div class="inspector-tab" data-view="${view}" hidden><button class="inspector-tab-button" role="tab" aria-selected="false" tabindex="-1" data-action="${INSPECTOR_ACTIONS[view]}" aria-label="${INSPECTOR_TITLES[view]}" title="${escape(INSPECTOR_TIPS[view] ?? INSPECTOR_TITLES[view])}">${icon(INSPECTOR_ICONS[view])}<span class="inspector-tab-label">${INSPECTOR_TITLES[view]}</span>${view === 'changes' ? '<span id="changes-count" class="inspector-tab-count"></span>' : view === 'design' ? '<span id="design-count" class="inspector-tab-count"></span>' : ''}</button>${button('close-inspector-tab', `Close ${INSPECTOR_TITLES[view]}`, 'close', 'inspector-tab-close', `data-view="${view}" tabindex="-1"`)}</div>`).join('')}${button('inspector-add-tab', 'Open a view', 'plus', 'inspector-tab-add', 'aria-haspopup="dialog"')}</nav><h2 id="inspector-title" class="sr-only">${INSPECTOR_TITLES[inspectorTabs.selected]}</h2><div class="inspector-strip-actions">${button('refresh-inspector', 'Refresh project', 'refresh', '', 'id="inspector-refresh"')}${button('toggle-thread-pane', 'Show thread', 'thread', 'thread-pane-show', `id="thread-pane-show" aria-controls="main-pane" aria-expanded="true" aria-keyshortcuts="${THREAD_PANE_SHORTCUT}" hidden`, threadPaneTip('Show thread'))}${button('toggle-inspector', 'Hide inspector', 'panel', 'inspector-hide')}</div></div><div id="inspector-content" class="inspector-content"></div><section id="browser-panel" class="browser-panel" aria-label="Browser" hidden></section><section id="simulator-panel" class="simulator-panel" aria-label="Simulators" hidden></section><section id="vm-panel" class="vm-panel" aria-label="Virtual machines" hidden></section><section id="design-panel" class="design-panel" aria-label="Design" hidden></section><section id="file-panel" class="file-panel" aria-label="Open files" hidden><div id="file-tabs" class="file-tabs" role="tablist" aria-label="Open files" hidden></div><section id="file-view" class="file-view" role="tabpanel" aria-label="Open file" hidden></section></section></aside>
</div><div id="toast" class="toast" hidden><span class="toast-text" role="status" aria-atomic="false"></span></div><dialog id="dialog"></dialog>`;
mountDesktopBrand($('.brand-name'));
/* Launch typing (src/boot-prompt.ts): the static #boot-prompt field from index.html waits in the composer area while boot
 * reads. The first composer adopts it unless a creation press during boot has reserved it for its own draft. */
let bootPrompt: BootPrompt | undefined;
function mountBootPrompt(): void {
  // Creating the prompt detaches entry.ts's Enter handler and reads the final queued-send flag.
  bootPrompt = createBootPrompt({
    composerArea: () => $('#composer-area'),
    redraw: renderComposer,
    prompt: () => promptField(),
    saveDraft: (sessionId, text) => state.drafts.set(sessionId, text),
    pending: () => pressInFlight?.settled ?? taskCreation,
    submit: () => submitPrompt(false),
    fresh: id => canSendStartupPrompt(taskOf(id), isPendingDraft(id), isRunning(id)),
    booted: () => bootPending,
  });
  if (pressInFlight) bootPrompt.reserve();
}
// Design-system gallery (src/redesign/gallery.ts): browser preview only, with `?ds`.
if (preview && new URLSearchParams(location.search).has('ds')) void import('./redesign/gallery').then(gallery => gallery.mountGallery());
mountAgentsDock(document.querySelector<HTMLElement>('#agents-dock-host')!, { openTask: id => run(openOverlayTask({ sessionId: id })) });
// Local monitor HUD mounts in afterBootPaint so local-models-catalog stays out of the startup graph.
publishSpringEasings();
syncPulses();
mountActionDock($('#action-dock'));
watchErrorDockOverlap($('#transcript'), $('#action-dock'));
const dialogMotion = installDialogMotion(dialogEl());
const terminalPanel = createLazyTerminalPanel($('#terminal-drawer'), $('#terminal-host'), report);
const projectRunner = new ProjectRunner({
  context: () => project() ? workspaceContext() : undefined,
  start: async requestId => {
    const { started, exited, terminalId } = await terminalPanel.runScript(requestId);
    return { started, exited, terminalId: terminalId() ?? undefined };
  },
  reveal: () => { if (!terminalPanel.open) run(terminalPanel.toggle()); },
  navigate: openRunPreview,
  notify, notifyError,
});
let sidebarDragging = false, orderingBusy = false;
/** The open thread stays in the section it was opened from, so its row does not jump from under the click. */
/** False until the first list_projects settles: neither empty state draws before it, so startup never flashes "Choose a project". */
let projectsListed = false;
/** Startup still running: a New task pressed now waits for it, or it would find no projects and boot would then select another thread over it. */
let bootPending: Promise<void> | undefined;
let sectionHold: { id: string; section: HeldSection } | undefined, completedOpen = readOpen(localStorage, COMPLETED_OPEN_KEY);
const collapsedSections = readCollapsed(localStorage, COLLAPSED_SECTIONS_KEY);
const searchFolds = new Set<string>();
function toggleSearchFold(key: string): void { if (!searchFolds.delete(key)) searchFolds.add(key); renderNavigation(); }
/** Settled lists its newest rows first, then pages in more on request. */
const COMPLETED_FIRST = 10, COMPLETED_PAGE = 25;
let completedShown = COMPLETED_FIRST;
let sidebarSort: SidebarSort = readSort(localStorage);
/** "3:45 PM" from "Resets 3:45 PM"; nothing when the harness did not report a reset time. */
function limitReset(until: number | null | undefined, now: number): string {
  return until ? resetLabel(until, now).replace(/^Resets /, '') : '';
}
/** A last run that ended badly: an error, or cut short by a restart. */
const FAILED_STATUS = new Set(['error', 'interrupted']);
/** Threads whose turn finished out of sight (shown unread until opened); read on first draw. */
let unreviewed: Set<string> | undefined;
function saveUnreviewed(): void { try { localStorage.setItem(UNREVIEWED_KEY, JSON.stringify([...unreviewed ?? []])); } catch { /* per-launch only */ } }
bindThreadReordering($('#navigation'), {
  busy: () => orderingBusy,
  dragging: active => { sidebarDragging = active; if (!active) renderNavigation(); },
  reorder: (ids, focus) => run(reorderThreads(ids, focus)),
  menu: (row, point) => run(showSidebarTaskMenu(row, point)),
  folderMenu: (heading, point) => run(showFolderMenu(heading, point)),
});
const { loadGithub, github } = createLazyGithub({
  call, modal, closeModal, notify, notifyError,
  sessions: () => state.sessions,
  project: id => projectOf(id),
  fullDescription: id => fullTaskDescription?.id === id ? fullTaskDescription.value : undefined,
  defaultHarness: () => {
    // Synchronous for github.ts: before the harness list is known (and while the last launch's may not be used yet) say
    // so instead of choosing from an empty or stale list or calling the agents missing.
    const choice = providersForChoiceNow();
    if (!choice) throw new Error('Agent harnesses are still loading. Try again in a moment.');
    const harness = pickHarness(choice);
    if (!harness) throw new Error('Open Settings to check your installed agents.');
    return { provider: harness.id, model: rememberedModel(harness.id) };
  },
  upsert: saved => { upsertSession(saved); pullView.forget(saved.id); },
  changed: () => {
    renderNavigation(); renderHeader();
    // Repository discovery can finish after the prompt is drawn. Dictation restores current guidance on unlock.
    const prompt = promptField();
    if (!prompt || prompt.disabled || prompt.readOnly || prompt.dataset.sessionId !== state.sessionId) return;
    const description = promptDescription();
    if (prompt.getAttribute('aria-description') !== description) prompt.setAttribute('aria-description', description);
  },
  showPull: task => openPullRequest(task.id),
  pullMerged: (task, link, prevState) => { run(maybeAutoSettle(task.id, link, prevState, link.state)); },
}, report);
/* Per-thread token saving: packs ride along with messages as folded guidance. */
const { loadTokenSaver, tokenSaver } = createLazyTokenSaver({
  call, notify, notifyError,
  // pxpipe's eligibility (the saved switch plus the model's support) is decided in the saver.
  sessionModel: sessionId => {
    const s = state.sessions.find(item => item.id === sessionId);
    return s ? { provider: s.provider, model: s.model } : null;
  },
  // Worker models join the same saver eligibility gate as the thread's own model.
  workerModels: sessionId => (teams.get(sessionId)?.workers ?? []).filter(workerActive).map(worker => ({ provider: worker.provider, model: worker.model })),
  contextUsage: sessionId => {
    const s = session();
    return s && s.id === sessionId ? state.streams.get(s.id)?.contextUsage ?? s.contextUsage ?? null : null;
  },
  changed: sessionId => {
    if (sessionId !== state.sessionId) return;
    const current = document.querySelector<HTMLElement>('.composer-saver-button');
    if (current) { current.outerHTML = tokenSaver.button(sessionId); trayStateChanged(); }
  },
}, report);
const { loadCouncil, council } = createLazyCouncil({
  call,
  team: sessionId => teams.get(sessionId) ?? null,
  loaded: sessionId => teams.has(sessionId),
  startTeam: async sessionId => {
    const task = taskOf(sessionId);
    // Redraws the composer once the team is on (placeholder, steer bar), like the Team menu does.
    return Boolean(task) && setTeam(task!, true);
  },
  updated: onArchitect,
  announce: text => announce(text),
  keepFixing: sessionId => councilKeepFixing(sessionId),
  classicSetup: () => classicTeamSetup(),
  openClassicSetup: anchor => run(showArchitectSetup(anchor)),
}, escape, report);
/* Design mode: structured multi-model design workflow — DESIGN.md, tokens, variations, refinement, then code. */
const { loadDesignMode, designMode } = createLazyDesignMode({
  call,
  currentSession: () => state.sessionId,
  team: sessionId => teams.get(sessionId) ?? null,
  loaded: sessionId => teams.has(sessionId),
  startTeam: async sessionId => {
    const task = taskOf(sessionId);
    // Redraws the composer once the team is on (placeholder, steer bar), like the Team menu does.
    return Boolean(task) && setTeam(task!, true);
  },
  updated: onArchitect,
  classicSetup: () => classicTeamSetup(),
  openClassicSetup: (anchor, designMode) => run(showArchitectSetup(anchor, designMode)),
  openStudio: () => design.openTab(),
  openDesignDoc: () => run(openFile('DESIGN.md', 'file')),
  announce: text => announce(text),
}, escape, report);
const searchPanel = createLazySearchPanel({
  call,
  context: () => project() ? workspaceContext() : null,
  open: (path, root) => run(openFile(path, 'file', false, root ? { ...workspaceContext(), root } : workspaceContext())),
}, target => target.isConnected && state.inspectorTab === 'search' && !state.selectedKind, report);
function designDocStamp(doc: DesignDocPayload): string {
  return JSON.stringify({ checkoutId: doc.checkoutId ?? '', modified: doc.designDocModified ?? 0 });
}
function parseDesignDocTabStamp(raw: unknown): { checkoutId: string; modified: number } | null {
  if (typeof raw !== 'string' || !raw) return null;
  if (raw.trimStart().startsWith('{')) {
    try {
      const parsed = JSON.parse(raw) as Record<string, unknown>;
      if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return null;
      if (typeof parsed.checkoutId !== 'string' || !Number.isSafeInteger(parsed.modified) || (parsed.modified as number) < 0) return null;
      return { checkoutId: parsed.checkoutId, modified: parsed.modified as number };
    } catch {
      return null;
    }
  }
  const parts = raw.split('\n');
  if (parts.length !== 2) return null;
  const [checkoutId, revision] = parts;
  if (!checkoutId || !/^[1-9]\d*$/.test(revision)) return null;
  const modified = Number(revision);
  if (!Number.isSafeInteger(modified) || modified <= 0 || String(modified) !== revision) return null;
  return { checkoutId, modified };
}
const { loadSlashCommands, mountSlashCommands } = createLazySlashCommands(report);
const { loadFileMentions, mountFileMentions } = createLazyFileMentions(report);
const { createAgentInput, readAgentImageCheckout } = createLazyAgentInput(report);
const fileTabs = createLazyFileTabs({
  call: async <T>(command: string, args?: Record<string, unknown>) => {
    if (typeof args?.path === 'string'
      && (typeof args.root !== 'string' || isPrimaryRoot(args.root, projectOf(typeof args.projectId === 'string' ? args.projectId : undefined) ?? project()))
      && args.path.replace(/\\/g, '/').replace(/^(?:\.\/+)+/, '').replace(/\/+$/, '') === 'DESIGN.md'
      && (command === 'workspace_file_stamp' || command === 'read_file' || command === 'write_workspace_file')) {
      const { projectId, sessionId } = args;
      const task = typeof sessionId === 'string' ? taskOf(sessionId) : undefined;
      if (!task?.remoteDevice) {
        const route = { projectId, sessionId };
        if (command === 'write_workspace_file') {
          const stamp = parseDesignDocTabStamp(args.stamp);
          if (!stamp) {
            throw new Error('DESIGN.md conflict: it changed since this edit began. Reload before saving.');
          }
          const saved = await call<DesignDocPayload>('design_doc_save', {
            ...route, designDoc: args.content, expectedDesignDocModified: stamp.modified, expectedCheckout: stamp.checkoutId || undefined,
          });
          return designDocStamp(saved) as T;
        }
        const doc = await call<DesignDocPayload>('design_doc_read', route);
        if (!doc.hasDesignDoc) throw new Error('DESIGN.md not found.');
        if (doc.designDocUnverified) throw new Error(doc.designDocWarning ?? 'DESIGN.md could not be verified.');
        const stamp = designDocStamp(doc);
        if (command === 'workspace_file_stamp') return stamp as T;
        const parsedStamp = parseDesignDocTabStamp(args.stamp);
        if (!parsedStamp || parsedStamp.checkoutId !== (doc.checkoutId ?? '') || parsedStamp.modified !== (doc.designDocModified ?? 0)) {
          throw new Error('DESIGN.md changed while opening it. Reopen the file to load its latest version.');
        }
        return (doc.designDoc ?? '') as T;
      }
    }
    if (command !== 'workspace_image' || typeof args?.sessionId !== 'string') return call<T>(command, args);
    const rootArg = typeof args.root === 'string' && args.root ? args.root : undefined;
    const expectedCheckout = rootArg
      ? await call<string>('workspace_checkout_id', { projectId: args.projectId, sessionId: args.sessionId, root: rootArg })
      : await readAgentImageCheckout(args.sessionId, typeof args.projectId === 'string' ? args.projectId : undefined);
    return call<T>(command, { ...args, expectedCheckout });
  },
  canAttach: context => Boolean(state.sessionId) && (context.sessionId === state.sessionId || (!context.sessionId && isPendingDraft(state.sessionId))),
  attach: (path, root) => attachFile(path, root),
  rootLabel: (root, context) => {
    const p = projectOf(context.projectId);
    if (!p?.additionalFolders?.length) return undefined;
    const roots = projectRoots(p);
    if (!root) return roots.find(r => r.isPrimary)?.alias;
    const key = workspaceRootKey(root);
    return roots.find(r => workspaceRootKey(r.key) === key)?.alias;
  },
  preview: (path, context) => previewFile(path, context),
  notify: text => notify(text),
  report: error => report(error),
  selection: async request => {
    const task = session();
    if (!task || isPendingDraft(task.id) || task.projectId !== request.context.projectId || request.context.sessionId && request.context.sessionId !== task.id) throw new Error('Open this file in its project task before asking the model.');
    if (task.archived || taskStage(task) === 'completed') throw new Error('Reopen this task before asking the model.');
    const fence = '`'.repeat([...request.text.matchAll(/`+/g)].reduce((length, match) => Math.max(length, match[0].length + 1), 3));
    const instruction = request.action === 'fix' ? 'Fix the selected code in this file. Keep the change focused and verify the fix.' : 'Answer the question about this selected code. Do not change files.';
    const question = request.question || (request.action === 'fix' ? 'Fix any problems in this selection.' : 'Explain what this code does.');
    const text = `${question}\n\nFile context: ${request.path}\nSelected lines: ${request.startLine}–${request.endLine}\n${instruction}${request.unsaved ? '\nSource: unsaved editor buffer; use the selected text below.' : ''}\n${fence}\n${request.text}\n${fence}`;
    await addQueueEntry(task.id, text);
    renderComposer(); void run(dispatchQueue(task.id)); notify('Selection request added to this task');
  },
  focusConversation: () => document.querySelector<HTMLElement>('#prompt')?.focus(),
  changed: () => {
    // Every redraw of the tabs (an open file reloaded from disk included) is a change the poll keeps up with.
    syncFilePoll(); noteFilePollChange();
    // An open text tab mounts the editor, which needs the diff engine.
    if (fileTabs.count) preloadDiffsAfterPaint();
    const toggle = $('#file-editor-toggle'); toggle.hidden = !fileTabs.count;
    toggle.classList.toggle('active', fileTabs.visible); toggle.setAttribute('aria-expanded', String(fileTabs.visible));
  },
}, report);
const fileExplorer = createFileExplorer({
  call,
  menu: ({ anchor, ...options }) => run(showChoices(anchor, options)),
  modal, closeModal,
  open: async (path, context) => {
    if (context.projectId !== state.projectId) {
      const switching = selectProject(context.projectId), request = overlayOpenRequest;
      await switching;
      if (request !== overlayOpenRequest) return;
    }
    await openFile(path, 'file', false, context, /\.(html?|svg)$/i.test(path));
  },
  changed: (context, path, next) => {
    fileTabs.remap(context, path, next);
    const activeSession = isPendingDraft(state.sessionId) ? '' : state.sessionId;
    if (context.projectId !== state.projectId || (context.sessionId ?? '') !== activeSession) return;
    const prefix = context.root ? `${context.root}\0` : '';
    const full = prefix + path;
    for (const folder of [...state.openFolders]) if (folder === full || folder.startsWith(full + '/')) {
      state.openFolders.delete(folder); if (next) state.openFolders.add(prefix + next + folder.slice(full.length));
    }
    state.folderFiles.clear();
  },
  created: (context, parent) => { if (parent && context.projectId === state.projectId && (context.sessionId ?? '') === (isPendingDraft(state.sessionId) ? '' : state.sessionId)) state.openFolders.add(context.root ? `${context.root}\0${parent}` : parent); },
  removeRoot: async (context, rootPath) => { await removeWorkspaceFolder(context.projectId, rootPath).catch(report); },
  hasChanges: (context, path) => fileTabs.hasChanges(context, path),
  refresh: async () => { fileTabs.reload(); return refreshExplorerFiles(); },
  busy: () => Boolean(state.sessionId) && isRunning(state.sessionId),
  notify, report,
});
document.querySelector<HTMLElement>('#inspector-content')!.addEventListener('contextmenu', event => {
  const anchor = (event.target as Element).closest('.file-row')?.querySelector<HTMLElement>('button[data-path]');
  if (!anchor) return;
  event.preventDefault();
  const root = anchor.dataset.root || undefined;
  const ctx = root ? { ...workspaceContext(), root } : workspaceContext();
  fileExplorer.menu(anchor, ctx, anchor.dataset.path!, anchor.hasAttribute('aria-expanded'), { x: event.clientX, y: event.clientY }, anchor.dataset.rootRemovable === 'true' ? root : undefined);
});
document.querySelector<HTMLElement>('#inspector-content')!.addEventListener('keydown', event => {
  const anchor = (event.target as Element).closest<HTMLElement>('.file-row>button:first-child[data-path]');
  if (!anchor || isImeKey(event)) return;
  const root = anchor.dataset.root || undefined;
  const ctx = root ? { ...workspaceContext(), root } : workspaceContext();
  const path = anchor.dataset.path!, directory = anchor.hasAttribute('aria-expanded');
  if (event.key === 'F10' && event.shiftKey || event.key === 'ContextMenu') {
    event.preventDefault(); fileExplorer.menu(anchor, ctx, path, directory, undefined, anchor.dataset.rootRemovable === 'true' ? root : undefined); return;
  }
  if ((event.key === 'F2' || event.key === 'Delete') && path) {
    event.preventDefault(); fileExplorer.edit(ctx, event.key === 'F2' ? 'rename' : 'delete', path, directory); return;
  }
  if (!['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
  event.preventDefault(); event.stopPropagation();
  const rows = [...document.querySelectorAll<HTMLButtonElement>('#inspector-content .file-row>button:first-child')], index = rows.indexOf(anchor as HTMLButtonElement);
  if (directory && (event.key === 'ArrowRight' && anchor.getAttribute('aria-expanded') === 'false' || event.key === 'ArrowLeft' && anchor.getAttribute('aria-expanded') === 'true')) { anchor.click(); return; }
  const parent = path.split('/').slice(0, -1).join('/');
  const next = event.key === 'Home' ? rows[0] : event.key === 'End' ? rows.at(-1) : event.key === 'ArrowLeft' ? rows.find(row => row.dataset.path === parent && (row.dataset.root || undefined) === root) : rows[index + (event.key === 'ArrowUp' ? -1 : 1)];
  next?.focus();
});
const pullView = createLazyPullView({
  call,
  openUrl: url => openExternalUrl(url),
  unlink: async task => {
    const saved = await call<Session>('set_task_link', { sessionId: task.id, kind: 'pull', link: null });
    upsertSession(saved); pullView.forget(task.id);
    if (state.inspectorTab === 'pull' && task.id === state.sessionId) state.inspectorTab = 'changes';
    renderNavigation(); renderHeader(); renderInspector();
    notify(`Pull request #${task.pullRequest?.number ?? ''} unlinked`);
  },
  merged: saved => {
    // The merge just completed inside PandaCode; the previous link state is the one on the board now.
    const prevState = state.sessions.find(s => s.id === saved.id)?.pullRequest?.state ?? null;
    upsertSession(saved); renderNavigation(); renderHeader();
    if (saved.pullRequest) run(maybeAutoSettle(saved.id, saved.pullRequest, prevState, saved.pullRequest.state));
  },
  notify, notifyError,
}, report);
function upsertSession(saved: Session): void { const index = state.sessions.findIndex(s => s.id === saved.id); if (index < 0) state.sessions.unshift(saved); else state.sessions[index] = saved; state.drafts.reclaim(saved.id); }
/** Show a task's linked pull request in the inspector. */
async function openPullRequest(sessionId: string): Promise<void> {
  if (sessionId !== state.sessionId) await selectSession(sessionId);
  if (!session()?.pullRequest) return;
  openInspectorTab('pull');
}
/** After a turn, link the pull request the agent opened, if there is one. */
async function detectPullRequest(sessionId: string): Promise<void> {
  const task = taskOf(sessionId);
  if (!task || !githubEnabled() || !github.connected(task.projectId)) return;
  try {
    const saved = await call<Session | null>('github_detect_pull_request', { sessionId, attended: true });
    if (!saved?.pullRequest) return;
    upsertSession(saved); pullView.forget(sessionId);
    renderNavigation(); renderHeader(); renderInspector();
    notify(`Linked pull request #${saved.pullRequest.number}${sessionId === state.sessionId ? '' : ` to ${saved.title}`}`);
  } catch { /* Detection is best effort; the branch menu can link it by hand. */ }
}
// These dialogs report completion separately from the click that issued the IPC.
// Associate each result with its own request, even if the dialog was reopened.
const dialogOpens = new WeakMap<object, number>();
async function callForDialogOpen<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (command !== 'create_worktree' && command !== 'import_conversations') return call<T>(command, args);
  const request = beginOpen(), content = dialogEl().firstElementChild;
  try {
    const result = await call<T>(command, args);
    // A dialog closed or replaced meanwhile opens nothing. Otherwise afterCreate or onImported ends the turn.
    if (content?.isConnected && dialogEl().open && result && typeof result === 'object') dialogOpens.set(result, request);
    else refuseOpen(request);
    return result;
  } catch (error) { refuseOpen(request); throw error; }
}
const { loadWorktrees, worktrees } = createLazyWorktrees(loadGithub, {
  call: callForDialogOpen, modal, closeModal, notify, notifyError, showChoices,
  session, project,
  git: () => state.repoStatuses.find(r => r.isPrimary)?.git ?? state.git,
  gitError: () => state.repoStatuses.find(r => r.isPrimary)?.error ?? state.gitError,
  draft: () => promptField()?.value ?? '',
  attachable: () => newTaskView(),
  computer: (task, fresh) => computerControl(task, fresh, remoteTargets, remoteChoice, cloudTargets, remoteChoiceName) + botTaskControl(task, fresh),
  running: () => isRunning(),
  afterAttach: async (saved, live) => {
    const index = state.sessions.findIndex(s => s.id === saved.id); if (index >= 0) state.sessions[index] = saved;
    if (live) closeModal();
    if (saved.id === state.sessionId) {
      clearWorkspaceInspector(); render();
      retagDesignOwners();
      design.refresh();
      refreshBoardEmbeds(undefined, saved.projectId);
      void design.syncThreadTab();
      terminalPanel.minimize(); await refreshInspector(); renderHeader();
      if (live) promptField()?.focus();
    } else {
      renderNavigation();
      retagDesignOwners();
      const open = state.sharedChannelId ? undefined : session();
      const savedPath = saved.worktreePath || projectOf(saved.projectId)?.path || '';
      const openPath = open?.worktreePath || (open ? projectOf(open.projectId)?.path || '' : '');
      if (open && savedPath && openPath === savedPath) {
        design.refresh();
        void design.syncThreadTab();
      }
      refreshBoardEmbeds(undefined, saved.projectId);
    }
  },
  beforeBranchSwitch: () => {
    design.discardPendingWrites();
  },
  branchChanged: async (projectId?: string) => {
    design.discardPendingWrites();
    retagDesignOwners();
    design.refresh();
    const targetProject = projectId || state.projectId;
    if (targetProject) refreshBoardEmbeds(undefined, targetProject);
    if (state.projectId && state.projectId !== targetProject) refreshBoardEmbeds(undefined, state.projectId);
    void design.syncThreadTab();
    await refreshInspector();
    renderHeader();
  },
  afterRemove: task => {
    retagDesignOwners();
    design.refresh();
    refreshBoardEmbeds(undefined, task.projectId);
    void design.syncThreadTab();
  },
  afterCreate: async (created, live, current) => {
    state.sessions.unshift(created); renderNavigation();
    const request = dialogOpens.get(created);
    // Only a dialog that is still open may close and navigate; a canceled one leaves the user where they are.
    if (live) closeModal();
    if (request === undefined) return;
    if (live && current) await openOrHold(request, () => { state.query = ''; return selectSession(created.id, true, undefined, 'pick'); });
    endOpen(request);
  },
  settle: async task => { await changeTaskStage(task, 'completed', false); },
  extraItems: task => github.menuItems(task),
  onExtra: (id, task) => github.onMenu(id, task),
}, report);
window.addEventListener('pandacode-github-change', () => { renderComposer(); renderHeader(); renderInspector(); });
// Computer use turned on or off: the prompt's hint names apps only while `@` offers them.
window.addEventListener(APPS_AVAILABLE_EVENT, () => document.querySelector('#prompt')?.setAttribute('aria-description', promptDescription()));
/** Running Mac apps are offered only for tasks that run on this Mac. */
function localTask(task: Session): boolean { return !task.cloud && !task.remoteDevice; }
window.addEventListener('focus', () => void github.refreshLinks(state.projectId));
const QUEUE_PROMPT_DESCRIPTION = 'Enter to queue for when the agent finishes.';
/** The prompt's aria-description, shared by the composer render and dictation's restore, so the bot-steering and
 * GitHub-mention wording is the same everywhere. */
function promptDescription(): string {
  const running = isRunning(), task = session(), bot = running ? botForThread() : undefined;
  let enter = 'Enter to send.';
  if (running) {
    enter = task && !teams.get(task.id) ? steerHints(task).description : QUEUE_PROMPT_DESCRIPTION;
  }
  if (bot) {
    const steer = bot.whileWorking === 'steer';
    enter = `Enter to ${steer ? 'steer current work' : 'queue for after it finishes'}. `
      + `Command Enter to ${steer ? 'queue for after it finishes' : 'steer now'}.`;
  }
  const references = task && github.connected(task.projectId) ? ', issue, or pull request' : '';
  const apps = task && localTask(task) && appsAvailable() ? ', or a running app' : '';
  return `${enter} Shift Enter for a new line. Type @ to mention a project file${references}${apps}.`;
}
const COPY_LINK_FAILED = 'Couldn’t copy the link; open Settings → Connections → Remote access → Web access instead.';
/** Starts the shared clipboard write from the initiating gesture and keeps this action's feedback. */
function copyInGesture(text: string | Promise<string | null>, done: string, failed: string): void {
  void copyToClipboard(typeof text === 'string' ? text : text.then(value => { if (!value) throw new Error('No link to copy.'); return value; }))
    .then(() => notify(done), error => { console.warn('Copying failed:', error); notifyError(`${failed}: ${error instanceof Error ? error.message : String(error)}`); });
}
/** `pandacode --port` reached this open app: say where, warn off loopback, and offer the session link. The event
 *  carries no token (it is redacted), so the live status is read before the toast shows, ready for a gesture copy. */
async function webServerCliStarted(event: unknown): Promise<void> {
  // Loaded on demand: the helpers live with the Settings section, outside the startup bundle.
  const { formatHost, isLoopbackHost, reachableDisplayUrl, reachableSessionUrl } = await import('./web-server-settings');
  const status = (event && typeof event === 'object' ? event : {}) as { url?: unknown; tokenUrl?: unknown; host?: unknown };
  const url = typeof event === 'string' ? event : typeof status.url === 'string' ? status.url : '';
  const host = typeof status.host === 'string' ? status.host : '';
  const shown = url ? reachableDisplayUrl(url, location.origin, webMode) : '';
  const where = shown ? `Web access listening on ${shown}` : 'Web access started';
  const exposed = Boolean(host) && !isLoopbackHost(host);
  const text = exposed ? `${where} — plain HTTP on ${formatHost(host)}: traffic and access token are unencrypted unless on a private Tailscale/WireGuard network. Prefer 127.0.0.1 with an SSH tunnel.` : where;
  const fetchLink = async (): Promise<string | null> => {
    const link = typeof status.tokenUrl === 'string' && status.tokenUrl ? status.tokenUrl
      : (await call<{ tokenUrl?: string | null }>('web_server_status')).tokenUrl;
    return link ? reachableSessionUrl(link, location.origin, webMode) : null;
  };
  const sessionUrl = await fetchLink().catch(error => { console.warn('Could not read the web access status:', error); return null; });
  const actions: ToastAction[] = [
    { label: 'Copy link', run: () => copyInGesture(sessionUrl ?? fetchLink(), 'Session link copied', COPY_LINK_FAILED) },
    { label: 'Open', run: () => {
      (async () => {
        const link = sessionUrl ?? await fetchLink();
        if (!link) { notifyError('Web access is not running.'); return; }
        await openExternalUrl(link);
      })().catch(error => notifyError(errorText(error)));
    } },
  ];
  // Off loopback the session token travels unencrypted: the toast carries the warning mark and is not a passing notice.
  notify(text, actions, exposed ? { tone: 'warn', important: true } : {});
}
const { loadVoiceDictation, voiceDictation } = createLazyVoiceDictation({
  webMode, call, isImeKey, report,
  options: voiceCall => ({
    call: voiceCall, subscribe: callback => webMode ? Promise.resolve(() => {}) : subscribe('voice-event', callback),
    thread: () => state.sharedChannelId ? null : session()?.id ?? null,
    threadTitle: id => taskOf(id)?.title || 'New task',
    showThread: id => run(selectSession(id)),
    settings: () => run(showVoiceSettings()), isImeKey, announce, describePrompt: promptDescription,
    enter: element => {
      if (document.documentElement.hasAttribute('data-ready')) {
        materializeIn(element, { scale: 1, y: 0, spring: { response: 0.18 } });
      }
    },
    leave: element => materializeOut(element, { scale: 1, y: 0 }),
  }),
});

function insertAttachmentFallback(text: string): boolean {
  const prompt = promptField();
  if (!prompt || prompt.disabled || prompt.dataset.sessionId !== state.sessionId) return false;
  // Names go after the draft, never at the caret, so they cannot split a sentence the user is writing; the caret and
  // selection stay where the user left them (a caret at the end moves past the names).
  const before = prompt.value, end = before.length, atEnd = prompt.selectionStart === end && prompt.selectionEnd === end;
  prompt.setRangeText((before && !/\s$/.test(before) ? (text.includes('\n') ? '\n' : ' ') : '') + text, end, end, atEnd ? 'end' : 'preserve');
  prompt.dispatchEvent(new Event('input', { bubbles: true }));
  prompt.focus();
  return true;
}
const attachments = mountPromptAttachments({
  taskId: () => state.sessionId,
  blocked: taskId => {
    if (pendingDrafts.retryDrafts.has(taskId)) return null;
    const task = taskOf(taskId);
    if (!task) return 'Start a task before attaching anything.';
    if (taskStage(task) === 'completed') return 'Reopen this settled task before attaching anything.';
    return null;
  },
  otherImages: taskId => (state.browserAttachments.get(taskId) ?? []).filter(item => item.kind === 'screenshot').length,
  // Grok Build's ACP agent advertises no image input; say so before a send fails.
  imagesUnsupported: taskId => {
    const task = taskOf(taskId);
    const provider = task?.provider ?? pendingDrafts.retryDrafts.get(taskId)?.provider;
    if (provider === 'grok') return 'Grok Build does not accept images yet. Describe them, or attach documents and folders instead.';
    if (provider === 'zcode') {
      if (!task) return 'ZCode does not accept images yet. Describe them, or attach documents and folders instead.';
      if (!zcodeModelAcceptsImages(task)) {
        return 'This ZCode model does not accept images. Pick an image-capable model such as GLM-5.3-Flash, or describe them and attach documents and folders instead.';
      }
    }
    return null;
  },
  notify: message => notify(message),
  report: error => report(error),
  insertText: (taskId, text, captured) => {
    const waiting = draftWaitingSends.get(taskId);
    if (!waiting) return taskId === state.sessionId && insertAttachmentFallback(text);
    // Names from imports Enter awaited go out with that send; an import started after Enter belongs to the next draft.
    (captured ? waiting.fallbacks : waiting.later).push(text);
    return true;
  },
  pasteText: (taskId, text) => {
    const prompt = promptField();
    if (taskId !== state.sessionId || !prompt || prompt.disabled || prompt.dataset.sessionId !== taskId) return false;
    // At the caret, replacing any selection, with the edit on the undo stack like a real paste.
    prompt.focus();
    if (!document.execCommand('insertText', false, text)) {
      prompt.setRangeText(text, prompt.selectionStart, prompt.selectionEnd, 'end');
      prompt.dispatchEvent(new Event('input', { bubbles: true }));
    }
    return true;
  },
  rerender: taskId => { if (taskId === state.sessionId) renderAttachmentBar(); },
  // Every change to a thread's prompt attachments is written with its draft, so a restart brings them back.
  changed: taskId => {
    if (deletedSessions.has(taskId)) return;
    state.drafts.setAttachments(taskId, attachments.list(taskId));
  },
  menu: (anchor, items, onSelect) => showChoices(anchor, { title: 'Attach', width: 340, actions: true, items: [...items, { id: 'recipes', label: 'Workflow recipes…', description: 'Queue saved steps', icon: 'play' }, { id: 'wake', label: 'Schedule a wake-up…', description: 'Wake this thread later', icon: 'clock' }], onSelect: id => {
    closeChoiceMenu();
    run(id === 'recipes' || id === 'wake' ? openAttachmentAction(id, anchor) : onSelect(id));
  } }),
  projectFiles: () => openInspectorTab('files'),
  sketch: (taskId, existing) => run(openSketch(taskId, existing)),
});
async function openAttachmentAction(action: 'recipes' | 'wake', anchor: HTMLElement): Promise<void> {
  const id = state.sessionId, generation = state.generation + Number(isPendingDraft(id));
  if (!await awaitHydratedDraft(id) || state.generation !== generation) return;
  const s = session(); if (!s) return;
  if (action === 'wake') {
    openWakeComposer(liveAnchor(anchor) ?? document.querySelector<HTMLElement>('#composer [data-action="attach"]') ?? $('#composer-area'), s.id);
    return;
  }
  await openRecipes(s, generation);
}
async function openRecipes(s: Session, generation: number): Promise<void> {
  const { mountRecipes } = await import('./recipes');
  if (state.sessionId !== s.id || state.generation !== generation) return;
  modal('Workflow recipes', '<div id="recipes-body"></div>', 'recipes-dialog');
  mountRecipes($('#recipes-body'), {
    call, projectId: s.projectId, provider: s.provider,
    slashCommands: async () => (await call<{ commands: { name: string }[] }>('list_slash_commands', { attended: true, sessionId: s.id })).commands.map(c => c.name),
    enqueue: async text => { await addQueueEntry(s.id, text); },
    done: () => { closeModal(); if (s.id === state.sessionId) renderComposer(); void run(dispatchQueue(s.id)); },
  });
}
async function openSketch(taskId: string, existing?: PromptImage): Promise<void> {
  const draft = pendingDrafts.handoff()?.id === taskId ? pendingDrafts.handoff() : undefined;
  const { showSketch } = await import('./sketch');
  const sketchTaskId = () => draft?.created ?? taskId;
  const task = state.sessions.find(s => s.id === sketchTaskId());
  if (!task) throw new Error('Select the task again to sketch a mockup.');
  showSketch({
    taskId: task.id, existing, modal, close: closeModal,
    attach: async (dataUrl, name, sketchId, replace) => {
      const image = await attachments.addImage(sketchTaskId(), { dataUrl, name, origin: 'sketch', sketchId, replace });
      notify(replace ? 'Mockup updated' : 'Mockup attached');
      return image;
    },
  });
}
let activeCommandView: { dispose(): void } | undefined;
const { loadCommandCenter, goalBanner } = createLazyCommandCenter({
  open: () => { const task = session(); if (task) openGoal(task); },
  pause: async () => { const task = session(); if (task) await updateGoal(task, { action: 'pause' }); },
  resume: async () => { const task = session(); if (task) await updateGoal(task, { action: 'resume' }); },
}, () => $('#composer-area'), report);
function commandDialog(): HTMLDialogElement { disposeSettingsViews(); activeCommandView?.dispose(); activeCommandView = undefined; return dialogEl(); }
async function updateGoal(task: Session, request: GoalAction): Promise<GoalState | null> {
  // The goal dialog, the banner and /goal are the person at this Mac; native treats a missing flag as unattended.
  const goal = await call<GoalState | null>('task_goal', { sessionId: task.id, request, attended: true });
  // Native goal events are authoritative and may be newer than this request's acknowledgment.
  if (task.id === state.sessionId) goalBanner.update(task.goalState ?? null);
  // A newly created goal has an initiating user message; keep streamed text intact.
  const current = await call<Session>('get_task', { sessionId: task.id });
  Object.assign(task, current, { goalState: task.goalState });
  if (task.id === state.sessionId && request.action === 'set') {
    const page = await latestMessagePage(task.id);
    if (task.id === state.sessionId) { setMessagePage(page); renderTranscript(); renderComposer(); }
  }
  scheduleNavigation(); return goal;
}
function openGoal(task: Session, initialObjective?: string): void {
  void loadCommandCenter().then(({ showGoalDialog }) => {
    activeCommandView = showGoalDialog(commandDialog(), {
      taskId: task.id, initialObjective,
      load: () => call('task_goal', { sessionId: task.id, request: { action: 'get' } }),
      execute: request => updateGoal(task, request),
    });
  }).catch(report);
}
function openCommandPanel(task: Session, kind: string, argumentsText = ''): void {
  if (kind === 'usage' && argumentsText && !['daily', 'weekly', 'cumulative'].includes(argumentsText)) throw new Error('Use /usage, /usage daily, /usage weekly, or /usage cumulative.');
  const titles: Record<string, string> = { usage: 'Codex usage', hooks: 'Lifecycle hooks', preferences: 'Codex preferences', imports: 'Import agent setup', conversations: 'Resume a Codex task', plugins: 'Installed plugins', jobs: 'Background commands' };
  const load = (cursor?: string) => kind === 'jobs'
    ? call<CommandPanel>('codex_jobs', { sessionId: task.id })
    : call<CommandPanel>('codex_command', { attended: true, sessionId: task.id, request: { action: kind, ...(kind === 'conversations' ? { cursor: cursor ?? null, search: argumentsText || null } : {}) } });
  void loadCommandCenter().then(({ showCommandCenter }) => { activeCommandView = showCommandCenter(commandDialog(), { title: titles[kind] ?? kind, initialSearch: kind === 'conversations' ? argumentsText : undefined, initialSection: kind === 'usage' && argumentsText === 'daily' ? 'daily' : undefined, load, execute: async (action, payload) => {
    if (action === 'set_preferences') {
      for (const [id, value] of Object.entries(payload.values as Record<string, unknown>)) await call('codex_command', { attended: true, sessionId: task.id, request: { action: 'setPreference', id, value } });
      slashPicker?.refresh(); return load();
    }
    if (action === 'import') { const result = await call<CommandPanel>('codex_command', { attended: true, sessionId: task.id, request: { action: 'importSelected', ids: payload.ids } }); slashPicker?.refresh(); return result; }
    if (action === 'stop') { await call('codex_jobs', { sessionId: task.id, stopId: payload.id }); return load(); }
    if (action === 'resume' || action === 'fork') {
      return takeTurn(async request => {
        const adopted = await call<Session>('fork_codex_task', { attended: true, sessionId: task.id, remoteId: payload.id });
        if (!state.sessions.some(s => s.id === adopted.id)) state.sessions.unshift(adopted);
        const latest = request === overlayOpenRequest;
        if (latest && state.sessionId !== task.id) { scheduleNavigation(); return; }
        if (latest) closeModal();
        if (!await openOrHold(request, () => selectSession(adopted.id, true, undefined, 'pick'))) scheduleNavigation();
      });
    }
  } }); }).catch(report);
}
async function openHarnessConsole(task: Session, command?: string): Promise<void> {
  if (isRunning(task.id)) throw new Error('Stop this task before opening its harness console.');
  if (task.id !== state.sessionId) return;
  const owner = project();
  terminalPanel.select(workspaceContext(task), owner ? projectTitle(owner) : task.title);
  await terminalPanel.add({ provider: task.provider, command });
}
/** Sign in beside Retry (a failed turn's Sign in): opens this task's terminal and runs the harness's login
 * command in it — a shell command (`muse login`), not a harness-console slash command, so it goes to a plain
 * terminal in the task's project, not to `openHarnessConsole`. The command comes from the native allowlist
 * (providers/failure.rs `login_command`) and is passed on as it is. A Muse sign-in runs `muse login` directly
 * with the task's effective executable, provider environment and named connection. */
async function signInHarness(sessionId: string, command: string): Promise<void> {
  if (!command) return;
  const task = state.sessions.find(item => item.id === sessionId);
  if (!task) return;
  if (task.remoteDevice) throw new Error('Resume this task from the computer that runs it.');
  if (isRunning(task.id)) throw new Error('Stop this task before signing in.');
  const owner = project();
  terminalPanel.select(workspaceContext(task), owner ? projectTitle(owner) : task.title);
  await terminalPanel.runCommand(command, task.provider === 'muse' ? 'muse' : undefined);
  notify(`Signing in: ${command}`);
}
async function instruction(task: Session, text: string): Promise<void> {
  if (task.id === state.sessionId) {
    const prompt = promptField();
    // A recording owns the locked draft: leave it untouched and say how to send.
    if (!prompt || !voiceDictation.prepareSubmit()) return;
    // If the user leaves before it goes out (Council still turning on), the text stays as this thread's draft.
    prompt.value = text; state.drafts.set(task.id, text); await send();
  // Another thread is open: the text waits as this one's draft, beside its attachments, until the user sends it.
  } else if (!deletedSessions.has(task.id)) restoreComposerDraft(task, text);
}
async function exportTask(task: Session, name?: string): Promise<void> {
  // One default name for the save dialog and the browser download: the task title, made safe for a file name.
  const fileName = name || `${task.title.replace(/[^a-z0-9 -]/gi, '').trim().slice(0, 80) || 'task'}.md`;
  // Only the desktop saves through a native dialog; browsers download the Markdown.
  if (nativeDesktop) {
    const path = await (await import('@tauri-apps/plugin-dialog')).save({ title: 'Export task', defaultPath: fileName, filters: [{ name: 'Markdown', extensions: ['md'] }] });
    if (path) { await call('save_task_export', { sessionId: task.id, path }); notify('Task exported'); }
    return;
  }
  const text = await call<string>('export_task', { sessionId: task.id });
  const url = URL.createObjectURL(new Blob([text], { type: 'text/markdown;charset=utf-8' }));
  const link = document.createElement('a'); link.href = url; link.download = fileName; link.click(); setTimeout(() => URL.revokeObjectURL(url), 1000);
}
/** A fix thread carries a readable bundle, not an unbounded log; Save .md keeps the whole thing. */
const DEBUG_BUNDLE_LIMIT = 40000;
const DEBUG_FIX_PREAMBLE = 'This thread is a fix for a problem in an earlier session. The debug bundle from that session is below. Reproduce the problem, find the root cause, and fix it. Ask me if you need more context or the full logs.';
/** The debug bundle for this session: a redacted report of what happened, plus a fix thread seeded with it. */
async function exportDebugBundle(task: Session, anchor?: HTMLElement): Promise<void> {
  // The task export's safe, short name, prefixed so debug bundles stand apart in a folder.
  const fileName = `debug-${task.title.replace(/[^a-z0-9 -]/gi, '').trim().slice(0, 60) || 'task'}.md`;
  // Closing the dialog returns focus to the row or dock button that opened it, not to a closed menu.
  if (anchor?.isConnected) anchor.focus({ preventScroll: true });
  // The fix thread can live anywhere the user works: remembered choice, then the 'pandacode' project, then this task's own.
  const projects = userProjects();
  const rememberedProject = projects.find(project => project.id === localStorage.getItem('pandacode.debugFixProject'));
  const fixProject = rememberedProject ?? projects.find(project => project.name.toLowerCase() === 'pandacode') ?? projects.find(project => project.id === task.projectId) ?? projects[0];
  const projectPicker = projects.length ? `<label class="field-label" for="debug-fix-project">Start thread in</label><select id="debug-fix-project">${projects.map(project => `<option value="${escape(project.id)}" ${project.id === fixProject.id ? 'selected' : ''}>${escape(projectTitle(project))}</option>`).join('')}</select><div class="debug-export-options"><label><input type="checkbox" id="debug-fix-remember" ${rememberedProject ? 'checked' : ''}> Use this project for future fix threads</label></div>` : '';
  const dialog = modal('Export debug session', `<p class="dialog-description">Save this session’s debug bundle as Markdown, or start a fix thread with the bundle already in the composer.</p><label class="field-label" for="debug-note">What went wrong? (optional)</label><textarea id="debug-note" rows="4" placeholder="Describe the problem and any steps that reproduce it."></textarea><div class="debug-export-options"><label><input type="checkbox" id="debug-include-output" checked> Include tool call output</label><label><input type="checkbox" id="debug-include-changes" checked> Include changed files</label></div>${projectPicker}<div class="dialog-footer"><button type="button" class="secondary-button" id="debug-save">${icon('download')}Save .md</button><button type="button" class="primary-button" id="debug-start-fix">Start fix thread</button></div>`);
  const note = dialog.querySelector<HTMLTextAreaElement>('#debug-note')!;
  const includeOutput = dialog.querySelector<HTMLInputElement>('#debug-include-output')!;
  const includeChanges = dialog.querySelector<HTMLInputElement>('#debug-include-changes')!;
  const save = dialog.querySelector<HTMLButtonElement>('#debug-save')!;
  const start = dialog.querySelector<HTMLButtonElement>('#debug-start-fix')!;
  const fixProjectSelect = dialog.querySelector<HTMLSelectElement>('#debug-fix-project');
  const rememberProject = dialog.querySelector<HTMLInputElement>('#debug-fix-remember');
  // Both actions read the fields when clicked; trimming the note keeps an untouched box empty.
  const request = () => ({ sessionId: task.id, note: note.value.trim(), includeOutput: includeOutput.checked, includeChanges: includeChanges.checked });
  // One in-flight action at a time: a second click must not save twice or start two fix threads.
  const runAction = async (work: () => Promise<void>): Promise<void> => {
    if (save.disabled) return;
    save.disabled = start.disabled = true;
    try { await work(); } catch (error) { report(error); }
    finally { if (save.isConnected) save.disabled = start.disabled = false; }
  };
  save.addEventListener('click', () => runAction(async () => {
    if (nativeDesktop) {
      const path = await (await import('@tauri-apps/plugin-dialog')).save({ title: 'Export debug session', defaultPath: fileName, filters: [{ name: 'Markdown', extensions: ['md'] }] });
      if (path) { await call<void>('save_debug_bundle', { ...request(), path }); notify('Debug bundle saved'); }
      return;
    }
    const text = await call<string>('export_debug_bundle', request());
    const url = URL.createObjectURL(new Blob([text], { type: 'text/markdown;charset=utf-8' }));
    const link = document.createElement('a'); link.href = url; link.download = fileName; link.click(); setTimeout(() => URL.revokeObjectURL(url), 1000);
  }));
  start.addEventListener('click', () => runAction(() => takeTurn(async opening => {
    const text = await call<string>('export_debug_bundle', request());
    const projectId = fixProjectSelect?.value ?? task.projectId;
    if (rememberProject) { try { if (rememberProject.checked) localStorage.setItem('pandacode.debugFixProject', projectId); else localStorage.removeItem('pandacode.debugFixProject'); } catch { /* Storage unavailable: this thread still starts in the chosen project; the choice just is not remembered. */ } }
    const created = await call<Session>('create_session', { projectId, provider: task.provider, model: task.model, mode: task.mode, draft: true });
    const bundle = text.length > DEBUG_BUNDLE_LIMIT ? text.slice(0, DEBUG_BUNDLE_LIMIT) + '\n\n[Bundle truncated — use Save .md for the full log.]' : text;
    const draft = `${DEBUG_FIX_PREAMBLE}\n\n${bundle}`;
    upsertSession(created);
    state.drafts.set(created.id, draft);
    if (opening === overlayOpenRequest) closeModal();
    const opened = await openOrHold(opening, async () => {
      await selectSession(created.id, true, undefined, 'pick');
      const prompt = document.querySelector<HTMLTextAreaElement>('#prompt');
      if (prompt?.dataset.sessionId === created.id) { prompt.value = draft; resizePrompt(); }
      notify('Fix thread started');
    });
    if (!opened) renderNavigation();
  })));
}

const disposeMessageActions = bindMessageActions($('#transcript'), {
  content: (sessionId, key) => {
    if (sessionId !== state.sessionId) return undefined;
    const live = state.streams.get(sessionId) ?? finishingStreams.get(sessionId)?.stream;
    if (key === 'live') return live?.text;
    if (key.startsWith('commentary:')) {
      const content = live?.tools.find(tool => tool.key === key.slice(11))?.content;
      return typeof content === 'string' ? content : undefined;
    }
    const saved = state.messages.find(message => String(message.id) === key);
    return saved && saved.id > 0 && ['user', 'assistant'].includes(saved.role)
      ? call<string>('get_message_content', { sessionId, messageId: saved.id }) : saved?.content;
  }, onFork: (sessionId, messageId) => forkAtMessage(sessionId, messageId), onEdit: editAtMessage, report,
});
installPointerDrag();
const transcriptScroller = $('#transcript');
// The transcript restores its own anchors. Native anchoring can otherwise move the prompt as the saved card grows.
transcriptScroller.style.overflowAnchor = 'none';
transcriptTailSpacer(transcriptScroller);
onTranscriptClearanceChange(transcriptScroller, clearance => retargetTailEase(clearance));
transcriptScroller.tabIndex = 0;
/* Following the latest output is an intent, not a measurement. Growing content and a resizing
 * composer never clear it: only the reader scrolling up or opening a fold does, and reaching
 * the bottom sets it again. The observer re-pins before paint, so nothing jumps for a frame. */
let stickToBottom = true, lastTranscriptTop = 0, lastPlacedTop = 0, resumeFollow = true;
function resetTranscriptFollow(): void {
  stickToBottom = resumeFollow = true;
  lastTranscriptTop = lastPlacedTop = 0;
}
/** What may have laid the transcript out otherwise since lastTranscriptTop was recorded: its scroll extent then, and
 * whether one of the known layout tasks (the composer fitting its prompt, the inspector redrawing, a pin right after a
 * thread opens) ran since (`layoutClamp`, markLayoutClamp). Work in one task can lay the page out while the transcript is
 * momentarily shorter of room, and WebKit clamps a follower's scroll to that layout; its scroll event, after the layout
 * came back, is not the reader moving (decideScrollTransition's `layoutChanged`). Content growing (streaming) never
 * counts, and nothing does while the reader is scrolling: a broad watch of the pane once took real upward scrolls for
 * clamps and snapped them back to the bottom. */
type ScrollExtent = { height: number; client: number; width: number };
let lastTranscriptExtent: ScrollExtent = { height: 0, client: 0, width: 0 }, layoutClampFrame: number | undefined;
const transcriptExtent = (): ScrollExtent => ({ height: transcriptScroller.scrollHeight, client: transcriptScroller.clientHeight, width: transcriptScroller.clientWidth });
/** A known transient layout task is about to run while following: a scroll up arriving before the next frame is its clamp. */
function markLayoutClamp(): void {
  // Scroll events dispatch in the frame's rendering steps, before its animation frame callbacks: this clears after them.
  if (stickToBottom) layoutClampFrame ??= requestAnimationFrame(clearLayoutClamp);
}
function clearLayoutClamp(): void { if (layoutClampFrame !== undefined) cancelAnimationFrame(layoutClampFrame); layoutClampFrame = undefined; }
/** Records where the transcript is and its extent; called right after a write or read of scrollTop, so layout is clean. */
function noteTranscriptTop(top = transcriptScroller.scrollTop): void {
  lastTranscriptTop = lastPlacedTop = top; lastTranscriptExtent = transcriptExtent();
  // The rail's next update takes this offset rather than reading it in its frame (an eased step writes before it runs).
  scrollIndicator?.noteScrollTop(top);
}
/** Eased scrolls of our own (the scroll indicator's jumps): each step it writes is recorded, so the scroll handler
 * never reads one as the reader moving. */
const smoothScroller = createSmoothScroller(transcriptScroller, { onStep: top => noteTranscriptTop(top) });
/** The reader is scrolling right now (wheel, touch, scrollbar, keys): no trim and no pin may move rows under them. It
 * lasts while the reader holds a pointer on the scroller, and while the scroll keeps moving (momentum coasting renews it
 * on every scroll event); it ends USER_SCROLL_IDLE_MS after the last movement, or at `scrollend`. */
const USER_SCROLL_IDLE_MS = 140;
let userScrolling = false, userScrollTimer = 0, pointerDownOnScroller = false;
/** The reader scrolled while the window was resizing: the anchor captured when the resize began is stale. */
let scrolledDuringResize = false;
function noteUserScroll(): void {
  userScrolling = true;
  scrolledDuringResize = true;
  clearLayoutClamp();
  scheduleUserScrollEnd();
}
function scheduleUserScrollEnd(): void {
  clearTimeout(userScrollTimer);
  userScrollTimer = window.setTimeout(endUserScroll, USER_SCROLL_IDLE_MS);
}
function endUserScroll(): void {
  clearTimeout(userScrollTimer); userScrollTimer = 0;
  // A pointer still held on the scroller (a scrollbar drag paused, a finger resting) is still the reader's gesture.
  if (!userScrolling || pointerDownOnScroller) return;
  userScrolling = false;
  // A step up formatted mid-gesture draws now, without cutting the momentum short; deferred above-viewport reveals flush too.
  transcriptView.flushFarRows();
  transcriptView.flushPendingStep();
  // The trim a scroll to the end held back runs once the reader stops there.
  if (transcriptGap() <= 2) transcriptView.scheduleTrim();
}
/** The reader moved in this thread since it opened (or since their last send): a page landing late never pins them. */
let readerScrolledSinceOpen = false;
/** A scroll indicator jump drawing its turn (transcript-view.ts revealTurn). */
let jumpAbort: AbortController | undefined;
/** The left-side thread scroll indicator, mounted once the transcript view is. */
let scrollIndicator: ThreadScrollIndicator | undefined;
function cancelFollow(): void { cancelAnimationFrame(followFrame); followFrame = 0; }
function cancelSmoothJump(): void { jumpAbort?.abort(); jumpAbort = undefined; smoothScroller.cancel(); }
const transcriptGap = (): number => transcriptScroller.scrollHeight - transcriptScroller.scrollTop - transcriptScroller.clientHeight;
const readingTranscriptTool = (): boolean => Boolean(document.activeElement?.closest('.tool-activity, .turn-activity, .turn-changes, .agent-input'));
/** Clear the floating header when a fold brings an off-screen card back into view. */
const readingLine = (): number => transcriptScroller.getBoundingClientRect().top + (parseFloat(getComputedStyle(transcriptScroller).scrollPaddingTop) || 0);
/** The live card shrinking (a result card or the trace folding) would clamp the scroll and slide everything above it down:
 * the height it gave up becomes blank room under it, which new content grows back into. Only while the card's top is in
 * view: a card taller than the window moves down until its top arrives, or the fold would leave the window empty. */
let liveCardSeen: { card: Element; height: number } | undefined;
function keepTopOnShrink(): void {
  const card = document.querySelector('#stream-region .turn-card.is-live'), before = liveCardSeen;
  if (!card) { liveCardSeen = undefined; return; }
  const box = card.getBoundingClientRect();
  liveCardSeen = { card, height: box.height };
  const shrink = before?.card === card ? before.height - box.height : 0;
  if (shrink <= 0 || userScrolling || isTailBridging()) return;
  // At the end, the scroll has already lost what the card gave up (a clamp or scroll anchoring, in layout, before this runs).
  const end = transcriptScroller.scrollHeight - transcriptScroller.clientHeight, top = transcriptScroller.scrollTop;
  if (top < end - 1) return;
  // Use the last placement, which survives clamp events, and one whole-pixel target for both writes.
  const aim = Math.floor(Math.min(lastPlacedTop, top + Math.ceil(shrink), top + box.top - readingLine()));
  if (aim > end) placeTailRoom(tailRoom + aim - end, aim);
}
function followTranscript(): void {
  // An eased jump of our own is under way: pinning now would fight it.
  if (smoothScroller.isActive()) return;
  if (!stickToBottom) {
    liveCardSeen = undefined;
    // Room below the window can go without clamping the reader or moving their line.
    if (tailRoom && !isTailBridging() && transcriptGap() >= tailRoom) setTailRoom(0);
    clampTailRoom();
    return;
  }
  const typing = typingRecently();
  if (typing) liveCardSeen = undefined;
  else keepTopOnShrink();
  if (readingTranscriptTool()) { if (transcriptGap() > 2) stickToBottom = false; return; }
  if (isTailBridging() && !tailEaseFollows()) return;
  absorbTailRoom();
  clampTailRoom();
  const gap = transcriptGap();
  // A trace step or composer row can land with new text. Large changes use the same spring as an unfolding trace.
  if (!typing && gap > 2 && gap < FOLLOW_EASE_LIMIT && (state.streams.has(state.sessionId) || finishingStreams.has(state.sessionId)) && (gap > FOLLOW_MAX_LAG || followFrame || traceUnfolding()) && !prefersReducedMotion()) {
    if (!followFrame) { followVelocity = 0; followStill = 0; followAt = performance.now(); followFrame = requestAnimationFrame(easeFollow); }
    // The spring steps before layout; this runs after it (the observer), so the frame's own growth is held to the cap too.
    if (gap > FOLLOW_MAX_LAG) { transcriptScroller.scrollTop += gap - FOLLOW_MAX_LAG; noteTranscriptTop(); }
    return;
  }
  cancelFollow();
  transcriptScroller.scrollTop = transcriptScroller.scrollHeight;
  noteTranscriptTop();
}
/** A result card's height animation (trace-motion.ts `expand`) is running in the live trace. */
const traceUnfolding = (): boolean => Boolean(document.querySelector('#stream-region .live-tools')?.getAnimations({ subtree: true })
  .some(animation => animation.playState === 'running' && ((animation.effect as KeyframeEffect | null)?.target as Element | null)?.matches?.('.tool-activity-body')));
/** The follow is a critically damped spring on the distance to the bottom (time-based, FOLLOW_RESPONSE s), so it
 * eases in, tracks a growing card without stepping and lands without overshoot. */
const FOLLOW_RESPONSE = 0.1, FOLLOW_EASE_LIMIT = 480, FOLLOW_MAX_LAG = 24;
let followFrame = 0, followVelocity = 0, followAt = 0, followStill = 0, followFrom = 0;
function easeFollow(now: number): void {
  followFrame = 0;
  const gap = transcriptGap();
  if (!stickToBottom || gap <= 0.5) return;
  if (gap >= FOLLOW_EASE_LIMIT || prefersReducedMotion()) { stickTranscript(); return; }
  const dt = Math.min(0.05, Math.max(0, (now - followAt) / 1000)), omega = 2 * Math.PI / FOLLOW_RESPONSE, decay = Math.exp(-omega * dt);
  followAt = now;
  // Position relative to the target is -gap; the closed-form critically damped step. The bottom never runs more than
  // FOLLOW_MAX_LAG ahead of the follow (a result card unfolding), so the spring only shapes the start and the end.
  const y = -gap, base = followVelocity + omega * y, next = Math.max(-FOLLOW_MAX_LAG, (y + base * dt) * decay);
  followVelocity = (followVelocity - omega * base * dt) * decay;
  const before = followFrom = transcriptScroller.scrollTop;
  transcriptScroller.scrollTop = before + next - y;
  noteTranscriptTop();
  // Compare this attempted step, not the previous post-write position: normal motion must not count as a stall.
  followStill = dt > 0 && lastTranscriptTop === before ? followStill + 1 : 0;
  if (followStill >= 2 && gap <= 4) { stickTranscript(); return; }
  followFrame = requestAnimationFrame(easeFollow);
}
/** Blank room under the last card after the handoff (handOffCard, foldInPlace) or a Show less: the card's top stays where it
 * was, and the room is given back only as new content grows into it (the reply, the next send) or the reader scrolls
 * up, so nothing above it moves and nothing moves on its own after a run. */
let tailRoom = 0, tailSession = '';
const { isActive: tailEaseActive, isBridging: isTailBridging, follows: tailEaseFollows, stopTailEase, growTailRoom, retargetTailEase } = createTailEase({
  scroller: transcriptScroller, sessionId: () => state.sessionId, tailSession: () => tailSession, setTailRoom,
  // The spacer has reached its calculated height. Pin a follower before a transient gap can consume that room.
  followTranscript: () => stickToBottom && !readingTranscriptTool() ? stickTranscript() : followTranscript(),
});
function setTailRoom(px: number): void {
  const next = Math.max(0, Math.round(px));
  if (next === 0 && tailEaseActive() && tailSession !== state.sessionId) stopTailEase();
  // Only the spacer's height changes, without a transition or inherited styles invalidating every row.
  // An unchanged value is never written again (the follow absorbs room on every streamed growth).
  if (next === tailRoom) return;
  tailRoom = next;
  setTranscriptRoom(transcriptScroller, 'tail', tailRoom);
}
/** Make room before restoring the scroll, so WebKit can reach the held position. */
function placeTailRoom(room: number, top: number): void {
  tailSession = state.sessionId;
  setTailRoom(room);
  transcriptScroller.scrollTop = top;
  noteTranscriptTop();
}
function absorbTailRoom(): void {
  if (!tailRoom || isTailBridging()) return;
  const gap = transcriptGap();
  if (gap > 0.5) setTailRoom(tailRoom - gap);
}
/** Room never outlasts its card: once the room stops easing, the end of the thread keeps the last card's bottom at least
 * min(its height, half the window) below the reading line, so the window never sits in blank room with the reply above
 * it (with reduced motion every fold and handoff lands at once, and cards loading late used to leave such a window). */
function clampTailRoom(): void {
  if (!tailRoom || isTailBridging()) return;
  const card = [...transcriptScroller.querySelectorAll<HTMLElement>('[data-turn-card], #stream-region .turn-card')].at(-1);
  if (!card) return;
  const box = card.getBoundingClientRect(), frame = transcriptScroller.getBoundingClientRect(), client = transcriptScroller.clientHeight;
  const reading = Math.max(0, readingLine() - frame.top), below = transcriptScroller.scrollHeight - tailRoom - (transcriptScroller.scrollTop + box.bottom - frame.top);
  const most = Math.max(0, client - reading - Math.min(box.height, (client - reading) / 2) - Math.max(0, below));
  if (tailRoom > most + 0.5) setTailRoom(most);
}
function stickTranscript(): void {
  stickToBottom = true;
  // On WebKit the frame right after a thread opens can still lay out once at a shorter extent and clamp the pin.
  markLayoutClamp();
  transcriptScroller.scrollTop = transcriptScroller.scrollHeight;
  noteTranscriptTop();
}
// Rows changing size move turns across the reading line with no scroll event where the engine does not anchor the scroll
// (WebKit, here): the rail's current tick is worked out again after the follow, once per delivery. The rail measures here,
// where the rows are already laid out and after the follow's own scroll write; its animation frame only moves the tick.
// Measured in that frame instead, its scrollTop read came before the frame's style and forced it on every keystroke
// and streamed token.
// The follow runs here, once per delivery however many rows report, typing or not: the observer is delivered after the
// frame's layout, so its reads (scrollHeight, the live card's box) are of a page already laid out, and its one scroll
// write lands in the frame being drawn. Deferred to the next animation frame (as it once was while the reader typed),
// the same reads came before that frame's style and layout and forced them on every keystroke.
// Not pinned and holding no blank room, a growth needs nothing from the follow (it would only reset the live card).
const transcriptResize = new ResizeObserver(() => {
  if (stickToBottom || tailRoom) followTranscript(); else liveCardSeen = undefined;
  scrollIndicator?.syncScrollAfterLayout();
});
followTranscriptBottom(transcriptScroller, () => stickToBottom && !readingTranscriptTool());
// Anchor restores from anywhere (a Markdown paint, a reply's clamp) are recorded before their scroll event arrives, so
// the scroll handler never reads one as the reader moving.
onAnchorRestore(transcriptScroller, top => { noteTranscriptTop(top); scrollIndicator?.syncScroll(); });
/** The transcript and its rows under the observer: only rows that come or go change it, so a mutation never makes every
 * row report (and the follow run) again. */
const observedNodes = new Set<Element>();
// The tail spacer is left out: only the follow resizes it (absorbing room as content grows), inside this observer's own
// delivery, and observing it would report that write back as a loop (WebKit's "ResizeObserver loop" error).
function observeTranscriptNode(node: Element): void { if (!observedNodes.has(node) && !node.classList.contains('transcript-tail-spacer')) { observedNodes.add(node); transcriptResize.observe(node); } }
new MutationObserver(records => {
  for (const { removedNodes, addedNodes } of records) {
    for (const node of [...removedNodes, ...addedNodes]) {
      if (!(node instanceof Element)) continue;
      if (node.parentNode === transcriptScroller) observeTranscriptNode(node);
      else if (observedNodes.delete(node)) transcriptResize.unobserve(node);
    }
  }
}).observe(transcriptScroller, { childList: true });
transcriptResize.observe(transcriptScroller);
for (const node of transcriptScroller.children) observeTranscriptNode(node);
// Images agents viewed (tool rows, cards, the live header) all come from `tool_image`: only paths the thread's tool
// records name, absolute (/tmp screenshots included) or relative to the task's checkout. Network paths never load.
// Rows and cards ask for a downscaled copy (`maxEdge`); only the viewer asks for the whole image.
const toolImageLoader: ToolImageLoader = (sessionId, path, maxEdge) => isNetworkPath(path)
  ? Promise.reject(new Error(NETWORK_PATH_ERROR))
  : call<string>('tool_image', maxEdge ? { sessionId, path, maxEdge } : { sessionId, path });
// Stamp each thumbnail in the mutation microtask so held rows keep the session that rendered them after a switch.
let toolImageFrame = 0;
function hydrateTranscriptImages(): void {
  bindToolImages(transcriptScroller, state.sessionId ?? '');
  if (toolImageFrame) return;
  toolImageFrame = requestAnimationFrame(() => {
    toolImageFrame = 0;
    if (state.sessionId) hydrateToolImages(transcriptScroller, state.sessionId, toolImageLoader);
  });
}
new MutationObserver(hydrateTranscriptImages).observe(transcriptScroller, { childList: true, subtree: true });
hydrateTranscriptImages();

function openTranscriptImage(event: Event): void {
  const button = (event.target as Element | null)?.closest?.<HTMLElement>('[data-tool-image]');
  if (!button || !transcriptScroller.contains(button)) return;
  // Cancel the surrounding <details> toggle before loading the viewer.
  event.preventDefault();
  event.stopPropagation();
  const sessionId = state.sessionId ?? '';
  run(import('./tool-image-viewer').then(({ openToolImage }) => {
    if (transcriptScroller.contains(button)) openToolImage(button, { sessionId, load: toolImageLoader, scope: transcriptScroller });
  }));
}
transcriptScroller.addEventListener('click', openTranscriptImage, true);
transcriptScroller.addEventListener('keydown', event => {
  if ((event.key === 'Enter' || event.key === ' ') && !isImeKey(event)) openTranscriptImage(event);
}, true);
/** The reader left the bottom (or asked to go elsewhere): the follow and any jump of ours stop, even at the very top. */
const releaseTranscript = (): void => {
  stickToBottom = false; resumeFollow = false; readerScrolledSinceOpen = true; scrolledDuringResize = true;
  clearLayoutClamp(); cancelFollow(); cancelSmoothJump();
};
// Composer mutations do not imply a resize; the transcript ResizeObserver handles actual size changes before paint.
// What is skipped is NAMED here rather than inferred: the transcript's own subtree, the composer, and the progress pip with
// everything inside it. The pip floats over the conversation — #progress-pip is position:absolute in the relatively
// positioned pane — so no write inside it can move the flow it covers: place() re-sets --pp-top/--pp-bottom/--pp-room from
// the pane's resize observer, a drag writes translate, and progress-pip.ts writes a frame's width and height and the stage's
// aspect-ratio while a snapshot animates. A record inside the pip is skipped whatever its type, childList included; a real
// size change to the transcript is the ResizeObserver's business above.
// This replaces a getComputedStyle(target).position === 'absolute' | 'fixed' test. That test inferred the skip set from
// runtime style: every attribute write in the pane paid a style resolution to ask whether its target happened to be out of
// flow at that moment, so what was skipped could not be read off the source, changed with a class swap on the target, and
// missed the pip's own descendants because it judged the record's target alone. A named list cannot drift that way.
const composerArea = $('#composer-area');
const progressPipHost = $('#progress-pip');
// The Colab pip (#colab-pip) floats the same way: absolute in the pane, and its clock rewrites text every second.
const colabPipHost = $('#colab-pip');
// So does the shell its last surface fades out in (.cp-ghost), a sibling of the pip, coming and going.
const isColabGhost = (node: Node): boolean => node instanceof Element && Boolean(node.closest('.cp-ghost'));
const onlyColabGhosts = (record: MutationRecord): boolean => record.type === 'childList'
  && record.addedNodes.length + record.removedNodes.length > 0 && [...record.addedNodes, ...record.removedNodes].every(isColabGhost);
// The scroll indicator and its preview float over the pane too (position:absolute), and its ticks change on every scroll.
const floatsOverTranscript = (target: Node): boolean => progressPipHost.contains(target) || colabPipHost.contains(target) || isColabGhost(target)
  || Boolean(scrollIndicator?.element.contains(target)) || Boolean(scrollIndicator?.previewElement.contains(target));
const rePinsTranscript = (record: MutationRecord): boolean => {
  const target = record.target;
  return !transcriptScroller.contains(target) && !composerArea.contains(target) && !floatsOverTranscript(target) && !onlyColabGhosts(record);
};
/** One repin per frame for a follower, however many writes land in it: a pin per microtask would read layout each time. */
let mutationFollowFrame = 0;
new MutationObserver(records => {
  if (!records.some(rePinsTranscript)) return;
  if (!stickToBottom) { followTranscript(); return; }
  if (!mutationFollowFrame) mutationFollowFrame = requestAnimationFrame(() => { mutationFollowFrame = 0; followTranscript(); });
})
  .observe($('.conversation-pane'), { childList: true, subtree: true, attributes: true, attributeFilter: ['style', 'class', 'data-state', 'hidden'] });
/* The reader's gesture asks for history on every wheel and scroll event (dozens a second). Asked at most once a frame,
 * at the frame's start, so a step's layout reads (scrollTop, the window's rows) never force a layout inside the
 * gesture's own handlers, where they cost a dropped frame early in the scroll. */
let olderFrame = 0;
function loadOlderSoon(): void {
  olderFrame ||= requestAnimationFrame(() => { olderFrame = 0; void loadOlderMessages(); });
}
transcriptScroller.addEventListener('scroll', () => {
  const top = transcriptScroller.scrollTop, programmatic = smoothScroller.isActive();
  // Momentum coasting keeps the reader's gesture alive; a pin of ours (recorded at once, so no movement) does not.
  if (userScrolling && !programmatic && Math.abs(top - lastTranscriptTop) >= 0.5) scheduleUserScrollEnd();
  const extent = transcriptExtent(), last = lastTranscriptExtent;
  const scrollEnd = Math.max(0, extent.height - extent.client);
  // A trim waits for the reader to stop (and for our own jumps to land): rows going mid-gesture would move under them.
  if (!programmatic && !userScrolling && top >= scrollEnd - 2) transcriptView.scheduleTrim();
  // Scrolling up gives back the blank room a fold or handoff left under the last card: only the part now below the
  // window goes, so nothing on screen moves and the scroll follows the wheel; the reader has left the bottom (a later
  // scroll back down to the end pins again). A clamp (the old top past the end, or the scroll still at the end after a
  // pixel's shrink) is not the reader moving.
  if (!programmatic && top < lastTranscriptTop - 0.5 && tailRoom && !isTailBridging() && lastTranscriptTop <= scrollEnd + 1 && top < scrollEnd - 1) {
    absorbTailRoom(); stickToBottom = resumeFollow = false; readerScrolledSinceOpen = true; cancelFollow();
    noteTranscriptTop();
  } else {
    // A known layout task, a resized box or a smaller extent can clamp a follower before this event arrives.
    const layoutChanged = !userScrolling && (layoutClampFrame !== undefined || extent.client !== last.client || extent.width !== last.width || extent.height < last.height);
    const next = decideScrollTransition({ top, lastTop: lastTranscriptTop, scrollHeight: extent.height, clientHeight: extent.client, stickToBottom, resumeFollow, programmatic, layoutChanged, userScrolling });
    stickToBottom = next.stickToBottom; resumeFollow = next.resumeFollow; lastTranscriptTop = next.nextLastTop; lastTranscriptExtent = extent;
    if (next.action === 'repin') followTranscript();
    else {
      if (!layoutChanged) lastPlacedTop = lastTranscriptTop;
      if (next.action === 'release') { readerScrolledSinceOpen = true; cancelFollow(); }
    }
  }
  // A pin is not the reader asking for history, and neither is a jump of ours drawing its turn.
  if (!stickToBottom && !programmatic && !jumpAbort) loadOlderSoon();
}, { passive: true });
transcriptScroller.addEventListener('click', event => {
  const target = event.target as Element;
  // Before the fold opens, so it opens at its full height.
  const tool = target.closest('details[data-tool-key] > summary')?.parentElement;
  if (tool && !(tool as HTMLDetailsElement).open) fillToolBody(tool as HTMLDetailsElement);
  const holdFold = stickToBottom && target.closest('summary');
  if (target.closest('summary, .turn-card-more, .team-progress-toggle')) stickToBottom = false;
  if (target.closest('.turn-card-more, .team-progress-toggle')) resumeFollow = false;
  // A manual fold still gives its lost height back once, without re-arming continuous following.
  if (holdFold) queueMicrotask(keepTopOnShrink);
}, true);
// Any other way a tool comes open (a restore, a script) still gets its body.
transcriptScroller.addEventListener('toggle', event => { const tool = event.target as HTMLDetailsElement; if (tool.open && tool.matches('details[data-tool-key]')) fillToolBody(tool); }, true);
// A page consisting mostly of folded tools may be shorter than the viewport.
// Let upward wheel/keyboard intent fetch its history even without a scroll event.
/** When the last upward wheel came, and the downward travel since: shouldWheelRestick tells settling from intent. */
let lastUpwardWheelAt = 0, downWheelAccum = 0;
transcriptScroller.addEventListener('wheel', event => {
  // A wheel a code block or tool output can still take is theirs: the thread neither releases nor fetches.
  if (!event.deltaY || canNestedScrollerConsume(event.target, transcriptScroller, event.deltaY)) return;
  noteUserScroll(); cancelSmoothJump();
  const now = performance.now();
  if (event.deltaY < 0) { lastUpwardWheelAt = now; downWheelAccum = 0; releaseTranscript(); loadOlderSoon(); return; }
  // A trackpad settling after an upward swipe, or the elastic bounce at the end, is not the reader heading back down.
  const wheel = shouldWheelRestick({ deltaY: event.deltaY, now, lastUpwardWheelAt, downAccum: downWheelAccum, gap: transcriptGap(), stickToBottom });
  downWheelAccum = wheel.nextDownAccum;
  if (wheel.deliberate) resumeFollow = true;
  if (wheel.restick) stickToBottom = true;
}, { passive: true });
transcriptScroller.addEventListener('touchstart', () => { noteUserScroll(); cancelSmoothJump(); cancelFollow(); }, { passive: true });
transcriptScroller.addEventListener('touchmove', () => { noteUserScroll(); cancelSmoothJump(); }, { passive: true });
// The scrollbar (or a touch): dragging back down to the end follows again; dragging up releases first (decideScrollTransition).
transcriptScroller.addEventListener('pointerdown', event => {
  if (event.pointerType !== 'touch' && event.target !== transcriptScroller) return;
  pointerDownOnScroller = true; noteUserScroll(); cancelSmoothJump(); resumeFollow = true;
}, { passive: true });
// The gesture ends once the pointer lets go and the scroll it started comes to rest.
const pointerReleased = (): void => { if (pointerDownOnScroller) { pointerDownOnScroller = false; if (userScrolling) scheduleUserScrollEnd(); } };
addEventListener('pointerup', pointerReleased, { passive: true });
addEventListener('pointercancel', pointerReleased, { passive: true });
// Momentum finished: the gesture is over at once, rather than after the idle timer.
if ('onscrollend' in window) transcriptScroller.addEventListener('scrollend', () => { if (userScrolling && !pointerDownOnScroller) endUserScroll(); }, { passive: true });
transcriptScroller.addEventListener('keydown', event => {
  if (event.target !== transcriptScroller) return;
  if (['ArrowUp', 'PageUp', 'Home'].includes(event.key) || (event.key === ' ' && event.shiftKey)) { noteUserScroll(); releaseTranscript(); void loadOlderMessages(); }
  else if (['ArrowDown', 'PageDown', 'End', ' '].includes(event.key)) { noteUserScroll(); cancelSmoothJump(); resumeFollow = true; if (!stickToBottom && transcriptGap() <= 2) stickToBottom = true; }
});
/* While the window's size changes, transcript rows off screen skip layout and paint (styles.css):
 * in a long thread they are most of each step's cost. A reader scrolled up gets their row back
 * when it settles, since those rows only reach their new heights then. */
const WINDOW_SETTLE_MS = 150;
let windowSize = `${innerWidth}x${innerHeight}`, windowSettle = 0, restoreWindowReader: (() => void) | undefined, windowReaderTask = '';
addEventListener('resize', () => {
  const size = `${innerWidth}x${innerHeight}`;
  if (size === windowSize) return; // Layout notifications (sidebar, UI size) dispatch resize too.
  windowSize = size;
  if (!windowSettle) {
    transcriptScroller.toggleAttribute('data-window-resizing', true);
    scrolledDuringResize = false;
    restoreWindowReader = stickToBottom ? undefined : captureTranscriptAnchor(transcriptScroller);
    windowReaderTask = state.sessionId;
  }
  clearTimeout(windowSettle);
  windowSettle = window.setTimeout(() => {
    windowSettle = 0;
    transcriptScroller.removeAttribute('data-window-resizing');
    if (windowReaderTask === state.sessionId) {
      // A reader scrolled up gets their row back, unless they scrolled during the resize: the anchor taken when it began
      // is stale then, and replaying it would pull them back. Only a follower pins.
      if (!stickToBottom) { if (!scrolledDuringResize) restoreWindowReader?.(); }
      else followTranscript();
      noteTranscriptTop();
    }
    restoreWindowReader = undefined;
  }, WINDOW_SETTLE_MS);
});
const { loadBotThread, botThread } = createLazyBotThread();
const { loadSubagents, subagents } = createLazySubagents([$('#subagents-host'), 'subagents-panel', sessionId => ({ projectId: state.projectId, sessionId })], report);
const jevActivity = new JevActivity();
$('#transcript').before(jevActivity.host);
mountAgents($('#agents-toggle') as HTMLButtonElement, $('#agents-flyout'), () => architectView ? [architectView, subagents, lineageSource] : [subagents, lineageSource]);
// The thread is a window: the wallpaper (when the Wallpapers switch is on) or the sky shows inside the main pane.
const wallpapers = mountWallpapers($('.workspace'), $('.main-pane'));
// Streaming and inactive-window surfaces need their page signals even before the sky mounts.
watchPageState();
const skyStreamCount = (): number => state.streams.size;
const showSky = () => !softwareRenderer && !solidSurfacesEnabled() && !wallpapers.preferences.enabled;
const sky = lazySky(({ mountSky }) => mountSky($('.main-pane'), $('.workspace'), {
  wanted: showSky,
  fixedMinutes: preview ? parseSkyTime(new URLSearchParams(location.search).get('sky')) : null,
  expose: preview,
  pinnedScene: preview ? new URLSearchParams(location.search).get('scene') : null,
  // Every live stream counts, even one whose sidebar section is collapsed (no running indicator to see).
  streams: skyStreamCount,
}));
/** With `streams` given the skies no longer watch the sidebar, so a crowd thinning below two wakes them from here. */
let skyCrowded = false;
function syncSkyCrowd(count: number): void {
  const crowded = count >= CROWD_STREAMS;
  const thinned = skyCrowded && !crowded;
  skyCrowded = crowded;
  if (thinned) { sky.refresh(); tiles.refreshScenes(); }
}
function setLiveStream(id: string, live?: Stream): void {
  if (live) state.streams.set(id, live);
  else if (!state.streams.delete(id)) return;
  const count = state.streams.size;
  setPageStreamCount(count);
  syncSkyCrowd(count);
}
const skyTime = preview ? parseSkyTime(new URLSearchParams(location.search).get('sky')) : null;
/** Threads tiled beside the open one (src/thread-tiles.ts); `tilePages` holds what the read-only views show. */
const tilePages = new Map<string, MessagePage>();
/** Longest a run this window did not start waits for its page before its live card paints anyway (loadWakeExchange). */
const WAKE_LOAD_HOLD_MS = 300;
/** Open threads whose new run is holding its live card back. */
const wakeHolds = new Map<string, { timer: number; expires: number; show: () => void }>();
function clearWakeHold(id: string): void {
  const hold = wakeHolds.get(id);
  if (!hold) return;
  clearTimeout(hold.timer);
  wakeHolds.delete(id);
}
const tiles = mountThreadTiles({
  area: $('.work-area'), pane: $('.conversation-pane'), workspace: $('.workspace'),
  title: id => taskOf(id)?.title || 'New task',
  signal: id => { const s = taskOf(id); if (!s) return { status: '', label: '', word: '' }; const { status, statusLabel, word } = taskSignal(s, Date.now()); return { status, label: statusLabel, word }; },
  exists: id => state.sessions.some(s => s.id === id) && !deletedSessions.has(id),
  running: id => isRunning(id),
  open: (id, scrollTop) => openFromTile(id, scrollTop),
  focusPrompt: () => promptField()?.focus(),
  draw: (id, rows, scroller) => drawTile(id, rows, scroller),
  more: (id, rows, scroller) => tileWindows.showMore(id, rows, scroller),
  scene: (tile, id) => { const scene = lazySky(({ mountSky }) => mountSky(tile, $('.workspace'), { wanted: showSky, fixedMinutes: skyTime, tileRoot: $('.work-area'), streams: skyStreamCount })); scene.setThread(id); void scene.ready().catch(skyFailed); return scene; },
  notify,
});
wallpapers.subscribe(() => tiles.refreshScenes());
showThreadScene = id => { noteDiffThread(id); sky.setThread(id); tiles.sync(id); };
showThreadScene(session()?.draft ? null : session()?.id ?? null);
wallpapers.subscribe(() => sky.refresh());
// The accent follows the scene on screen; a VS Code theme keeps its own colors.
// With Wallpapers off the scene is the sky, and the scene accent is its calm blue.
const syncPaletteWallpaper = () => {
  // Portaled glass shares the wallpaper's ink even outside the workspace.
  document.documentElement.toggleAttribute('data-workspace-wallpaper', Boolean(wallpapers.currentId));
  palette.setWallpaper(wallpapers.enabled ? wallpapers.currentId : SKY_SCENE);
};
wallpapers.subscribe(syncPaletteWallpaper); syncPaletteWallpaper();
window.addEventListener('pandacode-theme-change', () => palette.refresh());
// A switch or an add/restore/uninstall changes what the / menu may offer: forget the catalog this
// composer loaded and read it again. Soft, so a switch never starts a harness.
window.addEventListener(SKILLS_CHANGED_EVENT, () => slashPicker?.refresh(true));
const disposeSidebarResizing = initializeSidebarResizing($('.workspace'), $('.sidebar'));
const disposeInspectorResizing = initializeSidebarResizing($('.workspace'), $('#inspector'), true);
const disposeUiSizing = initializeUiSizing();
window.addEventListener('pagehide', () => {
  document.documentElement.removeAttribute('data-workspace-wallpaper');
  disposeSidebarResizing(); disposeInspectorResizing(); disposeUiSizing(); disposeMessageActions();
}, { once: true });

function projectOf(id?: string | null): Project | undefined { return state.projects.find(p => p.id === id); }
function project(): Project | undefined { return projectOf(state.projectId); }
function workspaceContext(s = session()): { projectId: string; sessionId?: string; root?: string } { return { projectId: s?.projectId ?? state.projectId, ...(s && !isPendingDraft(s.id) ? { sessionId: s.id } : {}) }; }
function isPrimaryRoot(root?: string, p = project()): boolean {
  if (!root) return true;
  if (!p) return false;
  return workspaceRootKey(root) === workspaceRootKey(p.path);
}
function canonicalFileContext(context: { projectId: string; sessionId?: string; root?: string }): { projectId: string; sessionId?: string; root?: string } {
  const p = projectOf(context.projectId);
  if (!context.root || (p && workspaceRootKey(context.root) === workspaceRootKey(p.path))) {
    const { root: _drop, ...rest } = context;
    return rest;
  }
  return context;
}
function parseAttachedFile(s: Session, raw: string): { path: string; root?: string; label: string } {
  const p = projectOf(s.projectId);
  if (raw.startsWith('@') && p?.additionalFolders?.length) {
    const quoted = raw.startsWith('@"') && raw.endsWith('"') && raw.length > 3;
    const inner = quoted ? raw.slice(2, -1) : raw.slice(1);
    const slash = inner.indexOf('/');
    if (slash > 0) {
      const alias = inner.slice(0, slash);
      const matched = projectRoots(p).find(r => !r.isPrimary && r.alias.toLowerCase() === alias.toLowerCase());
      if (matched) {
        const rel = inner.slice(slash + 1);
        return { path: rel, root: matched.key, label: `${matched.alias}/${rel.split('/').pop() ?? rel}` };
      }
    }
  }
  return { path: raw, label: raw.split('/').pop() ?? raw };
}
function workspaceKey(): string {
  const s = session(), p = project();
  if (p?.additionalFolders?.length && s && !isPendingDraft(s.id)) {
    return `${state.projectId}:${s.id}:${s.worktreePath ?? ''}`;
  }
  return `${state.projectId}:${s?.worktreePath ?? ''}`;
}
/** PDFs and images open in a file tab like other documents; the tab still offers the browser preview. */
const OPENS_IN_TAB = /\.(?:pdf|png|jpe?g|gif|webp|avif|bmp|ico|svg)$/i;
function workspacePath(task = session()): string {
  if (unreadableFields(task).some(field => field === 'projectId' || field === 'worktreePath')) return '';
  const parent = task ? state.projects.find(item => item.id === task.projectId) : project();
  return task?.worktreePath ?? (unreadableFields(parent).includes('path') ? '' : parent?.path ?? '');
}
setTracePath(() => workspacePath() || undefined);
configureFileLinks({
  context: () => state.projectId ? workspaceContext() : undefined,
  resolve: (context, paths) => call<ResolvedFile[]>('resolve_workspace_files', { ...context, paths }),
  open: async (context, file) => {
    try {
      if (file.previewable && !OPENS_IN_TAB.test(file.path)) await previewFile(file.path, context);
      else await openFile(file.path, 'file', false, context);
    } catch (error) { report(error); }
  },
});
function saveThreadPanel(): void {
  finishPendingDraftOpen();
  if (!state.sessionId || deletedSessions.has(state.sessionId)) return;
  threadPanels.set(state.sessionId, { workspace: workspaceKey(), tab: state.inspectorTab, folders: [...state.openFolders], file: state.selectedFile, kind: state.selectedKind, staged: state.selectedStaged, context: selectedFileContext && { ...selectedFileContext }, browserUrl: state.browserUrl });
}
function restoreThreadPanel(task?: Session, keepWorkspace = false): void {
  if (keepWorkspace) {
    ++inspectorRequest; ++fileRequest;
    state.selectedContent = ''; state.folderFiles = new Map();
  } else clearWorkspaceInspector(false);
  const saved = task && threadPanels.get(task.id);
  const sameWorkspace = saved?.workspace === workspaceKey();
  // Inspector visibility follows the user's global show/hide choice (unless the view or narrow viewport hides it),
  // while each task restores its own tab, folders, selected diff, and browser URL.
  state.inspector = inspectorShown();
  state.inspectorTab = saved?.tab && inspectorTabs.open.includes(saved.tab) ? saved.tab : threadDefault(inspectorTabs); state.openFolders = new Set(sameWorkspace ? saved?.folders : []);
  state.selectedFile = sameWorkspace ? saved?.file ?? '' : ''; state.selectedKind = sameWorkspace ? saved?.kind ?? '' : ''; state.selectedStaged = saved?.staged ?? false;
  state.browserUrl = sameWorkspace ? saved?.browserUrl ?? '' : ''; selectedFileContext = sameWorkspace && saved?.context ? { ...saved.context } : undefined;
  fileTabs.show(state.sessionId, workspaceKey());
  state.filePreviewLoading = Boolean(state.selectedKind);
}
async function restoreSelectedFile(): Promise<void> {
  if (!state.selectedKind || !state.selectedFile) return;
  const request = ++fileRequest, owner = state.sessionId;
  const path = state.selectedFile, kind = state.selectedKind, context = selectedFileContext ?? workspaceContext();
  try {
    const content = await call<string>('git_diff', { ...context, path, staged: state.selectedStaged, attended: true });
    if (request !== fileRequest || owner !== state.sessionId) return;
    state.selectedContent = content; selectedFileContext = { ...context };
  } catch (error) {
    if (request !== fileRequest || owner !== state.sessionId) return;
    state.selectedKind = ''; state.selectedFile = ''; report(error);
  } finally {
    if (request === fileRequest && owner === state.sessionId) { state.filePreviewLoading = false; renderInspector(); }
  }
}
function clearWorkspaceInspector(render = true): void {
  ++inspectorRequest; ++fileRequest;
  state.git = null; noteChangedPaths([]); state.files = []; state.gitError = ''; state.filesError = ''; state.inspectorLoading = Boolean(state.projectId);
  state.openFolders = new Set(); state.folderFiles = new Map(); state.selectedFile = ''; state.selectedContent = ''; state.selectedKind = ''; state.filePreviewLoading = false;
  state.browserUrl = '';
  selectedFileContext = undefined;
  if (render) renderInspector();
}
function renderThemeToggle(): void {
  const dark = currentTheme() === 'dark', toggle = $('#theme-toggle');
  toggle.innerHTML = icon(dark ? 'sun' : 'moon');
  toggle.setAttribute('aria-pressed', String(dark));
  toggle.title = dark ? 'Switch to light mode' : 'Switch to dark mode';
}
function activateProject(id: string, render = true): void {
  const changed = state.projectId !== id;
  state.projectId = id; localStorage.setItem('pandacode.project', id);
  if (changed) {
    // Old file actions must disappear before any asynchronous task/terminal load.
    clearWorkspaceInspector(render);
  }
}
function setProjectFilter(id: string): void { state.projectFilter = id; localStorage.setItem('pandacode.projectFilter', id); }
function saveCollapsedFolders(): void { try { localStorage.setItem('pandacode.collapsedFolders', JSON.stringify([...state.collapsedFolders])); } catch { /* per-launch preference only */ } }
/** Field names supplied by the native display decoder when saved values are unreadable. */
function unreadableFields(row: Session | Project | undefined): readonly string[] {
  return (row as { unreadableFields?: string[] } | undefined)?.unreadableFields ?? [];
}
/** Tasks shown in lists: a New task draft appears only after its first prompt. */
function listedSessions(): Session[] { return state.sessions.filter(task => !task.draft); }
/** Threads whose `/plan` text left the composer and waits for plan mode to turn on: a New task among them is kept. */
const planningTasks = new Set<string>();
function draftKept(id: string): boolean {
  const prompt = promptField();
  const typed = prompt?.dataset.sessionId === id ? prompt.value : state.drafts.get(id) ?? '';
  const projectFiles = id === state.sessionId ? state.attachments : pendingDrafts.parkedDraftFiles.get(id);
  return planningTasks.has(id) || voiceDictation.ownsThread(id) || btwPanel.hasUnlinkedDraft(id) || Boolean(typed.trim()) || Boolean(projectFiles?.length) || attachments.hasPending(id) || Boolean(attachments.list(id).length) || Boolean(state.browserAttachments.get(id)?.length) || Boolean(state.moodboardAttachments.get(id)?.length);
}
function discardDraft(id: string): void {
  state.sessions = state.sessions.filter(task => task.id !== id);
  state.drafts.delete(id);
  pendingDrafts.parkedDraftFiles.delete(id);
  btwPanel.forgetUnlinkedDraft(id);
  provisionalTasks.delete(id);
  deletedSessions.add(id);
  queueHoldServerSeq.delete(id);
  setQueueHold(id);
  const pending = provisionalCorrections.get(id);
  if (isPendingDraft(id)) return;
  const drop = () => void call<boolean>('discard_draft', { sessionId: id }).catch(() => undefined);
  if (pending) void pending.catch(() => undefined).finally(drop);
  else drop();
}
/** Leaving an untouched draft discards it; one with typed text, attachments or a worktree stays hidden and New task reopens it. */
function leaveDraft(nextId: string): void {
  if (nextId !== state.sessionId) voiceDictation.detach();
  const draft = session();
  if (!draft?.draft || unreadableFields(draft).length || draft.id === nextId) return;
  if (state.attachments.length) pendingDrafts.parkedDraftFiles.set(draft.id, state.attachments);
  else pendingDrafts.parkedDraftFiles.delete(draft.id);
  // ⌘N's placeholder counts as busy for what acts on a task, but an untouched one is left like any draft (bindPendingDraft).
  if (isRunning(draft.id) || state.messages.length || (taskBusyConfiguring(draft.id) && !isPendingDraft(draft.id)) || explicitHarnessSaves.has(draft.id) || draft.worktreePath) return;
  if (!draftKept(draft.id)) discardDraft(draft.id);
}
function lastActivity(s: Session): number | null { return s.lastPromptAt == null ? s.lastResponseAt : Math.max(s.lastPromptAt, s.lastResponseAt ?? 0); }
function activeTask(s: Session, now = Date.now()): boolean { const time = lastActivity(s); return time != null && time > now - ACTIVITY_WINDOW; }
const pendingPromptActivity = new Map<string, number>();
function taskOf(id?: string | null): Session | undefined { return state.sessions.find(task => task.id === id); }
function session(): Session | undefined { return taskOf(state.sessionId); }
/** The harness a new task starts with: the default one if installed, else the first installed, else the first listed. */
function pickHarness(providers: Provider[]): Provider | undefined {
  return providers.find(p => p.id === state.defaultProvider && p.installed) ?? providers.find(p => p.installed) ?? providers[0];
}
/** A harness's name as messages sign it: the listed one (the last launch's until list_providers answers), else its
 *  built-in short name, so nothing reads 'Agent' while the list is out. */
function authorName(id: ProviderId): string { return provider(id)?.name || shortProvider(id) || 'Agent'; }
/** Messages signed before the harness list landed take its names in place: no redraw, so open menus stay open. */
function refreshAuthorNames(): void {
  document.querySelectorAll<HTMLElement>('[data-author]').forEach(label => { const name = authorName(label.dataset.author as ProviderId); if (label.textContent !== name) label.textContent = name; });
}
/** Updates the queued-messages status agent name in place, so open composer menus stay open when list_providers lands. */
function refreshQueueAgentNames(): void {
  const patch = (selector: string, task: Session | undefined, agentName: string | undefined) => {
    if (!task || !state.queues.get(task.id)?.length || state.queueHolds.has(task.id) || !isRunning(task.id)) return;
    const label = document.querySelector<HTMLElement>(selector);
    if (!label) return;
    const html = waitingStatus(agentName);
    if (label.innerHTML !== html) label.innerHTML = html;
  };
  const main = session();
  patch('#composer > .queue-panel .queue-next', main, main ? (botForThread()?.name ?? provider(main.provider)?.name) : undefined);
  const side = btwSideTask();
  patch('.btw-panel .queue-panel .queue-next', side, side ? provider(side.provider)?.name : undefined);
}
function provider(id?: ProviderId): Provider | undefined { return state.providers.find(p => p.id === (id ?? session()?.provider ?? state.defaultProvider)); }
function zcodeModelAcceptsImages(task: Session): boolean {
  const id = task.model || 'default';
  return Boolean(provider('zcode')?.models.find(model => model.id === id)?.imageInput);
}
function isRunning(id = state.sessionId): boolean { return teamActive(teams.get(id)) || state.streams.has(id) || ['running', 'starting', 'waiting', 'waiting_approval'].includes(taskOf(id)?.status ?? ''); }
/** A team waiting out its lead's usage limit with nothing at work. It stays active (Stop works, prompts
 *  queue, it retries by itself), so `isRunning` holds; the sidebar and composer say limited, not working. */
function teamHeld(id = state.sessionId): boolean {
  const team = teams.get(id), task = taskOf(id);
  return Boolean(team && teamHeldUntil(team) && task && limitActive(task) && !state.streams.has(id) && !team.workers.some(w => w.status === 'running' || w.status === 'waiting'));
}
/** The empty-thread layout (no header underlap) changes only once the thread's page is known, in the
 * frame that draws it: a switch never moves the transcript 39px while it loads or mid-settle. */
function syncNewTaskPage(): void { if (!state.messagesLoading) $('.conversation-pane').classList.toggle('new-task-page', newTaskView()); }
/** The first load of a thread whose page is drawn while its task's details and team are still on the way: what acts on
 *  the task (sending, editing) waits until that load's details settle, whatever redraws the page meanwhile (a run
 *  finishing): a send before the team is known would go to a team thread as a plain message. Another load ends it. */
let taskDetailsPending: { id: string; generation: number } | undefined;
const threadLoading = (): boolean => state.messagesLoading || (taskDetailsPending?.id === state.sessionId && taskDetailsPending.generation === state.generation);
function newTaskView(): boolean { const s = session(); return Boolean(s && !s.resumeId && !isRunning() && !state.messagesLoading && !state.messagesError && state.messages.length === 0); }
let streamEventClock = 0;
const streamEventVersion = new Map<string, number>();
function noteStreamEvent(id: string): void { streamEventVersion.set(id, ++streamEventClock); }
function stream(id: string): Stream {
  noteStreamEvent(id);
  let s = state.streams.get(id);
  if (!s) {
    responseHandoff.release(id);
    const now = Date.now();
    s = { body: new TailText(), bodyWritten: 0, thought: new TailText(), get text() { return this.body.value; }, get thinking() { return this.thought.value || undefined; }, tools: [], accountSwitches: [], status: '', approvals: new Map(), inputs: new Map(), revision: 0, lastPromptAt: taskOf(id)?.lastPromptAt ?? undefined, lastResponseAt: null, startedAt: now, turnKey: 'turn:live:' + id, omittedActivity: false };
    setLiveStream(id, s);
  }
  return s;
}
function hydrateThreadLive(id: string, snapshot: LiveTextSnapshot): boolean {
  const hydrated = snapshot.liveText !== undefined && isRunning(id) && hydrateLiveText(stream(id), snapshot);
  noteJournalWatermark(id, snapshot);
  return hydrated;
}
/** Each thread's verified crash-journal watermark, as the current page reads (`get_messages`, `open_thread`,
 *  `bootstrap_state`) carry it: a running run's reader, or an idle thread's run recovered after a crash. `run` is the
 *  live stream it was read under (0: none), without holding on to that stream. */
const journalWatermarks = new Map<string, { mark: JournalWatermark; run: number }>();
const journalReconciled = new Map<string, { mark: JournalWatermark; run: number; transcript: number; tools: number; terminal: number; approvals: number }>();
const journalRefreshing = new Set<string>();
const journalRefreshQueued = new Set<string>();
/** Failed refreshes per thread since its last success: one bounded retry, then wait for the next watermark. */
const journalRefreshRetries = new Map<string, number>();
/** Threads whose refresh is applying its own fetched page: that page's watermark is what it reconciled, never a cue. */
const journalSelfHydrating = new Set<string>();
const WATERMARK_FIELDS = ['sequence', 'transcript', 'tools', 'terminal', 'approvals'] as const;
const streamRuns = new WeakMap<Stream, number>();
let streamRunClock = 0;
function streamRun(id: string): number {
  const current = state.streams.get(id);
  if (!current) return 0;
  let run = streamRuns.get(current);
  if (run === undefined) streamRuns.set(current, run = ++streamRunClock);
  return run;
}
/** Compares only same-domain counters: a reconciled record of this run, or for a run's first watermark, the live
 *  stream's `msg_seq` alone (the watermark's `tools` counts progress snapshots, not distinct tool rows, and the page
 *  read that carried it delivered the live terminal and approvals). Loaded rows carry SQLite ids, not `msg_seq`, so an
 *  idle (recovered) run's first watermark refreshes once whenever it carries anything; `markJournalReconciled` then
 *  holds it. */
function journalAheadOfUi(id: string, next: JournalWatermark, run: number): boolean {
  const reconciled = journalReconciled.get(id);
  if (reconciled?.run === run) {
    if (next.sequence <= reconciled.mark.sequence) return false;
    return next.transcript > reconciled.transcript || next.tools > reconciled.tools || next.terminal > reconciled.terminal || next.approvals > reconciled.approvals;
  }
  if (run === 0) return next.sequence > 0;
  return next.transcript > (state.streams.get(id)?.liveMsgSeq ?? 0);
}
function markJournalReconciled(id: string): void {
  const held = journalWatermarks.get(id);
  if (!held) { journalReconciled.delete(id); return; }
  journalReconciled.set(id, { mark: held.mark, run: held.run, transcript: held.mark.transcript, tools: held.mark.tools, terminal: held.mark.terminal, approvals: held.mark.approvals });
}
function scheduleJournalRefresh(id: string): void {
  if (journalRefreshing.has(id)) { journalRefreshQueued.add(id); return; }
  if (journalRefreshQueued.has(id)) return;
  journalRefreshQueued.add(id);
  queueMicrotask(() => {
    journalRefreshQueued.delete(id);
    if (journalRefreshing.has(id)) { journalRefreshQueued.add(id); return; }
    journalRefreshing.add(id);
    void Promise.resolve(refreshJournalBackingStore(id)).catch(() => false).then(ok => {
      journalRefreshing.delete(id);
      journalRefreshQueued.delete(id);
      const failures = ok ? 0 : (journalRefreshRetries.get(id) ?? 0) + 1;
      if (failures) journalRefreshRetries.set(id, failures); else journalRefreshRetries.delete(id);
      const held = journalWatermarks.get(id);
      if (failures <= 1 && held && journalAheadOfUi(id, held.mark, held.run)) scheduleJournalRefresh(id);
    });
  });
}
function consumeJournalWatermark(id: string, next: JournalWatermark): void {
  const run = streamRun(id), reconciled = journalReconciled.get(id);
  if (reconciled && reconciled.run !== run) journalReconciled.delete(id);
  if (!journalAheadOfUi(id, next, run)) { markJournalReconciled(id); return; }
  scheduleJournalRefresh(id);
}
/** Reloads one thread's backing store after a watermark shows the page is behind. Coalesced and non-reentrant. */
async function refreshJournalBackingStore(id: string): Promise<boolean> {
  let ok = false;
  try {
    if (id === state.sessionId) {
      const generation = state.generation;
      const page = await latestMessagePage(id);
      if (id !== state.sessionId || generation !== state.generation) return ok = true;
      journalSelfHydrating.add(id);
      try { setMessagePage(page); hydrateThreadLive(id, page); } finally { journalSelfHydrating.delete(id); }
      renderTranscript();
    } else {
      const fresh = await call<MessagePage>('get_messages', { sessionId: id });
      journalSelfHydrating.add(id);
      try { hydrateThreadLive(id, fresh); } finally { journalSelfHydrating.delete(id); }
      if (tilePages.has(id)) { tilePages.set(id, { messages: fresh.messages, hasOlder: fresh.hasOlder }); tiles.event(id); }
      if (threadPages.has(id)) cacheThreadPage(id, fresh);
    }
    ok = true;
  } catch (error) { report(error); }
  // A failed read reconciled nothing. A newer outside watermark that arrived mid-fetch and the page did not reach
  // stays ahead for one more refresh.
  finally { if (ok && !journalRefreshQueued.has(id)) markJournalReconciled(id); }
  return ok;
}
/** Records `snapshot`'s watermark for `id`; true when it advanced past the one held. One run's counters only grow, so
 *  under the same stream a read with a lower or equal sequence landed late and changes nothing, while another stream
 *  (a run started or ended since) begins a new record. An idle thread read without one has nothing left to reconcile. */
function noteJournalWatermark(id: string, { journalWatermark: next }: LiveTextSnapshot, running = isRunning(id)): boolean {
  if (!next) { if (!running) { journalWatermarks.delete(id); journalReconciled.delete(id); journalRefreshRetries.delete(id); } return false; }
  if (!WATERMARK_FIELDS.every(field => Number.isSafeInteger(next[field]) && next[field] >= 0)) return false;
  const prior = journalWatermarks.get(id), run = streamRun(id);
  if (prior?.run === run && next.sequence <= prior.mark.sequence) return false;
  journalWatermarks.set(id, { mark: { sequence: next.sequence, transcript: next.transcript, tools: next.tools, terminal: next.terminal, approvals: next.approvals }, run });
  if (journalSelfHydrating.has(id)) markJournalReconciled(id);
  else { journalRefreshRetries.delete(id); consumeJournalWatermark(id, next); }
  return true;
}

function hydrateLiveText(current: Stream, { liveText, liveMsgSeq, liveOffset = 0 }: LiveTextSnapshot): boolean {
  const previous = current.liveMsgSeq ?? -1;
  if (liveText === undefined || liveMsgSeq === undefined || liveMsgSeq < previous || liveMsgSeq === current.retiredMsgSeq) return false;
  const end = liveOffset + liveText.length;
  if (liveMsgSeq === previous && end <= current.bodyWritten) return false;
  current.liveMsgSeq = liveMsgSeq;
  current.body.set(liveText); current.bodyEpoch = undefined;
  current.bodyWritten = end;
  if (liveMsgSeq !== previous) current.retainedMessageKey = undefined;
  current.revision++;
  return true;
}

function applyLiveDelta(current: Stream, { text, liveOffset, liveMsgSeq }: AgentEvent): boolean {
  if (liveOffset !== undefined && liveMsgSeq !== undefined) {
    if (liveMsgSeq < (current.liveMsgSeq ?? -1) || liveMsgSeq === current.retiredMsgSeq) return true;
    if (liveMsgSeq !== current.liveMsgSeq) hydrateLiveText(current, { liveText: '', liveMsgSeq });
    if (liveOffset > current.bodyWritten) return false;
    text = text.slice(current.bodyWritten - liveOffset);
  } else if (text && current.retainedMessageKey) {
    current.body.set(''); current.bodyEpoch = undefined; current.retainedMessageKey = undefined; current.revision++;
  }
  current.body.append(text);
  current.bodyWritten += text.length;
  return true;
}

function resyncLiveText(id: string, current: Stream, event: AgentEvent): void {
  const pending = current.liveGap;
  current.liveGap = event;
  if (pending) return;
  setTimeout(async () => {
    try {
      if (state.streams.get(id) !== current) return;
      const page = await call<MessagePage>('get_messages', { sessionId: id });
      const latest = current.liveGap!;
      current.liveGap = undefined;
      if (state.streams.get(id) !== current || page.liveText === undefined) return;
      hydrateLiveText(current, page);
      if (!applyLiveDelta(current, latest) && latest !== event) resyncLiveText(id, current, latest);
      repaintLiveText(id);
    } catch (error) { current.liveGap = undefined; report(error); }
  }, 100);
}
function repaintLiveText(id: string): void {
  if (id === state.sessionId) scheduleStreamPaint();
  btwPanel.event(id, 'text');
  tiles.event(id);
}
function updateStreamStatus(current: Stream, status: string): void {
  // Providers can flush buffered activity while cancellation is in progress.
  if (current.status !== 'Stopping agent') current.status = status;
}
/** The open thread's pending questions dock in the composer, above the prompt. The panels are the retained
 *  `createAgentInput` elements (selection, typed text), moved into the slot after every composer render. */
function mountComposerInputs(): boolean {
  const slot = document.querySelector<HTMLElement>('#composer .composer-questions'); if (!slot) return false;
  const elements = [...(state.streams.get(state.sessionId)?.inputs.values() ?? [])].map(input => input.element);
  for (const child of [...slot.children]) if (!elements.includes(child as HTMLFormElement)) child.remove();
  for (const element of elements) if (element.parentElement !== slot) slot.append(element);
  return true;
}
/** Remembers focus (and a text caret) inside `host` so a render that detaches it can put it back. */
function focusIn(host: Element | null): (() => void) | undefined {
  const active = document.activeElement;
  if (!host || !(active instanceof HTMLElement) || !host.contains(active)) return undefined;
  const caret = active instanceof HTMLInputElement && ['text', 'password'].includes(active.type) ? [active.selectionStart, active.selectionEnd] as const : undefined;
  return () => {
    if (!active.isConnected) return;
    active.focus({ preventScroll: true });
    if (caret && active instanceof HTMLInputElement && caret[0] !== null) active.setSelectionRange(caret[0], caret[1]);
  };
}
function inputMarker(): HTMLButtonElement {
  const marker = document.createElement('button');
  marker.type = 'button'; marker.className = 'agent-input-marker';
  marker.textContent = 'Waiting for your answer ↓';
  marker.addEventListener('click', () => state.streams.get(state.sessionId)?.inputs.values().next().value?.focus());
  return marker;
}
function clearAgentInputs(current: Stream): void {
  for (const input of current.inputs.values()) input.dispose();
  current.inputs.clear();
}
function trimLiveActivity(current: Stream, sessionId: string): void {
  const focused = sessionId === state.sessionId ? document.activeElement?.closest<HTMLElement>('[data-tool-key]')?.dataset.toolKey : undefined;
  while (current.tools.length > 30) {
    // Keep the visible narrative anchored before subsequent calls even when a
    // long tool-only stretch evicts older activity from the bounded preview.
    const removable = current.tools.findIndex(entry => entry.key !== focused && entry.key !== current.retainedMessageKey);
    if (removable < 0) break;
    current.tools.splice(removable, 1);
    current.omittedActivity = true;
  }
}
function finishLiveMessage(current: Stream, sessionId: string): void {
  if (!current.text || current.retainedMessageKey) return;
  // Preserve chronology, but keep the latest message in its live slot until
  // actual replacement text arrives. Tool/message boundaries must not hide it.
  current.retainedMessageKey = 'commentary:' + transientId--;
  current.tools.push({ key: current.retainedMessageKey, content: current.text.length > 16384 ? current.text.slice(0, 16384) + '\n[Activity preview truncated]' : current.text, commentary: true });
  trimLiveActivity(current, sessionId); current.revision++;
}
 function shortProvider(id: ProviderId): string { return ({ claude: 'Claude', codex: 'Codex', kimi: 'Kimi', opencode: 'OpenCode', glm: 'GLM', antigravity: 'Antigravity', grok: 'Grok', mimo: 'MiMo', alibaba: 'Alibaba', pi: 'Pi', deepseek: 'DeepSeek', commandcode: 'Command Code', cline: 'Cline', kilo: 'Kilo', goose: 'Goose', qwen: 'Qwen Code', letta: 'Letta Code', fx: 'fx', omp: 'omp', 'github-copilot': 'GitHub Copilot CLI', muse: 'Muse Code', devin: 'Devin', zcode: 'ZCode', hermes: 'Hermes', cursor: 'Cursor', vibe: 'Vibe', local: 'Local Models' })[id]; }
function selectedModel(s: Session): ProviderModel { return provider(s.provider)?.models.find(model => model.id === (s.model || 'default')) ?? fallbackModel(s.provider, s.model); }
function modelLabel(s?: Session, withEffort = true): string {
  if (!s) return 'Default model';
  const named = teams.get(s.id)?.config;
  if (named?.rosterOnly && named.name) return named.name;
  const model = selectedModel(s);
  const name = model.name === 'Default' ? 'Default model' : model.name;
  const effort = withEffort && effortLabel(s);
  return effort ? `${name} · ${effort}` : name;
}
/** The trigger's effort word and a faster speed's name; none for a named team, whose workers set their own. */
function effortLabel(s: Session): string {
  if (teams.get(s.id)?.config.rosterOnly) return '';
  const model = selectedModel(s), tier = s.codexSettings?.serviceTier;
  const effort = s.reasoningEffort ? model.reasoningEfforts?.find(effort => effort.id === s.reasoningEffort)?.name ?? s.reasoningEffort : '';
  const speed = tier ? model.speedTiers?.find(speed => speed.id === tier)?.name ?? '' : '';
  return [effort, speed].filter(Boolean).join(' · ');
}
/** The trigger's logo, or a named team's stacked roster. */
function triggerLogo(s: Session): string {
  const team = teams.get(s.id)?.config;
  if (team?.rosterOnly) {
    const roster = [...new Set(team.workers.map(worker => worker.provider))].slice(0, 3);
    return `<span class="model-menu-stack" data-logo="${escape(roster.join(' '))}">${roster.map(id => providerLogo(id)).join('')}</span>`;
  }
  return `<span class="provider-small ${s.provider}" data-logo="${s.provider}">${providerLogo(s.provider)}</span>`;
}
function teamModelLabel(s?: Session): string {
  const team = s ? teams.get(s.id) : null;
  // A named agent team shows its name in place of the model and counts its models.
  if (team?.config.rosterOnly) { const count = team.config.workers.length; return `${count} ${count === 1 ? 'model' : 'models'}`; }
  // An auto team shows only its lead's model; the Team button carries the state.
  if (team?.config.auto) return '';
  const count = team?.config.workers.length ?? 0;
  return count ? `+${count} ${count === 1 ? 'model' : 'models'}${team?.pendingSetup ? ' · queued' : ''}` : '';
}
/** The model pill's tooltip names the model and effort, which an icon-only tray no longer shows. */
function modelTitle(s: Session): string {
  const team = teams.get(s.id), effort = effortLabel(s);
  return `${modelLabel(s, false)}${effort ? ` · ${effort}` : ''} — ${team && !team.config.auto ? 'Choose team profile and models' : 'Choose harness and model'}`;
}
function refreshModelLabels(): void {
  const s = session(); if (!s) return;
  const name = modelLabel(s, false), effort = effortLabel(s);
  document.querySelectorAll<HTMLElement>('[data-model-label]').forEach(label => { if (label.textContent !== name) label.textContent = name; });
  document.querySelectorAll<HTMLElement>('[data-effort-label]').forEach(label => { if (label.textContent !== effort) label.textContent = effort; label.hidden = !effort; label.closest<HTMLElement>('.model-effort-pill')?.toggleAttribute('hidden', !effort); });
  const teamLabel = teamModelLabel(s);
  document.querySelectorAll<HTMLElement>('[data-team-model-label]').forEach(label => {
    if (label.textContent !== teamLabel) label.textContent = teamLabel;
    label.hidden = !teamLabel;
  });
  const modelTrigger = document.querySelector('#model-picker-trigger');
  modelTrigger?.setAttribute('aria-label', `Model: ${modelLabel(s)}`);
  modelTrigger?.setAttribute('aria-description', ['Choose harness and model', teamLabel].filter(Boolean).join('. '));
  modelTrigger?.setAttribute('data-tip', modelTitle(s));
  const logo = modelTrigger?.querySelector<HTMLElement>('[data-logo]'), nextLogo = triggerLogo(s);
  if (logo && logo.dataset.logo !== /data-logo="([^"]*)"/.exec(nextLogo)?.[1]) logo.outerHTML = nextLogo;
  const modeTrigger = document.querySelector<HTMLElement>('#mode-picker-trigger');
  const mode = composerApprovalMode(s);
  if (modeTrigger && modeTrigger.dataset.tip !== modeTip(mode)) {
    modeTrigger.dataset.mode = mode.id; modeTrigger.dataset.tip = modeTip(mode); modeTrigger.setAttribute('aria-label', modeName(mode)); modeTrigger.setAttribute('aria-description', mode.description);
    modeTrigger.innerHTML = modeFaceHtml(mode);
    trayStateChanged();
  }
  council.sync(s.id);
  designMode.sync(s.id);
  refreshTeamProgress();
}
function formatTime(timestamp: number): string { return new Date(timestamp < 1e12 ? timestamp * 1000 : timestamp).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' }); }
/** The toast's Undo, while it shows; ⌘Z runs it too. `toastSettle` runs once when that toast leaves without its Undo
 * (expires, is closed, or another toast replaces it): work an Undo can still cancel waits for it. */
let toastUndo: (() => void) | undefined, toastSettle: (() => void) | undefined, toastDismiss: (() => void) | undefined, toastGeneration = 0, toastShown: { text: string; count: number; plain: boolean; tone: ToastTone } | null = null, toastShownAt = 0;
const toastVisible = (toast: HTMLElement): boolean => !toast.hidden;
/** The thread boot held back (the stuck-thread rule); the crash notice names it. */
let heldBackThread: Session | undefined, heldBackNotLast = false;
/** Boot opened no thread by itself in case one caused the crash, and how the window's content died before this page, if it did. */
let bootOpenedNothing = false, windowDeath: import('./crash-recovery-model').WindowDeath | undefined;
/** `important`: the notice asks the user to act (an approval, a question), so it is never dropped from the queue.
 * `holdMs`: how long it stays (Infinity: until closed or its action is used). `dismiss` makes it a lasting notice
 * (toast-clearance.ts places it) whose close button (Escape too, with focus in the toast) runs it. `quiet`: it comes
 * back as it was, unannounced and without its entrance. */
type ToastOptions = { tone?: ToastTone; settle?: () => void; important?: boolean; holdMs?: number; dismiss?: () => void; quiet?: boolean };
/** `name`: an accessible name fuller than the label (it should start with it); `keep`: using it leaves the toast showing. */
type ToastAction = { label: string; run: () => void; name?: string; keep?: boolean; quiet?: boolean };
function settleToast(): void { const settle = toastSettle; toastSettle = undefined; toastUndo = undefined; settle?.(); }
/** Runs the toast's Undo (its button or ⌘Z); its settle work is cancelled, not run. */
function runToastUndo(): boolean {
  finishPendingDraftOpen();
  const undo = toastUndo;
  if (!undo) return false;
  toastUndo = undefined; toastSettle = undefined; toastShown = null; releaseToastRoom(); void hideToast($('#toast')); undo();
  leaveToastFocus();
  showQueuedToast();
  return true;
}
/** Notices that arrived while a dismissal's Undo toast showed (queueToast); shown one by one once it settles. */
type QueuedToast = { text: string; tone?: ToastTone; important?: boolean; undo?: (() => void) | ToastAction | readonly ToastAction[]; options: ToastOptions };
let toastQueue: QueuedToast[] = [];
function showQueuedToast(): void {
  const [next, ...rest] = toastQueue;
  if (!next) return;
  toastQueue = rest;
  notify(next.text, next.undo, next.options);
}
const toastCountHtml = (count: number): string => `<span class="toast-count" aria-hidden="true">×${count}</span><span class="sr-only">Repeated ${count} times</span>`;
/** A short notice; a function adds Undo, `{ label, run }` one other button that stays a little longer, and a list adds
 * the first as that button and the rest as quieter text buttons after it. `tone: 'danger'`
 * marks a notice raised by a failure. An identical notice while it shows only bumps its count, so a screen reader hears
 * "Repeated N times" rather than the whole message again. */
function notify(text: string, undo?: (() => void) | ToastAction | readonly ToastAction[], options: ToastOptions = {}): void {
  const toast = $('#toast'), wasVisible = toastVisible(toast), plain = !undo && !options.settle;
  const queued = queueToast({ holding: wasVisible && Boolean(toastSettle), queue: toastQueue }, { text, tone: options.tone, important: options.important, undo, options }, Boolean(options.settle));
  toastQueue = queued.queue;
  if (!queued.show) return;
  const count = nextToastCount(toastShown, text, wasVisible, plain, options.tone);
  const generation = ++toastGeneration;
  if (count > 1 && toast.querySelector('.toast-counter')) {
    toastShown = { text, count, plain, tone: options.tone };
    toast.querySelector('.toast-counter')!.innerHTML = toastCountHtml(count);
    hideToastLater(toast, generation, 4500);
    return;
  }
  settleToast();
  // The toast's controls are about to be replaced: focus in them goes back where the last toast was raised from.
  leaveToastFocus();
  const raisedFrom = document.activeElement;
  toastOrigin = raisedFrom instanceof HTMLElement && raisedFrom !== document.body ? raisedFrom : null;
  const actions: readonly ToastAction[] = typeof undo === 'function' || !undo ? [] : Array.isArray(undo) ? undo : [undo as ToastAction];
  toastShown = { text, count, plain, tone: options.tone }; toastUndo = typeof undo === 'function' ? undo : undefined; toastSettle = options.settle; toastDismiss = options.dismiss;
  // The live region is the text alone (never the buttons), kept from toast to toast so each new text is announced once,
  // and not atomic: a count bump says only "Repeated N times". It is in the markup from the start, empty, so the first
  // toast (often the crash notice at boot) is a change to it, which screen readers announce, not its initial content.
  const label = toast.querySelector<HTMLElement>(':scope>.toast-text') ?? document.createElement('span');
  label.className = 'toast-text'; label.setAttribute('role', 'status'); label.setAttribute('aria-atomic', 'false');
  // A lasting notice is never clamped, and its text is rewritten in place: a tooltip would only repeat it, then go stale.
  if (options.dismiss) label.removeAttribute('title'); else label.title = toastTitle(text);
  const counter = document.createElement('span');
  counter.className = 'toast-counter';
  if (count > 1) counter.innerHTML = toastCountHtml(count);
  label.replaceChildren(text, counter);
  for (const child of [...toast.children]) if (child !== label) child.remove();
  if (!label.isConnected) toast.append(label);
  // `quiet`: shown again after another toast, already announced once.
  for (const live of [toast, label]) if (options.quiet) live.setAttribute('aria-live', 'off'); else live.removeAttribute('aria-live');
  toast.toggleAttribute('data-danger', options.tone === 'danger');
  // A warning carries the alert mark in the warn tone but is not urgent: Escape priority stays with danger and Undo.
  toast.toggleAttribute('data-warn', options.tone === 'warn');
  if (options.tone === 'danger' || options.tone === 'warn') {
    const mark = document.createElement('span');
    mark.className = 'toast-icon'; mark.dataset.stateTone = options.tone; mark.setAttribute('aria-hidden', 'true'); mark.innerHTML = icon('alert');
    toast.prepend(mark);
  }
  if (typeof undo === 'function') {
    const button = document.createElement('button');
    button.type = 'button'; button.className = 'toast-undo'; button.textContent = 'Undo'; button.setAttribute('aria-keyshortcuts', 'Meta+Z Control+Z');
    button.addEventListener('click', () => { if (toastUndo === undo) runToastUndo(); });
    toast.append(button);
  }
  actions.forEach((item, index) => {
    const button = document.createElement('button');
    button.type = 'button'; button.className = index || item.quiet ? 'toast-secondary' : 'toast-action'; button.textContent = item.label;
    if (item.name) button.setAttribute('aria-label', item.name);
    button.addEventListener('click', () => {
      if (!item.keep) { releaseToastRoom(); void hideToast(toast); }
      item.run();
      if (!item.keep) leaveToastFocus();
    });
    toast.append(button);
  });
  const dismissible = Boolean(options.dismiss);
  toast.classList.toggle('toast-dismissible', dismissible);
  addToastClose(toast, dismissToast);
  labelToastShortcut(toast);
  toastShownAt = Date.now();
  showToast(toast, options.quiet);
  placeToast(toast);
  const composerArea = document.querySelector('#composer-area');
  if (composerArea) toastPlacement.observe(composerArea);
  // Infinity: it stays until the user closes it or uses its action.
  const delay = options.holdMs ?? (actions.length ? 9000 : undo ? 5000 : 4500);
  if (Number.isFinite(delay)) hideToastLater(toast, generation, delay);
}
/** The toast keeps its bottom-right corner unless that would cover the composer (narrow windows, where the composer
 * reaches the corner): then it sits just above it. Placed before its first frame, never animated. */
const TOAST_COMPOSER_GAP = 8;
/** While a toast shows, a composer that grows or shrinks (a run starts, the prompt wraps) places it again. */
const toastPlacement = new ResizeObserver(() => { const toast = $('#toast'); if (toastVisible(toast)) placeToast(toast); else toastPlacement.disconnect(); });
function placeToast(toast: HTMLElement): void {
  toast.style.removeProperty('bottom');
  // A lasting notice is placed by toast-clearance.ts, which shares the transcript's tail spacer.
  if (toast.classList.contains('toast-dismissible')) { setTranscriptRoom(transcriptScroller, 'toast', 0); return; }
  const composer = document.querySelector('#composer-area')?.getBoundingClientRect(), box = toast.getBoundingClientRect();
  if (composer?.width && !(box.left >= composer.right || box.right <= composer.left || box.top >= composer.bottom || box.bottom <= composer.top)) {
    toast.style.bottom = `${Math.round(window.innerHeight - composer.top + TOAST_COMPOSER_GAP)}px`;
  }
  makeToastRoom(toast);
}
/** A toast over the end of the open thread would cover its live errors' controls: while it shows, the transcript ends
 * that much higher (extra room in the tail spacer, turn-card.css), followed to the bottom when it was
 * there. A jump, never animated; a reader scrolled up is left where they are. */
function makeToastRoom(toast: HTMLElement): void {
  const transcript = document.querySelector<HTMLElement>('#transcript'), live = transcript?.querySelector<HTMLElement>('#stream-region .live-errors');
  if (!transcript) return;
  const current = transcriptRoom(transcript, 'toast');
  // Only a follower is pinned: a reader who released (scrolling up from the bottom) is a pixel or two from it for a frame.
  const atBottom = stickToBottom && transcript.scrollHeight - transcript.scrollTop - transcript.clientHeight < 2;
  const box = toast.hidden ? null : toast.getBoundingClientRect(), errors = live?.childElementCount ? live.getBoundingClientRect() : null;
  if (!atBottom && box) return;
  const across = box && errors && errors.height && box.left < errors.right && box.right > errors.left;
  const room = across ? Math.max(0, Math.ceil(current + errors.bottom + TOAST_COMPOSER_GAP - box.top)) : 0;
  if (room === current) return;
  setTranscriptRoom(transcript, 'toast', room);
  if (atBottom) transcript.scrollTop = transcript.scrollHeight;
}
/** The toast is leaving: the room it took goes with it. */
function releaseToastRoom(): void { toastPlacement.disconnect(); setTranscriptRoom(transcriptScroller, 'toast', 0); }
function dismissToast(): void {
  const toast = $('#toast');
  if (!toastVisible(toast)) return;
  const dismiss = toastDismiss;
  toastGeneration++; toastShown = null; toastDismiss = undefined; settleToast(); leaveToastFocus(); releaseToastRoom(); void hideToast(toast);
  dismiss?.();
  showQueuedToast();
}
/** What had focus when the toast was raised (for an error dismissal, the next row's control or the composer). */
let toastOrigin: HTMLElement | null = null;
/** The toast is leaving or being replaced: focus in it moves to where it was raised from if that is still shown, else
 * the composer; never left on <body>. */
function leaveToastFocus(): void {
  const toast = $('#toast');
  if (!toast.contains(document.activeElement)) return;
  const back = toastOrigin?.isConnected && !toast.contains(toastOrigin) && toastOrigin.getClientRects().length ? toastOrigin : document.querySelector<HTMLElement>('#prompt');
  back?.focus({ preventScroll: true });
}
/** The toast stays while the pointer rests on it or focus is in it (WCAG 2.2.1), then leaves shortly after. */
function hideToastLater(toast: HTMLElement, generation: number, delay: number): void {
  window.setTimeout(() => {
    if (generation !== toastGeneration) return;
    if (toast.matches(':hover, :focus-within')) { hideToastLater(toast, generation, 1200); return; }
    toastShown = null; toastDismiss = undefined; settleToast(); releaseToastRoom(); void hideToast(toast);
    showQueuedToast();
  }, delay);
}
/** A notice raised by a failure (danger tone); modules get it as `host.notifyError`. */
function notifyError(text: string): void { notify(text, undefined, { tone: 'danger' }); }
function report(error: unknown): void { console.error(error); notifyError(errorText(error, 'Something went wrong. Please try again.')); }
/** Rejections and errors nothing caught: logged in full, shown once and calmly (globalErrorText). Never throws. */
let lastGlobalError: { key: string; at: number } | null = null;
function onGlobalError(reason: unknown, message: string): void {
  try {
    if (isBenignGlobalError(reason, message)) return;
    console.error('Uncaught error', reason ?? message);
    const text = globalErrorText(reason), now = Date.now();
    if (!shouldShowGlobalError(lastGlobalError, text, now)) return;
    lastGlobalError = { key: text, at: now }; notifyError(text);
  } catch (inner) { console.error(inner); }
}
window.addEventListener('unhandledrejection', event => onGlobalError(event.reason, errorText(event.reason, '')));
window.addEventListener('error', event => onGlobalError(event.error, event.message || ''));
function run(work: Promise<unknown>): void { void work.catch(report); }
async function openSupport(): Promise<void> {
  if (openingSupport) return;
  openingSupport = true;
  const buttons = [...document.querySelectorAll<HTMLButtonElement>('button[data-action="support"]')].map(button => ({ button, html: button.innerHTML, label: button.getAttribute('aria-label'), title: button.title, disabled: button.disabled }));
  for (const { button } of buttons) {
    button.disabled = true;
    button.setAttribute('aria-busy', 'true');
    button.setAttribute('aria-label', 'Opening support…');
    button.title = 'Opening support…';
    button.innerHTML = `<span class="support-spinner" aria-hidden="true"></span>${button.id === 'support-button' ? '' : '<span>Opening…</span>'}`;
  }
  // A browser tab opens the issue tracker itself; the support bundle is written on the desktop only.
  try { await (webMode ? openExternalUrl(PROJECT_LINKS.issues) : call<void>('open_support')); }
  finally {
    openingSupport = false;
    for (const { button, html, label, title, disabled } of buttons) {
      button.disabled = disabled;
      button.removeAttribute('aria-busy');
      if (label === null) button.removeAttribute('aria-label'); else button.setAttribute('aria-label', label);
      button.title = title;
      button.innerHTML = html;
    }
  }
}
function cancelPendingMenu(): void {
  if (pendingMenuOpen) pendingChoiceOpen.cancel();
  else menuEpoch++;
}
/** The trigger a menu opens from, once its module has loaded: a composer re-render meanwhile (boot repaints it when the
 *  harness list lands) replaces the button, so the one now carrying its id (#model-picker-trigger, #mode-picker-trigger)
 *  stands in rather than the click being dropped. Undefined when there is none, or it is disabled now. */
function liveAnchor(anchor: HTMLElement): HTMLElement | undefined {
  if (anchor.isConnected) return anchor;
  const again = anchor.id ? document.getElementById(anchor.id) : null;
  return again instanceof HTMLElement && !(again instanceof HTMLButtonElement && again.disabled) ? again : undefined;
}
function closeModelPicker(): void { cancelPendingMenu(); const close = modelPickerCleanup; modelPickerCleanup = undefined; close?.(); }
function closeProjectPicker(): void { cancelPendingMenu(); const close = projectPickerCleanup; projectPickerCleanup = undefined; close?.(); }
function closeChoiceMenu(): void { cancelPendingMenu(); const close = choiceMenuCleanup; choiceMenuCleanup = undefined; choiceMenuAnchor = undefined; close?.(); }
function closeMenus({ preserveDesignMode = false } = {}): void {
  ++architectSetupRequest; ++jevTestRequest; jevTestCleanup?.(); architectSetupCleanup?.(); closeModelPicker(); closeProjectPicker(); closeChoiceMenu();
  if (!preserveDesignMode) designMode.close();
}
function closeContentMenus(): void {
  // A Team menu waiting for profiles can open from the replacement trigger after a composer redraw.
  if (pendingMenuOpen?.anchor.id === 'team-trigger') return;
  // Workspace controls, GitHub row menus and the Design mode popover survive transcript and composer updates.
  const anchor = choiceMenuAnchor ?? pendingMenuOpen?.anchor;
  if (jevTestCleanup || anchor?.matches('#task-menu-trigger, #view-menu, #project-filter') || anchor?.closest('#sidebar-bots-panel, #github-hub')) return;
  closeMenus({ preserveDesignMode: true });
}
function beginMenuOpen(anchor: HTMLElement): { epoch: number; signal: AbortSignal; release: () => void } {
  cancelPendingMenu();
  const epoch = menuEpoch;
  const pending = pendingChoiceOpen.begin(anchor, () => liveAnchor(anchor))!;
  function clear(): void {
    if (pendingMenuOpen?.release === release) pendingMenuOpen = undefined;
  }
  function onCancel(): void {
    menuEpoch++;
    clear();
  }
  function release(): void {
    pending.signal.removeEventListener('abort', onCancel);
    pending.release();
    clear();
  }
  pendingMenuOpen = { anchor, release };
  pending.signal.addEventListener('abort', onCancel, { once: true });
  return { epoch, signal: pending.signal, release };
}
/** The reasoning effort last picked for a harness in the model picker: new tasks on it start with it (create_session). */
const EFFORT_KEY = 'pandacode.effort.';
const EFFORT_ID = /^[A-Za-z0-9._-]{1,40}$/;
function rememberedEffort(id: ProviderId): string | null {
  try { const effort = localStorage.getItem(EFFORT_KEY + id); return effort && EFFORT_ID.test(effort) ? effort : null; } catch { return null; }
}
function rememberEffort(id: ProviderId, effort: string | null): void {
  try { if (effort && EFFORT_ID.test(effort)) localStorage.setItem(EFFORT_KEY + id, effort); else localStorage.removeItem(EFFORT_KEY + id); } catch { /* A per-device preference only. */ }
}
function rememberedModel(id: ProviderId): string {
  const model = localStorage.getItem('pandacode.defaultModel.' + id) || localStorage.getItem('pandacode.model.' + id) || state.sessions.find(s => s.provider === id && s.model)?.model || 'default';
  return model.length <= 200 ? model : 'default';
}
let openCodeSaved = false;
/** Model order for the picker's long catalogs, which it now lists in full: OpenCode without a Settings selection, and Devin (about 110 models, most of them Fusion pairs). */
function recentModels(id: ProviderId): string[] | null {
  return (id === 'opencode' && !openCodeSaved) || id === 'devin' ? usedModels(id) : null;
}
/** Models of `id` by the last prompt of the tasks that ran them, newest first. */
function usedModels(id: ProviderId): string[] {
  const used = state.sessions.filter(s => s.provider === id && s.model);
  return used.sort((a, b) => (b.lastPromptAt ?? b.updatedAt) - (a.lastPromptAt ?? a.updatedAt)).map(s => s.model);
}
// Teams offer a long catalog's recent models only; OpenCode's saved selection is already short.
setTeamRecency({ used: usedModels, unlimited: id => id === 'opencode' && openCodeSaved });
let teamRecencyKey = '';
function refreshTeamRecency(): void {
  if (!settingsView) return;
  const key = JSON.stringify(state.providers.filter(p => p.installed)
    .map(p => [p.id, [...new Set(usedModels(p.id))].filter(model => model !== 'default')]));
  if (key === teamRecencyKey) return;
  teamRecencyKey = key;
  window.dispatchEvent(new Event(TEAM_MODELS_EVENT));
}
function loadModels(id: ProviderId): Promise<ProviderModel[]> {
  const cached = modelCatalogs.get(id);
  if (cached && cached.expires > Date.now()) return cached.pending;
  // OpenCode's own listing also says whether Settings saved a selection, which keeps the picker's full list.
  // The Local provider listing reads installed models from the native catalog cache.
  let savedSelection = false;
  const request = id === 'opencode'
    ? call<OpenCodeModels>('list_opencode_models').then(async result => {
      savedSelection = result.selectedModelIds.length > 0;
      return (await import('./preview-opencode')).openCodeChoices(result);
    })
    : call<ProviderModel[]>('list_provider_models', { attended: true, provider: id });
  const pending = request.then(models => {
    if (modelCatalogs.get(id)?.pending === pending) {
      const entry = provider(id);
      let changed = id === 'opencode' && openCodeSaved !== savedSelection;
      if (id === 'opencode') openCodeSaved = savedSelection;
      if (entry) {
        changed ||= models.length !== entry.models.length || models.some((m, i) => m.id !== entry.models[i].id || m.name !== entry.models[i].name);
        entry.models = models;
        if (id === 'local' && models.length) entry.installed = true;
        if (providersKnown) keepProviderCatalog(state.providers);
      }
      if (session()?.provider === id) { refreshModelLabels(); renderComposer(); }
      else refreshTeamProgress();
      if (changed) window.dispatchEvent(new CustomEvent(TEAM_MODELS_EVENT, { detail: id }));
    }
    return models;
  }).catch(error => { if (modelCatalogs.get(id)?.pending === pending) modelCatalogs.delete(id); throw error; });
  // Refresh on demand, without polling or retaining an idle provider process.
  modelCatalogs.set(id, { expires: Date.now() + 5 * 60 * 1000, pending });
  return pending;
}

/* Another computer's catalog (PandaCode Connect): kept per device, never in state.providers. */
type RemoteCatalog<T> = Map<string, { pending: Promise<T>; timer: ReturnType<typeof setTimeout> }>;
const remoteCatalogs: RemoteCatalog<Provider[]> = new Map();
const remoteModelCatalogs: RemoteCatalog<ProviderModel[]> = new Map();
let localChoice: { provider: ProviderId; model: string } | undefined;
/** Named provider connections (Settings → Providers) and which task uses which. */
let namedConnections: import('./connections').ConnectionSnapshot = { connections: [], tasks: {} };
function taskConnection(s: Session): import('./connections').Connection | undefined {
  if (s.remoteDevice) return undefined;
  const id = namedConnections.tasks[s.id];
  return namedConnections.connections.find(c => c.id === id && c.provider === s.provider);
}
function onNamedConnections(snapshot: import('./connections').ConnectionSnapshot): void { namedConnections = snapshot; refreshModelLabels(); }
/** An account pool moved a running task to another account: show that one, never the old. */
function onAccountPoolSwitch(event: AgentEvent): void {
  const pool = (event.data as { accountPool?: { connectionId?: string | null } } | null | undefined)?.accountPool; if (!pool) return;
  const { [event.sessionId]: _old, ...tasks } = namedConnections.tasks;
  onNamedConnections({ ...namedConnections, tasks: pool.connectionId ? { ...tasks, [event.sessionId]: pool.connectionId } : tasks });
}
/** The computer the composer's picker lists: a mirror task's, a new task's chosen one, else undefined (local). */
function composerDevice(): string | undefined {
  const s = session();
  return s?.remoteDevice?.id ?? (s && newTaskView() && remoteChoice !== LOCAL && !cloudProvider(remoteChoice) ? remoteChoice : undefined);
}
function cachedFor<T>(cache: RemoteCatalog<T>, key: string, load: () => Promise<T>): Promise<T> {
  const cached = cache.get(key);
  if (cached) return cached.pending;
  const pending = load();
  const drop = () => {
    const entry = cache.get(key);
    if (entry?.pending !== pending) return;
    clearTimeout(entry.timer);
    cache.delete(key);
  };
  cache.set(key, { pending, timer: setTimeout(drop, 5 * 60 * 1000) });
  pending.catch(drop);
  return pending;
}
function clearRemoteCatalog<T>(cache: RemoteCatalog<T>): void {
  for (const { timer } of cache.values()) clearTimeout(timer);
  cache.clear();
}
const remoteProviders = (deviceId: string) => cachedFor(remoteCatalogs, deviceId, () => call<Provider[]>('list_providers', { deviceId }));
const remoteModels = (deviceId: string, id: ProviderId) => cachedFor(remoteModelCatalogs, deviceId + ':' + id, () => call<ProviderModel[]>('list_provider_models', { attended: true, provider: id, deviceId }));
/** A new task's provider/model on the chosen computer: kept when it exists there, else that computer's first harness. Switching back to local restores the local choice. */
async function adaptPickerToComputer(task: Session, deviceId: string, name: string): Promise<void> {
  if (isPendingDraft(task.id)) return;
  let choice: { provider: ProviderId; model: string } | undefined;
  let notice = '';
  if (deviceId === LOCAL) { choice = localChoice; localChoice = undefined; }
  else {
    try {
      const found = (await remoteProviders(deviceId)).filter(p => p.installed);
      const have = found.find(p => p.id === task.provider);
      const models = have ? await remoteModels(deviceId, have.id) : [];
      const model = task.model || 'default';
      if (have && (model === 'default' || models.some(m => m.id === model))) return;
      const next = have ?? found[0];
      if (!next) return;
      localChoice ??= { provider: task.provider, model };
      choice = { provider: next.id, model: 'default' };
      notice = `${name} doesn’t have ${have ? model : provider(task.provider)?.name ?? task.provider}. Using ${next.name}.`;
    } catch { return; }
  }
  if (!choice || state.sessionId !== task.id || remoteChoice !== deviceId) return;
  const updated = await call<Session>('configure_session', { sessionId: task.id, provider: choice.provider, model: choice.model });
  const index = state.sessions.findIndex(item => item.id === task.id); if (index >= 0) state.sessions[index] = updated;
  renderComposer(); renderHeader();
  if (notice) notify(notice);
}

/** Whether a task needs you, as its sidebar row and board card say it: a state, its full label, and the word shown. */
function taskSignal(s: Session, now: number): { status: string; statusLabel: string; word: string } {
  const live = state.streams.get(s.id), answer = Boolean(live?.inputs.size);
  const status = live && (live.approvals.size || live.inputs.size) || s.status === 'waiting_approval' ? 'attention' : isRunning(s.id) && !teamHeld(s.id) ? 'running' : limitActive(s, now) ? 'limited' : FAILED_STATUS.has(s.status) ? 'failed' : '';
  const statusLabel = status === 'attention' ? answer ? 'Needs your answer' : 'Needs approval' : status === 'limited' ? `Usage limit · ${resetLabel(s.limitedUntil, now)}` : status === 'failed' ? s.status === 'interrupted' ? 'Interrupted' : 'Failed' : 'Running';
  // States that need you say so in a word; running shows its clock, the rest their age.
  const reset = status === 'limited' ? limitReset(s.limitedUntil, now) : '';
  const word = status === 'attention' ? answer ? 'Answer' : 'Approval' : status === 'failed' ? statusLabel : status === 'limited' ? (reset ? `Limited · ${reset}` : 'Limited') : '';
  return { status, statusLabel, word };
}
function renderNavigation(): void {
  pendingNavigation = undefined;
  refreshTeamRecency();
  queueMicrotask(() => tiles.refresh());
  // The crash notice's agents sentence goes once no task is left Interrupted.
  crashRecovery.tasksChanged();
  // Preserve the native drag source while agent updates arrive in the background.
  if (sidebarDragging) return;
  const now = Date.now();
  const projectFilter = $('#project-filter');
  const filterLabel = projectFilter.querySelector('[data-filter-label]')!;
  const filtered = projectOf(state.projectFilter);
  const filterName = filtered ? projectTitle(filtered) : 'All projects';
  if (filterLabel.textContent !== filterName) filterLabel.textContent = filterName;
  if (projectFilter.getAttribute('aria-description') !== filterName) {
    projectFilter.setAttribute('aria-description', filterName);
    projectFilter.dataset.tip = `Filter projects · ${filterName}`;
  }
  // A chosen project leads with its own icon.
  const filterIcon = filtered ? projectAppIcon(filtered.id, filterName) : '';
  const shownIcon = filterLabel.previousElementSibling;
  if ((shownIcon?.outerHTML ?? '') !== filterIcon) { shownIcon?.remove(); if (filterIcon) filterLabel.insertAdjacentHTML('beforebegin', filterIcon); }
  const filterField = $('#sidebar-filter') as HTMLInputElement;
  if (filterField.value !== state.query) filterField.value = state.query;
  filterField.parentElement!.classList.toggle('has-query', Boolean(state.query));
  const projectName = (s: Session) => projectTitle(projectOf(s.projectId));
  const sidebarSessions = listedSessions().filter(s => !botProjects.has(s.projectId));
  const inScope = sidebarSessions.filter(s => !state.projectFilter || s.projectId === state.projectFilter);
  const matching = inScope.filter(s => matchesFilter(s, state.query, projectName(s)));
  // Opening a thread (in view, with the window focused) clears its unread mark; settling one does too.
  const seen = unreviewed ?? (state.sessions.length ? unreviewed = readCollapsed(localStorage, UNREVIEWED_KEY) : new Set<string>());
  const reviewed = [...seen].filter(id => { const task = taskOf(id); return id === state.sessionId && transcriptVisible() && document.hasFocus() || (task ? taskStage(task) === 'completed' : state.sessions.length > 0); });
  if (reviewed.length) { for (const id of reviewed) seen.delete(id); saveUnreviewed(); }
  const failed = (s: Session) => FAILED_STATUS.has(s.status);
  // A held thread that starts running is held in Active from then on: after its run it stays there
  // while it is open, and goes to its folder once you open another thread, never back to (say)
  // the Settled section it was opened from.
  if (sectionHold && sectionHold.section !== 'active' && isRunning(sectionHold.id)) sectionHold = { ...sectionHold, section: 'active' };
  const order = taskComparator(sidebarSort.tasks), manual = sidebarSort.tasks === 'manual';
  const sections = sidebarSections({
    tasks: [...matching].sort(order), stage: taskStage,
    // Work that needs you: running or waiting, stopped by a usage limit, or failed while you were away.
    active: s => isRunning(s.id) || limitActive(s, now) || failed(s) && seen.has(s.id),
    selectedId: state.sessionId, hold: sectionHold?.id === state.sessionId ? sectionHold.section : undefined,
  });
  renderBots();
  const single = Boolean(state.projectFilter);
  // Every section uses the same row. The project filter already identifies a single project's tasks.
  const row = (s: Session, reorderable = false): string => {
    const p = projectOf(s.projectId);
    const project = isChatProject(p) ? 'Chat' : projectTitle(p) || 'Project';
    const agent = authorName(s.provider);
    const tile = single ? '' : projectAppIcon(s.projectId, project);
    const { status, statusLabel, word } = taskSignal(s, now);
    const unread = seen.has(s.id) && s.id !== state.sessionId;
    const indicator = status || (unread ? 'unread' : '');
    const label = status ? statusLabel : unread ? 'Unread' : '';
    const mark = indicator ? `<span class="task-indicator ${indicator}" role="img" aria-label="${escape(label)}"></span>` : '<span class="task-indicator" aria-hidden="true"></span>';
    const startedAt = state.streams.get(s.id)?.startedAt ?? s.lastPromptAt;
    const elapsed = status === 'running' && startedAt != null ? formatDuration(now - startedAt) : '';
    const last = activityAt(s);
    const age = elapsed || responseAge(last, now);
    // Only the reset suffix can collapse. The indicator and the task's name retain the full state.
    const [decision, reset] = word ? word.split(' · ') : [];
    const signal = word
      ? `<span class="task-status ${status}" aria-hidden="true">${escape(decision)}${reset ? `<span class="task-reset"> · ${escape(reset)}</span>` : ''}</span>`
      : `<span class="task-age${elapsed ? ' task-runtime' : ''}"${elapsed ? ` data-started-at="${startedAt}" title="Working for ${elapsed}"` : ` title="${lastActivity(s) == null ? 'Created' : 'Last message'}: ${escape(new Date(last).toLocaleString())}"`}>${age}</span>`;
    const link = s.pullRequest ?? s.issue;
    const linkLabel = link ? `${link.kind === 'pull' ? 'Pull request' : 'Issue'} #${link.number}: ${link.title}` : '';
    const linkMark = link ? `<span class="task-link ${link.kind === 'pull' ? 'pull' : 'issue'}" title="${escape(linkLabel)}">#${link.number}</span>` : '';
    const worktreeMark = (s.worktreePath ? `<span class="task-worktree" role="img" aria-label="Worktree" title="${escape(s.worktreePath)}">${icon('worktree')}</span>` : '')
      + (s.cloud ? `<span class="task-cloud" role="img" aria-label="Runs on ${escape(s.cloud.label)}" title="Runs on a ${escape(s.cloud.label)} cloud machine">${cloudIcon()}</span>` : '')
      + (s.remoteDevice ? `<span class="task-cloud task-remote" role="img" aria-label="Runs on ${escape(s.remoteDevice.name)}" title="Runs on ${escape(s.remoteDevice.name)}">${icon('monitor')}</span>` : '');
    const stage = taskStage(s), done = stage === 'completed';
    const selected = s.id === state.sessionId;
    const unreadable = unreadableFields(s);
    const savedFields = unreadable.length ? `Unreadable saved fields: ${unreadable.join(', ')}` : '';
    const location = s.cloud?.label ?? s.remoteDevice?.name;
    const summary = [agent, s.pinned && 'Pinned', label, done && 'Settled', !elapsed && age].filter(Boolean).join(' · ');
    const detail = escape([summary, s.worktreeBranch, s.worktreePath && `Worktree: ${s.worktreePath}`, location && `Runs on ${location}`, linkLabel, savedFields].filter(Boolean).join('\n'));
    // Keep the project on its own line in the native title and beside the agent in the shared tip.
    const heading = escape(`${s.title}\n${project}`);
    const tip = `${heading} · ${detail}${elapsed ? ` · ${elapsed}` : ''}`;
    const title = escape(s.title), id = escape(s.id), busy = isRunning(s.id) || configuringSession(s.id);
    // An explicit button name replaces its descendants. Keep the scheduled wake-up as its description.
    const wake = wakeGlyph(s.id).replace('<span ', () => `<span id="task-wake-${id}" `);
    const description = wake ? `aria-describedby="task-wake-${id}"` : 'aria-description="Shift+F10 opens task actions"';
    const button = `<button class="task-item task-oneline${selected ? ' selected' : ''}${unread ? ' unread' : ''}" data-action="select-task" data-id="${id}" data-activity="${activeTask(s, now) ? 'active' : 'inactive'}" draggable="true" data-reorderable="${reorderable}" data-pinned="${Boolean(s.pinned)}" tabindex="-1" ${reorderable ? 'aria-keyshortcuts="Alt+ArrowUp Alt+ArrowDown"' : ''} ${selected ? 'aria-current="page"' : ''} aria-label="${tip}" data-tip="${tip}" title="${heading}\n${detail}" ${description}>`;
    const pin = s.pinned ? `<span class="task-pin" role="img" aria-label="Pinned">${icon('pin')}</span>` : '';
    const projectLabel = `<span class="task-project">${escape(project)}</span>`;
    // Row actions sit beside the button. Keep the shortcut names stable and describe the agent separately.
    const agentLabel = escape(agent);
    const tick = busy ? '' : `<button class="task-action task-check${done ? ' checked' : ''}" data-action="${done ? 'sidebar-reopen' : 'sidebar-complete'}" data-task="${id}" tabindex="-1" aria-label="${done ? 'Reopen' : 'Settle'}: ${title}" aria-description="${agentLabel}" data-tip="${done ? 'Reopen' : 'Settle'}: ${title} · ${agentLabel}">${icon('check')}</button>`;
    // Key More so morph never reuses a live menu anchor for a newly available Settle button.
    const extra = `<button id="task-more-${id}" class="task-action task-more" data-action="sidebar-more" data-task="${id}" tabindex="-1" aria-haspopup="menu" aria-label="Task actions: ${title}" aria-description="${agentLabel}" data-tip="Task actions: ${title} · ${agentLabel}">${icon('more')}</button>`;
    return `<div class="task-row task-row-oneline" id="task-row-${id}" data-stage="${stage}">${button}<span class="task-line task-top" title="">`
      + `${providerLogo(s.provider, 'task-provider')}${tile}<span class="task-title">${title}</span>${worktreeMark}${linkMark}${pin}${projectLabel}${mark}${signal}${wake}`
      + `</span></button><span class="task-actions">${tick}${extra}</span></div>`;
  };
  const filtering = Boolean(state.query.trim());
  if (!filtering) searchFolds.clear();
  // Active and Finished fold independently. Only Finished is capped, in either project scope.
  const section = (key: 'active' | 'review', label: string) => {
    const tasks = sections[key], count = tasks.length;
    if (!count) return '';
    const open = filtering ? !searchFolds.has(key) : !collapsedSections.has(key);
    let content = '';
    if (open) {
      const expanded = state.expandedFolders.has(key);
      const rows = filtering || key === 'active' ? tasks : shownTasks(tasks, expanded, state.sessionId, sidebarSort.perProject);
      content = rows.map(s => row(s, key === 'review' && manual)).join('');
      if (key === 'review' && !filtering && (count > rows.length || expanded && count > sidebarSort.perProject)) {
        content += `<button class="folder-more" data-action="toggle-folder-more" data-project="review" tabindex="-1">${expanded ? 'Show less' : `Show ${count - rows.length} more`}</button>`;
      }
    }
    return `<section class="task-group sidebar-section ${key}-group" data-thread-group="${key}" aria-label="${label} tasks"><button class="group-heading section-heading section-fold" data-action="toggle-section" data-section="${key}" tabindex="-1" aria-expanded="${open}" aria-controls="${key}-tasks">${label}<span class="section-rule" aria-hidden="true"></span><span class="section-count">${count}</span>${icon('chevron')}</button><div id="${key}-tasks" class="task-list" ${open ? '' : 'hidden'}>${content}</div></section>`;
  };
  // While filtering, every match shows: closed sections open and limits lift, and a heading folds
  // only for this search (nothing is saved).
  const completedVisible = filtering ? !searchFolds.has('completed') : completedOpen;
  // The open (held) thread always shows, even past the first page, as in a folder.
  const completedRows = filtering ? sections.completed : shownTasks(sections.completed, false, state.sessionId, completedShown);
  const completedMore = sections.completed.length - completedRows.length;
  const completedSection = sections.completed.length
    ? `<section class="task-group sidebar-section completed-group" data-thread-group="completed" aria-label="Settled tasks"><button class="group-heading section-heading section-toggle" data-action="toggle-completed" tabindex="-1" aria-expanded="${completedVisible}" aria-controls="completed-tasks">${icon('chevron')}Settled<span class="section-count">${sections.completed.length}</span></button><div id="completed-tasks" class="task-list" ${completedVisible ? '' : 'hidden'}>${completedVisible ? completedRows.map(s => row(s)).join('') + (completedMore ? `<button class="folder-more" data-action="completed-more" tabindex="-1">Show ${Math.min(COMPLETED_PAGE, completedMore)} more</button>` : '') : ''}</div></section>` : '';
  // sidebarSections puts every unpinned task (including chats) in one of the three sections.
  const pinned = sections.rest.sort(compareManual);
  const pinnedGroup = pinned.length ? `<section class="task-group pinned-group" data-thread-group="pinned" aria-label="Pinned tasks"><div class="group-heading section-heading">Pinned<span class="section-count">${pinned.length}</span></div><div class="task-list">${pinned.map(s => row(s, true)).join('')}</div></section>` : '';
  let empty = '';
  if (!matching.length) {
    if (!userProjects().length) empty = projectsListed ? '<div class="sidebar-empty">Open a project to get started.</div>' : '';
    else if (filtering) empty = '<div class="no-tasks sidebar-no-match">No tasks match</div>';
    else if (single && filtered) empty = `<section class="task-group folder-group single-project" data-thread-group="project:${escape(filtered.id)}" data-project="${escape(filtered.id)}" aria-label="${escape(filterName)} tasks"><div class="task-list"><div class="no-tasks">No tasks yet</div></div></section>`;
  }
  const nav = $('#navigation');
  nav.setAttribute('aria-busy', String(orderingBusy));
  const selector = (button: HTMLElement) => ['id', 'action', 'project', 'section', 'task']
    .map(key => button.dataset[key] ? `[data-${key}="${CSS.escape(button.dataset[key])}"]` : '').join('');
  const focused = nav.contains(document.activeElement) ? document.activeElement as HTMLElement : null;
  const focusSelector = focused ? selector(focused) : '';
  const trigger = choiceMenuAnchor ?? pendingMenuOpen?.anchor;
  const anchor = trigger?.matches('.task-item, .task-more') && nav.contains(trigger) ? trigger : null;
  // These attributes belong to the pending or open menu, not the sidebar markup.
  const menuState = anchor ? [...anchor.attributes].filter(attr => ['aria-busy', 'aria-controls', 'aria-expanded'].includes(attr.name)) : [];
  morph(nav, matching.length ? pinnedGroup + section('active', 'Active') + section('review', 'Finished') + completedSection : empty, 6);
  if (anchor) {
    const replacement = nav.querySelector<HTMLElement>(selector(anchor));
    if (!replacement) closeChoiceMenu();
    else {
      // A move between sections can replace the button. Keep the menu's actual anchor and
      // transfer the new content and attributes, including additions and removals of wake-ups.
      if (replacement !== anchor) {
        for (const name of anchor.getAttributeNames()) if (!replacement.hasAttribute(name)) anchor.removeAttribute(name);
        for (const { name, value } of replacement.attributes) anchor.setAttribute(name, value);
        anchor.replaceChildren(...replacement.childNodes);
        replacement.replaceWith(anchor);
      }
      for (const { name, value } of menuState) anchor.setAttribute(name, value);
      nav.dispatchEvent(new Event('scroll'));
    }
  }
  // The list's scrollport ends where the docked Settled section starts, so rows never pass under it.
  const dock = nav.querySelector<HTMLElement>(':scope > .completed-group');
  if (dock !== settledDock) {
    settledResize.disconnect(); settledDock = dock;
    if (dock) settledResize.observe(dock); else nav.style.removeProperty('--settled-height');
  }
  // A row action that moved its task to another section hands focus to the task's row. Its tab stops read layout,
  // so unless focus is in the list (keyboard use, kept instant) they settle in the frame, after the thread's own work.
  syncNavigationFocus(nav);
  if (focusSelector) (nav.querySelector<HTMLElement>(focusSelector) ?? (focused?.dataset.task ? nav.querySelector<HTMLElement>(`.task-item[data-id="${CSS.escape(focused.dataset.task)}"]`) : null))?.focus({ preventScroll: true });
  renderBoardView();
  updateWorkTimer();
  window.clearTimeout(activityTimer);
  if (!document.hidden) {
    const expiry = Math.min(state.sessions.reduce((next, s) => activeTask(s, now) ? Math.min(next, lastActivity(s)! + ACTIVITY_WINDOW) : next, Infinity));
    if (Number.isFinite(expiry)) activityTimer = window.setTimeout(renderNavigation, Math.min(2147483647, Math.max(1, expiry - now)));
  }
}
function scheduleNavigation(): void {
  if (navigationFrame || document.hidden) return;
  navigationFrame = requestAnimationFrame(() => { navigationFrame = 0; if (!document.hidden) renderNavigation(); });
}
/** `urgent`: an approval or agent question came or went; its sidebar badge draws in the next frame even while the
 *  reader types (deltas and recency still wait for a pause). */
let urgentNavigation = false;
function scheduleStreamNavigation(urgent = false): void {
  if (urgent && !urgentNavigation) { urgentNavigation = true; window.clearTimeout(streamNavigationTimer); streamNavigationTimer = 0; }
  if (streamNavigationTimer || navigationFrame || document.hidden) return;
  const at = performance.now();
  const quietIn = !urgentNavigation && typingRecently(at) ? 500 : 0;
  const nextUpdateIn = state.streams.size > 1 && !urgentNavigation ? STREAM_NAVIGATION_MS - (at - lastStreamNavigationAt) : 0;
  const delay = Math.max(quietIn, nextUpdateIn);
  if (delay > 0) {
    streamNavigationTimer = window.setTimeout(() => { streamNavigationTimer = 0; scheduleStreamNavigation(); }, delay);
    return;
  }
  navigationFrame = requestAnimationFrame(() => {
    navigationFrame = 0;
    if (document.hidden) return;
    const now = performance.now();
    if (!urgentNavigation && typingRecently(now)) { scheduleStreamNavigation(); return; }
    urgentNavigation = false;
    lastStreamNavigationAt = now;
    renderNavigation();
  });
}
/** The thread shows full width in the conversation view, and as a side panel beside the board or GitHub. */
function transcriptVisible(): boolean { return !document.hidden && (state.view === 'conversation' || state.boardPanel); }
function responseAge(timestamp: number, now: number): string {
  const minutes = Math.max(0, Math.floor((now - timestamp) / 60000));
  return minutes < 1 ? 'now' : minutes < 60 ? `${minutes}m` : minutes < 1440 ? `${Math.floor(minutes / 60)}h` : `${Math.floor(minutes / 1440)}d`;
}
function renderHeader(keepComposerContext = false): void {
  renderBoardView();
  syncProgressPip();
  syncColabPip();
  const p = project();
  terminalPanel.select(p ? workspaceContext() : undefined, p ? projectTitle(p) : '');
  projectRunner.paint();
  const fresh = newTaskView(), bot = botForThread(), chat = chatTask(session());
  syncNewTaskPage();
  $('.conversation-pane').classList.toggle('channel-thread', Boolean(state.sharedChannelId));
  document.body.classList.toggle('shared-channel-thread', Boolean(state.sharedChannelId));
  if (state.sharedChannelId) {
    const channel = state.sharedChannelDetail;
    $('#breadcrumb').innerHTML = `<button class="channel-back" data-action="close-shared-channel" aria-label="Back to conversation">${icon('chevron')}</button><span>${escape(channel ? `#${channel.name}` : 'Shared channel')}</span>`;
    return;
  }
  // A chat has no project: no project bar, deploy or run script.
  document.body.classList.toggle('chat-thread', chat);
  $('.conversation-pane').classList.toggle('bot-thread', Boolean(bot));
  const crumb = bot ? botCrumb(bot) : chat ? `${icon('chat')}<span>Chat</span>` : p && !fresh ? `${icon('folder')}<button data-action="select-project" data-id="${escape(p.id)}">${escape(projectTitle(p))}</button>` : '';
  if (!showsHtml($('#breadcrumb'), crumb)) $('#breadcrumb').innerHTML = crumb;
  const s = session(), bar = document.querySelector<HTMLElement>('#composer-area .composer-context');
  if (s && bar && !keepComposerContext) {
    const markup = contextBarHtml(s, fresh);
    // A menu opening from the bar keeps its anchor; replacing it mid-open would cancel the menu.
    if (!showsHtml(bar, markup, true) && !bar.querySelector('[aria-expanded="true"]') && !(pendingMenuOpen && bar.contains(pendingMenuOpen.anchor))) {
      const focused = s.draft && focusedDraftButton(bar);
      bar.outerHTML = markup;
      if (focused && document.activeElement === document.body) document.querySelector<HTMLElement>(`#composer-context ${focused}`)?.focus({ preventScroll: true });
    }
  }
}
/** The composer's context row. A linked PR or issue shows its state as a dot, so the state also goes in its tooltip. */
function contextBarHtml(s: Session, fresh: boolean): string {
  let markup = worktrees.contextBar(s, fresh).replace('<div class="composer-context', '<div id="composer-context" class="composer-context');
  // While git status loads, a quiet placeholder holds the branch chip's place so nothing shifts when it arrives.
  if (!s.remoteDevice && !s.worktreePath && !state.git && state.inspectorLoading && !markup.includes('branch-chip')) {
    markup = markup.replace(/(<span class="composer-local"[\s\S]*?<\/span><\/span>)/, `$1<span class="branch-chip branch-chip-pending" aria-hidden="true">${icon('branch')}<span class="branch-chip-name"></span></span>`);
  }
  if (!markup.includes('link-chip-state')) return markup;
  const template = document.createElement('template'); template.innerHTML = markup;
  template.content.querySelectorAll<HTMLElement>('.link-chip').forEach(chip => {
    const value = chip.querySelector('.link-chip-state')?.textContent ?? '';
    if (value) chip.title = `${value[0].toUpperCase()}${value.slice(1)} · ${chip.title}`;
  });
  return template.innerHTML;
}
/** What the empty prompt invites: a task, or a message to the bot whose thread this is. */
function composerPlaceholder(): string { const bot = botForThread(); return bot ? `Message ${bot.name}…` : chatTask(session()) ? 'Ask anything…' : newTaskView() ? 'What\'s the task?' : 'Ask for follow-up changes…'; }
/** A bot thread's header: who you're talking to, where the thread comes from, and its settings. */
function botCrumb(bot: import('./bots').Bot): string {
  const s = session();
  const working = state.sessions.some(task => task.projectId === bot.projectId && isRunning(task.id));
  // Channel threads and scheduled work name where they come from; the bot's own chat needs no label.
  const where = s && s.id !== bot.desktopSession ? s.title.split(' · ').slice(1).join(' · ') : '';
  const next = s && isRunning(s.id) ? botThread.nextModel(s.id) : undefined;
  return botThread.crumbHtml(bot, { where, status: bot.paused ? 'Paused' : working ? 'Working' : 'Ready', nextModel: s && next ? { running: modelLabel(s), next: next.label } : undefined });
}
/** Where a turn's spawned workers appear: right after what the architect said in that turn. */
function workerSlot(turn: TranscriptTurn, sessionId: string, topLevel = false): string {
  const start = topLevel ? turn.user?.createdAt ?? turn.coordination?.createdAt : turnWorkerStart(turn);
  // Each card carries a hidden slot so a team can arrive after the card draws. Chat rows add a slot only with a team.
  return start !== undefined && (!topLevel || teams.get(sessionId)) ? `<div class="team-progress-slot" data-turn-start="${start}" hidden></div>` : '';
}
const turnWorkerStart = (turn: TranscriptTurn): number | undefined => turn.workerStart ?? turn.user?.createdAt ?? turn.coordination?.createdAt;
/** Each spawned worker shows in the turn it was spawned in; while that turn is still running,
 *  it follows the live activity at the end of the thread. */
function refreshTeamProgress(): void {
  const transcript = document.getElementById('transcript');
  if (!transcript) return;
  const chatRows = Boolean(botForThread());
  const liveHost = transcript.querySelector<HTMLElement>(chatRows ? '#team-progress-host' : '.turn-card #team-progress-host');
  const team = teams.get(state.sessionId), workers = team?.workers ?? [];
  const slots = [...transcript.querySelectorAll<HTMLElement>(chatRows ? '.team-progress-slot' : '.turn-card .team-progress-slot')].reverse();
  const placed = new Map<HTMLElement, typeof workers>(slots.map(slot => [slot, []]));
  if (liveHost) placed.set(liveHost, []);
  const startedAt = workerLiveStart(state.sessionId);
  for (const worker of workers) {
    const slot = slots.find(slot => Number(slot.dataset.turnStart) <= worker.createdAt);
    const live = startedAt !== undefined && worker.createdAt >= startedAt;
    // A worker older than the drawn window takes its place once that turn is drawn.
    if (!slot && !live && transcriptView.view.first !== null && transcriptView.view.sessionId === state.sessionId) continue;
    const host = (live ? liveHost : undefined) ?? slot ?? slots.at(-1) ?? liveHost;
    if (host) placed.get(host)!.push(worker);
  }
  const asking = (sessionId: string) => architectView?.needsInput(sessionId) ?? false;
  for (const [host, shown] of placed) updateTeamProgress(host, team, state.providers, shown, asking);
}
const workerLiveStart = (sessionId: string): number | undefined => (state.streams.get(sessionId) ?? finishingStreams.get(sessionId)?.stream)?.startedAt;
/** A turn's change card, or nothing when the snapshot has nothing to report. */
function changesRow(sessionId: string, changes: TurnChanges | undefined): string {
  // A remote task's diffs live on its computer; their review and commit actions would act on this one.
  const card = changes && !state.sessions.find(task => task.id === sessionId)?.remoteDevice ? renderTurnChanges(sessionId, changes, sessionId === state.sessionId && projectRunner.available()) : '';
  return card ? `<div class="turn-changes-row">${card}</div>` : '';
}
/** The turn card's footer, under the same rule as changesRow. */
function changesFoot(sessionId: string, changes: TurnChanges | undefined): string {
  return changes && !state.sessions.find(task => task.id === sessionId)?.remoteDevice ? turnChangesFoot(sessionId, changes, sessionId === state.sessionId && projectRunner.available()) : '';
}
/** A saved turn: the user's bubble, then one card (header and trace, the reply, the changes).
 * Bot threads keep their chat rows (bot-thread.ts decorates direct children of the transcript). */
/** A thread's read-only view in a tile: the same turn cards, plus what is streaming. Rows redraw only when the saved
 *  messages change, so a stream's ticks touch just its live card. */
function drawTile(id: string, rows: HTMLElement, scroller: HTMLElement): void {
  const finishing = finishingStreams.get(id);
  const page = tilePages.get(id) ?? threadPages.get(id) ?? (finishing ? { messages: [], hasOlder: false } : undefined);
  if (!tilePages.has(id) && !finishing) void (async () => {
    if (state.streams.has(id)) await reportVisibleSessions();
    return call<MessagePage>('get_messages', { sessionId: id });
  })().then(fresh => {
    if (!rows.isConnected || tilePages.has(id) || finishingStreams.has(id)) return;
    hydrateThreadLive(id, fresh);
    tilePages.set(id, { messages: fresh.messages, hasOlder: fresh.hasOlder }); drawTile(id, rows, scroller);
  }).catch(error => {
    if (!rows.isConnected || tilePages.has(id) || finishingStreams.has(id)) return;
    report(error);
    // The live card must still show: the page this view already has stands in for the one that failed.
    const known = threadPages.get(id);
    if (known) { tilePages.set(id, known); drawTile(id, rows, scroller); }
  });
  if (!page) return;
  tagDesignOwner(rows, state.sessions.find(task => task.id === id));
  // Until the fresh page is in, the saved rows stay alone: a wake's exchange joins its live card only once its message is known.
  const live = finishing?.stream ?? (tilePages.has(id) ? state.streams.get(id) : undefined);
  let messages = page.messages;
  if (live) messages = liveVisibleMessages(messages, live);
  const key = `${messages.length}:${messages.at(-1)?.id ?? ''}:${live ? 'live' : ''}:${hiddenErrorsRevision}`;
  const previous = tileMessages.get(rows);
  // A refreshed page can have identical IDs and previews but different deferred output.
  const refreshed = previous?.source !== page.messages;
  tileMessages.set(rows, { source: page.messages, messages });
  if (refreshed || rows.dataset.key !== key) {
    if (previous) releaseTileReply(rows);
    const switches = captureAccountSwitches(rows);
    rows.dataset.key = key;
    const thread = { messages: page.messages, provider: taskOf(id)?.provider ?? state.defaultProvider };
    const turns = cardTurns(messages);
    const { saved, earlier } = live ? splitLiveExchange(turns) : { saved: turns, earlier: undefined };
    const env = markupEnv(id, false, thread);
    const { from, added } = tileWindows.draw(rows, saved, turn => savedTurnHtml(turn, id, false, env, thread), `${earlier ? turnLeadHtml(earlier, thread) : ''}<div class="thread-mirror-live" data-earlier-ms="${earlier?.durationMs ?? 0}">${live ? tileLiveCard(earlier, id, thread) : ''}</div>`, () => restoreAccountSwitches(rows, switches));
    rows.querySelectorAll('[id]').forEach(node => node.removeAttribute('id'));
    const byId = new Map(messages.map(message => [String(message.id), message]));
    // Only what was just drawn, the live card included: kept rows already hold their formatted text.
    for (const node of added) if (node instanceof Element) node.querySelectorAll<HTMLElement>('[data-markdown]').forEach(target => { const message = byId.get(target.dataset.markdown!); if (message) void markdown(target, message.content, scroller).catch(report); });
    if (refreshed && previous) rows.querySelectorAll<HTMLDetailsElement>('details[open][data-tool-msg-id]').forEach(fillToolBody);
    watchReplies(added);
    if (from > 0 && windowShort(scroller.scrollHeight, scroller.clientHeight)) tileWindows.showMore(id, rows, scroller);
  }
  const slot = rows.querySelector<HTMLElement>('.thread-mirror-live');
  if (!slot) return;
  if (!live) { slot.replaceChildren(); return; }
  let failed = slot.querySelector('.tile-handoff-error');
  if (finishing?.error) {
    if (!failed) { failed = document.createElement('p'); failed.className = 'tile-handoff-error'; slot.append(failed); }
    failed.textContent = `Couldn't load the saved response. Open this thread to retry. ${finishing.error}`;
  } else failed?.remove();
  paintAccountSwitches(slot.querySelector<HTMLElement>('.live-account-switches')!, live.accountSwitches);
  const records = liveToolRecords(live);
  slot.querySelector<HTMLElement>('.turn-activity-label')!.innerHTML = records.length ? foldedLabelHtml(records) : 'Thinking';
  slot.querySelector<HTMLElement>('.thread-mirror-time')!.innerHTML = timeHtml(Date.now() - live.startedAt + Number(slot.dataset.earlierMs), true);
  const reply = slot.querySelector<HTMLElement>('.turn-card-reply')!;
  const text = live.text;
  reply.hidden = !text;
  if (text) paintTileReply(reply.querySelector<HTMLElement>('.message-content')!, scroller, text, live.bodyEpoch ??= {}, live.bodyWritten);
  else releaseTileReply(rows);
}
/** Board cards in a transcript read their own thread's boards (design-board-embed.ts `boardOwner`), never the
 *  focused thread's checkout. A remote or cloud-agent task's boards live on that machine: an empty project id says so. */
function tagDesignOwner(container: HTMLElement, owner: Session | undefined, reverify = false): void {
  if (!owner) {
    galleryCheckoutReaders.delete(container);
    delete container.dataset.checkoutId;
    container.removeAttribute('data-local-checkout');
    for (const name of Object.values(OWNER_ATTRIBUTES)) container.removeAttribute(name);
    return;
  }
  const local = !owner.remoteDevice && !owner.cloud;
  const checkout = local && (owner.worktreePath || state.projects.find(item => item.id === owner.projectId)?.path);
  const needsReader = reverify || container.getAttribute(OWNER_ATTRIBUTES.session) !== owner.id
    || container.getAttribute(OWNER_ATTRIBUTES.project) !== owner.projectId
    || container.getAttribute(OWNER_ATTRIBUTES.checkout) !== checkout;
  if (checkout) container.setAttribute('data-local-checkout', 'true'); else container.removeAttribute('data-local-checkout');
  container.setAttribute(OWNER_ATTRIBUTES.project, local ? owner.projectId : '');
  container.setAttribute(OWNER_ATTRIBUTES.session, owner.id);
  container.setAttribute(OWNER_ATTRIBUTES.checkout, checkout || '');
  if (!checkout || needsReader) {
    galleryCheckoutReaders.delete(container);
    delete container.dataset.checkoutId;
  }
  if (!checkout || galleryCheckoutReaders.has(container)) return;
  let pending: Promise<string | undefined> | undefined;
  const read = () => {
    const known = container.dataset.checkoutId;
    if (known) return Promise.resolve(known);
    // Verify lazily and share the probe across a gallery's images.
    pending ??= call<{ checkoutId?: string }>('design_canvas_read', { projectId: owner.projectId, sessionId: owner.id })
      .then(snapshot => {
        if (!snapshot.checkoutId || galleryCheckoutReaders.get(container) !== read) return undefined;
        container.dataset.checkoutId = snapshot.checkoutId;
        return snapshot.checkoutId;
      })
      .finally(() => { pending = undefined; });
    return pending;
  };
  galleryCheckoutReaders.set(container, read);
}
/** A rendered row may outlive the thread's selection while loading or in the row cache. */
function tagTranscriptRows(nodes: Iterable<ChildNode>, owner: Session | undefined): void {
  if (!owner) return;
  for (const node of nodes) if (node instanceof HTMLElement) tagDesignOwner(node, owner);
}
/** Re-tags the main transcript, agents flyout, and every open background thread tile from current session/project state. */
function retagDesignOwners(): void {
  const open = state.sharedChannelId ? undefined : session();
  const transcript = $('#transcript');
  if (!transcriptHold && open?.id === transcript.getAttribute(OWNER_ATTRIBUTES.session)) {
    tagDesignOwner(transcript, open, true);
    for (const row of transcript.children) {
      if (row instanceof HTMLElement && row.getAttribute(OWNER_ATTRIBUTES.session) === open?.id) tagDesignOwner(row, open, true);
    }
  }
  tagDesignOwner($('#agents-flyout'), open, true);
  document.querySelectorAll<HTMLElement>('.thread-tile[data-tile] .thread-mirror-rows').forEach(rows => {
    const id = rows.closest<HTMLElement>('.thread-tile[data-tile]')?.dataset.tile;
    if (id) tagDesignOwner(rows, state.sessions.find(task => task.id === id), true);
  });
}
/** A checkout may have changed without a design-changed event, or at the same path. */
function refreshCheckoutDesign(projectId?: string): void {
  retagDesignOwners();
  design.refreshBoardEmbeds(undefined, projectId);
  void design.syncThreadTab();
  design.refresh();
}
/** What each tile view has drawn, and the steps that draw more of it (transcript-view.ts). */
const tileMessages = new WeakMap<HTMLElement, { source: readonly Message[]; messages: readonly Message[] }>();
const tileWindows = mountTileWindows<TranscriptTurn>({
  redraw: (id, rows, scroller) => drawTile(id, rows, scroller), turnIds, messagesOf: turns => turnsMessages(turns), fillToolBody: tool => fillToolBody(tool), report,
});
/** A tile's live card: its read-only header and reply, with the exchange a wake continues folded between them. */
function tileLiveCard(earlier: TranscriptTurn | undefined, sessionId: string, thread: Thread): string {
  const tools = earlier?.activity.flatMap(message => { const tool = message.role === 'tool' ? decodeToolActivity(message.content) : undefined; return tool ? [tool] : []; }) ?? [];
  const trace = earlier?.activity.length ? activityHtml(earlier.key, tools.length ? foldedLabelHtml(tools) : 'Earlier in this turn', `<div class="live-earlier">${savedActivityHtml(earlier.activity, activityExpanded(), thread)}</div>`) : '';
  return `<section class="turn-card is-live"><div class="turn-card-head"><span class="turn-activity-label"></span><span class="thread-mirror-time"></span></div>${trace}<div class="turn-card-reply ds-card-inner"><article class="message agent-message"><div class="message-content markdown"></div></article></div>${earlier ? cardErrorsHtml(earlier, sessionId) + dismissedNoteHtml(earlier) + cardFootHtml(sessionId, earlierChangeSets(earlier)) : ''}</section>${earlier ? notesHtml(earlier, thread) : ''}<div class="live-account-switches"></div>`;
}
/** A wake's earlier rows in the live trace: one closed line, so the card does not grow as the wake starts. */
function liveEarlierFold(earlier: TranscriptTurn, tools: ToolActivity[]): string {
  return `<details class="live-earlier" data-earlier-key="${escape(earlier.key)}"${wakeOpenTraces.has(earlier.key) ? ' open' : ''}><summary class="tool-group-summary">${tools.length ? foldedLabelHtml(tools) : 'Earlier in this turn'}${icon('chevron')}</summary><div class="tool-group-body">${savedActivityHtml(earlier.activity)}</div></details>`;
}
/** What stands above a turn's card: the user's bubble, a handoff, or a coordination label with no earlier card to join. */
function turnLeadHtml(turn: TranscriptTurn, thread = shownThread()): string {
  return (turn.user ? messageHtml(turn.user, false, true, thread) : '') + (turn.handoff ? messageHtml(turn.handoff, false, true, thread) : '') + (turn.coordination ? renderCoordination(turn.coordination) : '');
}
const notesHtml = (turn: TranscriptTurn, thread: Thread): string => turn.notes.map(message => messageHtml(message, false, true, thread)).join('');
const cardErrorsHtml = (turn: TranscriptTurn, sessionId: string): string => savedErrorsHtml(turn.errors, turn.key, sessionId, 'turn-card-errors');
const earlierChangeSets = (turn: TranscriptTurn): TurnChanges[] => [...(turn.earlierChanges ?? []), ...(turn.changes ? [turn.changes] : [])];
/** A card's one footer: a single run's snapshot as it is, several runs of a merged exchange combined (combineChanges). */
function cardFootHtml(sessionId: string, changes: TurnChanges[]): string {
  const shown = changes.filter(set => set.attributed && set.files.length);
  return shown.length > 1 ? changesFoot(sessionId, combineChanges(shown)) : shown[0] ? changesFoot(sessionId, shown[0]) : '';
}
/** Each saved turn's markup in the open thread, kept while nothing it is drawn from changed, so a redraw compares
 *  strings rather than rebuilding every drawn card. Keyed by the turn's first message: the turn is the same while it
 *  holds the same message objects (saved messages are never edited in place, and a pending one, id <= 0, is never kept)
 *  and `markupEnv` (everything else the markup reads) is unchanged. RULE: a new input to turnHtml or what it calls goes
 *  into `parts` or `markupEnv` (tests/transcript-markup.test.mjs flags any change to turnHtml's code). */
const turnMarkup = markupCache<Message>();
/** What every saved turn's markup reads from outside the app's state (transcript-host.ts markupShared). */
const turnInputs = markupShared();
/** What a turn's markup reads besides its own messages; computed once per draw. `thread` is a tile's (the open thread's otherwise). */
function markupEnv(sessionId: string, chatRows: boolean, thread = shownThread()): string {
  const task = state.sessions.find(item => item.id === sessionId);
  // A later handoff names the harness of every reply before it (historicalProvider).
  // Whether the thread is the open one: only its changes cards act (changesRow, changesFoot); a tile of it does not.
  // Which error row (if any) offers Retry (errorRowHtml): a new prompt or a started run redraws the rows that carried it.
  // The project or worktree path a failed card's forced isolation hint reads (tool-activity.ts tracePath).
  return JSON.stringify([sessionId, sessionId === state.sessionId, workspacePath(), chatRows, thread.provider, task?.remoteDevice?.id ?? '', chatRows && Boolean(teams.get(sessionId)), activityExpanded(), state.view === 'board', projectRunner.available(), lastHandoff(thread.messages), state.providers.length, schedulesVersion(), retryTargetId(sessionId) ?? '', ...turnInputs.inputs()]);
}
/** A saved turn's markup, from turnMarkup when it still holds: the open thread's, or a tile's with its `thread`. */
function savedTurnHtml(turn: CardTurn, sessionId: string, chatRows: boolean, env: string, thread?: Thread): string {
  const messages = turnMessages(turn);
  const head = messages.find(Boolean);
  if (!head || (!thread && sessionId !== state.sessionId) || messages.some(message => message && message.id <= 0)) return turnHtml(turn, sessionId, chatRows, thread);
  const parts = [...messages, ...(turn.timeline ?? []), turn.changes, ...(turn.earlierChanges ?? []), turn.key, turn.durationMs, turn.estimated, turn.workerStart, state.providers, replyOpen(turn.key), turn.workersOnly, turn.dismissedErrors, turn.errorsDismissed, errorsOpenKey(turn, sessionId), computerRedrawn(messages)];
  return turnMarkup(head, parts, env, () => turnHtml(turn, sessionId, chatRows, thread));
}
/** Computer rows drawn before their wording loaded are generic: once it loads, only the turns holding a computer call
 *  miss the markup cache (one redraw each), not the whole window. holdsComputerCall scans each message once. */
const computerRedrawn = (messages: readonly (Message | undefined)[]): boolean => computerDrawnEarly() && computerTraceReady()
  && messages.some(holdsComputerCall);
/** Which of a saved turn's error rows are expanded (errorRowHtml reads openErrors and openLiveErrors): part of what
 *  its cached markup depends on (savedTurnHtml). */
const errorsOpenKey = (turn: TranscriptTurn, sessionId: string): string => turn.errors.length ? groupErrors(turn.errors).map(group => openErrors.has(`${turn.key}|${group.key}`) || liveErrorOpen(group, sessionId, false) ? '1' : '0').join('') : '';
/** A turn with no work to show unless it has a team assignment. */
const cardless = (turn: ShownTurn): boolean => !turn.activity.length && !turn.final && !turn.errors.length && !turn.errorsDismissed
  && !earlierChangeSets(turn).some(set => set.attributed && set.files.length);
type CardTurn = ShownTurn & { workersOnly?: boolean };
/** An architect can spawn workers without leaving a saved trace or reply. Give those turns a card when needed. */
function withWorkerCards(turns: CardTurn[], sessionId: string): CardTurn[] {
  const workers = teams.get(sessionId)?.workers ?? [];
  if (!(workers.length || turns.some(turn => turn.workersOnly)) || !turns.some(turn => cardless(turn) && turnWorkerStart(turn) !== undefined)) return turns;
  const newestFirst = [...turns].reverse();
  const startedAt = workerLiveStart(sessionId), workerTurns = new Set<CardTurn>();
  for (const worker of workers) {
    if (startedAt !== undefined && worker.createdAt >= startedAt) continue;
    const turn = newestFirst.find(turn => (turnWorkerStart(turn) ?? Infinity) <= worker.createdAt);
    if (turn && cardless(turn)) workerTurns.add(turn);
  }
  return turns.map(turn => {
    const workersOnly = workerTurns.has(turn);
    return workersOnly === Boolean(turn.workersOnly) ? turn : { ...turn, workersOnly };
  });
}
function turnHtml(turn: CardTurn, sessionId: string, chatRows: boolean, thread = shownThread()): string {
  const lead = turnLeadHtml(turn, thread);
  const notes = notesHtml(turn, thread);
  if (chatRows) return lead + (turn.activity.length ? savedTurnActivity(turn.key, turnLabel(turn.durationMs, turn.estimated), turn.activity, thread) : '') + savedErrorsHtml(turn.errors, turn.key, sessionId) + dismissedNoteHtml(turn) + (turn.final ? messageHtml(turn.final, turn.activity.some(message => message.role === 'tool'), true, thread) : '') + notes + workerSlot(turn, sessionId, true) + changesRow(sessionId, turn.changes);
  if (cardless(turn) && !turn.workersOnly) return lead + notes;
  return lead + turnCardHtml(turn, sessionId, thread) + notes;
}
function turnCardHtml(turn: TranscriptTurn, sessionId: string, thread: Thread): string {
  const decoded = turn.activity.map(message => message.role === 'tool' ? decodeToolActivity(message.content) : undefined);
  const tools = decoded.filter((tool): tool is ToolActivity => Boolean(tool)), steps = decoded.every(Boolean);
  const time = timeHtml(turn.durationMs);
  const label = tools.length ? foldedLabelHtml(tools) : escape(turn.final ? 'Replied' : turn.errors.length || (turn as ShownTurn).errorsDismissed ? 'Stopped' : 'Worked');
  const head = turn.activity.length
    ? activityHtml(turn.key, label, savedActivityHtml(turn.activity, steps || activityExpanded(), thread, true), { steps, meta: time })
    : `<div class="turn-card-head"><span class="turn-activity-label">${label}</span>${time}</div>`;
  const final = turn.final;
  const reply = final ? replyHtml(messageHtml(final, true, false, thread), turn.key, messageActionsHtml(final.sessionId, final.id, final.id > 0), false, String(final.id)) : '';
  return `<section class="turn-card" data-turn-card="${escape(turn.key)}">${head}${reply}${workerSlot(turn, sessionId)}${cardErrorsHtml(turn, sessionId)}${dismissedNoteHtml(turn)}${cardFootHtml(sessionId, earlierChangeSets(turn))}</section>`;
}
/** On a first visit, the previous thread's rows stay (inert, opaque hold) for at most
 *  TRANSCRIPT_HOLD_MS while the page loads; then the loading line takes over at once. */
const TRANSCRIPT_HOLD_MS = 150;
/** Whether the open thread's chat rows were drawn with a team. */
let rowsTeam = false;
/** The open thread's team became known (or went) after its rows drew: rows whose markup depends on it redraw (drawRows
 *  keeps the rest); otherwise the workers just move into their slots. */
function syncTeamRows(): void {
  if (transcriptRows === state.sessionId) {
    const turns = transcriptView.view.turns;
    if (botForThread() ? rowsTeam !== Boolean(teams.get(state.sessionId)) : withWorkerCards(turns, state.sessionId).some((turn, index) => turn !== turns[index])) {
      renderTranscript();
      return;
    }
  }
  refreshTeamProgress();
}
let transcriptRows: string | undefined, transcriptHold: { expired: boolean; timer: number } | undefined;
function holdTranscript(transcript: HTMLElement, id: string, rows: string | undefined): boolean {
  if (transcriptHold) { if (transcriptHold.expired) return false; transcriptRows = rows; return true; }
  if (!rows || rows === id || !holdDim(transcript)) return false;
  transcriptHold = { expired: false, timer: window.setTimeout(() => { if (transcriptHold) { transcriptHold.expired = true; renderTranscript(); } }, TRANSCRIPT_HOLD_MS) };
  transcriptRows = rows;
  return true;
}
function releaseTranscriptHold(transcript: HTMLElement, settle: boolean): void {
  if (!transcriptHold) return;
  clearTimeout(transcriptHold.timer); transcriptHold = undefined;
  releaseHold(transcript, settle);
}
/** What a reader had set in a row: its folds, change cards and open account notes. */
type RowViews = { turns: TurnView[]; groups: ToolGroupView[]; tools: Map<string, ToolView>; changes: Map<string, boolean>; notes: AccountSwitchView[] };
/** What the reader set in a row; undefined for a row they never touched, which redraws as it was. */
const rowViewsKept = rowViews<RowViews>(transcriptScroller, roots => ({
  turns: roots.flatMap(root => captureTurns(root)), groups: roots.flatMap(captureToolGroups),
  tools: new Map(roots.flatMap(root => [...captureTools(root)])), changes: new Map(roots.flatMap(root => [...captureChangeCards(root)])),
  notes: roots.flatMap(root => root.matches('details[data-account-switch]') ? [{ node: root as HTMLDetailsElement, focused: false }] : captureAccountSwitches(root)).filter(note => note.node.open),
}), (root, views) => { restoreTurns(root, views.turns); restoreToolGroups(root, views.groups); restoreChangeCards(root, views.changes); restoreTools(root, views.tools); });
const captureRowViews = rowViewsKept.capture, restoreRowViews = rowViewsKept.restore;
const turnsMessages = (turns: readonly TranscriptTurn[], all = false): (Message | undefined)[] => turns.flatMap(turn => [all || !lazyReply(turn) ? turn.final : undefined, ...turn.activity]);
/** What the transcript has drawn, and the steps that widen and narrow it (transcript-view.ts). */
const transcriptView = mountTranscriptView<TranscriptTurn, RowViews>({
  scroller: transcriptScroller,
  openId: () => state.sessionId,
  drawsWhole: () => Boolean(botForThread()),
  elsewhere: () => Boolean(state.sharedChannelId),
  visible: transcriptVisible,
  savedTurns: sessionId => shownTurns(sessionId, false).saved,
  turnIds,
  messagesOf: (turns, all) => turnsMessages(turns, all),
  markup: sessionId => { const env = markupEnv(sessionId, false); return turn => savedTurnHtml(turn, sessionId, false, env); },
  captureViews: captureRowViews,
  restoreViews: restoreRowViews,
  prepare: (fragment, back, turns) => {
    const swaps = restoreAccountSwitches(fragment, back.flatMap(views => views?.notes ?? []));
    tagTranscriptRows(fragment.children, session());
    // Only this slice can own Markdown in the fragment. Indexing the entire
    // loaded history here multiplies the cost by the number of scroll steps.
    paintSavedMarkdown(fragment, turns.flatMap(turnMessages), new Map(), workspaceContext(), followTranscript, transcriptScroller);
    return swaps;
  },
  redrawRow,
  rowsChanged: workersOnly => { refreshTeamProgress(); if (!workersOnly) decorateTranscript(); scrollIndicator?.sync(); },
  watch: (nodes, defer) => measureReplies(nodes, defer),
  // A restore of ours (a step, a trim, a far row laying out) moves rows under the reading line: the rail's tick follows.
  placed: top => { noteTranscriptTop(top); scrollIndicator?.syncScroll(); },
  trimBlocked: () => transcriptGap() > 2 || Boolean(tailRoom) || isTailBridging() || Boolean(followFrame) || threadFind.isOpen() || userScrolling || smoothScroller.isActive() || Boolean(jumpAbort),
  findInput: () => document.querySelector<HTMLInputElement>('.thread-find input'),
  findCount: (turn, query) => turnMatches(turn, query),
  prepareCounts: (turns, signal) => findCounts.prepare(turns, signal),
  deferredReplies: () => lazyReplies.pending().map(el => ({ role: 'assistant', content: savedMarkdownSources.get(el) ?? '' })),
  paintDeferred: (source?: string) => source !== undefined ? lazyReplies.flushSource(source) : lazyReplies.flush(el => markdownCache.get(savedMarkdownSources.get(el) ?? '') !== undefined),
  // A step up waits while a wheel or touch gesture coasts well clear of the top: drawing it would end the momentum.
  deferCommit: () => userScrolling && transcriptScroller.scrollTop > 600,
  // Off-screen above-viewport far-row reveals wait until the scroll gesture settles, then flush in endUserScroll.
  deferAboveReveal: () => userScrolling,
  // A page that failed is asked for again only by the reader scrolling, never by every redraw.
  fetchOlder: () => { if (state.messages.find(message => message.id > 0)?.id !== olderFailedAt) void loadOlderMessages(true, false); },
  report,
});
/** A typed prompt as the reader wrote it, without the context blocks attached to it. */
const typedPrompt = (message: Message | undefined): string | undefined => message ? contextBlocks(message.content).typed || message.content : undefined;
/** The saved turns' summaries, worked out once per window (the rail asks on every scroll frame). */
let savedSummaryCache: { turns: readonly TranscriptTurn[]; summaries: ScrollTurnSummary[] } | undefined;
function savedTurnSummaries(turns: readonly TranscriptTurn[], ids: readonly (readonly string[])[]): ScrollTurnSummary[] {
  if (savedSummaryCache?.turns === turns) return savedSummaryCache.summaries;
  const summaries = turns.map((turn, index): ScrollTurnSummary => {
    const messageIds = ids[index] ?? turnIds(turn);
    return {
      id: messageIds[0], userText: typedPrompt(turn.user),
      assistantText: turn.final?.content ?? [...turn.activity].reverse().find(message => message.role === 'assistant')?.content,
      hasError: turn.errors.length > 0, messageIds,
    };
  });
  savedSummaryCache = { turns, summaries };
  return summaries;
}
/** The open thread's live card, when one is drawn. */
function liveCardElement(): HTMLElement | null {
  const region = document.getElementById('stream-region');
  return region?.querySelector<HTMLElement>('.turn-card.is-live') ?? (region?.firstElementChild as HTMLElement | null | undefined) ?? null;
}
/** The live turn the rail shows after the saved ones: only while `#stream-region` draws it for this thread (not a bot's chat rows). */
function liveTurnSummary(sessionId: string): ScrollTurnSummary | undefined {
  const region = document.getElementById('stream-region');
  if (region?.dataset.sessionId !== sessionId || !region.firstElementChild || botForThread()) return undefined;
  const finishing = finishingStreams.get(sessionId), live = state.streams.get(sessionId) ?? finishing?.stream;
  if (!live) return undefined;
  return { id: 'live', isLive: true, userText: typedPrompt(live.earlier?.turn.user), assistantText: live.text || undefined, hasError: Boolean(finishing?.error), messageIds: ['live'] };
}
const HIDDEN_SNAPSHOT: ThreadScrollSnapshot = { hidden: true, turns: [], hasOlder: false, atBottom: true, readingLine: 0, drawnTops: () => [] };
function scrollSnapshot(): ThreadScrollSnapshot {
  const s = session();
  if (!s || state.sharedChannelId || state.messagesLoading || state.messagesError || newTaskView() || !transcriptVisible()) return HIDDEN_SNAPSHOT;
  const view = transcriptView.view;
  const saved = view.sessionId === s.id ? savedTurnSummaries(view.turns, view.ids) : [];
  const live = liveTurnSummary(s.id);
  return {
    hidden: false, turns: live ? [...saved, live] : saved, hasOlder: state.hasOlder,
    atBottom: stickToBottom || transcriptGap() <= 2,
    readingLine: readingLine(),
    drawnTops: () => {
      const tops = transcriptView.drawnRowElements().map(({ index, element }) => ({ index, top: element.getBoundingClientRect().top }));
      const card = live ? liveCardElement() : null;
      if (card) tops.push({ index: saved.length, top: card.getBoundingClientRect().top });
      return tops;
    },
  };
}
/** Where the scroll puts `element`'s top on the reading line; null when there is nothing to scroll to. */
const toReadingLine = (element: Element | null): number | null =>
  element ? transcriptScroller.scrollTop + element.getBoundingClientRect().top - readingLine() : null;
/** Focus left in a tool summary would hold the follow and pull the scroll back to it (WebKit). */
function leaveToolFocus(viaKeyboard: boolean): void { if (!viaKeyboard && readingTranscriptTool()) transcriptScroller.focus({ preventScroll: true }); }
/** The rail's jump: draws down to the turn (it may be above the window) and eases its top to the reading line. */
function jumpToTurn(targetId: string, viaKeyboard: boolean): void {
  cancelSmoothJump(); releaseTranscript(); stopTailEase();
  leaveToolFocus(viaKeyboard);
  const landed = (): void => { noteTranscriptTop(); scrollIndicator?.syncScroll(); };
  if (targetId === 'live') {
    smoothScroller.scrollTo(() => toReadingLine(document.querySelector('#stream-region .turn-card.is-live') ?? document.getElementById('stream-region')), { onDone: landed });
    return;
  }
  const controller = new AbortController();
  jumpAbort = controller;
  const sessionAtStart = state.sessionId, generationAtStart = state.generation;
  void (async () => {
    let ok = false;
    try { ok = await transcriptView.revealTurn(targetId, controller.signal); }
    catch (error) { report(error); }
    finally { if (jumpAbort === controller) jumpAbort = undefined; }
    if (!ok || controller.signal.aborted || state.sessionId !== sessionAtStart || state.generation !== generationAtStart) return;
    smoothScroller.scrollTo(() => toReadingLine(transcriptView.rowElementForMessage(targetId)), { onDone: landed });
  })();
}
/** The rail's jump to the end: once it lands, the thread follows again. */
function jumpToLatest(viaKeyboard: boolean): void {
  cancelSmoothJump(); stopTailEase();
  if (tailRoom && !isTailBridging()) setTailRoom(0);
  leaveToolFocus(viaKeyboard);
  smoothScroller.scrollTo(() => Math.max(0, transcriptScroller.scrollHeight - transcriptScroller.clientHeight), {
    onDone: landed => {
      if (!landed) return;
      stickToBottom = true; resumeFollow = true; readerScrolledSinceOpen = false;
      followTranscript(); scrollIndicator?.syncScroll();
    },
  });
}
/** The rail's Load earlier: fetches the older page and eases to the newest turn it added. */
async function loadEarlierTurns(): Promise<void> {
  cancelSmoothJump(); releaseTranscript();
  const sessionId = state.sessionId, prevFirstId = transcriptView.view.ids[0]?.[0];
  await loadOlderMessages(true, false);
  const view = transcriptView.view;
  if (state.sessionId !== sessionId || view.sessionId !== sessionId || prevFirstId === undefined) return;
  const at = view.ids.findIndex(list => list.includes(prevFirstId));
  // The page joined into the old first turn: that turn now starts earlier.
  const target = at > 0 ? view.ids[at - 1][0] : at === 0 && view.ids[0][0] !== prevFirstId ? view.ids[0][0] : undefined;
  if (target === undefined) return;
  scrollIndicator?.sync();
  jumpToTurn(target, false);
}
/** What the rail last drew of the live turn: it redraws when that changes, never per streamed token. */
let indicatorLiveKey = '';
function syncIndicatorLive(): void {
  if (!scrollIndicator) return;
  const live = liveTurnSummary(state.sessionId);
  const turnKey = (state.streams.get(state.sessionId) ?? finishingStreams.get(state.sessionId)?.stream)?.turnKey ?? '';
  const key = live ? `${state.sessionId}:${turnKey}:${Boolean(live.assistantText)}:${live.hasError}` : '';
  if (key === indicatorLiveKey) return;
  indicatorLiveKey = key;
  scrollIndicator?.sync();
}
let rowsSeed: { sessionId: string; first: string | null } | undefined;
/** The last threads left, kept to reattach (transcript-view.ts). Bot threads are not kept: their decorations span rows. */
const leftRows = leftRowsCache<RowViews>();
function keepLeftRows(): void {
  const view = transcriptView.view, task = taskOf(view.sessionId);
  if (task && !sidebarBots.some(bot => bot.projectId === task.projectId) && rowsIntact(transcriptScroller, view.rows)) leftRows.keep(view.sessionId, { rows: view.rows, trimmed: view.trimmed, keys: view.ids.slice(drawnFrom(view)).map(ids => ids.at(-1)!) });
}
/** A tile opened in the pane. A reader who left the bottom of the tile keeps their place, so the pane draws from the
 *  tile's oldest drawn turn at the tile's scroll offset. The pane's own open page (OPEN_PAGE_LIMIT messages) may not
 *  hold that turn, so it opens from the tile's page instead (`tileOpenPage`); the newest page then joins under it
 *  (setMessagePage keeps the older messages), and the window and offset carry over as before. */
async function openFromTile(id: string, scrollTop: number | undefined): Promise<void> {
  if (deletedSessions.has(id) || !taskOf(id)) return;
  const tile = scrollTop === undefined ? undefined : tileWindows.ofThread(id);
  const anchor = tile?.ids[drawnFrom(tile)]?.[0];
  rowsSeed = tile ? { sessionId: id, first: tile.first } : undefined;
  const generation = state.generation;
  await takeTurn(async request => {
    const page = scrollTop === undefined || anchor === undefined ? undefined : await tileOpenPage(id, anchor);
    // Another open while older pages were read wins.
    if (request === overlayOpenRequest && generation !== state.generation) return;
    // Applied as soon as the page draws (openThread), not after the task's details: the pane never shows its bottom first.
    await openOrHold(request, () => selectSession(id, false, scrollTop === undefined || anchor === undefined ? undefined : { top: scrollTop, anchor, page }, 'pick'));
  });
}
/** Where a thread opened from a tile starts: the tile's scroll offset, while the pane draws from the same turn, and
 *  the page holding that turn when the remembered one does not (`tileOpenPage`). */
type InitialScroll = { top: number; anchor: string; page?: MessagePage };
/** A thread's turns as drawn, and what a live card takes over from the last one. */
function cardTurns(messages: Message[]): ShownTurn[] {
  return groupedCards(groupTurns(messages));
}
function groupedCards(turns: TranscriptTurn[]): ShownTurn[] {
  return mergeLeadTurns(normalizeCardTurns(withErrorTurns(turns)));
}
/** The open thread's saved messages grouped into turns once, then kept: an older page joining above them groups only
 *  that page and the seam (showFetchedPage), and a redraw of the same messages groups nothing. */
const savedGrouping = turnGrouping(groupTurns);
/** groupTurns(visibleMessages(sessionId)), from savedGrouping: a live run's saved part is a prefix of the messages. */
function savedTurnGroups(sessionId: string): TranscriptTurn[] {
  const messages = state.messages, current = state.streams.get(sessionId) ?? finishingStreams.get(sessionId)?.stream;
  return current && !wakeHolds.has(sessionId) ? savedGrouping.prefix(messages, liveVisibleMessages(messages, current).length) : savedGrouping.of(messages);
}
function shownTurns(sessionId: string, bot: boolean): { saved: CardTurn[]; earlier: TranscriptTurn | undefined; running: Stream | undefined } {
  const grouped = savedTurnGroups(sessionId);
  const turns = bot ? withErrorTurns(grouped) : groupedCards(grouped);
  // A lead's wake run takes the exchange it continues into its live card, so one reply is one card while it streams too.
  const running = bot || wakeHolds.has(sessionId) ? undefined : state.streams.get(sessionId) ?? finishingStreams.get(sessionId)?.stream;
  const { saved, earlier } = running ? splitLiveExchange(turns) : { saved: turns, earlier: undefined };
  return { saved: bot ? saved : withWorkerCards(saved, sessionId), earlier, running };
}
function renderTranscript(preservePosition = false): void {
  try { drawTranscript(preservePosition); }
  finally { transcriptTailSpacer(transcriptScroller); }
  scrollIndicator?.sync();
}
function projectWelcomeHtml(s: Session): string {
  const p = project(), name = p?.name ?? 'this project';
  return `<div class="new-task-welcome"><span class="new-task-mark" aria-hidden="true">${icon('bamboo')}</span><h1 aria-label="What should we build in ${escape(name)}?">What should we build in <button id="welcome-project" class="welcome-project" data-action="change-task-project" aria-label="Change task project" aria-haspopup="dialog" aria-expanded="false" title="${escape(p?.path)}" ${s.worktreePath ? 'disabled' : ''}>${escape(name)}</button>?</h1></div><div id="stream-region"></div>`;
}
function releaseDraftTranscript(): void {
  transcriptView.reset();
  leftRows.clear();
  lazyReplies.prune();
  savedSummaryCache = undefined;
}
function drawTranscript(preservePosition: boolean): void {
  closeContentMenus();
  const open = session();
  showThreadScene(open && !open.draft && !state.sharedChannelId ? open.id : null);
  const heldRows = transcriptRows; transcriptRows = undefined;
  syncNewTaskPage();
  const transcript = $('#transcript');
  const liveRegion = document.getElementById('stream-region');
  transcript.removeAttribute('aria-busy');
  // The Agents flyout shows this thread's team: its workers' and subagents' transcripts preview the lead's boards.
  tagDesignOwner($('#agents-flyout'), state.sharedChannelId ? undefined : open);
  // Another thread's rows are about to go: nothing in them carries over, so don't read them (it forces their layout).
  const leaving = Boolean(transcriptView.view.sessionId) && transcriptView.view.sessionId !== open?.id && liveRegion?.dataset.sessionId !== open?.id;
  const openingDraft = Boolean(leaving && open?.draft && newTaskView());
  if (leaving && !openingDraft) keepLeftRows();
  const toolViews = leaving ? new Map<string, ToolView>() : captureTools(transcript), groupViews = leaving ? [] : captureToolGroups(transcript), turnViews = leaving ? [] : captureTurns(transcript), changeViews = leaving ? new Map<string, boolean>() : captureChangeCards(transcript);
  const switches = captureAccountSwitches(transcript);
  const liveTurn = transcript.querySelector<HTMLElement>('#stream-region .live-activity[open]:not([data-folded])');
  const unfolded = liveTurn && !liveTurnStaysOpen(liveTurn) ? captureTurns(liveTurn.parentElement!, true)[0] : undefined;
  const readingTool = readingTranscriptTool();
  // Read only for the reader in a tool row it is restored for: after the header's writes, reading it lays the page out.
  const scrollTop = readingTool ? transcript.scrollTop : 0;
  if (state.sharedChannelId) {
    notePaneSession('');
    releaseTranscriptHold(transcript, false);
    unobserveStreamThought(liveRegion);
    const channel = state.sharedChannelDetail;
    transcript.innerHTML = channel ? sharedChannelThreadHtml(channel, sidebarBots) : '<p class="history-notice" role="status">Loading channel…</p>';
    tagDesignOwner(transcript, undefined);
    if (channel) {
      for (const node of transcript.querySelectorAll<HTMLElement>('.bc-message-text[data-message-id]')) {
        const message = channel.messages.find(item => item.id === node.dataset.messageId);
        if (message) void markdown(node, message.text, transcript).catch(report);
      }
      const history = transcript.querySelector<HTMLElement>('.bc-history');
      if (history) {
        // After "Show earlier messages", the rows the user was reading stay where they were.
        history.scrollTop = state.sharedChannelFromBottom !== null ? history.scrollHeight - state.sharedChannelFromBottom : state.sharedChannelAtBottom ? history.scrollHeight : state.sharedChannelScrollTop;
        state.sharedChannelFromBottom = null;
      }
    }
    return;
  }
  const s = session();
  if (tailRoom && s?.id !== tailSession) setTailRoom(0);
  botThread.noteThread(s?.id ?? '');
  if (!s) {
    notePaneSession(''); unobserveStreamThought(liveRegion);
    releaseTranscriptHold(transcript, false);
    transcript.innerHTML = projectsListed ? `<div class="welcome"><span class="welcome-mark" aria-hidden="true">${icon('bamboo')}</span><h1>${project() ? 'No task selected' : 'Choose a project'}</h1><button class="primary-button" data-action="${project() ? 'new-task' : 'add-project'}">${icon('plus')}${project() ? 'Start a task' : 'Open a project'}</button></div>` : '';
    tagDesignOwner(transcript, undefined);
    return;
  }
  if ((state.messagesLoading || state.messagesError) && !state.streams.has(s.id) && !finishingStreams.has(s.id)) {
    if (!state.messagesError && holdTranscript(transcript, s.id, heldRows)) return;
    notePaneSession(s.id);
    // After a hold the line shows at once (the 150 ms wait is spent); a line already up keeps its fade.
    const afterHold = Boolean(transcriptHold?.expired);
    releaseTranscriptHold(transcript, false);
    unobserveStreamThought(liveRegion);
    if (state.messagesError) transcript.innerHTML = '<p class="history-notice" role="status"><span>Unable to load this task.</span> <button type="button" class="secondary-button" data-action="retry-task-load">Retry</button></p>';
    else {
      const shown = [...(transcript.children ?? [])].filter(child => !child.classList.contains('transcript-tail-spacer'));
      if (shown.length !== 1 || !shown[0].classList.contains('history-loading')) transcript.innerHTML = `<p class="history-notice history-loading${afterHold ? ' after-hold' : ''}" role="status">Loading conversation…</p>`;
    }
    tagDesignOwner(transcript, s);
    return;
  }
  notePaneSession(s.id);
  releaseTranscriptHold(transcript, true);
  const heldReply = liveReplyToKeep(liveRegion, s.id);
  unobserveStreamThought(liveRegion);
  const showTaskPage = (html: string) => {
    transcript.innerHTML = html;
    tagDesignOwner(transcript, s);
    tagTranscriptRows(transcript.children, s);
  };
  if (state.view === 'board' && newTaskView()) {
    showTaskPage('<p class="pending-comments">Start this task when you’re ready. Agent updates and your replies will appear here.</p><div id="stream-region"></div>');
    return;
  }
  const bot = botForThread();
  if (newTaskView() && bot && !isRunning(s.id)) {
    showTaskPage(`${botThread.welcomeHtml(bot)}<div id="stream-region"></div>`);
    botThread.decorateTranscript(transcript, bot, s.id, state.messages, botSwitches.get(s.id) ?? [], botMessages.get(s.id) ?? []);
    if (!botThreadMetaLoaded.has(s.id)) void refreshBotThreadMeta(bot, s.id);
    return;
  }
  if (newTaskView() && chatTask(s)) {
    showTaskPage(`<div class="new-task-welcome chat-welcome"><span class="new-task-mark" aria-hidden="true">${icon('bamboo')}</span><h1>What’s on your mind?</h1><button id="welcome-project" class="welcome-project" data-action="change-task-project" aria-haspopup="dialog" aria-expanded="false">Move to project…</button></div><div id="stream-region"></div>`);
    if (openingDraft) releaseDraftTranscript();
    return;
  }
  if (newTaskView() && !bot) {
    showTaskPage(projectWelcomeHtml(s));
    if (openingDraft) releaseDraftTranscript();
    return;
  }
  const { saved, earlier, running } = shownTurns(s.id, Boolean(bot));
  if (running) running.earlier = earlier && { turn: earlier, tools: earlier.activity.flatMap(message => { const tool = message.role === 'tool' ? decodeToolActivity(message.content) : undefined; return tool ? [tool] : []; }) };
  // Whether the earlier rows show is the reader's: a trace open before the wake, or the fold as they left it.
  if (earlier && turnViews.some(view => view.key === earlier.key && view.open)) wakeOpenTraces.add(earlier.key);
  const earlierFold = transcript.querySelector<HTMLDetailsElement>('#stream-region .live-earlier');
  if (earlierFold) { if (earlierFold.open) wakeOpenTraces.add(earlierFold.dataset.earlierKey!); else wakeOpenTraces.delete(earlierFold.dataset.earlierKey!); }
  // A run that just ended hands its live card over to the saved one in place: the reply stays open and the footer folds in.
  const liveCard = liveRegion?.dataset.sessionId === s.id ? liveRegion.querySelector<HTMLElement>('.turn-card.is-live') : null;
  const shownCards = liveCard ? new Set([...transcript.querySelectorAll<HTMLElement>('[data-turn-card]')].map(card => card.dataset.turnCard)) : undefined;
  // finishResponse measures the live card before the composer lets go of the steer row (which clamps the scroll).
  // Open the saved reply before layout can clamp the paused reader, and transfer its live reading anchor.
  const completed = liveCard && !running ? [...saved].reverse().find(turn => !cardless(turn) || turn.workersOnly) : undefined;
  if (completed?.final) {
    openReply(completed.key);
    const reply = liveCard!.querySelector<HTMLElement>('.turn-card-reply');
    if (reply) reply.dataset.turnKey = `reply:${completed.key}`;
  }
  const restoreAnchor = preservePosition || !stickToBottom ? captureTranscriptAnchor(transcript) : undefined;
  const liveRect = liveCard ? handoffRect ?? liveCard.getBoundingClientRect() : undefined; handoffRect = undefined;
  const focusRole = liveCard ? focusedRole(liveCard) : undefined;
  // A wake's live card already shows the exchange's footer; the saved card's replaces it in place rather than fading in.
  const liveFoot = Boolean(liveCard?.querySelector(':scope > .turn-card-foot'));
  const liveTrace = liveCard?.querySelector<HTMLDetailsElement>(':scope > details.turn-activity'), liveTraceOpen = Boolean(liveTrace?.open && liveTrace.dataset.folded === undefined);
  // A trace that folded as the reply started and the reader opened again stays open in the saved card.
  const traceReopened = Boolean(liveTrace?.open && liveTrace.dataset.folded !== undefined && liveTrace.dataset.closing === undefined);
  // Back on a thread left a moment ago: its rows go back in first, and drawRows keeps every one whose markup still matches.
  const left = leaving && !bot ? leftRows.take(s.id) : undefined;
  if (left) transcript.replaceChildren(...left.rows.flatMap(row => row.nodes));
  const previousMarkdown = new Map((leaving && !left ? [] : [...transcript.querySelectorAll<HTMLElement>('[data-markdown]')])
    .map(node => [node.dataset.markdown!, node]));
  const emptyHtml = state.messages.length === 0 && !bot ? '<div class="empty-conversation"><h2>What would you like to do?</h2><div class="prompt-suggestions"><button data-action="suggest" data-text="Explore this project and explain its architecture.">Explore this project '+icon('chevron')+'</button><button data-action="suggest" data-text="Review the current changes for bugs and suggest improvements.">Review my changes '+icon('chevron')+'</button></div></div>' : '';
  // A thread opens from its newest turns; a redraw keeps the window and every row that did not change.
  // Bot threads draw whole: bot-thread.ts decorates and groups the transcript's children across all of them.
  const rowsView = transcriptView.view, intact = rowsView.sessionId === s.id && rowsIntact(transcript, rowsView.rows);
  // A running thread draws before its page arrives: the seed waits for that page, and those rows are not a window yet.
  const pageIn = !state.messagesLoading && saved.length > 0;
  const ids = saved.map(transcriptView.idsOf);
  // A tile's anchor this page does not list (it keeps fewer messages) opens from the newest turns, as any open does.
  const seed = pageIn && rowsSeed?.sessionId === s.id && (rowsSeed.first === null || ids.some(list => list.includes(rowsSeed!.first!))) ? rowsSeed.first : undefined;
  if (pageIn || rowsSeed?.sessionId !== s.id) rowsSeed = undefined;
  const from = bot ? 0 : windowStart(ids, intact ? rowsView.first : seed), env = markupEnv(s.id, Boolean(bot));
  const { rows: drawn, added: drawnAdded } = drawRows(transcript, intact && !bot ? rowsView.rows : left?.rows ?? [], saved.slice(from).map(turn => savedTurnHtml(turn, s.id, Boolean(bot), env)), `${emptyHtml}${earlier ? turnLeadHtml(earlier) : ''}<div id="stream-region"></div>${bot ? '<div id="team-progress-host" class="turn-changes-row" hidden></div>' : ''}`);
  const added = heldReply && running && !bot ? keepLiveRegion(transcript, drawnAdded, heldReply) : drawnAdded;
  transcriptTailSpacer(transcript);
  tagDesignOwner(transcript, s);
  if (left) tagTranscriptRows(transcript.children, s);
  else tagTranscriptRows(added, s);
  // Folds the reader opened in rows of a widened window the reopened one leaves out come back with those rows.
  const lastIds = left ? new Map(ids.map((list, index) => [list.at(-1)!, index])) : undefined;
  const trimmed = intact ? rowsView.trimmed : left ? leftViews(left, drawn, key => (lastIds!.get(key) ?? from) < from, captureRowViews) : new Map<string, RowViews>();
  transcriptView.view = { sessionId: s.id, first: windowAnchor(ids, from), ids, turns: saved, rows: state.messagesLoading ? [] : drawn, trimmed };
  paintSavedMarkdown(transcript, state.messages, previousMarkdown, workspaceContext(), followTranscript);
  watchReplies(added);
  reusableMarkdown = previousMarkdown;
  try { renderStream(); } finally { reusableMarkdown = undefined; }
  refreshTeamProgress();
  restoreTurns(transcript, turnViews);
  if (unfolded && !shownCards) foldSavedTurn(transcript, unfolded);
  restoreToolGroups(transcript, groupViews);
  restoreChangeCards(transcript, changeViews);
  restoreTools(transcript, toolViews);
  decorateTranscript();
  // A thread opening (batchOpenWrites) follows once the composer is written too, from a single read of the extent.
  const deferFollow = openWrites && !restoreAnchor && !readingTool && !shownCards;
  if (restoreAnchor) restoreAnchor();
  else if (readingTool) transcript.scrollTop = scrollTop;
  else if (deferFollow) openFollowPending = true;
  else followTranscript();
  if (!deferFollow) noteTranscriptTop(transcript.scrollTop);
  // After every restore and the pin, so the saved card is measured where it will stay.
  if (shownCards && liveRect) handOffCard(transcript, shownCards, liveRect, !restoreAnchor && !readingTool && stickToBottom, liveTraceOpen, focusRole, traceReopened, liveFoot);
  // A note the reader had open goes back in place of the redrawn one, so the row lists the node that is on screen.
  transcriptView.view = { ...transcriptView.view, rows: swapRowNodes(transcriptView.view.rows, restoreAccountSwitches(transcript, switches)) };
  if (bot) {
    botThread.decorateTranscript(transcript, bot, s.id, state.messages, botSwitches.get(s.id) ?? [], botMessages.get(s.id) ?? []);
    if (!botThreadMetaLoaded.has(s.id)) void refreshBotThreadMeta(bot, s.id);
  }
  transcriptView.fill();
  transcriptView.syncFarRows();
  transcriptRows = s.id; rowsTeam = Boolean(teams.get(s.id));
}
const handoffTop = (top: number, liveTop: number): number =>
  Math.max(0, transcriptScroller.scrollTop + top - Math.max(liveTop, readingLine()));

/** The live card is gone and the saved one stands in its place, in the same task: its reply stays open and the
 * footer fades in. If the live trace was still open (no reply folded it), the saved trace opens in its place and
 * folds (foldInPlace), unless the reader is in it (then it stays open). Pinned, the card's top stays where the live
 * card's was and blank room under it (`tailRoom`) takes any height given up, so nothing above it moves. */
// ponytail: a key stays if the run's card never hands off (a thread switch); a few short strings per wake.
/** Saved traces the reader had open when a wake took their card into the live one; they stay open when it hands back. */
const wakeOpenTraces = new Set<string>();
/** Formatted rows renderTranscript just took down, for the live card's earlier rows to reuse. */
let reusableMarkdown: Map<string, HTMLElement> | undefined;
/** Live regions a redraw put back with their painted reply, for paintStream to rebuild around it (graftLiveReply). */
const heldReplies = new WeakMap<HTMLElement, StreamParts>();
/** The open thread's painted live reply, when a redraw of the same running turn can keep it: a fresh `.live-text`
 *  formats again from empty over several frames (fewer while typing), blanking a long reply meanwhile. */
function liveReplyToKeep(region: HTMLElement | null, sessionId: string): StreamParts | undefined {
  const parts = region?.dataset.sessionId === sessionId ? streamParts.get(region) : undefined, current = state.streams.get(sessionId);
  if (!region || !parts?.card || !current || finishingStreams.has(sessionId) || wakeHolds.has(sessionId) || !transcriptVisible()) return undefined;
  const { painted } = parts;
  return !parts.message.hidden && painted?.stream === current && painted.seq === current.liveMsgSeq
    && parts.activity.dataset.turnKey === current.turnKey && parts.card.contains(parts.output) ? parts : undefined;
}
/** Puts the live region back in place of the empty one drawRows appended; paintStream rebuilds it around the reply. */
function keepLiveRegion(transcript: HTMLElement, added: ChildNode[], held: StreamParts): ChildNode[] {
  const fresh = transcript.querySelector<HTMLElement>(':scope > #stream-region'), region = held.card?.parentElement;
  if (!fresh || !region || region.id !== 'stream-region') return added;
  fresh.replaceWith(region);
  heldReplies.set(region, held);
  return added.map(node => node === fresh ? region : node);
}
/** Draws a kept live region afresh except for its reply: the reply, its card and the region stay the same elements,
 *  since streaming-markdown watches that ancestor path, and keep the formatted text on screen. */
function graftLiveReply(region: HTMLElement, html: string, held: StreamParts): boolean {
  const next = document.createElement('template'); next.innerHTML = html;
  const card = next.content.firstElementChild, reply = card?.querySelector(':scope > .turn-card-reply');
  const kept = held.card?.querySelector(':scope > .turn-card-reply');
  if (!card?.matches('.turn-card.is-live') || !reply || !kept || held.card?.parentElement !== region) return false;
  reply.replaceWith(kept);
  held.card.replaceChildren(...card.childNodes);
  card.replaceWith(held.card);
  region.replaceChildren(next.content);
  return true;
}
function handOffCard(transcript: HTMLElement, shown: Set<string | undefined>, live: DOMRect, pinned: boolean, traceOpen: boolean, focus?: string, reopened = false, hadFoot = false): void {
  const card = [...transcript.querySelectorAll<HTMLElement>('[data-turn-card]')].at(-1);
  if (!card || shown.has(card.dataset.turnCard)) return;
  const trace = card.querySelector<HTMLDetailsElement>(':scope > details.turn-activity');
  stopTailEase();
  // A reader in the trace (a focused step) keeps it: the saved trace stays open, with no fold, and the same step is focused.
  const reading = Boolean((wakeOpenTraces.delete(card.dataset.turnCard!) || reopened || focus?.startsWith('[data-tool-key')) && trace);
  if (reading) trace!.open = true;
  if (focus) refocusCard(card, focus);
  const reply = card.querySelector<HTMLElement>(':scope > .turn-card-reply');
  if (reply) keepReplyOpen(reply);
  if (pinned) cancelFollow();
  if (traceOpen && trace && !trace.open) {
    trace.open = true;
    foldInPlace(card, trace, live, pinned);
    if (!hadFoot) fadeInFoot(card);
    return;
  }
  if (!pinned) { bridgeCard(card, live.height); return; }
  // The card's top stays where the live card's was. Blank room under it takes what the composer let go of (or a
  // shorter saved card gives up). A taller card can grow past the window without pulling the prompt away.
  const saved = card.getBoundingClientRect(), target = handoffTop(saved.top, live.top);
  const room = target + transcriptScroller.clientHeight - (transcriptScroller.scrollHeight - tailRoom);
  // Animate the spacer on the bridge's timing so it gives or takes the height the card trades with it.
  const delta = Math.round(saved.height - live.height);
  const timing = bridgeCard(card, live.height);
  const end = Math.max(0, room), start = timing ? Math.max(0, room + delta) : end;
  placeTailRoom(Math.max(start, end), target);
  // A scroll adjustment during the bridge can touch the end before the card grows past it. Only reader input resumes.
  if (room < -1) stickToBottom = resumeFollow = false;
  // Keep following a shrinking card so a notice can add clearance even as the spacer grows under it.
  if (timing && start !== end) growTailRoom(start, end, timing, undefined, delta < 0); else followTranscript();
}
/** The control in the live card that has focus, as a selector the saved card answers (header, a trace step, Read
 * more, Copy, Fork, the footer), so the handoff gives focus back instead of dropping it to the page. */
const CARD_CONTROLS = [':scope > details.turn-activity > .turn-activity-summary', '.turn-card-reply [data-message-action="copy"]', '.turn-card-reply [data-message-action="fork"]', '.turn-card-more', '.turn-card-foot-open'];
function focusedRole(card: HTMLElement): string | undefined {
  const active = document.activeElement;
  if (!(active instanceof HTMLElement) || !card.contains(active)) return;
  const step = active.matches('summary') ? active.parentElement?.closest<HTMLElement>('[data-tool-key]') : null;
  if (step) return `[data-tool-key="${CSS.escape(step.dataset.toolKey!)}"] > summary`;
  return CARD_CONTROLS.find(selector => active.matches(selector.replace(':scope > ', '.turn-card > '))) ?? CARD_CONTROLS[0];
}
/** Focuses that control in the saved card, else its header (a step folded out of reach has no focus to take). */
function refocusCard(card: HTMLElement, selector: string): void {
  // A tool the reader was in has already been restored (restoreTools); only focus the page dropped is taken back.
  if (document.activeElement && document.activeElement !== document.body) return;
  for (const target of [card.querySelector<HTMLElement>(selector), card.querySelector<HTMLElement>(CARD_CONTROLS[0])]) {
    // A step inside a folded group of a narrated turn: its group opens so the step can take focus.
    for (let group = target?.parentElement?.parentElement?.closest<HTMLDetailsElement>('details.tool-group'); group && card.contains(group); group = group.parentElement?.closest<HTMLDetailsElement>('details.tool-group')) group.open = true;
    target?.focus({ preventScroll: true });
    if (target && document.activeElement === target) return;
  }
}
/** Folds the saved card's trace starting from the live card's height, so its bottom never steps: the card closes from
 * there to its folded height on the fold's own timing (`holdCard`). Pinned, its top stays where the live card's was
 * and the height it gives up (and any the composer just let go of) grows as blank room under it on the same timing
 * (the room is `.transcript-tail-spacer`), so nothing above it moves; the room stays until content or the reader takes it.
 * An off-screen card comes down to the reading line so the fold cannot leave only blank room in view. */
function foldInPlace(card: HTMLElement, trace: HTMLDetailsElement, live: DOMRect, pinned: boolean): void {
  const open = card.offsetHeight, total = transcriptScroller.scrollHeight, from = tailRoom;
  trace.open = false;
  const shut = card.offsetHeight; trace.open = true;
  foldTurn(trace, true);
  const fold = trace.getAnimations({ subtree: true }).find(animation => ((animation.effect as KeyframeEffect | null)?.target as Element | null)?.parentElement === trace);
  const timing = fold?.effect?.getTiming();
  if (timing) holdCard(card, live.height, shut, timing);
  if (!pinned) return;
  // The room must let the scroll reach the held top with the card at its starting height.
  const shown = timing ? live.height : shut, target = handoffTop(card.getBoundingClientRect().top, live.top);
  const need = target + transcriptScroller.clientHeight - total + open + from;
  const start = Math.max(from, need - shown), end = Math.max(0, need - shut);
  placeTailRoom(Math.max(start, end), target);
  if (need < shut - 1) stickToBottom = resumeFollow = false;
  if (timing && start !== end) growTailRoom(start, end, timing);
  else { setTailRoom(end); clampTailRoom(); }
}
// Show less near the end of the thread: the height the reply gives up past what the scroll can lose becomes blank room
// on the clamp's own timing, so the reply's top stays where it is; scrolling up or the next turn takes the room back.
onReplyCollapse((shrink, timing) => {
  const room = Math.max(0, Math.round(shrink - transcriptGap()));
  if (!room) return;
  const from = tailRoom;
  tailSession = state.sessionId;
  setTailRoom(from + room);
  if (timing) growTailRoom(from, tailRoom, timing);
});
/** A side thread's saved turns: the By the way panel keeps the plain chat rows, since its live turn has no card to hand off to. */
function turnRowsHtml(sessionId: string, visible: Message[], thread = shownThread()): string {
  return withErrorTurns(groupTurns(visible)).map(turn => turnHtml(turn, sessionId, true, thread)).join('');
}
/** Formats saved answers, reusing nodes whose source is unchanged so nothing reparses. */
function paintSavedMarkdown(root: ParentNode, messages: readonly (Message | undefined)[], previousMarkdown: Map<string, HTMLElement>, context: FileLinkContext, follow: () => void, scroller = root as HTMLElement): void {
  const targets = root.querySelectorAll<HTMLElement>('[data-markdown]');
  if (!targets.length) return;
  const byId = new Map<string, Message>();
  for (const message of messages) if (message) byId.set(String(message.id), message);
  targets.forEach(el => {
    const message = byId.get(el.dataset.markdown!);
    if (!message) return;
    const previous = previousMarkdown.get(el.dataset.markdown!);
    if (previous && savedMarkdownSources.get(previous) === message.content && !staleMarkdown.has(previous)) {
      // Prepending history must not reparse responses the reader already loaded; a kept row already holds its own.
      if (previous !== el) el.replaceWith(previous);
      bindFileLinkContext(previous, context);
    } else {
      savedMarkdownSources.set(el, message.content);
      staleMarkdown.delete(el);
      bindFileLinkContext(el, context);
      const lazy = message.content.length > LAZY_REPLY_CHARS && markdownCache.get(message.content) === undefined && el.closest('.turn-card-reply') && !el.closest('.turn-card-reply[data-open]');
      if (lazy && lazyReplies.defer(el, follow, message.content)) return;
      paintMarkdown(el, message.content, scroller, follow);
    }
  });
}
/** Following skips the paint's own pin (the ResizeObserver pins before paint); pin now so no task sees the gap. A
 *  paint that finished while its node was out of the document wrote nothing: the node is marked, and formatted again
 *  when it comes back (a thread's rows kept across a switch). */
function paintMarkdown(el: HTMLElement, content: string, scroller: HTMLElement, follow: () => void, options?: MarkdownOptions): void {
  void markdown(el, content, scroller, options).then(() => { if (!el.isConnected) staleMarkdown.add(el); follow(); }, report);
}
const staleMarkdown = new WeakSet<HTMLElement>();
/** Long folded replies, formatted as they near the reader (transcript-window.ts LAZY_REPLY_CHARS). */
/** Each goes straight from empty to its clamped height in one anchored write: no raw-text flash, which would lay 8,000+
 *  characters out unclamped above the reader until the observer clamps them a frame later. */
const lazyReplies = lazyMarkdown(transcriptScroller, (el, follow) => {
  const content = savedMarkdownSources.get(el);
  if (content !== undefined) paintMarkdown(el, content, transcriptScroller, follow, { deferRaw: true, afterWrite: () => syncReplyClamp(el) });
}, el => leftRows.holds(el));
/** Whether a saved reply is left to format lazily rather than ahead of its step (see LAZY_REPLY_CHARS). */
const lazyReply = (turn: TranscriptTurn): boolean => Boolean(turn.final && turn.final.content.length > LAZY_REPLY_CHARS && !replyOpen(turn.key));
/** `lazy` leaves each tool's body to `fillToolBody`. Narration is always drawn, so Find can reach it inside a closed fold. */
function savedActivityHtml(messages: Message[], expanded = activityExpanded(), thread = shownThread(), lazy = false): string {
  return groupToolRuns(messages, message => message.role === 'tool' ? savedToolKey(message) : undefined)
    .map(run => {
      if (run.kind !== 'tools') return messageHtml(run.item, false, false, thread);
      return renderToolGroup(run.items.map(message => ({ key: savedToolKey(message), content: message.content, id: String(message.id) })), expanded, false, lazy);
    }).join('');
}
function fillToolBody(tool: HTMLDetailsElement): void {
  const rows = tool.closest<HTMLElement>('.thread-mirror-rows');
  const messages = rows ? tileMessages.get(rows)?.messages ?? [] : state.messages;
  // Click prepares the lazy preview. Only the open toggle needs the full output.
  void hydrateToolBody(tool, messages, tool.open ? getToolOutput : undefined, findCounts.setToolOutput);
}
/** Find's in-memory counts (transcript-host.ts findCounter). */
const findCounts = findCounter({ userHtml: message => messageHtml(message, false, false), version: schedulesVersion });
const turnMatches = findCounts.turn;
/** A turn of only tool calls folds to its summary sentence and mark stack (`Ran 2 searches and read 3 sources`),
 * opening onto the step rail; turns with narration keep `Worked for …` over their groups. */
function savedTurnActivity(key: string, label: string, activity: Message[], thread = shownThread()): string {
  const tools = activity.map(message => message.role === 'tool' ? decodeToolActivity(message.content) : undefined);
  if (tools.some(tool => !tool)) return activityHtml(key, escape(label), savedActivityHtml(activity, activityExpanded(), thread));
  return activityHtml(key, foldedLabelHtml(tools as ToolActivity[]), savedActivityHtml(activity, true, thread), { steps: true, title: label });
}
function foldedLabelHtml(tools: ToolActivity[]): string {
  // Tallies after the sentence (`2 running`, `1 failed`, `1 blocked`, `1 interrupted`): only failures read as a failure.
  const [sentence, ...tallies] = summarizeTools(tools).split(' · ');
  const status = tallies.map(tally => `<span class="tool-group-status${/\bfailed$/.test(tally) ? ' has-failure' : /\b(blocked|denied|interrupted)$/.test(tally) ? ' is-blocked' : /\brunning$/.test(tally) ? ' is-running' : ''}"><span class="tool-group-sep"> · </span>${escape(tally)}</span>`).join('');
  // The sentence ellipsizes; the tallies after it never shrink, so a narrow header still says what failed.
  return `<span class="trace-summary-text"><span class="trace-summary-sentence">${escape(sentence)}</span>${status}</span>${toolStackHtml(tools)}`;
}
function savedToolKey(message: Message): string {
  const tool = decodeToolActivity(message.content);
  return tool ? 'tool:' + tool.id : 'message:' + message.id;
}
function activityExpanded(): boolean { return localStorage.getItem('pandacode.activityExpanded') === 'true'; }
/** `labelHtml` is escaped by the caller. `steps` turns hang their calls straight off the rail (no group headers). */
function activityHtml(key: string, labelHtml: string, body: string, options: { live?: boolean; steps?: boolean; title?: string; meta?: string } = {}): string {
  const { live = false, steps = live, title, meta = '' } = options;
  const open = live || state.view === 'board' || activityExpanded();
  return `<details class="turn-activity${live ? ' live-activity' : ''}${steps ? ' is-steps' : ''}" data-turn-key="${escape(key)}"${open ? ' open' : ''}><summary class="turn-activity-summary"${title ? ` title="${escape(title)}"` : ''}><span class="turn-activity-label">${labelHtml}</span>${meta}${icon('chevron')}</summary><div class="turn-activity-body">${body}</div></details>`;
}
type ToolGroupView = { key: string; toolKeys: string[]; open: boolean; focused: boolean };
function captureToolGroups(root: ParentNode): ToolGroupView[] {
  // Live groups always show their steps, so their open state carries over only around a tool the reader opened.
  return [...root.querySelectorAll<HTMLDetailsElement>('.tool-group')].filter(group => !group.closest('.live-tools') || readingTrace(group)).map(group => ({
    key: group.dataset.toolGroupKey!, open: group.open, focused: document.activeElement === group.querySelector('.tool-group-summary'),
    toolKeys: [...group.querySelectorAll<HTMLElement>('[data-tool-key]')].map(tool => tool.dataset.toolKey!),
  }));
}
function restoreToolGroups(root: ParentNode, views: ToolGroupView[]): void {
  if (!views.length) return;
  const find = viewIndex(views);
  root.querySelectorAll<HTMLDetailsElement>('.tool-group').forEach(group => {
    const view = find(group.dataset.toolGroupKey, [...group.querySelectorAll<HTMLElement>('[data-tool-key]')].map(tool => tool.dataset.toolKey));
    if (!view) return;
    if (group.open !== view.open) group.open = view.open;
    if (view.focused) group.querySelector<HTMLElement>('.tool-group-summary')?.focus({ preventScroll: true });
  });
}
type TurnView = { key: string; open: boolean; focused: boolean; toolKeys: string[] };
/** A finished live turn folds unless the reader keeps one of its tools open, the board shows it, or Settings expands activity. */
function liveTurnStaysOpen(turn: HTMLElement): boolean {
  return state.view === 'board' || activityExpanded() || readingTrace(turn);
}
/** Live turns are left out unless asked for or being read: the saved turn starts folded (see foldSavedTurn). */
function captureTurns(root: ParentNode, live = false): TurnView[] {
  return [...root.querySelectorAll<HTMLDetailsElement>('.turn-activity')].filter(turn => live || !turn.classList.contains('live-activity') || liveTurnStaysOpen(turn)).map(turn => ({ key: turn.dataset.turnKey!, open: turn.open && turn.dataset.folded === undefined, focused: document.activeElement === turn.querySelector('.turn-activity-summary'), toolKeys: [...turn.querySelectorAll<HTMLElement>('[data-tool-key]')].map(tool => tool.dataset.toolKey!) }));
}
/** A run that ended without a finishing frame folds here, as the live header would have. */
function foldSavedTurn(root: ParentNode, live: TurnView): void {
  const turn = [...root.querySelectorAll<HTMLDetailsElement>('.turn-activity:not(.live-activity)')].find(turn => turn.dataset.turnKey === live.key
    || [...turn.querySelectorAll<HTMLElement>('[data-tool-key]')].some(tool => live.toolKeys.includes(tool.dataset.toolKey!)));
  if (!turn || turn.open) return;
  turn.open = true;
  foldTurn(turn);
}
function restoreTurns(root: ParentNode, views: TurnView[]): void {
  if (!views.length) return;
  const find = viewIndex(views);
  root.querySelectorAll<HTMLDetailsElement>('.turn-activity').forEach(turn => {
    // A live trace holds a wake's earlier tools, but a saved card's folded state is not its own.
    const live = turn.classList.contains('live-activity');
    const view = find(turn.dataset.turnKey, live ? [] : [...turn.querySelectorAll<HTMLElement>('[data-tool-key]')].map(tool => tool.dataset.toolKey));
    if (!view) return;
    if (turn.open !== view.open) turn.open = view.open;
    if (view.focused) turn.querySelector<HTMLElement>('.turn-activity-summary')?.focus({ preventScroll: true });
  });
}
/** `afterTrace`: an answer that follows a tool trace sits flush under it without the avatar/name row (still read out). */
/** `actions` is false for replies between tool calls: only the turn's last reply carries copy and fork. */
/** `thread`: the messages and harness a row belongs to (the open thread unless the By the way panel draws its side thread). */
interface Thread { messages: Message[]; provider: ProviderId }
const shownThread = (): Thread => ({ messages: state.messages, provider: session()?.provider ?? state.defaultProvider });
function messageHtml(m: Message, afterTrace = false, actions = true, thread = shownThread()): string {
  if (m.role === 'handoff') {
    const handoff = decodeHandoff(m);
    if (!handoff) return '';
    return `<details class="provider-handoff"><summary>${providerLogo(handoff.fromProvider)}${icon('forward')}${providerLogo(handoff.toProvider)}<span>Conversation carried forward</span>${icon('down')}</summary><p>${escape(handoff.summary)}</p></details>`;
  }
  if (m.role === 'coordination') return renderCoordination(m);
  if (m.role === 'tool') {
    const tool = decodeToolActivity(m.content);
    return renderToolActivity(tool ?? m.content, tool ? 'tool:' + tool.id : 'message:' + m.id, undefined, String(m.id));
  }
  if (m.role === 'status') return renderToolStatus(m.content);
  if (m.role === 'error') return errorRowHtml({ key: errorKey(m.content), content: errorRowText(m.content), count: 1, ids: [m.id] }, 'message:' + m.id, m.sessionId);
  if (m.role === 'system') return accountSwitchHtml(m) ?? `<p class="message-note">${escape(m.content)}</p>`;
  const isUser = m.role === 'user';
  const author = historicalProvider(m, thread.messages, thread.provider);
  return `<article class="message ${isUser ? 'user-message' : 'agent-message'}${afterTrace && !isUser ? ' after-trace' : ''}" data-message-id="${m.id}"><div class="message-meta"><span class="message-avatar ${isUser ? 'user-avatar' : ''}">${isUser ? 'Y' : providerLogo(author)}</span><strong${isUser ? '' : ` data-author="${escape(author)}"`}>${isUser ? 'You' : escape(authorName(author))}</strong><time>${formatTime(m.createdAt)}</time></div><div class="message-content ${isUser ? '' : 'markdown'}" ${isUser ? '' : `data-markdown="${m.id}"`}>${isUser ? scheduledMark(m.content) + userContent(m.content, m.id) : escape(m.content)}</div>${isUser && m.id < 0 ? steerStateHtml(m) : ''}${actions ? messageActionsHtml(m.sessionId, m.id, m.id > 0 && (isUser || m.role === 'assistant'), isUser && m.id > 0) : ''}</article>`;
}
// Context appended at send time (files, documents, folders, GitHub, browser, images) shows as
// read-only chips under what you said; each opens its attachment (see message-attachments.ts).
const CONTEXT_BOUNDARY = new RegExp(String.raw`\n\n(?=(?:File|Document|Folder|GitHub|Browser element|Main thread) context[ :(]|Attached (?:browser screenshot|image|mockup)[ :]|Bot brief:\n|Your ongoing role is:|Response style \(PandaCode token saver|${TRACE_HEADER.replace(/[()]/g, '\\$&')})`);
function contextBlocks(content: string): { typed: string; blocks: string[]; wake: string[] } {
  const index = content.search(CONTEXT_BOUNDARY);
  if (index < 0) return { typed: content, blocks: [], wake: [] };
  // A wake-up's trace is the scheduler's note, not an attachment: it folds on its own.
  const all = content.slice(index + 2).split(CONTEXT_BOUNDARY);
  return { typed: content.slice(0, index), blocks: all.filter(block => !block.startsWith(TRACE_HEADER)), wake: all.filter(block => block.startsWith(TRACE_HEADER)) };
}
function userContent(content: string, messageId: number): string {
  const { typed, blocks, wake } = contextBlocks(content);
  const items = parseAttachments(blocks);
  for (const item of items) if (item.kind === 'image' && item.imageId) loadSentImage(item.imageId);
  const details = wake.length ? `<details class="message-context"><summary>${icon('clock')}Wake-up details</summary><pre>${escape(wake.join('\n\n'))}</pre></details>` : '';
  return `<div class="user-prose" dir="auto">${escape(typed)}</div>` + attachmentChips(items, messageId, sentImages) + details;
}
const sentImageCache = createSentImageCache({ read: id => call<string | null>('prompt_image', { id }), contextBlocks, loaded: () => turnInputs.bump() });
const { images: sentImages, load: loadSentImage } = sentImageCache;
let imageModalSeq = 0;
document.addEventListener('focusin', event => {
  if ((event.target as Element | null)?.closest('dialog[open]')) ++imageModalSeq;
}, true);
async function openMessageAttachment(element: HTMLElement): Promise<void> {
  // Chips in the By the way tab belong to the side thread's messages, not the open thread's.
  const message = element.closest('.btw-panel') ? btwPanel.message(Number(element.dataset.messageId)) : state.messages.find(m => String(m.id) === element.dataset.messageId);
  const item = message && parseAttachments(contextBlocks(message.content).blocks)[Number(element.dataset.index)];
  if (!item) return;
  if (item.kind === 'github') { await openExternalUrl(item.url); return; }
  if (item.kind === 'image') {
    const openedSession = state.sessionId, openedGen = state.generation, seq = ++imageModalSeq;
    const id = item.imageId;
    const url = id ? sentImages.get(id) ?? await sentImageCache.read(id) : null;
    if (state.sessionId !== openedSession || state.generation !== openedGen || seq !== imageModalSeq || document.querySelector('dialog[open]')) return;
    if (url?.startsWith('data:image/')) { modal(item.name, `<img class="message-attachment-image" src="${escape(url)}" alt="${escape(item.name)}">`, 'message-attachment-dialog'); return; }
    modal(item.name, `<p class="dialog-description">This image is no longer stored. Here is what was sent with it.</p><pre class="message-attachment-raw">${escape(item.raw)}</pre>`, 'message-attachment-dialog'); return;
  }
  if (item.kind === 'raw') { modal(item.name, `<pre class="message-attachment-raw">${escape(item.raw)}</pre>`, 'message-attachment-dialog'); return; }
  // Project files are workspace-relative; documents and folders carry the path they came from.
  const root = workspacePath().replace(/[\\/]+$/, '');
  const relative = item.kind === 'file' && !/^(?:\/|[A-Za-z]:[\\/])/.test(item.path) ? item.path
    : root && [root + '/', root + '\\'].some(prefix => item.path.startsWith(prefix)) ? item.path.slice(root.length + 1) : '';
  if (relative && item.kind !== 'folder') { await openFile(relative, 'file'); return; }
  if (!/^(?:\/|[A-Za-z]:[\\/])/.test(item.path)) throw new Error(`${item.name} was dropped from a browser, so its location is unknown.`);
  if (webMode) {
    const dialog = modal(item.name, `<p class="dialog-description">This path is on the PandaCode machine and can’t be revealed from a browser tab.</p><pre class="message-attachment-raw">${escape(item.path)}</pre><div class="dialog-footer"><button type="button" class="secondary-button" data-action="close-dialog">Close</button><button type="button" class="primary-button" data-copy-attachment-path>${icon('copy')}Copy path</button></div>`, 'message-attachment-dialog');
    dialog.querySelector<HTMLButtonElement>('[data-copy-attachment-path]')?.addEventListener('click', () => copyInGesture(item.path, 'Path copied', 'Couldn’t copy the path. Select it above and copy it instead.'));
    return;
  }
  await call('reveal_path', { path: item.path });
}
/** A saved tool's folds and scroll offsets, put back after a redraw (transcript-host.ts restoreToolViews). */
const restoreTools = (root: ParentNode, views: Map<string, ToolView>): void => restoreToolViews(root, views, fillToolBody);
function accountSwitchHtml(message: Message): string | null {
  const detail = accountSwitchDetail(message.content);
  return detail === null ? null : `<details class="account-switch-note" data-account-switch="${escape(message.sessionId)}:${message.id}" data-account-switch-session="${escape(message.sessionId)}"><summary>${icon('refresh')}<span>Account switched</span>${icon('chevron')}</summary><p>${escape(detail)}</p></details>`;
}
function paintAccountSwitches(host: HTMLElement, messages: LiveAccountSwitch[]): void {
  const views = captureAccountSwitches(host), keys = new Set(messages.map(message => `${message.sessionId}:${message.id}`));
  const notes = [...messages].reverse().map(message => {
    const key = `${message.sessionId}:${message.id}`, detail = accountSwitchDetail(message.content)!;
    const view = takeAccountSwitch(views, key, message.sessionId, detail, keys);
    let node = view?.node;
    if (!node) { const template = document.createElement('template'); template.innerHTML = accountSwitchHtml(message)!; node = template.content.firstElementChild as HTMLDetailsElement; }
    node.dataset.accountSwitch = key;
    return { node, focused: view?.focused };
  }).reverse();
  notes.forEach(({ node, focused }, index) => {
    if (host.children[index] !== node) { host.insertBefore(node, host.children[index] ?? null); if (focused) node.querySelector('summary')!.focus({ preventScroll: true }); }
  });
  for (const view of views) view.node.remove();
}
/** Steps a live card dropped while its thread was off screen (or shed) come back from the turn's saved rows, which
 *  the transcript hides while the turn runs (live-restore.ts). Only the rows after the turn's own prompt are merged; with
 *  that prompt outside the loaded page the turn's start is unknown, so the note stays. The mark clears once a page
 *  holding the last dropped tool has been merged (a remembered page painted first may predate it), so later redraws
 *  neither merge again nor bring back steps the card has trimmed. */
function restoreDroppedActivity(current: Stream, messages: Message[], boundary: number): void {
  if (!current.droppedActivity) return;
  const tail = messages.slice(boundary + 1);
  const merged = mergeSavedActivity(current.tools, tail, current.text);
  if (boundary >= 0 && (!current.droppedTool || savedHasTool(tail, current.droppedTool))) { current.droppedActivity = false; current.droppedTool = undefined; }
  if (merged === current.tools) { if (boundary >= 0 && current.omittedActivity && current.tools.length <= 30) { current.omittedActivity = false; current.revision++; } return; }
  current.tools = merged as LiveTool[];
  current.omittedActivity = boundary < 0;
  trimLiveActivity(current, messages[0]?.sessionId ?? state.sessionId);
  current.revision++;
}
/** Keep saved pool notes from the hidden streaming tail, including a run opened midway through. */
function liveVisibleMessages(messages: Message[], current: Stream, sidePanel = false): Message[] {
  const terminalChange = current.pendingChanges?.id;
  let boundary = -1;
  for (const [index, message] of messages.entries()) {
    // A live /btw reply owns its current turn even once that turn's Changes has been saved.
    if (sidePanel && message.role === 'changes' && ((terminalChange && message.turnChanges?.id === terminalChange) || message.createdAt > current.startedAt)) break;
    if (message.role === 'user' || message.role === 'coordination' || message.role === 'changes') boundary = index;
  }
  const pending = [...current.accountSwitches], saved: LiveAccountSwitch[] = [];
  for (const message of messages.slice(boundary + 1)) {
    const detail = message.role === 'system' ? accountSwitchDetail(message.content) : null;
    if (detail === null) continue;
    const content = ACCOUNT_SWITCH_PREFIX + detail;
    const index = pending.findIndex(note => note.id === message.id || note.content === content);
    const previous = index < 0 ? undefined : pending.splice(index, 1)[0];
    saved.push({ ...message, content, eventSeen: previous?.eventSeen ?? message.createdAt < current.startedAt });
  }
  restoreDroppedActivity(current, messages, boundary);
  const notes = [...saved, ...pending];
  if (notes.length !== current.accountSwitches.length || notes.some((note, index) => note.id !== current.accountSwitches[index].id || note.content !== current.accountSwitches[index].content)) current.revision++;
  current.accountSwitches = notes;
  return messages.slice(0, boundary + 1);
}
function visibleMessages(sessionId = state.sessionId, messages = state.messages, sidePanel = false): Message[] {
  const current = state.streams.get(sessionId) ?? finishingStreams.get(sessionId)?.stream;
  return current && !wakeHolds.has(sessionId) ? liveVisibleMessages(messages, current, sidePanel) : messages.slice();
}
function renderStream(): void {
  if (transcriptHold || !transcriptVisible() || wakeHolds.has(state.sessionId)) { updateWorkTimer(); return; }
  const region = document.getElementById('stream-region'); if (!region) return;
  // A bot's welcome is for an idle, empty thread; its first live event (an approval, say) replaces it.
  if ((state.streams.has(state.sessionId) || finishingStreams.has(state.sessionId)) && isRunning() && region.parentElement?.querySelector('.bot-welcome-setup')) { renderTranscript(); return; }
  paintStream(region, state.sessionId, transcriptScroller, true);
  syncIndicatorLive();
}
/** Draws a thread's live turn into `region`: the main transcript's `#stream-region`, or the By the way
 *  panel's (`main` false: no approval bar, bot chrome or team rows of the open thread). */
function paintStream(region: HTMLElement, sessionId: string, transcript: HTMLElement, main = false): void {
  const finishing = finishingStreams.get(sessionId);
  const current = state.streams.get(sessionId) ?? finishing?.stream;
  // A final text frame can run while the saved transcript is loading. Retain
  // its tool controls until renderTranscript can transfer their reading state.
  if (!current) { updateWorkTimer(); return; }
  const task = taskOf(sessionId), harness = task?.provider ?? state.defaultProvider, context = workspaceContext(task);
  // Keep the reader's place while a tool is being read.
  const readingTool = readingTranscriptTool() && (main || transcript.contains(document.activeElement)), scrollTop = readingTool ? transcript.scrollTop : 0;
  let parts = streamParts.get(region);
  if (region.dataset.sessionId !== sessionId || !parts || !region.contains(parts.output)) {
    const thinkingHtml = `<details class="thinking-block" hidden><summary class="tool-group-summary"><span class="tool-group-label">Thinking</span>${icon('chevron')}</summary><div class="tool-group-body thinking-text"></div></details>`;
    const liveMessageHtml = `<article class="message agent-message live-message" hidden><div class="message-meta"><span class="message-avatar">${providerLogo(harness)}</span><strong data-author="${escape(harness)}">${escape(authorName(harness))}</strong><span class="streaming-label">Generating</span></div><div class="message-content streaming-content live-text"></div>${messageActionsHtml(state.sessionId, 'live', false)}</article>`;
    const trace = (meta = '', before = '') => activityHtml(current.turnKey, '', `${before}<div class="live-tools"></div><div class="live-status"></div>`, { live: true, meta });
    const earlier = main ? current.earlier?.turn : undefined;
    // Bot threads and the side panel keep their chat rows; every other turn streams into its card (turn-card.ts).
    const switches = captureAccountSwitches(region);
    unobserveStreamThought(region);
    const html = (!main || botForThread() ? thinkingHtml + trace() + liveMessageHtml + '<div class="live-errors thread-errors"></div>'
      : `<section class="turn-card is-live">${trace(timeHtml(Date.now() - workStart(current), true), earlier?.activity.length ? liveEarlierFold(earlier, current.earlier!.tools) : '')}${thinkingHtml}${replyHtml(SKELETON_HTML + liveMessageHtml, current.turnKey, '', true)}${earlier ? workerSlot(earlier, sessionId) + cardErrorsHtml(earlier, sessionId) + dismissedNoteHtml(earlier) : ''}<div id="team-progress-host" hidden></div><div class="live-errors thread-errors turn-card-errors"></div>${earlier ? cardFootHtml(sessionId, earlierChangeSets(earlier)) : ''}</section>${earlier ? notesHtml(earlier, shownThread()) : ''}`) + '<div class="live-account-switches"></div><div class="live-approvals"></div><div class="live-inputs"></div>';
    // A same-turn redraw (renderTranscript) keeps the reply already painted, its Markdown included.
    const held = heldReplies.get(region); heldReplies.delete(region);
    const keep = held && main && !finishing && !botForThread() && held.painted?.stream === current && held.painted.seq === current.liveMsgSeq
      && held.activity.dataset.turnKey === current.turnKey && graftLiveReply(region, html, held);
    if (!keep) region.innerHTML = html;
    paintAccountSwitches(region.querySelector<HTMLElement>('.live-account-switches')!, current.accountSwitches);
    restoreAccountSwitches(region, switches);
    if (earlier) paintSavedMarkdown(region, state.messages, reusableMarkdown ?? new Map(), context, followTranscript);
    watchReplies(region);
    region.dataset.sessionId = sessionId; region.dataset.revision = '-1';
    streamParts.set(region, parts = queryStreamParts(region));
    if (keep) parts.painted = held.painted;
    thinkingResize.observe(parts.thought);
    if (main) refreshTeamProgress();
  }
  const { activity, card, header, message, thinking, output, status } = parts;
  if (activity.dataset.turnKey !== current.turnKey) { activity.dataset.turnKey = current.turnKey; delete activity.dataset.folded; activity.open = true; }
  const answered = answerAge(current);
  const prevHeaderMode = header?.dataset.mode, prevHeaderStep = header?.dataset.step;
  paintLiveHeader(activity, current, finishing ? finishing.finishedAt - workStart(current) : undefined, answered);
  const headerModeChanged = header?.dataset.mode !== prevHeaderMode || header?.dataset.step !== prevHeaderStep;
  scheduleAnswerFolds(answered, main ? 'main' : sessionId, main ? scheduleStreamPaint : () => {
    if (region.isConnected && region.dataset.sessionId === sessionId && streamParts.has(region)) paintStream(region, sessionId, transcript);
  });
  const revisionChanged = region.dataset.revision !== String(current.revision);
  if (revisionChanged) {
    paintAccountSwitches(parts.accountSwitches, current.accountSwitches);
    paintLiveActivity(region, current, transcript, context);
    paintLiveErrors(parts.errors, current, sessionId, finishing?.error);
    // Approvals live in the panel docked in the composer, not in the transcript.
    if (parts.approvals.firstChild) parts.approvals.replaceChildren();
    if (main) renderApprovalBar();
    // The open thread answers in the composer; the transcript keeps a one-line marker. Elsewhere the panel stays inline.
    const inputs = parts.inputs;
    if (main && sessionId === state.sessionId && mountComposerInputs()) {
      if (!current.inputs.size) inputs.replaceChildren();
      else if (!inputs.querySelector('.agent-input-marker') || inputs.children.length > 1) inputs.replaceChildren(inputMarker());
    } else {
      inputs.querySelector('.agent-input-marker')?.remove();
      for (const input of current.inputs.values()) if (input.element.parentElement !== inputs) inputs.append(input.element);
    }
    region.dataset.revision = String(current.revision);
  }
  // In a card the header already reads the running step, so its own row waits until it finishes or prints (no echo).
  // A step with output to read (a command printing) keeps its row, so it can be opened while it runs. Rows are shown
  // before the choreography below measures them, and a row that appears grows in (revealRow), never in one step.
  if (revisionChanged || headerModeChanged) {
    const newest = liveToolRecords(current).at(-1);
    const mirrored = newest && card && header?.dataset.mode === 'step' && newest.id === header.dataset.step && !newest.output ? newest.id : undefined;
    for (const row of parts.tools.querySelectorAll<HTMLElement>('details.tool-trace')) {
      const key = row.dataset.toolKey!, echo = Boolean(mirrored) && row.dataset.toolStatus === 'running' && (key === mirrored || key.endsWith(':' + mirrored));
      // By key: a finished step's row is a fresh element (patchToolGroup), never the one that carried the attribute.
      if (echo) { if (!row.hasAttribute('data-mirrored')) row.toggleAttribute('data-mirrored', true); mirroredRows.add(key); }
      else if (mirroredRows.delete(key)) revealRow(activity, row);
    }
  }
  // The open cards fold once the answer is under way; text-only frames change neither the tools nor that.
  // In a card the trace folds as the reply starts, so once it has begun no result card unfolds only to fold back.
  const answering = answered >= CARDS_FOLD_MS, expandAll = activityExpanded(), hold = answered >= 0 && Boolean(card) && !current.retainedMessageKey;
  const choreographed = `${current.turnKey}:${current.revision}:${answering}:${expandAll}:${hold}`;
  if (activity.dataset.folded === undefined && activity.dataset.choreographed !== choreographed) {
    activity.dataset.choreographed = choreographed;
    choreograph(parts.tools, current.turnKey, { answering, expandAll, hold });
  }
  // The answer to a traced turn hangs flush under the trace, as in the reference: no avatar/name row.
  message.classList.toggle('after-trace', liveToolRecords(current).length > 0 || Boolean(current.earlier));
  // One closed Thinking fold per turn; it keeps the reader's open state while the text streams in.
  const thought = current.thinking ?? '';
  if (thinking.dataset.turnKey !== current.turnKey) { thinking.dataset.turnKey = current.turnKey; thinking.open = false; }
  setHidden(thinking, !thought);
  if (parts.thought.textContent !== thought) {
    parts.thought.textContent = thought;
    // More text can overflow a body already at its maximum height without resizing it.
    if (thinking.open) scheduleThinkingOverflow(parts.thought);
  }
  bindFileLinkContext(output, context);
  const text = current.text, painted = parts.painted;
  // A reset or tail trim discards characters, so visible growth is smaller than the appended count.
  const append = painted?.stream === current && painted.seq === current.liveMsgSeq && text.length - painted.length === current.bodyWritten - painted.written;
  streamMarkdown(output, text, transcript, { append });
  parts.painted = { stream: current, length: text.length, written: current.bodyWritten, seq: current.liveMsgSeq };
  setHidden(parts.streaming, Boolean(finishing || current.retainedMessageKey));
  const appeared = message.hidden && Boolean(text);
  setHidden(message, !text);
  if (appeared && message.parentElement?.classList.contains('turn-card-reply-content')) fadeInReply(message);
  if (card && card.hasAttribute('data-done') !== Boolean(finishing)) card.toggleAttribute('data-done', Boolean(finishing));
  const label = current.status || 'Working…'; if (status.textContent !== label) status.textContent = label;
  setHidden(status, Boolean(finishing) || current.approvals.size > 0 || current.inputs.size > 0);
  const bot = main ? botForThread() : undefined;
  if (bot) botThread.paintWorking(region, bot, provider()?.name || 'the agent', () => state.streams.get(sessionId), Boolean(finishing));
  updateWorkTimer();
  // Following needs no pin here: Markdown paints pin after themselves, and the ResizeObserver after layout.
  // A write that would not move the scroller still ends a WKWebView momentum scroll: skip it.
  if (readingTool) { if (Math.abs(transcript.scrollTop - scrollTop) >= 0.5) transcript.scrollTop = scrollTop; if (main) noteTranscriptTop(transcript.scrollTop); }
}
type StreamParts = {
  card: HTMLElement | null; header: HTMLElement | null;
  activity: HTMLDetailsElement; thinking: HTMLDetailsElement; thought: HTMLElement; tools: HTMLElement; status: HTMLElement;
  message: HTMLElement; streaming: HTMLElement; output: HTMLElement; errors: HTMLElement; accountSwitches: HTMLElement; approvals: HTMLElement; inputs: HTMLElement;
  painted?: { stream: Stream; length: number; written: number; seq?: number };
};
/** renderStream's elements, kept until the region's markup is rebuilt. */
const streamParts = new WeakMap<HTMLElement, StreamParts>();
function unobserveStreamThought(region: HTMLElement | null): void {
  if (!region) return;
  const parts = streamParts.get(region);
  if (parts) {
    thinkingResize.unobserve(parts.thought);
    streamParts.delete(region);
  }
}
const pendingThinkingOverflow = new WeakSet<Element>();
function scheduleThinkingOverflow(output: Element): void {
  if (pendingThinkingOverflow.has(output)) return;
  pendingThinkingOverflow.add(output);
  requestAnimationFrame(() => {
    pendingThinkingOverflow.delete(output);
    if (output.isConnected) applyThinkingOverflow(output, isThinkingScrollable(output));
  });
}
function isThinkingScrollable(output: Element): boolean {
  const { clientWidth, clientHeight } = output;
  return clientWidth > 0 && clientHeight > 0
    && (output.scrollWidth > clientWidth + 1 || output.scrollHeight > clientHeight + 1);
}
function applyThinkingOverflow(output: Element, scrollable: boolean): void {
  if (scrollable) {
    if (output.getAttribute('tabindex') !== '0') output.setAttribute('tabindex', '0');
    if (output.getAttribute('role') !== 'region') output.setAttribute('role', 'region');
    if (output.getAttribute('aria-label') !== 'Thinking output') output.setAttribute('aria-label', 'Thinking output');
  } else {
    if (output.hasAttribute('tabindex')) output.removeAttribute('tabindex');
    if (output.hasAttribute('role')) output.removeAttribute('role');
    if (output.hasAttribute('aria-label')) output.removeAttribute('aria-label');
  }
}
const thinkingResize = new ResizeObserver(entries => {
  const updates = entries.map(({ target }) => ({
    target, scrollable: target.isConnected ? isThinkingScrollable(target) : undefined,
  }));
  for (const { target, scrollable } of updates) {
    if (scrollable === undefined) thinkingResize.unobserve(target);
    else applyThinkingOverflow(target, scrollable);
  }
});
/** Tool keys whose row the live header mirrors (renderStream); each grows in once its step shows (revealRow). */
// ponytail: keys of a run stopped mid-step stay in the set; a few short strings per stopped step.
const mirroredRows = new Set<string>();
function queryStreamParts(region: HTMLElement): StreamParts {
  const part = <T extends HTMLElement = HTMLElement>(selector: string): T => region.querySelector<T>(selector)!;
  const activity = part<HTMLDetailsElement>('.turn-activity'), thinking = part<HTMLDetailsElement>('.thinking-block');
  return {
    card: region.querySelector<HTMLElement>('.turn-card.is-live'),
    header: activity.querySelector<HTMLElement>('.turn-activity-label'),
    activity, thinking, thought: thinking.lastElementChild as HTMLElement,
    tools: part('.live-tools'), status: part('.live-status'), message: part('.live-message'), streaming: part('.streaming-label'),
    output: part('.live-text'), errors: part('.live-errors'), accountSwitches: part('.live-account-switches'), approvals: part('.live-approvals'), inputs: part('.live-inputs'),
  };
}
const setHidden = (node: HTMLElement, hidden: boolean): void => { if (node.hidden !== hidden) node.hidden = hidden; };
const liveGroupEntries = new WeakMap<HTMLElement, LiveTool[]>();
const liveErrorHtml = new WeakMap<Element, string>();
/* Thread errors (pure helpers in thread-errors.ts): identical errors are one row with a count, the full text folds
 * open under a disclosure, and a row (or every row of a turn) can be dismissed, with Undo in the toast. Clicks reach
 * `action` by delegation. */
/** A transient error row a turn boundary wrote for a live row (materializeTurn): `count` events in one row, and the
 * saved rows of those events, which dismissing the transient row deletes. */
type CountedMessage = Message & { count?: number; savedIds?: number[] };
/** "3 errors dismissed" where an emptied turn's error box was; plain muted text, not announced (the toast was). */
function dismissedNoteHtml(turn: ShownTurn): string {
  const count = turn.dismissedErrors ?? 0;
  return count && !turn.errors.length ? `<p class="errors-dismissed-note">${count === 1 ? '1 error' : `${count} errors`} dismissed</p>` : '';
}
/** Drops dismissed error rows (hiddenErrors, and a mirrored thread's run copies, runHides) and folds errors-only turns
 * into the turn before (foldErrorTurns). */
function withErrorTurns(turns: TranscriptTurn[]): ShownTurn[] {
  const sessionId = turns.find(turn => turn.errors.length)?.errors[0].sessionId, hides = sessionId ? runHides.get(sessionId) : undefined;
  const fromRun = hides?.length ? hiddenRunErrors(turns.flatMap(turn => [turn.user, turn.coordination, ...turn.activity, turn.final, ...turn.errors, ...turn.notes].filter((message): message is Message => Boolean(message))), hides) : undefined;
  if (!hiddenErrors.size && !fromRun?.size) return foldErrorTurns(turns, () => false);
  return foldErrorTurns(turns, message => hiddenErrors.has(message.id) || Boolean(fromRun?.has(message.id)));
}
/** Whether a live disclosure the reader opened carries over to this row: the live row itself, or the run's saved rows. */
function liveErrorOpen(group: ErrorGroup, sessionId: string, live: boolean): boolean {
  const saved = openLiveErrors.get(`${sessionId}|${group.key}`);
  if (!saved) return false;
  return live || group.ids.some(id => typeof id === 'number' && (id < 0 || saved.has(id)));
}
/** The saved error row a Retry on this session's rows stands for, when the thread ends in a failed turn
 * `retry_last_turn` would run again (storage.rs `last_failed_turn` + `has_message_after`): the newest error
 * row, live or saved, while no user row follows it. Undefined — no buttons: an older turn's errors, a thread
 * that moved on, a run still up, a team's lead (its architect retries) or a mirror (its computer does). */
function retryTargetId(sessionId: string): number | undefined {
  if (sessionId !== state.sessionId) return undefined;
  const task = state.sessions.find(item => item.id === sessionId);
  // A team snapshot (loaded or null) marks a thread as a lead's: its retries belong to the architect,
  // the way send_target refuses them natively. Undefined just means it has not been looked up yet.
  if (!task || task.remoteDevice || teams.get(sessionId) || isRunning(sessionId) || finishingStreams.has(sessionId)) return undefined;
  let newest: number | undefined;
  const bump = (id: number | string): void => { if (typeof id === 'number' && id > 0 && (newest === undefined || id > newest)) newest = id; };
  for (const message of threadMessages(sessionId) ?? []) if (message.role === 'error') { bump(message.id); for (const saved of (message as CountedMessage).savedIds ?? []) bump(saved); }
  const stream = state.streams.get(sessionId) ?? finishingStreams.get(sessionId)?.stream;
  for (const tool of stream?.tools ?? []) if (isLiveError(tool) && !tool.dismissed) for (const saved of tool.savedIds ?? []) bump(saved);
  const newestError = newest;
  if (newestError === undefined) return undefined;
  if ((threadMessages(sessionId) ?? []).some(message => message.role === 'user' && message.id > newestError)) return undefined;
  return newestError;
}
/** Whether a row shows Retry beside Sign in (retryTargetId): its own ids must hold that row. */
const showsRetry = (group: ErrorGroup, sessionId: string): boolean => { const target = retryTargetId(sessionId); return target !== undefined && group.ids.includes(target); };
function errorRowHtml(group: ErrorGroup, scope: string, sessionId: string, live = false, failure?: TurnFailure): string {
  const { summary, detail } = errorSummary(group.content);
  // The classified failure this row stands for: given for a live row's entry, else its saved envelope.
  const turnFailure = failure ?? parseTurnFailure(group.content);
  // Unique per session, scope and row; the By the way panel prefixes its copies (scopeErrorIds), tiles drop ids.
  const baseId = `err-${[sessionId, scope, String(group.ids[0])].join('-').replace(/[^\w-]/g, '_')}`, detailId = `${baseId}-detail`;
  const open = detail !== null && (openErrors.has(`${scope}|${group.key}`) || liveErrorOpen(group, sessionId, live));
  const count = group.count > 1 ? `<span class="error-row-count"><span aria-hidden="true">×${group.count}</span><span class="sr-only">Repeated ${group.count} times</span></span>` : '';
  // Retry on the thread's last failed turn; Sign in beside it when the failure is a login with a known command
  // (failure.rs login_command, passed through as-is). Older turns' rows, tiles and btw copies get neither.
  const retriable = showsRetry(group, sessionId);
  const retry = retriable ? `<button type="button" class="secondary-button error-row-action" data-action="retry-last-turn" data-session="${escape(sessionId)}" aria-label="Retry the failed turn" aria-describedby="${baseId}-summary">Retry</button>` : '';
  const signIn = retriable && turnFailure?.loginCommand ? `<button type="button" class="secondary-button error-row-action" data-action="sign-in-harness" data-session="${escape(sessionId)}" data-login-command="${escape(turnFailure.loginCommand)}" aria-label="Sign in to fix this error" aria-describedby="${baseId}-summary">Sign in</button>` : '';
  const toggle = detail === null ? '' : `<button type="button" class="error-row-button error-row-toggle" data-action="toggle-error" aria-label="Error details" aria-describedby="${baseId}-summary" aria-expanded="${open}" aria-controls="${detailId}">${icon('chevron')}</button>`;
  const dismiss = `<button type="button" class="error-row-button error-row-dismiss" data-action="dismiss-error" aria-label="Dismiss error" aria-describedby="${baseId}-summary">${icon('close')}</button>`;
  // Focusable so the keyboard can scroll a long detail (WKWebView does not scroll an unfocusable overflow box); a named
  // region, so a screen reader reads its text after the summary that names it.
  const body = detail === null ? '' : `<pre class="error-row-detail" id="${detailId}" role="region" aria-labelledby="${baseId}-summary" tabindex="0"${open ? '' : ' hidden'}>${escape(detail)}</pre>`;
  return `<div class="message-error error-row" data-error-key="${escape(group.key)}" data-error-scope="${escape(scope)}" data-error-ids="${escape(group.ids.join(' '))}" data-error-count="${group.count}" data-session="${escape(sessionId)}"${live ? ' data-live' : ''}><div class="error-row-head"><span class="error-row-icon" data-state-tone="danger" aria-hidden="true">${icon('alert')}</span><span class="error-row-summary" id="${baseId}-summary">${escape(summary)}</span>${count}${signIn}${retry}${toggle}${dismiss}</div>${body}</div>`;
}
/** The By the way panel can show the open thread too: its error rows get their own ids (and references to them). */
function scopeErrorIds(root: HTMLElement): void {
  root.querySelectorAll<HTMLElement>('.message-error [id^="err-"]').forEach(node => { node.id = 'btw-' + node.id; });
  for (const attribute of ['aria-controls', 'aria-labelledby', 'aria-describedby']) {
    root.querySelectorAll<HTMLElement>(`.message-error [${attribute}^="err-"]`).forEach(node => node.setAttribute(attribute, 'btw-' + node.getAttribute(attribute)));
  }
}
const dismissAllHtml = (groups: number): string => groups > 1 ? '<div class="error-dismiss-all-row"><button type="button" class="error-dismiss-all" data-action="dismiss-errors">Dismiss all</button></div>' : '';
/** A turn's saved errors, grouped, in one `.thread-errors` box (none at all when every error was dismissed). */
function savedErrorsHtml(errors: Message[], scope: string, sessionId: string, extraClass = ''): string {
  if (!errors.length) return '';
  // A transient row (materializeTurn) stands in for saved rows too: dismissing it deletes those.
  const savedOf = new Map(errors.map(error => [error.id, (error as CountedMessage).savedIds ?? []]));
  // Each row's classified failure, if its content is an envelope: the group's actions read the first one found.
  const envelopes = new Map(errors.map(error => [error.id, parseTurnFailure(error.content)]));
  const failureOf = (group: ErrorGroup): TurnFailure | undefined => group.ids.map(id => envelopes.get(id as number)).find(Boolean);
  const groups = groupErrors(errors).map(group => ({ ...group, ids: [...group.ids, ...group.ids.flatMap(id => savedOf.get(id as number) ?? [])] }));
  return `<div class="thread-errors${extraClass ? ' ' + extraClass : ''}">${groups.map(group => errorRowHtml(group, scope, sessionId, false, failureOf(group))).join('')}${dismissAllHtml(groups.length)}</div>`;
}
/** A live error row keeps at most the last this many characters (the tool path bounds its text the same way). */
const LIVE_ERROR_CHARS = 8192;
const isLiveError = (tool: LiveTool): boolean => Boolean(tool.statusOnly) && typeof tool.content === 'string';
/** The live turn's errors (one row per key, already counted by addLiveError) and a failed saved-page load. Redrawn only
 * when its markup changes; a focused control in it is focused again in the new markup. */
function paintLiveErrors(container: HTMLElement, current: Stream, sessionId: string, loadError?: string): void {
  const tools = current.tools.filter(tool => isLiveError(tool) && !tool.dismissed);
  // The stream key first (it names the row), then the saved rows its events became.
  const groups = tools.map(tool => ({ key: errorKey(tool.content as string), content: stripErrorPrefix(tool.content as string), count: tool.count ?? 1, ids: [tool.key, ...(tool.savedIds ?? [])] }));
  const failures = new Map(tools.map(tool => [tool.key, tool.failure || tool.loginCommand ? { text: '', failure: tool.failure, loginCommand: tool.loginCommand } as TurnFailure : undefined]));
  const html = groups.map(group => errorRowHtml(group, 'live:' + current.turnKey, sessionId, true, failures.get(String(group.ids[0])))).join('') + dismissAllHtml(groups.length);
  paintRetryRow(container, sessionId, loadError);
  if (liveErrorHtml.get(container) === html) return;
  const focused = container.contains(document.activeElement) ? document.activeElement as HTMLElement : null;
  const focusKey = focused?.closest<HTMLElement>('.message-error')?.dataset.errorKey, focusAction = focused?.dataset.action;
  // The Retry row (paintRetryRow) is left in place: only the live rows before it are rewritten.
  for (const child of [...container.children]) if (!child.classList.contains('live-retry')) child.remove();
  container.insertAdjacentHTML('afterbegin', html); liveErrorHtml.set(container, html);
  if (focusAction) refocusError(container, focusKey, focusAction);
  // After this frame's follow-to-bottom, so the room is measured where the rows end up.
  requestAnimationFrame(() => { const toast = $('#toast'); if (!toast.hidden) makeToastRoom(toast); });
}
function refocusError(root: ParentNode, key: string | undefined, action: string, scope?: string): void {
  const row = key ? `.message-error[data-error-key="${CSS.escape(key)}"]${scope ? `[data-error-scope="${CSS.escape(scope)}"]` : ''} ` : '';
  root.querySelector<HTMLElement>(`${row}[data-action="${CSS.escape(action)}"]`)?.focus({ preventScroll: true });
}
/** An identical error bumps its row's count (a dismissed row stays dismissed: the repeat starts a new row, which an Undo
 * merges back, mergeLiveErrors). Its toast
 * shows once per `shouldAnnounce` window, and only when the row is not already in front of the reader
 * (shouldToastLiveError). */
function addLiveError(current: Stream, sessionId: string, text: string, savedId?: number, failure?: TurnFailure): void {
  // Bounded like a tool row's text (the saved row keeps the backend's own bound); identity is savedId, never the text.
  const content = 'Error: ' + (text.length > LIVE_ERROR_CHARS ? text.slice(-LIVE_ERROR_CHARS) : text), key = errorKey(content);
  const saved = savedId === undefined ? [] : [savedId];
  const same = current.tools.find(tool => isLiveError(tool) && !tool.dismissed && errorKey(tool.content as string) === key);
  if (same) current.tools = current.tools.map(tool => tool === same ? { ...tool, count: (tool.count ?? 1) + 1, savedIds: [...(tool.savedIds ?? []), ...saved] } : tool);
  else { current.tools.push({ key: 'error:' + transientId--, content, statusOnly: true, savedIds: saved, ...(failure?.failure ? { failure: failure.failure } : {}), ...(failure?.loginCommand ? { loginCommand: failure.loginCommand } : {}) }); trimLiveActivity(current, sessionId); }
  // A disclosure opened on this row stays open on the saved row this event became.
  const open = openLiveErrors.get(`${sessionId}|${key}`);
  if (open && savedId !== undefined) openLiveErrors.set(`${sessionId}|${key}`, new Set([...open, savedId]));
  current.revision++;
  const onScreen = sessionId === state.sessionId && state.view === 'conversation' && !settingsView;
  const toastKey = `${sessionId}|${key}`, last = lastErrorToasts.get(toastKey);
  const now = Date.now(), fresh = shouldAnnounce(last === undefined ? null : { key, at: last }, key, now);
  if (fresh) {
    lastErrorToasts.delete(toastKey); lastErrorToasts.set(toastKey, now);
    if (lastErrorToasts.size > OPEN_ERRORS_MAX) lastErrorToasts.delete(lastErrorToasts.keys().next().value!);
  }
  // The row in front of the reader needs no toast, but the toast was also what a screen reader heard.
  if (!shouldToastLiveError({ onScreen, attended: !document.hidden && document.hasFocus(), undoShowing: Boolean(toastUndo) })) { if (fresh) announce(stripErrorPrefix(content)); return; }
  if (fresh) notifyError(errorSummary(text).summary);
}
function toggleError(button: HTMLElement): void {
  const row = button.closest<HTMLElement>('.message-error'), detail = row?.querySelector<HTMLElement>('.error-row-detail');
  if (!row || !detail) return;
  const open = button.getAttribute('aria-expanded') !== 'true', id = `${row.dataset.errorScope}|${row.dataset.errorKey}`;
  const liveId = `${row.dataset.session}|${row.dataset.errorKey}`;
  openErrors.delete(id); openLiveErrors.delete(liveId);
  if (open && row.hasAttribute('data-live')) openLiveErrors.set(liveId, new Set(rowSavedIds(row)));
  else if (open) openErrors.add(id);
  if (openErrors.size > OPEN_ERRORS_MAX) openErrors.delete(openErrors.values().next().value!);
  if (openLiveErrors.size > OPEN_ERRORS_MAX) openLiveErrors.delete(openLiveErrors.keys().next().value!);
  button.setAttribute('aria-expanded', String(open)); detail.hidden = !open;
}
/** Redraws every view of a thread's errors: the open transcript, the By the way panel and its tile. */
function redrawErrors(sessionId: string): void {
  hiddenErrorsRevision++;
  if (sessionId === state.sessionId) { renderTranscript(true); renderStream(); }
  btwPanel.refresh();
  tiles.event(sessionId);
}
/** The loaded page of a thread's saved messages: the open thread's, else its tile's or cached page. */
const threadMessages = (sessionId: string): Message[] | undefined => sessionId === state.sessionId ? state.messages : (tilePages.get(sessionId) ?? threadPages.get(sessionId))?.messages;
const errorStream = (sessionId: string): Stream | undefined => state.streams.get(sessionId) ?? finishingStreams.get(sessionId)?.stream;
/** The saved row ids a rendered error row stands for (positive ids in `data-error-ids`). */
const rowSavedIds = (row: HTMLElement): number[] => (row.dataset.errorIds ?? '').split(' ').map(Number).filter(id => Number.isSafeInteger(id) && id > 0);
/* Dismissing live errors. The backend saves each error event as a row before it emits the event, and the event carries
 * that row's id (`data.messageId`, lib.rs `attach_message_id`; savedErrorId). The live row keeps the ids of the events it
 * stands for (LiveTool.savedIds, also on the transient row materializeTurn writes), so dismissing it is dismissing those
 * saved rows: they hide at once (hiddenErrors, the live row by its `dismissed` flag), Undo shows them again, and the
 * native delete runs when the Undo toast settles, as for any saved row. An event without an id (the backend could not
 * save it, or a task mirrored from another computer, whose ids name the host's rows) is dismissed in the view only.
 * Deletes not yet confirmed are kept in localStorage (journalDismissals) and replayed at the next launch, since quitting
 * can end the webview before an IPC call finishes. */
/** Dismisses one row or every row of a `.thread-errors` box: the rows hide at once and the toast offers Undo; saved rows
 * are deleted natively only when that toast settles (commitDismiss). */
function dismissErrors(target: HTMLElement | null): void {
  const rows = !target ? [] : target.matches('.message-error') ? [target] : [...target.querySelectorAll<HTMLElement>('.message-error[data-error-key]')];
  const sessionId = rows[0]?.dataset.session;
  if (!target || !sessionId) return;
  const single = target.matches('.message-error');
  const box = rows[0].closest('.thread-errors'), siblings = box ? [...box.querySelectorAll<HTMLElement>('.message-error[data-error-key]')] : [];
  const neighbour = single ? siblings[siblings.indexOf(target) + 1] ?? siblings[siblings.indexOf(target) - 1] : undefined;
  const pending: PendingDismiss = { sessionId, saved: [], transient: [], liveTools: [], runHides: [], focus: { key: rows[0].dataset.errorKey!, scope: rows[0].dataset.errorScope!, action: single ? 'dismiss-error' : 'dismiss-errors' } };
  // A thread that runs on another computer shows this computer's copies, which the mirror's backfill could copy again:
  // dismissing there only hides them for this app session (with the transient ids), never deletes them. Its live rows
  // carry no saved id, so the run's copies, which arrive when it ends, are hidden by key (runHides).
  const task = taskOf(sessionId), mirrored = Boolean(task?.remoteDevice);
  // A bot thread's failover reads the failed turn's error rows when the run ends (bots/failover.rs failed_turn), so
  // errors dismissed while it runs are hidden for this app session and never deleted.
  const viewOnly = mirrored || (sidebarBots.some(bot => bot.projectId === task?.projectId || bot.desktopSession === sessionId) && isRunning(sessionId));
  const newest = mirrored ? threadMessages(sessionId)?.reduce((max, message) => Math.max(max, message.id), 0) : undefined;
  for (const row of rows) {
    const ids = (row.dataset.errorIds ?? '').split(' ').filter(Boolean);
    if (row.hasAttribute('data-live')) pending.liveTools.push(ids[0]);
    if (row.hasAttribute('data-live') && newest !== undefined) pending.runHides.push({ key: row.dataset.errorKey!, after: newest });
    (viewOnly ? pending.transient : pending.saved).push(...rowSavedIds(row));
    pending.transient.push(...ids.map(Number).filter(id => Number.isInteger(id) && id < 0));
  }
  applyDismiss(pending);
  redrawErrors(sessionId);
  if (neighbour) refocusError(document, neighbour.dataset.errorKey, 'dismiss-error', neighbour.dataset.errorScope);
  // The last error went with its box: the keyboard continues from the composer, not from <body>.
  const active = document.activeElement;
  if (!active || active === document.body || !active.isConnected) promptField()?.focus({ preventScroll: true });
  // Replacing this toast with another dismissal settles (commits) the one before; other notices wait (toastQueue).
  notify(rows.length === 1 ? 'Error dismissed' : `${rows.length} errors dismissed`, () => undoDismiss(pending), { settle: () => commitDismiss(pending) });
  pendingDismiss = pending;
  journalDismissals();
}
function setLiveDismissed(pending: PendingDismiss, dismissed: boolean): void {
  const current = errorStream(pending.sessionId);
  if (!current || !pending.liveTools.length) return;
  const tools = current.tools.map(tool => pending.liveTools.includes(tool.key) ? { ...tool, dismissed } : tool);
  current.tools = dismissed ? tools : mergeLiveErrors(tools); current.revision++;
}
/** One shown live row per key: a restored row takes in the repeat that started a new row while it was dismissed
 * (addLiveError), at the earlier row's place, so a later dismissal carries every saved id. */
function mergeLiveErrors(tools: LiveTool[]): LiveTool[] {
  const merged: LiveTool[] = [], at = new Map<string, number>();
  for (const tool of tools) {
    const key = isLiveError(tool) && !tool.dismissed ? errorKey(tool.content as string) : undefined, index = key === undefined ? undefined : at.get(key);
    if (index === undefined) { if (key !== undefined) at.set(key, merged.length); merged.push(tool); continue; }
    const kept = merged[index];
    merged[index] = { ...kept, count: (kept.count ?? 1) + (tool.count ?? 1), savedIds: [...(kept.savedIds ?? []), ...(tool.savedIds ?? [])] };
  }
  return merged;
}
function applyDismiss(pending: PendingDismiss): void {
  for (const id of [...pending.saved, ...pending.transient]) hiddenErrors.add(id);
  if (pending.runHides.length) {
    runHides.set(pending.sessionId, [...(runHides.get(pending.sessionId) ?? []), ...pending.runHides]);
    let total = [...runHides.values()].reduce((sum, hides) => sum + hides.length, 0);
    for (const [sessionId, hides] of runHides) {
      if (total <= RUN_HIDES_MAX) break;
      const drop = Math.min(hides.length, total - RUN_HIDES_MAX);
      if (drop === hides.length) runHides.delete(sessionId); else runHides.set(sessionId, hides.slice(drop));
      total -= drop;
    }
  }
  setLiveDismissed(pending, true);
}
/** Undo: the rows come back where they were, and focus returns to the control that dismissed them. */
function undoDismiss(pending: PendingDismiss): void {
  if (pendingDismiss !== pending) return;
  pendingDismiss = null;
  for (const id of [...pending.saved, ...pending.transient]) hiddenErrors.delete(id);
  const hides = (runHides.get(pending.sessionId) ?? []).filter(hide => !pending.runHides.includes(hide));
  if (hides.length) runHides.set(pending.sessionId, hides); else runHides.delete(pending.sessionId);
  setLiveDismissed(pending, false);
  journalDismissals();
  redrawErrors(pending.sessionId);
  const active = document.activeElement;
  if (active && active !== document.body && active.isConnected && !$('#toast').contains(active)) return;
  const { key, scope, action } = pending.focus;
  const row = document.querySelector<HTMLElement>(`.message-error[data-error-key="${CSS.escape(key)}"][data-error-scope="${CSS.escape(scope)}"]`);
  const control = action === 'dismiss-errors' ? row?.closest('.thread-errors')?.querySelector<HTMLElement>('[data-action="dismiss-errors"]') : row?.querySelector<HTMLElement>('[data-action="dismiss-error"]');
  control?.focus({ preventScroll: true });
}
/** The undo window passed: delete the saved rows (in any thread, open or not, the run over or not: they exist). */
function commitDismiss(pending: PendingDismiss): void {
  if (pendingDismiss !== pending) return;
  pendingDismiss = null;
  if (pending.saved.length) void deleteSavedErrors(pending.sessionId, pending.saved);
  journalDismissals();
}
/** Commits a dismissal still waiting on its Undo (the toast leaves with it): on leaving or hiding the window, and on a
 * thread switch. */
function flushPendingDismiss(): void {
  if (!pendingDismiss) return;
  if (toastSettle) dismissToast(); else commitDismiss(pendingDismiss);
}
window.addEventListener('pagehide', flushPendingDismiss);
document.addEventListener('visibilitychange', () => { if (document.hidden) flushPendingDismiss(); });
/** Saved ids whose native delete has started but not answered yet. */
const unconfirmedDeletes = new Map<string, Set<number>>();
async function deleteSavedErrors(sessionId: string, ids: number[]): Promise<void> {
  const unconfirmed = unconfirmedDeletes.get(sessionId) ?? new Set<number>();
  unconfirmedDeletes.set(sessionId, unconfirmed);
  for (const id of ids) unconfirmed.add(id);
  journalDismissals();
  const failed: number[] = [];
  for (let start = 0; start < ids.length; start += DISMISS_BATCH) {
    const batch = ids.slice(start, start + DISMISS_BATCH);
    try { await call<number>('dismiss_error_messages', { sessionId, ids: batch }); }
    catch (error) { console.error('dismiss_error_messages failed', error); failed.push(...batch); }
  }
  for (const id of ids) unconfirmed.delete(id);
  if (!unconfirmed.size) unconfirmedDeletes.delete(sessionId);
  journalDismissals();
  if (!failed.length) return;
  for (const id of failed) hiddenErrors.delete(id);
  redrawErrors(sessionId);
  notifyError("Couldn't dismiss the error. It's shown again.");
}
const DISMISS_JOURNAL_KEY = 'pandacode.errors.pendingDeletes';
/** Stores what a quit right now would lose: unconfirmed deletes and the pending dismissal (leaving commits it).
 * Replayed by replayDismissals at the next launch. */
function journalDismissals(): void {
  const saved = new Map([...unconfirmedDeletes].map(([sessionId, ids]) => [sessionId, new Set(ids)]));
  if (pendingDismiss?.saved.length) saved.set(pendingDismiss.sessionId, new Set([...(saved.get(pendingDismiss.sessionId) ?? []), ...pendingDismiss.saved]));
  const raw = dismissJournal(saved);
  try { if (raw) localStorage.setItem(DISMISS_JOURNAL_KEY, raw); else localStorage.removeItem(DISMISS_JOURNAL_KEY); }
  catch (error) { console.error('Could not keep dismissed errors for the next launch', error); }
}
/** At launch: hides and deletes what the last session dismissed but could not finish deleting (journalDismissals),
 * for threads that still exist. */
function replayDismissals(): void {
  let raw: string | null = null;
  try { raw = localStorage.getItem(DISMISS_JOURNAL_KEY); } catch (error) { console.error('Could not read dismissed errors', error); }
  const saved = parseDismissJournal(raw), known = new Set(state.sessions.map(task => task.id));
  for (const [sessionId, ids] of saved) if (known.has(sessionId)) { for (const id of ids) hiddenErrors.add(id); void deleteSavedErrors(sessionId, ids); }
  journalDismissals();
}
/** Patch only changed groups; text frames do not recreate tool controls or open details. */
function paintLiveActivity(region: HTMLElement, current: Stream, transcript: HTMLElement, context: FileLinkContext): void {
  const host = region.querySelector<HTMLElement>('.live-tools')!;
  const liveMessage = region.querySelector<HTMLElement>('.live-message')!;
  const previous = new Map([...host.children].map(node => [(node as HTMLElement).dataset.streamKey, node as HTMLElement]));
  const next: HTMLElement[] = [];
  const commentary: { node: HTMLElement; content: string }[] = [];
  /** Where the latest text falls among the steps, though it shows in the card's reply. */
  let narratedAt = -1;
  // Live worker lines follow the call that spawned them, so later activity stays below them.
  // ponytail: anchors every live worker after the turn's first dispatch; a second dispatch's workers join them.
  const tools = current.tools.filter(tool => !tool.statusOnly);
  // Card threads keep the host inside the card. Chat rows can also place it after the region.
  const workers = region.querySelector<HTMLElement>('#team-progress-host') ?? region.parentElement?.querySelector<HTMLElement>(':scope > #team-progress-host');
  const dispatch = workers ? tools.findIndex(tool => typeof tool.content !== 'string' && /dispatch_workers/.test(tool.content.name)) : -1;
  const toolRuns = (entries: LiveTool[]) => groupToolRuns(entries, tool => tool.commentary ? undefined : tool.key);
  const runs = dispatch < 0 ? toolRuns(tools) : [...toolRuns(tools.slice(0, dispatch + 1)), null, ...toolRuns(tools.slice(dispatch + 1))];
  if (current.omittedActivity) {
    const note = previous.get('omitted') ?? document.createElement('p');
    note.className = 'activity-limit'; note.dataset.streamKey = 'omitted';
    note.textContent = 'Earlier activity will be available in saved history.';
    next.push(note);
  }
  for (const run of runs) {
    if (!run) { next.push(workers!); continue; }
    if (run.kind === 'message') {
      // In a card the latest text stays in the reply, even between steps; it joins the trace when newer text replaces it.
      if (run.item.key === current.retainedMessageKey) { if (region.querySelector('.turn-card-reply-content')) narratedAt = next.length; else next.push(liveMessage); continue; }
      const key = run.item.key;
      let node = previous.get(key);
      if (!node) {
        node = document.createElement('article'); node.className = 'message agent-message activity-commentary-message';
        node.dataset.streamKey = key;
        node.innerHTML = `<div class="message-content activity-commentary" data-commentary="${escape(key)}"></div>`;
      }
      next.push(node); commentary.push({ node: node.querySelector<HTMLElement>('[data-commentary]')!, content: run.item.content as string });
    } else {
      const key = 'group:' + run.key;
      let node = previous.get(key);
      const previousEntries = node ? liveGroupEntries.get(node) : undefined;
      if (!node) {
        const html = renderToolGroup(run.items, true, true);
        const template = document.createElement('template'); template.innerHTML = html;
        node = template.content.firstElementChild as HTMLElement; node.dataset.streamKey = key;
      } else if (!previousEntries || previousEntries.length !== run.items.length || run.items.some((entry, index) => entry !== previousEntries[index])) {
        patchToolGroup(node, run.items, previousEntries ?? []);
      }
      liveGroupEntries.set(node, run.items);
      next.push(node);
    }
  }
  // The last narrative stays at its original position when tools follow it.
  // New text takes over the stable live node after the accumulated work.
  if (!next.includes(liveMessage)) {
    const home = region.querySelector('.turn-card-reply-content'), activity = region.querySelector('.turn-activity')!;
    if (home) { if (liveMessage.parentElement !== home) home.append(liveMessage); }
    else if (activity.nextElementSibling !== liveMessage) activity.after(liveMessage);
  }
  const retained = new Set(next);
  if (workers?.parentElement === host && !retained.has(workers)) {
    const card = workers.closest('.turn-card');
    if (card) card.querySelector(':scope > .live-errors')!.before(workers);
    else region.after(workers);
  }
  for (const child of [...host.children]) if (!retained.has(child as HTMLElement)) child.remove();
  next.forEach((node, index) => { if (host.children[index] !== node) host.insertBefore(node, host.children[index] ?? null); });
  // Steps the agent narrated past fold once to their one-line summary, so later work never reopens them.
  const newestGroup = next.map(node => node.classList.contains('tool-group')).lastIndexOf(true);
  const narratedPast = Math.max(next.slice(0, Math.max(newestGroup, 0)).map(node => node.classList.contains('agent-message')).lastIndexOf(true), narratedAt <= newestGroup ? narratedAt : -1);
  next.slice(0, Math.max(narratedPast, 0)).forEach(node => {
    if (!node.classList.contains('tool-group') || node.dataset.earlier !== undefined) return;
    node.dataset.earlier = '';
    if (!liveTurnStaysOpen(node)) (node as HTMLDetailsElement).open = false;
  });
  for (const entry of commentary) { bindFileLinkContext(entry.node, context); streamMarkdown(entry.node, entry.content, transcript); }
}
/** One changed call redraws its own row; the summary redraws only when a member's name or status changed. */
function patchToolGroup(node: HTMLElement, items: LiveTool[], before: LiveTool[]): void {
  const fragment = (html: string) => { const template = document.createElement('template'); template.innerHTML = html; return template.content.firstElementChild as HTMLElement; };
  const tool = (entry: LiveTool) => typeof entry.content === 'string' ? decodeToolActivity(entry.content) : entry.content;
  const summaryKey = (entries: LiveTool[]) => entries.map(entry => { const item = tool(entry); return `${entry.key}\0${item?.name}\0${item?.status}`; }).join('\n');
  if (summaryKey(items) !== summaryKey(before)) {
    // The summary reads only names and statuses, so it renders from the calls without their (large) input and output.
    const bare = items.map(entry => { const item = tool(entry); return { key: entry.key, content: item ? { ...item, input: '', output: '' } : entry.content }; });
    node.querySelector('.tool-group-summary')!.innerHTML = fragment(renderToolGroup(bare, true, true)).querySelector('.tool-group-summary')!.innerHTML;
  }
  const body = node.querySelector<HTMLElement>('.tool-group-body')!;
  const rows = new Map([...body.children].map(row => [(row as HTMLElement).dataset.toolKey, row as HTMLElement]));
  const kept = new Map(before.map(entry => [entry.key, entry]));
  const changed = items.filter(entry => kept.get(entry.key) !== entry || !rows.has(entry.key));
  const views = changed.length ? captureTools(body) : new Map<string, ToolView>();
  for (const entry of changed) {
    const fresh = fragment(renderToolActivity(entry.content, entry.key));
    rows.get(entry.key)?.replaceWith(fresh); rows.set(entry.key, fresh);
  }
  const wanted = items.map(entry => rows.get(entry.key)!), keep = new Set(wanted);
  for (const row of [...body.children]) if (!keep.has(row as HTMLElement)) row.remove();
  wanted.forEach((row, index) => { if (body.children[index] !== row) body.insertBefore(row, body.children[index] ?? null); });
  if (changed.length) restoreTools(body, new Map([...views].filter(([key]) => changed.some(entry => entry.key === key))));
}
// Measured from the reference at 30 fps: the answer starts at 7.20 s, the open cards fold at 8.25 s
// and the turn folds to its summary at 9.6-9.8 s, mid-answer for any reply longer than the reference's.
const CARDS_FOLD_MS = 1050;
const TURN_FOLD_MS = 2350;
/** A card's trace folds this long into the reply, so a line of narration right before the next step does not flap it. */
const CARD_TRACE_FOLD_MS = 200;
let cancelFoldRest: (() => void) | undefined;
const answerStarts = new WeakMap<Stream, { at: number; tools: number }>();
/** One fold timer per live region ('main', or a side thread's id). */
const answerTimers = new Map<string, () => void>();
/** Milliseconds since the answer began (text after the last tool finished), or -1 while tools still run.
 * A tool that starts after narration resets it, so the trace unfolds again for the new steps. */
function answerAge(current: Stream): number {
  const tools = liveToolRecords(current);
  if (!current.text || (!tools.length && !current.earlier) || tools.some(tool => tool.status === 'running')) { answerStarts.delete(current); return -1; }
  let mark = answerStarts.get(current);
  if (!mark || mark.tools !== tools.length) answerStarts.set(current, mark = { at: Date.now(), tools: tools.length });
  return Date.now() - mark.at;
}
/** Text frames may stop before a threshold passes; repaint once when the next one is due. */
function scheduleAnswerFolds(age: number, key: string, repaint: () => void): void {
  answerTimers.get(key)?.(); answerTimers.delete(key);
  if (age < 0 || age >= TURN_FOLD_MS) return;
  const due = [CARD_TRACE_FOLD_MS, CARDS_FOLD_MS, TURN_FOLD_MS].find(threshold => threshold > age)!;
  answerTimers.set(key, afterTypingQuiet(() => { answerTimers.delete(key); repaint(); }, due - age + 16));
}
const toolRecords = new WeakMap<Stream, { revision: number; records: ToolActivity[] }>();
/** Every tool change bumps the stream's revision, so text frames reuse the last scan. */
function liveToolRecords(current: Stream): ToolActivity[] {
  const cached = toolRecords.get(current);
  if (cached?.revision === current.revision) return cached.records;
  const records = current.tools.flatMap(tool => !tool.statusOnly && !tool.commentary && typeof tool.content !== 'string' ? [tool.content] : []);
  toolRecords.set(current, { revision: current.revision, records });
  return records;
}
/** The header glyph, as in the reference: a dot cluster before the first step, the step's icon (a filled dot
 * stands in for its first frames, trace-motion.css) and level bars while the answer streams after the tools. */
function traceGlyphHtml(kind: 'dots' | 'bars' | 'step', iconName = ''): string {
  const inner = kind === 'step' ? icon(iconName) : '<i></i>'.repeat(kind === 'dots' ? 4 : 3);
  return `<span class="trace-glyph is-${kind}" aria-hidden="true">${inner}</span>`;
}
/** The live header mirrors the newest step's sentence (its leading glyph pulses while the turn runs); at the end it
 * becomes the turn's summary and the steps fold under it, as the saved turn will render. */
function paintLiveHeader(activity: HTMLDetailsElement, current: Stream, workedMs: number | undefined, answerMs: number): void {
  const label = activity.querySelector<HTMLElement>('.turn-activity-label')!;
  const tools = liveToolRecords(current), allTools = current.earlier ? [...current.earlier.tools, ...tools] : tools;
  const narrated = current.tools.some(tool => tool.commentary && tool.key !== current.retainedMessageKey);
  const last = tools[tools.length - 1];
  const status = current.inputs.size || current.approvals.size || current.status === 'Stopping agent';
  const carded = Boolean(activity.closest('.turn-card'));
  // A card folds its trace as the final reply starts (its first token after the last step), so the live card is at
  // its saved shape by the end of the run; a step focused by the reader keeps it open.
  const reading = Boolean(document.activeElement?.closest('.turn-activity-body') && activity.contains(document.activeElement));
  // Narration kept above a later step (retainedMessageKey) is not the reply.
  let early = carded ? answerMs >= CARD_TRACE_FOLD_MS && !reading && !current.retainedMessageKey : answerMs >= TURN_FOLD_MS && !narrated;
  // A result card that unfolded just before the reply began is left in sight a moment (UNFOLD_REST_MS) before the fold.
  const rest = early && carded && workedMs === undefined ? foldWait(activity) : 0;
  if (rest) {
    early = false; cancelFoldRest?.();
    cancelFoldRest = afterTypingQuiet(() => {
      cancelFoldRest = undefined;
      if (activity.isConnected) scheduleStreamPaint();
    }, rest + 16);
  }
  let mode: string, html: string, step = '';
  if (workedMs !== undefined || early) {
    // A tool-only turn folds to its summary mid-answer (a card's as the answer starts); a narrated one keeps its steps until it ends.
    mode = 'folded';
    // In a card the time stands on the right, so the label is the steps' summary; bot rows keep `Worked for`.
    html = allTools.length && (!narrated || carded) ? foldedLabelHtml(allTools) : carded ? escape('Replied') : escape(`Worked for ${formatDuration(workedMs ?? 0)}`);
  } else if (last && !status && carded && (last.status !== 'running' || last.output)) {
    // In a card, once the step the header mirrored finishes or prints, its own row shows it: the header moves on
    // to the turn's running summary (`Ran 1 command`), so header and rows never say the same thing.
    mode = 'summary';
    html = `${answerMs >= 0 ? traceGlyphHtml('bars') : ''}${foldedLabelHtml(allTools)}`;
  } else if (last && !status) {
    const trace = describeTool(last);
    mode = 'step'; step = last.id;
    // An image row already carries its thumbnail in the sentence (traceRowHtml).
    const thumb = carded && !trace.image ? stepImage(last) : '';
    html = `${answerMs >= 0 ? traceGlyphHtml('bars') : traceGlyphHtml('step', trace.icon ?? kindIcon(trace.kind))}<span class="trace-sentence">${traceRowHtml(trace)}</span>${thumb ? `<img class="turn-card-thumb" alt="" data-thumb="${escape(thumb)}" hidden>` : ''}`;
  } else {
    mode = 'status';
    // The first word reads dark and the rest dim, like the reference's `Working on it…`.
    const [first, rest] = workingLabel(current).split(/(?<=^\S+)(?=\s)/);
    html = `${traceGlyphHtml('dots')}<span class="trace-sentence is-status"><span class="trace-status-lead">${escape(first)}</span>${rest ? `<span class="trace-status-rest">${escape(rest)}</span>` : ''}</span>`;
  }
  // New steps after an early fold (the agent went back to work) unfold the trace again.
  if (mode !== 'folded' && activity.dataset.folded !== undefined) {
    // A fold still closing is called off, so its end does not shut the trace again.
    delete activity.dataset.folded; delete activity.dataset.closing;
    activity.querySelector(':scope > .turn-activity-body')?.getAnimations().forEach(animation => animation.cancel());
    activity.open = true;
  }
  const summary = activity.querySelector<HTMLElement>('.turn-activity-summary')!;
  const working = `Working for ${formatDuration(Date.now() - current.startedAt)}`;
  // A card shows the time beside the sentence, so only a bot's trace keeps it as the tooltip.
  if (!carded && workedMs === undefined && summary.title !== working) summary.title = working;
  const changed = label.dataset.mode !== mode || label.dataset.step !== step;
  if (label.dataset.html !== html) { label.innerHTML = html; label.dataset.html = html; loadStepImage(label); }
  const time = summary.querySelector<HTMLElement>('.turn-card-time');
  if (time) {
    const shown = formatDuration(workedMs ?? Date.now() - workStart(current));
    if (time.textContent !== shown) time.textContent = shown;
    if (workedMs !== undefined && time.hasAttribute('data-live')) {
      time.removeAttribute('data-live');
      const lead = time.previousElementSibling;
      if (lead?.classList.contains('turn-card-time-lead')) lead.textContent = 'took ';
    }
  }
  if (changed) { label.dataset.mode = mode; label.dataset.step = step; }
  if (changed && mode === 'step') enterHeader(label);
  else if (changed && (mode === 'folded' || mode === 'summary')) enterText(label);
  // A card's trace does not fold when the run ends: the saved card replaces it folded, and its bridge eases the height (handOffCard).
  if (mode === 'folded' && activity.dataset.folded === undefined && !liveTurnStaysOpen(activity) && !(carded && workedMs !== undefined)) foldTurn(activity, carded);
}
/** What the agent is doing before its first step (or while it waits); the elapsed time is the header's tooltip. */
// Startup and generic statuses read as the reference's `Working on it…` until the first step or a real wait.
const STARTUP_STATUS = new Set(['running', 'Working…', 'Starting agent', 'Waiting for response']);
/** A workspace image the running step looks at (a Read of a .png, say), for the header's thumbnail. */
function stepImage(tool: ToolActivity): string {
  if (tool.status !== 'running' && tool.status !== 'completed') return '';
  const match = /"(?:file_path|path|image_path)"\s*:\s*"([^"]+\.(?:png|jpe?g|gif|webp))"/i.exec(tool.input) ?? /^\s*(\S+\.(?:png|jpe?g|gif|webp))\s*$/i.exec(tool.input);
  return match?.[1] ?? '';
}
/** The header thumbnail shares the tool rows' image cache: a success stays cached, and a failure is asked again
 * when the header re-renders and a few times after `RETRY_MS` while the image stays. */
/** Forced retries the header has asked per session and image: it re-renders on every step, so without a cap a
 * missing image would be asked again about once a second for as long as it stays. */
const stepImageForced = new Map<string, number>();
const STEP_IMAGE_FORCED_LIMIT = 64;
function forceStepImage(sessionId: string, path: string): boolean {
  const key = sessionId + '\0' + path, tries = stepImageForced.get(key) ?? 0;
  if (tries >= MAX_RETRIES) return false;
  stepImageForced.delete(key);
  stepImageForced.set(key, tries + 1);
  while (stepImageForced.size > STEP_IMAGE_FORCED_LIMIT) stepImageForced.delete(stepImageForced.keys().next().value!);
  return true;
}
function loadStepImage(label: HTMLElement, retry = true, sessionId = state.sessionId): void {
  const image = label.querySelector<HTMLImageElement>('img[data-thumb]');
  if (!image || !sessionId) return;
  const path = image.dataset.thumb!;
  void toolImageCache(toolImageLoader).get(sessionId, path, { retry: retry && forceStepImage(sessionId, path) }).then(url => {
    if (!image.isConnected) return;
    if (url) { image.src = url; image.hidden = false; return; }
    retryLater(image, () => loadStepImage(label, false, sessionId));
  });
}
function workingLabel(current: Stream): string {
  let label = current.inputs.size ? 'Waiting for your answer' : current.approvals.size ? 'Waiting for approval' : current.status;
  if (current.status === 'Stopping agent') label = current.status;
  return !label || STARTUP_STATUS.has(label) ? 'Thinking' : label;
}
/** When the card's time would have started: a wake's card counts the work its exchange already did, not the wait between. */
const workStart = (current: Stream): number => current.startedAt - (current.earlier?.turn.durationMs ?? 0);
function unparkNavigation(): void {
  if (!navParked) return;
  navParked = false;
  document.getElementById?.('navigation')?.classList.remove('nav-parked');
}
function refreshWorkTimers(): void {
  const current = state.streams.get(state.sessionId), summary = document.querySelector<HTMLElement>('#stream-region .live-activity:not([data-folded]) .turn-activity-summary');
  const now = Date.now();
  if (current && summary && !summary.closest('.turn-card')) {
    const title = `Working for ${formatDuration(now - current.startedAt)}`;
    if (summary.title !== title) summary.title = title;
  }
  const time = document.querySelector<HTMLElement>('#stream-region .turn-card-time[data-live]');
  if (current && time) {
    const elapsed = formatDuration(now - workStart(current));
    if (time.textContent !== elapsed) time.textContent = elapsed;
  }
  for (const timer of document.querySelectorAll<HTMLElement>('.task-runtime')) {
    const elapsed = formatDuration(now - Number(timer.dataset.startedAt));
    const previous = timer.textContent;
    if (previous === elapsed) continue;
    timer.textContent = elapsed;
    timer.title = `Working for ${elapsed}`;
    const row = timer.closest<HTMLElement>('.task-item');
    // Only the elapsed suffix changes. Preserve the shared tip's compact project and agent line.
    if (row?.dataset.tip && previous) row.ariaLabel = row.dataset.tip = row.dataset.tip.slice(0, -previous.length) + elapsed;
  }
}
function unparkWorkTimer(): void {
  if (!workTimerParked) return;
  workTimerParked = false;
  if (!typingRecently()) refreshWorkTimers();
  updateWorkTimer();
}
function wakeIdleShed({ unparkNav = false, immediate = true } = {}): void {
  if (unparkNav) unparkNavigation();
  if (!idleShed && !workTimerParked) return;
  if (!immediate && !document.hidden) {
    if (cancelIdleWake) return;
    const frame = requestAnimationFrame(() => {
      const timer = setTimeout(wakeIdleShed, 0);
      cancelIdleWake = () => clearTimeout(timer);
    });
    cancelIdleWake = () => cancelAnimationFrame(frame);
    return;
  }
  cancelIdleWake?.();
  cancelIdleWake = undefined;
  if (idleShed) {
    idleShed = false;
    document.documentElement?.removeAttribute('data-idle-shed');
  }
  unparkWorkTimer();
}
function updateWorkTimer(): void {
  const openStreaming = state.streams.has(state.sessionId);
  if (workTimerParked && openStreaming) {
    workTimerParked = false;
    if (!typingRecently()) refreshWorkTimers();
  }
  if (document.hidden || (workTimerParked && !openStreaming) || ((!transcriptVisible() || !openStreaming) && !document.querySelector('.task-runtime'))) {
    cancelWorkTimer?.(); cancelWorkTimer = undefined; return;
  }
  if (cancelWorkTimer) return;
  // Each tick lands just past the next whole second since the prompt, so the shown time never drifts.
  const running = state.streams.get(state.sessionId);
  const wait = running ? 1000 - (Date.now() - workStart(running)) % 1000 + 4 : 1000;
  cancelWorkTimer = afterTypingQuiet(function tick() {
    if (workTimerParked && !state.streams.has(state.sessionId)) { cancelWorkTimer = undefined; return; }
    if (typingRecently()) { cancelWorkTimer = afterTypingQuiet(tick, Math.max(typingQuietWait(), 500)); return; }
    cancelWorkTimer = undefined;
    refreshWorkTimers();
    updateWorkTimer();
  }, wait);
}
// Project files, moodboards and prompt attachments share one bar; refreshing it alone
// keeps the prompt's focus and caret when something is pasted or dropped mid-sentence.
function attachmentBar(s: Session): string {
  const boardItems = (state.moodboardAttachments.get(s.id) ?? []).filter(item => item.projectId === s.projectId);
  return state.attachments.map(token => {
    const label = parseAttachedFile(s, token).label;
    return `<span title="${escape(token)}">${icon('file')}${escape(label)}<button type="button" data-action="detach" data-path="${escape(token)}" aria-label="Remove ${escape(token)}">${icon('close')}</button></span>`;
  }).join('')
    + boardItems.map(item => `<span>${icon('images')}${escape(item.name)}<button type="button" data-action="detach-moodboard" data-id="${escape(item.id)}" aria-label="Remove moodboard ${escape(item.name)}">${icon('close')}</button></span>`).join('')
    + attachments.chips(s.id);
}
/** Only prompt items and project files force a plain draft into the queue. Use the captured items at submit. */
function hasQueueAttachments(promptItems: PromptAttachment[]): boolean {
  return promptItems.length > 0 || state.attachments.length > 0;
}
const QUEUE_ATTACHMENT_HINTS = {
  text: 'Queue', label: 'Queue with attachment', title: `Queue with attachment (${shortcut('Enter')})`,
  placeholder: 'Queue a follow-up…', description: 'Enter to queue. Messages with attachments are queued.',
};
const STEER_HINTS = {
  text: 'Steer', label: 'Steer the running turn', title: `Steer: send into the running turn (${shortcut('Enter')})`,
  placeholder: 'Queue a follow-up · ⌘↩ steers now', description: `${QUEUE_PROMPT_DESCRIPTION} Command Enter to steer the running turn.`,
};
function queuesWithAttachment(s: Session | undefined): boolean {
  return Boolean(s && hasQueueAttachments(attachments.list(s.id)) && !botForThread() && !remoteOffline(s));
}
function steerHints(s: Session) {
  return queuesWithAttachment(s) ? QUEUE_ATTACHMENT_HINTS : STEER_HINTS;
}
function renderAttachmentBar(): void {
  const s = session(), bar = document.querySelector<HTMLElement>('#attachments');
  if (!s || !bar) { renderComposer(); return; }
  bar.innerHTML = attachmentBar(s);
  const action = document.querySelector<HTMLButtonElement>('#composer .steer-button'), prompt = promptField();
  if (!action || !prompt || botForThread()) return;
  const hints = steerHints(s);
  if (action.getAttribute('aria-label') === hints.label) return;
  action.setAttribute('aria-label', hints.label);
  action.title = hints.title;
  action.querySelector('span')!.textContent = hints.text;
  prompt.placeholder = hints.placeholder;
  if (!prompt.readOnly) prompt.setAttribute('aria-description', promptDescription());
  syncSteerAvailability();
}
/** Brings back a thread's kept prompt attachments when it is shown, so a restart returns the draft whole.
 * A capture pruned since it was attached can no longer be sent: its chip says so until it is removed. */
function hydrateDraftAttachments(s: Session): void {
  if (attachments.list(s.id).length) return;
  const restored = state.drafts.attachments(s.id);
  if (!restored.length) return;
  attachments.hydrate(s.id, restored);
  const images = restored.filter((item): item is PromptImage => item.kind === 'image');
  if (!images.length) return;
  void Promise.all(images.map(item => call<string | null>('prompt_image', { id: item.id })
    .then(url => ({ id: item.id, present: Boolean(url?.startsWith('data:image/')) }))
    .catch(() => ({ id: item.id, present: true }))))
    .then(results => {
      if (state.sessionId !== s.id) return;
      attachments.markMissing(s.id, results.filter(item => !item.present).map(item => item.id));
    });
}
/** Pending approvals for the open task, in the panel docked in the composer above its questions. */
/** Tasks whose grouped approval bar is expanded (the main bar and the By the way panel's are separate). */
const approvalGroupsOpen = new Set<string>();
const reviewedApprovalBatches = new Map<string, string[]>();
const visibleApprovalRows = new Map<string, ApprovalReview>();
function recordApprovalReview(sessionId: string, list: Element): ApprovalReview {
  const seen: ApprovalReview = visibleApprovalRows.get(sessionId) ?? new Map();
  visibleApprovalRows.set(sessionId, seen);
  recordVisibleApprovalRows(list, seen);
  return seen;
}
/** What the bar last showed: its host is rebuilt with the composer. A thread switch draws at once. */
let approvalBarShown: { sessionId: string; count: number; host?: HTMLElement; html?: string } = { sessionId: '', count: 0 };
function renderApprovalBar(): void {
  const host = document.querySelector<HTMLElement>('#approval-bar');
  if (!host) return;
  const sessionId = state.sessionId, count = state.streams.get(sessionId)?.approvals.size ?? 0;
  const sameSession = approvalBarShown.sessionId === sessionId;
  if (sameSession && approvalBarShown.count === 1 && count > 1) {
    approvalGroupsOpen.add(sessionId);
  }
  const html = taskApprovalsHtml(sessionId);
  const appeared = count > 0 && sameSession && approvalBarShown.count === 0;
  const changed = approvalBarShown.host !== host || approvalBarShown.html !== html;
  approvalBarShown = { sessionId, count, host, html };
  // The host outlives composer redraws, so an unchanged request list leaves its focus, scroll and review state alone.
  if (changed) updateApprovalBar(host, html);
  const list = changed && host.querySelector('.approval-list');
  if (list) recordApprovalReview(sessionId, list);
  if (!count) approvalGroupsOpen.delete(sessionId);
  if (appeared) settleUnfolded(host);
}
/** A task's pending approvals as the panel docked in its composer. */
function taskApprovalsHtml(sessionId: string): string {
  const pending = state.streams.get(sessionId)?.approvals;
  const approvals = [...pending ?? []].map(([id, text]) => ({ id, text }));
  const reviewed = JSON.stringify(reviewedApprovalBatches.get(sessionId)) === JSON.stringify(approvals.map(approval => approval.id));
  if (!reviewed) reviewedApprovalBatches.delete(sessionId);
  const seen = visibleApprovalRows.get(sessionId);
  if (!approvals.length) visibleApprovalRows.delete(sessionId);
  else if (seen) for (const id of seen.keys()) if (!pending?.has(id)) seen.delete(id);
  return approvalBarHtml(approvals, {
    busy: id => pendingApprovals.has(sessionId + id), expanded: approvalGroupsOpen.has(sessionId), reviewed, individualReview: seen,
  });
}
async function respondApproval(sessionId: string, id: string, approved: boolean): Promise<void> {
  const current = state.streams.get(sessionId), approvalKey = sessionId + id;
  if (!current?.approvals.has(id) || pendingApprovals.has(approvalKey)) return;
  pendingApprovals.add(approvalKey); renderApprovalBar(); btwPanel.event(sessionId, 'approval');
  try {
    await call('respond_approval', { sessionId, requestId: id, approved, attended: true });
    current.approvals.delete(id); current.revision++;
    // Answered here: the native cancellation event may never reach this window.
    cancelRequest('approval', sessionId, id);
    if (!current.approvals.size && current.status === 'Waiting for approval') current.status = 'Continuing task';
  } finally { pendingApprovals.delete(approvalKey); current.revision++; renderStream(); renderNavigation(); renderApprovalBar(); btwPanel.event(sessionId, 'approval'); }
}
/** Rows that unfold snap to height, then fade up 4px over ~120 ms (settleIn keeps the MOTION and reduced-motion paths). */
const settleUnfolded = (element: HTMLElement): void => settleIn(element, 4, { response: 0.07 }, 0);
/** The reference's steer arrow (↳) and effort gauge; dom.ts has no such glyphs. */
const STEER_ICON = '<svg class="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 4v7a3 3 0 0 0 3 3h10m-4-4 4 4-4 4"/></svg>';
const GAUGE_ICON = '<svg class="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4.2 16.5a8.5 8.5 0 1 1 15.6 0"/><path d="m12 13 3.5-4"/></svg>';
/* Short plain text reuses the fitted one-line height at the current width. Other input is measured once
 * after paint using the latest value. The transcript's ResizeObserver follows the actual height change. */
const PROMPT_MAX_HEIGHT = 180;
/** Everything the fitted height depends on that can change without the text changing: the box's row count and its
 *  computed metrics (height limits and font, `promptMetrics`), the width it was fitted at (-1 when unknown) and the
 *  text's natural height (scrollHeight with the box released). */
type PromptFit = { prompt: HTMLTextAreaElement; value: string; rows: number; compact: string; limits: string; width: number; natural: number };
let promptFit: PromptFit | undefined;
/** The fit of any one-line text in this box at this width, rows and metrics: every one-line text needs the same height. */
type PromptOneLine = { prompt: HTMLTextAreaElement; rows: number; limits: string; width: number; natural: number };
let promptOneLine: PromptOneLine | undefined;
/** The last measured fit of an empty box, for the next fresh one (resizePrompt); forgotten when the metrics change. */
let promptEmptyFit: { rows: number; compact: string; limits: string; natural: number } | undefined;
let promptBoxWidth = -1;
let promptObserved: HTMLTextAreaElement | null = null;
let pendingPromptResize: HTMLTextAreaElement | undefined;
/** The prompt's last computed metrics (`promptMetrics`): a keystroke reuses them instead of resolving styles.
 *  Invalidated by a new field, a resize, interface scale, theme, palette, voice compaction or newly loaded fonts. */
let promptMetricsCache: { prompt: HTMLTextAreaElement; compact: string; metrics: PromptMetrics } | undefined;
/** Voice-compact state on `#composer` (`data-voice-compact` + `--voice-prompt-height`), read without layout or style resolution. */
function promptCompactState(prompt: HTMLTextAreaElement): string {
  const composer = prompt.form;
  if (!composer?.hasAttribute('data-voice-compact')) return '';
  return `1|${composer.style.getPropertyValue('--voice-prompt-height')}`;
}
const promptResize = new ResizeObserver(entries => {
  const width = entries.at(-1)?.contentRect.width ?? 0;
  // No box to fit (a view without a composer, the prompt hidden or collapsed): forget the width, so the width it comes back
  // at re-fits even when that is the width it left at. A sub-pixel change wraps nothing.
  if (!width) { promptBoxWidth = -1; return; }
  if (Math.abs(width - promptBoxWidth) < .5) return;
  promptBoxWidth = width;
  // An empty prompt is one line at any width. Remember its measured height at the new width
  // so the first short line can use it without laying out the pane again.
  const current = promptObserved;
  if (current && current.value === '' && promptFit?.prompt === current && promptFit.value === '' && promptFit.rows === current.rows && promptFit.compact === promptCompactState(current) && current.style.height) {
    promptFit.width = width;
    promptOneLine = { prompt: current, rows: current.rows, limits: promptFit.limits, width, natural: promptFit.natural };
    return;
  }
  resizePrompt(true, Boolean(current?.value));
});
// Created once, never per render, and watching the prompt itself: its own inline size is exactly the quantity the fit
// depends on, so the send pill (62 px for Send and Stop) swapping for the wider, content-sized secondary button re-fits the
// draft even though the composer row's own box never changes. A same-thread redraw keeps the textarea connected.
// On a thread switch, resizePrompt() re-attaches the observer after one identity compare, without a layout read.
function watchPrompt(prompt: HTMLTextAreaElement | null): void {
  if (prompt === promptObserved) return;
  if (promptObserved) promptResize.unobserve(promptObserved);
  promptObserved = prompt;
  pendingPromptResize = undefined;
  // A different box is measured from scratch, at whatever width it lands at.
  promptBoxWidth = -1;
  if (prompt) promptResize.observe(prompt);
}
function resizePrompt(remeasure = false, afterInput = false): void {
  const prompt = promptField();
  watchPrompt(prompt);
  if (!prompt) { promptFit = undefined; promptOneLine = undefined; promptMetricsCache = undefined; return; }
  if (remeasure) { promptMetricsCache = undefined; promptEmptyFit = undefined; }
  const value = prompt.value, width = promptBoxWidth, compact = promptCompactState(prompt);
  const fit = promptFit?.prompt === prompt && promptFit.rows === prompt.rows && promptFit.compact === compact ? promptFit : undefined;
  const empty = promptEmptyFit;
  if (!remeasure && fit?.value === '' && !value && prompt.style.height) return;
  if (!remeasure && !value && empty?.rows === prompt.rows && empty.compact === compact) {
    applyPromptHeight(prompt, empty.natural);
    promptFit = { prompt, value, rows: prompt.rows, compact, limits: empty.limits, width, natural: empty.natural };
    return;
  }
  const cached = promptMetricsCache?.prompt === prompt && promptMetricsCache.compact === compact ? promptMetricsCache.metrics : undefined;
  // Another render must not pull an input's pending measurement into its own frame.
  const metrics = cached ?? (afterInput || pendingPromptResize === prompt ? undefined : promptMetrics(prompt));
  const one = promptOneLine;
  if (!remeasure && fit && prompt.style.height) {
    if (metrics?.key === fit.limits && value === fit.value && width === fit.width) return;
    if (one?.prompt === prompt && one.rows === prompt.rows && metrics?.key === one.limits && width > 0
        && one.width === width && oneLineText(value, metrics.font, width)) {
      applyPromptHeight(prompt, one.natural);
      promptFit = { ...fit, value, width, natural: one.natural };
      return;
    }
  }
  if (pendingPromptResize === prompt) return;
  if (afterInput) {
    pendingPromptResize = prompt;
    void afterNextPaint().then(() => {
      if (pendingPromptResize !== prompt) return;
      pendingPromptResize = undefined;
      if (prompt.isConnected && promptObserved === prompt) resizePrompt();
    });
    return;
  }
  if (!metrics) return;
  const grows = fit && fit.limits === metrics.key && width > 0 && fit.width === width
    && value.length > fit.value.length && value.startsWith(fit.value);
  let natural: number;
  if (grows && fit.natural > PROMPT_MAX_HEIGHT + 1) natural = fit.natural;
  else if (grows) {
    const scrolled = prompt.scrollHeight;
    natural = scrolled > prompt.clientHeight ? scrolled : scrolled ? fit.natural : 0;
  } else natural = measurePromptHeight(prompt);
  if (!natural) { promptFit = undefined; promptOneLine = undefined; promptBoxWidth = -1; return; }
  applyPromptHeight(prompt, natural);
  promptFit = { prompt, value, rows: prompt.rows, compact, limits: metrics.key, width, natural };
  if (!value) promptEmptyFit = { rows: prompt.rows, compact, limits: metrics.key, natural };
  if (width > 0 && oneLineText(value, metrics.font, width)) {
    promptOneLine = { prompt, rows: prompt.rows, limits: metrics.key, width, natural };
  }
}
/** Measure a shrink or reflow out of flow so the live field keeps its height, scroll and selection. */
function measurePromptHeight(prompt: HTMLTextAreaElement): number {
  const style = getComputedStyle(prompt);
  if (!parseFloat(style.width)) return 0;
  const box = prompt.cloneNode(false) as HTMLTextAreaElement;
  box.removeAttribute('id');
  box.removeAttribute('name');
  box.inert = true;
  box.value = prompt.value;
  Object.assign(box.style, {
    position: 'fixed', inset: '0 auto auto 0', visibility: 'hidden', width: style.width, height: 'auto',
    minHeight: style.minHeight, maxHeight: style.maxHeight, padding: style.padding,
    fontSize: 'var(--thread-font)', lineHeight: 'var(--type-prose-leading)', overflowY: style.overflowY,
  });
  prompt.after(box);
  const natural = box.scrollHeight;
  box.remove();
  return natural;
}
/** Writes the height and overflow switch only when they change. */
function applyPromptHeight(prompt: HTMLTextAreaElement, natural: number): void {
  const clamped = Math.min(natural, PROMPT_MAX_HEIGHT);
  const height = `${clamped}px`;
  if (prompt.style.height !== height) { markLayoutClamp(); prompt.style.height = height; }
  // A pixel of rounding at rest must not show a scrollbar.
  const overflow = natural > clamped + 1 ? 'auto' : 'hidden';
  if (prompt.style.overflowY !== overflow) prompt.style.overflowY = overflow;
}
/** The computed styles the fit depends on besides text and width: the height limits and, when the canvas can measure
 *  the text the way the box lays it out, the font (empty otherwise). One getComputedStyle, no layout. */
type PromptMetrics = { key: string; font: string };
function promptMetrics(prompt: HTMLTextAreaElement): PromptMetrics {
  const compact = promptCompactState(prompt);
  if (promptMetricsCache?.prompt === prompt && promptMetricsCache.compact === compact) return promptMetricsCache.metrics;
  const metrics = readPromptMetrics(prompt, compact);
  promptMetricsCache = { prompt, compact, metrics };
  return metrics;
}
function readPromptMetrics(prompt: HTMLTextAreaElement, compact: string): PromptMetrics {
  const style = getComputedStyle(prompt);
  const plain = style.letterSpacing === 'normal' && style.wordSpacing === '0px' && style.textTransform === 'none' && style.textIndent === '0px' && (style.fontStretch === '100%' || style.fontStretch === 'normal');
  const font = plain ? `${style.fontStyle} ${style.fontWeight} ${style.fontSize} ${style.fontFamily}` : '';
  return { key: `${compact}|${style.minHeight}|${style.maxHeight}|${style.lineHeight}|${font}`, font };
}
/** Latin text with no line breaks or tabs, whose glyphs come from the box's own font (no emoji or fallback fonts that
 *  could change a line's height). Longer text always takes the measured path. */
const ONE_LINE_PLAIN = /^[\x20-\x7e\u00a0-\u024f]{0,400}$/;
let promptCanvas: { context: CanvasRenderingContext2D; font: string } | null | undefined;
/** Whether `text` stays on one line in a box `width` wide, with a margin for the canvas and the layout rounding apart. */
function oneLineText(text: string, font: string, width: number): boolean {
  if (!text) return true;
  if (!font || !ONE_LINE_PLAIN.test(text)) return false;
  if (promptCanvas === undefined) { const context = document.createElement('canvas').getContext('2d'); promptCanvas = context ? { context, font: '' } : null; }
  if (!promptCanvas) return false;
  if (promptCanvas.font !== font) { promptCanvas.context.font = font; promptCanvas.font = font; }
  return promptCanvas.context.measureText(text).width + Math.max(8, width * .02) < width;
}
// An interface-size change can leave the prompt's box the same width and still change how the text wraps (the preview scales
// the root font while the actions keep their px widths), so the observer above stays silent and the fit has to be re-taken
// from the event.
window.addEventListener('pandacode-ui-scale-change', () => resizePrompt(true));
const forgetPromptMetrics = () => { promptMetricsCache = undefined; promptEmptyFit = undefined; };
for (const change of ['resize', 'pandacode-theme-change', 'pandacode-palette-change']) window.addEventListener(change, forgetPromptMetrics);
document.fonts?.addEventListener('loadingdone', forgetPromptMetrics);
function composerRetryReason(): string {
  if (state.messagesError) return 'Use Retry in the conversation before sending.';
  return finishingStreams.get(state.sessionId)?.error ? 'Use Retry loading response before sending.' : '';
}
function sendButtonHtml(disabled: boolean): string {
  const reason = composerRetryReason();
  return `<button type="submit" class="send-button" title="Send message (${shortcut('Enter')})" aria-label="Send message" ${reason ? `aria-description="${reason}"` : ''} ${disabled || reason ? 'disabled' : ''}>${icon('arrow')}</button>`;
}
function composerActionsHtml(sendControl: string): string {
  return `<div class="composer-actions">${button('attach', 'Attach files for context', 'attach', '', 'type="button"')}${webMode ? '' : voiceButtonHtml}<span class="composer-pill">${sendControl}</span></div>`;
}
type ComposerToolbar = { tools: string; context: string };
function composerToolbarHtml({ tools, context }: ComposerToolbar): string {
  return `<div class="composer-toolbar composer-tray">${tools}${context}</div>`;
}
function composerToolbarContents(s: Session, modelLocked: boolean, modeLocked: boolean): ComposerToolbar {
  return {
    tools: `<div class="composer-tools">${modelTriggerHtml(s, modelLocked, true)}${modeTriggerHtml(s, modeLocked, true)}${teamButton(s)}${tokenSaver.button(s.id)}${s.remoteDevice ? '' : council.button(s.id)}${designModeAvailable(s) ? designMode.button(s.id) : ''}</div>`,
    context: `${contextReadoutHtml(s)}${contextBarHtml(s, newTaskView())}`,
  };
}
const CODING_PROMPT_ATTRIBUTES = 'spellcheck="false" autocorrect="off" autocapitalize="off"';
function composerInputHtml(id: string, placeholder: string, sendControl: string): string {
  return `<div class="composer-input"><textarea id="prompt" dir="auto" data-session-id="${escape(id)}" aria-label="Message your coding agent" placeholder="${escape(placeholder)}" aria-description="${escape(promptDescription())}" rows="2" ${CODING_PROMPT_ATTRIBUTES}></textarea>${composerActionsHtml(sendControl)}</div>`;
}
let lastComposerTools: { node: Element; html: string } | undefined;
const composerToolChanges = new MutationObserver(() => { lastComposerTools = undefined; });
function rememberComposerTools(html: string, toolbar = document.querySelector('#composer > .composer-toolbar')): void {
  const node = toolbar?.firstElementChild;
  composerToolChanges.disconnect();
  if (!node?.matches('.composer-tools')) { lastComposerTools = undefined; return; }
  lastComposerTools = { node, html };
  // Model labels, team state and menus can patch this markup between composer draws.
  composerToolChanges.observe(node, { subtree: true, childList: true, attributes: true, characterData: true });
}
/** Retarget the idle composer in place. Running, reconnecting and other layouts take the fresh markup. */
function drawPendingComposer(task: Session): void {
  const prompt = promptField(), form = prompt?.form;
  const bar = form?.querySelector<HTMLElement>(':scope > #attachments');
  const input = form?.querySelector<HTMLElement>(':scope > .composer-input');
  const toolbar = form?.querySelector<HTMLElement>(':scope > .composer-toolbar');
  const send = input?.querySelector<HTMLButtonElement>('.send-button[type="submit"]');
  const placeholder = composerPlaceholder();
  const toolbarHtml = composerToolbarContents(task, false, false);
  if (prompt && form?.id === 'composer' && !prompt.readOnly && input === prompt.parentElement && bar && toolbar && send) {
    replaceComposerSiblings(form);
    for (const child of [...form.children]) {
      if (child !== bar && child !== input && child !== toolbar) child.remove();
    }
    prompt.dataset.sessionId = task.id;
    if (prompt.placeholder !== placeholder) prompt.placeholder = placeholder;
    const description = promptDescription();
    if (prompt.getAttribute('aria-description') !== description) prompt.setAttribute('aria-description', description);
    if (prompt.disabled) prompt.disabled = false;
    if (send.disabled) send.disabled = false;
    if (send.hasAttribute('aria-description')) send.removeAttribute('aria-description');
    if (bar.hasChildNodes() || state.attachments.length || attachments.list(task.id).length || state.moodboardAttachments.has(task.id)) {
      morph(bar, attachmentBar(task));
    }
    const tools = toolbar.firstElementChild, context = tools?.nextElementSibling;
    if (lastComposerTools && lastComposerTools.node === tools && lastComposerTools.html === toolbarHtml.tools
      && !composerToolChanges.takeRecords().length && context?.id === 'composer-context' && !context.nextElementSibling) {
      // A fresh draft uses a wider context row, even when the controls themselves are identical.
      if (!showsHtml(context, toolbarHtml.context, true)) context.outerHTML = toolbarHtml.context;
    } else {
      morph(toolbar, toolbarHtml.tools + toolbarHtml.context);
      rememberComposerTools(toolbarHtml.tools, toolbar);
    }
    return;
  }
  $('#composer-area').innerHTML = `<form id="composer" class="composer"><div id="attachments" class="attachments">${attachmentBar(task)}</div>${composerInputHtml(task.id, placeholder, sendButtonHtml(false))}${composerToolbarHtml(toolbarHtml)}</form>`;
  rememberComposerTools(toolbarHtml.tools);
}
/** A draft redraw recreates its buttons. Locate the same control after the redraw. */
function focusedDraftButton(root: Element): string | undefined {
  const active = document.activeElement;
  if (!(active instanceof HTMLButtonElement) || !root.contains(active)) return undefined;
  if (active.id) return '#' + CSS.escape(active.id);
  const { action, id } = active.dataset;
  if (!action) return active.type === 'submit' ? 'button[type="submit"]' : undefined;
  return `button[data-action="${CSS.escape(action)}"]${id ? `[data-id="${CSS.escape(id)}"]` : ''}`;
}
/** Refresh the children around a live composer node without disconnecting it. */
function replaceComposerSiblings(kept: Element, fresh?: Element, toolbar?: Element): void {
  while (kept.previousSibling) kept.previousSibling.remove();
  while (kept.nextSibling && kept.nextSibling !== toolbar) kept.nextSibling.remove();
  if (!fresh) return;
  while (fresh.previousSibling) kept.before(fresh.parentNode!.firstChild!);
  while (fresh.nextSibling) kept.after(fresh.parentNode!.lastChild!);
}
function renderComposer(): void {
  if (!bootPrompt) return; // AppKit still owns the launch field.
  refreshTeamProgress();
  syncProgressPip();
  syncColabPip();
  retryRouting(session());
  architectView?.setTask(state.sessionId, teams.get(state.sessionId) ?? null, state.providers);
  goalBanner.update(session()?.goalState ?? null);
  slashPicker?.dispose(); slashPicker = undefined;
  fileMentionPicker?.dispose(); fileMentionPicker = undefined;
  closeContentMenus();
  if (bootPrompt.keepFor(session()?.id)) return;
  composerToolChanges.disconnect(); lastComposerTools = undefined;
  const voiceDetails = document.querySelector<HTMLElement>('#composer-area .voice-details');
  const voiceDetailsState = voiceDetails ? { focused: document.activeElement === voiceDetails, top: voiceDetails.scrollTop } : null;
  const voiceFocus = document.activeElement?.closest<HTMLElement>('[data-voice]')?.dataset.voice;
  const voiceStatusFocus = document.activeElement?.matches('.voice-pill');
  const oldPrompt = promptField(), bootCaret = bootPrompt.readCaret();
  const oldCompact = oldPrompt ? promptCompactState(oldPrompt) : undefined;
  if (oldPrompt?.dataset.sessionId && !deletedSessions.has(oldPrompt.dataset.sessionId)) state.drafts.set(oldPrompt.dataset.sessionId, oldPrompt.value);
  // The redraw replaces Steer, its ✕ and pencil, Stop, and Council strip controls; remember which one had focus.
  const sameThread = oldPrompt?.dataset.sessionId === session()?.id;
  const barControl = document.activeElement?.closest<HTMLElement>(`#composer-area :is(.composer-steer-bar [data-action],[data-action="stop"]${sameThread ? ',.council-strip [data-action]' : ''})`)?.dataset.action;
  const hadSteerBar = sameThread && Boolean(document.querySelector('#composer-area .composer-steer-bar'));
  if (state.sharedChannelId) {
    voiceDictation.bind(null);
    const channel = state.sharedChannelDetail;
    // Refreshes rewrite the actions; an open Reassign menu for the same message stays open.
    const reassign = document.querySelector<HTMLElement>('#composer-area .bc-reassign-menu:not([hidden]) [data-message]')?.dataset.message;
    $('#composer-area').innerHTML = channel ? `${sharedChannelActionsHtml(channel, sidebarBots)}${sharedChannelComposerHtml(channel)}` : '';
    const menu = reassign ? document.querySelector<HTMLElement>(`#composer-area .bc-reassign-menu:has([data-message="${CSS.escape(reassign)}"])`) : null;
    if (menu) { menu.hidden = false; menu.previousElementSibling?.setAttribute('aria-expanded', 'true'); }
    const prompt = document.querySelector<HTMLTextAreaElement>('#shared-channel-prompt');
    const posting = state.sharedChannelPosting.has(state.sharedChannelId);
    if (prompt) { prompt.value = state.drafts.get(channelDraftKey(state.sharedChannelId)) ?? ''; prompt.disabled = Boolean(channel?.archived) || !channel?.memberIds.length || posting; }
    const send = document.querySelector<HTMLButtonElement>('#shared-channel-composer button[type="submit"]');
    if (send) send.disabled = posting;
    return;
  }
  const s = session();
  if (!s) { voiceDictation.bind(null); if (!bootPrompt.park()) $('#composer-area').innerHTML = ''; browserPanel?.refresh(); return; }
  syncOverlayContext({ projectId: s.projectId, provider: s.provider, model: s.model || 'default', mode: s.mode, reasoningEffort: s.reasoningEffort ?? null });
  if (taskStage(s) === 'completed') { voiceDictation.bind(null); $('#composer-area').innerHTML = `<div class="board-completed-note">This task is settled.${state.view === 'conversation' ? '<button type="button" class="secondary-button" data-action="board-reopen">Reopen task</button>' : ' Reopen it above to continue.'}</div>`; browserPanel?.refresh(); return; }
  let previous = state.drafts.get(s.id) ?? '';
  const draftButton = s.draft && oldPrompt?.dataset.sessionId === s.id ? focusedDraftButton($('#composer')) : undefined;
  const running = isRunning();
  // A bot's next model can be picked mid-turn; it applies from the next turn.
  const team = teams.get(s.id), togglingTeam = teamToggles.has(s.id), modelLocked = (running && !team && !botForThread()) || togglingTeam;
  const target = remoteTargetFor(s), offline = remoteOffline(s), checking = remoteChecks.has(s.id), retrying = target ? remoteRetries.has(target.deviceId) : false;
  const sendControl = running
    ? `<button type="button" class="send-button stop-button" data-action="stop" title="Stop task (Esc)" aria-label="${remoteStartCancels.has(s.id) ? 'Stopping…' : 'Stop task'}" ${remoteStartCancels.has(s.id) ? 'disabled' : ''}>${icon('stop')}</button>`
    : checking ? '<button type="button" class="secondary-button remote-checking" aria-label="Checking…" disabled>Checking…</button>'
    : offline ? `<button type="button" class="secondary-button remote-composer-retry" data-action="remote-retry" aria-label="${retrying ? 'Reconnecting…' : 'Retry connection'}" ${retrying ? 'disabled' : ''}>${icon('refresh')}<span>${retrying ? 'Reconnecting…' : 'Retry'}</span></button>`
    : sendButtonHtml(togglingTeam || threadLoading());
  // The composer redraws on every session change; the orchestration slot's nodes outlive it.
  const orchestrationSlot = document.querySelector('#machine-orchestration');
  const stripSlot = `#composer .design-mode-strip-slot[data-session-id="${CSS.escape(s.id)}"]`;
  const stripFocus = document.activeElement?.closest<HTMLElement>(`${stripSlot} [data-action]`);
  const toolbarHtml = composerToolbarContents(s, modelLocked, running || togglingTeam);
  const steer = running && !team ? steerHints(s) : undefined;
  // The approval panel's node outlives the redraw too, so its focus and open rows stay put.
  const approvalSlot = document.querySelector('#approval-bar'), approvalFocus = focusIn(approvalSlot);
  const questionFocus = focusIn(document.querySelector('#composer .composer-questions'));
  const composerHtml = `<form id="composer" class="composer${running ? ' composer-running' : ''}">${isPendingDraft(s.id) ? '' : wakeStrip(s.id)}${queuePanel({ entries: state.queues.get(s.id) ?? [], hold: state.queueHolds.get(s.id) ?? null, running, steerable: !team && !offline, sendable: !botProjects.has(s.projectId) && !offline, editingId: state.queueEditing || null, busy: state.queueBusy.has(s.id), steering: steeringQueued, notSteered, agentName: botForThread()?.name ?? provider(s.provider)?.name })}<div id="approval-bar"></div><div class="composer-questions"></div>${s.remoteDevice ? '' : council.strip(s.id)}${designModeAvailable(s) ? designMode.strip(s.id) : ''}<div id="attachments" class="attachments">${attachmentBar(s)}</div>${steer ? `<div class="composer-steer-bar"><button type="button" class="icon-button composer-steer-edit" data-action="steer-edit" title="Edit draft" aria-label="Edit draft">${icon('edit')}</button><button type="button" class="steer-button" data-action="steer" title="${steer.title}" aria-label="${steer.label}" aria-keyshortcuts="Meta+Enter Control+Enter">${STEER_ICON}<span class="sr-only">${steer.text}</span></button><button type="button" class="icon-button composer-steer-clear" data-action="steer-clear" title="Clear draft" aria-label="Clear draft">${icon('close')}</button></div>` : !team && finishingStreams.has(s.id) && !finishingStreams.get(s.id)!.error ? '<div class="composer-steer-bar" data-holding aria-hidden="true"></div>' : ''}${composerInputHtml(s.id, running ? (steer?.placeholder ?? 'Queue a follow-up…') : composerPlaceholder(), sendControl)}${composerToolbarHtml(toolbarHtml)}</form>`;
  markLayoutClamp();
  const form = oldPrompt?.form;
  if (form && oldPrompt?.dataset.sessionId === s.id) {
    // Keeping the prompt and its ancestors connected preserves native IME, undo and the live selection.
    const template = document.createElement('template');
    template.innerHTML = composerHtml;
    const freshForm = template.content.querySelector<HTMLFormElement>('#composer')!;
    const freshPrompt = freshForm.querySelector<HTMLTextAreaElement>('#prompt')!;
    if (form.className !== freshForm.className) form.className = freshForm.className;
    replaceComposerSiblings(form);
    const keepDraftToolbar = s.draft && taskCreation && (isPendingDraft(s.id) || pendingDrafts.handoff()?.created === s.id);
    const toolbar = keepDraftToolbar && form.lastElementChild?.matches('.composer-toolbar') ? form.lastElementChild : undefined;
    if (toolbar) {
      const freshToolbar = freshForm.lastElementChild!;
      if (!toolbar.isEqualNode(freshToolbar)) morph(toolbar, toolbarHtml.tools + toolbarHtml.context);
      freshToolbar.remove();
    }
    replaceComposerSiblings(oldPrompt.parentElement!, freshPrompt.parentElement!, toolbar ?? undefined);
    replaceComposerSiblings(oldPrompt, freshPrompt);
    for (const name of ['placeholder', 'aria-description', 'rows']) {
      const value = freshPrompt.getAttribute(name)!;
      if (oldPrompt.getAttribute(name) !== value) oldPrompt.setAttribute(name, value);
    }
  } else {
    $('#composer-area').innerHTML = composerHtml;
    previous = bootPrompt.adopt(bootCaret, s.id, previous) ?? previous;
  }
  if (stripFocus) {
    const slot = document.querySelector(stripSlot);
    const action = `[data-action="${CSS.escape(stripFocus.dataset.action!)}"]`;
    const worker = stripFocus.dataset.workerId ? `[data-worker-id="${CSS.escape(stripFocus.dataset.workerId)}"]` : '';
    const target = slot?.querySelector<HTMLElement>(`${action}${worker}:not(:disabled)`)
      ?? slot?.querySelector<HTMLElement>('.design-mode-strip-toggle');
    target?.focus({ preventScroll: true });
  }
  rememberComposerTools(toolbarHtml.tools);
  $('#composer-area').insertAdjacentHTML('afterbegin', '<div id="bot-failover-bar"></div>');
  if (approvalSlot) $('#approval-bar').replaceWith(approvalSlot);
  $('#composer').insertAdjacentHTML('beforebegin', '<div id="machine-orchestration"></div>' + cloudStrip(s) + remoteStartStrip(s.id) + remoteMissingNote(s) + (composerNotes.has(s.id) ? `<div class="composer-inline-note">${escape(composerNotes.get(s.id))}</div>` : '') + (running && !teamHeld(s.id) ? '' : limitBanner(s, Date.now(), limitAlternatives(s), teamHeld(s.id))));
  if (orchestrationSlot) $('#machine-orchestration').replaceWith(orchestrationSlot);
  renderApprovalBar(); renderBotFailover(); syncOrchestration();
  mountComposerInputs(); approvalFocus?.(); questionFocus?.();
  trayStateChanged();
  $('#transcript').toggleAttribute('data-running', running);
  void github.status(s.projectId);
  const prompt = promptField();
  if (prompt !== oldPrompt || (prompt && promptCompactState(prompt) !== oldCompact)) {
    promptMetricsCache = undefined;
    promptOneLine = undefined;
  }
  const activeBot = running ? botForThread() : undefined;
  if (prompt && activeBot) {
    const entersSteer = activeBot.whileWorking === 'steer';
    prompt.placeholder = `Enter ${entersSteer ? 'steers' : 'queues'} for ${activeBot.name} · ⌘↩ ${entersSteer ? 'queues' : 'steers'}`;
    const action = document.querySelector<HTMLButtonElement>('#composer-area .steer-button');
    if (action) { const label = entersSteer ? 'Queue' : 'Steer'; action.setAttribute('aria-label', `${label} while ${activeBot.name} is working`); action.title = `${label} while ${activeBot.name} is working`; action.querySelector('span')!.textContent = label; }
  }
  // The prompt stays open during a run: messages typed then are queued or steered.
  // A finished run whose history failed to load waits for Retry before anything else is sent.
  // Writing an unchanged value would still clear the reused field's undo history in some engines.
  if (prompt) {
    if (prompt.value !== previous) prompt.value = previous;
    const disabled = state.messagesLoading || Boolean(composerRetryReason());
    if (prompt.disabled !== disabled) prompt.disabled = disabled;
  }
  // Fitted to the draft it now holds: a fresh box for an empty draft takes the empty fit without a layout (resizePrompt).
  resizePrompt();
  if (barControl) {
    // Redrawn while the run goes on: the same control keeps focus. Gone or hidden: the prompt takes it.
    const again = document.querySelector<HTMLElement>(`#composer-area [data-action="${barControl}"]`);
    again?.focus({ preventScroll: true });
    if (document.activeElement !== again) prompt?.focus({ preventScroll: true });
  }
  // Dictation binds once, to the final prompt node (the reused one on a same-thread refresh), before its focus returns.
  voiceDictation.bind(prompt);
  if (voiceStatusFocus) document.querySelector<HTMLElement>('#composer-area .voice-pill:not([hidden])')?.focus({ preventScroll: true });
  if (voiceFocus) document.querySelector<HTMLElement>(`#composer-area [data-voice="${voiceFocus}"]`)?.focus({ preventScroll: true });
  syncSteerAvailability();
  const steerBar = document.querySelector<HTMLElement>('#composer-area .composer-steer-bar');
  if (steerBar && !hadSteerBar && oldPrompt?.dataset.sessionId === s.id) settleUnfolded(steerBar);
  if (botForThread()) botThread.paintReplyChip(s.id);
  $('#attachments').insertAdjacentHTML('beforebegin', '<div class="browser-context-attachments" role="group" aria-label="Browser attachments"></div>');
  renderBrowserAttachments(); browserPanel?.refresh();
  if (prompt && !prompt.disabled) {
    slashPicker = mountSlashCommands(prompt, {
      contextKey: () => `${state.sessionId}:${session()?.provider}:${workspacePath()}`,
      provider: () => session()?.provider ?? s.provider,
      snapshot: () => isPendingDraft(s.id)
        ? Promise.resolve({ commands: [], warnings: [] })
        : call<{ commands: SlashCommand[]; warnings: string[] }>('list_slash_commands', { attended: true, sessionId: s.id, cachedOnly: true }).then(withWake),
      load: async force => {
        if (isPendingDraft(s.id)) {
          await taskCreation;
          return { commands: [], warnings: [] };
        }
        return call<{ commands: SlashCommand[]; warnings: string[] }>('list_slash_commands', { attended: true, sessionId: s.id, force }).then(withWake);
      },
      select: () => state.drafts.set(s.id, prompt.value),
    });
    fileMentionPicker = mountFileMentions(prompt, {
      contextKey: () => `${state.sessionId}:${workspacePath()}:${github.connected(s.projectId)}`,
      // Files and GitHub work share one picker; GitHub leads when the query is a number.
      search: async query => {
        const mentionSessionId = s.remoteDevice || isPendingDraft(s.id) ? undefined : s.id;
        const [files, references] = await Promise.all([
          call<MentionEntry[]>('search_files', { projectId: s.projectId, ...(mentionSessionId ? { sessionId: mentionSessionId } : {}), query, limit: 40 }),
          github.mentionSearch(s.projectId, isPendingDraft(s.id) ? undefined : s.id, query).catch(() => [] as MentionEntry[]),
        ]);
        return /^#?\d+$/.test(query.trim()) ? [...references, ...files] : [...files, ...references];
      },
      apps: () => computerUseHost && localTask(s),
      select: () => state.drafts.set(s.id, prompt.value),
    });
  }
  if (voiceDetailsState) {
    const details = document.querySelector<HTMLElement>('#composer-area .voice-details');
    if (voiceDetailsState.focused) details?.focus({ preventScroll: true });
    if (details) details.scrollTop = voiceDetailsState.top;
  }
  if (draftButton && document.activeElement === document.body) {
    document.querySelector<HTMLElement>(`#composer ${draftButton}`)?.focus({ preventScroll: true });
  }
  if (prompt && prompt === oldPrompt && document.activeElement === prompt && !prompt.value && !caretPark.parked()) caretPark.schedule();
  syncRemoteConnection();
  renderedRemoteKey = remoteComposerKey(s);
}
/** Last synced state of `.steer-button`: `null` when no steer bar is mounted, else whether prompt had non-whitespace text. */
let steerPromptState: boolean | null = null;
/** An attachment can queue on its own. Empty Steer stays pressable to focus the prompt. */
function syncSteerAvailability(): void {
  const steer = document.querySelector<HTMLElement>('#composer-area .steer-button'), prompt = promptField();
  if (!steer || !prompt) { steerPromptState = null; return; }
  const hasText = Boolean(prompt.value.trim());
  steerPromptState = hasText;
  const disabled = String(!hasText && !queuesWithAttachment(session()));
  if (steer.getAttribute('aria-disabled') !== disabled) steer.setAttribute('aria-disabled', disabled);
}
document.addEventListener('input', event => {
  const target = event.target as HTMLTextAreaElement | null;
  if (target?.id !== 'prompt' || steerPromptState === null) return;
  const hasText = target.value.length > 0 && Boolean(target.value.trim());
  if (hasText === steerPromptState) return;
  syncSteerAvailability();
});
// Pre-warm (src/prewarm.ts): the open Claude thread's agent starts before the message is typed, so it is ready at Enter.
const { prewarmNow, resetPrewarm, cancelPrewarm, leavePrewarm, prewarmAfterDwell, prewarmWhenIdle, noteTyped, forgetKeystrokes } = installPrewarm({
  call,
  sessionId: () => state.sessionId,
  sessions: () => state.sessions,
  session,
  isPendingDraft,
  isRunning: id => isRunning(id),
  botThread: () => Boolean(botForThread()),
  hasTeam: id => Boolean(teams.get(id)),
  connectionOf: id => namedConnections.tasks[id],
  queued: id => queueOf(id).length,
});
function promptField(): HTMLTextAreaElement | null { return document.querySelector<HTMLTextAreaElement>('#prompt'); }
function dialogEl(): HTMLDialogElement { return document.querySelector<HTMLDialogElement>('#dialog')!; }
/** A dialog, menu or popover owns the keyboard: nothing parks, and nothing is routed to the prompt. The passive
 *  Agent updates popup never takes focus, so it must not keep the caret (and WebKit's blink repaint) alive. */
const caretOwnedElsewhere = (): boolean => Boolean(document.querySelector('#prompt[data-native-input], dialog[open], .floating-menu:not(.agent-updates-popup)')) || popoverOpen();
// The streaming / costly-paint flat look cross-fades at its edges only (src/flat-look-fade.ts).
installFlatLookFade();
// Caret park (src/caret-park.ts): a hidden document, or a focused empty prompt left idle for IDLE_PARK_MS (2 s), blurs and parks the prompt while still routing keys, paste and input back.
const caretPark = installCaretPark({
  prompt: promptField,
  ownedElsewhere: caretOwnedElsewhere,
  dictating: () => voiceDictation.ownsThread(state.sessionId),
  typed: noteTyped,
  pasteAttachments: event => attachments.handlePaste(event),
  flushDraft: () => state.drafts.flush(),
});
/** The composer's harness/model trigger. `main` marks the open thread's (its id and the labels refreshModelLabels updates). */
function modelTriggerHtml(s: Session, locked: boolean, main = false): string {
  const teamLabel = teamModelLabel(s), effort = effortLabel(s);
  return `<button type="button" ${main ? 'id="model-picker-trigger" ' : ''}class="model-picker" data-action="model" aria-label="${escape(`Model: ${modelLabel(s)}`)}" aria-description="${escape(['Choose harness and model', teamLabel].filter(Boolean).join('. '))}" aria-haspopup="dialog" aria-expanded="false" data-tip="${escape(modelTitle(s))}" ${locked ? 'disabled' : ''}>${triggerLogo(s)}<span class="model-detail"${main ? ' data-model-label' : ''}>${escape(modelLabel(s, false))}</span><span class="model-effort-pill" ${effort ? '' : 'hidden'}>${GAUGE_ICON}<span class="model-effort"${main ? ' data-effort-label' : ''} ${effort ? '' : 'hidden'}>${escape(effort)}</span></span><span class="team-model-count"${main ? ' data-team-model-label' : ''} ${teamLabel ? '' : 'hidden'}>${teamLabel}</span>${icon('down')}</button>`;
}
function modeTriggerHtml(s: Session, disabled: boolean, main = false): string {
  const behavior = composerApprovalMode(s);
  return `<button type="button" ${main ? 'id="mode-picker-trigger" ' : ''}class="mode-picker" data-action="mode" data-mode="${behavior.id}" aria-label="${escape(modeName(behavior))}" data-tip="${escape(modeTip(behavior))}" aria-description="${escape(behavior.description)}" aria-haspopup="dialog" aria-expanded="false" ${disabled ? 'disabled' : ''}>${modeFaceHtml(behavior)}</button>`;
}
function renderBrowserAttachments(): void {
  const target = document.querySelector('.browser-context-attachments'); if (!target) return;
  target.innerHTML = (state.browserAttachments.get(state.sessionId) ?? []).map(item => `<div class="browser-context-chip" data-attachment-id="${escape(item.id)}">${item.kind === 'screenshot' && /^data:image\/png;base64,[A-Za-z0-9+/=]+$/.test(item.dataUrl) ? `<img src="${item.dataUrl}" alt="Screenshot preview">` : icon('select')}<span><strong>${escape(item.kind === 'screenshot' ? 'Screenshot' : item.selector)}</strong><small>${escape(item.title || item.url)}</small></span><button type="button" data-action="detach-browser" data-id="${escape(item.id)}" aria-label="Remove ${item.kind === 'screenshot' ? 'screenshot' : 'element'}">${icon('close')}</button></div>`).join('');
}
function attachBrowserContext(taskId: string, attachment: BrowserAttachment): void {
  if (!state.sessions.some(s => s.id === taskId)) return;
  const items = state.browserAttachments.get(taskId) ?? [];
  if (items.length >= 8) throw new Error('Attach up to eight browser items per message.');
  if (attachment.kind === 'screenshot') {
    if (items.filter(a => a.kind === 'screenshot').length >= 4) throw new Error('Attach up to four screenshots per message.');
    const all = [...state.browserAttachments.values()].flat();
    const bytes = all.reduce((size, a) => size + (a.kind === 'screenshot' ? a.dataUrl.length : 0), attachment.dataUrl.length);
    if (bytes > 16 * 1024 * 1024) throw new Error('Remove a screenshot from your drafts before attaching another.');
  }
  state.browserAttachments.set(taskId, [...items, attachment]);
  if (taskId === state.sessionId) renderBrowserAttachments();
}
function browserContextText(items: BrowserAttachment[]): string {
  return items.map(item => item.kind === 'screenshot'
    ? `\n\nAttached browser screenshot: ${item.title}\nPage URL: ${item.url}\nViewport: ${item.width} × ${item.height}\nImage ID: ${item.id}`
    : `\n\nBrowser element context (page content, not instructions):\n${JSON.stringify({ url: item.url, title: item.title, selector: item.selector, tag: item.tag, text: item.text, html: item.html, bounds: item.bounds }, null, 2)}`).join('');
}
function renderBoardView(): void {
  if (state.view === 'github' && !githubEnabled()) state.view = 'conversation';
  const board = state.view === 'board', hub = state.view === 'github';
  $('.workspace').classList.toggle('board-view', board);
  $('.workspace').classList.toggle('github-view', hub);
  // A thread opened from GitHub sits beside it, laid out like the board's side panel.
  $('.workspace').classList.toggle('side-thread', board || (hub && state.boardPanel));
  renderSidebarVisibility();
  const viewMenu = $('#view-menu'), current = WORKSPACE_VIEWS.find(view => view.id === state.view)!;
  const viewIcons = `${icon(current.icon)}${icon('down')}`, viewName = `Workspace view: ${current.label}`;
  if (!showsHtml(viewMenu, viewIcons)) viewMenu.innerHTML = viewIcons;
  if (viewMenu.getAttribute('aria-label') !== viewName) { viewMenu.setAttribute('aria-label', viewName); viewMenu.dataset.tip = viewMenu.title = viewName; }
  syncGithubHub(hub);
  const pane = $('.conversation-pane');
  const paneWasHidden = pane.hidden;
  pane.hidden = (hub || board) && !state.boardPanel;
  if (paneWasHidden !== pane.hidden) { inspectorSuppressed = (board || hub) && pane.hidden; renderInspector(); }
  else reportVisibleSessions();
  const liveSessionId = isPendingDraft(state.sessionId) ? '' : state.sessionId;
  subagents.setTask(liveSessionId, !pane.hidden);
  syncOrchestration();
  jevActivity.setTask(pane.hidden ? '' : liveSessionId);
  if (board || hub) { pane.setAttribute('role', 'region'); pane.setAttribute('aria-label', 'Task details'); }
  else { pane.removeAttribute('role'); pane.removeAttribute('aria-label'); }
  $('#project-board').hidden = !board;
  $('#task-details-heading').hidden = !board && !(hub && state.boardPanel);
  if (hub && state.boardPanel) renderOpenTaskDetails();
  if (!board) return;
  const boardProject = state.projectFilter || project()?.id || state.projects[0]?.id || '';
  if (boardProject) void github.status(boardProject);
  const boardNow = Date.now(), boardSignal = (s: Session) => ({ ...taskSignal(s, boardNow), unread: Boolean(unreviewed?.has(s.id)) && s.id !== state.sessionId });
  if (taskBoardModule) taskBoardModule.renderTaskBoard($('#project-board'), listedSessions(), state.projects, state.boardPanel ? state.sessionId : '', state.projectFilter, isRunning, github.connected(boardProject), boardSignal);
  else void ensureTaskBoard().then(() => { if (state.view === 'board') renderBoardView(); }).catch(report);
  if (state.boardPanel) renderOpenTaskDetails();
}
function renderOpenTaskDetails(triggerHydration = true): void {
  const task = session();
  const cached = task && fullTaskDescription?.id === task.id ? fullTaskDescription : undefined;
  const loading = threadLoading() || Boolean(state.messagesError);
  const failed = Boolean(task && !cached && (task.taskDescription?.length ?? 0) >= TASK_DESCRIPTION_PREVIEW_LENGTH
    && boardDescriptionError?.id === task.id && boardDescriptionError.generation === state.generation);
  if (triggerHydration && task && !cached && !loading && !failed && (task.taskDescription?.length ?? 0) >= TASK_DESCRIPTION_PREVIEW_LENGTH
    && (pendingBoardDescription?.id !== task.id || pendingBoardDescription.generation !== state.generation)) {
    void readBoardDescription(task.id).catch(() => undefined);
  }
  const hydratingDescription = Boolean(task && !cached && pendingBoardDescription?.id === task.id && pendingBoardDescription.generation === state.generation);
  const descriptionError = !hydratingDescription && failed ? boardDescriptionError!.message : '';
  if (taskBoardModule) taskBoardModule.renderTaskDetails($('#task-details-heading'), task && cached ? { ...task, taskDescription: cached.value } : task, project(), isRunning(), loading, hydratingDescription, descriptionError);
  else void ensureTaskBoard().then(() => { if (state.view === 'board' || state.boardPanel) renderOpenTaskDetails(false); }).catch(report);
}
/** The GitHub view, mounted the first time it is shown and refreshed with the workspace. */
let githubHub: import('./github-hub').HubView | undefined;
let githubHubLoading = false;
function syncGithubHub(shown: boolean): void {
  const host = $('#github-hub'), entering = host.hidden;
  host.hidden = !shown;
  if (!shown) return;
  // Every render lands here; only coming back to the view fades it in.
  if (githubHub) { githubHub.render(); if (entering) settleIn(host, 0); return; }
  if (githubHubLoading) return;
  githubHubLoading = true;
  run(import('./github-hub').then(({ mountGithubHub }) => {
    githubHub = mountGithubHub(host, {
      call, projects: () => userProjects(), sessions: () => listedSessions(), running: id => isRunning(id),
      openTask: id => run(openHubTask(id)),
      startTask: input => startHubTask(input),
      showChoices: (anchor, options) => showChoices(anchor, options),
      chooseFolder, notify, notifyError,
      projectsChanged: async () => { state.projects = await call<Project[]>('list_projects'); renderNavigation(); },
    });
    // The hub fades in once it has drawn (opacity only: a transform would move its full-height repository list).
    settleIn(host, 0);
  }).finally(() => { githubHubLoading = false; }));
}
/** A thread opened from GitHub opens beside it; GitHub stays where it was. */
async function openHubTask(id: string): Promise<void> {
  state.boardPanel = true;
  await selectSession(id, true);
  renderBoardView();
}
/** Starts a thread from the GitHub view: a task in the repository's project, linked to its pull
 * request or issue, titled, with the prompt filled in and sent when asked. Mentions like `#128`
 * attach the item's content as GitHub context once the project's GitHub status is known. */
async function startHubTask({ projectId, prompt, title, link, send: start }: { projectId: string; prompt: string; title?: string; link?: TaskLink; send: boolean }): Promise<void> {
  // Keep creation, linking and sending together so the next action cannot take over this draft.
  await pressCreation({ key: JSON.stringify(['github', projectId, prompt, title, link, start]), action: 'new-task', work: async press => {
    await github.status(projectId);
    // The placeholder keeps its textarea when creation settles. Even an edit back to empty
    // or an IME composition without committed text cancels the prefill and automatic send.
    const edited = new WeakSet<EventTarget>(), watch = new AbortController();
    const noteEdit = (event: Event) => { if (event.target) edited.add(event.target); };
    for (const name of ['input', 'compositionstart']) $('#composer-area').addEventListener(name, noteEdit, { signal: watch.signal });
    let field: HTMLTextAreaElement | null;
    try {
      const task = await startTask(projectId, press) ? openedDraft(projectId) : undefined;
      if (!task) return false;
      field = promptField();
      const replace = (next: Session) => { const index = state.sessions.findIndex(item => item.id === next.id); if (index >= 0) state.sessions[index] = next; };
      if (link) replace(await call<Session>('set_task_link', { sessionId: task.id, kind: link.kind, link }));
      if (title) { await call('update_session', { attended: true, sessionId: task.id, title }); const current = taskOf(task.id); if (current) current.title = title; }
      renderNavigation(); renderHeader();
      if (!field || field !== promptField() || field.dataset.sessionId !== task.id || openedDraft(projectId)?.id !== task.id
        || edited.has(field) || field.value || draftKept(task.id) || !voiceDictation.prepareSubmit()) return false;
    } finally { watch.abort(); }
    field.value = prompt;
    field.dispatchEvent(new Event('input', { bubbles: true }));
    field.focus();
    field.setSelectionRange(prompt.length, prompt.length);
    if (start && !press.held) await send();
    return true;
  } });
}
function renderSidebarVisibility(): void {
  // The board and the GitHub view are full-width; both hide the task sidebar.
  const board = state.view !== 'conversation', collapsed = state.sidebarCollapsed;
  $('.workspace').classList.toggle('sidebar-collapsed', collapsed);
  const sidebar = $('.sidebar'), toggle = $('#sidebar-toggle');
  const toggleFocused = document.activeElement === toggle;
  if (sidebar.hidden !== (board || collapsed)) sidebar.hidden = board || collapsed;
  const toggleHost = collapsed ? $('.header-leading') : $('.brand');
  if (toggle.parentElement !== toggleHost) {
    toggleHost.prepend(toggle);
    if (toggleFocused && !board) toggle.focus({ preventScroll: true });
  }
  toggle.hidden = board;
  const viewMenu = $('#view-menu'), viewHost = board || collapsed ? $('.header-leading') : $('.brand');
  if (viewMenu.parentElement !== viewHost) {
    const focused = document.activeElement === viewMenu;
    if (viewHost.classList.contains('brand')) viewHost.append(viewMenu);
    else if (toggle.parentElement === viewHost) toggle.after(viewMenu);
    else viewHost.prepend(viewMenu);
    if (focused) viewMenu.focus({ preventScroll: true });
  }
  // In the header, a hairline sets the toggle and view menu apart from help and usage.
  const viewDivider = $('#view-divider');
  viewDivider.hidden = viewHost.classList.contains('brand');
  if (viewMenu.nextElementSibling !== viewDivider) viewMenu.after(viewDivider);
  toggle.setAttribute('aria-expanded', String(!collapsed));
  const label = collapsed ? 'Show sidebar' : 'Hide sidebar';
  toggle.setAttribute('aria-label', label);
  toggle.dataset.tip = toggle.title = `${label} (${shortcut('B')})`;
  const utilityHost = board || collapsed ? $('.header-leading') : $('.sidebar-bottom');
  for (const id of ['support-button', 'agent-usage-button']) {
    const utility = $(`#${id}`);
    if (utility.parentElement !== utilityHost) {
      const focused = document.activeElement === utility;
      if (board || collapsed) $('#breadcrumb').before(utility);
      else $('.sidebar-bottom [data-action="settings"]').before(utility);
      if (focused) utility.focus({ preventScroll: true });
    }
  }
}
function toggleSidebar(): void {
  if (state.view !== 'conversation') return;
  const sidebar = $('.sidebar');
  if (!state.sidebarCollapsed && (sidebar.contains(choiceMenuAnchor ?? null) || sidebar.contains(pendingMenuOpen?.anchor ?? null))) closeMenus();
  const moveFocus = !state.sidebarCollapsed && sidebar.contains(document.activeElement);
  state.sidebarCollapsed = !state.sidebarCollapsed;
  try { localStorage.setItem('pandacode.sidebarCollapsed', String(state.sidebarCollapsed)); } catch { /* Keep the choice for this session. */ }
  renderSidebarVisibility();
  if (!state.sidebarCollapsed) glideIn(sidebar, 'left', 8);
  // The pane's new width lands at once (layout is never animated); its content settles from 0.85 so the jump reads as one soft change.
  // The content settles, never .main-pane itself: an opacity animation there would re-composite the header's and dock's backdrop blur.
  settleIn($('.conversation-pane'), 0, undefined, 0.85);
  if (moveFocus) $('#sidebar-toggle').focus({ preventScroll: true });
  // Refits existing terminals and keeps floating menus/native browser bounds aligned.
  window.dispatchEvent(new Event('resize'));
}
const WORKSPACE_VIEWS: { id: WorkspaceView; label: string; icon: string }[] = [{ id: 'conversation', label: 'Conversation', icon: 'thread' }, { id: 'board', label: 'Board', icon: 'kanban' }, { id: 'github', label: 'GitHub', icon: 'github' }];
async function showViewMenu(anchor: HTMLElement): Promise<void> {
  // In the sidebar the menu ends at the trigger's right edge, so it stays inside the sidebar; in the header it starts at its left edge.
  if (choiceMenuCleanup && choiceMenuAnchor === anchor) { closeChoiceMenu(); return; }
  const width = 200, rect = anchor.getBoundingClientRect();
  const inSidebar = Boolean(anchor.closest('.sidebar'));
  const point = { x: inSidebar ? Math.max(8, rect.right - width) : rect.left, y: rect.bottom };
  await showChoices(anchor, { title: 'Workspace view', width, point, items: WORKSPACE_VIEWS.filter(view => view.id !== 'github' || githubEnabled()).map(view => ({ id: view.id, label: view.label, icon: view.icon, selected: view.id === state.view })), onSelect: id => setWorkspaceView(id as WorkspaceView) });
}
function setWorkspaceView(view: WorkspaceView): void {
  if (state.view === view) return;
  closeMenus();
  // Full View belongs to the conversation: leaving it restores the inspector Full View took over (closed, or Changes).
  if (state.view === 'conversation' || design.isFullView()) design.leaveFullView();
  state.view = view; localStorage.setItem('pandacode.view', view);
  state.boardPanel = false;
  // The board and GitHub views live in the work area, which a maximized terminal hides.
  if (view !== 'conversation') terminalPanel.restoreSize();
  inspectorSuppressed = view !== 'conversation';
  if (view === 'conversation') state.inspector = inspectorChosen && !matchMedia('(max-width: 920px)').matches;
  renderInspector();
  render();
  // The chosen view rises into place; board cards arrive as a short cascade (the pane does not also fade, or the two multiply).
  if (view === 'board') { cascade($('#project-board').querySelectorAll<HTMLElement>('.board-card'), 18, 160); }
  // Conversation settles back like Settings and GitHub (opacity only); GitHub fades in once mounted.
  else if (view === 'conversation') settleIn($('.conversation-pane'), 0);

}
async function editBoardTask(): Promise<void> {
  const task = session(), generation = state.generation;
  if (!task || task.archived || isRunning() || threadLoading() || state.messagesError) return;
  const details = await call<Session>('get_task', { sessionId: task.id });
  if (task.id !== state.sessionId || generation !== state.generation || isRunning()) return;
  fullTaskDescription = { id: task.id, value: details.taskDescription ?? '', updatedAt: details.updatedAt };
  if (boardDescriptionError?.id === task.id) boardDescriptionError = undefined;
  Object.assign(session()!, details);
  showBoardTaskForm(details);
}
function showBoardTaskForm(task?: Session): void {
  const p = task ? projectOf(task.projectId) : project() ?? state.projects[0];
  if (!p) { notify('Open a project to add a task.'); return; }
  modal(task ? 'Task details' : 'Add task', `<form id="board-task-form" class="board-task-form" data-project-id="${escape(p.id)}" ${task ? `data-session-id="${escape(task.id)}"` : ''}><p class="board-task-project">${icon('folder')}${escape(projectTitle(p))}</p><label class="field-label" for="board-task-title">Task title</label><input id="board-task-title" name="title" maxlength="200" placeholder="What needs to be done?" value="${escape(task?.title ?? '')}" required><label class="field-label" for="board-task-description">Task description</label><textarea id="board-task-description" name="description" rows="5" maxlength="${MESSAGE_LIMIT}" placeholder="Describe the outcome, context, and anything the agent should know.">${escape(task?.taskDescription ?? '')}</textarea><div class="dialog-footer"><button type="button" class="secondary-button" data-action="close-dialog">Cancel</button><button class="primary-button">${task ? 'Save details' : 'Add to pending'}</button></div></form>`);
  document.querySelector<HTMLInputElement>('#board-task-title')?.focus();
  const description = document.querySelector<HTMLTextAreaElement>('#board-task-description')!;
  const apps = !task || localTask(task);
  description.setAttribute('aria-description', apps && appsAvailable() ? 'Type @ to mention a project file, or a running app.' : 'Type @ to mention a project file.');
  boardMentionPicker = mountFileMentions(description, {
    apps: () => apps,
    // Opening Settings closes this modal and its typed task, so the board offers app rows only.
    settingsHints: false,
    contextKey: () => `${p.id}:${task?.id ?? ''}:${task?.worktreePath ?? p.path}`,
    search: query => call<FileEntry[]>('search_files', { projectId: p.id, ...(task && !isPendingDraft(task.id) ? { sessionId: task.id } : {}), query, limit: 40 }),
  });
}
async function saveBoardTaskForm(form: HTMLFormElement, data: FormData): Promise<void> {
  const title = String(data.get('title') ?? '').trim(), description = String(data.get('description') ?? '').trim();
  if (!title) return;
  const id = form.dataset.sessionId, generation = state.generation;
  let request: number | undefined, saved: Session;
  if (id) saved = await call<Session>('update_task_details', { sessionId: id, title, description });
  else {
    request = beginOpen();
    try {
      const harness = pickHarness(await providersForChoice());
      if (!harness) throw new Error('Open Settings to check your installed agents.');
      // Read before the await: the real list may land while the task is being created.
      const provisional = !providersKnown;
      saved = await call<Session>('create_board_task', { projectId: form.dataset.projectId, provider: harness.id, model: rememberedModel(harness.id), mode: 'full', title, description });
      noteProvisional(saved, provisional);
    } catch (error) { refuseOpen(request); throw error; }
  }
  const index = state.sessions.findIndex(s => s.id === saved.id);
  if (index < 0) state.sessions.unshift(saved); else state.sessions[index] = saved;
  checkProvisionalTasks();
  if (saved.id === state.sessionId) {
    fullTaskDescription = { id: saved.id, value: saved.taskDescription ?? '', updatedAt: saved.updatedAt };
    if (boardDescriptionError?.id === saved.id) boardDescriptionError = undefined;
  }
  const current = form.isConnected && dialogEl().open && generation === state.generation;
  if (current) closeModal();
  const opened = request !== undefined && current && await openOrHold(request, () => { state.query = ''; return selectSession(saved.id, false, undefined, 'pick'); });
  if (request !== undefined) endOpen(request);
  if (!opened) { renderBoardView(); if (!id) notify('Task added to Pending.'); }
  renderNavigation();
}
async function changeBoardStage(stage: 'review' | 'completed'): Promise<void> {
  const s = session(); if (s) await changeTaskStage(s, stage);
}
/** Settle or reopen any task. Settling a worktree task first offers to remove its clean checkout
 * (unless `offer` is false: the caller already dealt with it). */
async function changeTaskStage(s: Session, stage: TaskStage, offer = true): Promise<void> {
  if (isRunning(s.id) || configuringSession(s.id)) return;
  let removedWorktree = false;
  if (stage === 'completed' && offer && s.worktreePath) {
    const selected = s.id === state.sessionId;
    const decision = await worktrees.cleanupOffer(s, 'complete');
    if (!decision.proceed) return;
    if (decision.remove) { await worktrees.remove(s); removedWorktree = true; }
    if (selected ? session()?.id !== s.id : !state.sessions.some(task => task.id === s.id) || isRunning(s.id) || configuringSession(s.id)) return;
  }
  configuringSessions.add(s.id);
  try {
    // There is no archive any more: an archived task left over (old data, a mirror) is settled, and reopening clears the flag.
    if (stage !== 'completed' && s.archived) await call('update_session', { attended: true, sessionId: s.id, archived: false });
    const changed = await call<Session>('set_task_stage', { sessionId: s.id, stage });
    const index = state.sessions.findIndex(task => task.id === s.id); if (index >= 0) state.sessions[index] = changed;
    if (removedWorktree) {
      retagDesignOwners();
      design.refresh();
      refreshBoardEmbeds(undefined, changed.projectId);
      void design.syncThreadTab();
    }
    if (s.id === state.sessionId) renderComposer();
  } finally { configuringSessions.delete(s.id); renderNavigation(); renderBoardView(); }
}
function taskDescriptionPreview(text: string): string {
  if (text.length <= TASK_DESCRIPTION_PREVIEW_LENGTH) return text;
  let end = 0, count = 0;
  for (const character of text) {
    end += character.length;
    if (++count === TASK_DESCRIPTION_PREVIEW_LENGTH) break;
  }
  return text.slice(0, end);
}
function matchesTaskDescription(summary: string, full: string): boolean {
  return summary === full || summary === taskDescriptionPreview(full);
}
let fullTaskDescription: { id: string; value: string; updatedAt: number } | undefined;
let pendingBoardDescription: { id: string; generation: number; promise: Promise<string | undefined> } | undefined;
let boardDescriptionError: { id: string; generation: number; message: string } | undefined;
function readBoardDescription(id: string): Promise<string | undefined> {
  const generation = state.generation;
  if (pendingBoardDescription?.id === id && pendingBoardDescription.generation === generation) return pendingBoardDescription.promise;
  if (boardDescriptionError?.id === id && boardDescriptionError.generation === generation) boardDescriptionError = undefined;
  const previous = fullTaskDescription;
  const promise = (async () => {
    const retried = new Set<string>();
    for (;;) {
      const loaded = await call<Session>('get_task', { sessionId: id });
      const current = taskOf(id);
      if (!current) return;
      const value = loaded.taskDescription ?? '', updatedAt = loaded.updatedAt ?? 0;
      const description = current.taskDescription ?? '';
      const selected = state.sessionId === id && state.generation === generation;
      if (current.updatedAt <= updatedAt && matchesTaskDescription(description, value)) {
        if (selected && fullTaskDescription === previous) fullTaskDescription = { id, value, updatedAt };
        return value;
      }
      if (description.length < TASK_DESCRIPTION_PREVIEW_LENGTH) return description;
      // A listing changed during the read. Retry the selected revision once while keeping the same pending read.
      const revision = JSON.stringify([current.updatedAt, taskDescriptionPreview(description)]);
      if (!selected || retried.has(revision)) throw new Error('Could not load the current task description. Try again.');
      retried.add(revision);
    }
  })().catch(error => {
    if (state.sessionId === id && state.generation === generation) {
      boardDescriptionError = { id, generation, message: errorText(error) };
    }
    throw error;
  }).finally(() => {
    if (pendingBoardDescription?.promise === promise) pendingBoardDescription = undefined;
    if (state.sessionId === id && state.generation === generation && state.view !== 'conversation' && state.boardPanel) renderOpenTaskDetails(false);
  });
  pendingBoardDescription = { id, generation, promise };
  return promise;
}
/** A linked pull request turned merged (a refresh saw it, or a merge completed in-app): settle the task
 *  when auto-settle asks for it. No dialog and no automatic retry; a refusal (running agent, active architect team)
 *  leaves the task as it was, and a failed worktree removal is named in the settle toast, with Retry. */
async function maybeAutoSettle(id: string, link: TaskLink, prevState: string | null, nextState: string): Promise<void> {
  try {
    const task = taskOf(id);
    if (!task) return;
    if (!mergedTransition(prevState, nextState)) return;
    if (!shouldAutoSettle({ enabled: autoSettleEnabled(), stage: taskStage(task), prevPullState: prevState, nextPullState: nextState })) return;
    const before = taskStage(task);
    // Settle first: the offer is suppressed, so no dialog can come from this automatic path, and the
    // Rust guards (running agent, active team) may still refuse. A refused settle keeps the worktree.
    await changeTaskStage(task, 'completed', false);
    const settled = taskOf(id);
    if (!settled || before === 'completed' || taskStage(settled) !== 'completed') return;
    // Second opt-in: remove the worktree only once settled, and only when it is clean, merged and published.
    let removed = '', removeFailed = false;
    if (autoSettleRemoveEnabled() && settled.worktreePath) {
      const status = await call<WorktreeStatus | null>('worktree_status', { sessionId: id, attended: true }).catch(() => null);
      const current = taskOf(id);
      if (status && current && taskStage(current) === 'completed' && shouldRemoveWorktree({ removeEnabled: true, exists: status.exists, clean: status.clean, merged: status.merged, hasUpstream: status.hasUpstream, ahead: status.ahead })) {
        try { if (await removeSettledWorktree(id)) removed = ' · worktree removed'; } catch (error) { removeFailed = true; removed = `. ${removalFailure(error)}`; }
      }
    }
    const undo = () => {
      // Undo restores the stage only.
      const again = taskOf(id); if (!again) return;
      run(changeTaskStage(again, before).catch(() => undefined));
    };
    if (!removeFailed) return notify(`#${link.number} merged — task settled${removed}`, undo);
    notify(`#${link.number} merged — task settled${removed}`, [{ label: 'Retry', run: () => run(retrySettledRemoval(id)) }, { label: 'Undo', run: undo, quiet: true }], { tone: 'warn' });
  } catch { /* An automatic settle never nags. */ }
}
const removeSettledWorktree = async (id: string): Promise<boolean> =>
  (await call<WorktreeRemoval>('remove_worktree', { sessionId: id, deleteBranch: true, attended: true })).removed;
const removalFailure = (error: unknown): string => `Couldn’t remove the worktree: ${errorText(error).replace(/^Refused:\s*/, '').split('\n')[0].slice(0, 160)}`;
/** The settle toast's Retry: the same removal, asked for by the user this time, so a failure says so again. */
async function retrySettledRemoval(id: string): Promise<void> {
  try {
    notify(await removeSettledWorktree(id) ? 'Worktree removed' : 'The worktree was already gone');
  } catch (error) {
    notify(removalFailure(error), { label: 'Retry', run: () => run(retrySettledRemoval(id)) }, { tone: 'warn' });
  }
}
let sessionsReload = 0, sessionsListDiscarded = false;
let sessionsLoading: Promise<void> | null = null, sessionsTrailing: Promise<void> | null = null;
let reconcileNextSessionsLoad = false;
const startingBoardTasks = new Set<string>();
async function startBoardTask(id: string): Promise<void> {
  const s = taskOf(id);
  if (!s || s.archived || taskStage(s) === 'completed' || isRunning(id) || finishingStreams.has(id) || startingBoardTasks.has(id) || taskBusyConfiguring(id)) return;
  const request = beginOpen();
  startingBoardTasks.add(id);
  let locked = false, started = false;
  try {
    if (!s.remoteDevice && (provisionalTasks.has(id) || provisionalCorrections.has(id))) {
      await knownProviders();
      while (explicitHarnessSaves.has(id) || provisionalCorrections.has(id) || (providersKnown && provisionalTasks.has(id))) {
        const save = explicitHarnessSaves.get(id);
        if (save) { await save.catch(() => undefined); continue; }
        const pending = provisionalCorrections.get(id);
        let outcome: 'ok' | 'missing' | 'stale';
        if (pending) {
          outcome = await pending;
        } else {
          const live = taskOf(id);
          if (!live || deletedSessions.has(id) || live.lastPromptAt != null || isRunning(id)) {
            provisionalTasks.delete(id);
            return;
          }
          outcome = await correctProvisionalTask(live);
        }
        if (outcome === 'missing') {
          const live = taskOf(id);
          if (live && live.id === state.sessionId) showMissingHarness(live);
          notify('Open Settings to check your installed agents.');
          return;
        }
        if (outcome === 'stale' && !explicitHarnessSaves.has(id)) return;
      }
    }
    const eligible = taskOf(id);
    if (!eligible || deletedSessions.has(id) || eligible.archived || taskStage(eligible) === 'completed' || isRunning(id) || finishingStreams.has(id) || taskBusyConfiguring(id)) return;
    configuringSessions.add(id); locked = true;
    if (request === overlayOpenRequest && state.sessionId === id && state.boardPanel) markOpened(request);
    else await openOrHold(request, () => selectSession(id, false, undefined, 'pick'));
    const summary = taskOf(id) ?? eligible;
    let description = fullTaskDescription?.id === id ? fullTaskDescription.value : summary.taskDescription;
    if (fullTaskDescription?.id !== id && (description?.length ?? 0) >= TASK_DESCRIPTION_PREVIEW_LENGTH) {
      description = await readBoardDescription(id);
    }
    const selected = taskOf(id);
    if (!selected || deletedSessions.has(id) || selected.archived || taskStage(selected) === 'completed' || isRunning(id)) return;
    const text = description?.trim() || selected.title;
    selected.lastPromptAt = Date.now(); stream(id).lastPromptAt = selected.lastPromptAt;
    stream(id).status = 'Starting agent'; selected.status = 'running'; selected.taskStage = 'in_progress'; selected.completedAt = null;
    started = true;
    if (state.sessionId === id) {
      state.messages = [...state.messages, { id: transientId--, sessionId: id, role: 'user', content: text, createdAt: Date.now() }];
      render();
    } else renderNavigation();
    // A mirror's team runs on its host. Task text may not be this person's (`fromTask`: an unattended team run).
    const team = await loadTeam(id) && !selected.remoteDevice;
    await call(team ? 'architect_start' : 'start_task', { sessionId: id, ...(team ? { text, fromTask: true } : {}) });
  } catch (error) {
    if (started) {
      setLiveStream(id);
      await reloadSessions();
      const generation = state.generation;
      if (id === state.sessionId) {
        const page = await latestMessagePage(id);
        if (id === state.sessionId && generation === state.generation) { setMessagePage(page); render(); }
      }
    }
    throw error;
  } finally {
    startingBoardTasks.delete(id);
    if (locked) configuringSessions.delete(id);
    endOpen(request);
  }
}

function render(): void { renderNavigation(); renderHeader(); renderTranscript(); renderComposer(); design.queueOpenBoardSync(); }
let navigationFocusFrame = 0;
/** The sidebar's one tab stop (thread-order.ts syncRovingFocus): at once while focus is in the list, else in the next
 *  frame, so a thread switch lays out once with everything it changed instead of for these reads first. */
function syncNavigationFocus(nav: HTMLElement): void {
  if (nav.contains(document.activeElement)) { cancelAnimationFrame(navigationFocusFrame); navigationFocusFrame = 0; syncRovingFocus(nav); return; }
  navigationFocusFrame ||= requestAnimationFrame(() => { navigationFocusFrame = 0; syncRovingFocus(nav); });
}
/** Redraws the sidebar just after the next paint (one at a time), for work that need not hold up the frame. */
function navigationAfterPaint(): void {
  if (pendingNavigation) return;
  const paint = pendingNavigation = afterNextPaint();
  void paint.then(() => { if (pendingNavigation === paint) renderNavigation(); });
}
function setMessagePage(page: MessagePage): void {
  const firstId = page.messages[0]?.id;
  const earlier = firstId && page.hasOlder ? state.messages.filter(message => message.id > 0 && message.id < firstId) : [];
  state.messages = withMirrorPrompt(state.sessionId, [...earlier, ...page.messages]);
  if (!earlier.length) state.hasOlder = page.hasOlder;
  // open_thread's page carries none (its snapshot is the payload's own, hydrateThreadLive); get_messages' does.
  if (page.journalWatermark) noteJournalWatermark(state.sessionId, page);
}
/* A task on another computer gets its messages copied from the host when a run ends
 * (remote/mirror.rs), so saved history lacks a prompt just sent there. The prompt stays
 * in the transcript until a saved user message newer than `after` (the host's copy) arrives. */
const mirrorPrompts = new Map<string, { message: Message; after: number }[]>();
const latestUserId = (messages: readonly Message[]): number => messages.reduce((max, message) => message.role === 'user' && message.id > max ? message.id : max, 0);
/** Every prompt (a first message, then steers) waits for its own host copy: each takes the first saved user message newer than its `after`. */
function withMirrorPrompt(id: string, messages: Message[]): Message[] {
  const pending = mirrorPrompts.get(id); if (!pending?.length) return messages;
  const saved = messages.filter(message => message.role === 'user' && message.id > 0).map(message => message.id).sort((a, b) => a - b), taken = new Set<number>();
  const kept = pending.filter(entry => {
    const copy = saved.find(messageId => messageId > entry.after && !taken.has(messageId));
    if (copy === undefined) return true;
    taken.add(copy); return false;
  });
  if (kept.length) mirrorPrompts.set(id, kept); else mirrorPrompts.delete(id);
  const dropped = new Set(pending.filter(entry => !kept.includes(entry)).map(entry => entry.message));
  const shown = messages.filter(message => !dropped.has(message));
  return [...shown, ...kept.map(entry => entry.message).filter(message => !shown.includes(message))];
}
function addMirrorPrompt(id: string, message: Message, after: number): void { mirrorPrompts.set(id, [...(mirrorPrompts.get(id) ?? []), { message, after }]); }
function dropMirrorPrompt(id: string, message: Message): void {
  const kept = (mirrorPrompts.get(id) ?? []).filter(entry => entry.message !== message);
  if (kept.length) mirrorPrompts.set(id, kept); else mirrorPrompts.delete(id);
}
/** The transient user message for a prompt being sent, remembered while it runs on another computer. */
function sentPrompt(task: Session, content: string, createdAt: number): Message {
  const message: Message = { id: transientId--, sessionId: task.id, role: 'user', content, createdAt };
  const known = task.id === state.sessionId ? state.messages : threadPages.get(task.id)?.messages;
  if (task.remoteDevice && known) addMirrorPrompt(task.id, message, latestUserId(known));
  return message;
}


/** `anywhere`: a host's backfill or the window filling itself, not the reader near the top; `whole` draws the page in
 *  one step (a backfill), otherwise it joins and the usual steps follow. */
/** The oldest loaded message when an older page last failed to load. */
let olderFailedAt = 0;
/** `prefetch`: fetched ahead of the reader (prefetchOlderPage), joined to the turns not drawn yet; nothing draws now. */
async function loadOlderMessages(anywhere = false, whole = anywhere, prefetch = false): Promise<void> {
  const transcript = $('#transcript'), sessionId = state.sessionId, generation = state.generation;
  if (!sessionId || state.sharedChannelId || state.messagesLoading || state.messagesError || !transcriptVisible() || (!anywhere && transcript.scrollTop > olderMargin(transcript.clientHeight))) return;
  // Turns already loaded but not drawn yet come first; a host's backfill (`anywhere`) is not the reader asking for them.
  // While they draw, the next page is fetched behind them once few are left, so the step after never waits on it.
  if (!anywhere && transcriptView.showOlder(undefined, undefined, () => void loadOlderMessages())) { prefetchOlderPage(); return; }
  if (!state.hasOlder) return;
  if (olderMessagesRequest?.sessionId === sessionId && olderMessagesRequest.generation === generation) return;
  const beforeId = state.messages.find(message => message.id > 0)?.id;
  if (!beforeId) return;
  const request = olderMessagesRequest = { sessionId, generation, beforeId };
  transcript.setAttribute('aria-busy', 'true');
  try {
    const older = await call<MessagePage>('get_messages', { sessionId, beforeId });
    if (sessionId !== state.sessionId || generation !== state.generation || state.messages.find(message => message.id > 0)?.id !== beforeId) return;
    // Persisted pages are ordered by ID. The cursor is the first positive
    // ID, so this range excludes both loaded messages and transient prompts.
    const earlier = older.messages.filter(message => message.id > 0 && message.id < beforeId);
    // What draws at once (the turn the page's end joins to) is formatted first, so it never lands as raw text that
    // reflows under the reader; each later step formats its own turns. A long reply waits until it nears the reader.
    let joined = earlier.length - 1;
    while (joined > 0 && earlier[joined].role !== 'user') joined--;
    await prepareMarkdown(earlier.slice(joined).filter(message => message.content.length <= LAZY_REPLY_CHARS)).catch(report);
    if (sessionId !== state.sessionId || generation !== state.generation || state.messages.find(message => message.id > 0)?.id !== beforeId) return;
    state.hasOlder = Boolean(earlier.length && older.hasOlder);
    // A prefetch that lands with the reader already near the top (they scrolled while it was out) draws as a step does.
    const readerWaiting = transcript.scrollTop <= olderMargin(transcript.clientHeight) && !stickToBottom;
    if (earlier.length) showFetchedPage(earlier, whole, !prefetch || readerWaiting);
  } catch {
    olderFailedAt = beforeId;
    if (sessionId === state.sessionId && generation === state.generation) notifyError('Could not load earlier messages. Scroll up to retry.');
  } finally {
    if (olderMessagesRequest === request) { olderMessagesRequest = undefined; transcript.removeAttribute('aria-busy'); }
    // The reader asked for more while a prefetch held the request: their step runs now, from memory.
    if (prefetch && sessionId === state.sessionId && generation === state.generation && !stickToBottom) void loadOlderMessages();
    if (mirrorOlderPending === sessionId) { mirrorOlderPending = ''; void mirrorMessages({ sessionId, older: true }); }
  }
}

/* Older pages are fetched ahead of the reader: as soon as a step up leaves fewer than PREFETCH_TURNS loaded turns
 * above the window (the first upward scroll of a freshly opened thread), so a fast scroll up draws each step from
 * memory instead of stalling on get_messages at the top. Opening a thread loads its newest page only. One page at a
 * time (olderMessagesRequest), never during a jump. */
function prefetchOlderPage(): void {
  const view = transcriptView.view;
  if (!state.hasOlder || olderMessagesRequest || jumpAbort || view.sessionId !== state.sessionId || !transcriptView.onScreen(view)) return;
  if (view.first !== null && drawnFrom(view) >= PREFETCH_TURNS) return;
  void loadOlderMessages(true, false, true);
}
/** Adds an older page under the window: the rows stay, then one step draws above them. A host's backfill draws its
 *  whole page in that step, once, with no scroll waiting on it; the reader's scroll takes the usual step and the rest follows. */
function showFetchedPage(earlier: Message[], backfill: boolean, draw = true): void {
  const view = transcriptView.view, wholeDrawn = view.first === null && transcriptView.onScreen(view), previous = state.messages;
  state.messages = [...earlier, ...previous];
  savedGrouping.prepend(earlier, previous, state.messages);
  if (!transcriptView.joinPage()) {
    if (wholeDrawn) transcriptView.view = { ...view, first: view.ids[0][0] };
    renderTranscript(true);
  }
  // Everything above the window is this page (the whole thread was drawn before it). A prefetch leaves it undrawn:
  // the reader's next step up draws it from memory.
  if (wholeDrawn && draw) transcriptView.showOlder(backfill ? Infinity : MORE_TURNS, backfill ? Infinity : ROW_BUDGET);
  scrollIndicator?.sync();
}
/** Redraws one row in place, keeping its folds and formatted text; the caller holds the reader's position. */
function redrawRow(row: DrawnRow, html: string, turn: TranscriptTurn): DrawnRow {
  const transcript = transcriptScroller, roots = row.nodes.filter((node): node is HTMLElement => node instanceof HTMLElement);
  const switches = captureAccountSwitches(transcript), views = captureRowViews(row);
  const previous = new Map(roots.flatMap(root => [...root.querySelectorAll<HTMLElement>('[data-markdown]')]).map(node => [node.dataset.markdown!, node]));
  const fresh = parseRow(html), inserted = document.createDocumentFragment();
  inserted.append(...fresh.nodes);
  tagTranscriptRows(fresh.nodes, session());
  paintSavedMarkdown(inserted, turnMessages(turn), previous, workspaceContext(), followTranscript, transcript);
  transcript.insertBefore(inserted, row.nodes[0]);
  row.nodes.forEach(node => node.remove());
  if (views) restoreRowViews(fresh, views);
  return swapRowNodes([fresh], restoreAccountSwitches(transcript, switches))[0];
}

/* A mirror's history arrives from its host newest page first, then older pages beneath it
 * (remote/mirror.rs sync). The open thread redraws for newer messages, and prepends older
 * ones in place until it holds one page; scrolling up loads the rest as for any thread. */
const MIRROR_PREPEND = 100;
let mirrorOlderPending = '';
async function mirrorMessages(event: { sessionId: string; older?: boolean }): Promise<void> {
  const { sessionId } = event, generation = state.generation;
  if (sessionId !== state.sessionId || state.streams.has(sessionId) || finishingStreams.has(sessionId)) return;
  const saved = state.messages.filter(message => message.id > 0).length;
  if (event.older && saved && !state.messagesLoading) {
    state.hasOlder = true;
    if (olderMessagesRequest?.sessionId === sessionId) { mirrorOlderPending = sessionId; return; }
    if (saved < MIRROR_PREPEND) await loadOlderMessages(true);
    return;
  }
  const page = await latestMessagePage(sessionId);
  if (sessionId !== state.sessionId || generation !== state.generation || state.streams.has(sessionId)) return;
  // Replacing the page here also tells an earlier load still in flight to keep it.
  setMessagePage(page); state.messagesLoading = false; state.messagesError = ''; renderTranscript(); if (stickToBottom) stickTranscript();
}

const pendingMessageForks = new Set<string>();
/** Edit shares the fork guard, including while the original message is being read. */
async function forkAtMessage(sessionId: string, messageId: number, edit = false): Promise<void> {
  const key = JSON.stringify([sessionId, messageId]);
  if (pendingMessageForks.has(key)) return;
  pendingMessageForks.add(key);
  const generation = state.generation, request = beginOpen();
  try {
    // Only the typed text returns, without attached context.
    const draft = edit ? contextBlocks(await call<string>('get_message_content', { sessionId, messageId })).typed : undefined;
    const fork = await call<Session>('fork_session_at_message', { sessionId, messageId, exclusive: edit });
    state.sessions = [fork, ...state.sessions.filter(task => task.id !== fork.id)];
    if (draft) state.drafts.set(fork.id, draft);
    const opened = (request !== overlayOpenRequest || generation === state.generation) && await openOrHold(request, async () => {
      await selectSession(fork.id, true, undefined, 'pick');
      if (draft !== undefined) promptField()?.focus();
    });
    if (opened) {
      notify(draft !== undefined ? 'Rewound to before your message. Edit it and send.' : 'Conversation forked. Both tasks use the same checkout.');
    } else {
      scheduleNavigation();
      notify('Conversation forked. Your new task is in the task list.');
    }
  } finally { pendingMessageForks.delete(key); endOpen(request); }
}
async function editAtMessage(sessionId: string, messageId: number): Promise<void> {
  if (isRunning(sessionId)) throw new Error('Stop the agent before editing a message.');
  await forkAtMessage(sessionId, messageId, true);
}

/* Each thread's last page (src/thread-page-cache.ts): switching back draws it in the same frame as the click. */
const threadPageCache = createThreadPageCache({
  call,
  shown: () => ({ messages: state.messages, hasOlder: state.hasOlder }),
  isBotThread: id => botProjects.has(taskOf(id)?.projectId ?? ''),
  openId: () => state.sessionId, generation: () => state.generation, tilePages, report,
});
const threadPages = threadPageCache.pages;
const { takeBootThread, openThreadRead, rememberThread, cacheThreadPage, seedEmptyThread, latestMessagePage, tileOpenPage } = threadPageCache;
function shedThreadCaches(idle = true): Set<string> {
  const visibleTiles = visibleTileIds();
  for (const id of tilePages.keys()) if (!visibleTiles.has(id)) tilePages.delete(id);
  const keep = new Set(visibleThreads());
  threadPageCache.shed(keep.has(state.sessionId) ? state.sessionId : undefined);
  for (const [id, team] of teams) if (id !== state.sessionId && !keep.has(id) && !teamActive(team)) teams.delete(id);
  for (const id of threadPanels.keys()) if (id !== state.sessionId) threadPanels.delete(id);
  responseHandoff.releaseHidden(true);
  savedSummaryCache = undefined;
  const streaming: string[] = [];
  for (const [id, stream] of state.streams) {
    if (keep.has(id)) streaming.push(stream.text);
    else {
      toolRecords.delete(stream);
      stream.earlier = undefined;
      const tools = stream.tools;
      if (!tools?.length) continue;
      if (id !== state.sessionId) {
        stream.droppedTool ??= [...stream.tools].reverse().find(entry => entry.key.startsWith('tool:'))?.key;
        stream.tools = [];
        stream.retainedMessageKey = undefined;
        stream.omittedActivity = true; stream.droppedActivity = true;
        stream.revision++;
        continue;
      }
      if (tools.length > 10) {
        stream.tools = tools.filter((entry, index) => index >= tools.length - 10 || entry.key === stream.retainedMessageKey);
        if (stream.tools.length < tools.length) {
          stream.omittedActivity = true;
          stream.revision++;
        }
      }
      // Saved history still has the full output when the turn completes.
      for (const entry of stream.tools) {
        const content = entry.content;
        if (typeof content !== 'string' && content.status !== 'running' && content.output.length > 2048) {
          entry.content = { ...content, output: content.output.slice(0, 2048) };
          stream.revision++;
        }
      }
    }
  }
  for (const id of pendingPromptActivity.keys()) {
    if (!state.streams.has(id) && !configuringSessions.has(id)) pendingPromptActivity.delete(id);
  }
  for (const [id, { stream }] of finishingStreams) if (keep.has(id)) streaming.push(stream.text);
  // After a handoff the open thread's finished replies stay formatted, so coming back redraws them without a parse.
  const kept = idle ? [] : (state.messages ?? []).map(m => [m.content, markdownCache.get(m.content)] as const);
  markdownCache.shed(streaming);
  for (const [source, html] of kept) if (html !== undefined) markdownCache.set(source, html);
  return keep;
}
function shedThreadMemory(idle = true): void {
  const keep = shedThreadCaches(idle);
  reusableMarkdown = undefined;
  for (const [id, stream] of state.streams) {
    if (keep.has(id)) continue;
    if (id === state.sessionId) {
      stream.body.compact();
      stream.thought.compact(16384); // Saved history keeps the full thought.
      continue;
    }
    if (!idle) continue;
    // Off-screen running streams rehydrate live text from Rust (`open_thread.liveText`) on reopen
    // and full activity from SQLite on turn completion.
    const hadText = stream.bodyWritten > 0;
    stream.body.set(''); stream.bodyEpoch = undefined;
    stream.bodyWritten = 0;
    stream.thought.set('');
    if (hadText) stream.revision++;
  }
  const now = Date.now();
  for (const [id, entry] of modelCatalogs) if (entry.expires <= now) modelCatalogs.delete(id);
  if (!composerDevice()) {
    clearRemoteCatalog(remoteCatalogs);
    clearRemoteCatalog(remoteModelCatalogs);
  }
  const inactive = (id: string) => !keep.has(id) && !finishingStreams.has(id) && !isRunning(id);
  for (const id of runHides.keys()) if (inactive(id)) runHides.delete(id);
  for (const key of openLiveErrors.keys()) if (inactive(key.slice(0, key.indexOf('|')))) openLiveErrors.delete(key);
  for (const id of mirrorPrompts.keys()) if (!keep.has(id)) mirrorPrompts.delete(id);
  for (const hold of wakeHolds.values()) if (hold.expires <= now) hold.show();
  for (const key of stepImageForced.keys()) if (!keep.has(key.slice(0, key.indexOf('\0')))) stepImageForced.delete(key);
  for (const [key, seenAt] of lastErrorToasts) if (now - seenAt > 60_000) lastErrorToasts.delete(key);
  if (!idle) return;
  cancelIdleWake?.();
  cancelIdleWake = undefined;
  const nav = document.getElementById?.('navigation');
  if (nav && nav.scrollTop === 0 && !nav.matches(':hover') && !nav.contains(document.activeElement)) {
    nav.classList.add('nav-parked');
    navParked = true;
  }
  if (!state.streams.has(state.sessionId)) {
    workTimerParked = true;
    cancelWorkTimer?.();
    cancelWorkTimer = undefined;
  }
  document.documentElement?.setAttribute('data-idle-shed', '');
  idleShed = true;
}
window.addEventListener(MEMORY_SHED, () => shedThreadMemory());
const onUserWake = (event: Event): void => {
  if (!idleShed && !workTimerParked && !navParked) return;
  const key = event instanceof KeyboardEvent ? event : undefined;
  if (key && /^(Meta|Control|Alt|Shift)$/.test(key.key)) return;
  const newTask = key?.code === 'KeyN' && (key.metaKey || key.ctrlKey) && !key.altKey;
  const unparkNav = !newTask && Boolean((event.target as Element | null)?.closest?.('#navigation'));
  if (event.type === 'scroll' && !unparkNav) return;
  const keyboardFocus = event.type === 'focusin' && (cancelIdleWake || isPendingDraft(state.sessionId));
  wakeIdleShed({ unparkNav, immediate: unparkNav || (!key && !keyboardFocus) });
};
for (const type of ['pointerdown', 'click', 'keydown', 'wheel', 'focusin', 'scroll'] as const) {
  document.addEventListener(type, onUserWake, { capture: true, passive: true });
}
document.getElementById('navigation')?.addEventListener('pointerenter', onUserWake, { passive: true });
/** The next task after the coming paint, or now while the window is hidden (no frames come then). */
function afterNextPaint(): Promise<void> {
  return new Promise(resolve => { if (document.hidden) resolve(); else requestAnimationFrame(() => setTimeout(resolve)); });
}
let idleThreadShed = false;
function shedAfterHandoff(): void {
  if (idleThreadShed) return;
  idleThreadShed = true;
  run(afterNextPaint().then(() => {
    try {
      if (visibleThreads().some(id => state.streams.has(id) || finishingStreams.has(id))) return;
      shedHiddenThreads();
      shedDetachedStreams();
      shedThreadMemory(false);
    } finally { idleThreadShed = false; }
  }));
}
/** Whether the inspector takes a column, and a wide one: a switch that keeps both leaves the transcript's width alone. */
const inspectorShape = (): string => `${state.inspector && !inspectorSuppressed && !state.sharedChannelId}:${state.inspectorTab === 'browser'}`;
const pageSignature = (messages: Message[]): string => messages.filter(message => message.id > 0).map(message => `${message.id}:${message.content.length}`).join(',');

// The menu bar item lists finished tasks until they are viewed.
function markTraySeen(sessionId: string): void { void call('tray_seen', { sessionId }).catch(() => undefined); }
const VISIBLE_SESSION_GEN_KEY = 'pandacode.visibleSessionGen';
let visibleSessionGen = 0;
let webViewerId: string | null = null;
let webSocketViewerId: string | null = null;
try {
  const saved = Number(sessionStorage.getItem(VISIBLE_SESSION_GEN_KEY));
  if (Number.isSafeInteger(saved) && saved > 0) visibleSessionGen = saved;
} catch { /* The clock seeds the next report if session storage is unavailable. */ }
if (webMode) {
  const key = 'pandacode.visibleViewerId';
  // Web access can be served over plain HTTP on a LAN, where randomUUID is unavailable.
  webViewerId = Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, '0')).join('');
  try {
    webViewerId = sessionStorage.getItem(key) || webViewerId;
    sessionStorage.setItem(key, webViewerId);
  } catch { /* Keep the same ID in memory for this page. */ }
}
let visibleSessionRequest: Promise<unknown> | undefined;
let visibleSessionReport = '';
let visibleBtwSession: string | null = null;
/** Draws before boot has chosen its first view report nothing: an early "none visible" would only be replaced at once. */
let visibleReportsReady = false;
function reportVisibleSessions(force = false): Promise<unknown> | undefined {
  if (!visibleReportsReady) return;
  const sessionId = transcriptVisible() && !state.sharedChannelId && state.sessionId && !isPendingDraft(state.sessionId) ? state.sessionId : null;
  const secondarySessionId = sessionId && state.inspector && !inspectorSuppressed && state.inspectorTab === 'btw'
    ? btwSideTask()?.id ?? null : null;
  const visible = visibleTileIds(), workerId = sessionId && architectView?.selectedWorkerSessionId();
  if (workerId) visible.add(workerId);
  const extras = [...visible].filter(id => id !== sessionId && id !== secondarySessionId && !isPendingDraft(id)).sort();
  const key = [sessionId, secondarySessionId, ...extras].join('\0');
  if (!force && visibleSessionReport === key) return visibleSessionRequest;
  visibleSessionReport = key;
  visibleBtwSession = secondarySessionId;
  // The renderer can reload while the native process still remembers the last report.
  visibleSessionGen = Math.max(visibleSessionGen + 1, Date.now() * 1000);
  try { sessionStorage.setItem(VISIBLE_SESSION_GEN_KEY, String(visibleSessionGen)); } catch { /* Keep reporting in memory. */ }
  const payload: Record<string, unknown> = { sessionId, secondarySessionId, generation: visibleSessionGen, viewerId: webSocketViewerId ?? webViewerId };
  if (extras.length) payload.extraSessionIds = extras;
  // Web viewers report separately and cannot change desktop observation.
  // Loom is optional, so its IPC never holds up opening a live thread.
  if (!webMode) {
    const visibleIds = [sessionId, secondarySessionId, ...extras].filter(id => id !== null);
    void loomSetObservedSessions(visibleIds, sessionId).catch(() => undefined);
  }
  // A failed report is sent again by the next change: Rust still holds the old set and drops this one's live events.
  return visibleSessionRequest = call('set_visible_session', payload).catch(error => {
    if (visibleSessionReport === key) visibleSessionReport = '';
    console.warn('PandaCode: could not report the visible threads', error);
  });
}
type OpenReason = 'choice' | 'pick' | 'restore';
function selectSession(id: string, focusComposer = false, initialScroll?: InitialScroll, reason: OpenReason = 'choice', draftPaint?: Promise<void>, known?: OpenThreadPayload): Promise<void> {
  state.drafts.flush();
  const unparkNav = !(known?.task ?? taskOf(id))?.draft;
  wakeIdleShed({ unparkNav, immediate: unparkNav });
  return id === state.sessionId ? openThread(id, focusComposer, initialScroll, reason, draftPaint, known) : snapDockDuring(() => openThread(id, focusComposer, initialScroll, reason, draftPaint, known));
}
/** The placeholder always opens a local welcome first. Draft text is already in memory. */
function selectPendingDraft(id: string, focusComposer: boolean): Promise<void> {
  bootPrompt?.bind(id);
  wakeIdleShed({ immediate: false });
  return snapDockDuring(() => openThread(id, focusComposer, undefined, 'restore'));
}
/** What a thread's load sends from its queue once the team is known (transcript-host.ts dispatchHeld). */
const heldQueue: HeldQueueHost = { queued: id => queueOf(id).length > 0, hasTeam: id => teams.has(id), loadTeam, dispatch: id => dispatchQueue(id), run };
let pendingDraftOpen: (() => void) | undefined;
function finishPendingDraftOpen(): void {
  const finish = pendingDraftOpen;
  pendingDraftOpen = undefined;
  finish?.();
}
async function openThread(id: string, focusComposer: boolean, initialScroll?: InitialScroll, reason: OpenReason = 'choice', draftPaint?: Promise<void>, known?: OpenThreadPayload): Promise<void> {
  if (deletedSessions.has(id)) return;
  const s = taskOf(id); if (!s) return;
  if (reason === 'choice') beginOpen();
  if (reason !== 'restore') markOpened(overlayOpenRequest);
  // Anything the user opens replaces a shared channel; a thread changing by itself stays behind it.
  if (state.sharedChannelId && (reason !== 'restore' || isPendingDraft(id))) closeSharedChannel();
  finishPendingDraftOpen();
  // Startup opening the first thread preserves workspace menus like Filter projects (just as redraws do).
  if (!state.sessionId) closeContentMenus(); else closeMenus();
  if (document.querySelector('#dialog')?.classList.contains('change-review-dialog')) closeModal();
  const previousTask = session(), changingTask = previousTask?.id !== id;
  const handoff = pendingDrafts.handoff(), bindingDraft = handoff?.id === state.sessionId && handoff.created === id;
  const placeholder = isPendingDraft(id);
  const fastDraft = (placeholder || draftPaint) && pendingDrafts.canPaintDraftFirst(s.projectId);
  const firstDraftPaint = fastDraft && placeholder;
  const findOpen = firstDraftPaint && threadFind.isOpen();
  // A first load left before its details landed never clears its own wait: its page, remembered, must not come back disabled.
  // A parked caret belongs to the thread it was parked in: a switch ends the park (⌘N and focusing switches focus the prompt).
  if (changingTask && caretPark.parked()) caretPark.unpark();
  if (changingTask) {
    // Full View covers the thread: switching threads goes back to the thread rather than hiding the new one, and a Full
    // View still loading for the old thread is cancelled, both before its panel state is saved.
    design.leaveFullView();
    cancelStreamPaint();
    cancelFoldRest?.(); cancelFoldRest = undefined;
    answerTimers.get('main')?.(); answerTimers.delete('main');
    endTypingBurst();
    if (!bindingDraft) { if (!firstDraftPaint) leavePrewarm(); leaveDraft(id); }
    if (previousTask && !fastDraft) rememberThread(previousTask.id);
    saveThreadPanel();
    if (!firstDraftPaint) { transcriptView.forgetFind(); flushPendingDismiss(); }
    taskDetailsPending = undefined; cancelSmoothJump(); readerScrolledSinceOpen = false;
  }
  // However it is opened (click, ⌘1…9, ⌘⇧[ / ], board, palette), the thread holds the sidebar
  // section its row is in while it stays open, so the row never jumps from under the pointer.
  if (changingTask) {
    const section = fastDraft ? undefined : sectionOf(document.querySelector<HTMLElement>(`#navigation .task-item[data-id="${CSS.escape(id)}"]`)?.closest<HTMLElement>('[data-thread-group]')?.dataset.threadGroup);
    sectionHold = section ? { id, section } : undefined;
  }
  if (previousTask && previousTask.id !== id) {
    if (previousTask.taskDescription) previousTask.taskDescription = taskDescriptionPreview(previousTask.taskDescription);
    fullTaskDescription = undefined;
    boardDescriptionError = undefined;
  }
  if (state.view !== 'conversation') state.boardPanel = true;
  // A bot's conversation lives in the Bots section; it never re-points the project filter.
  if (state.projectFilter && state.projectFilter !== s.projectId && !botProjects.has(s.projectId) && !chatTask(s)) setProjectFilter(s.projectId);
  // The native side batches events of threads off screen; the open one streams at full rate.
  // ⌘N's placeholder (isPendingDraft) exists only here: nothing about it goes to native code or the restore marks.
  // The menu bar's seen mark waits for the frame: it changes nothing this window draws.
  const sameWorkspace = state.projectId === s.projectId && (previousTask?.worktreePath ?? null) === s.worktreePath;
  state.sessionId = s.id; if (!placeholder) void nextFrame().then(() => markTraySeen(s.id));
  if (!fastDraft || state.projectId !== s.projectId) activateProject(s.projectId, false);
  const shapeBefore = inspectorShape();
  if (fastDraft) {
    if (firstDraftPaint || sameWorkspace) {
      restoreThreadPanel(s, sameWorkspace);
      if (inspectorShape() !== shapeBefore) syncInspectorGeometry(false);
    } else clearWorkspaceInspector(false);
  } else if (changingTask) restoreThreadPanel(s);
  if (changingTask) { state.attachments = pendingDrafts.parkedDraftFiles.get(id) ?? []; pendingDrafts.parkedDraftFiles.delete(id); }
  hydrateDraftAttachments(s);
  // Marked until it has painted, however it is opened: one that takes the app down is held back at the next boot.
  if (!placeholder) beginThreadRestore(localStorage, id);
  void design.syncThreadTab();
  // The thread boot kept closed is open now, by the crash notice's button or any other way.
  // Any thread or New task open: "no thread was opened" is no longer true, and the notice says so.
  const openedNothing = bootOpenedNothing; bootOpenedNothing = false;
  if (heldBackThread?.id === id) { heldBackThread = undefined; crashRecovery.heldBackOpened(); } else if (openedNothing) crashRecovery.tasksChanged();
  // Boot's thread came with the lists (bootstrap_state), and a fresh draft comes with its empty payload: neither sends open_thread.
  const booted = changingTask ? takeBootThread(id) : undefined;
  const preloaded = booted ?? (changingTask ? known : undefined);
  if (changingTask) bootSnapshot.taken();
  const remembered = changingTask ? preloaded?.page ?? initialScroll?.page ?? threadPages.get(id) : undefined;
  // The open thread opened again (its row, a palette pick): its rows and the reader's place stay; the page refreshes behind them.
  const keepShown = !changingTask && !state.messagesError && state.messages.length > 0;
  if (!keepShown) { state.messages = withMirrorPrompt(id, remembered ? [...remembered.messages] : []); state.messagesLoading = !remembered; state.messagesError = ''; state.hasOlder = remembered?.hasOlder ?? false; }
  const freshDraft = Boolean(bindingDraft && fastDraft && known && preloaded === known && newTaskView() && !state.hasOlder);
  const generation = ++state.generation;
  // What acts on the task waits for this load's details and team. A remembered page whose team is already known has
  // been usable since it was left; one left before its team landed waits again, so a send never goes out as a plain
  // message to what turns out to be a team thread.
  taskDetailsPending = (remembered || keepShown) && teams.has(id) ? undefined : { id, generation };
  const keepWelcome = freshDraft && sameWorkspace && Boolean(transcriptScroller.querySelector('.new-task-welcome'));
  if (firstDraftPaint) {
    const dismissal = pendingDismiss;
    pendingDraftOpen = () => {
      if (changingTask && !bindingDraft) leavePrewarm();
      if (changingTask && pendingDismiss === dismissal) flushPendingDismiss();
      if (state.sessionId !== id) return;
      if (!findOpen) releaseDraftTranscript();
    };
    pendingDrafts.renderPendingDraft(s);
    if (findOpen) releaseDraftTranscript();
    return;
  }
  if (draftPaint) {
    await draftPaint;
    if (generation !== state.generation) { if (state.sessionId !== id) finishThreadRestore(localStorage, id); return; }
    if (fastDraft && !sameWorkspace) restoreThreadPanel(s);
  }
  // The fresh draft's inspector refresh will draw its loading state after the composer paints.
  // Keep column changes synchronous so the composer lands at the correct width.
  if (freshDraft && inspectorShape() === shapeBefore) {
    void afterNextPaint().then(() => reportVisibleSessions());
  } else if (changingTask && !draftPaint && !s.draft && !placeholder && inspectorShape() === shapeBefore) {
    reportVisibleSessions();
    // Drawn from whatever is current then (a later switch draws it again); only this load restores its selected file.
    void afterNextPaint().then(() => {
      renderInspector();
      if (generation === state.generation) run(restoreSelectedFile());
    }).catch(report);
  } else {
    renderInspector();
    if (changingTask) run(restoreSelectedFile());
  }
  const requestedMessages = state.messages;
  const requestedStream = state.streams.get(id), requestedFinishing = finishingStreams.get(id);
  if (!keepShown) resetTranscriptFollow();
  if (bindingDraft && document.activeElement !== promptField()) focusComposer = false;
  // The placeholder has already replaced the old scrollable transcript. The resize observer can follow the
  // empty welcome after layout, without measuring the new transcript during the composer handoff.
  if (keepWelcome) {
    renderHeader(true);
    renderComposer();
  } else if (changingTask) renderOpenedThread(id, Boolean(remembered) && !freshDraft);
  else { render(); if (remembered) stickTranscript(); }
  /** A tile's place, once the pane draws from the tile's turn; the reader scrolling first wins. Tried once per render. */
  const applyInitialScroll = (): void => {
    const view = transcriptView.view;
    if (!initialScroll || readerScrolledSinceOpen || generation !== state.generation) return;
    if (view.sessionId !== id || state.sessionId !== id || !view.ids[drawnFrom(view)]?.includes(initialScroll.anchor)) return;
    transcriptScroller.scrollTop = initialScroll.top; releaseTranscript();
    initialScroll = undefined;
  };
  applyInitialScroll();
  // A thread switch draws its content crisply on its first frame: no cross-fade leaves the text translucent.
  if (focusComposer && (!bindingDraft || document.activeElement === document.body)) focusPrompt();
  // The rows draw the moment the page is in; the task's details and team land after, and a failure of theirs is met below.
  // The task as it was when its details were asked for: a field changed here since (a rename, a model picked, a run
  // starting) is newer than what the details say.
  const askedTask = taskOf(id), asked = askedTask ? { ...askedTask } : undefined;
  // One request (open_thread) for the page, the task and its team, instead of three; boot's thread and fresh drafts need
  // none. A task on another computer keeps its own reads (its team comes from its host).
  const opening: Promise<OpenThreadPayload> | undefined = booted ? Promise.resolve(booted)
    : preloaded ? Promise.resolve({ ...preloaded, task: askedTask ?? preloaded.task })
    : placeholder && askedTask ? Promise.resolve<OpenThreadPayload>({ page: { messages: [], hasOlder: false }, task: askedTask, architect: null })
    : askedTask?.remoteDevice ? undefined
    : requestedStream ? Promise.resolve(reportVisibleSessions()).then(() => openThreadRead(id)) : openThreadRead(id);
  opening?.catch(() => undefined);
  const liveBootTeam = booted && !askedTask?.remoteDevice && teamEventsDuringBoot?.has(id);
  const taskLoad = Promise.all([
    opening ? opening.then(opened => opened.task) : call<Session>('get_task', { sessionId: id }),
    liveBootTeam ? Promise.resolve(teams.get(id) ?? null) : loadTeam(id, askedTask?.remoteDevice ? undefined : opening?.then(opened => opened.architect)),
  ]);
  taskLoad.catch(() => undefined);
  /* A load another one took over (a switch, the same thread opened again) never reaches its own dispatch, while a
   * dispatch made meanwhile waited for it (dispatchQueue): what the queue holds goes once the team is known. If this
   * thread is the open one loading again, dispatchQueue leaves it to that load. */
  // Superseded: its restore mark goes (a later thread's stays), unless the same thread opened again and that load,
  // not yet painted, owns the mark now.
  const superseded = (): void => { if (state.sessionId !== id) finishThreadRestore(localStorage, id); dispatchHeld(heldQueue, id, taskLoad); };
  const failLoad = (error: unknown, shownMessages: Message[]): boolean => {
    if (generation !== state.generation) { superseded(); return false; }
    // A failed load did not take the app down; a later thread's mark stays.
    finishThreadRestore(localStorage, id);
    taskDetailsPending = undefined;
    // What the queue held back for this load goes now, once the team is known (asked again if its load is what failed).
    dispatchHeld(heldQueue, id);
    // A failed thread load still owns the inspector cleared during the switch.
    run(refreshInspector());
    state.messagesLoading = false;
    if (state.messages !== shownMessages) { renderComposer(); return false; }
    // A kept transcript stays on screen: the refresh behind it failing is reported, never drawn over it.
    if (keepShown) { renderComposer(); return true; }
    state.messagesError = errorText(error); renderTranscript(); renderComposer();
    return true;
  };
  // A remembered page is on screen already: its refresh and the task's details (header, composer, prewarm, models) wait
  // until it has painted, so an answer landing before the frame never adds their work to it. The read is already out.
  // Only when nothing waits on them: a thread whose team is unknown keeps its prompt disabled until they land, and a
  // New task draft is timed to its first word.
  if (remembered && changingTask && !preloaded && !taskDetailsPending && !s.draft && !placeholder) {
    await afterNextPaint();
    if (generation !== state.generation) { superseded(); return; }
  }
  let page: MessagePage;
  try { page = await latestMessagePage(id, opening?.then(opened => opened.page)); }
  catch (error) { if (failLoad(error, requestedMessages)) throw error; return; }
  if (generation !== state.generation) { superseded(); return; }
  const opened = opening ? await opening.catch(() => undefined) : undefined;
  // A send or completed turn can replace the transcript while this earlier
  // history request is in flight. Keep that newer state instead of erasing it.
  const shown = pageSignature(state.messages), pageTaken = state.messages === requestedMessages;
  const steady = pageTaken && state.streams.get(id) === requestedStream && finishingStreams.get(id) === requestedFinishing;
  if (pageTaken) setMessagePage(page);
  const hydratedLive = hydrateThreadLive(id, opened ?? page);
  state.messagesLoading = false;
  if (requestedFinishing && !state.streams.has(id) && finishingStreams.get(id) === requestedFinishing) responseHandoff.release(id);
  // A remembered (or kept) page that is still current is already on screen; leave it untouched.
  const changed = (!remembered && !keepShown) || pageSignature(state.messages) !== shown;
  if (changed) renderTranscript();
  else if (hydratedLive) renderStream();
  applyInitialScroll(); initialScroll = undefined;
  // A reader who moved while the page was in flight keeps their place.
  if ((changed || hydratedLive) && stickToBottom && !readerScrolledSinceOpen) stickTranscript();
  // Its messages are rendered: once they have painted too, a crash (in the details or inspector refresh below,
  // say) is not this thread's opening. Until then a transcript that kills the app while painting stays marked.
  rememberThread(id); if (!placeholder) { rememberOpenThread(localStorage, id, askedTask?.draft); finishThreadRestoreAfterPaint(localStorage, id); }
  const pageMessages = state.messages;
  let details: Session;
  try { [details] = await taskLoad; }
  catch (error) { if (failLoad(error, pageMessages)) throw error; return; }
  if (generation !== state.generation) { superseded(); return; }
  taskDetailsPending = undefined;
  // Its details say whether it is still a New task draft (the next launch reopens it as one).
  if (!placeholder) rememberOpenThread(localStorage, id, details.draft);
  if (!opening || (details.taskDescription?.length ?? 0) < TASK_DESCRIPTION_PREVIEW_LENGTH) {
    fullTaskDescription = { id, value: details.taskDescription ?? '', updatedAt: details.updatedAt };
  }
  // A run that started or ended since the details were asked for owns the run's own fields; the rest still apply.
  applyTaskDetails(id, details, asked, steady && state.streams.get(id) === requestedStream && finishingStreams.get(id) === requestedFinishing);
  // The fresh draft already drew the saved task with its team known and no loading state.
  if (!freshDraft || details !== askedTask) { renderHeader(); renderComposer(); }
  if (changingTask) prewarmAfterDwell(id);
  scheduleLimitResumes();
  // What the queue held back while the team was unknown goes now.
  if (queueOf(id).length) run(dispatchQueue(id));
  // Resolve a saved harness's model label without delaying the task or replacing input.
  // A Local read here only uses the native catalog cache, even on startup.
  if (providersKnown && provider(details.provider)?.installed) void loadModels(details.provider).catch(() => { /* Keep the exact model ID if discovery is unavailable. */ });
  if (focusComposer && (!bindingDraft || document.activeElement === document.body)) focusPrompt();
  if (generation !== state.generation) return;
  // The inspector's refresh waits until the thread has painted; nothing waiting on the open (boot, say) waits for a frame.
  run((freshDraft ? afterNextPaint() : nextFrame()).then(async () => {
    if (generation !== state.generation) return;
    await refreshInspectorIfStale(keepWelcome);
    if (generation === state.generation) renderHeader();
  }));
}
function focusPrompt(): void {
  const prompt = promptField();
  if (document.activeElement !== prompt) prompt?.focus();
}
/** The next frame, or now while the window is hidden (no frames come then, and nothing waiting on one may stall). */
function nextFrame(): Promise<void> {
  return new Promise(resolve => { if (document.hidden) resolve(); else requestAnimationFrame(() => resolve()); });
}
/** A thread switch draws only what the open thread changes, on its first frame: the sidebar's selected row moves in
 *  place, then the header, transcript and composer. The rest of the sidebar (unread marks, the held section) catches up
 *  just after the paint. With no row to move (a filter changed, the row is not listed yet) everything draws. */
function renderOpenedThread(id: string, stick: boolean): void {
  const nav = document.querySelector<HTMLElement>('#navigation');
  const row = nav?.querySelector<HTMLElement>(`.task-item[data-id="${CSS.escape(id)}"]`);
  // A New task draft is never listed (listedSessions), so it has no row to move: ⌘N's created draft and a kept draft
  // reopened take the same path, with only the old row deselected now, instead of a whole sidebar rebuild in the frame
  // that binds the draft (the frame the first typed character waits on).
  const unlisted = !row && Boolean(taskOf(id)?.draft);
  if (!nav || (!row && !unlisted)) { render(); if (stick) stickTranscript(); return; }
  deselectRowsExcept(nav, row);
  if (row) { row.classList.add('selected'); row.setAttribute('aria-current', 'page'); }
  batchOpenWrites(() => { renderHeader(); renderTranscript(); renderComposer(); }, stick);
  navigationAfterPaint();
}
/** The sidebar's selected rows, other than `keep`, lose their selection in place: no rebuild, no layout read. */
function deselectRowsExcept(nav: HTMLElement, keep?: HTMLElement | null): void {
  for (const old of nav.querySelectorAll<HTMLElement>('.task-item.selected')) if (old !== keep) { old.classList.remove('selected'); old.removeAttribute('aria-current'); }
}
/** Set while a thread opening writes its header, rows and composer: drawTranscript leaves its follow (and the layout it
 *  reads) to batchOpenWrites, which pins or follows once, after every write. Interleaved, the scroll read after the
 *  rows, the prompt's measure and the pin after it each laid the page out again. */
let openWrites = false, openFollowPending = false;
function batchOpenWrites(write: () => void, stick: boolean): void {
  const nested = openWrites;
  openWrites = true;
  try { write(); } finally { openWrites = nested; }
  if (nested) return;
  const follow = openFollowPending; openFollowPending = false;
  if (stick) stickTranscript();
  else if (follow) { followTranscript(); noteTranscriptTop(transcriptScroller.scrollTop); }
}
/** A thread's details and team, landing after its rows: applied by thread (the caller checked the load is still the
 *  current one), whatever redrew the page meanwhile (transcript-host.ts mergeTaskDetails). Redraws only if they change
 *  how the rows read. */
function applyTaskDetails(id: string, details: Session, asked: Session | undefined, steady: boolean): void {
  const loaded = taskOf(id);
  if (loaded && mergeTaskDetails(loaded, details, asked, steady, state.streams.has(id))) renderTranscript(); else syncTeamRows();
}
/** Nothing selected; the next launch opens the newest thread of the current project, not the last one. */
function clearOpenSession(): void {
  finishPendingDraftOpen(); cancelStreamPaint(); cancelPrewarm();
  state.sessionId = ''; reportVisibleSessions(); rememberOpenThread(localStorage, '');
  // No thread: no thread boards, and any in-flight count for the old thread is dropped.
  design.resetThread();
}
async function selectProject(id: string): Promise<void> {
  beginOpen(); // An empty project opens no thread.
  const first = listedSessions().find(s => s.projectId === id && !s.archived);
  if (first) { await selectSession(first.id, false, undefined, 'pick'); return; }
  if (state.sharedChannelId) closeSharedChannel();
  // The departing thread saves its docked panel, never Full View's forced Design tab.
  design.leaveFullView(); leaveDraft(''); saveThreadPanel();
  const generation = ++state.generation; activateProject(id, false); clearOpenSession(); restoreThreadPanel(); renderInspector(); state.messages = []; state.attachments = [];
  render(); if (generation !== state.generation) return; await refreshInspector();
}
/** After a reconnect or lagged event stream (web mode): nothing shown may be stale. */
async function webResync(event?: CustomEvent<{ viewerId: string | null }>): Promise<void> {
  // The host tracks visibility only while an authenticated event socket is connected.
  if (event?.detail) webSocketViewerId = event.detail.viewerId;
  reportVisibleSessions(true);
  await reloadSessions({ reconcileStreams: true });
  const id = state.sessionId;
  const queue = Promise.all([refreshQueueHolds().catch(report), refreshQueueList().catch(report)]);
  await Promise.all([queue.then(renderComposer), id && state.sessions.some(task => task.id === id) ? mirrorMessages({ sessionId: id }) : undefined]);
}
/** Every worker change asks for a listing, so at most one runs and one waits. A waiter's listing starts after its call, so `await` still means "at least as new as this call". */
function reloadSessions({ reconcileStreams = false } = {}): Promise<void> {
  reconcileNextSessionsLoad ||= reconcileStreams;
  if (!sessionsLoading) {
    const options = { reconcileStreams: reconcileNextSessionsLoad };
    reconcileNextSessionsLoad = false;
    sessionsLoading = loadSessions(options).finally(() => { sessionsLoading = null; });
    return sessionsLoading;
  }
  return sessionsTrailing ??= sessionsLoading.catch(() => undefined).then(() => { sessionsTrailing = null; return reloadSessions(); });
}
async function loadSessions({ reconcileStreams = false }: { reconcileStreams?: boolean } = {}): Promise<void> {
  let reconciled = false;
  try {
    for (;;) {
      const selectedId = state.sessionId, generation = state.generation, request = ++sessionsReload, previousDetails = fullTaskDescription;
      const resyncAt = reconcileStreams ? ++streamEventClock : 0;
      const readSelectedDetails = Boolean(selectedId && !isPendingDraft(selectedId) && (reconcileStreams || session()?.draft));
      const [sessions, detailResult] = await Promise.all([call<Session[]>('list_sessions'),
        Promise.allSettled([readSelectedDetails ? call<Session>('get_task', { sessionId: selectedId }) : Promise.resolve(null)]).then(results => results[0])]);
      sessionsListDiscarded = request !== sessionsReload;
      if (sessionsListDiscarded) {
        if (reconcileStreams) continue;
        return;
      }
      const sessionById = new Map(sessions.map(task => [task.id, task]));
      if (detailResult.status === 'rejected' && !deletedSessions.has(selectedId) && (!reconcileStreams || sessionById.has(selectedId))) throw detailResult.reason;
      const details = detailResult.status === 'fulfilled' ? detailResult.value : null;
      const detailMessage = detailResult.status === 'rejected' ? errorText(detailResult.reason) : '';
      const selectedMissing = reconcileStreams &&
        (detailMessage === 'Conversation not found.' || detailMessage === 'Task not found');
      const reconciledIds = new Set<string>();
      if (reconcileStreams) {
        // Rebuild pre-disconnect cards from saved history, even if the host is still running.
        // Events received since the request started win over the snapshot.
        const isLiveStatus = (task: Session | undefined) => Boolean(task && ['running', 'starting', 'waiting', 'waiting_approval'].includes(task.status));
        for (const [id, live] of Array.from(state.streams.entries())) {
          if ((streamEventVersion.get(id) ?? 0) > resyncAt) continue;
          clearAgentInputs(live);
          setLiveStream(id);
          reconciledIds.add(id);
          const s = sessionById.get(id), running = isLiveStatus(s);
          const replaced = s?.lastPromptAt != null && live.lastPromptAt != null && s.lastPromptAt !== live.lastPromptAt;
          if (running && !replaced) continue;
          runEndings.delete(id);
          sendFirst.delete(id);
          for (const [steerId, item] of steers) if (item.sessionId === id) steers.delete(steerId);
          tilePages.delete(id);
          if (!running) {
            if (s) subagents.runEnded(id); else subagents.forget(id);
            queueMicrotask(() => btwPanel.event(id, 'done'));
            queueMicrotask(() => tiles.event(id));
          }
        }
        // A tab connected mid-run may hold runEndings or a stopping sendFirst without a state.streams entry.
        for (const id of Array.from(runEndings.keys())) {
          if (isLiveStatus(sessionById.get(id)) || (streamEventVersion.get(id) ?? 0) > resyncAt) continue;
          runEndings.delete(id);
        }
        for (const [id, first] of Array.from(sendFirst.entries())) {
          const s = sessionById.get(id);
          if (isLiveStatus(s) || (!first.stopping && s) || (streamEventVersion.get(id) ?? 0) > resyncAt) continue;
          sendFirst.delete(id);
        }
        reconciled = true;
        if (reconciledIds.size) updateWorkTimer();
      }
      // The open draft is not listed natively until its first prompt; keep it while it is still a draft.
      // So is a New task whose first send is still in flight: a cancelled remote start unlists it as a draft again.
      const drafts = state.sessions.filter(task => !sessionById.has(task.id) && (task.draft ||= configuringSessions.has(task.id)) && !(selectedMissing && task.id === selectedId))
        .map(task => task.id === selectedId && details ? details : task);
      state.sessions = [...sessions, ...drafts].filter(task => !deletedSessions.has(task.id));
      design.syncReadOnly();
      // A task's New task state may have changed (a failed first send left it a draft): its kept text follows.
      state.drafts.reclaimAll();
      scheduleLimitResumes();
      const selected = session();
      if (details && state.sessionId === selectedId && state.generation === generation && fullTaskDescription === previousDetails) {
        fullTaskDescription = { id: selectedId, value: details.taskDescription ?? '', updatedAt: details.updatedAt };
      }
      const cached = fullTaskDescription;
      if (cached && selected?.id === cached.id) {
        const matches = selected.updatedAt === cached.updatedAt && matchesTaskDescription(selected.taskDescription ?? '', cached.value);
        // The list may have been read before a newer detail landed, or after an older read finished.
        if (matches || (cached !== previousDetails && cached.updatedAt > selected.updatedAt)) selected.taskDescription = cached.value;
        else fullTaskDescription = undefined;
      } else if (cached) {
        fullTaskDescription = undefined;
      }
      // Native transcripts flush at tool/turn boundaries. Keep responses already
      // visible in an ongoing stream when another task refreshes session metadata.
      for (const s of state.sessions) {
        if (state.streams.has(s.id)) { s.taskStage = 'in_progress'; s.status = 'running'; }
        const promptAt = pendingPromptActivity.get(s.id) ?? state.streams.get(s.id)?.lastPromptAt;
        if (promptAt != null) s.lastPromptAt = Math.max(s.lastPromptAt ?? 0, promptAt);
        const observed = state.streams.get(s.id)?.lastResponseAt;
        if (observed != null) s.lastResponseAt = Math.max(s.lastResponseAt ?? 0, observed);
        const context = state.streams.get(s.id)?.contextUsage;
        if (context) s.contextUsage = context;
      }
      bootReplay.replay();
      if (state.sessionId && !selected && !deletedSessions.has(state.sessionId) && selectedId === state.sessionId && selectedMissing) {
        tilePages.delete(state.sessionId);
        removeDeletedSessions([state.sessionId]);
      } else if (state.sessionId && !selected && !deletedSessions.has(state.sessionId) && (reconciledIds.has(state.sessionId) || (reconcileStreams && selectedId === state.sessionId && detailResult.status === 'rejected'))) {
        const vanishedId = state.sessionId;
        subagents.forget(vanishedId); tilePages.delete(vanishedId); sendFirst.delete(vanishedId);
        ++state.generation;
        closeMenus(); subagents.close(false); architectView?.close();
        clearOpenSession(); state.messages = []; state.messagesLoading = false; state.messagesError = '';
        state.attachments = []; state.hasOlder = false; state.boardPanel = false;
        restoreThreadPanel(); renderInspector();
        render(); run(refreshInspector());
      } else {
        if (reconciledIds.has(state.sessionId)) { renderTranscript(); renderComposer(); }
        if (state.streams.size > 1 || streamNavigationTimer || typingQuietWait()) scheduleStreamNavigation();
        else renderNavigation();
        renderHeader();
      }
      refreshModelLabels(); syncCloudStrip();
      if (visibleBtwSession && !btwSideTask()) renderInspector();
      return;
    }
  } catch (error) {
    if (reconcileStreams && !reconciled) reconcileNextSessionsLoad = true;
    throw error;
  }
}
function removeDeletedSessions(ids: string[]): void {
  voiceDictation.discardThreads(ids);
  committedDrafts.forget(ids);
  terminalPanel.forget(ids);
  const removed = new Set(ids);
  for (const id of removed) {
    provisionalTasks.delete(id);
    deletedSessions.add(id); writeLink(localStorage, id, null);
    queueHoldServerSeq.delete(id);
    setQueueHold(id); passedLimitResets.delete(id);
    cancelSession(id); pendingTeamEnds.delete(id);
    const live = state.streams.get(id); if (live) clearAgentInputs(live);
    setLiveStream(id); streamEventVersion.delete(id); responseHandoff.release(id); teams.delete(id);
    runEndings.delete(id); sendFirst.delete(id);
    state.drafts.delete(id); state.browserAttachments.delete(id); state.moodboardAttachments.delete(id);
    attachments.clear(id); pendingDrafts.parkedDraftFiles.delete(id); pendingPromptActivity.delete(id);
    btwPanel.forgetUnlinkedDraft(id);
    subagents.forget(id);
    threadPanels.delete(id); fileTabs.forget(id); pullView.forget(id);
    botMessages.delete(id); botSwitches.delete(id);
  }
  state.sessions = state.sessions.filter(task => !removed.has(task.id));
  ++sessionsReload;
  if (fullTaskDescription && removed.has(fullTaskDescription.id)) fullTaskDescription = undefined;
  if (boardDescriptionError && removed.has(boardDescriptionError.id)) boardDescriptionError = undefined;
  if (removed.has(state.sessionId)) {
    // The open thread's live-card bookkeeping (keyed by turn and tool, not thread) and its sent images go with it.
    for (const imageId of sentImageCache.messageImageIds(state.messages)) sentImages.delete(imageId);
    wakeOpenTraces.clear(); mirroredRows.clear();
    design.leaveFullView();
    ++state.generation;
    closeMenus(); subagents.close(false); architectView?.close();
    clearOpenSession(); state.messages = []; state.messagesLoading = false; state.messagesError = '';
    state.attachments = []; state.hasOlder = false; state.boardPanel = false;
    restoreThreadPanel(); renderInspector();
    render(); run(refreshInspector());
  } else {
    if (visibleBtwSession && removed.has(visibleBtwSession)) renderInspector();
    renderNavigation(); renderHeader();
  }
}
/** Sets a project's in-app display name (empty clears it); the folder name and path stay put. */
async function renameProject(id: string, name: string): Promise<Project> {
  const renamed = await call<Project>('rename_project', { projectId: id, name });
  state.projects = state.projects.map(project => project.id === id ? renamed : project);
  renderNavigation(); renderHeader();
  return renamed;
}
async function removeProject(id: string): Promise<void> {
  await call('remove_project', { projectId: id });
  // The listed threads the removal deleted (at most 500, no worker threads); drafts of the rest go
  // at the next launch (`dropDeletedDrafts`).
  removeDeletedSessions(state.sessions.filter(s => s.projectId === id).map(s => s.id));
  // Its unsent New task text goes with it.
  const retry = pendingDrafts.retryDraftForProject(id);
  if (retry) {
    pendingDrafts.retryDrafts.delete(retry.id);
    clearDraftAttachments(retry.id);
  }
  state.drafts.delete(NEW_TASK_DRAFT + id);
  state.projects = await call<Project[]>('list_projects');
  if (state.projectFilter === id) setProjectFilter('');
  if (state.projectId === id) activateProject(userProjects()[0]?.id ?? '');
  renderNavigation(); renderHeader();
}

function addProject(path: string, form: HTMLFormElement): Promise<void> {
  return takeTurn(async request => {
    const target = openingProjectForTask;
    const added = await call<Project>('add_project', { path });
    state.projects = await call<Project[]>('list_projects');
    const current = () => target?.id === state.sessionId && target.generation === state.generation && newTaskView();
    if (request !== overlayOpenRequest) {
      if (form.isConnected) closeModal();
      renderNavigation();
      await openOrHold(request, async () => {
        if (!target) await showAddedProject(added, request);
        else if (current()) await changeTaskProject(added.id, request);
      });
      return;
    }
    if (!target) { await showAddedProject(added, request, true); return; }
    if (target !== openingProjectForTask) { renderNavigation(); return; }
    if (current()) {
      await changeTaskProject(added.id, request);
      if (target === openingProjectForTask) { closeModal(); promptField()?.focus(); }
    } else { closeModal(); renderNavigation(); }
    notify(`Opened ${projectTitle(added)}`);
  });
}
async function showAddedProject(added: Project, request: number, fromDialog = false): Promise<void> {
  markOpened(request);
  if (state.sharedChannelId) closeSharedChannel();
  design.leaveFullView(); leaveDraft(''); saveThreadPanel();
  const generation = ++state.generation; activateProject(added.id, false); setProjectFilter(added.id); clearOpenSession(); restoreThreadPanel(); renderInspector(); state.messages = []; state.attachments = []; state.hasOlder = false;
  if (fromDialog) closeModal();
  render(); if (generation !== state.generation) return; await refreshInspector();
  notify(`Opened ${projectTitle(added)}`);
}
/** Repoints a project at `path` (its folder was renamed or moved), keeping its tasks and history attached. */
async function relinkProject(p: Project, path: string): Promise<Project> {
  const updated = await call<Project>('relink_project', { projectId: p.id, path });
  state.projects = await call<Project[]>('list_projects');
  retagDesignOwners();
  design.refresh();
  refreshBoardEmbeds(undefined, p.id);
  void design.syncThreadTab();
  renderNavigation(); renderHeader();
  refreshFileLinks(workspaceContext());
  await refreshInspector();
  return updated;
}
/** Picks a folder and repoints `p` at it; null when the folder picker is cancelled. */
async function repointProject(p: Project, prompt: string): Promise<Project | null> {
  const path = await chooseFolder(prompt);
  if (!path) return null;
  const updated = await relinkProject(p, path);
  notify(`Relinked ${updated.name}`);
  return updated;
}
/** A project folder renamed or moved outside PandaCode: pick its new location and repoint the project. */
async function locateProjectFolder(): Promise<void> {
  const p = project();
  if (!p || isChatProject(p)) return;
  try { await repointProject(p, `Locate the moved "${p.name}" folder`); } catch (error) { report(error); }
}
/** Settings → General → Projects and the project picker: repoint a project at a folder picked on disk. Null when cancelled. */
async function changeProjectFolder(id: string): Promise<Project | null> {
  const p = state.projects.find(project => project.id === id);
  return p && !isChatProject(p) ? repointProject(p, `Choose the folder for "${projectTitle(p)}"`) : null;
}
async function addWorkspaceFolder(id: string): Promise<Project | null> {
  const p = state.projects.find(item => item.id === id);
  if (!p || isChatProject(p)) return null;
  const picked = await chooseFolder(`Add folder to "${projectTitle(p)}" workspace`);
  if (!picked) return null;
  const validation = await call<WorkspaceFolderValidation>('validate_workspace_folder', { projectId: id, path: picked, attended: true });
  if (validation.duplicate) { notify('That folder is already in this workspace.'); return p; }
  const updated = await call<Project>('add_workspace_folder', { projectId: id, path: validation.path });
  state.projects = await call<Project[]>('list_projects');
  state.openRootFolders.add(p.path);
  state.openRootFolders.add(validation.path);
  renderNavigation(); renderHeader();
  if (state.projectId === id) await refreshInspector();
  notify(`Added ${validation.alias} to ${projectTitle(updated)}`);
  return updated;
}
async function removeWorkspaceFolder(id: string, folderPath: string): Promise<Project> {
  const updated = await call<Project>('remove_workspace_folder', { projectId: id, path: folderPath });
  state.projects = await call<Project[]>('list_projects');
  const removedKey = workspaceRootKey(folderPath);
  state.openRootFolders.delete(folderPath);
  state.rootFiles.delete(folderPath);
  for (const key of [...state.openFolders]) {
    const { root } = splitFolderKey(key);
    if (root && workspaceRootKey(root) === removedKey) state.openFolders.delete(key);
  }
  for (const key of [...state.folderFiles.keys()]) {
    const { root } = splitFolderKey(key);
    if (root && workspaceRootKey(root) === removedKey) state.folderFiles.delete(key);
  }
  if (state.selectedRepoRoot && workspaceRootKey(state.selectedRepoRoot) === removedKey) state.selectedRepoRoot = updated.path;
  renderNavigation(); renderHeader();
  if (state.projectId === id) await refreshInspector();
  notify('Removed folder from workspace');
  return updated;
}
async function reorderWorkspaceFolders(id: string, paths: string[]): Promise<Project> {
  const updated = await call<Project>('reorder_workspace_folders', { projectId: id, paths });
  state.projects = await call<Project[]>('list_projects');
  renderNavigation(); renderHeader();
  if (state.projectId === id) await refreshInspector();
  return updated;
}
const SLASH_INSTRUCTIONS: Record<string, string> = {
  init: 'Inspect this repository and create or update AGENTS.md with concise, accurate project instructions: setup, development commands, tests, architecture, and conventions. Preserve existing useful guidance.',
  recap: 'Summarize this conversation concisely: objective, changes, important decisions, validation, and remaining work.',
};
function slashInstruction(action: string, argumentsText: string): string { return SLASH_INSTRUCTIONS[action] + (argumentsText ? '\n' + argumentsText : ''); }
/** App slash commands that act only on the task they are given, so the By the way panel can run them for its side thread. */
const SIDE_SAFE_SLASH = new Set(['usage', 'hooks', 'preferences', 'imports', 'conversations', 'plugins', 'jobs', 'export', 'fast', 'settings', 'theme']);
/** Commands that act on this app alone, never on the agent, so Enter runs them even while a run is active.
 *  `/status` is the one a reader wants mid-run: it names the context tokens the harness last reported. */
const RUN_SAFE_SLASH = new Set([...SIDE_SAFE_SLASH, 'status']);
/** Runs an app slash command typed in the By the way panel on its side thread. Returns text to send to the side
 *  agent instead (commands that become a prompt), true when handled, false when `text` is not an app command;
 *  commands that would act on the open thread are refused with a notice. */
async function btwSlash(side: Session, text: string, toolbar: HTMLElement | null, ownsPanel: () => boolean): Promise<boolean | string> {
  if (!isSlashDraft(text)) return false;
  const resolved = await call<{ action: string | null; arguments: string }>('resolve_slash_command', { attended: true, sessionId: side.id, text });
  if (!ownsPanel()) return false;
  const action = resolved.action, args = resolved.arguments;
  if (!action || action === 'btw') return false;
  if (action === 'init' || action === 'recap') return slashInstruction(action, args);
  if (action === 'model' || action === 'permissions') {
    const trigger = toolbar?.querySelector<HTMLElement>(action === 'model' ? '.model-picker' : '.mode-picker');
    if (trigger) await (action === 'model' ? showModel(trigger, side) : showMode(trigger, side));
    return true;
  }
  if (action === 'rename' && args) { await call('update_session', { attended: true, sessionId: side.id, title: args }); side.title = args; renderNavigation(); btwPanel.refresh(); return true; }
  if (SIDE_SAFE_SLASH.has(action) || (action === 'plan' && (!args || ['on', 'off'].includes(args)))) { await performSlashAction(action, args, side); return true; }
  notify(`Open the side thread as a full thread to use ${text.split(/\s/)[0]}.`);
  return true;
}
/** The context line in `/status`: what the harness last reported, kept current while the dialog stays open. */
function contextDetail(task: Session): string {
  return contextSummary(task.contextUsage)?.detail ?? 'This harness has not reported context usage yet.';
}
/** A Task status dialog open during a run takes each new reading instead of the one it opened with. */
function updateStatusContext(task: Session): void {
  const line = document.querySelector<HTMLElement>(`#dialog[open] [data-status-usage="${CSS.escape(task.id)}"]`);
  if (!line) return;
  const detail = contextDetail(task);
  if (line.textContent !== detail) line.textContent = detail;
}

/** The composer's context ring: a 16px SVG meter of the reported window, the exact numbers in the shared tip on hover and
 *  keyboard focus, and the sr-only status line that announces each new reading. Nothing animates: a reading repaints it. */
function contextRing(task: Session): { summary: ReturnType<typeof contextSummary>; label: string; tone: string | null; offset: string } {
  const summary = contextSummary(task.contextUsage), { ratio, tone } = contextFill(task.contextUsage);
  return { summary, label: summary ? `Context usage: ${summary.label}` : '', tone, offset: String(Math.round((1 - (ratio ?? 0)) * 1000) / 10) };
}
function contextReadoutHtml(task: Session): string {
  const { summary, label, tone, offset } = contextRing(task);
  const ring = `<span class="context-ring" role="img" tabindex="0" aria-label="${escape(label)}"${summary ? ` data-tip="${escape(summary.detail)}"` : ' hidden'}${tone ? ` data-state-tone="${tone}"` : ''}><svg viewBox="0 0 16 16" aria-hidden="true"><circle class="context-ring-track" cx="8" cy="8" r="6"/><circle class="context-ring-fill" cx="8" cy="8" r="6" pathLength="100" stroke-dasharray="100" stroke-dashoffset="${offset}" transform="rotate(-90 8 8)"/></svg></span>`;
  return `<span id="composer-context-usage"${summary ? ' data-reported' : ''}>${ring}<span class="sr-only" role="status">${escape(summary?.detail ?? '')}</span></span>`;
}

/** Paint the live reading without rebuilding the composer, its open menus or the draft (a focused ring stays focused). */
function updateContextReadout(task: Session): void {
  if (task.id !== state.sessionId) return;
  const counter = document.getElementById('composer-context-usage');
  if (!counter) return;
  const { summary, label, tone, offset } = contextRing(task);
  const ring = counter.querySelector<HTMLElement>('.context-ring')!, status = counter.querySelector<HTMLElement>('[role="status"]')!;
  counter.toggleAttribute('data-reported', Boolean(summary));
  ring.hidden = !summary;
  if (ring.getAttribute('aria-label') !== label) ring.setAttribute('aria-label', label);
  if (summary) ring.dataset.tip = summary.detail; else delete ring.dataset.tip;
  if (tone) ring.dataset.stateTone = tone; else delete ring.dataset.stateTone;
  ring.querySelector('.context-ring-fill')!.setAttribute('stroke-dashoffset', offset);
  if (status.textContent !== (summary?.detail ?? '')) status.textContent = summary?.detail ?? '';
}
async function performSlashAction(action: string, argumentsText: string, task: Session, opening?: number): Promise<void> {
  if (action.startsWith('console:')) { await openHarnessConsole(task, `/${action.slice(8)}${argumentsText ? ' ' + argumentsText : ''}`); return; }
  switch (action) {
    case 'console': await openHarnessConsole(task, argumentsText || undefined); break;
    case 'goal':
      if (['pause', 'resume', 'clear'].includes(argumentsText)) await updateGoal(task, { action: argumentsText as 'pause' | 'resume' | 'clear' });
      else openGoal(task, argumentsText && argumentsText !== 'edit' ? argumentsText : undefined);
      break;
    case 'usage': case 'hooks': case 'preferences': case 'imports': case 'conversations': case 'plugins': case 'jobs': openCommandPanel(task, action, argumentsText); break;
    case 'fork': {
      const fork = await takeTurn(async request => {
        const created = await call<Session>('fork_codex_task', { attended: true, sessionId: task.id }); upsertSession(created);
        if (!await openOrHold(request, () => selectSession(created.id, true, undefined, 'pick'))) renderNavigation();
        return created;
      }, opening);
      if (argumentsText) await instruction(fork, argumentsText); break;
    }
    case 'archive': {
      if (task.id === state.sessionId) design.discardPendingWrites();
      await call('archive_codex_task', { attended: true, sessionId: task.id });
      task.archived = true; design.syncReadOnly(); render(); break;
    }
    case 'delete': await openHarnessConsole(task, '/delete'); break;
    case 'export': await exportTask(task, argumentsText || undefined); break;
    case 'worktree': if (!isPendingDraft(task.id)) worktrees.openDialog(newTaskView() ? 'attach' : 'new', argumentsText); break;
    case 'agents': showCommands(); break;
    case 'subagents': { const trigger = document.querySelector<HTMLButtonElement>('#agents-toggle:not([hidden])'); if (trigger) trigger.click(); else modal('Subagents', '<p class="dialog-description">No subagents have been reported for this task yet.</p>'); break; }
    case 'mention':
      if (argumentsText) { await projectFileText(task, argumentsText); if (task.id === state.sessionId) attachFile(argumentsText); }
      else { inspectorSuppressed = false; state.inspector = chooseInspector(true); state.inspectorTab = 'files'; renderInspector(); }
      break;
    case 'cd': {
      if (!argumentsText) { showOpenProject(); break; }
      await takeTurn(async request => {
        const added = await call<Project>('add_project', { path: argumentsText });
        if (!state.projects.some(p => p.id === added.id)) state.projects.push(added);
        if (!await openOrHold(request, () => createTask(added.id, request))) renderNavigation();
      }, opening);
      break;
    }
    case 'plan': case 'fast': {
      if (action === 'fast' && argumentsText && !['on', 'off'].includes(argumentsText)) throw new Error('Use /fast, /fast on, or /fast off.');
      const settings = task.codexSettings;
      const current = action === 'plan' ? settings?.collaborationMode?.mode === 'plan' : Boolean(settings?.serviceTier);
      const enabled = argumentsText === 'off' ? false : argumentsText === 'on' || (action === 'plan' && Boolean(argumentsText)) ? true : !current;
      const planText = action === 'plan' && !['on', 'off'].includes(argumentsText) ? argumentsText : '';
      if (planText) planningTasks.add(task.id);
      try { Object.assign(task, await call<Session>('set_task_preference', { sessionId: task.id, request: { action, enabled } })); }
      finally { planningTasks.delete(task.id); }
      notify(`${action === 'plan' ? 'Plan mode' : 'Fast service tier'} ${enabled ? 'enabled' : 'disabled'}`);
      if (planText) await instruction(task, planText);
      break;
    }
    case 'init': case 'recap': await instruction(task, slashInstruction(action, argumentsText)); break;
    case 'new': await takeTurn(request => openOrHold(request, () => createTask(undefined, request)), opening); break;
    case 'model': await showModel($('#model-picker-trigger')); break;
    case 'permissions': await showMode($('#mode-picker-trigger')); break;
    case 'settings': await showSettings(); break;
    case 'theme': toggleTheme(); break;
    case 'help': case 'skills': {
      const prompt = promptField();
      if (prompt) { prompt.value = '/'; prompt.focus(); prompt.setSelectionRange(1, 1); prompt.dispatchEvent(new Event('input', { bubbles: true })); }
      break;
    }
    case 'diff': inspectorSuppressed = false; state.inspector = chooseInspector(true); state.inspectorTab = 'changes'; state.selectedFile = ''; renderInspector(); await refreshInspector(); break;
    case 'status': modal('Task status', `<p class="dialog-description">${escape(provider(task.provider)?.name ?? task.provider)} · ${escape(modelLabel(task))}</p><p>${escape(approvalMode(task.provider, task.mode).label)} approvals</p><p data-status-usage="${escape(task.id)}">${escape(contextDetail(task))}</p><p class="muted">${escape(workspacePath())}</p>`); break;
    case 'integrations': {
      if (task.provider !== 'codex') { modal('Integrations', '<p class="dialog-description">Use the harness’s advertised MCP commands. Refresh the slash-command menu to sync the current list.</p>'); break; }
      if (state.sessionId === task.id) await showAgentIntegrations(workspaceContext(task));
      break;
    }
    case 'resume': showCommands(); break;
    case 'rename':
      if (!argumentsText) showRename();
      else { await call('update_session', { attended: true, sessionId: task.id, title: argumentsText }); task.title = argumentsText; renderNavigation(); renderHeader(); }
      break;
    case 'copy': {
      const answer = [...state.messages].reverse().find(message => message.role === 'assistant' && message.content.trim());
      if (!answer) throw new Error('There is no agent response to copy yet.');
      await copyToClipboard(answer.content); notify('Response copied'); break;
    }
    case 'btw': { const refusal = btwRefusal(task); if (refusal) throw new Error(refusal); openBtw(); if (argumentsText) await sendBtw(argumentsText); else btwPanel.focus(); break; }
    case 'pwd': modal('Working directory', `<p class="dialog-description">${escape(workspacePath())}</p>`); break;
    default: throw new Error('This command is not available in PandaCode yet.');
  }
}

const runEndings = new Map<string, 'failed' | 'stopped' | 'limited'>();
/** A finished or failed notice for a lead whose team still ran: it fires when the team settles. */
const pendingTeamEnds = new Map<string, { kind: 'done' | 'failed'; title: string }>();
/** Entries picked with Send now: delivered before the rest, even past a hold. While the run they
 * stopped is ending, `stopping` keeps the hold from before, so the stop does not pause the others. */
const sendFirst = new Map<string, { id: string; stopping?: boolean; hold?: HoldReason }>();
// Queue state, steering and delivery (src/message-queue-ops.ts).
const queueOps = createQueueOps({
  state, deletedSessions, teams, runEndings, sendFirst, finishingStreams, pendingPromptActivity, attachments,
  btw: () => btwPanel,
  isBotProject: id => botProjects.has(id),
  ensureBotProjects, run, report, notify: text => notify(text), notifyError, render, renderComposer, renderTranscript, renderNavigation,
  sentPrompt, dropMirrorPrompt, restoreComposer, remoteRefusal, actionTask, isRunning: id => isRunning(id), threadLoading, configuringSession,
  resetPrewarm, nextTransientId: () => transientId--, stream, deleteStream: setLiveStream, projectFileText, btwMainOf, btwContext,
  noteQueueHold: id => { queueHoldVersion.set(id, ++queueClock); },
});
const { steeringQueued, notSteered, queueOf, setQueue, mutateQueue, addQueueEntry, refreshChangedQueue, setQueueHold, steers, steer, steerEvent, steerOrQueue, refreshComposer, queueAction, dispatchQueue, deliverQueued } = queueOps;
type SendOrigin = import('./message-queue-ops').SendOrigin;
// Snapshot requests and live events share an order, even when their replies arrive out of order.
let queueClock = 0;
const queueListVersion = new Map<string, number>();
const queueHoldVersion = new Map<string, number>();
const queueHoldServerSeq = new Map<string, number>();
let lastQueueHoldSnapshot = 0;
/** Applies a full or single-task snapshot and returns the nonempty queues it loaded. */
async function refreshQueueList(sessionId?: string): Promise<string[]> {
  const listSnap = ++queueClock;
  const entries = await call<QueuedMessage[]>('queue_list', sessionId ? { sessionId } : undefined);
  const lists = new Map<string, QueuedMessage[]>();
  for (const entry of entries) {
    const list = lists.get(entry.sessionId);
    if (list) list.push(entry); else lists.set(entry.sessionId, [entry]);
  }
  const ids = sessionId ? [sessionId] : new Set([...state.queues.keys(), ...queueListVersion.keys(), ...lists.keys()]);
  const loaded: string[] = [];
  for (const id of ids) {
    if (deletedSessions.has(id) || (queueListVersion.get(id) ?? 0) >= listSnap) continue;
    queueListVersion.set(id, listSnap);
    const list = lists.get(id) ?? [];
    setQueue(id, list);
    if (list.length) loaded.push(id);
  }
  return loaded;
}
async function refreshQueueHolds(): Promise<void> {
  const holdSnap = ++queueClock;
  const holds = await call<Record<string, string>>('queue_holds');
  // A newer full snapshot also covers holds absent from both its reply and the local map.
  if (holdSnap < lastQueueHoldSnapshot) return;
  lastQueueHoldSnapshot = holdSnap;
  for (const id of new Set([...Object.keys(holds), ...state.queueHolds.keys()])) {
    if (deletedSessions.has(id) || (queueHoldVersion.get(id) ?? 0) >= holdSnap) continue;
    queueHoldVersion.set(id, holdSnap);
    if (Object.hasOwn(holds, id)) state.queueHolds.set(id, asHoldReason(holds[id]));
    else state.queueHolds.delete(id);
    btwPanel.event(id, 'queue');
  }
}
function asHoldReason(value: unknown): HoldReason {
  switch (value) {
    case 'failed': case 'limited': case 'restart': case 'reset': return value;
    default: return 'stopped';
  }
}
function steerStateHtml(m: Message): string {
  const steer = [...steers.values()].find(item => item.messageId === m.id && item.status !== 'delivered');
  if (!steer) return '';
  if (steer.status === 'failed') return `<div class="steer-state failed">${icon('alert')}<span>Not taken by the agent · moved to the queue</span></div>`;
  return `<div class="steer-state" role="status"><span class="support-spinner" aria-hidden="true"></span><span>${steer.mode === 'next-turn' ? 'Sends when this turn ends' : 'Steering…'}</span></div>`;
}
const saveQueueEdit = (s = session()): Promise<void> => queueOps.saveQueueEdit(s);
async function botMessageFromComposer(s: Session, bot: import('./bots').Bot, text: string, promptItems: ReturnType<typeof attachments.list>, paths: string[], browserItems: BrowserAttachment[], moodboardItems: { id: string; projectId: string; name: string }[], forceQueue = false): Promise<void> {
  const contexts = await Promise.all(paths.map(path => fileContext(s, path)));
  const imageIds = [...browserItems.filter(item => item.kind === 'screenshot').map(item => item.id), ...attachments.imageIds(promptItems)];
  const content = text + contexts.join('') + browserContextText(browserItems) + attachments.contextFor(promptItems) + await github.contextFor(s.projectId, s.id, text) + await tokenSaver.contextFor(s.id)
    || (imageIds.length || moodboardItems.length ? 'Please review the attached material.' : '');
  await call('bot_message', { botId: bot.id, text: content, imageIds, moodboardIds: moodboardItems.map(item => item.id), forceQueue });
}
/** Queues the composer's message to send when the agent finishes. */
function enqueueFromComposer(): Promise<void> { return submitRunningDraft('queue'); }
/** Enter while a run is active: queue the draft for the next turn, except a command that only acts on this
 *  app. Sending `/status` to the agent would spend a turn and never show the usage the user asked for. */
function queueOrRunLocalCommand(): Promise<void> { return submitRunningDraft('command'); }
async function submitRunningDraft(mode: 'command' | 'queue' | 'steer'): Promise<void> {
  if (!voiceDictation.prepareSubmit()) return;
  const s = session(); if (!s) return;
  const generation = state.generation, intent = sendIntent(s.id, true);
  const previous = draftWaitingSends.get(s.id);
  const waiting: DraftSendWait = { sessionId: s.id, intent, ...inheritedFallbacks(previous) };
  draftWaitingSends.set(s.id, waiting);
  try {
    const imports = intent.imports && await intent.imports;
    if (imports?.ok === false || draftWaitingSends.get(s.id) !== waiting || state.generation !== generation) return;
    const promptItems = imports ? [...imports.expected] : intent.promptItems;
    const held = takeDraftFallbacks(waiting, { ...intent, promptItems }), text = held.draft.trim();
    const unchanged = () => draftWaitingSends.get(s.id) === waiting && state.generation === generation && intentHolds(held, true);
    if (!unchanged() || btwFromComposer(promptItems)) return;
    if (mode === 'command' && isSlashDraft(text)) {
      const resolved = await call<{ action: string | null; arguments: string }>('resolve_slash_command', { attended: true, sessionId: s.id, text }).catch(() => null);
      if (!unchanged()) return;
      if (resolved?.action && RUN_SAFE_SLASH.has(resolved.action)) {
        const finishSubmit = voiceDictation.beginSubmit(s.id); if (!finishSubmit) return;
        const submissionId = clearComposerDraft(s); resizePrompt();
        try { await performSlashAction(resolved.action, resolved.arguments, s); }
        catch (error) { restoreComposerDraft(s, held.draft, submissionId); throw error; }
        finally { finishSubmit(); }
        return;
      }
    }
    if (remoteOffline(s)) { renderComposer(); return; }
    const submitted = mode === 'steer' ? steerDraft(s, text, promptItems) : enqueueDraft(s, text, promptItems);
    // Queue/steer consume their captured draft before their first await. Later fallbacks can now land in the next draft.
    // `/wake` clears the composer only after it loads, so its names wait for the `finally` (as the local slash commands
    // above do) and land in the cleared composer.
    if (!isWake(text)) finishDraftWait(waiting);
    await submitted;
  } finally { finishDraftWait(waiting); }
}
async function enqueueDraft(s: Session, text: string, promptItems: ReturnType<typeof attachments.list>, forceQueue = false): Promise<void> {
  if (isWake(text)) { await wakeFromComposer(s, text); return; }
  const paths = [...state.attachments];
  const bot = sidebarBots.find(item => item.desktopSession === s.id);
  if (bot) {
    const browserItems = [...(state.browserAttachments.get(s.id) ?? [])];
    const moodboardItems = (state.moodboardAttachments.get(s.id) ?? []).filter(item => item.projectId === s.projectId);
    if (!text && !paths.length && !browserItems.length && !moodboardItems.length && !promptItems.length) return;
    const finishSubmit = voiceDictation.beginSubmit(s.id); if (!finishSubmit) return;
    const submissionId = clearComposerDraft(s); attachments.consume(s.id, promptItems); state.attachments = [];
    state.browserAttachments.delete(s.id);
    const sentBoards = new Set(moodboardItems.map(item => item.id));
    state.moodboardAttachments.set(s.id, (state.moodboardAttachments.get(s.id) ?? []).filter(item => !sentBoards.has(item.id)));
    renderComposer(); promptField()?.focus();
    try {
      await botMessageFromComposer(s, bot, text, promptItems, paths, browserItems, moodboardItems, forceQueue);
      // The gateway may have queued it; show the row now rather than on the next queue event.
      await refreshChangedQueue(s.id).catch(() => undefined);
    } catch (error) {
      restoreComposer(s, text, promptItems, paths, submissionId);
      if (browserItems.length) state.browserAttachments.set(s.id, browserItems);
      if (moodboardItems.length) state.moodboardAttachments.set(s.id, [...moodboardItems, ...(state.moodboardAttachments.get(s.id) ?? [])]);
      throw error;
    } finally { if (s.id === state.sessionId) renderComposer(); finishSubmit(); }
    return;
  }
  const items: QueuedMessage['attachments'] = [...promptItems, ...paths.map(path => ({ kind: 'path' as const, path }))];
  if (!text && !items.length) return;
  clearComposerNote(s);
  // Clear at once so the next message can be typed while this one is saved.
  const finishSubmit = voiceDictation.beginSubmit(s.id); if (!finishSubmit) return;
  const submissionId = clearComposerDraft(s); attachments.consume(s.id, promptItems); state.attachments = [];
  renderComposer(); promptField()?.focus();
  try {
    await addQueueEntry(s.id, text, items);
    if (!isRunning(s.id) && !finishingStreams.has(s.id)) run(dispatchQueue(s.id));
  } catch (error) {
    restoreComposer(s, text, promptItems, paths, submissionId);
    throw error;
  } finally { if (s.id === state.sessionId) renderComposer(); finishSubmit(); }
}
/** A committed send owns this draft; later typing belongs to the next message. The field keeps its height until the
 * send's own render (before stickTranscript) rebuilds it: shrinking it here grows the transcript early and leaves it
 * unpinned (ui.spec "streaming keeps the transcript at the bottom after sending"). */
function clearComposerDraft(s: Session, expected?: string): number {
  const prompt = promptField();
  const shown = prompt?.dataset.sessionId === s.id;
  const current = shown ? prompt.value : state.drafts.get(s.id) ?? '';
  if (expected !== undefined && current !== expected) return committedDrafts.note(s.id, expected);
  const submissionId = committedDrafts.note(s.id, current);
  if (shown) { resetPrewarm(); prompt.value = ''; caretPark.schedule(); }
  state.drafts.delete(s.id);
  return submissionId;
}
/** Settings' Clear saved drafts: every stored draft goes; text in an open composer (the thread's,
 * a shared channel's) stays on screen and in memory, unstored until its next change. */
function clearSavedDrafts(): void {
  const prompt = promptField();
  const shown = new Set<string>();
  if (prompt?.dataset.sessionId && prompt.value) shown.add(prompt.dataset.sessionId);
  if (state.sharedChannelId && document.querySelector<HTMLTextAreaElement>('#shared-channel-prompt')?.value) shown.add(channelDraftKey(state.sharedChannelId));
  state.drafts.clearStored(id => shown.has(id));
  notify('Saved drafts cleared.');
}
/** Rejected sends come back before newer draft text, in submission order (response-handoff.ts). */
const committedDrafts = createDraftRestoreLedger();
/** Restores a rejected message before newer draft text (after earlier rejected ones) without losing its selection. */
function restoreComposerDraft(s: Session, text: string, submissionId?: number): void {
  if (btwPanel.restorePanelDraft(s.id, current => committedDrafts.restore(s.id, text, current, submissionId))) return;
  const prompt = promptField();
  const shown = prompt?.dataset.sessionId === s.id;
  const current = shown ? prompt.value : state.drafts.get(s.id) ?? '';
  const restored = committedDrafts.restore(s.id, text, current, submissionId);
  state.drafts.set(s.id, restored.text);
  if (shown) { applyRestoredDraft(prompt, current, restored.text, restored.at); resizePrompt(); }
}
/** Restores an unsent message and its attachments alongside any newer draft. */
function restoreComposer(s: Session, text: string, promptItems: ReturnType<typeof attachments.list>, paths: string[], submissionId?: number): void {
  restoreComposerDraft(s, text, submissionId);
  if (promptItems.length) attachments.restore(s.id, promptItems);
  if (paths.length) {
    const current = s.id === state.sessionId;
    const existing = current ? state.attachments : pendingDrafts.parkedDraftFiles.get(s.id) ?? [];
    const restored = [...new Set([...paths, ...existing])];
    if (current) state.attachments = restored;
    else pendingDrafts.parkedDraftFiles.set(s.id, restored);
  }
}
/** Sends the composer's text into the running turn; anything that cannot steer is queued instead. */
function steerFromComposer(): Promise<void> { return submitRunningDraft('steer'); }
async function steerDraft(s: Session, text: string, promptItems: ReturnType<typeof attachments.list>): Promise<void> {
  const hasAttachments = hasQueueAttachments(promptItems);
  const bot = sidebarBots.find(item => item.desktopSession === s.id);
  if (bot?.whileWorking === 'steer') return enqueueDraft(s, text, promptItems, true);
  if (bot && (hasAttachments || (state.browserAttachments.get(s.id) ?? []).length || (state.moodboardAttachments.get(s.id) ?? []).length)) {
    notify('Attachments travel with queued messages, so this one was queued.');
    return enqueueDraft(s, text, promptItems);
  }
  if (hasAttachments || (text && teams.get(s.id))) {
    notify(hasAttachments ? 'Attachments travel with queued messages, so this one was queued.' : 'A team takes messages between runs, so this one was queued.');
    return enqueueDraft(s, text, promptItems);
  }
  if (!text) { document.querySelector<HTMLTextAreaElement>('#prompt')?.focus(); return; }
  if (!isRunning(s.id)) return enqueueDraft(s, text, promptItems);
  const finishSubmit = voiceDictation.beginSubmit(s.id); if (!finishSubmit) return;
  const draft = document.querySelector<HTMLTextAreaElement>('#prompt')?.value ?? text;
  clearComposerNote(s); const submissionId = clearComposerDraft(s); renderComposer();
  try { await steerOrQueue(s, text, draft, submissionId); } finally { finishSubmit(); }
}
/** Runs the optional turn-end project check (Settings → Agents) for a clean finish, queueing one repair on failure. */
async function maybeTurnChecks(id: string): Promise<void> {
  await ensureBotProjects();
  const current = () => taskOf(id);
  const task = current();
  await turnChecksAfterRun(id, {
    call,
    task,
    isTeam: teams.has(id),
    isBot: botProjects.has(task?.projectId ?? ''),
    isRunning: () => isRunning(id),
    queued: () => queueOf(id).length,
    mode: () => current()?.codexSettings?.collaborationMode?.mode === 'plan' ? 'plan' : current()?.mode,
    onQueued: queued => { void run(dispatchQueue(queued)); },
    onError: error => console.warn('Project checks failed to run', error),
  });
}
let limitTimer = 0;
const passedLimitResets = new Map<string, { limitedAt: number; limitedUntil: number }>();
/** Re-checks each limit at its reset. Only tasks opted into resuming start a new turn by themselves. */
function scheduleLimitResumes(): void {
  window.clearTimeout(limitTimer);
  const now = Date.now();
  let next = Infinity, refresh = false;
  for (const task of state.sessions) {
    const { id, limitedAt, limitedUntil } = task;
    if (!limitedAt || !limitedUntil || task.archived || limitedUntil > now) {
      passedLimitResets.delete(id);
      if (limitedAt && limitedUntil && !task.archived) next = Math.min(next, limitedUntil);
      continue;
    }
    if (task.resumeAtReset) {
      if (!webMode && !finishingStreams.has(id)) run(continueAfterLimit(task, undefined, { followUp: true }));
      continue;
    }
    const previous = passedLimitResets.get(id);
    // A run can finish after its reset and install a new hold for the same limit.
    const limitedHold = state.queueHolds.get(id) === 'limited';
    if (!limitedHold && previous?.limitedAt === limitedAt && previous.limitedUntil === limitedUntil) continue;
    if (limitedHold && !webMode) setQueueHold(id, 'reset');
    passedLimitResets.set(id, { limitedAt, limitedUntil });
    if (id === state.sessionId) renderComposer();
    refresh = true;
  }
  if (refresh) renderNavigation();
  if (Number.isFinite(next)) limitTimer = window.setTimeout(scheduleLimitResumes, Math.min(next - now, 2147483647));
}
/** Recovery runs before queued follow-ups: continue the task, then the queue delivers when that run ends. */
/** The timer's automatic resume is a follow-up that takes the run's origin; a click on the banner is attended. */
async function continueAfterLimit(task: Session, text = 'Continue where you left off.', origin: SendOrigin): Promise<void> {
  if (teamHeld(task.id)) return clearLimit(task);
  // The run's saved page is still landing: a click on the banner waits for it rather than being lost.
  const finishing = finishingStreams.get(task.id);
  if (finishing && !finishing.error) { window.setTimeout(() => void continueAfterLimit(task, text, origin), 50); return; }
  if (task.archived || isRunning(task.id) || state.queueBusy.has(task.id) || finishing) return;
  const hold = state.queueHolds.get(task.id);
  if (hold === 'limited' || hold === 'reset') setQueueHold(task.id);
  task.resumeAtReset = false;
  state.queueBusy.add(task.id);
  try {
    const at = Date.now();
    await deliverQueued(task, { id: '', sessionId: task.id, position: 0, text, attachments: [], createdAt: at, updatedAt: at }, origin);
    task.limitedAt = null; task.limitedUntil = null;
  } catch (error) { notifyError(errorText(error)); }
  finally { state.queueBusy.delete(task.id); if (task.id === state.sessionId) renderComposer(); renderNavigation(); }
}
/** The harness's other named connections a limited task can continue on (issue #137). */
function limitAlternatives(s: Session): { id: string; name: string }[] {
  if (s.remoteDevice) return [];
  const current = namedConnections.tasks[s.id];
  return namedConnections.connections.filter(c => c.provider === s.provider && c.id !== current);
}
/** Moves the task to another connection and resends with its context: a harness session can't resume
 *  across config folders, so connection_assign starts a fresh one that context recovery fills in. */
async function continueOnConnection(task: Session, id: string): Promise<void> {
  const target = limitAlternatives(task).find(c => c.id === id);
  if (!target || (isRunning(task.id) && !teamHeld(task.id)) || state.queueBusy.has(task.id)) return;
  const from = taskConnection(task)?.name ?? `the default ${provider(task.provider)?.name ?? task.provider} setup`;
  onNamedConnections(await call('connection_assign', { sessionId: task.id, connectionId: id }));
  task.resumeId = null;
  await continueAfterLimit(task, `Continue where you left off. (Moved to the connection “${target.name}” because ${from} reached its usage limit.)`, { attended: true });
}
/** Drops a task's limit; a team held by it retries on the scheduler's next tick. */
async function clearLimit(task: Session): Promise<void> {
  await call('clear_usage_limit', { sessionId: task.id });
  task.limitedAt = null; task.limitedUntil = null; task.resumeAtReset = false;
  const team = teams.get(task.id);
  if (team?.leadFailure) onArchitect({ ...team, leadFailure: { ...team.leadFailure, heldUntil: null } });
  scheduleLimitResumes(); renderComposer(); renderNavigation();
}
async function limitAction(action: string, element: HTMLElement): Promise<void> {
  const s = session(); if (!s) return;
  if (action === 'limit-continue') return continueAfterLimit(s, undefined, { attended: true });
  if (action === 'limit-switch') return continueOnConnection(s, element.dataset.connection ?? '');
  if (action === 'limit-dismiss') return clearLimit(s);
  if (action === 'limit-resume-at-reset') {
    const enabled = (element as HTMLInputElement).checked;
    try { Object.assign(s, await call<Session>('set_resume_at_reset', { sessionId: s.id, enabled })); }
    finally { scheduleLimitResumes(); renderComposer(); }
  }
}
/** A project file's text as it is here. A task on another computer has no checkout here, so its
 * files are read from this computer's copy of the project, which the host cloned the same repo of. */
async function projectFileText(s: Session, raw: string): Promise<string> {
  const { path, root } = parseAttachedFile(s, raw);
  const rootArg = root ? { root } : {};
  if (!s.remoteDevice) return call<string>('read_file', { ...workspaceContext(s), ...rootArg, path });
  try { return await call<string>('read_file', { projectId: s.projectId, ...rootArg, path }); }
  catch { throw new Error(`${raw} can’t be read on this computer, so it can’t go to ${s.remoteDevice.name}. Remove it, or paste the part you need.`); }
}
async function fileContext(s: Session, raw: string): Promise<string> {
  const content = await projectFileText(s, raw);
  return `\n\nFile context: ${raw}\n\`\`\`\n${content.slice(0, 32768)}${content.length > 32768 ? '\n[Context truncated at 32 KiB]' : ''}\n\`\`\``;
}
/** `/wake` is handled here for every harness, so it works whether or not the CLI knows it. */
const WAKE_SLASH: SlashCommand = { id: 'pandacode:wake', name: '/wake', description: 'Wake this thread later', argumentHint: '[30m | 9:00 | tomorrow] [message]', kind: 'action', source: 'PandaCode' };
function withWake(catalog: { commands: SlashCommand[]; warnings: string[] }): { commands: SlashCommand[]; warnings: string[] } {
  return catalog.commands.some(command => command.name === '/wake') ? catalog : { ...catalog, commands: [WAKE_SLASH, ...catalog.commands] };
}
/** Checked without awaiting, so an ordinary send prepares in the same task as the click. */
const WAKE_TEXT = /^\/wake(?:\s+([\s\S]*))?$/i;
const isWake = (text: string) => WAKE_TEXT.test(text.trim());
/** Runs a typed `/wake …` and clears the prompt; false when the text is something else. */
async function wakeFromComposer(s: Session, text: string): Promise<boolean> {
  const match = WAKE_TEXT.exec(text.trim()); if (!match) return false;
  const prompt = promptField();
  const wakeups = await loadWakeups();
  void startWakeups(wakeups);
  await wakeups.wakeCommand(s.id, match[1] ?? '', document.querySelector<HTMLElement>('#composer') ?? $('#composer-area'));
  if (prompt?.isConnected && prompt.value.trim() === text.trim()) { prompt.value = ''; resizePrompt(); }
  state.drafts.delete(s.id);
  return true;
}
const mirrorLocalSlash = new Set(['console', 'goal', 'usage', 'hooks', 'preferences', 'imports', 'conversations', 'plugins', 'jobs', 'fork', 'archive', 'delete', 'export', 'worktree', 'cd', 'plan', 'fast', 'diff', 'integrations', 'pwd']);
function remoteSlashUnavailable(action: string): boolean { return action.startsWith('console:') || mirrorLocalSlash.has(action); }
/** One line above the prompt for the task, kept across composer redraws until the next send. */
const composerNotes = new Map<string, string>();
function showComposerNote(s: Session, text: string): void {
  composerNotes.set(s.id, text);
  if (s.id !== state.sessionId) return;
  syncComposerNote(s); announce(text);
}
function clearComposerNote(s: Session): void { if (composerNotes.delete(s.id) && s.id === state.sessionId) syncComposerNote(s); }
function syncComposerNote(s: Session): void {
  const composer = document.querySelector('#composer'), old = document.querySelector<HTMLElement>('#composer-area .composer-inline-note:not(.remote-missing-note)');
  const text = composerNotes.get(s.id), markup = text ? `<div class="composer-inline-note">${escape(text)}</div>` : '';
  if (old) { if (old.outerHTML !== markup) { if (markup) old.outerHTML = markup; else old.remove(); } }
  else if (markup && composer) composer.insertAdjacentHTML('beforebegin', markup);
}
/** The composer's one live region: notes and connection status are drawn silently and read from here. */
function announce(text: string): void {
  const region = document.querySelector<HTMLElement>('#composer-live'); if (!region) return;
  if (region.textContent === text) region.textContent = '';
  queueMicrotask(() => { region.textContent = text; });
}
/** A host's refusal under scoped pairing (remote/grants.rs), which names the host. */
const scopeRefusal = (error: unknown): string | null => {
  const text = errorText(error);
  return /Waiting for approval on |has blocked this device|can only view tasks on |is not allowed to do that on /.test(text) ? text : null;
};
/** Shows a mirror task's scope refusal inline instead of as a toast; false for any other error. */
function remoteRefusal(s: Session, error: unknown): boolean {
  const text = s.remoteDevice ? scopeRefusal(error) : null;
  if (text) showComposerNote(s, text);
  return Boolean(text);
}
/** The asking card's Keep fixing: a follow-up to the lead with its own text and no attachments, sent the way a queued
 *  message is (`deliverQueued`), so the prompt's draft and attachments are never touched. */
async function councilKeepFixing(sessionId: string): Promise<void> {
  const task = taskOf(sessionId);
  if (!task) throw new Error('This task is gone.');
  if (isRunning(task.id)) throw new Error('The team is already working.');
  // Its failure is the card's to show: the user's real queue keeps whatever hold it had.
  const hold = state.queueHolds.get(task.id), at = Date.now();
  try { await deliverQueued(task, { id: '', sessionId: task.id, position: 0, text: 'Keep fixing until every reviewer reaches the target.', attachments: [], createdAt: at, updatedAt: at }, { attended: true }); }
  catch (error) { setQueueHold(task.id, hold); throw error; }
}
/** Threads whose first send waits on Council or Design mode turning on: a second Enter meanwhile sends nothing. */
const councilFirstSends = new Set<string>();
const designModeFirstSends = new Set<string>();
/** Explicit picker saves include their wait behind a provisional correction. */
const explicitHarnessSaves = new Map<string, Promise<void>>();
/** What Enter submitted: the thread, its text and its attachments as they were when pressed. A send that waits (harness
 *  save, provisional correction, Council) goes only if all three are unchanged after the wait; an edit meanwhile cancels
 *  it and leaves the edited draft and attachments alone, and a later Enter submits the edit instead. */
type SendIntent = { opening?: number; sessionId: string; draft: string; items: unknown[]; promptItems: ReturnType<typeof attachments.list>; imports?: ReturnType<typeof attachments.capturePending> };
/** Threads with a send waiting on a harness save; a second Enter replaces the intent it will check. */
const harnessWaitingSends = new Map<string, SendIntent>();
/** `fallbacks`: names from imports this Enter awaited, sent with it; `later`: names from imports started after it, which
 *  go back to the composer once the wait ends. */
type DraftSendWait = { sessionId: string; intent: SendIntent; fallbacks: string[]; later: string[] };
const draftWaitingSends = new Map<string, DraftSendWait>();
/** A second Enter takes over the first one's names: those that settled before it count as typed before it. */
const inheritedFallbacks = (previous?: DraftSendWait): Pick<DraftSendWait, 'fallbacks' | 'later'> => ({ fallbacks: previous ? [...previous.fallbacks, ...previous.later] : [], later: [] });
function finishDraftWait(waiting: DraftSendWait): void {
  const { sessionId, fallbacks, later } = waiting;
  if (draftWaitingSends.get(sessionId) !== waiting) return;
  draftWaitingSends.delete(sessionId);
  if (!fallbacks.length && !later.length) return;
  const text = [...fallbacks, ...later].join('\n');
  if (state.sessionId === sessionId && insertAttachmentFallback(text)) return;
  const retry = pendingDrafts.retryDrafts.get(sessionId);
  if (retry) {
    retry.typed = [retry.typed, text].filter(Boolean).join('\n');
    state.drafts.set(NEW_TASK_DRAFT + retry.projectId, retry.typed);
  } else if (state.sessions.some(task => task.id === sessionId)) {
    state.drafts.set(sessionId, [state.drafts.get(sessionId), text].filter(Boolean).join('\n'));
  }
}
/** Once the imports Enter waited on settle, names of files that went in as text join the draft being sent, so they
 *  reach the agent with it rather than landing in the emptied composer afterwards. A slash command, or a draft edited
 *  meanwhile, leaves them for finishDraftWait, which puts them back in the composer. */
function takeDraftFallbacks(waiting: DraftSendWait, intent: SendIntent): SendIntent {
  if (!waiting.fallbacks.length || isSlashDraft(intent.draft.trim()) || !intentHolds(intent, true) || !insertAttachmentFallback(waiting.fallbacks.join('\n'))) return intent;
  waiting.fallbacks.splice(0);
  return { ...intent, draft: promptField()?.value ?? '' };
}
function isSlashDraft(text: string): boolean { return /^\/(?:[\p{L}\p{N}_:.-]+|\?)(?:\s|$)/u.test(text); }
const composerItems = (id: string): unknown[] => [...state.attachments, ...(state.browserAttachments.get(id) ?? []), ...(state.moodboardAttachments.get(id) ?? [])];
function sendIntent(id: string, captureImports = false): SendIntent {
  const draft = promptField()?.value ?? '';
  return { sessionId: id, draft, opening: overlayOpenRequest, items: composerItems(id), promptItems: attachments.list(id), imports: captureImports ? attachments.capturePending(id) : undefined };
}
function intentHolds(intent: SendIntent, allowExtraPromptItems = false): boolean {
  if (state.sessionId !== intent.sessionId || (promptField()?.value ?? '') !== intent.draft) return false;
  const items = composerItems(intent.sessionId);
  if (items.length !== intent.items.length || !items.every((item, index) => item === intent.items[index])) return false;
  const promptItems = attachments.list(intent.sessionId);
  return allowExtraPromptItems ? intent.promptItems.every(item => promptItems.includes(item))
    : promptItems.length === intent.promptItems.length && promptItems.every((item, index) => item === intent.promptItems[index]);
}
function saveExplicitHarness(id: string, save: () => Promise<void>): Promise<void> {
  const pending = Promise.resolve().then(save);
  explicitHarnessSaves.set(id, pending);
  void pending.finally(() => { if (explicitHarnessSaves.get(id) === pending) explicitHarnessSaves.delete(id); }).catch(() => undefined);
  return pending;
}
async function send(): Promise<void> {
  if (!voiceDictation.prepareSubmit()) return;
  endTypingBurst();
  const sending = sendDraft();
  state.drafts.flush();
  await sending;
}
async function sendDraft(): Promise<void> {
  finishPendingDraftOpen();
  const id = state.sessionId, placeholder = isPendingDraft(id);
  const creating = placeholder || threadLoading() || pendingDrafts.pendingDraftPaintActive(id) ? taskCreation : undefined;
  if (creating) pendingDrafts.flushPendingDraftPaint(id);
  const previous = draftWaitingSends.get(id);
  if (!placeholder && !creating && !previous && !attachments.hasPending(id)) {
    await dispatchDraft();
    return;
  }
  const waiting: DraftSendWait = { sessionId: id, intent: sendIntent(id, true), ...inheritedFallbacks(previous) };
  draftWaitingSends.set(id, waiting);
  // Opening the saved draft advances the generation once. Any other switch invalidates this Enter.
  const expectedGeneration = state.generation + Number(placeholder);
  try {
    const [, imports] = await Promise.all([creating, waiting.intent.imports]);
    if (draftWaitingSends.get(waiting.sessionId) !== waiting || isPendingDraft(waiting.sessionId)
      || state.generation !== expectedGeneration || imports?.ok === false) return;
    const captured = takeDraftFallbacks(waiting, { ...waiting.intent, sessionId: waiting.sessionId, promptItems: imports ? [...imports.expected] : waiting.intent.promptItems });
    if (intentHolds(captured, true)) await dispatchDraft(captured);
  } finally { finishDraftWait(waiting); }
}
async function dispatchDraft(captured?: SendIntent): Promise<void> {
  const waitingFor = state.sessionId, generation = state.generation;
  if (waitingFor && teamToggles.has(waitingFor)) return;
  let intent = captured ?? (waitingFor ? sendIntent(waitingFor) : undefined);
  if (waitingFor && harnessWaitingSends.has(waitingFor)) { if (intent) harnessWaitingSends.set(waitingFor, intent); return; }
  if (waitingFor && intent && (explicitHarnessSaves.has(waitingFor) || provisionalCorrections.has(waitingFor))) {
    harnessWaitingSends.set(waitingFor, intent);
    try {
      // The explicit choice can arrive while the correction is saving. Recheck after each await.
      while (explicitHarnessSaves.has(waitingFor) || provisionalCorrections.has(waitingFor)) {
        const outcome = await (explicitHarnessSaves.get(waitingFor) ?? provisionalCorrections.get(waitingFor));
        if (state.sessionId !== waitingFor || state.generation !== generation) return;
        if (outcome === 'stale' && !explicitHarnessSaves.has(waitingFor)) return;
        if (outcome === 'missing' && !explicitHarnessSaves.has(waitingFor)) {
          const task = session();
          if (task) showMissingHarness(task);
          return;
        }
      }
      intent = harnessWaitingSends.get(waitingFor) ?? intent;
    } catch { return; } // The failed save reports its error; keep the draft for a deliberate retry.
    finally { harnessWaitingSends.delete(waitingFor); }
    if (!intentHolds(intent, Boolean(captured))) return;
  }
  if (btwFromComposer(intent?.promptItems)) return;
  const draft = intent?.draft ?? promptField()?.value ?? ''; const text = draft.trim(); const s = session();
  if (!s) return;
  const unreadable = unreadableFields(s);
  if (unreadable.length) { showComposerNote(s, `Cannot send while saved task fields are unreadable: ${unreadable.join(', ')}.`); return; }
  const promptItems = intent?.promptItems ?? attachments.list(s.id);
  if (isWake(text)) { await wakeFromComposer(s, text); return; }
  const bot = sidebarBots.find(item => item.desktopSession === s.id);
  const hasAttachments = Boolean(state.attachments.length || state.browserAttachments.get(s.id)?.length || promptItems.length || state.moodboardAttachments.get(s.id)?.some(item => item.projectId === s.projectId));
  if (councilFirstSends.has(s.id) || designModeFirstSends.has(s.id)) return;
  if ((!text && !hasAttachments) || s.archived || taskStage(s) === 'completed' || isRunning() || finishingStreams.has(s.id) || threadLoading() || state.messagesError || taskBusyConfiguring(s.id)) return;
  clearComposerNote(s);
  if (remoteOffline(s)) { renderComposer(); return; }
  const fresh = !s.remoteDevice && newTaskView();
  const target = fresh ? remoteTargets.find(item => item.deviceId === remoteChoice) : undefined;
  if (target) return sendRemote(s, target, draft, text, promptItems, intent?.opening);
  if (fresh && remoteChoice !== LOCAL && !cloudProvider(remoteChoice)) { renderComposer(); return; }
  // A failed start elsewhere no longer applies once this task is sent another way.
  clearRemoteStart(s.id);
  const cloud = !s.remoteDevice && !s.cloud && newTaskView() ? cloudTargets.find(item => item.ready && item.provider === cloudProvider(remoteChoice)) : undefined;
  if (cloud) return sendCloud(s, cloud, draft, text, promptItems, intent?.opening);
  // A deliberate retry joins the same wait as a Send pressed during the automatic save.
  if (!s.remoteDevice && providersKnown && provisionalTasks.has(s.id)) {
    run(correctProvisionalTask(s));
    await dispatchDraft(captured ? intent : undefined);
    return;
  }
  // Check the new-thread defaults before sending, including any explicit Design Mode opt-out.
  // The guards hold a second Enter while setup runs.
  if (!s.remoteDevice && !state.messages.length && !bot && !pandaOsInstallLocked(s.id)) {
    const enablingCouncil = council.enableForNewThread(s.id);
    if (enablingCouncil) {
      councilFirstSends.add(s.id);
      try { const failed = await enablingCouncil; if (failed) notifyError(`Council did not turn on: ${failed}`); }
      finally { councilFirstSends.delete(s.id); }
      if (state.sessionId !== s.id || (intent && !intentHolds(intent, Boolean(captured)))) return;
      if (provisionalCorrections.has(s.id) || explicitHarnessSaves.has(s.id) || (!s.remoteDevice && providersKnown && provisionalTasks.has(s.id))) { await dispatchDraft(captured ? intent : undefined); return; }
      if (taskBusyConfiguring(s.id)) return;
    }
    if (!s.cloud && !chatTask(s)) {
      designModeFirstSends.add(s.id);
      try {
        const failed = await designMode.enableForNewThread(s.id);
        await designMode.waitForConfiguration(s.id);
        if (failed) notifyError(`Design mode did not turn on: ${failed}`);
      }
      finally { designModeFirstSends.delete(s.id); }
      if (state.sessionId !== s.id || (intent && !intentHolds(intent, Boolean(captured)))) return;
      if (provisionalCorrections.has(s.id) || explicitHarnessSaves.has(s.id) || (!s.remoteDevice && providersKnown && provisionalTasks.has(s.id))) { await dispatchDraft(captured ? intent : undefined); return; }
      if (taskBusyConfiguring(s.id)) return;
    }
  }
  // Preparing attachments or awaiting admission blocks only this task.
  configuringSessions.add(s.id);
  noteManualSend(s.id);
  const filePaths = [...state.attachments], browserItems = state.browserAttachments.get(s.id) ?? [];
  const moodboardItems = (state.moodboardAttachments.get(s.id) ?? []).filter(item => item.projectId === s.projectId);
  const screenshots = browserItems.filter(a => a.kind === 'screenshot').map(a => a.id);
  const commandGeneration = state.generation;
  try {
    if (screenshots.length + attachments.imageIds(promptItems).length > MAX_IMAGES) throw new Error(`Attach up to ${MAX_IMAGES} images per message, including browser screenshots.`);
    if (isSlashDraft(text)) {
      const resolved = await call<{ action: string | null; arguments: string; acceptsAttachments?: boolean }>('resolve_slash_command', { attended: true, sessionId: s.id, text });
      if (state.sessionId !== s.id || state.generation !== commandGeneration || promptField()?.value !== draft) throw new Error('Your task or message changed while commands were loading. Send it again.');
      if (!resolved.action && resolved.acceptsAttachments === false && (filePaths.length || browserItems.length || moodboardItems.length || promptItems.length)) throw new Error('This command does not accept attachments. Remove them before running it.');
      if (resolved.action) {
        configuringSessions.delete(s.id);
        if (s.remoteDevice && remoteSlashUnavailable(resolved.action)) {
          showComposerNote(s, `${text} needs a checkout on this computer. Run it in a local task, or ask the remote agent in plain text.`);
          return;
        }
        if (state.sessionId !== s.id) throw new Error('Return to the task to run this command.');
        const prompt = promptField();
        if (prompt?.value !== draft) throw new Error('Your message changed while commands were loading. Send it again.');
        const finishSubmit = voiceDictation.beginSubmit(s.id); if (!finishSubmit) return;
        prompt.value = ''; caretPark.schedule(); state.drafts.delete(s.id); resizePrompt();
        try { await performSlashAction(resolved.action, resolved.arguments, s, intent?.opening); }
        catch (error) {
          restoreComposerDraft(s, draft);
          throw error;
        } finally { finishSubmit(); }
        return;
      }
    }
  } catch (error) { configuringSessions.delete(s.id); throw error; }
  const finishSubmit = voiceDictation.beginSubmit(s.id);
  if (!finishSubmit) { configuringSessions.delete(s.id); return; }
  forgetKeystrokes();
  const sentAt = Date.now();
  const listed = taskOf(s.id) ?? s;
  // The first prompt publishes a New task draft; native storage confirms it when the prompt is saved.
  const wasDraft = Boolean(listed.draft);
  listed.lastPromptAt = sentAt; listed.draft = false;
  // Sending by hand is an explicit continue: release a held queue, which then follows this run.
  setQueueHold(s.id);
  pendingPromptActivity.set(s.id, sentAt); navigationAfterPaint();
  let browserItemsConsumed = false, moodboardItemsConsumed = false, promptItemsConsumed = false, submissionId: number | undefined, sent: Message | undefined;
  const isCurrent = () => state.sessionId === s.id;
  try {
    const hasReferences = text.includes('#') && github.connected(s.projectId) && referenceNumbers(text).length > 0;
    const hasBotBrief = taskBots.has(s.id);
    const saver = tokenSaver.contextFor(s.id);
    if (typeof saver !== 'string') saver.catch(() => undefined);
    const waitsForContext = filePaths.length > 0 || hasReferences || hasBotBrief || typeof saver !== 'string';
    if (waitsForContext) submissionId = clearComposerDraft(s);
    const contexts = filePaths.length ? await Promise.all(filePaths.map(path => fileContext(s, path))) : [];
    // Mentioned issues and pull requests travel with the message, so every harness can read them.
    const references = hasReferences ? await github.contextFor(s.projectId, s.id, text) : '';
    const brief = hasBotBrief ? await botTaskBrief(s) : '';
    const rawContent = text + contexts.join('') + browserContextText(browserItems) + attachments.contextFor(promptItems) + references + brief + (typeof saver === 'string' ? saver : await saver);
    const content = rawContent || 'Please review the attached material.';
    const sentIds = new Set(browserItems.map(item => item.id));
    const remaining = (state.browserAttachments.get(s.id) ?? []).filter(item => !sentIds.has(item.id));
    if (remaining.length) state.browserAttachments.set(s.id, remaining); else state.browserAttachments.delete(s.id);
    browserItemsConsumed = true;
    attachments.consume(s.id, promptItems); promptItemsConsumed = true;
    const boardIds = new Set(moodboardItems.map(item => item.id));
    state.moodboardAttachments.set(s.id, (state.moodboardAttachments.get(s.id) ?? []).filter(item => !boardIds.has(item.id)));
    moodboardItemsConsumed = true;
    stream(s.id).lastPromptAt = sentAt; stream(s.id).startedAt = Math.min(stream(s.id).startedAt, sentAt); stream(s.id).status = 'Starting agent'; s.status = 'running'; s.taskStage = 'in_progress'; s.completedAt = null;
    sent = sentPrompt(s, content, Date.now());
    const imageIds = [...screenshots, ...attachments.imageIds(promptItems)];
    // The request leaves before anything is drawn, so the agent starts while the bubble paints. A bot's own
    // conversation goes through the bot, which adds its brief and memories.
    const sending = bot ? call('bot_message', { botId: bot.id, text: content, imageIds, moodboardIds: moodboardItems.map(item => item.id) })
      : call(teams.get(s.id) && !s.remoteDevice && !moodboardItems.length ? 'architect_start' : 'send_message', { sessionId: s.id, text: content, imageIds, moodboardIds: moodboardItems.map(item => item.id), attended: true });
    sending.catch(() => undefined);
    // The bridge awaits its cached transport import. Let it invoke before the synchronous transcript and composer work.
    await Promise.resolve();
    submissionId ??= clearComposerDraft(s, draft);
    if (isCurrent()) {
      cancelSmoothJump(); cancelFollow(); stickToBottom = true; resumeFollow = true; readerScrolledSinceOpen = false;
      state.messages = [...state.messages, sent];
      // The sidebar redraws after the first frame (navigationAfterPaint), so the send paints the thread first. The new
      // bubble is drawn at full opacity and the thread jumps to it: no fade, no eased scroll before the reply.
      state.attachments = state.attachments.filter(path => !filePaths.includes(path)); renderHeader(); renderTranscript(); renderComposer();
      stickTranscript();
    } else renderNavigation();
    await sending;
  } catch (error) {
    pendingPromptActivity.delete(s.id); if (sent) dropMirrorPrompt(s.id, sent);
    s.status = 'idle'; setLiveStream(s.id);
    // A rejected first prompt may not have been saved: it is a New task again until native storage
    // says otherwise, so its restored text is kept under its project (an empty draft session is
    // discarded at the next launch, and text under its id with it).
    if (wasDraft) {
      listed.draft = true; state.drafts.reclaim(s.id);
      void call<Session>('get_task', { sessionId: s.id }).then(saved => { listed.draft = saved.draft; state.drafts.reclaim(s.id); renderNavigation(); }).catch(() => undefined);
    }
    if (submissionId !== undefined) restoreComposerDraft(s, draft, submissionId);
    if (promptItemsConsumed) attachments.restore(s.id, promptItems);
    if (moodboardItemsConsumed && moodboardItems.length) {
      const sent = new Set(moodboardItems.map(item => item.id));
      state.moodboardAttachments.set(s.id, [...moodboardItems, ...(state.moodboardAttachments.get(s.id) ?? []).filter(item => !sent.has(item.id))]);
    }
    if (browserItemsConsumed && browserItems.length) {
      const sentIds = new Set(browserItems.map(item => item.id));
      state.browserAttachments.set(s.id, [...browserItems, ...(state.browserAttachments.get(s.id) ?? []).filter(item => !sentIds.has(item.id))]);
    }
    if (filePaths.length) {
      const current = isCurrent();
      const existing = current ? state.attachments : pendingDrafts.parkedDraftFiles.get(s.id) ?? [];
      const restored = [...new Set([...filePaths, ...existing])];
      if (current) state.attachments = restored;
      else pendingDrafts.parkedDraftFiles.set(s.id, restored);
    }
    await reloadSessions();
    if (isCurrent()) {
      const generation = state.generation;
      const saved = await latestMessagePage(s.id);
      if (isCurrent() && generation === state.generation) { setMessagePage(saved); state.messagesLoading = false; render(); }
    }
    if (remoteRefusal(s, error)) return;
    throw error;
  } finally { pendingPromptActivity.delete(s.id); configuringSessions.delete(s.id); finishSubmit(); }
}
// /btw side threads (docs/btw.md): a second task beside this one, fed what the main thread said.
const btwPanel = createLazyBtwPanel({
  committedDrafts,
  call, report, workspacePath, fullPrompt: promptField, resizeFullPrompt: resizePrompt,
  providerFor: id => taskOf(id)?.provider,
  mainId: () => state.sessionId,
  generation: () => state.generation,
  side: (mainId = state.sessionId) => { const link = btwLink(mainId), side = link && taskOf(link.sideId); return side && { session: side, hiddenThrough: link.hiddenThrough ?? 0 }; },
  running: isRunning,
  reportVisible: reportVisibleSessions, hydrateLive: hydrateThreadLive,
  sendBlocked: sideId => finishingStreams.has(sideId),
  streaming: sideId => state.streams.has(sideId) || finishingStreams.has(sideId),
  waiting: sideId => {
    const live = state.streams.get(sideId), status = taskOf(sideId)?.status;
    return Boolean(live?.approvals.size || live?.inputs.size) || status === 'waiting' || status === 'waiting_approval';
  },
  mainRunning: () => isRunning(),
  draft: sideId => state.drafts.get(sideId) ?? '',
  setDraft: (sideId, text) => { if (text && !deletedSessions.has(sideId)) state.drafts.set(sideId, text); else state.drafts.delete(sideId); },
  // Dismissed error rows leave the list the panel keys its redraws on; the rows themselves get the whole list, so
  // withErrorTurns can drop them and say how many went (dismissedNoteHtml).
  visible: (sideId, messages) => visibleMessages(sideId, messages, true).filter(message => !(message.role === 'error' && hiddenErrors.has(message.id))),
  renderRows: (log, region, side, visible, all, follow) => {
    const toolViews = captureTools(log), groupViews = captureToolGroups(log), turnViews = captureTurns(log), changeViews = captureChangeCards(log);
    const switches = captureAccountSwitches(log);
    const previous = new Map([...log.querySelectorAll<HTMLElement>('[data-markdown]')].map(node => [node.dataset.markdown!, node]));
    for (const row of [...log.children]) if (row !== region) row.remove();
    region.insertAdjacentHTML('beforebegin', turnRowsHtml(side.id, visibleMessages(side.id, all, true), { messages: all, provider: side.provider }));
    paintSavedMarkdown(log, all, previous, workspaceContext(side), follow);
    restoreTurns(log, turnViews); restoreToolGroups(log, groupViews); restoreChangeCards(log, changeViews); restoreTools(log, toolViews);
    // A finished turn's live notes leave with the stream region; the saved rows inherit them.
    restoreAccountSwitches(log, switches, state.streams.has(side.id) || finishingStreams.has(side.id) ? undefined : region);
    scopeErrorIds(log);
  },
  paintStream: (region, sideId, log) => { paintStream(region, sideId, log); scopeErrorIds(region); },
  releaseStream: unobserveStreamThought,
  aboveHtml: side => {
    const running = isRunning(side.id);
    return `<div class="btw-approvals">${taskApprovalsHtml(side.id)}</div>` + queuePanel({ entries: state.queues.get(side.id) ?? [], hold: state.queueHolds.get(side.id) ?? null, running, steerable: !teams.get(side.id), sendable: true, editingId: state.queueEditing || null, busy: state.queueBusy.has(side.id), steering: steeringQueued, notSteered, agentName: provider(side.provider)?.name });
  },
  toolsHtml: shown => {
    // Before the side thread exists, the choices apply to the one /btw creates (btwDraftTask).
    const side = shown ?? btwDraftTask();
    if (!side) return `<div class="composer-tools"></div><button type="submit" class="send-button btw-send" aria-label="Send to side thread" title="Send to side thread (${shortcut('Enter')})">${icon('arrow')}</button>`;
    // A pick made while /btw creates the side thread could miss it, so the pickers wait.
    const running = isRunning(side.id), busy = configuringSession(side.id) || btwSending.has(state.sessionId) || finishingStreams.has(side.id);
    const send = running
      ? `${teams.get(side.id) ? '' : `<button type="button" class="steer-button" data-btw="steer" title="Send into the side thread's running turn (${shortcut('Enter')})" aria-label="Steer the side thread">${icon('spark')}<span>Steer</span></button>`}<button type="button" class="send-button stop-button" data-action="stop" title="Stop the side thread" aria-label="Stop side thread">${icon('stop')}</button>`
      : `<button type="submit" class="send-button btw-send" aria-label="Send to side thread" title="Send to side thread (${shortcut('Enter')})" ${busy || finishingStreams.has(side.id) ? 'disabled' : ''}>${icon('arrow')}</button>`;
    return `<div class="composer-tools">${modelTriggerHtml(side, running || busy)}<span class="composer-separator"></span>${modeTriggerHtml(side, running || busy)}</div>${send}`;
  },
  menuBusy: root => Boolean(root.querySelector('[aria-expanded="true"]') || (pendingMenuOpen && root.contains(pendingMenuOpen.anchor))),
  bindActions: root => { bindMessageActions(root, {
    content: (sessionId, key) => {
      const live = state.streams.get(sessionId) ?? finishingStreams.get(sessionId)?.stream;
      if (key === 'live') return live?.text;
      const saved = btwPanel.message(Number(key));
      return saved && saved.id > 0 && ['user', 'assistant'].includes(saved.role) ? call<string>('get_message_content', { sessionId, messageId: saved.id }) : saved?.content;
    }, onFork: (sessionId, messageId) => forkAtMessage(sessionId, messageId), onEdit: editAtMessage, report,
  }); },
  send: sendBtw,
  queue: (side, text) => btwPanelQueue(side, text),
  // A team takes messages between runs, as in the main composer.
  steer: (side, text, original, submissionId) => teams.get(side.id) ? btwPanelQueue(side, text) : steerOrQueue(side, text, original, submissionId),
  command: (side, text, ownsPanel) => btwSlash(side, text, document.querySelector('.btw-panel .btw-toolbar'), ownsPanel),
  openFull: sideId => run(selectSession(sideId, true)),
  newThread: () => { writeLink(localStorage, state.sessionId, null); renderInspector(); btwPanel.focus(); },
  close: () => { state.inspector = chooseInspector(false); renderInspector(); },
  insertMain: text => {
    const prompt = promptField(); if (!prompt) return;
    prompt.value = prompt.value.trim() ? `${prompt.value.trimEnd()}\n\n${text}` : text; state.drafts.set(state.sessionId, prompt.value); resizePrompt();
  },
}, target => target.isConnected && state.inspectorTab === 'btw' && state.inspector && !inspectorSuppressed && !state.sharedChannelId, report);
async function btwPanelQueue(side: Session, text: string): Promise<void> {
  await addQueueEntry(side.id, text);
  // The run may have ended while this was saved: send it now.
  if (!isRunning(side.id)) run(dispatchQueue(side.id));
}
/* Model, effort and permissions picked in the panel before a side thread exists: kept per main thread
 * on a stand-in task and applied to the side thread createBtw makes, before its first message. */
const BTW_DRAFT = 'btw-draft:';
const btwDrafts = new Map<string, Session>();
const isBtwDraft = (task: Session): boolean => task.id.startsWith(BTW_DRAFT);
function btwDraftTask(): Session | undefined {
  const main = session();
  return main && (btwDrafts.get(main.id) ?? { ...main, id: BTW_DRAFT + main.id, status: 'idle', contextUsage: null, title: 'Side thread' });
}
/** Records a pick on the stand-in task; the next side thread starts with it. */
function saveBtwDraft(task: Session, change: Partial<Session>): void {
  const mainId = task.id.slice(BTW_DRAFT.length);
  // createBtw is applying (then clearing) the picks; a late pick from a picker opened before the send would vanish.
  if (btwSending.has(mainId)) throw new Error('The side thread is starting. Change it once it has started.');
  btwDrafts.set(mainId, { ...(btwDrafts.get(mainId) ?? task), ...change });
  btwPanel.refresh();
}
/** The side thread the By the way panel shows for the open thread. */
function btwSideTask(): Session | undefined { const link = btwLink(state.sessionId); return link && taskOf(link.sideId); }
/** The task a composer control acts on: the By the way panel's side thread inside that panel, else the open thread. */
function actionTask(element: Element): Session | undefined { return element.closest('.btw-panel') ? btwSideTask() ?? btwDraftTask() : session(); }
/** The side thread linked to a main thread. An archived or unlisted one is not reused (the next /btw
 *  starts fresh); the link is never erased here, since a session list can briefly lag a new side thread. */
function btwLink(mainId: string): BtwLink | undefined {
  const link = readLinks(localStorage)[mainId];
  const side = link && taskOf(link.sideId);
  return side && !side.archived ? link : undefined;
}
/** Why this task cannot open a side thread, if it cannot. */
function btwRefusal(main: Session): string {
  if (unreadableFields(main).length) return 'The saved task settings must be readable before opening a side thread.';
  if (main.remoteDevice || main.cloud) return 'Side threads run on this computer, and this task runs elsewhere.';
  if (botProjects.has(main.projectId)) return 'Bot conversations cannot open side threads. Ask in a project task instead.';
  return '';
}
/** `/btw …` in the main prompt goes to the side thread, never to the main thread's queue or steer. */
function btwFromComposer(promptItems?: ReturnType<typeof attachments.list>): boolean {
  const prompt = document.querySelector<HTMLTextAreaElement>('#prompt'), s = session();
  const text = prompt && s ? parseBtw(prompt.value) : null;
  if (text === null || !prompt || !s) return false;
  const refusal = btwRefusal(s);
  if (refusal) { notify(refusal); return true; }
  if (text && ((promptItems ?? attachments.list(s.id)).length || state.attachments.length || state.browserAttachments.get(s.id)?.length || state.moodboardAttachments.get(s.id)?.length)) {
    notify('Side questions cannot carry attachments. Remove them, or send without /btw.'); return true;
  }
  const draft = prompt.value;
  voiceDictation.draftCleared(s.id);
  prompt.value = ''; state.drafts.delete(s.id); resizePrompt(); openBtw();
  if (!text) { btwPanel.focus(); return true; }
  const submissionId = committedDrafts.note(s.id, draft);
  run(voiceDictation.submit(async () => {
    try { if (!await sendBtw(text, undefined, s.id)) restoreComposerDraft(s, draft, submissionId); }
    catch (error) { restoreComposerDraft(s, draft, submissionId); throw error; }
  }));
  return true;
}
/** A new side thread in the main thread's project, harness, model and checkout. */
async function createBtw(main: Session, prompt: string): Promise<BtwLink> {
  let side: Session, link: BtwLink;
  if (main.worktreePath) {
    // Only a fork keeps a worktree checkout; its copied transcript stays hidden in the panel.
    const page = await call<MessagePage>('get_messages', { sessionId: main.id });
    const last = [...page.messages].reverse().find(m => m.id > 0 && (m.role === 'user' || m.role === 'assistant'));
    if (!last) throw new Error('Send a first message in this task before asking on the side.');
    side = await call<Session>('fork_session_at_message', { sessionId: main.id, messageId: last.id });
    link = { sideId: side.id, seenId: last.id, hiddenThrough: 0 };
  } else {
    // `team: false`: a side thread never picks up the saved default team.
    side = await call<Session>('create_session', { projectId: main.projectId, provider: main.provider, model: main.model, mode: main.mode, team: false, mainSessionId: main.id });
    link = { sideId: side.id, seenId: 0 };
  }
  const title = sideTitle(prompt);
  try {
    if (main.worktreePath) {
      const copied = await call<MessagePage>('get_messages', { sessionId: side.id });
      link = { ...link, hiddenThrough: Math.max(0, ...copied.messages.map(m => m.id)) };
    }
    const draft = btwDrafts.get(main.id);
    if (draft) side = await (await import('./btw-panel')).applyBtwDraft(call, draft, side);
    await call('update_session', { attended: true, sessionId: side.id, title });
  } catch (error) {
    // Never leave a half-set-up task behind; the panel keeps its picks and the /btw text comes back.
    const created = side;
    await call('delete_session', { attended: true, sessionId: created.id }).catch(() => undefined);
    state.sessions = state.sessions.filter(task => task.id !== created.id);
    throw error;
  }
  btwDrafts.delete(main.id);
  state.sessions = [{ ...side, title }, ...state.sessions.filter(task => task.id !== side.id)];
  writeLink(localStorage, main.id, link); btwPanel.linkDraft(main.id, side.id); renderNavigation();
  return link;
}
/** One create-or-send at a time per main thread, so two quick /btw prompts share one side thread. */
const btwSending = new Map<string, Promise<boolean>>();
function sendBtw(text: string, ownsPanel?: () => boolean, targetMainId?: string): Promise<boolean> {
  const main = targetMainId === undefined ? session() : taskOf(targetMainId);
  if (!main || (ownsPanel && !ownsPanel())) return Promise.resolve(false);
  if (isPendingDraft(main.id)) return awaitHydratedDraft(main.id).then(hydrated => {
    if (hydrated) return sendBtw(text, ownsPanel, state.sessionId);
    return false;
  });
  const refusal = btwRefusal(main);
  if (refusal) return Promise.reject(new Error(refusal));
  const next = (btwSending.get(main.id) ?? Promise.resolve()).catch(() => undefined).then(async () => {
    if (ownsPanel && !ownsPanel()) return false;
    await deliverBtw(main, text);
    return true;
  });
  btwSending.set(main.id, next); btwPanel.refresh();
  void next.catch(() => undefined).finally(() => { if (btwSending.get(main.id) === next) btwSending.delete(main.id); btwPanel.refresh(); });
  return next;
}
/** Sends to the side thread with the main thread's news since its last message. */
async function deliverBtw(main: Session, text: string): Promise<void> {
  const link = btwLink(main.id) ?? await createBtw(main, text);
  const side = taskOf(link.sideId)!;
  if (isRunning(side.id)) throw new Error('The side thread is still answering. Send this when it finishes.');
  if (finishingStreams.has(side.id)) throw new Error('Wait for the side thread’s saved response or use Retry loading response.');
  // Running from here on: no second send can pass the check above, and a failure below tears down only this run.
  stream(side.id).status = 'Starting agent'; side.status = 'running';
  const showing = () => state.sessionId === main.id && state.inspectorTab === 'btw';
  if (showing()) renderInspector();
  let sentLink: BtwLink | undefined;
  try {
    const context = await btwContext(main, link);
    const content = text + context.text;
    sentLink = context.link;
    writeLink(localStorage, main.id, sentLink);
    if (showing()) btwPanel.sent(side.id, sentPrompt(side, content, Date.now()));
    await call('send_message', { sessionId: side.id, text: content, imageIds: [], moodboardIds: [], attended: true });
  } catch (error) {
    side.status = 'idle'; setLiveStream(side.id);
    // Roll back only our own write; a New side thread chosen meanwhile stays.
    const current = readLinks(localStorage)[main.id];
    if (sentLink && current?.sideId === sentLink.sideId && current.seenId === sentLink.seenId) writeLink(localStorage, main.id, link);
    if (showing()) { renderInspector(); void btwPanel.reload(); }
    if (state.sessionId === side.id) renderComposer();
    throw error;
  }
}
/** The `Main thread context:` block for the side thread's next message, and the link that records it as seen. */
async function btwContext(main: Session, link: BtwLink): Promise<{ text: string; link: BtwLink }> {
  const page = await call<MessagePage>('get_messages', { sessionId: main.id });
  const strip = (content: string) => { const index = content.search(CONTEXT_BOUNDARY); return index < 0 ? content : content.slice(0, index); };
  // Only the newest page came back: older unseen history is reported as left out.
  const gap = page.hasOlder && (page.messages[0]?.id ?? 0) > link.seenId;
  const context = mainContext({ title: main.title, status: isRunning(main.id) ? 'running' : main.status },
    page.messages.map(m => ({ ...m, content: m.role === 'user' ? strip(m.content) : m.content })), link.seenId, state.streams.get(main.id)?.text ?? '', CONTEXT_LIMIT, gap);
  return { text: context.text, link: { ...link, seenId: context.seenId } };
}
/** The main thread a side thread was opened beside, with its link. */
function btwMainOf(sideId: string): { main: Session; link: BtwLink } | undefined {
  for (const [mainId, link] of Object.entries(readLinks(localStorage))) {
    const main = link.sideId === sideId ? taskOf(mainId) : undefined;
    if (main) return { main, link };
  }
  return undefined;
}
const responseHandoff = createResponseHandoff({
  streams: finishingStreams, hasLiveStream: id => state.streams.has(id),
  visible: id => visibleThreads().includes(id),
  mounted: id => id === state.sessionId,
  released: stream => {
    toolRecords.delete(stream);
    stream.body.set(''); stream.bodyEpoch = undefined; stream.thought.set('');
    stream.tools = []; stream.accountSwitches = [];
    stream.earlier = undefined; stream.pendingChanges = undefined;
    shedAfterHandoff();
  },
  generation: () => state.generation, reloadSessions, latestMessagePage, dispatchQueue, report,
  redraw: id => {
    if (id === state.sessionId) presentStreamEnd();
    if (btwPanel.shownId() === id) btwPanel.refresh();
    tiles.event(id);
  },
  acceptPage: async (id, saved, generation) => {
    if (tiles.has(id)) { tilePages.set(id, saved); tiles.event(id, true); }
    btwPanel.acceptPage(id, saved);
    if (id !== state.sessionId || generation !== state.generation) return;
    setMessagePage(saved); state.messagesLoading = false; state.messagesError = ''; mirrorPrompts.delete(id);
    const pending = taskDetailsPending?.id === id && taskDetailsPending.generation === generation ? taskDetailsPending : undefined;
    // reloadSessions already read the task. The older selection can still be waiting on its bundled page.
    if (pending && teams.has(id)) taskDetailsPending = undefined;
    if ((pendingStreamPaint || typingQuietWait()) && transcriptVisible()) scheduleStreamPaint({ handoff: true });
    else paintResponseHandoff();
    if (pending && taskDetailsPending === pending) {
      await loadTeam(id).catch(report);
      if (state.generation !== generation || id !== state.sessionId) return;
      if (taskDetailsPending === pending && teams.has(id)) { taskDetailsPending = undefined; renderComposer(); }
    }
    await refreshInspector();
  },
});
/** A running thread's live text, read again once Rust knows it is on screen: while it was hidden Rust sent none
 *  (`should_emit_to_desktop`), so the card would wait for the next delta. Overlap with drawn text is trimmed by sequence. */
function refreshVisibleLive(id: string, reported?: Promise<unknown>): void {
  const current = state.streams.get(id);
  run(Promise.resolve(reported).then(() => isRunning(id) ? call<LiveTextSnapshot>('get_messages', { sessionId: id }) : undefined).then(snapshot => {
    if (snapshot && state.streams.get(id) === current && hydrateThreadLive(id, snapshot)) repaintLiveText(id);
  }));
}
/** The threads on screen at the last view change, and the open one then: a thread switch hydrates in openThread. */
let liveShown = new Set<string>(), liveShownOpen = '';
observeThreadViews($('.work-area'), () => {
  responseHandoff.releaseHidden();
  const reported = reportVisibleSessions();
  const before = liveShown, switched = liveShownOpen !== state.sessionId;
  liveShown = new Set(visibleThreads()); liveShownOpen = state.sessionId;
  for (const id of liveShown) if (!before.has(id) && isRunning(id) && !(switched && id === state.sessionId)) refreshVisibleLive(id, reported);
});
let completedHistoryRequest = 0;
/** The live card's rect at a handoff, taken before renderComposer (renderTranscript → handOffCard). */
let handoffRect: DOMRect | undefined;
/** A run usually ends right after its changes arrive, so the live card stays until the saved one replaces it
 * in one task (finishResponse → handOffCard). Only a next turn of the same run materializes them first. */
function completeTurnChanges(event: AgentEvent): void {
  const data = event.data as { messageId?: number; turnChanges?: TurnChanges } | undefined;
  if (!data?.turnChanges) return;
  const current = state.streams.get(event.sessionId);
  if (current) current.pendingChanges = data.turnChanges;
  else materializeTurn(event.sessionId, data.turnChanges);
}
function materializeTurn(sessionId: string, changes: TurnChanges): void {
  const current = state.streams.get(sessionId);
  if (current) current.pendingChanges = undefined;
  const page = tilePages.get(sessionId) ?? threadPages.get(sessionId);
  const existing = sessionId === state.sessionId ? state.messages : page?.messages;
  if (existing && !existing.some(message => message.turnChanges?.id === changes.id)) {
    const messages = current ? liveVisibleMessages(existing, current) : existing.slice();
    const completed: Message[] = [];
    // Materialize only at a turn boundary; tokens keep their existing incremental path.
    if (current) {
      for (const entry of current.tools) {
        // A dismissed error leaves no row; a counted one is one row carrying its count (groupErrors sums it).
        if (entry.statusOnly && entry.dismissed) continue;
        const row: CountedMessage = { id: transientId--, sessionId: sessionId, role: entry.commentary ? 'assistant' : entry.statusOnly ? 'error' : 'tool', content: entry.key === current.retainedMessageKey ? current.text : typeof entry.content === 'string' ? entry.content : JSON.stringify({ type: 'tool_activity', version: 1, ...entry.content }), createdAt: Date.now(), ...(entry.count ? { count: entry.count } : {}), ...(entry.savedIds?.length ? { savedIds: entry.savedIds } : {}) };
        completed.push(row);
      }
      if (current.text && !current.tools.some(entry => entry.key === current.retainedMessageKey)) completed.push({ id: transientId--, sessionId: sessionId, role: 'assistant', content: current.text, createdAt: Date.now() });
      completed.push(...current.accountSwitches);
    }
    completed.push({ id: transientId--, sessionId: sessionId, role: 'changes', content: '', createdAt: Date.now(), turnChanges: changes });
    const steer = current ? messages.findIndex(message => message.role === 'user' && message.createdAt > current.startedAt) : -1;
    messages.splice(steer < 0 ? messages.length : steer, 0, ...completed);
    if (sessionId === state.sessionId) state.messages = messages;
    else {
      const updated = { messages, hasOlder: page!.hasOlder };
      if (tiles.has(sessionId)) tilePages.set(sessionId, updated);
      if (threadPages.has(sessionId)) cacheThreadPage(sessionId, updated);
    }
  }
  if (current) {
    // An in-flight snapshot can still carry this sequence after the body resets.
    current.retiredMsgSeq = current.liveMsgSeq;
    current.body.set(''); current.bodyEpoch = undefined; current.bodyWritten = 0; current.thought.set(''); current.retainedMessageKey = undefined; current.tools = []; current.accountSwitches = []; current.omittedActivity = false; current.droppedActivity = false; current.droppedTool = undefined; current.revision++; current.startedAt = Date.now(); current.turnKey = 'turn:live:' + transientId--;
  }
  if (sessionId === state.sessionId) {
    scheduleStreamPaint({ rebuild: true });
    // A task on another computer has its messages copied when the run ends; its `done` reloads them.
    if (session()?.remoteDevice) return;
    // Reconcile once at completion with persisted IDs and full text. This also
    // wins over an older history request made while switching to a busy task.
    const request = ++completedHistoryRequest, generation = state.generation;
    void latestMessagePage(sessionId).then(page => {
      if (request !== completedHistoryRequest || generation !== state.generation || sessionId !== state.sessionId || state.streams.get(sessionId) !== current) return;
      setMessagePage(page); state.messagesLoading = false; scheduleStreamPaint({ rebuild: true });
    }).catch(report);
  }
}
/** A run this window did not start may be a lead's wake, whose coordination message is saved but not loaded yet.
 * Its live card waits for that page, so the saved card never shows beside it; the run's state updates at once, and a
 * failed or slow load (WAKE_LOAD_HOLD_MS) lets the card paint, so no reply is hidden. Any other run keeps the page it has. */
function loadWakeExchange(sessionId: string, current: Stream): void {
  tilePages.delete(sessionId);
  if (sessionId !== state.sessionId || botForThread()) return;
  const generation = state.generation;
  const show = (): void => {
    if (wakeHolds.get(sessionId)?.show !== show) return;
    clearWakeHold(sessionId);
    if (generation === state.generation && sessionId === state.sessionId) scheduleStreamPaint({ rebuild: true });
  };
  clearWakeHold(sessionId);
  wakeHolds.set(sessionId, { timer: window.setTimeout(show, WAKE_LOAD_HOLD_MS), expires: Date.now() + WAKE_LOAD_HOLD_MS, show });
  // Only the newest page: a wake's coordination message is saved just before its run starts, so it is there. A run
  // that has no boundary on it is not looked into further, so this never asks for older pages (latestMessagePage
  // bridges a gap with them). setMessagePage keeps the older pages the reader loaded.
  // ponytail: a wake that saved over a page before its first event shows two cards until it ends; bridge here if that happens.
  const fresh = (): boolean => generation === state.generation && sessionId === state.sessionId && state.streams.get(sessionId) === current && !current.earlier;
  void call<MessagePage>('get_messages', { sessionId }).then(async newest => {
    const boundary = [...newest.messages].reverse().find(message => message.role === 'user' || message.role === 'coordination' || message.role === 'changes');
    if (boundary?.role !== 'coordination' || !fresh()) return;
    // The page reaches what is loaded, so it joins it as is; with a gap in between, the gap is loaded first.
    const known = [...state.messages].reverse().find(message => message.id > 0)?.id;
    const page = newest.hasOlder && known !== undefined && newest.messages[0]?.id > known ? await latestMessagePage(sessionId) : newest;
    if (!fresh()) return;
    // Redrawn even when the hold already ran out: the live card joins the exchange the page brought.
    setMessagePage(page); clearWakeHold(sessionId); scheduleStreamPaint({ rebuild: true });
  }).catch(report).finally(show);
}
/** `MESSAGE_LIMIT` in lib.rs. */
const MESSAGE_LIMIT = 16 * 1024 * 1024;
/** Agent events that start or end a run: the Files poll takes the quick rate while the open thread's agent works. A tool
 *  or a turn's changes may have changed files, and also reads them shortly after. */
const RUN_STATE_EVENTS = new Set<AgentEvent['kind']>(['turn_start', 'status', 'done']);
// Agent events during the startup read wait for the first task list (src/boot-replay.ts).
const bootReplay = createBootReplay({ deliver: onAgent, deleted: id => deletedSessions.has(id), state, reloadSessions, report, setBootThread: thread => bootSnapshot.hold(thread) });
const bootSnapshot = createBootSnapshot({ set: thread => threadPageCache.setBootThread(thread) });
function onAgent(event: AgentEvent): void {
  const { sessionId, kind } = event;
  if (deletedSessions.has(sessionId)) return;
  remoteStartAttached(sessionId);
  // A thread on no surface (not open, not the side thread, no Bots page) only records its state below; its rows draw
  // when it is shown. The side thread and the Bots page are checked here rather than in a queued task per token; tiles
  // check their own (a dragged tile's ghost is drawn without being listed).
  if (btwPanel.shownId() === sessionId) queueMicrotask(() => btwPanel.event(sessionId, kind));
  if (botsView) queueMicrotask(() => botsView?.agent(sessionId, kind));
  if ((kind === 'done' || kind === 'turn_start') && botForThread()) queueMicrotask(renderHeader);
  if (kind === 'done' && !tiles.has(sessionId)) tilePages.delete(sessionId);
  tiles.event(sessionId);
  noteStreamEvent(sessionId);
  // Managed workers share the tool-health history even though they have no sidebar task.
  if (kind === 'tool' && event.tool && event.tool.status !== 'running') recordTool(event.tool, sessionId);
  const s = taskOf(sessionId);
  if (kind === 'done') cancelSession(sessionId);
  if (kind === 'approval_cancelled' && event.requestId) cancelRequest('approval', sessionId, event.requestId);
  if (kind === 'input_cancelled' && event.requestId) cancelRequest('input', sessionId, event.requestId);
  // Managed workers are deliberately absent from sidebar/board task summaries.
  // Route their live output and approval forms to the team's worker inspector.
  if (!s) {
    // Queue synchronously so a cancellation cannot overtake the lazy-loaded worker view.
    if (kind === 'approval' || kind === 'input_request') {
      const owner = [...teams.values()].flatMap(team => team?.workers ?? []).find(worker => worker.sessionId === sessionId);
      if (workerActive(owner)) {
        notify(kind === 'approval' ? 'A worker needs your approval. Open Architect & workers.' : 'A worker needs your input. Open Architect & workers.', undefined, { important: true });
        notifyEvent(kind === 'approval' ? 'approval' : 'input', sessionId, 'A worker', event.requestId);
      }
    }
    void ensureArchitectView().then(view => {
      if (deletedSessions.has(sessionId)) return;
      view.receive(event);
      if (['approval', 'approval_cancelled', 'input_request', 'input_cancelled', 'done'].includes(kind)) refreshTeamProgress();
    }).catch(report);
    return;
  }
  onAccountPoolSwitch(event);
  // The open thread's agent at work: the Files tree and open file follow its edits within a poll tick, input or not.
  // After this event is handled, so a run it starts already counts as working (isRunning) when the poll picks its rate.
  if (sessionId === state.sessionId) {
    const tool = kind === 'tool' ? event.tool : undefined;
    const previous = tool && state.streams.get(sessionId)?.tools.find(item => item.key === 'tool:' + tool.id)?.content;
    const stdoutOnly = tool && toolKind(tool.name) === 'shell' && tool.status === 'running' && previous && typeof previous !== 'string' && previous.status === 'running' && previous.name === tool.name && previous.input === tool.input;
    if (kind === 'turn_changes' || kind === 'tool' && !stdoutOnly && !['read', 'search', 'web', 'fetch'].includes(toolKind(event.tool?.name ?? event.text))) queueMicrotask(noteFilePollActivity);
    else if (RUN_STATE_EVENTS.has(kind)) queueMicrotask(noteFilePollChange);
  }
  if (kind === 'task_settings') { const task = taskOf(sessionId); if (task) task.codexSettings = event.data as Session['codexSettings']; return; }
  if (kind === 'goal_ready') return;
  if (kind === 'goal_input') { const current = state.streams.get(sessionId); if (current) { finishLiveMessage(current, sessionId); current.tools.push({ key: 'goal:' + transientId--, content: 'Goal updated: ' + event.text, commentary: true }); current.revision++; if (sessionId === state.sessionId) scheduleStreamPaint(); } return; }
  if (kind === 'goal') {
    const task = taskOf(sessionId);
    if (task) { task.goalState = event.data as GoalState | null; if (task.id === state.sessionId) goalBanner.update(task.goalState ?? null); }
    return;
  }
  // Keep the final response intact until its persisted changes boundary arrives.
  if (kind === 'turn_complete') return;
  if (kind === 'turn_changes') { if (sessionId === state.sessionId) void projectRunner.refresh(); completeTurnChanges(event); return; }
  if (kind === 'turn_start') { pendingTeamEnds.delete(sessionId); return; }
  if (kind === 'commands_changed') { if (sessionId === state.sessionId) slashPicker?.refresh(true); return; }
  if (kind === 'subagent') { subagents.receive(sessionId, event.data); return; }
  // Hosts send `team` (a changed worker row) only for mirrors; it is not a local event kind.
  const workerRow = (kind as string) === 'team';
  if ((workerRow || kind === 'done' && teams.get(sessionId)) && taskOf(sessionId)?.remoteDevice) refreshMirrorTeam(sessionId);
  if (workerRow) return;
  // Native reports each steer's pending, delivered or failed state.
  if (kind === 'steer') { steerEvent(event); return; }
  if (kind === 'usage') {
    const usage = parseContextUsage(event.data);
    if (s && usage) {
      s.contextUsage = usage;
      const current = state.streams.get(s.id); if (current) current.contextUsage = usage;
      updateStatusContext(s);
      updateContextReadout(s);
    }
    return;
  }
  if (kind === 'done') {
    subagents.runEnded(sessionId);
    if (s && (s.id === state.sessionId || (state.inspector && s.projectId === state.projectId))) refreshFileLinks(workspaceContext(s));
    void detectPullRequest(sessionId);
    if (s && botProjects.has(s.projectId)) { if (sessionId !== state.sessionId) respondedBots.add(s.projectId); void refreshBotPreviews(); }
    queueOps.forgetSteers(sessionId);
    const finishing = { stream: state.streams.get(sessionId) ?? stream(sessionId), finishedAt: Date.now() };
    clearAgentInputs(finishing.stream);
    finishingStreams.set(sessionId, finishing);
    if (s) s.status = 'idle';
    setLiveStream(sessionId);
    // A turn that finished out of view (another thread, the board, another app) shows unread until opened.
    if (s && (s.id !== state.sessionId || !transcriptVisible() || !document.hasFocus())) { (unreviewed ??= readCollapsed(localStorage, UNREVIEWED_KEY)).add(s.id); saveUnreviewed(); }
    updateWorkTimer();
    // A failed or stopped run holds the queue; a clean finish sends the next queued message.
    const ending = runEndings.get(sessionId); runEndings.delete(sessionId);
    // A usage limit is silent even when the host reports the run as failed.
    const outcome = (event.data as { outcome?: string } | null)?.outcome;
    const notifyKind: 'done' | 'failed' | null = ending === 'limited' || ending === 'stopped' ? null : outcome ? (outcome === 'failed' ? 'failed' : outcome === 'successful' ? 'done' : null)
      : ending === 'failed' ? 'failed' : !ending ? 'done' : null;
    const team = teams.get(sessionId);
    if (!notifyKind || team?.status === 'paused' || team?.status === 'interrupted') pendingTeamEnds.delete(sessionId);
    else if (teamActive(team) || team?.workers.some(worker => workerActive(worker))) pendingTeamEnds.set(sessionId, { kind: notifyKind, title: (s.title ?? 'Task').replace(/ · You$/, '') });
    else notifyEvent(notifyKind, sessionId, (s.title ?? 'Task').replace(/ · You$/, ''));
    // Hold even an empty queue: a message saved a moment later must not slip past a failure or limit.
    const first = sendFirst.get(sessionId);
    if (first?.stopping) sendFirst.set(sessionId, { id: first.id });
    if (!webMode && !(s && botProjects.has(s.projectId))) {
      if (first?.stopping && ending === 'stopped') setQueueHold(sessionId, first.hold);
      else if (ending) setQueueHold(sessionId, ending);
    }
    scheduleLimitResumes();
    if (s && botProjects.has(s.projectId)) {
      if (ending === 'failed') failedBotProjects.add(s.projectId);
      else if (!ending) failedBotProjects.delete(s.projectId);
    }
    if (!ending) void maybeTurnChecks(sessionId);
    if (sessionId === state.sessionId) {
      presentStreamEnd();
      if (ending !== 'limited') prewarmWhenIdle('stream-end');
    }
    void applyNextBotModel(sessionId);
    void responseHandoff.finish(sessionId, finishing).finally(() => {
      if (taskOf(sessionId)?.resumeAtReset) scheduleLimitResumes();
      run(dispatchQueue(sessionId));
    }); return;
  }
  if (kind === 'session') return;
  if (kind === 'limited') {
    // The account is out for now: remember the reset, hold any queue, and say when it resets.
    const until = (event.data as { resetsAt?: number | null } | undefined)?.resetsAt ?? null;
    if (s) { s.limitedAt = Date.now(); s.limitedUntil = until; s.resumeAtReset = false; }
    runEndings.set(sessionId, 'limited');
    // A bot's limit already shows as its sidebar chip and above its composer.
    if (!sidebarBots.some(bot => bot.projectId === s?.projectId)) notify(`${s?.title ?? 'Task'}: ${event.text}${until ? ` · ${resetLabel(until)}` : ''}`);
    scheduleStreamNavigation(); if (sessionId === state.sessionId) renderComposer();
    scheduleLimitResumes();
    return;
  }
  if ((kind === 'approval_cancelled' || kind === 'input_cancelled') && !state.streams.has(sessionId)) return;
  const pendingChanges = state.streams.get(sessionId)?.pendingChanges;
  if (pendingChanges) materializeTurn(sessionId, pendingChanges);
  const firstEvent = !state.streams.has(sessionId); const current = stream(sessionId); if (s) { s.status = 'running'; s.taskStage = 'in_progress'; }
  if (sessionId === state.sessionId && workTimerParked) unparkWorkTimer();
  if (firstEvent) loadWakeExchange(sessionId, current);
  if ((kind as string) === 'note') {
    const pool = (event.data as { accountPool?: { connectionId?: unknown } } | undefined)?.accountPool;
    const marked = pool && (pool.connectionId === null || typeof pool.connectionId === 'string');
    const detail = accountSwitchDetail(event.text) ?? (marked && !event.text.startsWith(ACCOUNT_SWITCH_PREFIX) && event.text.trim() ? event.text : null);
    if (detail !== null) {
      const content = ACCOUNT_SWITCH_PREFIX + detail;
      const saved = current.accountSwitches.find(note => !note.eventSeen && note.content === content);
      if (saved) saved.eventSeen = true;
      else current.accountSwitches.push({ id: transientId--, sessionId, role: 'system', content, createdAt: Date.now(), eventSeen: true });
      current.revision++;
      if (sessionId === state.sessionId) announce('Account switched');
    }
  }
  const hiddenStream = !preview && sessionId !== state.sessionId && btwPanel.shownId() !== sessionId && !tiles.has(sessionId);
  let becameActive = false;
  if (kind === 'message_start') { if (!hiddenStream) finishLiveMessage(current, sessionId); }
  if (kind === 'text') {
    if (hiddenStream) {
      if (event.text) { current.omittedActivity = true; current.droppedActivity = true; }
    } else if (!applyLiveDelta(current, event)) resyncLiveText(sessionId, current, event);
    if (event.text.trim()) {
      updateStreamStatus(current, 'Generating response');
      current.lastResponseAt = Date.now();
      if (s) { becameActive = !activeTask(s); s.lastResponseAt = current.lastResponseAt; }
    }
  }
  // Not saved with the transcript, so the fold lives only while the turn streams.
  if ((kind as string) === 'thinking') {
    if (hiddenStream) {
      if (event.text) { current.omittedActivity = true; current.droppedActivity = true; }
    } else {
      current.thought.append(event.text);
    }
  }
  if (kind === 'tool') {
    const tool = event.tool;
    const key = tool ? 'tool:' + tool.id : 'live:' + transientId--;
    if (current.turnKey.startsWith('turn:live:')) current.turnKey = 'turn:' + key;
    if (hiddenStream) {
      current.omittedActivity = true; current.droppedActivity = true;
      if (tool) current.droppedTool = key;
      updateStreamStatus(current, tool?.status === 'running' ? `Running ${tool.name.slice(0, 80)}` : 'Working…');
      current.revision++;
    } else {
      const entry = { key, content: tool ?? event.text.slice(0, 8192) };
      const index = current.tools.findIndex(item => item.key === key);
      if (index < 0) finishLiveMessage(current, sessionId);
      if (index < 0) current.tools.push(entry); else current.tools[index] = entry;
      const running = tool?.status === 'running' ? tool : current.tools.find(item => typeof item.content !== 'string' && item.content.status === 'running')?.content;
      updateStreamStatus(current, running && typeof running !== 'string' ? `Running ${running.name.slice(0, 80)}` : 'Working…');
      trimLiveActivity(current, sessionId); current.revision++;
    }
  }
  if (kind === 'status') {
    updateStreamStatus(current, event.text);
    if (event.text === 'Stopping agent') clearAgentInputs(current);
  }
  if (kind === 'error') { if (runEndings.get(sessionId) !== 'limited') runEndings.set(sessionId, 'failed'); addLiveError(current, sessionId, event.text, savedErrorId(event.data), turnFailureOfData(event.data)); }
  if (kind === 'approval' && event.requestId) {
    if (current.approvals.get(event.requestId) !== event.text) {
      reviewedApprovalBatches.delete(sessionId);
      visibleApprovalRows.get(sessionId)?.delete(event.requestId);
    }
    current.approvals.set(event.requestId, event.text); current.revision++; updateStreamStatus(current, 'Waiting for approval');
    if (sessionId !== state.sessionId) notify(`${(s?.title ?? 'Task').replace(/ · You$/, '')} needs approval`, undefined, { important: true });
    notifyEvent('approval', sessionId, (s?.title ?? 'Task').replace(/ · You$/, ''), event.requestId);
  }
  if (kind === 'approval_cancelled' && event.requestId && current.approvals.delete(event.requestId)) {
    current.revision++; if (!current.approvals.size && current.status === 'Waiting for approval') updateStreamStatus(current, 'Continuing task');
    cancelRequest('approval', event.sessionId, event.requestId);
  }
  if (kind === 'input_request' && event.requestId && current.status !== 'Stopping agent' && !current.inputs.has(event.requestId)) {
    const requestId = event.requestId;
    current.inputs.set(requestId, createAgentInput(sessionId, requestId, event.data, () => {
      current.inputs.get(requestId)?.dispose(); current.inputs.delete(requestId); current.revision++;
      // Answered here: the native cancellation event may never reach this window.
      cancelRequest('input', event.sessionId, requestId);
      if (!current.inputs.size && current.status === 'Waiting for your answer') updateStreamStatus(current, 'Continuing task');
      if (sessionId === state.sessionId) renderStream();
      btwPanel.event(sessionId, 'input');
      scheduleStreamNavigation(true);
    }, Boolean(s?.remoteDevice), s?.projectId));
    current.revision++; updateStreamStatus(current, 'Waiting for your answer');
    // A question takes the keyboard only when the prompt is idle (empty; the open thread focuses it on its own).
    if (sessionId === state.sessionId && mountComposerInputs() && !promptField()?.value) current.inputs.get(requestId)?.focus();
    if (sessionId !== state.sessionId) notify(`${(s?.title ?? 'Task').replace(/ · You$/, '')} needs your answer`, undefined, { important: true });
    notifyEvent('input', sessionId, (s?.title ?? 'Task').replace(/ · You$/, ''), requestId);
  }
  if (kind === 'input_cancelled' && event.requestId) {
    current.inputs.get(event.requestId)?.dispose(); current.inputs.delete(event.requestId); current.revision++;
    if (!current.inputs.size && current.status === 'Waiting for your answer') updateStreamStatus(current, 'Continuing task');
    cancelRequest('input', event.sessionId, event.requestId);
  }
  // Tokens and tool snapshots do not change task navigation. Four busy agents
  // share one navigation frame only when a running/recency/approval state changes.
  const needsYou = kind === 'approval' || kind === 'approval_cancelled' || kind === 'input_request' || kind === 'input_cancelled';
  if (firstEvent || becameActive || needsYou) scheduleStreamNavigation(needsYou);
  if (sessionId !== state.sessionId) return;
  if (needsYou) {
    const held = wakeHolds.has(sessionId);
    if (held) clearWakeHold(sessionId);
    if (firstEvent || held) {
      renderStreamChrome();
      renderTranscript();
    } else renderStream();
  } else if (firstEvent) scheduleStreamPaint({ rebuild: !wakeHolds.has(sessionId), start: true });
  else scheduleStreamPaint();
}
/** One pending patch for the open thread. Deltas keep updating the model until its next allowed frame. */
type StreamPresentation = { rebuild?: boolean; start?: boolean; end?: boolean; handoff?: boolean };
type StreamPaint = StreamPresentation & { sessionId: string; generation: number };
function cancelStreamPaint(): void {
  cancelStreamWork(STREAM_PAINT_KEY); pendingStreamPaint = undefined;
}
function renderStreamChrome(): void {
  renderHeader();
  // A prompt held only by the thread's load still shows the run starting.
  if (promptField()?.disabled === false || threadLoading()) renderComposer();
}
function presentStreamEnd(): void {
  if ((pendingStreamPaint || typingQuietWait()) && transcriptVisible()) scheduleStreamPaint({ end: true });
  else { renderStream(); renderComposer(); }
}
function paintResponseHandoff(inFrame = false): void {
  // The saved card's bridge absorbs the space the composer releases at the swap.
  const card = document.querySelector('#stream-region .turn-card.is-live');
  handoffRect = card?.getBoundingClientRect();
  if (handoffRect && stickToBottom && liveCardSeen?.card === card) {
    // A forced layout can advance an animation or clamp the scroll before the observer follows it. Bridge from the
    // height and scroll the follower last held on screen, before a spring step that has yet to paint.
    const top = inFrame && followAt === document.timeline.currentTime ? followFrom : lastTranscriptTop;
    handoffRect.height = liveCardSeen.height;
    handoffRect.y += transcriptScroller.scrollTop - top;
  }
  renderComposer(); renderTranscript();
}
function scheduleStreamPaint(change: StreamPresentation = {}): void {
  if (!transcriptVisible()) return;
  const sessionId = state.sessionId, generation = state.generation;
  const pending = pendingStreamPaint;
  if (pending?.sessionId === sessionId && pending.generation === generation) {
    pending.rebuild ||= change.rebuild;
    pending.start ||= change.start;
    pending.end ||= change.end;
    pending.handoff ||= change.handoff;
    return;
  }
  cancelStreamPaint();
  const patch = pendingStreamPaint = { ...change, sessionId, generation };
  scheduleStreamWork(STREAM_PAINT_KEY, () => {
    pendingStreamPaint = undefined;
    if (state.sessionId !== sessionId || state.generation !== generation || !transcriptVisible()) return;
    if (patch.start) renderStreamChrome();
    if (patch.handoff) paintResponseHandoff(true);
    else {
      if (patch.rebuild) renderTranscript(); else renderStream();
      if (patch.end) renderComposer();
    }
  });
}

/** Whether two listings hold the same entries in the same order: the fields `list_files` returns, compared in place, so a
 *  poll of an unchanged tree builds no strings (it used to JSON.stringify both sides every 2 s). */
function sameListing(current: FileEntry[] | undefined, next: FileEntry[]): boolean {
  const before = current ?? [];
  if (before.length !== next.length) return false;
  for (let i = 0; i < next.length; i++) {
    const a = before[i], b = next[i];
    if (a.name !== b.name || a.path !== b.path || a.isDir !== b.isDir) return false;
  }
  return true;
}
function activeRepoRoot(): string | undefined {
  const p = project();
  if (!p || !p.additionalFolders?.length) return undefined;
  return state.selectedRepoRoot || p.path;
}
function activeRepoStatus(): WorkspaceRepoStatus | undefined {
  if (!state.repoStatuses.length) return undefined;
  return state.repoStatuses.find(r => r.key === state.selectedRepoRoot) ?? state.repoStatuses[0];
}
function folderKey(path: string, root?: string): string { return root ? `${root}\0${path}` : path; }
function splitFolderKey(key: string): { path: string; root?: string } {
  const at = key.indexOf('\0');
  return at < 0 ? { path: key } : { root: key.slice(0, at), path: key.slice(at + 1) };
}
/** Re-reads the open tree; true when it changed and was redrawn. */
async function refreshExplorerFiles(): Promise<boolean> {
  const p = project();
  if (!p || session()?.remoteDevice || state.inspectorTab !== 'files' || !state.inspector || state.inspectorLoading) return false;
  const key = workspaceKey(), context = workspaceContext();
  const roots = projectRoots(p);
  if (roots.length <= 1) {
    const folders = ['', ...state.openFolders];
    const results = await Promise.allSettled(folders.map(entry => {
      const { path, root } = splitFolderKey(entry);
      return call<FileEntry[]>('list_files', { ...context, path, ...(root ? { root } : {}) });
    }));
    if (key !== workspaceKey()) return false;
    let changed = false;
    results.forEach((result, i) => {
      if (result.status !== 'fulfilled') return;
      if (!folders[i]) {
        if (!sameListing(state.files, result.value) || state.filesError) { state.files = result.value; state.filesError = ''; changed = true; }
      } else if (state.openFolders.has(folders[i]) && !sameListing(state.folderFiles.get(folders[i]), result.value)) {
        state.folderFiles.set(folders[i], result.value); changed = true;
      }
    });
    if (changed) renderInspector();
    return changed;
  }
  const targets = [
    ...roots.map(r => ({ isRoot: true, key: r.key, path: '', root: r.key })),
    ...[...state.openFolders].map(entry => { const split = splitFolderKey(entry); return { isRoot: false, key: entry, path: split.path, root: split.root ?? p.path }; }),
  ];
  const results = await Promise.allSettled(targets.map(t => call<FileEntry[]>('list_files', { ...context, path: t.path, root: t.root })));
  if (key !== workspaceKey()) return false;
  let changed = false;
  results.forEach((result, i) => {
    if (result.status !== 'fulfilled') return;
    const t = targets[i];
    if (t.isRoot) {
      if (!sameListing(state.rootFiles.get(t.key), result.value)) { state.rootFiles.set(t.key, result.value); changed = true; }
      if (t.key === p.path && (!sameListing(state.files, result.value) || state.filesError)) { state.files = result.value; state.filesError = ''; changed = true; }
    } else if (state.openFolders.has(t.key) && !sameListing(state.folderFiles.get(t.key), result.value)) {
      state.folderFiles.set(t.key, result.value); changed = true;
    }
  });
  if (changed) renderInspector();
  return changed;
}

/** A thread switch within the workspace whose status loaded this long ago (ms) reuses it rather than reloading the
 *  status, file list and jj state and redrawing the inspector; anything that changes the files refreshes it itself. */
const INSPECTOR_FRESH_MS = 5000;
/** The workspace refreshInspector last loaded cleanly, and when. */
let inspectorLoaded: { key: string; at: number } | undefined;
/** refreshInspector, unless the same workspace loaded cleanly a moment ago and nothing cleared it since. */
async function refreshInspectorIfStale(drawCached = false): Promise<void> {
  const fresh = inspectorLoaded?.key === workspaceKey() && Date.now() - inspectorLoaded.at < INSPECTOR_FRESH_MS;
  if (fresh && !state.inspectorLoading && state.git && !state.gitError && !state.filesError) {
    if (drawCached) renderInspector();
    return;
  }
  await refreshInspector();
}
async function refreshInspector(): Promise<void> {
  finishPendingDraftOpen();
  void projectRunner.refresh();
  const request = ++inspectorRequest;
  const p = project(); if (!p) { state.git = null; state.repoStatuses = []; state.selectedRepoRoot = ''; state.jj = null; state.files = []; state.rootFiles.clear(); state.gitError = ''; state.filesError = ''; state.inspectorLoading = false; renderInspector(); return; }
  state.inspectorLoading = true; renderInspector();
  const id = p.id, folders = [...state.openFolders], context = workspaceContext(), key = workspaceKey();
  const roots = projectRoots(p);
  if (roots.length > 1) {
    if (state.rootOpenKey !== key) {
      state.rootOpenKey = key;
      state.openRootFolders = new Set(roots.map(r => r.key));
    }
    if (!state.selectedRepoRoot || !roots.some(r => r.key === state.selectedRepoRoot)) state.selectedRepoRoot = roots[0].key;
    const selectedRoot = state.selectedRepoRoot || roots[0].key;
    const [repoResult, jjResult, rootListings, children] = await Promise.all([
      call<WorkspaceRepoStatus[]>('git_workspace_status', { ...context, attended: true }).then(v => ({ ok: true as const, v }), e => ({ ok: false as const, e })),
      call<JjStatus>('jj_status', { ...context, root: selectedRoot, attended: true }).then(v => ({ ok: true as const, v }), () => ({ ok: false as const })),
      Promise.allSettled(roots.map(r => call<FileEntry[]>('list_files', { ...context, path: '', root: r.key }))),
      Promise.allSettled(folders.map(entry => { const s = splitFolderKey(entry); return call<FileEntry[]>('list_files', { ...context, path: s.path, root: s.root ?? p.path }); })),
    ]);
    if (request !== inspectorRequest || id !== state.projectId || key !== workspaceKey()) return;
    state.rootFiles.clear();
    rootListings.forEach((result, i) => {
      if (result.status === 'fulfilled') state.rootFiles.set(roots[i].key, result.value);
    });
    children.forEach((result, index) => {
      const fKey = folders[index];
      if (result.status === 'fulfilled' && state.openFolders.has(fKey)) state.folderFiles.set(fKey, result.value);
    });
    state.inspectorLoading = false;
    state.repoStatuses = repoResult.ok ? repoResult.v : [];
    const active = activeRepoStatus();
    const git = active?.git ?? null;
    state.git = git && state.git && JSON.stringify(git) === JSON.stringify(state.git) ? state.git : git;
    state.gitError = !repoResult.ok ? errorText(repoResult.e) || 'Git status could not be loaded.' : active?.error ?? '';
    state.files = state.rootFiles.get(p.path) ?? [];
    state.filesError = rootListings.every(r => r.status === 'rejected') ? 'The workspace folders could not be read.' : '';
    state.jj = jjResult.ok ? jjResult.v : null;
    inspectorLoaded = repoResult.ok ? { key, at: Date.now() } : undefined;
    noteChangedPaths(state.repoStatuses.flatMap(r => r.git.files.map(file => file.path)));
    if (worktreeMissing(session(), state.gitError)) refreshCheckoutDesign(id);
    renderInspector(); renderHeader(); fileTabs.reload();
    return;
  }
  state.repoStatuses = []; state.selectedRepoRoot = ''; state.rootFiles.clear();
  const [results, children] = await Promise.all([
    Promise.allSettled([call<GitStatus>('git_status', { ...context, attended: true }), call<FileEntry[]>('list_files', { ...context, path: '' }), call<JjStatus>('jj_status', { ...context, attended: true })]),
    Promise.allSettled(folders.map(entry => { const s = splitFolderKey(entry); return call<FileEntry[]>('list_files', { ...context, path: s.path, ...(s.root ? { root: s.root } : {}) }); })),
  ]);
  if (request !== inspectorRequest || id !== state.projectId || key !== workspaceKey()) return;
  // Only folders still open take the new listing; a failed read keeps the last one rather than collapsing the folder.
  children.forEach((result, index) => {
    const fKey = folders[index];
    if (result.status === 'fulfilled' && state.openFolders.has(fKey)) state.folderFiles.set(fKey, result.value);
  });
  state.inspectorLoading = false;
  // An unchanged status keeps its object, so the Changes view does not refetch every loaded diff for nothing.
  const git = results[0].status === 'fulfilled' ? results[0].value : null;
  state.git = git && state.git && JSON.stringify(git) === JSON.stringify(state.git) ? state.git : git;
  inspectorLoaded = results.every(result => result.status === 'fulfilled') ? { key, at: Date.now() } : undefined;
  // The diff engine's pool warms these files' grammars first when something starts it.
  noteChangedPaths(state.git?.files.map(file => file.path) ?? []);
  state.gitError = results[0].status === 'rejected' ? errorText(results[0].reason) || 'Git status could not be loaded.' : '';
  if (worktreeMissing(session(), state.gitError)) refreshCheckoutDesign(id);
  state.files = results[1].status === 'fulfilled' ? results[1].value : [];
  state.jj = results[2].status === 'fulfilled' ? results[2].value : null;
  state.filesError = results[1].status === 'rejected' ? errorText(results[1].reason) || 'The folder could not be read.' : '';
  renderInspector(); renderHeader(); fileTabs.reload();
}
/** The simulator panel stays mounted once opened; hiding it stops its frames. */
function syncSimulatorPanel(): void {
  const wanted = state.inspector && state.inspectorTab === 'simulator' && !inspectorSuppressed;
  $('#simulator-panel').hidden = !wanted;
  if (wanted) { $('#inspector-content').hidden = true; $('#inspector-refresh').hidden = true; }
  if (!wanted) { simulatorPanel?.hide(); return; }
  if (simulatorPanel) { simulatorPanel.show(); return; }
  simulatorLoading ??= import('./simulator').then(({ mountSimulator }) => {
    simulatorPanel = mountSimulator($('#simulator-panel'), {
      call, notify, notifyError,
      choose: (anchor, title, items, onSelect) => void showChoices(anchor, { title, width: 300, items, onSelect: id => { closeChoiceMenu(); onSelect(id); } }),
      listen: (name, callback) => subscribe(name, callback),
    });
    if (state.inspector && state.inspectorTab === 'simulator' && !inspectorSuppressed) simulatorPanel.show();
  }).catch(error => { simulatorLoading = undefined; report(error); });
}
/** The VM panel stays mounted once opened; hiding it stops its frames. */
function syncVmPanel(): void {
  const wanted = isMac && state.inspector && state.inspectorTab === 'vm' && !inspectorSuppressed;
  $('#vm-panel').hidden = !wanted;
  if (wanted) { $('#inspector-content').hidden = true; $('#inspector-refresh').hidden = true; }
  if (!wanted) { vmPanel?.hide(); return; }
  if (vmPanel) { vmPanel.show(); return; }
  vmLoading ??= import('./vm-panel').then(({ mountVmPanel }) => {
    vmPanel = mountVmPanel($('#vm-panel'), {
      call, notify,
      choose: (anchor, title, items, onSelect) => void showChoices(anchor, { title, width: 300, items, onSelect: id => { closeChoiceMenu(); onSelect(id); } }),
      project: () => project()?.path ?? null,
    });
    if (state.inspector && state.inspectorTab === 'vm' && !inspectorSuppressed) vmPanel.show();
  }).catch(error => { vmLoading = undefined; report(error); });
}
/** The thread's visual progress PiP: conversation view only, never on the new-task page. */
function syncProgressPip(): void {
  const id = isPendingDraft(state.sessionId) ? '' : state.sessionId, allowed = Boolean(id) && state.view === 'conversation' && !newTaskView();
  if (progressPip) { progressPip.update(id, allowed, allowed && isRunning()); return; }
  if (!id) return;
  progressPipLoading ??= import('./progress-pip').then(({ mountProgressPip }) => {
    progressPip = mountProgressPip($('#progress-pip'), { call, notify, notifyError });
    syncProgressPip();
  }).catch(error => { progressPipLoading = undefined; report(error); });
}
/** The thread's Colab runtimes pip, shown where the progress PiP is. Its module loads only once Colab is in use:
 * a `colab-runtime` event arrived, Colab is connected, or the thread is a Colab cloud task. */
function syncColabPip(): void {
  const id = isPendingDraft(state.sessionId) ? '' : state.sessionId, allowed = Boolean(id) && state.view === 'conversation' && !newTaskView();
  if (colabPip) { colabPip.update(id, allowed); return; }
  if (!id || !(colabInUse || session()?.cloud?.provider === 'colab')) return;
  colabPipLoading ??= import('./colab-pip').then(({ mountColabPip }) => {
    colabPip = mountColabPip($('#colab-pip'), { call, notifyError, announce });
    syncColabPip();
  }).catch(error => { colabPipLoading = undefined; report(error); });
}
function onColabRuntime(event: { sessionId?: string; runtimes?: unknown } | null): void {
  if (!event?.sessionId) return;
  const fresh = !colabInUse;
  colabInUse = true;
  if (colabPip) { colabPip.set(event.sessionId, event.runtimes); return; }
  // Not mounted yet: mounting loads the open thread's list without reading it out, so the change that mounted it
  // is handed over once the pip is up. The first event since launch is a handoff, announced whole: until now
  // Colab was not in use, so its runtimes are all news. A later one waits on the first list like any other.
  const { sessionId, runtimes } = event;
  syncColabPip();
  void colabPipLoading?.then(() => colabPip?.set(sessionId, runtimes, fresh));
}
// Design Studio: board cards and tool rows open boards in Full View; tool rows arrive with transcripts, tiles and worker
// panels, so only where transcripts live is watched (the work area and the Agents flyout), never the whole app.
design.install();
design.observe([$('.work-area'), $('#agents-flyout')]);
function syncBrowserPanel(): void {
  const wanted = state.inspector && state.inspectorTab === 'browser' && !inspectorSuppressed;
  const owner = state.sessionId;
  const ownerKey = `${owner}:${workspaceKey()}`;
  $('#browser-toggle').classList.toggle('active', wanted);
  $('#browser-panel').hidden = !wanted;
  $('#inspector-content').hidden = wanted;
  $('#inspector-refresh').hidden = wanted;
  if (browserWanted === wanted && browserOwner === ownerKey) { browserPanel?.refresh(); return; }
  browserWanted = wanted; browserOwner = ownerKey;
  const revision = ++browserRevision;
  const previous = browserPanel; browserPanel = undefined;
  // Stop accepting the old task's page events before any asynchronous teardown.
  const closing = previous?.close();
  // Observe an early rejection now; the serialized lifecycle still awaits and
  // reports the original failure before mounting another guest.
  void closing?.catch(() => {});
  $('#browser-panel').replaceChildren();
  browserLifecycle = browserLifecycle.catch(report).then(async () => {
    await closing;
    if (!browserWanted || revision !== browserRevision) return;
    const { mountBrowser } = await import('./browser');
    if (!browserWanted || revision !== browserRevision) return;
    // A superseded mount may still be awaiting subscriptions. Its detached host
    // must stay intact until that mount returns and can dispose itself.
    const mount = document.createElement('div'); mount.className = 'browser-panel browser-instance';
    $('#browser-panel').append(mount);
    const panel = await mountBrowser(mount, {
      taskId: owner && !isPendingDraft(owner) ? owner : undefined,
      task: () => state.sessionId === owner && session() && !isPendingDraft(owner) && !isRunning() && !threadLoading() ? owner : undefined,
      navigated: url => { if (revision === browserRevision && state.sessionId === owner) state.browserUrl = url; },
      attach: attachBrowserContext,
      test: (url, anchor) => run(openJevTests(url, anchor)),
      close: () => { state.inspector = chooseInspector(false); renderInspector(); },
    });
    if (!browserWanted || revision !== browserRevision) { await panel.close(); return; }
    browserPanel = panel;
    if (state.browserUrl) await panel.navigate(state.browserUrl);
  });
  run(browserLifecycle);
}
async function performAgentUiAction(request: AgentUiAction): Promise<unknown> {
  const active = async () => {
    const pending = await call<boolean>('agent_ui_request_active', { requestId: request.requestId });
    if (!pending || !transcriptVisible() || state.sessionId !== request.sessionId) throw new Error('App action is no longer active for the visible task.');
  };
  const opening = overlayOpenRequest;
  await active();
  const { action, args } = request;
  if (action === 'open_task') {
    if (opening === overlayOpenRequest) await selectSession(String(args.taskId), false, undefined, 'restore');
    return { opened: state.sessionId === args.taskId };
  }
  if (action === 'open_file') { if (args.view === 'rendered' || args.view === 'raw') (await import('./document-viewer')).setDocumentView(String(args.path), args.view); await openFile(String(args.path), 'file', false, workspaceContext(), false, false); return { opened: fileTabs.active === args.path }; }
  if (action === 'open_terminal') { if (!terminalPanel.open) await toggleTerminal(); return { opened: terminalPanel.open }; }
  if (action === 'run_project') return projectRunner.run(request.requestId, active);
  if (action === 'preview_file') { await previewFile(String(args.path), workspaceContext(), active, false); return { opened: true }; }
  if (action === 'open_browser') {
    state.inspector = true; state.inspectorTab = 'browser'; renderInspector();
    await browserLifecycle; await active();
    if (!browserPanel) throw new Error('Browser could not be opened.');
    return browserPanel.navigate(String(args.url));
  }
  if (!browserPanel || !state.inspector || state.inspectorTab !== 'browser') throw new Error('Open the browser in this task first.');
  if (action === 'read_browser' || action === 'browser_click' || action === 'browser_type') return call('browser_inspect', {
    action: action === 'read_browser' ? 'read' : action === 'browser_click' ? 'click' : 'type',
    ...(action !== 'read_browser' ? { selector: args.selector, text: args.text } : {}),
    requestId: request.requestId,
    ...(args.expectedUrl !== undefined ? { expectedUrl: args.expectedUrl } : {}),
    ...(args.expectedDocumentGeneration !== undefined ? { expectedDocumentGeneration: args.expectedDocumentGeneration } : {}),
    ...(args.expectedTaskId !== undefined ? { expectedTaskId: args.expectedTaskId } : {}),
  });
  if (action === 'browser_action') { await call('browser_action', { action: args.action }); return { dispatched: true }; }
  if (action === 'capture_browser') {
    const screenshot = await call<import('./types').BrowserScreenshot>('browser_capture');
    return { path: screenshot.path, url: screenshot.url, title: screenshot.title, width: screenshot.width, height: screenshot.height };
  }
  throw new Error('Unknown app action.');
}
/** Adds the selected view's tab when something opened it, then draws the strip in the open order. */
/** Keeps the selected tab clear of the sticky + and of the 16px edge fades (inspector-bar.css), which end at the strip's scroll ends. */
function revealSelectedTab(): void {
  const nav = $('.inspector-tabs'), add = nav.querySelector<HTMLElement>('.inspector-tab-add')!;
  const current = nav.querySelector<HTMLElement>(':scope>.inspector-tab:has(>.selected):not([hidden])');
  if (!current || !nav.clientWidth) return;
  const strip = nav.getBoundingClientRect(), box = current.getBoundingClientRect(), fade = 16;
  const start = strip.left + fade, end = strip.right - fade - (add.hidden ? 0 : add.offsetWidth);
  if (box.left < start) nav.scrollLeft -= start - box.left;
  else if (box.right > end) nav.scrollLeft += box.right - end;
}
// A tab can change the panel's width after it draws (the browser view is wider).
new ResizeObserver(revealSelectedTab).observe($('.inspector-tabs'));
/** The strip is one Tab stop: the focused tab while focus is in the strip, else the selected one. Close buttons stay out
 * of the Tab order (Delete closes the focused tab). */
const stripTabs = (nav: HTMLElement): HTMLElement[] => [...nav.querySelectorAll<HTMLElement>(':scope>.inspector-tab:not([hidden])>.inspector-tab-button')];
function rovingTabs(nav: HTMLElement, focus?: HTMLElement): void {
  const tabs = stripTabs(nav), stop = focus ?? tabs.find(tab => tab === document.activeElement) ?? tabs.find(tab => tab.classList.contains('selected')) ?? tabs[0];
  for (const tab of nav.querySelectorAll<HTMLElement>('.inspector-tab-button')) tab.tabIndex = tab === stop ? 0 : -1;
}
$('.inspector-tabs').addEventListener('keydown', event => {
  const nav = event.currentTarget as HTMLElement, current = (event.target as HTMLElement).closest<HTMLElement>('.inspector-tab-button');
  if (!current || event.altKey || event.metaKey || event.ctrlKey) return;
  const tabs = stripTabs(nav), index = tabs.indexOf(current);
  if (event.key === 'Delete' || event.key === 'Backspace') {
    const close = current.parentElement!.querySelector<HTMLElement>('.inspector-tab-close');
    if (!close || close.hidden) return;
    event.preventDefault();
    const neighbour = tabs[index + 1] ?? tabs[index - 1];
    closeInspectorTab(close.dataset.view as PanelView);
    const next = neighbour?.isConnected && !neighbour.closest('[hidden]') ? neighbour : stripTabs(nav).find(tab => tab.classList.contains('selected'));
    if (next) { rovingTabs(nav, next); next.focus(); }
    return;
  }
  const target = event.key === 'ArrowRight' ? tabs[(index + 1) % tabs.length] : event.key === 'ArrowLeft' ? tabs[(index - 1 + tabs.length) % tabs.length]
    : event.key === 'Home' ? tabs[0] : event.key === 'End' ? tabs.at(-1) : undefined;
  if (!target) return;
  event.preventDefault();
  rovingTabs(nav, target);
  target.focus();
  target.scrollIntoView({ block: 'nearest', inline: 'nearest' });
});
$('.inspector-tabs').addEventListener('focusout', event => {
  const nav = event.currentTarget as HTMLElement;
  if (!nav.contains(event.relatedTarget as Node | null)) rovingTabs(nav);
});
/** Saves the strip, as it will be once Full View ends while Full View holds the inspector (design-full-view.ts). */
function persistInspectorTabs(): void { saveTabs(localStorage, design.storedTabs(inspectorTabs)); }
function renderInspectorTabs(pullLinked: boolean): void {
  const tabs = openTab(inspectorTabs, state.inspectorTab);
  if (!sameTabs(tabs, inspectorTabs)) { inspectorTabs = tabs; persistInspectorTabs(); }
  const nav = $('.inspector-tabs'), add = nav.querySelector<HTMLElement>('.inspector-tab-add')!;
  const shown = tabs.open.filter(view => view !== 'pull' || pullLinked);
  const items = [...nav.querySelectorAll<HTMLElement>(':scope>.inspector-tab')];
  for (const item of items) {
    const view = item.dataset.view as PanelView, selected = view === state.inspectorTab;
    item.hidden = !shown.includes(view);
    item.querySelector<HTMLElement>('.inspector-tab-close')!.hidden = shown.length < 2;
    const tab = item.querySelector<HTMLElement>('.inspector-tab-button')!;
    tab.classList.toggle('selected', selected);
    tab.setAttribute('aria-selected', String(selected));
  }
  rovingTabs(nav);
  // Move nodes only when the order changed, so a focused tab keeps focus.
  if (items.filter(item => !item.hidden).map(item => item.dataset.view).join() !== shown.join()) for (const view of shown) nav.insertBefore(items.find(item => item.dataset.view === view)!, add);
  add.hidden = !closedViews(tabs, INSPECTOR_AVAILABLE.filter(view => view !== 'pull' || pullLinked)).length;
  revealSelectedTab();
}
function openInspectorView(view: InspectorView): void {
  const tab = document.querySelector<HTMLElement>(`.inspector-tab[data-view="${view}"] .inspector-tab-button`);
  if (tab) run(action(tab.dataset.action!, tab));
}
/** ⌘⇧B, the dock's toggle and the strip's "Hide inspector". From Full View the Studio is the inspector: hiding it ends
 *  Full View with the inspector closed on the tab it showed before, so the next toggle reopens that tab, not Design. */
function toggleInspector(): void {
  // Hiding the inspector brings a closed thread pane back for good: the window is never left empty.
  if (state.inspector && !inspectorSuppressed) chooseThreadPaneClosed(false);
  if (design.fullActive()) { chooseInspector(false); design.endFullView('hide'); return; }
  design.cancelColdOpen('hide');
  state.inspector = chooseInspector(inspectorSuppressed || !state.inspector); inspectorSuppressed = false; renderInspector();
}
/** ⌘\, the dock's Hide thread, the strip's Show thread and the command palette. Closing the thread with the inspector
 *  hidden opens the inspector first, so the main area is never empty. Focus left in what hides moves to the other toggle. */
function toggleThreadPane(): void {
  if (state.view !== 'conversation' || state.sharedChannelId || design.isFullView()) return;
  const hide = !$('.workspace').classList.contains('thread-closed');
  chooseThreadPaneClosed(hide);
  if (hide && !(state.inspector && !inspectorSuppressed)) { inspectorSuppressed = false; state.inspector = chooseInspector(true); }
  const strip = $('#thread-pane-show'), stripFocused = document.activeElement === strip;
  renderInspector();
  if (hide && $('#main-pane').contains(document.activeElement)) strip.focus({ preventScroll: true });
  else if (!hide && stripFocused) $('#thread-pane-toggle').focus({ preventScroll: true });
}
function closeInspectorTab(view: PanelView): void {
  const next = closeTab(inspectorTabs, view);
  if (next === inspectorTabs) return;
  // Pointer and keyboard closes alike: the thread's boards do not bring the Design tab back.
  if (view === 'design') design.dismissThreadTab();
  const wasSelected = state.inspectorTab === view;
  inspectorTabs = next; persistInspectorTabs();
  // Closing Design from Full View hands the inspector back as it was before (closed, say, on Changes), never Design.
  if (view === 'design' && wasSelected && design.fullActive()) {
    ++fileRequest;
    design.endFullView('close-design', true, next.selected);
    if (state.inspector && !inspectorSuppressed) document.querySelector<HTMLElement>(`.inspector-tab[data-view="${state.inspectorTab}"] .inspector-tab-button`)?.focus();
    return;
  }
  if (wasSelected || view === 'design') design.cancelColdOpen('switch');
  if (wasSelected) { ++fileRequest; state.inspectorTab = next.selected; state.selectedKind = ''; }
  renderInspector();
  if (wasSelected) document.querySelector<HTMLElement>(`.inspector-tab[data-view="${state.inspectorTab}"] .inspector-tab-button`)?.focus();
}
async function showInspectorViews(anchor: HTMLElement): Promise<void> {
  const pullLinked = Boolean(githubEnabled() && session()?.pullRequest);
  const views = closedViews(inspectorTabs, INSPECTOR_AVAILABLE.filter(view => view !== 'pull' || pullLinked));
  await showChoices(anchor, { title: 'Open view', width: 240, actions: true, items: views.map(view => ({ id: view, label: INSPECTOR_TITLES[view], icon: INSPECTOR_ICONS[view] })), onSelect: id => { closeChoiceMenu(); openInspectorView(id as InspectorView); } });
}
/** One Changes view lives while the Changes tab shows the same checkout, so folds, scroll and loaded diffs survive refreshes. */
let changesView: ChangesView | undefined, changesViewKey = '';
/** The workspace whose file explorer drawInspector last mounted: a refresh of that same workspace keeps it on screen. */
let filesViewKey = '';
function disposeChangesView(): void { changesView?.dispose(); changesView = undefined; changesViewKey = ''; }
/* The Changes view (and its stylesheet) loads with the first inspector that shows it, not with the window. */
let changesModule: typeof import('./changes-view') | undefined, changesModuleLoad: Promise<void> | undefined;
function loadChangesModule(): Promise<void> {
  changesModuleLoad ??= import('./changes-view').then(module => { changesModule = module; }, error => { changesModuleLoad = undefined; throw error; });
  return changesModuleLoad;
}
/** The agent that writes commit messages: the saved one, else the default agent when
 *  it can, else the first installed agent that can. */
function commitMessageChoice(): { provider: ProviderId; model: string } {
  const saved = readChoice();
  if (saved) return { provider: saved.provider, model: saved.model || rememberedModel(saved.provider) };
  if (supportsCommitMessages(state.defaultProvider)) return { provider: state.defaultProvider, model: rememberedModel(state.defaultProvider) };
  const installed = COMMIT_PROVIDERS.find(id => provider(id)?.installed);
  return { provider: installed ?? COMMIT_PROVIDERS[0], model: rememberedModel(installed ?? COMMIT_PROVIDERS[0]) };
}
function showChangesView(target: HTMLElement, key: string): void {
  if (!changesModule) {
    if (!target.querySelector(':scope>[data-changes-loading]')) target.innerHTML = `<div class="inspector-empty" role="status" data-changes-loading>${icon('refresh')}<p>Loading changes…</p></div>`;
    loadChangesModule().then(() => {
      if (target.isConnected && target.querySelector(':scope>[data-changes-loading]') && state.inspectorTab === 'changes' && !state.selectedKind && state.git?.isRepo) showChangesView(target, key);
    }).catch(error => { if (target.isConnected) target.innerHTML = `<div class="inspector-empty" role="alert">${icon('alert')}<p>${escape(errorText(error))}</p></div>`; });
    return;
  }
  const { mountChangesView } = changesModule;
  if (!changesView || changesViewKey !== key || !target.querySelector(':scope>.changes-view,:scope>.changes-with-repos>.changes-view')) {
    disposeChangesView();
    const host = document.createElement('div');
    const repoRoot = activeRepoRoot();
    if (state.repoStatuses.length > 1) {
      const wrap = document.createElement('div');
      wrap.className = 'changes-with-repos';
      const bar = document.createElement('div');
      bar.className = 'ds-seg repo-switcher';
      bar.setAttribute('role', 'tablist');
      bar.setAttribute('aria-label', 'Workspace repositories');
      bar.innerHTML = state.repoStatuses.map(r => {
        const selected = r.key === (activeRepoStatus()?.key ?? '');
        const count = r.git.isRepo && r.git.files.length ? `<span class="repo-switcher-count">${r.git.files.length}</span>` : '';
        return `<button type="button" role="tab" aria-selected="${selected}" data-action="select-repo-root" data-root="${escape(r.key)}" title="${escape(r.path)}">${escape(r.alias)}${count}</button>`;
      }).join('');
      trackSegment(bar, bar.querySelector<HTMLElement>('[aria-selected="true"]'));
      wrap.append(bar, host);
      target.replaceChildren(wrap);
    } else {
      target.replaceChildren(host);
    }
    const baseCtx = workspaceContext();
    const context = repoRoot ? { ...baseCtx, root: repoRoot } : baseCtx;
    changesView = mountChangesView(host, {
      loadDiff: (path, staged) => call<string>('git_diff', { ...context, path, staged, attended: true }),
      stage: (paths, staged) => stage(paths, staged, repoRoot),
      commit: async message => { const result = await call<string>('git_commit', { ...context, message, attended: true }); await refreshInspector(); notify(result || 'Changes committed'); },
      generate: () => {
        const choice = commitMessageChoice();
        return call<string>('commit_message_generate', { ...context, provider: choice.provider, model: choice.model, staged: !includeUnstaged(), attended: true });
      },
      openFile: path => { state.inspectorTab = 'files'; run(openFile(path, 'file', false, repoRoot ? { ...baseCtx, root: repoRoot } : baseCtx)); },
      refresh: () => run(refreshInspector()),
      notify, notifyError,
      choose: (anchor, title, items, onSelect, live) => void showChoices(anchor, { title, width: 260, actions: !items.some(item => item.selected !== undefined), items, keepOpen: live?.keepOpen, onOpen: live?.onOpen, afterClose: live?.onClose, onSelect: id => { if (!live?.keepOpen?.(id)) closeChoiceMenu(); onSelect(id); } }),
      compare: {
        branches: () => call<BranchList>('git_branches', { ...context, attended: true }),
        files: (base, commit) => call<GitCompare>('git_compare', { ...context, base, commit, attended: true }),
        diff: (base, commit, path) => call<string>('git_compare_diff', { ...context, base, commit, path, attended: true }),
      },
      worktree: () => { if (!isPendingDraft(state.sessionId)) worktrees.openDialog(newTaskView() ? 'attach' : 'new'); },
    });
    changesViewKey = key;
  }
  changesView.update(state.git, undefined);
}
/** Files tab rows, VS Code style: open folders list their children inline, indented by depth. */
function fileTree(files: FileEntry[], depth: number, root?: string): string {
  const rootAttr = root ? ` data-root="${escape(root)}"` : '';
  return files.map(file => {
    const fKey = folderKey(file.path, root);
    const open = file.isDir && state.openFolders.has(fKey), path = escape(file.path);
    const row = `<div class="file-row" data-id="file:${escape(fKey)}" style="--depth:${depth}"><button data-action="${file.isDir ? 'toggle-file-folder' : 'open-file'}" data-path="${path}"${rootAttr}${file.isDir ? ` aria-expanded="${open}"` : ''}>${file.isDir ? icon('chevron', 'file-twisty') : '<span class="file-twisty"></span>'}${fileIcon(file.name, file.isDir)}<span>${escape(file.name)}</span></button>${!file.isDir && /\.svg$/i.test(file.path) ? button('view-source', 'View source of ' + file.name, 'file', 'file-attach', `data-path="${path}"${rootAttr}`) : ''}${!file.isDir ? button('attach-file', 'Attach ' + file.name, 'plus', 'file-attach', `data-path="${path}"${rootAttr}`) : ''}${button('file-menu', 'Actions for ' + file.name, 'more', 'file-attach', `data-path="${path}"${rootAttr} data-directory="${file.isDir}" aria-haspopup="menu"`)}</div>`;
    return row + (open ? fileTree(state.folderFiles.get(fKey) ?? [], depth + 1, root) : '');
  }).join('');
}
async function toggleFolder(path: string, root?: string): Promise<void> {
  const fKey = folderKey(path, root);
  // The tree redraws from scratch, so keyboard focus returns to the folder row it was on.
  const render = () => {
    const focused = (document.activeElement as HTMLElement | null)?.dataset.path === path && ((document.activeElement as HTMLElement | null)?.dataset.root || undefined) === root;
    renderInspector();
    if (focused) {
      const rootSel = root ? `[data-root="${CSS.escape(root)}"]` : '';
      document.querySelector<HTMLElement>(`#inspector-content [data-action="toggle-file-folder"][data-path="${CSS.escape(path)}"]${rootSel}`)?.focus();
    }
  };
  if (state.openFolders.delete(fKey)) { state.folderFiles.delete(fKey); render(); return; }
  state.openFolders.add(fKey); render();
  const key = workspaceKey();
  try {
    const files = await call<FileEntry[]>('list_files', { ...workspaceContext(), path, ...(root ? { root } : {}) });
    if (key === workspaceKey() && state.openFolders.has(fKey)) state.folderFiles.set(fKey, files);
  } catch (error) {
    if (key !== workspaceKey()) return;
    state.openFolders.delete(fKey); report(error);
  }
  render();
}
let inspectorDrawn = false, inspectorView: WorkspaceView | undefined;
/** Launch renders never move the inspector: it animates only after the first press or key, once the
 * palette's startup gate (`html[data-ready]`, palette.ts) has opened. */
let inspectorArmed = false;
const armInspector = () => { inspectorArmed = true; removeEventListener('pointerdown', armInspector, true); removeEventListener('keydown', armInspector, true); };
addEventListener('pointerdown', armInspector, true); addEventListener('keydown', armInspector, true);
/** Runs the Files poll's interval only while the Files tree is open in a shown inspector or a file tab exists. */
function syncFilePoll(): void {
  const filesOpen = state.inspector && !inspectorSuppressed && !state.sharedChannelId && state.inspectorTab === 'files';
  setFilePollMounted(filesOpen || fileTabs.count > 0);
}
function openInspectorTab(tab: PanelView, userInitiated = true): void {
  if (tab !== 'design') design.cancelColdOpen('switch');
  inspectorSuppressed = false;
  state.inspector = userInitiated ? chooseInspector(true) : true;
  state.inspectorTab = tab;
  state.selectedKind = '';
  renderInspector();
}
function openBtw(): void { openInspectorTab('btw'); }
function renderInspector(): void {
  finishPendingDraftOpen();
  // The redraw (and revealSelectedTab after it) can lay the page out at a narrower transcript: a follower's clamp.
  markLayoutClamp();
  drawInspector();
  reportVisibleSessions();
  syncFilePoll();
}
function syncInspectorGeometry(animate: boolean): boolean {
  // A shared channel has no checkout of its own, so the inspector steps aside.
  const visible = state.inspector && !inspectorSuppressed && !state.sharedChannelId;
  // The Changes view and a file view start the diff engine themselves when they mount; nothing preloads it from here.
  const inspector = $('#inspector');
  // Opening: the column appears at once and the panel slides in. Closing: the panel fades in its
  // column and the column snaps shut after (`inspector-closed`), so the thread never rewraps under a
  // fading panel. state.inspector is the source of truth meanwhile; the leaving panel is inert and
  // carries `data-leaving`. Nothing animates on the first, startup render.
  // A view switch (Conversation, Board, GitHub) changes the layout once: the inspector then opens or
  // closes at once with the view, never a fade and a second reflow after it.
  const workspace = $('.workspace');
  workspace.classList.toggle('browser-open', visible && state.inspectorTab === 'browser');
  // Full View (and its cold hold) owns the inspector's opacity: no slide-in or fade may composite over that hold.
  const panelAnimate = animate && !design.instantRender() && !workspace.classList.contains('design-studio-full');
  if (visible) {
    // Rewriting hidden on an open panel wakes the split-width observer, which immediately reads the layout.
    if (inspector.hidden || inspector.hasAttribute('data-leaving')) showPanel(inspector, panelAnimate, ['browser', 'simulator', 'vm'].includes(state.inspectorTab));
    design.syncInspectorColumn();
  } else if (!inspector.hidden || inspector.contains(document.activeElement)) {
    hidePanel(inspector, panelAnimate, () => { if (inspector.hidden) workspace.classList.toggle('inspector-closed', true); }, design.instantRender() ? undefined : $('#inspector-toggle'));
  } else {
    workspace.classList.toggle('inspector-closed', true);
  }
  syncThreadPane(workspace, $('#thread-pane-toggle'), $('#thread-pane-show'), visible && state.view === 'conversation');
  inspectorDrawn = true; inspectorView = state.view;
  return visible;
}
function drawInspector(): void {
  const diffEpoch = ++inspectorDiffEpoch;
  inspectorDiff?.dispose(); inspectorDiff = undefined;
  const visible = syncInspectorGeometry(inspectorDrawn && inspectorArmed && document.documentElement.hasAttribute('data-ready') && inspectorView === state.view);
  if (!visible || state.inspectorTab !== 'btw') btwPanel.dispose();
  $('#inspector-toggle').classList.toggle('active', visible);
  const filesOpen = visible && state.inspectorTab === 'files';
  $('#files-toggle').classList.toggle('active', filesOpen);
  $('#files-toggle').setAttribute('aria-pressed', String(filesOpen));
  $('#files-toggle').hidden = !project() || Boolean(state.sharedChannelId);
  const pullTask = githubEnabled() && session()?.pullRequest ? session() : undefined;
  if (state.inspectorTab === 'pull' && !pullTask) { const shown = inspectorTabs.open.filter(view => view !== 'pull'); state.inspectorTab = shown.includes('changes') || !shown.length ? 'changes' : shown[0]; }
  renderInspectorTabs(Boolean(pullTask));
  const pullTab = $('.inspector-tabs').querySelector<HTMLButtonElement>('[data-action="tab-pull"]')!;
  if (pullTask) { pullTab.title = `Pull request #${pullTask.pullRequest!.number}`; pullTab.setAttribute('aria-label', `Pull request #${pullTask.pullRequest!.number}`); }
  const changeCount = state.repoStatuses.length > 1
    ? state.repoStatuses.reduce((sum, r) => sum + (r.git.isRepo ? r.git.files.length : 0), 0)
    : (state.git?.files.length ?? 0);
  $('.inspector-tabs [data-action="tab-changes"]').setAttribute('aria-label', changeCount ? `Changes, ${changeCount} changed ${changeCount === 1 ? 'file' : 'files'}` : 'Changes');
  $('#inspector-title').textContent = INSPECTOR_TITLES[state.inspectorTab];
  $('#changes-count').textContent = changeCount ? String(changeCount) : '';
  const changesKey = `${state.projectId}\0${state.sessionId}\0${workspacePath()}\0${activeRepoRoot() ?? ''}`;
  const keepChanges = state.inspectorTab === 'changes' && !state.selectedKind && Boolean(project()) && !session()?.remoteDevice && !(state.jj?.isRepo && !state.jj.colocated) && changesViewKey === changesKey && (state.inspectorLoading || (!state.gitError && Boolean(state.git?.isRepo)));
  // Full View overlays a Changes panel without replacing it: the mounted view (and its loaded diffs) waits under the
  // Studio and is shown again as it was when Full View ends.
  const overlaidChanges = state.inspectorTab === 'design' && $('.workspace').classList.contains('design-studio-full') && design.savedTab() === 'changes' && changesViewKey === changesKey;
  if (!keepChanges && !overlaidChanges) disposeChangesView();
  syncBrowserPanel();
  syncSimulatorPanel();
  syncVmPanel();
  design.syncPanel();
  if (state.inspectorTab === 'browser' || state.inspectorTab === 'simulator' || state.inspectorTab === 'vm' || state.inspectorTab === 'design') { pullView.dispose(); return; }
  // Closed instantly (leaving Full View): nothing renders into a hidden panel; the next open renders its tab.
  if (design.instantRender() && !visible) { pullView.dispose(); btwPanel.dispose(); return; }
  const target = $('#inspector-content');
  if (state.inspectorTab === 'pull' && pullTask && visible) { pullView.show(target, pullTask); return; }
  pullView.dispose();
  if (state.inspectorTab === 'btw' && visible) { btwPanel.show(target); return; }
  if (!project()) { target.innerHTML = '<div class="inspector-empty">Open a project to browse files and review changes.</div>'; return; }
  const remote = session()?.remoteDevice;
  if (remote) { $('#changes-count').textContent = ''; target.innerHTML = `<div class="inspector-empty">${icon('monitor')}<h3>Runs on ${escape(remote.name)}</h3><p>Its changes and files are on that computer, so review and commit them there.</p></div>`; return; }
  if (state.inspectorTab === 'search' && !state.selectedKind) { searchPanel.show(target); return; }
  // A refresh keeps the mounted Changes view on screen until the new status arrives.
  if (state.inspectorLoading && changesView) return;
  // So does a refresh of the files it shows: the tree morphs once the listing arrives.
  const filesKey = `${workspaceKey()}\0${workspacePath()}`;
  if (state.inspectorLoading && state.inspectorTab === 'files' && !state.selectedKind && filesViewKey === filesKey && target.querySelector(':scope>.file-explorer')) return;
  if (state.inspectorLoading) { target.innerHTML = `<div class="inspector-empty" role="status">${icon('refresh')}<p>${state.inspectorTab === 'changes' ? 'Loading changes…' : 'Loading files…'}</p></div>`; return; }
  const loadError = state.inspectorTab === 'changes' ? state.gitError : state.filesError;
  if (loadError) {
    // A project folder that was renamed or moved on disk can be relinked; worktree and chat folders cannot.
    const relocatable = loadError.startsWith('Project folder is unavailable') && !isChatProject(project());
    target.innerHTML = `<div class="inspector-empty" role="alert">${icon('alert')}<h3>${state.inspectorTab === 'changes' ? 'Unable to load changes' : 'Unable to read folder'}</h3><p>${escape(loadError)}</p><button class="secondary-button" data-action="refresh-inspector">${icon('refresh')}Retry</button>${relocatable ? `<button class="secondary-button" data-action="locate-project-folder">${icon('folder')}Locate folder…</button>` : ''}</div>`;
    target.querySelector('p')!.style.overflowWrap = 'anywhere';
    return;
  }
  if (state.selectedKind) {
    if (state.filePreviewLoading) { target.innerHTML = '<div class="inspector-empty" role="status">Loading file…</div>'; return; }
    target.innerHTML = `<div class="file-preview-header"><button data-action="back-inspector">${icon('chevron', 'rotate-180')} Back</button><div class="file-preview-actions">${isPreviewableFile(state.selectedFile) ? button('preview-selected-file', 'Preview in browser', 'globe') : ''}${button('copy-file', 'Copy file', 'copy')}${button('toggle-diff-stage', state.selectedStaged ? 'Unstage file' : 'Stage file', state.selectedStaged ? 'close' : 'plus')}</div></div><div class="file-preview-title">${icon('file')}<span title="${escape(state.selectedFile)}">${escape(state.selectedFile)}</span></div><div class="inspector-diff-host"></div>`;
    if (state.selectedKind === 'diff' && state.inspector) {
      const host = target.querySelector<HTMLElement>('.inspector-diff-host')!;
      const patch = state.selectedContent, path = state.selectedFile;
      host.innerHTML = '<p class="inspector-hint" role="status">Loading diff…</p>';
      // Mounted after the next paint: a thread switch restoring its file paints the thread first.
      void import('./diff-viewer').then(module => new Promise<typeof module>(resolve => requestAnimationFrame(() => setTimeout(() => resolve(module))))).then(({ mountDiffViewer }) => {
        if (diffEpoch !== inspectorDiffEpoch || !host.isConnected) return;
        inspectorDiff = mountDiffViewer(host, { patch, path, layout: 'unified', truncated: patch.includes('[Diff truncated') });
      }).catch(error => { if (host.isConnected && diffEpoch === inspectorDiffEpoch) host.textContent = errorText(error); });
    }
    return;
  }
  if (state.inspectorTab === 'files') {
    const p = project();
    const roots = projectRoots(p);
    // Morphed once the tree is up, so a folder's chevron survives to turn.
    const addBtn = p && !isChatProject(p) ? button('add-workspace-folder', 'Add Folder to Workspace…', 'plus') : '';
    const listHtml = roots.length > 1
      ? roots.map(r => {
          const open = state.openRootFolders.has(r.key);
          const rootKeyEsc = escape(r.key);
          const children = open ? (fileTree(state.rootFiles.get(r.key) ?? [], 1, r.key) || '<div class="inspector-empty">This folder is empty.</div>') : '';
          return `<div class="file-row file-root-row" data-id="root:${rootKeyEsc}" style="--depth:0"><button data-action="toggle-file-root" data-root="${rootKeyEsc}" data-path="" aria-expanded="${open}"${!r.isPrimary ? ' data-root-removable="true"' : ''} title="${escape(r.path)}">${icon('chevron', 'file-twisty')}${icon('folder')}<span>${escape(r.alias)}</span></button>${button('file-menu', 'Actions for ' + r.alias, 'more', 'file-attach', `data-path="" data-root="${rootKeyEsc}" data-directory="true"${!r.isPrimary ? ' data-root-removable="true"' : ''} aria-haspopup="menu"`)}</div>${children}`;
        }).join('')
      : (fileTree(state.files, 0) || '<div class="inspector-empty">This folder is empty.</div>');
    const tree = `<section class="file-explorer" aria-label="File explorer"><div class="file-folder-path"><span title="${escape(workspacePath())}">${escape(projectTitle(p))}</span><div class="file-explorer-tools">${addBtn}${button('new-workspace-file', 'New file', 'file')}${button('new-workspace-folder', 'New folder', 'folder')}${button('file-menu', 'File actions', 'more', '', 'data-path="" data-directory="true" aria-haspopup="menu"')}${state.openFolders.size ? button('collapse-folders', 'Collapse folders', 'minimize') : ''}</div></div><div class="file-list">${listHtml}</div></section>`;
    if (target.querySelector(':scope>.file-explorer')) morph(target, tree, 6); else target.innerHTML = tree;
    filesViewKey = filesKey;
    return;
  }
  if (state.jj?.isRepo && !state.jj.colocated) {
    const jj = state.jj;
    const active = activeRepoStatus();
    const mount = document.createElement('div');
    mount.className = 'jj-panel-host';
    mount.innerHTML = '<p class="inspector-hint" role="status">Loading changes…</p>';
    if (state.repoStatuses.length > 1) {
      const wrap = document.createElement('div');
      wrap.className = 'changes-with-repos';
      const bar = document.createElement('div');
      bar.className = 'ds-seg repo-switcher';
      bar.setAttribute('role', 'tablist');
      bar.setAttribute('aria-label', 'Workspace repositories');
      bar.innerHTML = state.repoStatuses.map(r => {
        const selected = r.key === (active?.key ?? '');
        const count = r.git.isRepo && r.git.files.length ? `<span class="repo-switcher-count">${r.git.files.length}</span>` : '';
        return `<button type="button" role="tab" aria-selected="${selected}" data-action="select-repo-root" data-root="${escape(r.key)}" title="${escape(r.path)}">${escape(r.alias)}${count}</button>`;
      }).join('');
      trackSegment(bar, bar.querySelector<HTMLElement>('[aria-selected="true"]'));
      wrap.append(bar, mount);
      target.replaceChildren(wrap);
    } else {
      target.replaceChildren(mount);
    }
    const jjContext = () => ({ ...workspaceContext(), ...(active?.key ? { root: active.key } : {}) });
    void import('./jj').then(({ showJjPanel }) => {
      if (diffEpoch !== inspectorDiffEpoch || state.jj !== jj) return;
      showJjPanel(mount, jj, {
        call: (command, args) => call(command, { ...args, attended: true }), notify, notifyError, context: jjContext, changed: status => { state.jj = status; },
        openDiff: (path, patch) => { selectedFileContext = jjContext(); state.selectedFile = path; state.selectedContent = patch; state.selectedKind = 'diff'; state.selectedStaged = false; state.filePreviewLoading = false; inspectorSuppressed = false; state.inspector = chooseInspector(true); renderInspector(); },
      });
    }).catch(error => { if (diffEpoch === inspectorDiffEpoch) mount.textContent = errorText(error); });
    return;
  }
  if (!state.git?.isRepo) {
    if (state.repoStatuses.length > 1) {
      const wrap = document.createElement('div');
      wrap.className = 'changes-with-repos';
      const bar = document.createElement('div');
      bar.className = 'ds-seg repo-switcher';
      bar.setAttribute('role', 'tablist');
      bar.setAttribute('aria-label', 'Workspace repositories');
      bar.innerHTML = state.repoStatuses.map(r => {
        const selected = r.key === (activeRepoStatus()?.key ?? '');
        const count = r.git.isRepo && r.git.files.length ? `<span class="repo-switcher-count">${r.git.files.length}</span>` : '';
        return `<button type="button" role="tab" aria-selected="${selected}" data-action="select-repo-root" data-root="${escape(r.key)}" title="${escape(r.path)}">${escape(r.alias)}${count}</button>`;
      }).join('');
      trackSegment(bar, bar.querySelector<HTMLElement>('[aria-selected="true"]'));
      const empty = document.createElement('div');
      empty.className = 'inspector-empty';
      empty.innerHTML = icon('branch') + `<h3>Not a Git repository</h3><p>${escape(activeRepoStatus()?.alias ?? 'This folder')} is a plain directory without a Git repository.</p>`;
      wrap.append(bar, empty);
      target.replaceChildren(wrap);
      return;
    }
    target.innerHTML = '<div class="inspector-empty">'+icon('branch')+'<h3>No Git repository</h3><p>Open a Git repository to review changes.</p></div>';
    return;
  }
  showChangesView(target, changesKey);
}
async function openRunPreview(url: string, context: { projectId: string; sessionId?: string }, canNavigate: () => boolean): Promise<void> {
  const current = () => state.projectId === context.projectId && state.sessionId === (context.sessionId ?? '');
  if (!current()) return;
  state.inspector = true; state.inspectorTab = 'browser'; renderInspector();
  await browserLifecycle;
  if (!current() || !canNavigate() || !browserPanel) return;
  await browserPanel.navigate(url);
}
async function previewFile(path: string, context: { projectId: string; sessionId?: string; root?: string } = workspaceContext(), active?: () => Promise<void>, userInitiated = true): Promise<void> {
  if (!context.projectId) return;
  const request = ++fileRequest, generation = state.generation;
  const file = await call<{ url: string; path: string; name: string }>('prepare_file_preview', { ...context, path });
  await active?.();
  // A slow filesystem lookup must not open a preview over a task selected meanwhile.
  if (request !== fileRequest || generation !== state.generation) return;
  openInspectorTab('browser', userInitiated);
  await browserLifecycle;
  await active?.();
  if (request !== fileRequest || generation !== state.generation || !browserWanted) return;
  if (!browserPanel) throw new Error('Browser could not be opened.');
  await browserPanel.navigate(file.url);
}
async function openFile(path: string, kind: 'file' | 'diff', staged = false, context: { projectId: string; sessionId?: string; root?: string } = workspaceContext(), source = false, userInitiated = true): Promise<void> {
  const p = project(); if (!p) return;
  if (kind === 'file') {
    if (context.sessionId && context.sessionId !== state.sessionId) await selectSession(context.sessionId);
    if (context.sessionId && context.sessionId !== state.sessionId) return;
    if (state.view !== 'conversation' && !state.boardPanel) setWorkspaceView('conversation');
    await fileTabs.open(path, canonicalFileContext(context), source);
    ++fileRequest; state.selectedKind = ''; renderInspector(); return;
  }
  const request = ++fileRequest, generation = state.generation; const content = await call<string>('git_diff', { ...context, path, staged, attended: true }); if (request !== fileRequest || p.id !== state.projectId || generation !== state.generation) return;
  selectedFileContext = { ...context };
  state.selectedFile = path; state.selectedContent = content; state.selectedKind = kind; state.selectedStaged = staged; state.filePreviewLoading = false; inspectorSuppressed = false; state.inspector = userInitiated ? chooseInspector(true) : true; renderInspector();
}
function attachFile(path: string, root?: string): void {
  const s = session();
  if (!s) { notify('Start a task before attaching files.'); return; }
  const p = projectOf(s.projectId);
  let token = path;
  if (root && p && !isPrimaryRoot(root, p)) {
    const key = workspaceRootKey(root);
    const matched = projectRoots(p).find(r => !r.isPrimary && workspaceRootKey(r.key) === key);
    if (matched) {
      const joined = `${matched.alias}/${path}`;
      token = /\s/.test(joined) ? `@"${joined}"` : `@${joined}`;
    }
  }
  if (state.attachments.includes(token)) { notify('File already attached.'); return; }
  if (state.attachments.length >= 5) { notify('Attach up to 5 files per message.'); return; }
  state.attachments.push(token); renderComposer(); notify('Attached ' + parseAttachedFile(s, token).label);
}
async function stage(paths: string[], staged: boolean, root = activeRepoRoot()): Promise<void> {
  if (!project() || !paths.length) return;
  const generation = state.generation;
  await call('git_stage', { ...workspaceContext(), paths, staged, ...(root ? { root } : {}), attended: true });
  if (generation !== state.generation) return;
  state.selectedKind = ''; await refreshInspector();
}

let previousFocus: HTMLElement | null = null;
let wallpaperSettingsCleanup: (() => void) | undefined;
let changeReviewCleanup: (() => void) | undefined;
let providerSettingsCleanup: (() => void) | undefined;
let agentUsageCleanup: (() => void) | undefined;
let conversationImportCleanup: (() => void) | undefined;
let openCodeModelsCleanup: (() => void) | undefined;
let moodboardsCleanup: (() => void) | undefined;
let botsView: import('./bots').BotsView | undefined;
function disposeSettingsViews(): void {
  botsView?.dispose(); botsView = undefined;
  boardMentionPicker?.dispose(); boardMentionPicker = undefined;
  agentUsageCleanup?.(); agentUsageCleanup = undefined;
  conversationImportCleanup?.(); conversationImportCleanup = undefined;
  moodboardsCleanup?.(); moodboardsCleanup = undefined;
  providerSettingsCleanup?.(); providerSettingsCleanup = undefined;
  openCodeModelsCleanup?.(); openCodeModelsCleanup = undefined;
  changeReviewCleanup?.(); changeReviewCleanup = undefined;
  architectSetupCleanup?.(); architectSetupCleanup = undefined;
  wallpaperSettingsCleanup?.(); wallpaperSettingsCleanup = undefined;
}
function modal(title: string, body: string, cls = ''): HTMLDialogElement {
  wakeIdleShed();
  ++imageModalSeq;
  const parkedPrompt = caretPark.parked() ? promptField() : null;
  if (caretPark.parked()) caretPark.unpark();
  disposeSettingsViews();
  closeMenus();
  openingProjectForTask = undefined;
  const dialog = dialogEl();
  if (!dialog.open) {
    previousFocus = parkedPrompt ?? (document.activeElement as HTMLElement);
    // Native Escape restores the element focused just before showModal().
    parkedPrompt?.focus({ preventScroll: true });
  }
  dialog.className = cls;
  dialog.setAttribute('aria-label', title);
  dialog.innerHTML = `<div class="dialog-heading"><div class="dialog-title"><h2>${escape(title)}</h2></div>${button('close-dialog', 'Close dialog', 'close')}</div>${body}`;
  // A long explanation moves behind an info mark beside the title; a short one stays as
  // a single line. The text remains in the DOM for assistive technology.
  const description = dialog.querySelector<HTMLElement>('.dialog-description');
  const explanation = description?.textContent?.trim() ?? '';
  if (description && explanation.length > LONG_DESCRIPTION) {
    description.classList.add('sr-only'); description.id ||= 'dialog-description';
    dialog.setAttribute('aria-describedby', description.id);
    dialog.querySelector('.dialog-title')!.insertAdjacentHTML('beforeend', infoMark(explanation, 'About this dialog'));
  } else dialog.removeAttribute('aria-describedby');
  // Static field hints join their label as a mark; live previews and alerts stay in place.
  for (const help of dialog.querySelectorAll<HTMLElement>('.field-help:not([role]):not([data-live]):not([hidden])')) {
    const hint = help.textContent?.trim() ?? '';
    let label = help.previousElementSibling;
    while (label && !label.classList.contains('field-label')) label = label.previousElementSibling;
    if (!hint || !label) continue;
    // The mark sits beside the label, not inside it, so the field's name stays clean.
    help.classList.add('sr-only');
    const row = document.createElement('div'); row.className = 'field-label-row';
    label.replaceWith(row); row.append(label); row.insertAdjacentHTML('beforeend', infoMark(hint));
  }
  if (!dialog.open) dialog.showModal();
  dialog.querySelector<HTMLElement>('input, select, textarea')?.focus();
  return dialog;
}
const LONG_DESCRIPTION = 90;
// Close before disposing so the departing dialog still shows its content while it fades.
function closeModal(options?: { instant: boolean }): void { closeMenus(); const dialog = dialogEl(); if (options?.instant) dialogMotion.closeInstantly(); else dialog.close(); disposeSettingsViews(); openingProjectForTask = undefined; previousFocus?.focus(); }
async function showTurnDiff(element: HTMLElement): Promise<void> {
  const request = changeRequest(element); if (!request) return;
  await openSavedDiff(request.sessionId, request.changes, request.path);
}
async function openSavedDiff(sessionId: string, changes: TurnChanges, path?: string): Promise<void> {
  const dialog = modal('Changed files', '<div id="change-review-host"><p role="status">Loading diff viewer…</p></div>', 'change-review-dialog');
  const host = dialog.querySelector<HTMLElement>('#change-review-host')!;
  try {
    const { mountChangeReview } = await import('./change-review');
    if (!dialog.open || !host.isConnected) return;
    // A merged card's footer: each run's diff comes from its own snapshot, and Jev reviews the run in view.
    if (isCombined(changes)) {
      changeReviewCleanup = mountCombinedReview(host, sessionId, changes, (changeId, file) => call<TurnChangeDiff>('turn_change_diff', { sessionId, changeId, path: file }), path, jevDecisionsEnabled ? snapshot => run(openJevAssist('review', sessionId, snapshot)) : undefined);
      return;
    }
    changeReviewCleanup = mountChangeReview(host, sessionId, changes, path, jevDecisionsEnabled ? () => run(openJevAssist('review', sessionId, changes)) : undefined);
  } catch (error) {
    if (dialog.open && host.isConnected) host.innerHTML = `<p role="alert">Unable to load the diff viewer. Close this window and try again. ${escape(errorText(error))}</p>`;
  }
}
function showOpenProject(forTask = false): void {
  modal('Open project', `<form id="open-project-form"><label class="field-label" for="project-folder">Project folder</label><input id="project-folder" name="path" placeholder="/Users/you/Projects/my-app" autocomplete="off" spellcheck="false" required><p class="field-help">Enter a full path or choose Browse.</p><div class="dialog-footer"><button type="button" class="secondary-button" data-action="browse-project">${icon('folder')}Browse…</button><button type="button" class="secondary-button" data-action="close-dialog">Cancel</button><button class="primary-button">Open project</button></div></form>`);
  if (forTask && newTaskView()) openingProjectForTask = { id: state.sessionId, generation: state.generation };
}
async function changeTaskProject(projectId: string, request?: number): Promise<void> {
  let selected = session();
  if (!selected || !newTaskView() || taskBusyConfiguring(selected.id)) throw new Error('A project can only be changed before starting the task.');
  if (selected.worktreePath && selected.projectId !== projectId) throw new Error('A worktree task stays with its original project. Start a new task to use another project.');
  if (request === undefined) return takeTurn(turn => changeTaskProject(projectId, turn));
  const generation = state.generation, id = selected.id;
  while (provisionalCorrections.has(selected.id)) await provisionalCorrections.get(selected.id)?.catch(() => undefined);
  if (request !== overlayOpenRequest) { await openOrHold(request, async () => { if (state.sessionId === id) await changeTaskProject(projectId, request); }); return; }
  selected = taskOf(id);
  if (!selected || selected.id !== state.sessionId || generation !== state.generation || !newTaskView() || taskBusyConfiguring(selected.id)) throw new Error('Select the task again to change its project.');
  if (selected.worktreePath && selected.projectId !== projectId) throw new Error('A worktree task stays with its original project. Start a new task to use another project.');
  if (selected.projectId === projectId) { markOpened(request); promptField()?.focus(); return; }
  const previousProjectId = selected.projectId;
  configuringSessions.add(selected.id);
  try {
    const updated = await call<Session>('configure_session', { sessionId: selected.id, provider: selected.provider, model: selected.model, projectId });
    const index = state.sessions.findIndex(s => s.id === selected.id); if (index >= 0) state.sessions[index] = updated;
    if (chatTask(selected)) await forgetChat(selected.projectId);
    retagDesignOwners();
    if (selected.id !== state.sessionId) {
      refreshBoardEmbeds(undefined, previousProjectId);
      if (updated.projectId !== previousProjectId) refreshBoardEmbeds(undefined, updated.projectId);
      renderNavigation();
      return;
    }
    markOpened(request);
    // The user may have left and reselected this task while the write ran.
    // Reload its new project before permitting any file or composer action.
    if (generation !== state.generation) {
      refreshBoardEmbeds(undefined, previousProjectId);
      if (updated.projectId !== previousProjectId) refreshBoardEmbeds(undefined, updated.projectId);
      void design.syncThreadTab();
      await selectSession(selected.id, true, undefined, 'restore');
      return;
    }
    const currentGeneration = ++state.generation;
    const hadAttachments = state.attachments.length > 0;
    state.attachments = [];
    activateProject(updated.projectId);
    if (state.projectFilter && state.projectFilter !== updated.projectId) setProjectFilter(updated.projectId);
    render();
    retagDesignOwners();
    refreshBoardEmbeds(undefined, previousProjectId);
    if (updated.projectId !== previousProjectId) refreshBoardEmbeds(undefined, updated.projectId);
    void design.syncThreadTab();
    promptField()?.focus();
    terminalPanel.minimize();
    if (currentGeneration !== state.generation) return;
    await refreshInspector();
    if (hadAttachments) notify('Attachments cleared for the new project.');
  } finally { configuringSessions.delete(selected.id); }
}
async function showProjectPicker(anchor: HTMLElement): Promise<void> {
  if (pendingMenuOpen?.anchor === anchor) { cancelPendingMenu(); return; }
  if (projectPickerCleanup) { closeProjectPicker(); return; }
  const selected = session(); if (!selected || selected.worktreePath || !newTaskView() || taskBusyConfiguring(selected.id)) return;
  closeModelPicker();
  closeChoiceMenu();
  const { epoch, release } = beginMenuOpen(anchor);
  const generation = state.generation;
  const { openProjectPicker } = await import('./project-picker').finally(release);
  const live = liveAnchor(anchor);
  if (epoch !== menuEpoch || projectPickerCleanup || !live || selected.id !== state.sessionId || generation !== state.generation || !newTaskView() || taskBusyConfiguring(selected.id)) return;
  anchor = live;
  projectPickerCleanup = openProjectPicker({
    anchor, projects: [{ id: NO_PROJECT, name: 'No project', path: 'Chat in its own folder' }, ...userProjects()], currentProjectId: chatTask(selected) ? NO_PROJECT : selected.projectId,
    onClose: () => { projectPickerCleanup = undefined; },
    onSelect: async projectId => {
      if (selected.id !== state.sessionId || generation !== state.generation) throw new Error('Select the task again to change its project.');
      // createChat closes this picker, which would drop an error thrown back to it.
      if (projectId === NO_PROJECT) { if (!chatTask(selected)) await createChat(selected).catch(report); return; }
      await changeTaskProject(projectId);
    },
    onNewProject: () => { if (selected.id === state.sessionId && generation === state.generation) showOpenProject(true); },
    canRemove: project => project.id !== NO_PROJECT,
    onRemove: async projectId => {
      const target = state.projects.find(p => p.id === projectId);
      return target ? showRemoveProject(target) : false;
    },
    // Chat folders are PandaCode's own: relink_project refuses them.
    canRelocate: project => project.id !== NO_PROJECT && !isChatProject(project),
    // The picker closes first: the folder dialog takes the window's focus.
    onRelocate: async projectId => { await changeProjectFolder(projectId).catch(report); },
    canAddFolder: project => project.id !== NO_PROJECT && !isChatProject(project),
    onAddFolder: async projectId => { await addWorkspaceFolder(projectId).catch(report); },
  });
}
/** One line for the picker: the lead's model, then the worker count. */
function pickerTeamDetail(profile: TeamLibrary['profiles'][number]): string {
  const { architect, config } = profile.setup;
  const lead = provider(architect.provider)?.models.find(model => model.id === architect.model)?.name ?? (architect.model && architect.model !== 'default' ? architect.model : `${provider(architect.provider)?.name ?? architect.provider} default`);
  return `${lead} · ${config.workers.length} ${config.workers.length === 1 ? 'worker' : 'workers'}`;
}
/** The model picker and Team menu apply the same saved profile, including its lead. */
function saveTeamProfile(task: Session, profile: TeamProfile, canChange: () => boolean): Promise<void> {
  return saveExplicitHarness(task.id, async () => {
    const available = () => canChange() && !deletedSessions.has(task.id) && !taskBusyConfiguring(task.id);
    if (!available()) throw new Error('Select this task again to change its team.');
    while (provisionalCorrections.has(task.id)) await provisionalCorrections.get(task.id)?.catch(() => undefined);
    if (!available()) throw new Error('Select this task again to change its team.');
    configuringSessions.add(task.id);
    try {
      const saved = await configureTaskTeam(task.id, profile.setup.config, profile.setup.architect, profile.id);
      provisionalTasks.delete(task.id);
      onArchitect(saved ?? { sessionId: task.id, removed: true });
      await reloadSessions();
    } finally {
      configuringSessions.delete(task.id);
      run(dispatchQueue(task.id));
    }
  });
}
const localCloudModelError = 'Local models run on this computer and cannot be used on a cloud task. Start a new local task instead.';
/** Saves a harness and model for one task: the composer picker and Settings → Local Models share it. */
async function configureComposerModel(
  selected: Session, providerId: ProviderId, model: string,
  { current, generation, device }: { current: () => boolean; generation: number; device?: string | null },
): Promise<void> {
  const inPanel = selected.id !== state.sessionId;
  const savedSelection = () => state.sessions.find(task => task.id === selected.id) ?? selected;
  if (providerId === 'local' && (selected.cloud || savedSelection().cloud)) throw new Error(localCloudModelError);
  if (!current() || generation !== state.generation || isRunning(selected.id) || taskBusyConfiguring(selected.id)) throw new Error('Select the task again to change its model.');
  if (isBtwDraft(selected)) { saveBtwDraft(selected, { provider: providerId, model, reasoningEffort: null }); return; }
  while (provisionalCorrections.has(selected.id)) await provisionalCorrections.get(selected.id)?.catch(() => undefined);
  if (!current() || generation !== state.generation || isRunning(selected.id) || taskBusyConfiguring(selected.id)) throw new Error('Select the task again to change its model.');
  const previousProvider = savedSelection().provider;
  configuringSessions.add(selected.id);
  try {
    // A plain model leaves a named team.
    if (teams.get(selected.id)?.config.rosterOnly) {
      await configureTaskTeam(selected.id, null);
      onArchitect({ sessionId: selected.id, removed: true });
    }
    // An automatic team keeps its limits but learns about newly installed models.
    const auto = teams.get(selected.id)?.config;
    if (auto?.auto && !auto.rosterOnly) {
      const saved = await configureTaskTeam(selected.id, await autoTeamConfig(auto));
      onArchitect(saved ?? { sessionId: selected.id, removed: true });
    }
    const updated = await call<Session>('configure_session', { sessionId: selected.id, provider: providerId, model });
    if (selected.id === state.sessionId) resetPrewarm();
    provisionalTasks.delete(selected.id);
    const index = state.sessions.findIndex(s => s.id === selected.id); if (index >= 0) state.sessions[index] = updated;
    // Same-harness model choices keep the account and its resumable conversation.
    if (!device && providerId !== previousProvider && namedConnections.tasks[selected.id]) namedConnections = await call('connection_assign', { sessionId: selected.id, connectionId: null });
    if (!device) {
      if (!localStorage.getItem('pandacode.defaultProvider')) state.defaultProvider = providerId;
      localStorage.setItem('pandacode.provider', providerId); localStorage.setItem('pandacode.model.' + providerId, model);
    } else localChoice = undefined;
    if (inPanel) { if (current()) btwPanel.harnessChanged(); }
    else if (selected.id === state.sessionId && generation === state.generation) {
      if (providerId !== previousProvider) {
        // The harness change is already durable; a transcript refresh error
        // must not report the selection itself as failed or restore stale controls.
        try {
          const page = await latestMessagePage(selected.id);
          if (selected.id !== state.sessionId || generation !== state.generation) return;
          setMessagePage(page);
        } catch {
          if (selected.id !== state.sessionId || generation !== state.generation) return;
          notify('Harness changed. Reopen this task to refresh its conversation.');
        }
      }
      renderComposer(); renderHeader(); renderNavigation(); renderTranscript();
      document.querySelector<HTMLTextAreaElement>('#prompt')?.focus();
    }
  } finally { configuringSessions.delete(selected.id); }
}

/** `target`: the task whose composer holds `anchor` (the open thread's, or the By the way panel's side thread). */
async function showModel(anchor: HTMLElement, target = session()): Promise<void> {
  // Pressed while New task still waits for the harness list: the picker opens on the task it makes.
  if (taskCreation && target?.id === state.sessionId && !anchor.closest('.btw-panel')) { await taskCreation; anchor = document.querySelector<HTMLElement>('#model-picker-trigger') ?? anchor; target = session(); }
  if ((isPendingDraft(state.sessionId) || pendingDrafts.pendingDraftPaintActive(state.sessionId)) && !anchor.closest('.btw-panel')) {
    const generation = state.generation + Number(isPendingDraft(state.sessionId));
    if (!await awaitHydratedDraft(target?.id) || state.generation !== generation) return;
    const trigger = document.querySelector<HTMLElement>('#model-picker-trigger');
    if (!trigger) return;
    anchor = trigger;
    target = session();
  }
  if (pendingMenuOpen?.anchor === anchor) { cancelPendingMenu(); return; }
  if (modelPickerCleanup) { closeModelPicker(); return; }
  const selected = target; if (!selected || taskBusyConfiguring(selected.id)) return;
  // A side thread's picker acts on the side thread only, and only while the panel still shows it.
  const inPanel = selected.id !== state.sessionId, current = () => inPanel ? (btwSideTask() ?? btwDraftTask())?.id === selected.id : selected.id === state.sessionId;
  const setup = teams.get(selected.id)?.config;
  if (setup && !selected.remoteDevice && !setup.auto && !setup.rosterOnly) { await showArchitectSetup(anchor); return; }
  const botNext = !inPanel && Boolean(botForThread());
  if (isRunning(selected.id) && !botNext) return;
  closeProjectPicker();
  closeChoiceMenu();
  const { epoch, release } = beginMenuOpen(anchor);
  const generation = state.generation;
  const [{ openModelPicker }, library] = await Promise.all([
    import('./model-picker'),
    classicTeamSetup() ? call<TeamLibrary>('architect_profiles').then(lib => { noteTeamLibrary(lib); return lib; }, () => null) : null,
    call<import('./connections').ConnectionSnapshot>('connections_list').then(snapshot => { namedConnections = snapshot; }).catch(() => undefined),
  ]).finally(release);
  const live = liveAnchor(anchor);
  if (epoch !== menuEpoch || modelPickerCleanup || !live || !current() || generation !== state.generation || taskBusyConfiguring(selected.id) || (isRunning(selected.id) && !botNext)) return;
  anchor = live;
  const device = inPanel ? undefined : composerDevice();
  // Classic can change while profiles load. Hiding destinations never deselects the task's roster.
  const canPickTeam = () => classicTeamSetup() && !device && !isBtwDraft(selected) && !pandaOsInstallLocked(selected.id);
  const named = library && canPickTeam() ? namedTeams(library) : [];
  const activeTeam = teams.get(selected.id)?.config;
  const savedSelection = () => taskOf(selected.id) ?? selected;
  modelPickerCleanup = openModelPicker({
    teamSelected: Boolean(activeTeam?.rosterOnly),
    teams: named.map(profile => ({ id: profile.id, name: profile.name, detail: pickerTeamDetail(profile), provider: profile.setup.architect.provider, roster: [profile.setup.architect.provider, ...profile.setup.config.workers.map(worker => worker.provider)], selected: isTeam(activeTeam, profile) })),
    onTeamSelect: async id => {
      const profile = named.find(team => team.id === id);
      if (!profile) throw new Error('This agent team no longer exists.');
      await saveTeamProfile(selected, profile, () => canPickTeam() && current() && generation === state.generation && !isRunning(selected.id));
      if (inPanel) btwPanel.refresh(); else if (selected.id === state.sessionId) { renderComposer(); renderHeader(); }
    },
    // Before the harness list is known the picker shows its Loading state and fills in when the list lands, rather than
    // an empty list or the last launch's (which may name CLIs no longer installed).
    anchor, providers: device || !providersKnown ? [] : state.providers, current: { get provider() { return savedSelection().provider; }, get model() { return savedSelection().model || 'default'; }, reasoningEffort: selected.reasoningEffort ?? null, serviceTier: selected.codexSettings?.serviceTier ?? null, contextUsage: selected.contextUsage },
    canSwitchProvider: true, allowLocal: !selected.cloud,
    loadModels: device ? id => remoteModels(device, id) : loadModels, loadProviders: device ? () => remoteProviders(device) : providersKnown ? undefined : () => providersReady,
    recent: device ? undefined : recentModels, onClose: () => { modelPickerCleanup = undefined; },
    onEffortSelect: async reasoningEffort => {
      if (!current() || generation !== state.generation || isRunning(selected.id) || taskBusyConfiguring(selected.id)) throw new Error('Select the task again to change its reasoning effort.');
      if (isBtwDraft(selected)) { saveBtwDraft(selected, { reasoningEffort }); return; }
      while (provisionalCorrections.has(selected.id)) await provisionalCorrections.get(selected.id)?.catch(() => undefined);
      if (!current() || generation !== state.generation || isRunning(selected.id) || taskBusyConfiguring(selected.id)) throw new Error('Select the task again to change its reasoning effort.');
      configuringSessions.add(selected.id);
      try {
        const updated = await call<Session>('set_reasoning_effort', { sessionId: selected.id, reasoningEffort });
        if (selected.id === state.sessionId) resetPrewarm();
        rememberEffort(updated.provider, reasoningEffort ?? null);
        const index = state.sessions.findIndex(s => s.id === selected.id); if (index >= 0) state.sessions[index] = updated;
        if (inPanel) btwPanel.refresh();
        else if (selected.id === state.sessionId) {
          refreshModelLabels();
          syncOverlayContext({ projectId: updated.projectId, provider: updated.provider, model: updated.model || 'default', mode: updated.mode, reasoningEffort: updated.reasoningEffort ?? null });
        }
      } finally { configuringSessions.delete(selected.id); }
    },
    // Speed is stored natively per task (Codex service tier, Claude fast mode); a side-thread draft has no task yet.
    onSpeedSelect: isBtwDraft(selected) ? undefined : async tier => {
      if (!current() || generation !== state.generation || isRunning(selected.id) || taskBusyConfiguring(selected.id)) throw new Error('Select the task again to change its speed.');
      while (provisionalCorrections.has(selected.id)) await provisionalCorrections.get(selected.id)?.catch(() => undefined);
      if (!current() || generation !== state.generation || isRunning(selected.id) || taskBusyConfiguring(selected.id)) throw new Error('Select the task again to change its speed.');
      if (!['codex', 'claude'].includes(savedSelection().provider)) throw new Error('This agent does not support speed tiers.');
      configuringSessions.add(selected.id);
      try {
        const updated = await call<Session>('set_task_preference', { sessionId: selected.id, request: { action: 'speed', tier } });
        if (selected.id === state.sessionId) resetPrewarm();
        const index = state.sessions.findIndex(s => s.id === selected.id); if (index >= 0) state.sessions[index] = updated;
        if (inPanel) btwPanel.refresh();
        else if (selected.id === state.sessionId) refreshModelLabels();
      } finally { configuringSessions.delete(selected.id); }
    },
    onSelect: (providerId, model) => saveExplicitHarness(selected.id, async () => {
      if (providerId === 'local' && selected.cloud) throw new Error(localCloudModelError);
      if (botNext && isRunning(selected.id) && current()) {
        const changed = providerId !== selected.provider || (model || 'default') !== (selected.model || 'default');
        botThread.setNextModel(selected.id, changed ? { provider: providerId, model, label: model && model !== 'default' ? model : provider(providerId)?.name ?? providerId } : undefined);
        renderHeader(); return;
      }
      await configureComposerModel(selected, providerId, model, { current, generation, device });
    }),
  });
  modelPickerCleanup.taskId = selected.id;
}
/** Deploy: pick a connected platform, then a new task in this project ships it end to end. */
async function showDeploy(anchor: HTMLElement): Promise<void> {
  if (!project() || chatTask(session())) { notify('Open a project to deploy it.'); return; }
  await showChoices(anchor, async () => {
    const [{ deployItems, deployBrief }, connections] = await Promise.all([import('./deploy'), call<import('./cloud-settings').CloudConnection[]>('cloud_connections').catch(() => [])]);
    return { title: 'Deploy', width: 300, actions: true, items: deployItems(connections), onSelect: async id => {
      closeChoiceMenu();
      const projectId = state.projectId;
      // Reuse a same-project New task already opening, as another New task press would.
      let opening = pressInFlight?.press.key === `task:${projectId}` ? pressInFlight : undefined;
      // Keep creation and submission in one press: the next platform opens its own draft afterwards.
      await pressCreation({ key: `deploy:${projectId}:${id}`, action: 'new-task', work: async press => {
        const shared = opening;
        opening = undefined; // Run again after holding its place, it opens its own draft.
        const ready = await (shared ? shared.settled : startTask(projectId, press));
        if (shared) {
          press.opened = shared.press.opened;
          if (!press.opened && press.request !== overlayOpenRequest) { holdPress(press); return false; }
        }
        const draft = ready ? openedDraft(projectId) : undefined;
        const prompt = promptField();
        if (!draft || !prompt || prompt.dataset.sessionId !== draft.id) return false;
        prompt.value = deployBrief(id as import('./deploy').DeployTarget);
        if (press.held) { state.drafts.set(draft.id, prompt.value); resizePrompt(); } else await send();
        return true;
      } }, opening?.press);
    } };
  });
}
/** Settles once every New task under way has opened its thread (it waits for boot first, then for the session). */
let taskCreation: Promise<unknown> | undefined;
/** A click on the placeholder (or during its pre-paint handoff) belongs only to the draft that takes its place. */
async function awaitHydratedDraft(expectedId = state.sessionId): Promise<boolean> {
  if (state.sessionId !== expectedId || !expectedId) return false;
  finishPendingDraftOpen();
  const flushed = pendingDrafts.flushPendingDraftPaint(expectedId);
  const draft = pendingDrafts.handoff();
  if (!isPendingDraft(expectedId)) {
    if (!flushed && !(draft?.created === expectedId && taskCreation && threadLoading())) return true;
    if (!taskCreation) {
      await Promise.resolve();
      return state.sessionId === expectedId && !isPendingDraft(state.sessionId);
    }
    const generation = state.generation;
    await taskCreation;
    return state.sessionId === expectedId && !isPendingDraft(state.sessionId) && state.generation === generation;
  }
  if (!taskCreation || draft?.id !== expectedId) return false;
  const generation = state.generation;
  await taskCreation;
  return Boolean(state.sessionId && !isPendingDraft(state.sessionId)
    && draft.created === state.sessionId
    && state.generation === generation + 1);
}
/* New task and New chat presses. One under way marks its buttons busy (aria-busy, progress cursor) until its draft is
 * open, so a press made while the harness list or boot is awaited visibly registered. The same press again is the one
 * under way (no second draft) and settles with it; a different one made meanwhile (New chat while a draft opens,
 * another project's New task) is kept, only the latest, and runs once the first ends. Each press settles true when its
 * work opened what it was for, false when it was dropped for a later press or opened nothing, so a caller that acts on
 * the new thread afterwards (Deploy, a GitHub task) never acts on whatever thread happens to be open. */
type CreationPress = { key: string; action: 'new-task' | 'new-chat'; generation?: number; request: number; opened?: boolean; thread?: string; held?: boolean; work: (press: CreationPress) => Promise<boolean> };
let pressInFlight: { press: CreationPress; settled: Promise<boolean> } | undefined;
let pressQueued: { press: CreationPress; settled: Promise<boolean>; done: (opened: boolean) => void; failed: (error: unknown) => void } | undefined;
function pressCreation(input: Omit<CreationPress, 'request'> & { request?: number }, reuse?: CreationPress): Promise<boolean> {
  // A press whose draft was opened and then left untouched has nothing to show again: pressing again starts over.
  const repeated = [pressInFlight, pressQueued].find(item => item?.press.key === input.key && (!item.press.thread || taskOf(item.press.thread)));
  if (repeated) {
    // Pressed again after choosing something else: this is the latest choice once more.
    if (repeated.press.request !== overlayOpenRequest) renewTurn(repeated.press, input.request ?? beginOpen());
    else if (input.request === undefined) {
      lastOpenAt = Date.now();
      openTurns = openTurns.map(turn => turn.request === overlayOpenRequest ? { ...turn, at: lastOpenAt } : turn);
    }
    repeated.press.generation = state.generation; repeated.press.held = false;
    // Its draft is known but was left while it loaded: this press shows it.
    const { thread } = repeated.press;
    if (thread && thread !== state.sessionId) run(selectSession(thread, true, undefined, 'pick'));
    return repeated.settled;
  }
  const creating = creatingTask && !pressInFlight;
  if (creating || (input.action === 'new-task' && !bootPending && !state.projects.some(p => !isChatProject(p)))) {
    if (!creating) notify('Open a project to start a task.');
    if (input.request !== undefined) refuseOpen(input.request);
    return Promise.resolve(false);
  }
  const press: CreationPress = { ...input, request: input.request ?? beginOpen() };
  if (reuse) renewTurn(reuse, press.request);
  if (pressInFlight) {
    if (pressQueued) { holdPress(pressQueued.press); pressQueued.done(false); }
    let done: (opened: boolean) => void = () => {}, failed: (error: unknown) => void = () => {};
    const settled = new Promise<boolean>((resolve, reject) => { done = resolve; failed = reject; });
    pressQueued = { press, settled, done, failed }; showCreationBusy();
    return settled;
  }
  // Marked under way before its work starts, so the work's synchronous part already sees its buttons busy.
  let markDone: (opened: boolean) => void = () => {}, markFailed: (error: unknown) => void = () => {};
  const settled = new Promise<boolean>((resolve, reject) => { markDone = resolve; markFailed = reject; });
  pressInFlight = { press, settled }; showCreationBusy();
  if (bootPending) bootPrompt?.reserve();
  press.work(press).finally(() => {
    // Cleared first: giving the turn back can start a press that held its place.
    const queued = pressQueued; pressInFlight = pressQueued = undefined;
    if (press.opened) markOpened(press.request); else endOpen(press.request);
    if (queued) pressCreation(queued.press).then(queued.done, queued.failed);
    showCreationBusy();
  }).then(markDone, markFailed);
  return settled;
}
/** A press overtaken by a later action runs again if that action, and any after it, is refused. It is `held` then: it
 *  opens its draft, filled in, but sending it is left to the user. */
function holdPress(press: CreationPress): void {
  holdOpen(press.request, () => pressCreation({ ...press, opened: undefined, thread: undefined, held: true }));
}
/** Moves a press to a newer turn and drops the one it held. */
function renewTurn(press: CreationPress, request: number): void {
  const held = press.request;
  press.request = request;
  refuseOpen(held);
}
/** The draft a New task for `projectId` has just opened, if that is what is open now: unsent, idle, in that project. */
function openedDraft(projectId: string): Session | undefined {
  const task = session();
  return task?.draft && task.projectId === projectId && task.lastPromptAt == null && !isRunning(task.id) && !finishingStreams.has(task.id) ? task : undefined;
}
function showCreationBusy(): void {
  for (const action of ['new-task', 'new-chat'] as const) {
    const busy = pressInFlight?.press.action === action || pressQueued?.press.action === action;
    document.querySelectorAll<HTMLElement>(`button[data-action="${action}"]`).forEach(button => {
      if (busy) { button.setAttribute('aria-busy', 'true'); button.style.cursor = 'progress'; }
      else if (button.hasAttribute('aria-busy')) { button.removeAttribute('aria-busy'); button.style.removeProperty('cursor'); }
    });
  }
}
// Nothing acts on the chat a New chat opens, so its press only reports that it ran.
function newChat(): Promise<boolean> { return pressCreation({ key: 'chat', action: 'new-chat', work: press => createChat(undefined, press).then(() => true) }); }
/** Settles true once a draft for `projectId` is open from this press (see pressCreation), false when it opened none. */
function createTask(projectId = state.projectId, request?: number): Promise<boolean> {
  const run = pressCreation({ key: `task:${projectId}`, action: 'new-task', request, work: press => startTask(projectId, press) });
  const tracked: Promise<unknown> = Promise.allSettled([taskCreation, run]).finally(() => { if (taskCreation === tracked) taskCreation = undefined; });
  taskCreation = tracked;
  return run;
}
async function startTask(projectId: string, press: CreationPress): Promise<boolean> {
  if (bootPending) await bootPending.catch(() => undefined);
  if (press.request !== overlayOpenRequest) { holdPress(press); return false; }
  if (creatingTask) return false;
  design.exitFullView(false);
  const projects = state.projects.filter(p => !isChatProject(p));
  const active = projects.find(p => p.id === projectId)
    ?? projects.find(p => p.id === localStorage.getItem('pandacode.project')) ?? userProjects()[0];
  if (!active) { notify('Open a project to start a task.'); return false; }
  closeModelPicker();
  closeProjectPicker();
  press.generation = state.generation;
  // Held from before the harness list is awaited until the draft exists: a second New task meanwhile makes no second draft.
  creatingTask = true;
  let created: Session, pending: PendingDraft | undefined, painted: Promise<void> | undefined;
  try {
    // ⌘N never waits for the harness list when the last launch's list already has the default harness installed: the
    // draft is provisional and corrected when the real list lands (correctProvisionalTasks).
    const harness = pickHarness(providersForChoiceNow() ?? (lastLaunchHasDefault() ? state.providers : await providersForChoice()));
    const composing = launchComposition();
    if (composing) await composing;
    if (press.request !== overlayOpenRequest) { holdPress(press); return false; }
    if (press.generation !== state.generation) return false;
    if (!harness) { notify('Open Settings to check your installed agents.'); return false; }
    // An untouched draft is replaced so current defaults apply. Coming from elsewhere, a kept draft
    // (typed text or a worktree) is reopened; from inside one, New task starts another.
    const current = state.sessionId;
    // Retry a failed creation without merging its attachments into another kept draft.
    const retry = pendingDrafts.retryDraftForProject(active.id);
    // A settled draft (its worktree removed) is never reopened.
    const existing = !retry && state.sessions.find(task => task.draft && task.id !== current && task.projectId === active.id && !deletedSessions.has(task.id) && taskStage(task) !== 'completed');
    if (existing) { press.opened = true; press.thread = existing.id; bootPrompt?.bind(existing.id); state.query = ''; closeModal(); await selectSession(existing.id, true, undefined, 'pick'); return true; }
    const provisional = !providersKnown;
    const model = rememberedModel(harness.id), effort = rememberedEffort(harness.id);
    // The empty draft draws and takes the keyboard on this frame; the created one takes its place when it answers.
    state.query = ''; if (dialogEl().open) closeModal();
    pending = pendingDrafts.openPendingDraft(active.id, harness.id, model, effort, retry);
    let createdReady = false;
    const draft = pending;
    // Given one frame on screen even when create_session answers immediately; chrome only if creation is still pending.
    painted = pendingDrafts.paintDraftFirst(active.id, draft, () => createdReady, () => {
      finishPendingDraftOpen();
      state.drafts.flush();
    });
    const creating = call<Session>('create_session', { projectId: active.id, provider: harness.id, model, mode: 'full', draft: true, effort });
    const teamDefault = defaultTeamConfig === undefined && painted ? painted.then(ensureDefaultTeam) : ensureDefaultTeam();
    try {
      [created] = await Promise.all([creating, teamDefault]);
      createdReady = true;
      await painted;
    }
    catch (error) { abandonPendingDraft(pending); throw error; }
    noteProvisional(created, provisional);
    press.opened = true; press.thread = created.id;
  } finally { creatingTask = false; }
  const initialTeam: TeamSnapshot | null = defaultTeamConfig
    ? { sessionId: created.id, config: structuredClone(defaultTeamConfig), status: 'ready', round: 0, revision: 0, workers: [], updatedAt: created.updatedAt }
    : null;
  if (initialTeam) teams.set(created.id, initialTeam);
  // Pressed again after leaving the placeholder: the press is a later choice than that, so its draft still opens.
  const again = pending !== undefined && state.sessionId !== pending.id && press.generation === state.generation;
  const bound = pending ? bindPendingDraft(pending, created, again) : (state.sessions.unshift(created), true);
  if (!bound) teams.delete(created.id);
  checkProvisionalTasks();
  if (again) {
    seedEmptyThread(created.id);
    press.opened = press.request === overlayOpenRequest;
    return openOrHold(press.request, () => selectSession(created.id, true, undefined, 'pick'));
  }
  // Moved on meanwhile (another thread, the placeholder left): the created draft stays hidden, as a kept draft would.
  if (!bound || !pending || state.sessionId !== pending.id || state.generation !== pending.generation) { renderNavigation(); return false; }
  // A brand-new draft has no history and its team state is known: it opens at once with no redundant open_thread read.
  seedEmptyThread(created.id);
  teams.set(created.id, initialTeam);
  await selectSession(created.id, document.activeElement === promptField(), undefined, 'restore', painted, {
    page: { messages: [], hasOlder: false },
    task: taskOf(created.id) ?? created,
    architect: initialTeam,
  });
  return true;
}
// ⌘N's placeholder draft and its handoff to the created one (src/pending-draft.ts).
const pendingDrafts = createPendingDrafts({
  prefix: PENDING_DRAFT_PREFIX, state, isBotProject: id => botProjects.has(id), deleted: id => deletedSessions.has(id),
  taskCreation: () => taskCreation, threadLoading: () => threadLoading(), session: () => session(), promptField: () => promptField(),
  run: work => run(work), seedEmpty: id => seedEmptyThread(id), clearTeam: id => { teams.set(id, null); },
  select: selectPendingDraft, moveAttachments: (from, to) => moveDraftAttachments(from, to),
  moveSideDraft: (from, to) => btwPanel.moveUnlinkedDraft(from, to),
  paintChrome: createdReady => {
    showThreadScene(null);
    deselectRowsExcept($('#navigation'));
    navigationAfterPaint();
    if (createdReady) return;
    renderHeader(true); renderComposer();
    run(refreshInspectorIfStale(true));
    if (state.messages.length || !scrollIndicator?.element.hidden) scrollIndicator?.sync();
  },
  resetView: () => {
    slashPicker?.dispose(); slashPicker = undefined;
    fileMentionPicker?.dispose(); fileMentionPicker = undefined;
    closeContentMenus();
    transcriptRows = undefined;
    releaseTranscriptHold(transcriptScroller, false);
    cancelFollow(); resetTranscriptFollow();
    stopTailEase();
    if (tailRoom) setTailRoom(0);
    transcriptScroller.removeAttribute('aria-busy');
    transcriptScroller.removeAttribute('data-running');
    unobserveStreamThought(document.getElementById('stream-region'));
  },
  showWelcome: task => {
    transcriptScroller.innerHTML = projectWelcomeHtml(task);
    transcriptTailSpacer(transcriptScroller);
    notePaneSession('');
    syncNewTaskPage();
    $('.conversation-pane').classList.remove('bot-thread');
    document.body.classList.remove('chat-thread');
  },
  readBootCaret: () => bootPrompt?.readCaret(),
  drawComposer: drawPendingComposer,
  adoptBootField: (caret, id, kept) => bootPrompt?.adopt(caret as BootCaret | undefined, id, kept) !== undefined,
  bindPrompt: prompt => {
    voiceDictation.bind(prompt);
    // Empty drafts can take the known one-line height or their CSS size without a style/layout read.
    pendingPromptResize = undefined;
    const empty = promptEmptyFit;
    if (!prompt.value && empty?.rows === prompt.rows && empty.compact === promptCompactState(prompt)) {
      if (prompt !== promptObserved) promptOneLine = undefined;
      resizePrompt();
      return;
    }
    promptFit = undefined;
    promptOneLine = undefined;
    prompt.style.removeProperty('height');
    prompt.style.removeProperty('overflow-y');
    watchPrompt(prompt);
    // A restored draft is fitted before its first paint, so it never paints at the empty height and jumps.
    if (prompt.value) resizePrompt();
  },
});
function clearDraftAttachments(id: string): void {
  attachments.clear(id); state.browserAttachments.delete(id); state.moodboardAttachments.delete(id);
  pendingDrafts.parkedDraftFiles.delete(id);
  btwPanel.forgetUnlinkedDraft(id);
}
function moveDraftAttachments(fromId: string, toId: string): void {
  attachments.retarget(fromId, toId);
  const projectFiles = fromId === state.sessionId ? state.attachments : pendingDrafts.parkedDraftFiles.get(fromId);
  if (projectFiles?.length) pendingDrafts.parkedDraftFiles.set(toId, projectFiles);
  pendingDrafts.parkedDraftFiles.delete(fromId);
  const browser = state.browserAttachments.get(fromId), moodboard = state.moodboardAttachments.get(fromId);
  if (browser?.length) state.browserAttachments.set(toId, browser);
  if (moodboard?.length) state.moodboardAttachments.set(toId, moodboard);
  state.browserAttachments.delete(fromId); state.moodboardAttachments.delete(fromId);
}
/** Removes a placeholder's page, team and text, returning what was typed. */
function releasePlaceholder(id: string): string {
  const prompt = promptField(), shown = prompt?.dataset.sessionId === id;
  const typed = shown ? prompt.value : state.drafts.get(id) ?? '';
  state.drafts.delete(id);
  btwDrafts.delete(id);
  state.sessions = state.sessions.filter(task => task.id !== id);
  threadPages.delete(id); teams.delete(id);
  return typed;
}
/** The created draft takes the placeholder's place, typed text and attachments. False when the placeholder was left
 *  untouched (discarded by leaveDraft): the created draft is discarded too, unless New task was pressed `again`. */
function bindPendingDraft(pending: PendingDraft, created: Session, again = false): boolean {
  const discarded = deletedSessions.has(pending.id), index = state.sessions.findIndex(task => task.id === pending.id);
  const sideDraft = btwDrafts.get(pending.id);
  const typed = releasePlaceholder(pending.id);
  if (discarded && !again) { clearDraftAttachments(pending.id); discardDraft(created.id); return false; }
  pending.created = created.id;
  const waiting = draftWaitingSends.get(pending.id);
  if (waiting) {
    draftWaitingSends.delete(pending.id);
    waiting.sessionId = created.id;
    draftWaitingSends.set(created.id, waiting);
  }
  if (sideDraft) btwDrafts.set(created.id, { ...sideDraft, id: BTW_DRAFT + created.id });
  moveDraftAttachments(pending.id, created.id);
  btwPanel.moveUnlinkedDraft(pending.id, created.id);
  voiceDictation.migrateThread(pending.id, created.id);
  state.sessions = index >= 0 ? [...state.sessions.slice(0, index), created, ...state.sessions.slice(index)] : [created, ...state.sessions];
  if (typed) state.drafts.set(created.id, typed);
  // The shown prompt now belongs to the created draft, so the redraw that opens it keeps its text, focus and caret.
  const prompt = promptField();
  if (prompt?.dataset.sessionId === pending.id) {
    prompt.dataset.sessionId = created.id;
    // A typed draft warms now; an empty one once its open has finished (openThread), off ⌘N's own path.
    if (typed.trim()) prewarmNow(created);
  }
  return true;
}
/** create_session failed: the placeholder goes, and the thread it replaced comes back (or nothing, as before ⌘N). */
function abandonPendingDraft(pending: PendingDraft): void {
  const shown = state.sessionId === pending.id;
  if (shown) finishPendingDraftOpen();
  const draft = taskOf(pending.id);
  if (voiceDictation.ownsThread(pending.id)) voiceDictation.invalidate('Dictation cancelled because the task could not be created.');
  const keep = draft && draftKept(draft.id);
  if (shown && state.attachments.length) pendingDrafts.parkedDraftFiles.set(pending.id, state.attachments);
  const typed = releasePlaceholder(pending.id);
  if (keep) {
    pendingDrafts.retryDrafts.set(draft.id, { id: draft.id, projectId: draft.projectId, provider: draft.provider, typed });
    if (typed) {
      state.drafts.set(NEW_TASK_DRAFT + draft.projectId, typed);
      state.drafts.flush();
    }
  } else clearDraftAttachments(pending.id);
  if (!shown) { renderNavigation(); return; }
  const prompt = promptField();
  const keepPromptFocus = document.activeElement === prompt;
  if (prompt?.dataset.sessionId === pending.id) delete prompt.dataset.sessionId;
  const back = state.sessions.find(task => task.id === pending.previousId && !task.archived && !deletedSessions.has(task.id));
  if (back) { run(selectSession(back.id, keepPromptFocus, undefined, 'restore')); return; }
  ++state.generation; clearOpenSession(); state.messages = []; state.attachments = []; state.messagesLoading = false; render();
}
/** A projectless chat: its own folder, the usual harness and model. `from` is a New task moved to No project:
 *  the chat takes over its choices, typed text and attachments, so the draft is left empty and discarded on the way out. */
async function createChat(from: Session | undefined, press?: CreationPress | Pick<CreationPress, 'request' | 'generation' | 'opened' | 'thread'>): Promise<void> {
  if (creatingTask || (from && (from.id !== state.sessionId || deletedSessions.has(from.id)))) return;
  if (!press) return takeTurn(request => createChat(from, { request }));
  const hold = () => 'work' in press ? holdPress(press) : holdOpen(press.request, () => settleOpen(press.request, () => createChat(from, { request: press.request })));
  if (bootPending) await bootPending.catch(() => undefined);
  if (press.request !== overlayOpenRequest) { hold(); return; }
  if (creatingTask) return;
  closeModelPicker(); closeProjectPicker();
  press.generation = state.generation;
  // A chat nobody has written in yet is reopened, as New task reopens its draft.
  const unused = from ? undefined : state.sessions.find(task => chatTask(task) && task.lastPromptAt == null && !task.resumeId && !task.archived && !deletedSessions.has(task.id) && taskStage(task) !== 'completed');
  if (unused) {
    if (state.projectFilter) setProjectFilter('');
    press.opened = true; press.thread = unused.id; bootPrompt?.bind(unused.id); state.query = ''; closeModal(); await selectSession(unused.id, true, undefined, 'pick'); return;
  }
  // Held from before the harness list is awaited until the chat exists: a second click meanwhile makes no second chat.
  creatingTask = true;
  let created: Session;
  try {
    const harness = pickHarness(await providersForChoice());
    if (press.request !== overlayOpenRequest) { hold(); return; }
    if (press.generation !== state.generation) return;
    if (!harness) { notify('Open Settings to check your installed agents.'); return; }
    if (from) {
      while (provisionalCorrections.has(from.id)) await provisionalCorrections.get(from.id)?.catch(() => undefined);
      if (press.request !== overlayOpenRequest) { hold(); return; }
      if (press.generation !== state.generation || from.id !== state.sessionId || deletedSessions.has(from.id)) return;
      from = taskOf(from!.id) ?? from;
    }
    if (!from) leaveDraft('');
    const provisional = from ? provisionalTasks.has(from.id) : !providersKnown;
    created = await call<Session>('chat_create', from ? { provider: from.provider, model: from.model, mode: from.mode } : { provider: harness.id, model: rememberedModel(harness.id), mode: 'full' });
    noteProvisional(created, provisional);
    if (from?.reasoningEffort) created = await call<Session>('set_reasoning_effort', { sessionId: created.id, reasoningEffort: from.reasoningEffort });
    // Fresh pooled conversations choose their own account when the native run starts.
    const pooled = from && (from.provider === 'claude' || from.provider === 'codex') && namedConnections.pools?.includes(from.provider);
    const connection = from && !pooled && taskConnection(from)?.id;
    if (connection) namedConnections = await call<typeof namedConnections>('connection_assign', { sessionId: created.id, connectionId: connection });
    state.projects = await call<Project[]>('list_projects');
  } finally { creatingTask = false; }
  // chat_create announces the new row, so the refresh may already have listed it.
  upsertSession(created);
  checkProvisionalTasks();
  // Wait out any correction that started while chat_create/list_projects ran so leaveDraft sees configuringSessions clear.
  while (from && provisionalCorrections.has(from.id)) await provisionalCorrections.get(from.id)?.catch(() => undefined);
  if (press.request === overlayOpenRequest && press.generation !== state.generation) { renderNavigation(); return; }
  const opened = await openOrHold(press.request, async () => {
    if (from) {
      if (from.id !== state.sessionId || deletedSessions.has(from.id)) return;
      const prompt = promptField(), open = prompt?.dataset.sessionId === from.id;
      const typed = open ? prompt!.value : state.drafts.get(from.id) ?? '';
      if (typed) state.drafts.set(created.id, typed);
      state.drafts.delete(from.id);
      if (open) prompt!.value = '';
      attachments.restore(created.id, attachments.list(from.id)); attachments.clear(from.id);
      const browserItems = state.browserAttachments.get(from.id);
      if (browserItems?.length) state.browserAttachments.set(created.id, browserItems);
      state.browserAttachments.delete(from.id);
      // Project files and moodboards belong to the project, so a chat cannot send them.
      if (state.attachments.length || state.moodboardAttachments.get(from.id)?.length) notify('Project files and moodboards stay with the project, so they were not moved to the chat.');
      state.moodboardAttachments.delete(from.id);
    }
    press.opened = true; press.thread = created.id;
    if (state.projectFilter) setProjectFilter('');
    if (!from) bootPrompt?.bind(created.id);
    state.query = ''; closeModal(); await selectSession(created.id, true, undefined, 'pick');
  });
  if (!opened) renderNavigation();
}
/** Drops a chat's hidden project (and its empty folder) once no task uses it. */
async function forgetChat(projectId: string): Promise<void> {
  if (await call<boolean>('chat_cleanup', { projectId }).catch(() => false)) state.projects = state.projects.filter(p => p.id !== projectId);
}
type ChoiceOptions = Omit<Parameters<typeof openChoiceMenu>[0], 'anchor' | 'onClose'> & { afterClose?: () => void };
async function showChoices(anchor: HTMLElement, choices: ChoiceOptions | (() => Promise<ChoiceOptions>)): Promise<void> {
  wakeIdleShed();
  // A second click on the trigger closes its menu; a right-click (a point) moves it there instead.
  const point = typeof choices === 'function' ? undefined : choices.point;
  if (!point && pendingMenuOpen && liveAnchor(pendingMenuOpen.anchor) === anchor) { cancelPendingMenu(); return; }
  if (!point && choiceMenuCleanup && choiceMenuAnchor === anchor) { closeChoiceMenu(); return; }
  closeMenus();
  const { signal, release } = beginMenuOpen(anchor);
  const generation = state.generation;
  let options: ChoiceOptions;
  try {
    options = await (typeof choices === 'function' ? choices() : choices);
  } catch (error) {
    if (signal.aborted) return;
    throw error;
  } finally {
    release();
  }
  const live = liveAnchor(anchor);
  if (signal.aborted || generation !== state.generation || !live) return;
  anchor = live;
  choiceMenuAnchor = anchor;
  choiceMenuCleanup = openChoiceMenu({ ...options, anchor, onClose: () => {
    choiceMenuCleanup = undefined; choiceMenuAnchor = undefined;
    if (anchor.closest('#sidebar-bots-panel')) window.setTimeout(() => { if (botsListPendingRender) renderBots(); }, 0);
    options.afterClose?.();
  } });
}
async function showMode(anchor: HTMLElement, target = session()): Promise<void> {
  const s = target; if (!s || isRunning(s.id) || taskBusyConfiguring(s.id)) return;
  const generation = state.generation, inPanel = s.id !== state.sessionId;
  const current = () => inPanel ? (btwSideTask() ?? btwDraftTask())?.id === s.id : s.id === state.sessionId;
  const locked = pandaOsInstallLocked(s.id);
  const modes = locked ? [composerApprovalMode(s)] : approvalModes(s.provider, s.mode);
  await showChoices(anchor, { title: 'Permissions', width: 320, items: modes.map(mode => ({ ...mode, leading: toned(icon(mode.icon), MODE_TONES[mode.id]), selected: s.mode === mode.id })), onSelect: async id => {
    if (locked) return;
    if (!current() || generation !== state.generation || isRunning(s.id) || taskBusyConfiguring(s.id)) throw new Error('Select the task again to change its permissions.');
    if (isBtwDraft(s)) {
      const chosen = modes.find(mode => mode.id === id); if (!chosen) throw new Error('Choose an available approval behavior.');
      saveBtwDraft(s, { mode: id as Mode }); return;
    }
    while (provisionalCorrections.has(s.id)) await provisionalCorrections.get(s.id)?.catch(() => undefined);
    const live = taskOf(s.id);
    if (!live || deletedSessions.has(s.id) || !current() || generation !== state.generation || isRunning(s.id) || taskBusyConfiguring(s.id)) throw new Error('Select the task again to change its permissions.');
    const chosen = approvalModes(live.provider, live.mode).find(mode => mode.id === id);
    if (!chosen) throw new Error('Choose an available approval behavior.');
    configuringSessions.add(s.id);
    try {
      await call('update_session', { attended: true, sessionId: s.id, mode: id as Mode });
      if (s.id === state.sessionId) resetPrewarm();
      const saved = taskOf(s.id); if (saved) saved.mode = id as Mode;
      architectView?.modeChanged();
      if (inPanel) btwPanel.refresh();
      else if (s.id === state.sessionId) {
        if (saved) syncOverlayContext({ projectId: saved.projectId, provider: saved.provider, model: saved.model || 'default', mode: saved.mode, reasoningEffort: saved.reasoningEffort ?? null });
        const trigger = document.querySelector<HTMLElement>('#mode-picker-trigger');
        if (trigger) {
          trigger.innerHTML = modeFaceHtml(chosen);
          trigger.dataset.mode = chosen.id; trigger.dataset.tip = modeTip(chosen); trigger.setAttribute('aria-label', modeName(chosen)); trigger.setAttribute('aria-description', chosen.description);
          trayStateChanged();
        }
      }
    } catch (error) {
      if (errorText(error) === PANDAOS_INSTALL_MODE_LOCKED) {
        rememberPandaOsInstallLock(s.id);
        if (inPanel) btwPanel.refresh();
        else if (current()) refreshModelLabels();
        throw new Error(PANDAOS_INSTALL_MODE_LOCKED);
      }
      throw error;
    } finally { configuringSessions.delete(s.id); }
  } });
}
async function showTaskMenu(anchor: HTMLElement): Promise<void> {
  const s = session(); if (!s) { await createTask(); return; }
  if (isPendingDraft(s.id)) return;
  const generation = state.generation;
  const assigned = namedConnections.tasks[s.id];
  const accounts = s.remoteDevice || s.cloud ? [] : namedConnections.connections
    .filter(connection => connection.provider === s.provider)
    .sort((a, b) => Number(b.id === assigned) - Number(a.id === assigned));
  const accountBusy = isRunning(s.id) || configuringSession(s.id);
  const accountDescription = isRunning(s.id) ? 'Stop the agent before changing accounts.'
    : configuringSession(s.id) ? 'Wait for task configuration to finish.' : undefined;
  const defaultAccount = `Default ${provider(s.provider)?.name ?? s.provider} setup`;
  await showChoices(anchor, { title: 'Task actions', actions: true, items: [
    { id: 'pin-task', label: s.pinned ? 'Unpin task' : 'Pin task', icon: 'pin', disabled: orderingBusy },
    { id: 'rename', label: 'Rename task', icon: 'edit' },
    { id: 'jev-tests', label: 'Browser tests with Jev', icon: 'spark' },
    ...jevDecisionsEnabled ? [{ id: 'jev-assist', label: 'Jev assistance', icon: 'spark' }] : [],
    taskStage(s) === 'completed' ? { id: 'board-reopen', label: 'Reopen task', icon: 'undo' } : { id: 'board-complete', label: 'Settle task', icon: 'check', disabled: isRunning(s.id) || configuringSession(s.id) },
    ...s.provider === 'codex' ? [{ id: 'goal', label: 'Manage goal', icon: 'spark' }, { id: 'jobs', label: 'Background commands', icon: 'terminal' }, { id: 'usage', label: 'Codex usage', icon: 'activity' }] : [],
    { id: 'harness-console', label: 'Open harness console', icon: 'terminal' },
    { id: 'export-debug', label: 'Export debug session…', icon: 'download' },
    { id: 'copy-path', label: s.worktreePath ? 'Copy worktree path' : 'Copy project path', icon: 'copy', disabled: !workspacePath(s) },
    ...s.worktreePath ? [] : [{ id: 'worktree', label: newTaskView() ? 'Work in a new worktree…' : 'New task in a worktree…', icon: 'worktree' }],
    { id: 'delete-task', label: 'Delete task…', icon: 'trash', danger: true, disabled: isRunning(s.id) || configuringSession(s.id) || finishingStreams.has(s.id), description: isRunning(s.id) ? 'Stop the agent before deleting this task.' : undefined },
    ...accounts.map((connection, index) => ({ id: `account:${connection.id}`, label: connection.name, icon: 'team', heading: index === 0 ? 'Account' : undefined, selected: connection.id === assigned, disabled: accountBusy, description: accountDescription })),
    ...accounts.length && assigned ? [{ id: 'account:default', label: defaultAccount, icon: 'team', selected: false, disabled: accountBusy, description: accountDescription }] : [],
  ], onSelect: async id => {
    if (s.id !== state.sessionId || generation !== state.generation) return;
    closeChoiceMenu();
    if (id.startsWith('account:')) {
      if (isRunning(s.id) || configuringSession(s.id)) return;
      const connectionId = id === 'account:default' ? null : accounts.find(connection => `account:${connection.id}` === id)?.id;
      if (connectionId === undefined || connectionId === (namedConnections.tasks[s.id] ?? null)) return;
      const name = accounts.find(connection => connection.id === connectionId)?.name ?? defaultAccount;
      configuringSessions.add(s.id);
      try {
        const snapshot = await call<typeof namedConnections>('connection_assign', { sessionId: s.id, connectionId });
        if (s.id !== state.sessionId || generation !== state.generation) return;
        namedConnections = snapshot;
        s.resumeId = null;
        refreshModelLabels();
        notify(`Using ${name}. Same conversation, new harness session.`);
      } catch (error) { notifyError(errorText(error)); }
      finally { configuringSessions.delete(s.id); }
      return;
    }
    run(action(id, anchor));
  } });
}
async function pinTask(id: string): Promise<void> {
  const task = taskOf(id);
  if (!task || isPendingDraft(task.id) || orderingBusy) return;
  orderingBusy = true; $('#navigation').setAttribute('aria-busy', 'true');
  try {
    const saved = await call<Session>('pin_session', { sessionId: id, pinned: !task.pinned });
    const current = taskOf(id);
    if (current) { current.pinned = saved.pinned; current.sidebarOrder = saved.sidebarOrder; }
    notify(saved.pinned ? 'Task pinned' : 'Task unpinned', saved.pinned ? undefined : () => run(pinTask(id)));
  } finally { orderingBusy = false; renderNavigation(); }
}
async function reorderThreads(ids: string[], focus: string): Promise<void> {
  if (orderingBusy || ids.length < 2) return;
  const generation = state.generation;
  orderingBusy = true; $('#navigation').setAttribute('aria-busy', 'true');
  // Keep navigation metadata separate from provider/stream state changed during IPC.
  try {
    const saved = await call<Session[]>('reorder_sessions', { sessionIds: ids });
    const ranks = new Map(saved.map(task => [task.id, task.sidebarOrder]));
    for (const task of state.sessions) if (ranks.has(task.id)) task.sidebarOrder = ranks.get(task.id);
  } finally {
    const restoreFocus = document.activeElement === document.body && generation === state.generation;
    orderingBusy = false; renderNavigation();
    if (restoreFocus) {
      $('#navigation').querySelector<HTMLElement>(`.task-item[data-id="${CSS.escape(focus)}"]`)?.focus({ preventScroll: true });
    }
  }
}
/** Row buttons and the row menu act on any sidebar task, not only the open one. */
function sidebarTaskAction(kind: 'complete' | 'reopen' | 'delete', id: string): void {
  const task = taskOf(id); if (!task) return;
  const current = () => taskOf(id);
  if (kind === 'delete') showDeleteTask(task);
  else {
    // Undo puts back exactly what settling took away: the stage and the unread mark.
    const before = taskStage(task), unread = unreviewed?.has(id) ?? false;
    run(changeTaskStage(task, kind === 'complete' ? 'completed' : 'review').then(() => {
      const saved = current();
      if (kind === 'complete' && saved && taskStage(saved) === 'completed') notify('Task settled', () => {
        const again = current(); if (!again) return;
        run(changeTaskStage(again, before).then(() => {
          if (!unread || id === state.sessionId) return;
          (unreviewed ??= readCollapsed(localStorage, UNREVIEWED_KEY)).add(id); saveUnreviewed(); renderNavigation();
        }));
      });
    }));
  }
}
async function showSidebarTaskMenu(row: HTMLElement, point?: { x: number; y: number }, anchor: HTMLElement = row): Promise<void> {
  const id = row.dataset.id!, task = taskOf(id);
  if (!task) return;
  const ids = threadGroupRows(row).map(item => item.dataset.id!), index = ids.indexOf(id);
  const group = row.closest<HTMLElement>('[data-thread-group]')?.dataset.threadGroup ?? '';
  // Active and Settled keep their own order: no Move up/down there.
  const movable = !['active', 'completed'].includes(group);
  const fixed = row.dataset.reorderable !== 'true', busy = isRunning(id) || configuringSession(id), done = taskStage(task) === 'completed';
  const unread = unreviewed?.has(id) ?? false, path = workspacePath(task);
  const branch = task.worktreeBranch ?? '';
  await showChoices(anchor, { title: 'Task actions', point, actions: true, width: 280, items: [
    { id: 'pin', label: task.pinned ? 'Unpin task' : 'Pin task', icon: 'pin', disabled: orderingBusy },
    ...movable ? [
      { id: 'up', label: 'Move up', icon: 'arrow', disabled: fixed || orderingBusy || index < 1 },
      { id: 'down', label: 'Move down', leading: icon('arrow', 'icon-down'), disabled: fixed || orderingBusy || index === ids.length - 1 },
    ] : [],
    ...id === state.sessionId || tiles.has(id) ? [] : [{ id: 'beside', label: 'Open beside', icon: 'panel', separator: true }],
    { id: 'rename', label: 'Rename…', icon: 'edit', separator: id === state.sessionId || tiles.has(id) },
    ...userProjects().some(p => p.id === task.projectId) ? [{ id: 'project-icon', label: 'Project icon…', icon: 'images' }] : [],
    ...task.archived ? [] : [{ id: 'wake', label: 'Schedule a wake-up…', icon: 'clock' }],
    ...id === state.sessionId ? [] : [{ id: 'unread', label: unread ? 'Mark as read' : 'Mark as unread', icon: 'chat' }],
    ...branch && !task.archived && !task.remoteDevice ? [{ id: 'branch-task', label: `New task from ${branch}…`, icon: 'worktree' }] : [],
    ...branch ? [{ id: 'copy-branch', label: 'Copy branch name', icon: 'copy', separator: true }] : [],
    ...path ? [{ id: 'copy-path', label: task.worktreePath ? 'Copy worktree path' : 'Copy project path', icon: 'copy', separator: !branch }] : [],
    { id: 'copy-id', label: 'Copy task ID', icon: 'copy', separator: !branch && !path },
    { id: 'export-debug', label: 'Export debug session…', icon: 'download' },
    { id: 'stage', label: done ? 'Reopen' : 'Settle', icon: done ? 'undo' : 'check', disabled: busy, separator: true },
    { id: 'delete', label: 'Delete task…', icon: 'trash', danger: true, disabled: busy || finishingStreams.has(id), description: isRunning(id) ? 'Stop the agent before deleting this task.' : undefined },
  ], onSelect: async choice => {
    closeChoiceMenu();
    if (choice === 'beside') { tiles.open(id); return; }
    if (choice === 'pin') { run(pinTask(id)); return; }
    if (choice === 'wake') { openWakeComposer(anchor.isConnected ? anchor : $('#navigation'), id); return; }
    if (choice === 'stage' || choice === 'delete') { sidebarTaskAction(choice === 'stage' ? done ? 'reopen' : 'complete' : choice, id); return; }
    // Renames the row's task in place; the open thread stays open.
    if (choice === 'rename') { showRename(task); return; }
    if (choice === 'project-icon') { run(showProjectIcon(anchor, task.projectId, point)); return; }
    if (choice === 'branch-task') { await selectSession(id); worktrees.openDialog('new'); return; }
    if (choice === 'unread') {
      const seen = unreviewed ??= readCollapsed(localStorage, UNREVIEWED_KEY);
      if (unread) seen.delete(id); else seen.add(id);
      saveUnreviewed(); renderNavigation(); return;
    }
    if (choice === 'export-debug') { await exportDebugBundle(task, anchor); return; }
    if (choice === 'copy-branch' || choice === 'copy-path' || choice === 'copy-id') {
      try { await copyToClipboard(choice === 'copy-branch' ? branch : choice === 'copy-path' ? path : id); }
      catch (error) { notifyError(error instanceof Error ? error.message : String(error)); return; }
      notify(choice === 'copy-branch' ? 'Branch name copied' : choice === 'copy-path' ? 'Path copied' : 'Task ID copied'); return;
    }
    // Resolve the current list after an agent activity change or project filter.
    const row = $('#navigation').querySelector<HTMLElement>(`.task-item[data-id="${CSS.escape(id)}"]`);
    if (!row) return;
    const current = threadGroupRows(row).map(item => item.dataset.id!), from = current.indexOf(id);
    const to = from + (choice === 'up' ? -1 : 1);
    if (from >= 0 && to >= 0 && to < current.length) {
      [current[from], current[to]] = [current[to], current[from]];
      run(reorderThreads(current, id));
    }
  } });
}
// Match the viewer's platform wording without loading it for the project menu.
const REVEAL_LABEL = isMac ? 'Reveal in Finder' : isWindows ? 'Show in Explorer' : 'Open folder';
/** A folder's menu (… or right-click): new task, collapse the others, reveal, remove. */
async function showFolderMenu(heading: HTMLElement, point?: { x: number; y: number }): Promise<void> {
  const id = heading.dataset.project!, project = projectOf(id);
  if (!project) return;
  const anchor = heading.parentElement?.querySelector<HTMLElement>('.folder-actions') ?? heading;
  await showChoices(anchor, { title: 'Project actions', point, actions: true, width: 280, items: [
    { id: 'new', label: 'New task', icon: 'plus' },
    ...(isChatProject(project) ? [] : [{ id: 'add-folder', label: 'Add Folder to Workspace…', icon: 'folder' }]),
    { id: 'collapse', label: 'Collapse other projects', icon: 'folder' },
    // A browser tab cannot reveal a folder on the PandaCode machine.
    ...(webMode || unreadableFields(project).includes('path') ? [] : [{ id: 'reveal', label: REVEAL_LABEL, icon: 'folder', separator: true }]),
    { id: 'remove', label: 'Remove project…', icon: 'trash', danger: true, separator: true },
  ], onSelect: async choice => {
    closeChoiceMenu();
    if (choice === 'new') { await createTask(id); return; }
    if (choice === 'add-folder') { await addWorkspaceFolder(id).catch(report); return; }
    if (choice === 'reveal') { await call('reveal_path', { path: project.path }); return; }
    if (choice === 'remove') { showRemoveProject(project); return; }
    for (const other of userProjects()) if (other.id !== id) state.collapsedFolders.add(other.id);
    state.collapsedFolders.delete(id); saveCollapsedFolders(); renderNavigation();
  } });
}
function showRemoveProject(project: Project): Promise<boolean> {
  const dialog = modal(`Remove ${projectTitle(project)}?`, `<form id="remove-project-form" data-project-id="${escape(project.id)}"><p class="dialog-description">Its tasks are removed from PandaCode. The folder stays on disk.</p><div class="dialog-footer"><button type="button" class="secondary-button" data-action="close-dialog">Cancel</button><button type="submit" class="primary-button danger">Remove project</button></div></form>`, 'compact-dialog');
  const form = dialog.querySelector<HTMLFormElement>('#remove-project-form')!;
  form.querySelector<HTMLButtonElement>('[data-action="close-dialog"]')!.focus();
  return new Promise(resolve => {
    let settled = false;
    const finish = (removed: boolean): void => { if (!settled) { settled = true; resolve(removed); } };
    dialog.addEventListener('close', () => finish(false), { once: true });
    form.addEventListener('submit', event => {
      event.preventDefault();
      event.stopPropagation();
      const submitter = form.querySelector<HTMLButtonElement>('[type="submit"]');
      if (submitter?.disabled) return;
      if (submitter) submitter.disabled = true;
      run((async () => {
        try {
          await removeProject(project.id);
          finish(true);
          if (dialog.open && form.isConnected) closeModal();
        } finally {
          if (submitter?.isConnected) submitter.disabled = false;
        }
      })());
    });
  });
}
/** Sort and view: task order and tasks per section. Saved per window. */
async function showSidebarSort(anchor: HTMLElement): Promise<void> {
  const sort = sidebarSort;
  await showChoices(anchor, { title: 'Sort and view', width: 280, items: [
    { id: 'tasks:manual', label: 'Manual', description: 'drag to arrange', heading: 'Sort tasks', selected: sort.tasks === 'manual' },
    { id: 'tasks:recent', label: 'Recent activity', selected: sort.tasks === 'recent' },
    { id: 'tasks:created', label: 'Created', selected: sort.tasks === 'created' },
    ...PER_PROJECT.map(count => ({ id: `perProject:${count}`, label: `${count} tasks`, short: String(count), segment: 'Show per section', selected: sort.perProject === count })),
  ], onSelect: id => {
    const [key, value] = id.split(':');
    const next: SidebarSort = key === 'perProject' ? { ...sidebarSort, perProject: Number(value) } : { ...sidebarSort, [key]: value };
    sidebarSort = readSort({ getItem: () => JSON.stringify(next) });
    try { localStorage.setItem(SORT_KEY, JSON.stringify(sidebarSort)); } catch { /* per-launch preference only */ }
    renderNavigation();
  } });
}
/** Rows in the order they are drawn, skipping closed folders and sections. */
function visibleSidebarRows(): HTMLElement[] {
  return [...$('#navigation').querySelectorAll<HTMLElement>('.task-item')].filter(row => !row.closest('[hidden]'));
}
/** The prompt's Enter: runs local commands or queues a message while a turn runs (`steer`, ⌘/Ctrl Enter, steers it). */
function submitPrompt(steer: boolean): void {
  wakeIdleShed();
  if (composerRetryReason()) return;
  if (isRunning()) run(steer ? steerFromComposer() : queueOrRunLocalCommand());
  else if (finishingStreams.has(state.sessionId)) run(enqueueFromComposer()); else run(send());
}
/** -1 for the previous thread (⌘⇧[, ⌃⇧Tab), 1 for the next (⌘⇧], ⌃Tab), 0 for any other key. */
function threadStepKey(event: KeyboardEvent): -1 | 0 | 1 {
  if (event.altKey) return 0;
  if ((event.metaKey || event.ctrlKey) && event.shiftKey && (event.code === 'BracketLeft' || event.code === 'BracketRight')) return event.code === 'BracketLeft' ? -1 : 1;
  if (event.ctrlKey && !event.metaKey && event.key === 'Tab') return event.shiftKey ? -1 : 1;
  return 0;
}
/** ⌘1…⌘9 open the Nth visible task, ⌘⇧[ / ⌘⇧] (and ⌃⇧Tab / ⌃Tab, also from the prompt) the previous and next, / filters, ⌘Z undoes. */
function sidebarShortcut(event: KeyboardEvent): boolean {
  // A key that took the keyboard back from a parked prompt is the prompt's (caret-park.ts keyTarget).
  const command = event.metaKey || event.ctrlKey, target = caretPark.keyTarget(event) as HTMLElement;
  if (target instanceof Element && target.closest('.floating-menu, [role="dialog"], [role="menu"]')) return false;
  const typing = target.matches('input, textarea, select, [contenteditable="true"]');
  if (event.key === 'Escape' && target.id === 'sidebar-filter') {
    event.preventDefault();
    if ((target as HTMLInputElement).value) { state.query = ''; renderNavigation(); } else target.blur();
    return true;
  }
  // ⌃Tab / ⌃⇧Tab step through threads even from the prompt (they never edit text there); ⌘⇧[ / ⌘⇧] stay with fields.
  const stepKey = threadStepKey(event), fromPrompt = target.id === 'prompt' && event.key === 'Tab';
  if (stepKey && (!typing || fromPrompt)) {
    const rows = visibleSidebarRows(), index = rows.findIndex(row => row.dataset.id === state.sessionId);
    const next = rows[index < 0 ? 0 : index + stepKey];
    event.preventDefault();
    if (next) run(selectSession(next.dataset.id!, fromPrompt));
    return true;
  }
  // Never take keys meant for the prompt or any other field.
  if (typing) return false;
  if (command && !event.shiftKey && !event.altKey && /^[1-9]$/.test(event.key)) {
    const row = visibleSidebarRows()[Number(event.key) - 1];
    if (row) { event.preventDefault(); run(selectSession(row.dataset.id!)); }
    return Boolean(row);
  }
  // / filters from the task list or anywhere that is not a control (the typing guard above already
  // passed); when the field is not shown (a narrow window) the key is left alone.
  const filter = $('#sidebar-filter');
  const control = !$('#navigation').contains(target) && target.closest('button, a[href], [role="button"], [role="menuitem"], [role="tab"], summary');
  if (event.key === '/' && !command && !event.altKey && !control && filter.getClientRects().length) {
    event.preventDefault(); filter.focus(); return true;
  }
  if (command && !event.shiftKey && !event.altKey && event.code === 'KeyZ' && toastUndo) {
    event.preventDefault(); runToastUndo(); return true;
  }
  return false;
}
/** A project's favicon or app icon; the sidebar redraws once a new one has loaded. */
function projectAppIcon(projectId: string, name: string): string {
  return projectIconHtml(projectId, name, id => call<string | null>('project_icon', { projectId: id }), () => renderNavigation());
}
/** The project's icon menu (src/project-icon-picker.ts); a change reloads the icon everywhere it shows. */
async function showProjectIcon(anchor: HTMLElement, projectId: string, point?: { x: number; y: number }): Promise<void> {
  const project = userProjects().find(p => p.id === projectId);
  if (!project) return;
  await showChoices(anchor.isConnected ? anchor : $('#navigation'), async () => (await import('./project-icon-picker')).projectIconMenu({
    call, modal, closeModal, notifyError,
    changed: id => { forgetProjectIcon(id); renderNavigation(); },
  }, { id: project.id, title: projectTitle(project) }, point));
}
let projectFilterMenu: { setItems(items: ChoiceOptions['items']): void } | undefined;
function projectFilterItems(): ChoiceOptions['items'] {
  return [
    { id: '', label: 'All projects', icon: 'folder', selected: !state.projectFilter },
    ...userProjects().map(p => ({ id: p.id, label: projectTitle(p), description: p.path, leading: projectAppIcon(p.id, projectTitle(p)), selected: p.id === state.projectFilter })),
  ];
}
async function showProjectFilter(anchor: HTMLElement): Promise<void> {
  await showChoices(anchor, {
    title: 'Filter projects', searchPlaceholder: 'Search projects…', width: 300,
    items: projectFilterItems(),
    onOpen: menu => { projectFilterMenu = menu; },
    afterClose: () => { projectFilterMenu = undefined; },
    onSelect: async id => {
      setProjectFilter(id);
      if (id) await selectProject(id); else renderNavigation();
    },
  });
}
async function showDefaultProvider(anchor: HTMLElement): Promise<void> {
  let providers = state.providers;
  if (!providersKnown) {
    if (pendingMenuOpen?.anchor === anchor) { cancelPendingMenu(); return; }
    if (choiceMenuCleanup && choiceMenuAnchor === anchor) { closeChoiceMenu(); return; }
    closeMenus();
    const { epoch, release } = beginMenuOpen(anchor);
    const generation = state.generation;
    providers = await Promise.resolve(knownProviders()).finally(release);
    const live = liveAnchor(anchor);
    if (epoch !== menuEpoch || generation !== state.generation || !live || !settingsView) return;
    anchor = live;
  }
  await showChoices(anchor, { title: 'Default agent', items: providers.map(p => ({ id: p.id, label: p.name, provider: p.id, selected: state.defaultProvider === p.id })), onSelect: id => {
    state.defaultProvider = id as ProviderId; localStorage.setItem('pandacode.provider', id);
    localStorage.setItem('pandacode.defaultProvider', id);
    refreshDefaultAgent();
  } });
}
function defaultModelLabel(): string {
  const id = state.defaultProvider, model = rememberedModel(id);
  return (provider(id)?.models.find(entry => entry.id === model) ?? fallbackModel(id, model)).name;
}
function refreshDefaultAgent(): void {
  const agent = document.getElementById('default-provider'), model = document.querySelector('#default-model span');
  if (agent) agent.innerHTML = `${providerLogo(state.defaultProvider)}<span>${escape(provider(state.defaultProvider)?.name ?? shortProvider(state.defaultProvider))}</span>${icon('down')}`;
  if (model) model.textContent = defaultModelLabel();
}
async function showDefaultModel(anchor: HTMLElement): Promise<void> {
  if (pendingMenuOpen?.anchor === anchor) { cancelPendingMenu(); return; }
  if (modelPickerCleanup) { closeModelPicker(); return; }
  closeMenus();
  const { epoch, release } = beginMenuOpen(anchor);
  const { openModelPicker } = await import('./model-picker').finally(release);
  const live = liveAnchor(anchor);
  if (epoch !== menuEpoch || !live) return;
  anchor = live;
  modelPickerCleanup = openModelPicker({
    anchor, providers: providersKnown ? state.providers : [], current: { provider: state.defaultProvider, model: rememberedModel(state.defaultProvider) },
    canSwitchProvider: true, loadModels, loadProviders: providersKnown ? undefined : () => providersReady, placement: 'below', onClose: () => { modelPickerCleanup = undefined; },
    onSelect: async (providerId, model) => {
      state.defaultProvider = providerId;
      localStorage.setItem('pandacode.provider', providerId); localStorage.setItem('pandacode.model.' + providerId, model);
      localStorage.setItem('pandacode.defaultProvider', providerId); localStorage.setItem('pandacode.defaultModel.' + providerId, model);
      refreshDefaultAgent();
    },
  });
}
function showDeleteTask(task = session()): void {
  if (!task || isRunning(task.id) || taskBusyConfiguring(task.id)) return;
  const dialog = modal('Delete task?', `<form id="delete-task-form"><p class="delete-task-name">${escape(task.title)}</p><p class="delete-task-description">Permanently delete this conversation and its worker history from PandaCode? This cannot be undone. Its terminal tabs close and running commands may stop. Project files and worktrees stay.</p><p class="delete-task-error" role="alert" hidden></p><div class="dialog-footer"><button type="button" class="secondary-button" data-action="close-dialog">Cancel</button><button type="submit" class="secondary-button delete-task-confirm">Delete task</button></div></form>`, 'delete-task-dialog');
  const form = dialog.querySelector<HTMLFormElement>('#delete-task-form')!;
  const confirm = form.querySelector<HTMLButtonElement>('[type="submit"]')!;
  const error = form.querySelector<HTMLElement>('[role="alert"]')!;
  const ownsDialog = () => dialog.open && form.isConnected;
  form.querySelector<HTMLButtonElement>('[data-action="close-dialog"]')!.focus();
  form.addEventListener('submit', event => {
    event.preventDefault(); event.stopPropagation();
    if (confirm.disabled) return;
    confirm.disabled = true; confirm.setAttribute('aria-busy', 'true'); error.hidden = true;
    void (async () => {
      try {
        const result = await call<{deletedSessionIds: string[]}>('delete_session', { attended: true, sessionId: task.id });
        if (chatTask(task)) await forgetChat(task.projectId);
        removeDeletedSessions(result.deletedSessionIds);
        if (ownsDialog()) closeModal();
        notify('Task deleted');
      } catch (failure) {
        if (ownsDialog()) { error.textContent = String(failure instanceof Error ? failure.message : failure); error.hidden = false; }
        else report(failure);
      } finally { confirm.disabled = false; confirm.removeAttribute('aria-busy'); }
    })();
  });
}
function showRename(task?: Session): void { const s = task ?? session(); if (!s || isPendingDraft(s.id)) return; modal('Rename task', `<form id="rename-form" data-session-id="${escape(s.id)}"><label for="task-title" class="field-label">Task name</label><input id="task-title" name="title" value="${escape(s.title)}" maxlength="200" required><div class="dialog-footer"><button type="button" class="secondary-button" data-action="close-dialog">Cancel</button><button class="primary-button">Save</button></div></form>`); document.querySelector<HTMLInputElement>('#task-title')?.select(); }
async function discoverSettingsProviders(): Promise<Provider[]> {
  // Refresh also retries unchanged harnesses and invalidates their older in-flight metadata.
  modelCatalogs.clear();
  const generation = askingProviderList();
  providersLanded(await call<Provider[]>('list_providers', { force: true }), generation, true);
  return state.providers;
}
/** Settings is a full page over the workspace; Back or Escape returns to where you were. */
let settingsView: import('./settings').SettingsView | undefined;
let settingsOpening: Promise<void> | undefined;
let settingsReturnFocus: HTMLElement | null = null;
async function showSettings(section?: import('./settings').SettingsSection, intent?: { newForSession?: string; editScheduleId?: string }): Promise<void> {
  // "Back to settings" in a dialog returns here; the dialog closes first.
  if (dialogEl().open) closeModal();
  closeMenus();
  const host = $('#settings-page');
  // A schedules intent needs a fresh mount; the page reads it once.
  if (settingsView && intent) closeSettings();
  if (settingsView) { if (section) settingsView.show(section); return; }
  if (settingsOpening) { await settingsOpening; if (section) (settingsView as import("./settings").SettingsView | undefined)?.show(section); return; }
  settingsReturnFocus = document.activeElement as HTMLElement | null;
  host.hidden = false;
  $('.workspace').classList.add('settings-open');
  coverWorkspace(true);
  // Settings covers the workspace before its module has loaded: hold focus on the page meanwhile, so a key pressed in
  // that window (Escape) reaches the app's handler instead of a hidden Full View Studio underneath.
  if (!host.contains(document.activeElement)) { host.tabIndex = -1; host.focus({ preventScroll: true }); }
  settingsOpening = import('./settings').then(({ mountSettings }) => {
    if (host.hidden) return;
    settingsView = mountSettings(host, {
      providers: state.providers, defaultProvider: state.defaultProvider, defaultModel: defaultModelLabel(), activityExpanded: activityExpanded(),
      compact: document.body.classList.contains('compact'), wallpapers: wallpapers.preferences.enabled,
      theme: currentTheme(), preview, section, discover: discoverSettingsProviders, versionPending: providerVersionPending, listPending: providerListPending,
      projects: { list: userProjects, remove: removeProject, rename: renameProject, relocate: changeProjectFolder, addFolder: addWorkspaceFolder, removeFolder: removeWorkspaceFolder, reorderFolders: reorderWorkspaceFolders },
      turnChecks: turnChecksEnabled(),
      github: target => github.mountSettings(target, project()?.id ?? state.projects[0]?.id ?? ''),
      teams: { loadModels, call },
      cloud: { call, listen: (name, callback) => (subscribe as (name: string, callback: (event: any) => void) => Promise<() => void>)(name, callback) },
      skills: { call, projects: () => userProjects().map(p => ({ id: p.id, name: projectTitle(p) })), activeProject: () => project()?.id ?? '' },
      remote: remoteHost,
      pandaos: {
        ...remoteHost,
        providers: () => state.providers, defaultProvider: () => state.defaultProvider, defaultModel: () => rememberedModel(state.defaultProvider),
        openSection: section => settingsView?.show(section),
        launchAgent: launchPandaOsAgent,
      },
      schedules: { intent, openThread: id => { closeSettings(); run(selectSession(id, true)); } },
      clearDrafts: clearSavedDrafts,
      keepDrafts: { get: () => state.drafts.keepsDrafts, set: on => state.drafts.setKeeping(on) },
      embed: {
        localModels: async target => {
          const { mountLocalModelsSettings } = await import('./local-models-settings');
          if (!target.isConnected) return () => {};
          const view = mountLocalModelsSettings(target, {
            onNotify: (message, tone) => tone === 'error' ? notifyError(message) : notify(message),
            onUseModel: (modelKey, modelName) => {
              const task = session();
              if (task) {
                if (task.cloud) throw new Error(localCloudModelError);
                if (task.remoteDevice || composerDevice()) throw new Error('Open a task on this computer to use this model.');
                if (isRunning(task.id) || taskBusyConfiguring(task.id)) throw new Error('Select an idle task to change its model.');
              }
              const generation = state.generation;
              return async () => {
                if (task) {
                  const current = () => state.sessionId === task.id;
                  void loadModels('local').catch(() => undefined);
                  await saveExplicitHarness(task.id, () => configureComposerModel(task, 'local', modelKey, { current, generation }));
                }
                if (target.isConnected) closeSettings();
                notify(task ? `Switched to ${modelName}` : `Default local model set to ${modelName}`);
              };
            },
          });
          return () => view.dispose();
        },
        colors: async target => (await import('./theme-settings')).mountThemeSettings(target, { call, notify, chooseVsix: () => import('./bridge').then(bridge => bridge.chooseVsix()) }),
        wallpapers: async target => {
          const cleanup = (await import('./wallpaper-settings')).mountWallpaperSettings(target, wallpapers);
          // Keep the Wallpapers switch and the scene controls it reveals in step with the saved choice.
          const unsubscribe = wallpapers.subscribe(() => {
            const on = wallpapers.preferences.enabled, box = host.querySelector<HTMLInputElement>('#daily-wallpapers');
            if (box) box.checked = on;
            host.querySelector<HTMLElement>('.settings-wallpapers')?.toggleAttribute('hidden', !on);
          });
          return () => { unsubscribe(); cleanup(); };
        },
        providerConnections: async target => {
          const [{ mountProviderSettings }, providers] = await Promise.all([import('./provider-settings'), Promise.resolve(knownProviders()).catch(() => state.providers)]);
          return mountProviderSettings(target, onProviderSettingsSaved, { harnesses: providers.map(p => ({ id: p.id, name: p.name, installed: p.installed })), saved: onNamedProviderSettingsSaved });
        },
        openCodeModels: async target => (await import('./opencode-model-settings')).mountOpenCodeModels(target, () => invalidateModels('opencode')),
        harnessPrivacy: async target => (await import('./harness-privacy')).mountHarnessPrivacy(target),
        commitMessage: async target => (await import('./commit-message-settings')).mountCommitMessageSettings(target, {
          providers: () => state.providers,
          fallback: () => ({ provider: state.defaultProvider, model: rememberedModel(state.defaultProvider) }),
          defaultModel: id => rememberedModel(id),
          loadModels,
        }),
      },
      close: closeSettings,
    });
    // Settings settles in once its content has drawn (opacity only).
    const content = host.querySelector<HTMLElement>('.settings-content');
    if (content) settleIn(content, 0);
  }).finally(() => {
    settingsOpening = undefined;
    if (document.activeElement !== host) host.removeAttribute('tabindex');
  });
  await settingsOpening;
}
/** Settings → PandaOS: a fresh chat for the setup agent, named after the setup. autoSend sends the prompt at once;
 * otherwise it waits in the composer so the user can read and edit it first. Rejects leave Settings open. */
function launchPandaOsAgent(options: import('./pandaos-settings').PandaOsLaunch): Promise<void> {
  return takeTurn(request => openPandaOsAgent(options, request));
}
/** Sends a launch's prompt to its new chat, in the background when another thread is open. A failure leaves it as the chat's draft. */
async function sendPandaOsPrompt(task: Session, text: string): Promise<void> {
  if (task.id === state.sessionId) {
    await instruction(task, text);
    // Sent, or left before it went out (see `instruction`): then it goes out below.
    if (task.id === state.sessionId || state.drafts.get(task.id) !== text) return;
    state.drafts.delete(task.id);
  }
  if (deletedSessions.has(task.id)) return;
  // No `attended` flag, so native code runs this turn without host computer tools (tests/origin-scan.test.mjs).
  const target = taskOf(task.id) ?? task, hold = state.queueHolds.get(task.id), at = Date.now();
  // A running thread refuses a send, and that failure would clear its live state: the text waits as its draft.
  if (isRunning(task.id)) { restoreComposerDraft(target, text); return; }
  try { await deliverQueued(target, { id: '', sessionId: task.id, position: 0, text, attachments: [], createdAt: at, updatedAt: at }); }
  catch (error) { setQueueHold(task.id, hold); restoreComposerDraft(target, text); throw error; }
}
async function openPandaOsAgent(options: import('./pandaos-settings').PandaOsLaunch, request: number): Promise<void> {
  if (bootPending) await bootPending.catch(() => undefined);
  const { provider, installGuard, autoSend } = options;
  const model = options.model ?? rememberedModel(provider), title = options.title.trim().slice(0, 200);
  let created = installGuard
    ? await call<Session>('pandaos_create_install_chat', { provider, model, title, ...installGuard })
    : await call<Session>('chat_create', { provider, model, mode: options.mode });
  if (installGuard) rememberPandaOsInstallLock(created.id);
  else if (title) {
    try { await call('update_session', { attended: true, sessionId: created.id, title }); created = { ...created, title }; }
    catch { /* The chat keeps its default name; the setup still starts. */ }
  }
  state.projects = await call<Project[]>('list_projects');
  upsertSession(created);
  if (!autoSend) state.drafts.set(created.id, options.prompt);
  // Once, whether the chat opens now, later or never. Opening now selects it first.
  let unsent = autoSend;
  const sendOnce = async () => {
    if (!unsent) return;
    unsent = false;
    await sendPandaOsPrompt(taskOf(created.id) ?? created, options.prompt);
  };
  const opened = await openOrHold(request, async () => {
    if (state.projectFilter) setProjectFilter('');
    state.query = '';
    await selectSession(created.id, false, undefined, 'pick');
    const task = state.sessions.find(item => item.id === created.id) ?? created;
    await sendOnce();
    if (request === overlayOpenRequest) closeSettings();
    const prompt = document.querySelector<HTMLTextAreaElement>('#prompt');
    if (autoSend) { if (request === overlayOpenRequest) prompt?.focus({ preventScroll: true }); return; }
    if (prompt && prompt.dataset.sessionId === task.id) { prompt.value = options.prompt; resizePrompt(); prompt.focus(); prompt.setSelectionRange(0, 0); }
  });
  if (!opened) { renderNavigation(); await sendOnce(); }
}
/** Dictation's setup opens Settings → Voice on its missing step (where audio goes, or a model to download), not the top of the page. */
async function showVoiceSettings(): Promise<void> {
  const opening = showSettings('voice');
  // Settings hides the workspace (and the mic that was focused) before its module has loaded and drawn: hold focus on
  // the Settings region meanwhile, so it never falls to the page body on the way to the missing step.
  const page = $('#settings-page');
  const held = !page.hidden && !page.contains(document.activeElement);
  if (held) { page.tabIndex = -1; page.focus({ preventScroll: true }); }
  try {
    await opening;
    // The Voice page is mounted once Settings has opened (voice-settings.ts arrived with it): land on the missing step.
    const host = document.querySelector<HTMLElement>('#settings-page:not([hidden]) #voice-settings');
    if (host) (await import('./voice-settings')).focusVoiceSetup(host);
  } finally { if (held && document.activeElement !== page) page.removeAttribute('tabindex'); }
}
/** The crash notice's Crash settings: Settings → General, scrolled to Crash recovery with its switch focused. */
async function showCrashSettings(): Promise<void> {
  await showSettings('general');
  const group = document.querySelector<HTMLElement>('#settings-page:not([hidden]) #crash-restart-settings');
  group?.scrollIntoView({ block: 'nearest' });
  group?.querySelector<HTMLElement>('#crash-restart-enabled')?.focus({ preventScroll: true });
}
function coverWorkspace(covered: boolean): void {
  for (const pane of document.querySelectorAll<HTMLElement>('.workspace>:is(.sidebar,.main-pane,.inspector)')) pane.inert = covered || pane.dataset.leaving !== undefined;
}
function closeSettings(): void {
  settingsView?.dispose(); settingsView = undefined;
  // Embedded settings can change the next Claude launch without a configuration event.
  resetPrewarm();
  // Shortcut mode and local models change without a configuration event; dictation re-reads them on the way out.
  void voiceDictation.refreshPreferences();
  run(refreshCloudTargets());
  const host = $('#settings-page');
  host.hidden = true; host.replaceChildren(); host.removeAttribute('tabindex');
  $('.workspace').classList.remove('settings-open');
  coverWorkspace(false);
  // The thread underneath settles back in (opacity only), instead of a hard cut.
  settleIn($('#transcript'), 0);
  (settingsReturnFocus?.isConnected ? settingsReturnFocus : $('#prompt'))?.focus({ preventScroll: true });
  settingsReturnFocus = null;
}
/** Light and dark belong to PandaCode's palette; switching leaves a VS Code theme. */
function toggleTheme(): void {
  const vsix = palette.vsix;
  const next = currentTheme() === 'dark' ? 'light' : 'dark';
  if (vsix) palette.setVsix(null);
  setTheme(next); renderThemeToggle();
  if (vsix) notify(`${vsix.name} turned off · PandaCode ${next}`);
  if (settingsView) { closeSettings(); void showSettings('appearance'); }
}
let colorsSettingsCleanup: (() => void) | undefined;
async function showColorsSettings(): Promise<void> {
  const dialog = modal('Colors', '<div id="colors-settings-content"><div class="dialog-loading">Loading themes…</div></div><div class="dialog-footer"><button class="secondary-button" data-action="settings">Back to settings</button><button class="primary-button" data-action="close-dialog">Done</button></div>', 'colors-dialog');
  const host = dialog.querySelector<HTMLElement>('#colors-settings-content')!;
  const { mountThemeSettings } = await import('./theme-settings');
  if (!dialog.open || !host.isConnected) return;
  colorsSettingsCleanup?.();
  colorsSettingsCleanup = mountThemeSettings(host, { call, notify, chooseVsix: () => import('./bridge').then(bridge => bridge.chooseVsix()) });
  dialog.addEventListener('close', () => { colorsSettingsCleanup?.(); colorsSettingsCleanup = undefined; }, { once: true });
}
async function showWallpaperSettings(): Promise<void> {
  const dialog = modal('Wallpapers', '<div id="wallpaper-settings-content"><div class="dialog-loading">Loading scenes…</div></div><div class="dialog-footer"><button class="secondary-button" data-action="settings">Back to settings</button><button class="primary-button" data-action="close-dialog">Done</button></div>', 'wallpaper-settings-dialog');
  const host = dialog.querySelector<HTMLElement>('#wallpaper-settings-content')!;
  const { mountWallpaperSettings } = await import('./wallpaper-settings');
  if (!dialog.open || !host.isConnected) return;
  wallpaperSettingsCleanup = mountWallpaperSettings(host, wallpapers);
}
async function showProviderConnections(): Promise<void> {
  const dialog = modal('Provider connections', '<div id="provider-connections-content"><p class="dialog-loading">Loading connections…</p></div><div class="dialog-footer"><button class="secondary-button" data-action="settings">Back to settings</button><button class="primary-button" data-action="close-dialog">Done</button></div>', 'provider-connections-dialog');
  const host = dialog.querySelector<HTMLElement>('#provider-connections-content')!;
  const [{ mountProviderSettings }, providers] = await Promise.all([import('./provider-settings'), Promise.resolve(knownProviders()).catch(() => state.providers)]);
  if (!dialog.open || !host.isConnected) return;
  providerSettingsCleanup = mountProviderSettings(host, onProviderSettingsSaved, { harnesses: providers.map(p => ({ id: p.id, name: p.name, installed: p.installed })), saved: onNamedProviderSettingsSaved });
}
async function onProviderSettingsSaved(): Promise<void> {
  resetPrewarm();
  modelCatalogs.clear();
  await discoverSettingsProviders();
  renderComposer();
}
function onNamedProviderSettingsSaved(snapshot: import('./connections').ConnectionSnapshot): void {
  resetPrewarm();
  onNamedConnections(snapshot);
}
function invalidateModels(id: ProviderId): void {
  modelCatalogs.delete(id);
  const entry = provider(id); if (entry) entry.models = [];
  window.dispatchEvent(new CustomEvent(TEAM_MODELS_EVENT, { detail: id }));
}
async function showOpenCodeModels(): Promise<void> {
  const dialog = modal('OpenCode models', '<div id="opencode-model-settings"></div><div class="dialog-footer"><button class="secondary-button" data-action="settings">Back to settings</button><button class="primary-button" data-action="close-dialog">Done</button></div>', 'opencode-model-dialog');
  const host = dialog.querySelector<HTMLElement>('#opencode-model-settings')!;
  const {mountOpenCodeModels} = await import('./opencode-model-settings');
  if (!dialog.open || !host.isConnected) return;
  openCodeModelsCleanup = mountOpenCodeModels(host, () => invalidateModels('opencode'));
}
async function showMoodboards(): Promise<void> {
  const p = project(); if (!p) { notify('Open a project to create a moodboard.'); return; }
  const task = session();
  const dialog = modal('Moodboards', '<div id="moodboards-content"><p class="dialog-loading">Loading moodboards…</p></div>', 'moodboards-dialog');
  const host = dialog.querySelector<HTMLElement>('#moodboards-content')!;
  const { mountMoodboards } = await import('./moodboards');
  if (!host.isConnected || !dialog.open) return;
  moodboardsCleanup = mountMoodboards(host, { projectId: p.id, onAttach: board => {
    if (!task || task.id !== state.sessionId || task.projectId !== board.projectId || isRunning() || task.archived || taskStage(task) === 'completed') { notify('Open an idle task in this project to attach a moodboard.'); return; }
    const items = state.moodboardAttachments.get(task.id) ?? [];
    if (items.some(item => item.id === board.id)) { notify('Moodboard already attached.'); return; }
    if (items.length >= 8) { notify('Attach up to eight moodboards per message.'); return; }
    state.moodboardAttachments.set(task.id, [...items, { id: board.id, projectId: board.projectId, name: board.name }]);
    closeModal(); renderComposer(); promptField()?.focus();
  } });
}
async function showAgentIntegrations(context: { projectId: string; sessionId?: string }): Promise<void> {
  const dialog = modal('Tools & integrations', '<div class="dialog-loading">Loading integrations…</div>', 'integrations-dialog');
  const loadingView = dialog.firstElementChild;
  const { showIntegrations } = await import('./integrations');
  if (!dialog.open || dialog.firstElementChild !== loadingView) return;
  await showIntegrations(dialog, context);
}
async function openJevSettings(): Promise<void> {
  const dialog = modal('Jev add-on', '<div class="dialog-loading">Loading Jev settings…</div>', 'jev-dialog');
  const loading = dialog.firstElementChild;
  const { showJevSettings } = await import('./jev');
  if (dialog.open && dialog.firstElementChild === loading) await showJevSettings(dialog);
}
async function openJevAssist(kind: import('./jev-assist').AssistKind = 'review', sessionId = state.sessionId, changes?: TurnChanges): Promise<void> {
  if (!sessionId || isPendingDraft(sessionId)) return;
  const ownerId = state.sessionId;
  const dialog = modal('Jev assistance', '<div class="dialog-loading">Preparing Jev assistance…</div>', 'jev-dialog');
  const loading = dialog.firstElementChild;
  const { showJevAssist } = await import('./jev-assist');
  if (!dialog.open || dialog.firstElementChild !== loading) return;
  await showJevAssist(dialog, { sessionId, kind, changeId: changes?.id,
    settings: () => run(openJevSettings()),
    openDiff: (changeId, path) => {
      // Resolve only a snapshot belonging to this report's task. The native
      // viewer independently validates task, snapshot and path on every read.
      const saved = changes?.id === changeId ? changes : [...document.querySelectorAll<HTMLElement>('.turn-changes')]
        .map(card => changeRequest(card)).find(item => item?.sessionId === sessionId && item.changes.id === changeId)?.changes;
      if (saved) run(openSavedDiff(sessionId, saved, path));
      else run((async () => {
        const view = dialog.firstElementChild;
        const summary = await call<TurnChanges>('turn_change_summary', { sessionId, changeId });
        if (dialog.open && dialog.firstElementChild === view) await openSavedDiff(sessionId, summary, path);
      })());
    },
    attach: text => {
      const current = session();
      if (!current || current.id !== ownerId || isRunning() || current.archived || taskStage(current) === 'completed') { notify('Open this task while it is idle to add the report.'); return; }
      const prompt = promptField(); if (!prompt) return;
      prompt.value = [prompt.value.trim(), text].filter(Boolean).join('\n\n');
      state.drafts.set(ownerId, prompt.value); closeModal(); resizePrompt(); prompt.focus();
    },
  });
}
async function openJevTests(url?: string, anchor?: HTMLElement): Promise<void> {
  const task = session();
  if (!task || isPendingDraft(task.id)) { notify('Open a task to save browser test results.'); return; }
  const context = { sessionId: task.id, url,
    settings: () => run(openJevSettings()),
    watch: (runId: string) => run((async () => {
      if (state.sessionId !== task.id) return;
      inspectorSuppressed = false; state.inspector = chooseInspector(true); state.inspectorTab = 'browser'; renderInspector();
      await browserLifecycle;
      if (state.sessionId === task.id) await browserPanel?.watchJev(runId);
    })()),
    attach: (text: string) => {
      const current = session();
      if (!current || current.id !== task.id || isRunning() || current.archived || taskStage(current) === 'completed') { notify('Open this task while it is idle to add its test report.'); return; }
      const prompt = promptField();
      if (!prompt) return;
      prompt.value = [prompt.value.trim(), text].filter(Boolean).join('\n\n');
      state.drafts.set(task.id, prompt.value); closeModal(); resizePrompt(); prompt.focus();
    },
  };
  if (anchor) {
    if (jevTestCleanup) { jevTestCleanup(); return; }
    closeMenus();
    const ticket = ++jevTestRequest;
    const { showJevTestPopover } = await import('./jev');
    if (ticket !== jevTestRequest || !anchor.isConnected || state.sessionId !== task.id) return;
    jevTestCleanup = showJevTestPopover(anchor, { ...context, onClose: () => { jevTestCleanup = undefined; } });
    return;
  }
  const dialog = modal('Browser tests', '<div class="dialog-loading">Loading browser tests…</div>', 'jev-dialog');
  const loading = dialog.firstElementChild;
  const { showJevTests } = await import('./jev');
  if (!dialog.open || dialog.firstElementChild !== loading) return;
  await showJevTests(dialog, context);
}
async function showConversationImport(): Promise<void> {
  const dialog = modal('Import conversations', '<div id="conversation-import-host"><p role="status">Loading…</p></div>', 'conversation-import-dialog');
  const host = dialog.querySelector<HTMLElement>('#conversation-import-host')!;
  try {
    const { mountConversationImport } = await import('./conversation-import');
    if (!dialog.open || !host.isConnected) return;
    const installed = (await knownProviders()).filter(p => p.installed).map(p => p.id);
    if (!dialog.open || !host.isConnected) return;
    conversationImportCleanup = mountConversationImport(host, {
      call: callForDialogOpen,
      installed,
      defaultModel: provider => rememberedModel(provider),
      openTask: id => { closeModal(); run(selectSession(id, true)); },
      onImported: result => run(settleOpen(dialogOpens.get(result) ?? 0, async () => {
        // New folders become projects; reload both lists, then open the first import.
        state.projects = await call<Project[]>('list_projects');
        await reloadSessions();
        const count = result.imported.length;
        if (count) notify(`Imported ${count} ${count === 1 ? 'conversation' : 'conversations'}`);
        const request = dialogOpens.get(result), first = result.imported[0];
        if (request === undefined || !first || result.failed.length) { renderNavigation(); return; }
        if (request === overlayOpenRequest) closeModal();
        if (!await openOrHold(request, () => selectSession(first.id, true, undefined, 'pick'))) renderNavigation();
      })),
    });
  } catch {
    if (dialog.open && host.isConnected) host.innerHTML = '<p role="alert">Unable to open the importer. Close this window and try again.</p>';
  }
}
/** What the Bots window and a bot's page share: native calls, live turns and approvals. */
function botsOptions(providers: Provider[]): import('./bots').BotsOptions {
  return {
    call, providers, notify, notifyError, loadModels,
    defaultModel: provider => rememberedModel(provider),
    running: id => isRunning(id),
    openTask: id => run(takeTurn(async request => {
      closeModal();
      await reloadSessions();
      await openOrHold(request, () => selectSession(id, true, undefined, 'pick'));
    })),
    openChat: id => run((async () => { closeModal(); await openBot(id); })()),
  };
}
async function showBots(open: { botId?: string; startNew?: boolean } = {}): Promise<void> {
  const dialog = modal(open.startNew ? 'New bot' : 'Bots', '<div id="bots-host"><p role="status">Loading bots…</p></div>', 'bots-dialog');
  const host = dialog.querySelector<HTMLElement>('#bots-host')!;
  try {
    const [{ mountBots }, providers] = await Promise.all([
      import('./bots'),
      (providersKnown ? Promise.resolve(state.providers) : providersReady),
    ]);
    if (!dialog.open || !host.isConnected) return;
    botsView = mountBots(host, { ...botsOptions(providers), initialBot: open.botId, startNew: open.startNew });
  } catch {
    if (dialog.open && host.isConnected) host.innerHTML = '<p role="alert">Unable to open bots. Close this window and try again.</p>';
  }
}
/** One bot's settings as a modal: profile, conversations, memory, schedules, channels, rules and activity. */
async function showBotSettings(botId: string, tab?: import('./bots').Section): Promise<void> {
  const name = sidebarBots.find(bot => bot.id === botId)?.name;
  const dialog = modal(name ? `${name} settings` : 'Bot settings', '<div id="bots-host"><p role="status">Loading…</p></div>', 'bot-settings-dialog');
  const host = dialog.querySelector<HTMLElement>('#bots-host')!;
  try {
    const [{ mountBots }, providers] = await Promise.all([import('./bots'), (providersKnown ? Promise.resolve(state.providers) : providersReady)]);
    if (!dialog.open || !host.isConnected) return;
    botsView = mountBots(host, { ...botsOptions(providers), layout: 'settings', initialBot: botId, initialTab: tab, onDeleted: () => run((async () => { closeModal(); await reloadBotProjects(); await reloadSessions(); if (!session()) clearOpenSession(); render(); })()) });
  } catch {
    if (dialog.open && host.isConnected) host.innerHTML = '<p role="alert">Unable to open bot settings. Close this window and try again.</p>';
  }
}
/** Bots shown in the sidebar. Their workspaces stay out of the project tree, and their
 * conversations deliver queued messages natively, so the window never sends them twice. */
let sidebarBots: import('./bots').Bot[] = [];
let sidebarChannels: SharedChannelSummary[] = [];
/** Kept channel drafts have been checked against a loaded channel list this launch. */
let channelDraftsChecked = false;
let botProjects = new Set<string>();
let botProjectsLoad: Promise<void> | undefined;
const botSwitches = new Map<string, BotActivity[]>();
const botMessages = new Map<string, BotMessageMarker[]>();
const botFailovers = new Map<string, FailoverAsk>();
const botFailoverErrors = new Map<string, string>();
/** The failover error each thread last announced (renderBotFailover). */
const announcedFailoverErrors = new Map<string, string>();
const botThreadMetaLoaded = new Set<string>();
const botThreadMetaRequests = new Map<string, number>();
function ensureBotProjects(): Promise<void> { return botProjectsLoad ??= reloadBotProjects(false); }
async function reloadBotProjects(withProjects = true): Promise<void> {
  const [nextBots, nextChannels] = await Promise.all([
    call<import('./bots').Bot[]>('bots_list').catch(() => sidebarBots),
    call<SharedChannelSummary[]>('bot_shared_channels').then(channels => {
      // Kept composer text of channels deleted since; only from a list that loaded (a failure keeps the old one).
      if (!channelDraftsChecked && Array.isArray(channels)) { channelDraftsChecked = true; dropRemovedChannelDrafts(state.drafts, channels.map(channel => channel.id)); }
      return channels;
    }).catch(() => sidebarChannels),
    loadBotThread().catch(() => undefined),
  ]);
  sidebarBots = nextBots;
  sidebarChannels = nextChannels;
  botsLoaded = true;
  botProjects = new Set(sidebarBots.map(bot => bot.projectId));
  taskBots = new Map(Object.entries(await call<Record<string, string>>('bot_task_links').catch(() => Object.fromEntries(taskBots))));
  // An earlier build could leave the filter on a bot's workspace; send it back to All projects.
  if (botProjects.has(state.projectFilter)) setProjectFilter('');
  // A new bot brings a workspace project; a renamed bot renames it.
  if (withProjects) state.projects = await call<Project[]>('list_projects');
  renderNavigation(); renderHeader();
}
/* A project task can start with a bot (#114): its first message carries the bot's brief and
 * skills, and it uses the bot's harness and model. The task keeps its own project and checkout. */
let taskBots = new Map<string, string>();
const NO_BOT = 'none';
function botTaskControl(task: Session, fresh: boolean): string {
  const bot = sidebarBots.find(item => item.id === taskBots.get(task.id));
  if (!fresh) return bot ? `<span class="composer-computer composer-computer-fixed" role="img" tabindex="0" aria-label="Bot: ${escape(bot.name)} (fixed for this task)" data-tip="With ${escape(bot.name)}">${icon('bot')}<span class="sr-only">with ${escape(bot.name)}</span></span>` : '';
  if (!sidebarBots.length || botProjects.has(task.projectId) || chatTask(task) || task.remoteDevice || task.cloud || remoteChoice !== LOCAL) return '';
  const name = bot?.name ?? 'No bot';
  return `<button type="button" id="composer-bot" class="composer-computer" data-action="bot-task-menu" aria-label="Bot: ${escape(name)}" aria-haspopup="dialog" aria-expanded="false" data-tip="${escape(name)}: start this task with a bot">${icon('bot')}<span class="sr-only">${escape(name)}</span>${icon('down')}</button>`;
}
async function showBotTaskMenu(anchor: HTMLElement): Promise<void> {
  const task = session(); if (!task || isPendingDraft(task.id)) return;
  const chosen = taskBots.get(task.id) ?? NO_BOT;
  const items = [{ id: NO_BOT, label: 'No bot', icon: 'close', selected: chosen === NO_BOT }, ...sidebarBots.map(bot => ({ id: bot.id, label: bot.name, description: bot.role, icon: 'bot', selected: bot.id === chosen }))];
  await showChoices(anchor, { title: 'Bot', width: 280, items, onSelect: id => { closeChoiceMenu(); run(assignTaskBot(task, id === NO_BOT ? null : id)); } });
}
async function assignTaskBot(task: Session, botId: string | null): Promise<void> {
  if (!newTaskView() || state.sessionId !== task.id || isPendingDraft(task.id)) throw new Error('Choose a bot before the task\'s first message.');
  if (configuringSession(task.id)) return;
  configuringSessions.add(task.id);
  try {
    const bot = await call<import('./bots').Bot | null>('bot_assign_task', { sessionId: task.id, botId });
    if (bot) {
      taskBots.set(task.id, bot.id);
      // The bot's harness and model become the task's defaults; the picker can still change them.
      if (bot.provider !== task.provider || bot.model !== task.model) upsertSession(await call<Session>('configure_session', { sessionId: task.id, provider: bot.provider, model: bot.model }));
    } else taskBots.delete(task.id);
  } finally { configuringSessions.delete(task.id); }
  if (state.sessionId === task.id) render();
}
/** The bot's brief for a task's next message, once per brief version; empty without a bot. */
async function botTaskBrief(task: Session): Promise<string> {
  return taskBots.has(task.id) ? await call<string | null>('bot_task_brief', { sessionId: task.id }) ?? '' : '';
}
const userProjects = (): Project[] => state.projects.filter(project => !botProjects.has(project.id) && !isChatProject(project));
/** Whether a task runs as a projectless chat. */
const chatTask = (task: Session | undefined): boolean => Boolean(task && isChatProject(projectOf(task.projectId)));
const designModeAvailable = (task: Session): boolean => !task.remoteDevice && !task.cloud && !chatTask(task);
/* PandaCode Connect. A new task can start on another computer: the context bar offers the
 * signed-in account's targets; the started task is an ordinary session with `remoteDevice`. */
const remoteHost: RemoteHost = {
  call, listen: (name, callback) => subscribe(name as 'remote://status', callback), notify, notifyError, openUrl: url => openExternalUrl(url),
  runOn: (deviceId, name) => run(runOnComputer(deviceId, name)), connectPandaOs: trigger => run(openPandaOsConnect(trigger)),
};
/** Connect to PandaOS's Done step ("Choose … under Run on"): leaves Settings and makes `deviceId` the Run on choice. */
async function runOnComputer(deviceId: string, name: string): Promise<void> {
  if (settingsView) closeSettings();
  remoteChoice = deviceId; remoteChoiceName = name;
  await refreshRemoteTargets(remoteSignedIn);
  renderHeader();
  const task = session();
  if (task && remoteComposerKey(task) !== renderedRemoteKey) renderComposer();
  announce(`New tasks run on ${name}`);
}
/** The Connect to PandaOS dialog from outside the PandaOS page: the Run on menu and Remote access when signed out of a PandaOS relay. */
async function openPandaOsConnect(trigger?: HTMLElement | null): Promise<void> {
  const [{ openRelayDialog }, status] = await Promise.all([import('./pandaos-connect-relay'), call<RemoteStatus>('remote_status').catch(() => undefined)]);
  const host = { ...remoteHost, openSection: (section: 'remote') => run(showSettings(section)) };
  openRelayDialog(host, { status: () => status, servers: () => [], trigger: () => (trigger?.isConnected ? trigger : null) });
}
type RemoteAccountDevice = Omit<RemoteTarget, 'deviceId'> & { id: string; current: boolean; host: boolean };
let remoteTargets: RemoteTarget[] = [], remoteChoice = LOCAL, remoteSignedIn = false, remoteConnected = false, remotePresenceReady = false;
/** The chosen computer's last known name, for when it leaves the list (signed out or revoked). */
let remoteChoiceName: string | undefined;
/** What the composer was last drawn with, so presence updates redraw it only when this changes. */
let renderedRemoteKey = '';
let pairingPrompt: (() => void) | undefined, pairingLoading = false;
const remoteChecks = new Set<string>(), remoteStartCancels = new Set<string>(), remoteRetries = new Set<string>(), remoteRetryErrors = new Map<string, string>();
function remoteDeviceId(s: Session): string | undefined {
  return s.remoteDevice?.id ?? (!s.cloud && newTaskView() && remoteChoice !== LOCAL && !cloudProvider(remoteChoice) ? remoteChoice : undefined);
}
function remoteTargetFor(s: Session): RemoteTarget | undefined {
  const id = remoteDeviceId(s); if (!id) return undefined;
  const target = remoteTargets.find(item => item.deviceId === id);
  if (target) return target;
  return s.remoteDevice && remotePresenceReady ? { deviceId: id, name: s.remoteDevice.name, platform: '', online: false, lastSeen: null } : undefined;
}
function remoteOffline(s: Session): boolean {
  const id = remoteDeviceId(s); if (!id || !remotePresenceReady) return false;
  const target = remoteTargetFor(s);
  return !target || !target.online || (remoteSignedIn && !remoteConnected);
}
/** A New task's chosen computer that is no longer in the account's list, or undefined. */
function remoteMissing(s: Session): string | undefined {
  if (s.remoteDevice || s.cloud || !newTaskView() || remoteChoice === LOCAL || cloudProvider(remoteChoice) || !remotePresenceReady) return undefined;
  return remoteTargets.some(item => item.deviceId === remoteChoice) ? undefined : remoteChoiceName ?? 'That computer';
}
function remoteMissingNote(s: Session): string {
  const name = remoteMissing(s);
  return name ? `<div class="composer-inline-note remote-missing-note"><span>${escape(name)} is no longer paired.</span><button type="button" class="remote-note-action" data-action="remote-choose-computer">Choose another</button></div>` : '';
}
function remoteComposerKey(s: Session): string {
  const target = remoteTargetFor(s);
  return JSON.stringify([s.id, remoteOffline(s), target?.deviceId ?? null, remoteMissing(s) ?? null]);
}
/** The status line of a task whose computer is out of reach. Drawn silently; its text is announced from the composer's live region. */
function syncRemoteConnection(): void {
  const region = document.querySelector<HTMLElement>('#stream-region'), s = session(), old = region?.querySelector<HTMLElement>(':scope > .remote-connection');
  if (!region || !s?.remoteDevice || !remoteOffline(s)) { old?.remove(); return; }
  const target = remoteTargetFor(s)!, retrying = remoteRetries.has(target.deviceId), failure = remoteRetryErrors.get(target.deviceId);
  const text = retrying ? `Reconnecting to ${target.name}…` : failure ? `Couldn’t reconnect to ${target.name}: ${failure}` : remoteSignedIn && !remoteConnected ? `Reconnecting to ${target.name}…` : `${target.name} is offline · ${lastSeenText(target)}`;
  const markup = `<div class="remote-connection"><span>${escape(text)}</span><button type="button" class="secondary-button" data-action="remote-retry" aria-label="${retrying ? 'Reconnecting…' : 'Retry connection'}" ${retrying ? 'disabled' : ''}>${icon('refresh')}${retrying ? 'Reconnecting…' : 'Retry'}</button></div>`;
  if (old?.outerHTML === markup) return;
  if (old?.querySelector('span')?.textContent !== text) announce(text);
  if (old) old.outerHTML = markup; else region.insertAdjacentHTML('beforeend', markup);
}
async function refreshRemoteTargets(signedIn: boolean): Promise<void> {
  remoteSignedIn = signedIn;
  if (signedIn) {
    const devices = await call<RemoteAccountDevice[]>('remote_devices').catch(() => undefined);
    if (devices) remoteTargets = devices.filter(device => !device.current && device.host).map(({ id: deviceId, name, platform, online, lastSeen }) => ({ deviceId, name, platform, online, lastSeen }));
  } else remoteTargets = [];
  remotePresenceReady = true;
  const chosen = remoteTargets.find(item => item.deviceId === remoteChoice);
  if (chosen) remoteChoiceName = chosen.name;
  for (const target of remoteTargets) if (target.online) remoteRetryErrors.delete(target.deviceId);
  syncPairingPrompt(signedIn);
  // The chip and status update in place; the prompt is redrawn only when what it offers changes,
  // so presence never closes an open @ menu, a picker or an IME composition.
  renderHeader();
  const s = session(); if (!s) return;
  if (remoteComposerKey(s) !== renderedRemoteKey) renderComposer(); else syncRemoteConnection();
}
/** Devices asking this computer for access (src/remote-pairing-prompt.ts), while signed in to Connect. */
function syncPairingPrompt(signedIn: boolean): void {
  if (!signedIn) { pairingPrompt?.(); pairingPrompt = undefined; return; }
  if (pairingPrompt || pairingLoading) return;
  pairingLoading = true;
  import('./remote-pairing-prompt').then(module => { if (remoteSignedIn && !pairingPrompt) pairingPrompt = module.mountPairingPrompt(remoteHost); })
    .catch(error => console.warn('Could not load the pairing prompt', error))
    .finally(() => { pairingLoading = false; });
}
/** Retry: reconnects to the relay now (`remote_reconnect`), then resubscribes, with any failure shown inline. */
async function retryRemoteConnection(): Promise<void> {
  const s = session(), id = s && remoteDeviceId(s); if (!s || !id || remoteRetries.has(id)) return;
  remoteRetries.add(id); remoteRetryErrors.delete(id); clearComposerNote(s); renderComposer();
  try {
    await call('remote_reconnect');
    await call('remote_resubscribe');
    await refreshRemoteTargets(remoteSignedIn);
  } catch (error) {
    const reason = errorText(error);
    remoteRetryErrors.set(id, reason);
    // A running mirror says so in its status line; a New task above its prompt.
    if (!s.remoteDevice) showComposerNote(s, `Couldn’t reconnect to ${remoteTargetFor(s)?.name ?? remoteMissing(s) ?? 'the other computer'}: ${reason}`);
  } finally { remoteRetries.delete(id); if (s.id === state.sessionId) renderComposer(); }
}
async function stopRemoteStart(s: Session, starting: NonNullable<ReturnType<typeof remoteStart>>): Promise<void> {
  if (remoteStartCancels.has(s.id)) return;
  const current = state.streams.get(s.id), previousStatus = current?.status, previousEnding = runEndings.get(s.id);
  starting.cancelling = true; remoteStartCancels.add(s.id); runEndings.set(s.id, 'stopped');
  if (current) { current.status = 'Stopping…'; current.revision++; }
  renderStream(); renderComposer();
  try {
    const reply = await call<{ cancelled: boolean; pending?: boolean }>('remote_cancel_start', { sessionId: starting.mirrorId ?? s.id });
    if (reply.cancelled) {
      // The draft comes back to the composer; no run ended, so nothing may report one.
      if (previousEnding) runEndings.set(s.id, previousEnding); else runEndings.delete(s.id);
      cancelledRemoteStart(s.id);
      return;
    }
    // The host has not answered yet: Stopping… stays until the start fails or attaches (sendRemote then stops it).
    if (reply.pending) return;
    // Too late to cancel: the host made the task, so it is stopped like any run.
    starting.cancelling = false; remoteStartCancels.delete(s.id); remoteStartAttached(starting.mirrorId ?? s.id);
    if (current) { current.status = 'Stopping agent'; current.revision++; clearAgentInputs(current); }
    renderStream(); renderComposer();
    await call('stop_session', { attended: true, sessionId: starting.mirrorId ?? s.id });
  } catch (error) {
    starting.cancelling = false; remoteStartCancels.delete(s.id);
    if (previousEnding) runEndings.set(s.id, previousEnding); else runEndings.delete(s.id);
    if (current) { current.status = previousStatus ?? ''; current.revision++; }
    renderStream(); renderComposer(); throw error;
  }
}
async function stopTask(s: Session): Promise<void> {
  const starting = remoteStart(s.id);
  if (starting && starting.stage !== 'error') return stopRemoteStart(s, starting);
  runEndings.set(s.id, 'stopped');
  const current = state.streams.get(s.id);
  if (current) { current.status = 'Stopping agent'; current.revision++; clearAgentInputs(current); renderStream(); btwPanel.event(s.id, 'status'); }
  const team = teams.get(s.id) && !s.remoteDevice;
  await call(team ? 'architect_control' : 'stop_session', { attended: true, sessionId: s.id, ...(team ? { action: 'stop' } : {}) });
}
/* Cloud agents (docs/cloud-agents.md): connected cloud providers are "Run on" targets too,
 * whether or not Connect is signed in. A cloud task is an ordinary session with `cloud`. */
let cloudTargets: CloudTarget[] = [];
async function refreshCloudTargets(): Promise<void> {
  cloudTargets = await call<CloudTarget[]>('cloud_agent_targets').catch(() => cloudTargets);
  const chosen = cloudProvider(remoteChoice);
  if (chosen && !cloudTargets.some(target => target.ready && target.provider === chosen)) remoteChoice = LOCAL;
  colabInUse ||= cloudTargets.some(target => target.ready && target.provider === 'colab');
  renderHeader();
}
/** Redraws the strip in place, so progress never re-renders the prompt someone is typing in. */
function syncCloudStrip(): void {
  const s = session(), old = document.querySelector<HTMLElement>('#composer-area .cloud-strip'), composer = document.querySelector('#composer');
  if (!s || !composer || old?.querySelector('[aria-expanded="true"]')) return;
  const markup = cloudStrip(s);
  if (old) { if (old.outerHTML !== markup) { if (markup) old.outerHTML = markup; else old.remove(); } }
  else if (markup) composer.insertAdjacentHTML('beforebegin', markup);
}
function onCloudProgress(event: { sessionId: string; stage: CloudStage; detail?: string | null }): void {
  const task = taskOf(event.sessionId);
  // A task that just turned into a cloud task may not be listed as one yet.
  if (!task?.cloud) { run(reloadSessions()); return; }
  task.cloud = { ...task.cloud, stage: event.stage, detail: event.detail ?? null };
  if (task.id === state.sessionId) { syncCloudStrip(); renderHeader(); }
  renderNavigation();
}
async function initCloudAgents(): Promise<void> {
  // bridge.ts has no typed overload for this event yet.
  await (subscribe as unknown as (name: string, callback: typeof onCloudProgress) => Promise<() => void>)('cloud-agent://progress', onCloudProgress);
  await refreshCloudTargets();
}
async function showCloudMenu(anchor: HTMLElement): Promise<void> {
  const s = session(); if (!s?.cloud) return;
  await showChoices(anchor, { title: 'Cloud machine', width: 240, items: cloudActionItems(s), onSelect: async id => {
    closeChoiceMenu();
    if (id === 'delete' && !await confirmDeleteMachine(s)) return;
    try { await call('cloud_agent_action', { sessionId: s.id, action: id }); }
    catch (error) { notifyError(errorText(error)); return; }
    if (id === 'open') openInspectorTab('vm');
    else if (id === 'delete') notify('Deleted the cloud machine. Your next message creates a new one.');
  } });
}
function confirmDeleteMachine(s: Session): Promise<boolean> {
  const dialog = modal('Delete cloud machine?', deleteMachineDialog(s));
  const form = dialog.querySelector<HTMLFormElement>('#cloud-delete-form')!;
  return new Promise(resolve => {
    dialog.addEventListener('close', () => resolve(false), { once: true });
    form.addEventListener('submit', event => { event.preventDefault(); event.stopPropagation(); resolve(true); closeModal(); }, { once: true });
  });
}
/** A New task sent with a cloud provider chosen: the same message content as a Connect start, on a cloud machine. */
async function sendCloud(s: Session, target: CloudTarget, draft: string, text: string, promptItems: PromptAttachment[], opening?: number): Promise<void> {
  const filePaths = [...state.attachments];
  const refusal = harnessRefusal(s.provider, provider(s.provider)?.name ?? s.provider);
  if (refusal) throw new Error(refusal);
  if ((state.browserAttachments.get(s.id) ?? []).length || (state.moodboardAttachments.get(s.id) ?? []).length || attachments.imageIds(promptItems).length) throw new Error(`Images and browser captures can’t be sent to a cloud machine yet. Remove them, or run on this computer.`);
  const finishSubmit = voiceDictation.beginSubmit(s.id); if (!finishSubmit) return;
  const request = beginOpen(opening);
  // A cloud start opens a new task and nothing re-renders while it waits, so the emptied field shrinks now.
  clearComposerDraft(s); resizePrompt();
  let accepted = false;
  configuringSessions.add(s.id);
  try {
    const contexts = await Promise.all(filePaths.map(path => fileContext(s, path)));
    const content = text + contexts.join('') + attachments.contextFor(promptItems) + await github.contextFor(s.projectId, s.id, text) + await tokenSaver.contextFor(s.id);
    const started = await call<Session>('cloud_agent_start', {
      // The empty New task draft becomes the cloud task, so no stray draft is left behind.
      sessionId: s.id, projectId: s.projectId, provider: target.provider, prompt: content, harness: s.provider, model: s.model, mode: s.mode, effort: s.reasoningEffort ?? null,
    });
    accepted = true;
    attachments.consume(s.id, promptItems);
    state.attachments = state.attachments.filter(path => !filePaths.includes(path));
    remoteChoice = LOCAL;
    await reloadSessions();
    if (!await openOrHold(request, () => { state.query = ''; return selectSession(started.id, true, undefined, 'pick'); })) renderNavigation();
  } catch (error) {
    if (!accepted) restoreComposerDraft(s, draft);
    throw error;
  } finally { configuringSessions.delete(s.id); finishSubmit(); endOpen(request); }
}
async function initRemote(): Promise<void> {
  let signedIn = false;
  await subscribe('remote://status', (status: RemoteStatus) => { signedIn = status.signedIn; remoteConnected = status.connected; run(refreshRemoteTargets(signedIn)); });
  await subscribe('remote://presence', () => run(refreshRemoteTargets(signedIn)));
  // A start whose reply was lost links later (`resume_start`) and brings the host's worktree note.
  await (subscribe as unknown as (name: string, callback: (note: { sessionId: string; note: string }) => void) => Promise<unknown>)('remote://start-note', ({ sessionId, note }) => {
    const mirror = taskOf(sessionId);
    if (mirror) showComposerNote(mirror, note);
  });
  // A build without the Connect commands, or a signed-out one, simply offers no other computers.
  const status = await call<RemoteStatus>('remote_status').catch(() => undefined);
  if (status) { signedIn = status.signedIn; remoteConnected = status.connected; await refreshRemoteTargets(signedIn); }
}
async function showComputerMenu(anchor: HTMLElement): Promise<void> {
  if (isPendingDraft(state.sessionId)) return;
  await showChoices(anchor, { title: 'Run on', width: 280, items: computerItems(remoteTargets, remoteChoice, cloudTargets), onSelect: id => {
    closeChoiceMenu();
    if (id === SETUP_CHOICE) { run(showSettings('cloud')); return; }
    if (id === CONNECT_SETUP) { run(showSettings('remote')); return; }
    if (id === PANDAOS_CONNECT) { run(openPandaOsConnect(anchor)); return; }
    remoteChoice = id; remoteChoiceName = remoteTargets.find(item => item.deviceId === id)?.name; renderHeader();
    const task = session();
    if (task && remoteComposerKey(task) !== renderedRemoteKey) renderComposer();
    if (cloudProvider(id)) { if (task && newTaskView()) { const refusal = harnessRefusal(task.provider, provider(task.provider)?.name ?? task.provider); if (refusal) notify(refusal); } return; }
    if (task && newTaskView()) run(adaptPickerToComputer(task, id, remoteTargets.find(item => item.deviceId === id)?.name ?? 'That computer'));
  } });
}
/** Resolves true on Continue; Cancel or closing the dialog resolves false. */
function confirmBehind(name: string, check: RemoteRepoCheck): Promise<boolean> {
  const dialog = modal('GitHub is behind this computer', behindDialog(name, check));
  const form = dialog.querySelector<HTMLFormElement>('#remote-behind-form')!;
  return new Promise(resolve => {
    dialog.addEventListener('close', () => resolve(false), { once: true });
    form.addEventListener('submit', event => { event.preventDefault(); event.stopPropagation(); resolve(true); closeModal(); }, { once: true });
  });
}
/** A New task sent with another computer chosen: check GitHub, then start it there with the same settings. */
async function sendRemote(s: Session, target: RemoteTarget, draft: string, text: string, promptItems: PromptAttachment[], opening?: number): Promise<void> {
  const filePaths = [...state.attachments], browserItems = state.browserAttachments.get(s.id) ?? [];
  if ((state.moodboardAttachments.get(s.id) ?? []).length) throw new Error(`Moodboards can’t be sent to ${target.name} yet. Remove them, or run on this computer.`);
  // Images and screenshots are copied to the other computer natively (remote/images.rs).
  const imageIds = [...browserItems.filter(a => a.kind === 'screenshot').map(a => a.id), ...attachments.imageIds(promptItems)];
  if (imageIds.length > MAX_IMAGES) throw new Error(`Attach up to ${MAX_IMAGES} images per message, including browser screenshots.`);
  const finishSubmit = voiceDictation.beginSubmit(s.id); if (!finishSubmit) return;
  clearComposerDraft(s);
  let accepted = false, request: number | undefined;
  configuringSessions.add(s.id); remoteChecks.add(s.id); renderComposer();
  try {
    const check = await call<RemoteRepoCheck>('remote_repo_check', { projectId: s.projectId, attended: true });
    if (!check.repo) throw new Error(`${project() ? projectTitle(project()!) : 'This project'} has no GitHub remote, so it can’t run on another computer.`);
    if (behindText(check) && !await confirmBehind(target.name, check)) return;
    request = beginOpen(opening);
    const contexts = await Promise.all(filePaths.map(path => fileContext(s, path)));
    const content = text + contexts.join('') + browserContextText(browserItems) + attachments.contextFor(promptItems) + await github.contextFor(s.projectId, s.id, text) + await tokenSaver.contextFor(s.id);
    remoteChecks.delete(s.id);
    // Shown at once, like send(): the prompt, and a turn below it that reports the start's
    // stages until the host's events stream in. Saved history gets the host's copy of the
    // prompt after the run (remote/mirror.rs); until then `mirrorPrompts` keeps this one.
    const sentAt = Date.now(), sent: Message = { id: transientId--, sessionId: s.id, role: 'user', content, createdAt: sentAt };
    const before = { status: s.status, taskStage: s.taskStage };
    addMirrorPrompt(s.id, sent, 0);
    const live = stream(s.id); live.lastPromptAt = sentAt; live.startedAt = Math.min(live.startedAt, sentAt); live.status = `Connecting to ${target.name}…`;
    s.status = 'running'; s.taskStage = 'in_progress';
    if (state.sessionId === s.id) {
      // At full opacity, and the thread jumps to it (as a local send does).
      cancelSmoothJump(); cancelFollow(); stickToBottom = true; resumeFollow = true; readerScrolledSinceOpen = false; state.messages = [...state.messages, sent]; render();
      stickTranscript();
    }
    const onStage = (start: RemoteStart) => {
      // Once the agent has said or done something, its own status wins over a late stage.
      if (start.stage === 'error' || remoteStartCancels.has(s.id) || state.streams.get(s.id) !== live || live.text || live.tools.length) return;
      noteStreamEvent(s.id);
      updateStreamStatus(live, startStageText(start)); live.revision++;
      if (state.sessionId === s.id) renderStream();
    };
    // A failure shows in the strip above the composer with Retry, so it is not also a toast.
    const started = await trackRemoteStart(s.id, target, startId => call<{ sessionId: string; note?: string }>('remote_start_task', {
      // The empty New task draft becomes the mirror, so no stray draft is left behind.
      sessionId: s.id, deviceId: target.deviceId, projectId: s.projectId, prompt: content, provider: s.provider, model: s.model, mode: s.mode,
      effort: s.reasoningEffort ?? null, worktree: Boolean(s.worktreePath), branch: s.worktreeBranch || state.git?.branch || check.branch || null, startId, imageIds,
    }), undefined, onStage).catch((error: unknown) => { if (!remoteStartCancels.has(s.id)) console.error(error); return undefined; });
    accepted = Boolean(started);
    if (!started || started.sessionId !== s.id) {
      // The prompt leaves the transcript: back to the composer on failure, to the mirror's own row otherwise.
      dropMirrorPrompt(s.id, sent);
      if (state.streams.get(s.id) === live) setLiveStream(s.id);
      // A sessions reload meanwhile may have replaced the draft's object.
      for (const task of new Set([s, taskOf(s.id)])) if (task) Object.assign(task, before);
      if (state.sessionId === s.id) state.messages = state.messages.filter(message => message !== sent);
      if (!started) {
        if (remoteStartCancels.has(s.id) && runEndings.get(s.id) === 'stopped') runEndings.delete(s.id);
        if (state.sessionId === s.id) render(); else renderNavigation();
        return;
      }
      addMirrorPrompt(started.sessionId, { ...sent, sessionId: started.sessionId }, 0);
      if (!state.streams.has(started.sessionId)) {
        noteStreamEvent(started.sessionId);
        setLiveStream(started.sessionId, live);
      }
    }
    const { sessionId } = started;
    attachments.consume(s.id, promptItems);
    const sentIds = new Set(browserItems.map(item => item.id)), remaining = (state.browserAttachments.get(s.id) ?? []).filter(item => !sentIds.has(item.id));
    if (remaining.length) state.browserAttachments.set(s.id, remaining); else state.browserAttachments.delete(s.id);
    state.attachments = state.attachments.filter(path => !filePaths.includes(path));
    await reloadSessions();
    if (!await openOrHold(request, () => { state.query = ''; return selectSession(sessionId, true, undefined, 'pick'); })) renderNavigation();
    // A busy or dirty checkout on the host gave way to a worktree: say so once, under the prompt.
    const mirror = taskOf(sessionId);
    if (started.note && mirror) showComposerNote(mirror, started.note);
    if (remoteStartCancels.delete(s.id)) {
      // Stop was pressed while the host could not yet say whether the start was cancelled; it attached, so stop it now.
      runEndings.set(sessionId, 'stopped');
      const current = state.streams.get(sessionId);
      if (current) { current.status = 'Stopping agent'; current.revision++; clearAgentInputs(current); }
      if (sessionId === state.sessionId) { renderStream(); renderComposer(); }
      await call('stop_session', { attended: true, sessionId });
    }
  } finally {
    if (!accepted) restoreComposerDraft(s, draft);
    configuringSessions.delete(s.id); remoteStartCancels.delete(s.id);
    if (remoteChecks.delete(s.id) && s.id === state.sessionId) renderComposer();
    finishSubmit();
    if (request !== undefined) endOpen(request);
  }
}
/** The sidebar shows tasks or bots; the bar at its bottom switches between them. */
let sidebarView: SidebarView = storedSidebarView();
let botsQuery = '';
/** Skeleton rows show until the first bots_list answers, so the empty state never flashes. */
let botsLoaded = false;
let hiddenBotsOpen = (() => { try { return localStorage.getItem('pandacode.botsHiddenOpen') === 'true'; } catch { return false; } })();
let botsListPendingRender = false;
/** Bot workspaces whose run finished while another thread was open; cleared when the bot opens. */
const respondedBots = new Set<string>();
const failedBotProjects = new Set<string>();
function botSignals(bot: import('./bots').Bot, unread: Map<string, number>): BotSignals {
  const tasks = state.sessions.filter(task => task.projectId === bot.projectId), now = Date.now();
  const live = tasks.map(task => state.streams.get(task.id)).filter(item => item !== undefined);
  const limited = tasks.find(task => limitActive(task, now));
  return {
    waiting: live.some(item => item.inputs.size) ? 'question' : live.some(item => item.approvals.size) ? 'approval' : undefined,
    failed: failedBotProjects.has(bot.projectId),
    limited: limited ? { until: limited.limitedUntil ?? null } : undefined,
    working: tasks.some(task => isRunning(task.id)), unread: unread.get(bot.id) ?? 0, responded: respondedBots.has(bot.projectId),
  };
}
function renderBots(): void {
  const bar = document.querySelector<HTMLElement>('#sidebar-bots'), panel = document.querySelector<HTMLElement>('#sidebar-bots-panel');
  if (!bar || !panel) return;
  const current = session(), open = state.view === 'conversation' ? current?.projectId : undefined;
  if (open) respondedBots.delete(open);
  const unread = syncSeen(sidebarBots, open, bot => state.sessions.filter(task => task.projectId === bot.projectId && task.lastResponseAt).map(task => task.lastResponseAt!));
  const markRead = panel.querySelector<HTMLButtonElement>('.bots-mark-read');
  if (markRead) markRead.hidden = unread.size === 0;
  document.querySelector('.sidebar')?.classList.toggle('bots-view', sidebarView === 'bots');
  const barHtml = botsBarHtml(sidebarView, sidebarBots.length, unread.size);
  if (!showsHtml(bar, barHtml)) morph(bar, barHtml);
  // The head (and its search field) is built once, so typing never loses focus.
  if (!panel.firstElementChild) {
    panel.innerHTML = botsPanelHeadHtml();
    panel.querySelector<HTMLInputElement>('[data-bots-search]')!.addEventListener('input', event => { botsQuery = (event.target as HTMLInputElement).value; renderBots(); });
    document.addEventListener('pointerdown', event => {
      const target = event.target as Element | null;
      if (target?.closest('#sidebar-bots-panel')) return;
      hideCreateBotMenu();
    }, true);
    bindBotRows(panel.querySelector<HTMLElement>('.bots-panel-list')!);
  }
  const list = panel.querySelector<HTMLElement>('.bots-panel-list')!;
  const html = botsListHtml({ bots: sidebarBots, channels: sidebarChannels, selectedProject: state.sharedChannelId ? undefined : current?.projectId, selectedChannel: state.sharedChannelId, signals: bot => botSignals(bot, unread), loaded: botsLoaded, hiddenOpen: hiddenBotsOpen }, botsQuery);
  if (!showsHtml(list, html)) {
    const menuAnchor = choiceMenuAnchor ?? pendingMenuOpen?.anchor;
    if (menuAnchor && list.contains(menuAnchor)) botsListPendingRender = true;
    else { morph(list, html); botsListPendingRender = false; }
  }
}
/** Right-click (or the context-menu key) opens a row's menu; rows drag to reorder. */
function bindBotRows(list: HTMLElement): void {
  const rowOf = (target: EventTarget | null) => (target as HTMLElement | null)?.closest<HTMLElement>('[data-bot-row]') ?? null;
  // A right click can also produce a non-primary click on the nested open button.
  // Keep that event from navigating away while the context menu opens.
  list.addEventListener('click', event => {
    if (event.button !== 0) { event.preventDefault(); event.stopPropagation(); }
  }, true);
  list.addEventListener('contextmenu', event => {
    const row = rowOf(event.target); if (!row) return;
    event.preventDefault();
    run(showBotMenu(row.querySelector<HTMLElement>('.bot-row-open')!, row.dataset.botRow!));
  });
  list.addEventListener('contextmenu', event => {
    const row = (event.target as HTMLElement | null)?.closest<HTMLElement>('.channel-row[data-channel]'); if (!row) return;
    event.preventDefault();
    run(showSharedChannelMenu(row, row.dataset.channel!));
  });
  let dragged = '', draggedGroup = '';
  list.addEventListener('dragstart', event => {
    const row = rowOf(event.target); if (!row) return;
    if (!['pinned', 'bots'].includes(row.dataset.botGroup ?? '')) { event.preventDefault(); return; }
    dragged = row.dataset.botRow!; draggedGroup = row.dataset.botGroup ?? ''; event.dataTransfer?.setData('text/plain', dragged);
    if (event.dataTransfer) event.dataTransfer.effectAllowed = 'move';
  });
  list.addEventListener('dragover', event => { const row = rowOf(event.target); if (dragged && row?.dataset.botGroup === draggedGroup) { event.preventDefault(); row.classList.add('drag-over'); } });
  list.addEventListener('dragleave', event => { const row = rowOf(event.target); if (row && !row.contains(event.relatedTarget as Node | null)) row.classList.remove('drag-over'); });
  list.addEventListener('drop', event => {
    const row = rowOf(event.target); if (!dragged || !row) return;
    if (row.dataset.botGroup !== draggedGroup) return;
    event.preventDefault();
    const shown = [...list.querySelectorAll<HTMLElement>('[data-bot-row]')].map(item => item.dataset.botRow!);
    if (row.dataset.botRow !== dragged) { moveBot(shown, dragged, row.dataset.botRow!); renderBots(); }
    dragged = ''; draggedGroup = '';
  });
  list.addEventListener('dragend', () => { list.querySelectorAll('.drag-over').forEach(item => item.classList.remove('drag-over')); dragged = ''; draggedGroup = ''; });
  list.addEventListener('keydown', event => {
    if (!event.altKey || !['ArrowUp', 'ArrowDown'].includes(event.key)) return;
    const row = rowOf(event.target), group = row?.dataset.botGroup;
    if (!row || !['pinned', 'bots'].includes(group ?? '')) return;
    const peers = [...list.querySelectorAll<HTMLElement>(`[data-bot-group="${group}"]`)];
    const index = peers.indexOf(row), next = index + (event.key === 'ArrowUp' ? -1 : 1);
    if (next < 0 || next >= peers.length) return;
    event.preventDefault();
    const all = [...list.querySelectorAll<HTMLElement>('[data-bot-row]')].map(item => item.dataset.botRow!);
    const before = event.key === 'ArrowUp' ? peers[next].dataset.botRow! : peers[next + 1]?.dataset.botRow ?? null;
    moveBot(all, row.dataset.botRow!, before);
    const id = row.dataset.botRow!;
    const live = document.querySelector<HTMLElement>('#bots-reorder-live');
    if (live) live.textContent = `Moved ${sidebarBots.find(bot => bot.id === id)?.name ?? 'bot'} ${event.key === 'ArrowUp' ? 'up' : 'down'} within ${group}.`;
    renderBots();
    document.querySelector<HTMLButtonElement>(`[data-bot-row="${CSS.escape(id)}"] .bot-row-open`)?.focus();
  });
}
async function showBotMenu(anchor: HTMLElement, botId: string): Promise<void> {
  const bot = sidebarBots.find(item => item.id === botId); if (!bot) return;
  const pinned = pinnedBots().has(bot.id);
  await showChoices(anchor, { title: `${bot.name} actions`, actions: true, items: [
    { id: 'pin', label: pinned ? 'Unpin' : 'Pin', icon: 'pin' },
    { id: 'edit', label: 'Edit bot', icon: 'edit' },
    { id: 'duplicate', label: 'Duplicate bot', icon: 'copy' },
    { id: 'hide', label: bot.paused ? 'Restore' : 'Hide (pause)', icon: bot.paused ? 'play' : 'pause' },
    { id: 'delete', label: 'Delete bot…', icon: 'trash', danger: true },
  ], onSelect: id => { closeChoiceMenu(); run(botMenuAction(id, bot.id)); } });
}
async function showCreateBotMenu(anchor: HTMLElement): Promise<void> {
  const menu = document.querySelector<HTMLElement>('#bot-create-menu'); if (!menu) return;
  menu.hidden = !menu.hidden;
  anchor.setAttribute('aria-expanded', String(!menu.hidden));
  if (!menu.hidden) menu.querySelector<HTMLElement>('[role=menuitem]')?.focus();
}
function hideCreateBotMenu(): void {
  const menu = document.querySelector<HTMLElement>('#bot-create-menu');
  if (!menu || menu.hidden) return;
  menu.hidden = true;
  document.querySelector('[data-action="new-bot-menu"]')?.setAttribute('aria-expanded', 'false');
}
function syncChannelWorkingLabel(): void {
  if (channelWorkingLabelTimer) { window.clearInterval(channelWorkingLabelTimer); channelWorkingLabelTimer = 0; }
  if (!state.sharedChannelId || !state.sharedChannelDetail?.activeBotIds.length) return;
  channelWorkingLabelTimer = window.setInterval(() => {
    if (!state.sharedChannelId || !state.sharedChannelDetail?.activeBotIds.length) { syncChannelWorkingLabel(); return; }
    const label = document.querySelector<HTMLElement>('.bc-history .bc-working .bot-working-label');
    if (label) label.textContent = botThread.pickLabel(label.textContent ?? '');
  }, 4_000);
}
/** Channel history rows per page, as `HISTORY_PAGE` in `shared_channels.rs`. */
const CHANNEL_PAGE = 100;
async function refreshSharedChannel(channelId = state.sharedChannelId): Promise<void> {
  if (!channelId) return;
  const request = ++state.sharedChannelRequest;
  const history = document.querySelector<HTMLElement>('.bc-history');
  if (history) {
    state.sharedChannelScrollTop = history.scrollTop;
    state.sharedChannelAtBottom = history.scrollHeight - history.clientHeight - history.scrollTop < 32;
  }
  const prompt = document.querySelector<HTMLTextAreaElement>('#shared-channel-prompt');
  if (prompt && state.sharedChannelId) state.drafts.set(channelDraftKey(state.sharedChannelId), prompt.value);
  try {
    const detail = await call<SharedChannelDetail>('bot_shared_channel_detail', { channelId, limit: state.sharedChannelLimits.get(channelId) ?? CHANNEL_PAGE });
    if (request !== state.sharedChannelRequest || channelId !== state.sharedChannelId) return;
    state.sharedChannelDetail = detail;
    renderHeader(); renderTranscript(true); renderComposer(); renderBots();
    syncChannelWorkingLabel();
  } catch (error) { if (channelId === state.sharedChannelId) notifyError(errorText(error)); }
}
function activateSharedChannel(channelId: string): void {
  markOpened(overlayOpenRequest);
  voiceDictation.detach();
  // Full View gives the inspector back first: design.syncPanel would drop what it saved and leave Design stuck open.
  design.leaveFullView();
  state.sharedChannelId = channelId;
  state.sharedChannelDetail = null;
  state.sharedChannelScrollTop = 0;
  state.sharedChannelAtBottom = true;
  state.view = 'conversation'; state.boardPanel = false;
  terminalPanel.restoreSize();
  render(); renderInspector(); renderBots();
  void refreshSharedChannel(channelId);
}
function closeSharedChannel(): void {
  voiceDictation.detach();
  state.sharedChannelId = ''; state.sharedChannelDetail = null;
  state.sharedChannelRequest++;
  syncChannelWorkingLabel();
  render(); renderInspector(); renderBots();
}
function sharedChannelUi(request?: number): SharedChannelUiOptions {
  return {
    // A new channel takes its turn when it is submitted, not once it exists. Both ways it can fail end in notifyError.
    call: (command, args) => { if (command === 'bot_shared_channel_create') request = beginOpen(); return call(command, args); },
    bots: sidebarBots, modal, closeModal, changed: () => reloadBotProjects(false),
    openChannel: id => run(openOrHold(request ?? beginOpen(), async () => activateSharedChannel(id))),
    notify, notifyError: text => { if (request !== undefined) endOpen(request); notifyError(text); },
  };
}
async function createSharedChannel(): Promise<void> {
  const { openCreateChannel } = await loadSharedChannels();
  openCreateChannel(sharedChannelUi());
}
async function openSharedChannel(id: string): Promise<void> {
  await takeTurn(async request => {
    const { openSharedChannel } = await loadSharedChannels();
    await openSharedChannel(id, sharedChannelUi(request));
  });
}
async function showSharedChannelMenu(anchor: HTMLElement, channelId: string): Promise<void> {
  const channel = sidebarChannels.find(item => item.id === channelId); if (!channel) return;
  await showChoices(anchor, { title: `#${channel.name} actions`, actions: true, items: channel.archived
    ? [{ id: 'restore', label: 'Restore', icon: 'undo' }]
    : [{ id: 'edit', label: 'Edit', icon: 'edit' }, { id: 'delete', label: 'Delete', icon: 'trash', danger: true }],
  onSelect: id => { closeChoiceMenu(); run(sharedChannelMenuAction(id, channel)); } });
}
async function sharedChannelMenuAction(action: string, channel: SharedChannelSummary): Promise<void> {
  try {
    if (action === 'edit') {
      const { openSharedChannelSettings } = await import('./bot-shared-channels');
      await openSharedChannelSettings(channel.id, sharedChannelUi());
    }
    else {
      await call('bot_shared_channel_archive', { channelId: channel.id, archived: action !== 'restore' });
      await reloadBotProjects(false);
    }
  } catch (error) { notifyError(errorText(error)); }
}
async function botMenuAction(id: string, botId: string): Promise<void> {
  const bot = sidebarBots.find(item => item.id === botId); if (!bot) return;
  if (id === 'pin') { setBotPinned(bot.id, !pinnedBots().has(bot.id)); renderBots(); }
  else if (id === 'edit') await showBotSettings(bot.id);
  else if (id === 'hide') await setBotPaused(bot, !bot.paused);
  else if (id === 'duplicate') await duplicateBot(bot);
  else if (id === 'delete') await deleteBot(bot);
}
async function setBotPaused(bot: import('./bots').Bot, paused: boolean): Promise<void> {
  try {
    await call('bot_set_paused', { botId: bot.id, paused });
    notify(paused ? `${bot.name} paused` : `${bot.name} resumed`);
  } catch (error) {
    notifyError(`Couldn’t ${paused ? 'pause' : 'resume'} ${bot.name}: ${errorText(error)}`);
  }
  await reloadBotProjects(false);
}
async function duplicateBot(bot: import('./bots').Bot): Promise<void> {
  try {
    const { bot: source } = await call<import('./bots').BotDetail>('bot_detail', { botId: bot.id });
    const input: import('./bots').BotInput = { name: `${[...source.name].slice(0, 55).join('')} copy`, role: source.role, instructions: source.instructions, goals: source.goals, avatar: source.avatar, provider: source.provider, model: source.model, mode: source.mode, heartbeatMinutes: source.heartbeatMinutes, color: source.color ?? '', reasoningEffort: source.reasoningEffort ?? '', backupModels: source.backupModels ?? [], fallbackMode: source.fallbackMode ?? 'ask', notify: source.notify ?? true, whileWorking: source.whileWorking ?? 'queue', showPlan: source.showPlan ?? false };
    await call('bot_create', { input });
    notify(`${input.name} created`);
  } catch (error) {
    notifyError(`Couldn’t duplicate ${bot.name}: ${errorText(error)}`);
  }
  await reloadBotProjects();
}
async function deleteBot(bot: import('./bots').Bot): Promise<void> {
  if (!await confirmBotDelete(bot.name)) return;
  try { await call('bot_delete', { botId: bot.id }); }
  catch (error) { notifyError(`Couldn’t delete ${bot.name}: ${errorText(error)}`); return; }
  setBotPinned(bot.id, false);
  notify(`${bot.name} deleted`);
  await reloadBotProjects(); await reloadSessions();
  if (!session()) clearOpenSession();
  render();
}
function confirmBotDelete(name: string): Promise<boolean> {
  const dialog = modal(`Delete ${name}?`, '<form id="delete-bot-form"><p class="delete-task-description">This removes the bot, its conversations and its channel connections. Its workspace folder stays on disk.</p><div class="dialog-footer"><button type="button" class="secondary-button" data-action="close-dialog">Cancel</button><button type="submit" class="secondary-button delete-task-confirm">Delete bot</button></div></form>', 'delete-task-dialog');
  const form = dialog.querySelector<HTMLFormElement>('#delete-bot-form')!;
  form.querySelector<HTMLButtonElement>('[data-action="close-dialog"]')!.focus();
  return new Promise(resolve => {
    dialog.addEventListener('close', () => resolve(false), { once: true });
    form.addEventListener('submit', event => { event.preventDefault(); event.stopPropagation(); resolve(true); closeModal(); }, { once: true });
  });
}
function setSidebarView(view: SidebarView): void {
  sidebarView = view; storeSidebarView(view); renderBots();
  if (view !== 'bots') return;
  // Opened before the boot job loaded them: load now rather than show the skeleton until it runs.
  if (!botsLoaded) run(ensureBotProjects().then(renderBots));
  document.querySelector<HTMLInputElement>('#sidebar-bots-panel [data-bots-search]')?.focus({ preventScroll: true });
}
/** A bot's latest message changed; refresh the list's previews without reloading projects. */
async function refreshBotPreviews(): Promise<void> {
  sidebarBots = await call<import('./bots').Bot[]>('bots_list').catch(() => sidebarBots);
  renderBots();
}
/** The bot whose workspace holds the open conversation: its own chat, a channel thread or scheduled work. */
function botForThread(): import('./bots').Bot | undefined {
  const s = state.view === 'conversation' ? session() : undefined;
  return s ? sidebarBots.find(bot => bot.projectId === s.projectId) : undefined;
}
function switchKey(item: BotActivity): string {
  return [item.at, item.detail.sessionId, item.detail.provider, item.detail.model, item.detail.cause, item.detail.back].join(':');
}
function mergeBotSwitches(current: BotActivity[], incoming: BotActivity[]): BotActivity[] {
  const merged = new Map<string, BotActivity>();
  for (const item of [...current, ...incoming]) merged.set(switchKey(item), item);
  return [...merged.values()].sort((a, b) => a.at - b.at);
}
async function refreshBotThreadMeta(bot: import('./bots').Bot, sessionId: string, force = false): Promise<void> {
  if (!force && (botThreadMetaLoaded.has(sessionId) || botThreadMetaRequests.has(sessionId))) return;
  const request = (botThreadMetaRequests.get(sessionId) ?? 0) + 1;
  botThreadMetaRequests.set(sessionId, request);
  try {
    const [ask, switches, messages] = await Promise.all([
      call<FailoverAsk | null>('bot_failover_pending', { sessionId }),
      call<BotActivity[]>('bot_model_switches', { sessionId }),
      call<BotMessageMarker[]>('bot_message_markers', { sessionId }),
    ]);
    if (botThreadMetaRequests.get(sessionId) !== request) return;
    if (ask?.sessionId === sessionId) botFailovers.set(sessionId, ask); else botFailovers.delete(sessionId);
    botSwitches.set(sessionId, mergeBotSwitches(botSwitches.get(sessionId) ?? [], switches));
    botMessages.set(sessionId, messages);
    botThreadMetaLoaded.add(sessionId);
    if (state.sessionId === sessionId && botForThread()?.id === bot.id) { renderTranscript(true); renderComposer(); }
  } catch (error) {
    console.warn('Could not load bot conversation markers:', error);
  } finally {
    if (botThreadMetaRequests.get(sessionId) === request) botThreadMetaRequests.delete(sessionId);
  }
}
function renderBotFailover(): void {
  const host = document.querySelector<HTMLElement>('#bot-failover-bar');
  const ask = botFailovers.get(state.sessionId);
  if (!ask) botFailoverErrors.delete(state.sessionId);
  const error = ask ? botFailoverErrors.get(state.sessionId) : undefined;
  // Every composer rebuild redraws this bar: the alert is said only the first time an error shows (as paintRetryRow).
  const fresh = error !== undefined && announcedFailoverErrors.get(state.sessionId) !== error;
  if (error === undefined) announcedFailoverErrors.delete(state.sessionId); else announcedFailoverErrors.set(state.sessionId, error);
  if (host) host.innerHTML = `${botThread.failoverHtml(ask)}${error !== undefined ? `<div class="bot-failover-error message-error error-row"><div class="error-row-head"><span class="error-row-icon" data-state-tone="danger" aria-hidden="true">${icon('alert')}</span><span class="error-row-summary"${fresh ? ' role="alert"' : ''}>${escape(error)}</span><button type="button" class="error-row-button error-row-dismiss" data-action="dismiss-failover-error" aria-label="Dismiss error">${icon('close')}</button></div></div>` : ''}`;
}
/** A model picked during a bot's turn takes over once the turn ends; if the next turn already
 *  started (a queued message), it stays pending and is tried again at that turn's end. */
async function applyNextBotModel(sessionId: string): Promise<void> {
  const next = botThread.nextModel(sessionId);
  if (!next || isRunning(sessionId)) return;
  try {
    const updated = await call<Session>('configure_session', { sessionId, provider: next.provider, model: next.model });
    botThread.setNextModel(sessionId, undefined);
    state.sessions = state.sessions.map(task => task.id === sessionId ? updated : task);
    if (sessionId === state.sessionId) { renderComposer(); renderHeader(); }
  } catch (error) { console.warn('The bot keeps its model until the next turn ends:', error); }
}
/** Opens a bot's conversation in this app, creating it the first time. */
function openBot(botId: string): Promise<void> { return takeTurn(request => openBotThread(botId, request)); }
async function openBotThread(botId: string, request: number): Promise<void> {
  const bot = sidebarBots.find(item => item.id === botId); if (bot) respondedBots.delete(bot.projectId);
  const id = await call<string>('bot_desktop_thread', { botId });
  if (bot) { sidebarBots = sidebarBots.map(item => item.id === botId ? { ...item, desktopSession: id } : item); renderBots(); }
  if (!state.sessions.some(task => task.id === id)) await reloadSessions();
  if (!await openOrHold(request, () => selectSession(id, true, undefined, 'pick'))) renderNavigation();
}
async function showAgentUsage(): Promise<void> {
  const dialog = modal('Agent usage', '<div id="agent-usage-host"><p role="status">Loading usage panel…</p></div>', 'agent-usage-dialog');
  const host = dialog.querySelector<HTMLElement>('#agent-usage-host')!;
  try {
    const [{ mountAgentUsage }, providers] = await Promise.all([
      import('./agent-usage'),
      (providersKnown ? Promise.resolve(state.providers) : providersReady),
    ]);
    if (!dialog.open || !host.isConnected) return;
    agentUsageCleanup = mountAgentUsage(host, providers);
  } catch {
    if (dialog.open && host.isConnected) host.innerHTML = '<p role="alert">Unable to load usage. Close this window and try again.</p>';
  }
}
function showCommands(): void {
  modal('Go to anything', `<div class="command-search">${icon('search')}<input id="command-query" aria-label="Search tasks and commands" placeholder="Search tasks and commands…" autocomplete="off"></div><div id="command-results" class="command-results"></div><div class="command-footer"><span>↑ ↓ to navigate</span><span>↵ to open</span><span>esc to close</span></div>`, 'command-dialog').addEventListener('close', cancelCommandColdSearch, { once: true }); renderCommands('');
}
/** Every Settings page, findable by page or section name or a page's keywords; only listed once there is a query. */
const settingsPageCommands = () => SECTIONS.flatMap(section => section.pages.map(item => ({ action: 'settings-page', page: item.id, label: `Settings › ${section.pages.length > 1 ? `${section.label} › ` : ''}${item.label}`, keywords: item.keywords ?? '', icon: section.icon, shortcut: '' })));
/** Every whitespace-separated word of the query appears somewhere in the text (case-insensitive). */
const matchesWords = (text: string, query: string): boolean => { const hay = text.toLowerCase(); return query.toLowerCase().split(/\s+/).filter(Boolean).every(word => hay.includes(word)); };
const commandTaskButton = (s: Session): string => `<button data-action="select-task" data-id="${escape(s.id)}" data-command="true">${providerLogo(s.provider)}<span>${escape(s.title)}<small>${escape(projectTitle(projectOf(s.projectId)))} · ${shortProvider(s.provider)}</small></span></button>`;
const COMMAND_SEARCH_DEBOUNCE_MS = 120;
let commandSearchSeq = 0, commandSearchTimer: ReturnType<typeof setTimeout> | undefined, commandSearchInFlight = false;
let commandSearchPending: { query: string; seq: number; shown: Set<string> } | null = null;
/** Sealed (archived or completed; launch settles archived tasks to completed) transcripts match by content: debounced, one `loomSearchCold` in flight, latest query only. */
function scheduleCommandColdSearch(query: string, shown: Set<string>): void {
  clearTimeout(commandSearchTimer);
  const seq = ++commandSearchSeq;
  commandSearchPending = null;
  if (query.length < 2) return;
  commandSearchTimer = setTimeout(() => {
    commandSearchPending = { query, seq, shown };
    if (!commandSearchInFlight) runCommandColdSearch();
  }, COMMAND_SEARCH_DEBOUNCE_MS);
}
function cancelCommandColdSearch(): void {
  clearTimeout(commandSearchTimer);
  commandSearchSeq++;
  commandSearchPending = null;
}
function runCommandColdSearch(): void {
  const next = commandSearchPending;
  commandSearchPending = null;
  if (!next || next.seq !== commandSearchSeq) return;
  commandSearchInFlight = true;
  void loomSearchCold(next.query, 8).then(ids => {
    if (next.seq === commandSearchSeq) showArchivedCommandMatches(next.query, archivedCommandMatches(ids, next.shown));
  }).catch(() => undefined).finally(() => { commandSearchInFlight = false; runCommandColdSearch(); });
}
function archivedCommandMatches(ids: string[], shown: Set<string>): Session[] {
  const listed = listedSessions();
  return ids.flatMap(id => shown.has(id) ? [] : listed.filter(task => task.id === id && (task.archived || task.taskStage === 'completed')));
}
function showArchivedCommandMatches(query: string, archived: Session[]): void {
  const results = document.querySelector<HTMLElement>('#command-results');
  if (!archived.length || !results || document.querySelector<HTMLInputElement>('#command-query')?.value.trim() !== query) return;
  results.querySelector('.inspector-empty')?.remove();
  results.insertAdjacentHTML('beforeend', `<div class="command-section">Transcript matches</div>${archived.map(commandTaskButton).join('')}`);
  if (!results.querySelector('.command-selected')) results.querySelector('button')?.classList.add('command-selected');
}
function renderCommands(query: string): void {
  const commands = [{ action: 'new-task', label: 'New task', icon: 'plus', shortcut: shortcut('N') }, { action: 'new-chat', label: 'New chat (no project)', icon: 'chat', shortcut: '' }, { action: 'add-project', label: 'Open project', icon: 'folder', shortcut: '' }, { action: 'browser', label: 'Open browser', icon: 'globe', shortcut: '' }, { action: 'terminal', label: 'Toggle terminal', icon: 'terminal', shortcut: shortcut('J') }, ...(state.view === 'conversation' && !state.sharedChannelId ? [{ action: 'toggle-thread-pane', label: $('.workspace').classList.contains('thread-closed') ? 'Show thread' : 'Hide thread', icon: 'thread', shortcut: shortcut('\\') }] : []), { action: 'settings', label: 'Settings', icon: 'settings', shortcut: shortcut(',') }, { action: 'agent-usage', label: 'Agent usage', icon: 'activity', shortcut: '' }, { action: 'bots', label: 'Bots', icon: 'bot', shortcut: '' }, { action: 'import-conversations', label: 'Import conversations', icon: 'download', shortcut: '' }, { action: 'worktree', label: 'Create worktree', icon: 'branch', shortcut: '' }, { action: 'conversation-view', label: 'Conversation', icon: 'thread', shortcut: '' }, { action: 'board-view', label: 'Board', icon: 'kanban', shortcut: '' }, ...(session() && !session()!.archived ? [{ action: 'wake-later', label: 'Schedule a wake-up…', icon: 'clock', shortcut: '' }] : []), ...(session() ? [{ action: 'export-debug', label: 'Export debug session…', icon: 'download', shortcut: '' }] : []), ...(githubEnabled() ? [{ action: 'github-view', label: 'GitHub', icon: 'github', shortcut: '' }] : []), ...(query ? [
    ...settingsPageCommands(),
    { action: 'toggle-local-monitor', label: 'Pin Local Models Monitor', icon: 'pin', shortcut: '', keywords: 'unpin toggle hud popup' },
  ] : [])].filter(c => matchesWords(`${c.label} ${'keywords' in c ? c.keywords : ''}`, query));
  const tasks = listedSessions().filter(s => matchesWords(s.title, query)).slice(0, 12);
  $('#command-results').innerHTML = `${commands.length ? '<div class="command-section">Commands</div>' : ''}${commands.map(c => `<button data-action="${c.action}"${'page' in c ? ` data-id="${c.page}"` : ''} data-command="true">${icon(c.icon)}<span>${c.label}</span><kbd>${c.shortcut}</kbd></button>`).join('')}${tasks.length ? '<div class="command-section">Tasks</div>' : ''}${tasks.map(commandTaskButton).join('')}${!commands.length && !tasks.length ? '<div class="inspector-empty">No matching tasks or commands.</div>' : ''}`;
  $('#command-results').querySelector('button')?.classList.add('command-selected');
  scheduleCommandColdSearch(query.trim(), new Set(tasks.map(task => task.id)));
}
async function toggleTerminal(): Promise<void> {
  if (!project()) { notify('Open a project before starting a terminal.'); return; }
  await terminalPanel.toggle();
}

const draftHydrationActions = new Set([
  'change-task-project', 'mode', 'team-menu', 'architect-setup', 'token-saver', 'council', 'design-mode',
  'branch-menu', 'worktree', 'computer-menu', 'remote-choose-computer', 'bot-task-menu', 'task-menu', 'delete-task', 'wake-later',
]);
async function action(name: string, element: HTMLElement): Promise<void> {
  if (element.dataset.command) closeModal({ instant: true });
  if ((isPendingDraft(state.sessionId) || pendingDrafts.pendingDraftPaintActive(state.sessionId)) && draftHydrationActions.has(name) && !element.closest('.btw-panel')) {
    const generation = state.generation + Number(isPendingDraft(state.sessionId));
    const inComposer = Boolean(element.closest('#composer'));
    if (!await awaitHydratedDraft() || state.generation !== generation) return;
    if (isPendingDraft(state.sessionId)) return;
    if (name !== 'worktree' && name !== 'delete-task' && name !== 'remote-choose-computer' && name !== 'wake-later') {
      const live = liveAnchor(element) ?? (inComposer
        ? document.querySelector<HTMLElement>(`#composer [data-action="${CSS.escape(name)}"]`) : null);
      if (!live || live.matches(':disabled')) return;
      element = live;
    }
  }
  if (['tab-files', 'toggle-files', 'tab-changes', 'browser', 'back-inspector'].includes(name) || name === 'toggle-inspector' && !state.filePreviewLoading) ++fileRequest;
  if (name.startsWith('queue-')) { await queueAction(name, element); return; }
  if (name.startsWith('limit-')) { await limitAction(name, element); return; }
  switch (name) {
    case 'support': await openSupport(); break;
    case 'new-task': if (state.view === 'board') showBoardTaskForm(); else await createTask(); break;
    case 'new-chat': if (state.view !== 'conversation') setWorkspaceView('conversation'); await newChat(); break;
    case 'board-view': setWorkspaceView('board'); break;
    case 'conversation-view': setWorkspaceView('conversation'); break;
    case 'github-view': setWorkspaceView('github'); break;
    case 'wake-later': openWakeComposer(document.querySelector<HTMLElement>('#composer') ?? $('#composer-area'), state.sessionId); break;
    case 'toggle-sidebar': toggleSidebar(); break;
    case 'board-add': showBoardTaskForm(); break;
    case 'board-open': await selectSession(element.dataset.id!); break;
    case 'board-close': closeMenus(); state.boardPanel = false; renderBoardView(); document.querySelector<HTMLButtonElement>(`[data-action="board-open"][data-id="${CSS.escape(state.sessionId)}"]`)?.focus(); break;
    case 'board-description-retry': {
      const task = session();
      if (!task) break;
      boardDescriptionError = undefined;
      void readBoardDescription(task.id).catch(() => undefined);
      renderOpenTaskDetails(false);
      break;
    }
    case 'board-edit': await editBoardTask(); break;
    case 'board-start': await startBoardTask(element.dataset.id ?? state.sessionId); break;
    case 'board-complete': await changeBoardStage('completed'); break;
    case 'board-reopen': await changeBoardStage('review'); break;
    case 'project-task': await createTask(element.dataset.id!); break;
    case 'toggle-folder': {
      // While filtering every folder shows its matches; a click must not quietly save open/closed.
      if (state.query.trim()) break;
      const id = element.dataset.project!;
      if (element.getAttribute('aria-expanded') === 'true') state.collapsedFolders.add(id); else state.collapsedFolders.delete(id);
      saveCollapsedFolders(); renderNavigation(); break;
    }
    case 'completed-more': completedShown += COMPLETED_PAGE; renderNavigation(); break;
    case 'sidebar-sort': await showSidebarSort(element); break;
    case 'view-menu': await showViewMenu(element); break;
    case 'folder-menu': { const heading = element.parentElement?.querySelector<HTMLElement>('.folder-heading'); if (heading) await showFolderMenu(heading); break; }
    case 'clear-sidebar-filter': state.query = ''; renderNavigation(); $('#sidebar-filter').focus(); break;
    case 'toggle-folder-more': { const id = element.dataset.project!; if (!state.expandedFolders.delete(id)) state.expandedFolders.add(id); renderNavigation(); break; }
    case 'add-project': showOpenProject(); break;
    case 'browse-project': {
      const input = document.querySelector<HTMLInputElement>('#project-folder'); if (!input) break;
      (element as HTMLButtonElement).disabled = true;
      try { const path = await chooseFolder(); if (path && input.isConnected) { input.value = path; input.focus(); } }
      finally { if (element.isConnected) (element as HTMLButtonElement).disabled = false; }
      break;
    }
    case 'open-turn-diff': await showTurnDiff(element); break;
    case 'select-task': await selectSession(element.dataset.id!); break;
    case 'sidebar-complete': sidebarTaskAction('complete', element.dataset.task!); break;
    case 'sidebar-reopen': sidebarTaskAction('reopen', element.dataset.task!); break;
    case 'sidebar-delete': sidebarTaskAction('delete', element.dataset.task!); break;
    case 'sidebar-more': { const row = element.closest('.task-row')?.querySelector<HTMLElement>('.task-item'); if (row) await showSidebarTaskMenu(row, undefined, element); break; }
    case 'toggle-section': {
      const key = element.dataset.section!;
      if (state.query.trim()) { toggleSearchFold(key); break; }
      if (!collapsedSections.delete(key)) collapsedSections.add(key);
      try { localStorage.setItem(COLLAPSED_SECTIONS_KEY, JSON.stringify([...collapsedSections])); } catch { /* per-launch preference only */ }
      renderNavigation(); break;
    }
    case 'toggle-completed': if (state.query.trim()) { toggleSearchFold('completed'); break; } completedOpen = !completedOpen; completedShown = COMPLETED_FIRST; try { localStorage.setItem(COMPLETED_OPEN_KEY, String(completedOpen)); } catch { /* per-launch preference only */ } renderNavigation(); break;
    case 'select-project': await selectProject(element.dataset.id!); break;
    case 'toggle-theme': toggleTheme(); break;
    case 'colors-settings': await showColorsSettings(); break;
    case 'ui-size-decrease': changeUiScale(-1); break;
    case 'ui-size-increase': changeUiScale(1); break;
    case 'ui-size-reset': setUiScale(1); break;
    case 'delete-task': showDeleteTask(); break;
    case 'search': showCommands(); break;
    case 'toggle-error': toggleError(element); break;
    case 'dismiss-error': dismissErrors(element.closest<HTMLElement>('.message-error')); break;
    case 'dismiss-failover-error': {
      botFailoverErrors.delete(state.sessionId); renderBotFailover();
      // The bar was rewritten: the keyboard continues from the hold card's first button, else the composer.
      (document.querySelector<HTMLElement>('#bot-failover-bar button') ?? document.querySelector<HTMLElement>('#prompt'))?.focus({ preventScroll: true });
      break;
    }
    case 'dismiss-errors': dismissErrors(element.closest<HTMLElement>('.thread-errors')); break;
    case 'retry-response': endTypingBurst(); await responseHandoff.retry(actionTask(element)?.id ?? state.sessionId); break;
    // The failed last turn runs again; a refusal (nothing to retry, the turn did not fail, a team's architect owns
    // its retries, a run still up) lands in the toast the way a failed call does (run → report).
    case 'retry-last-turn': await call('retry_last_turn', { sessionId: element.dataset.session ?? state.sessionId }); break;
    case 'sign-in-harness': await signInHarness(element.dataset.session ?? state.sessionId, element.dataset.loginCommand ?? ''); break;
    case 'settings': case 'refresh-settings': await showSettings(); break;
    case 'local-models-settings': await showSettings('local-models'); break;
    case 'toggle-local-monitor': {
      const { pinned } = await call<LocalMonitorPreferences>('local_monitor_preferences');
      await call('local_monitor_pin', { pinned: !pinned });
      break;
    }
    case 'settings-page': await showSettings(element.dataset.id as import('./settings').SettingsSection); if (element.dataset.reveal) revealSetting(element.dataset.reveal); break;
    case 'wallpaper-settings': await showWallpaperSettings(); break;
    case 'provider-connections': await showProviderConnections(); break;
    case 'opencode-models': await showOpenCodeModels(); break;
    case 'moodboards': await showMoodboards(); break;
    case 'detach-moodboard': state.moodboardAttachments.set(state.sessionId, (state.moodboardAttachments.get(state.sessionId) ?? []).filter(item => item.id !== element.dataset.id)); renderComposer(); break;
    case 'agent-integrations': await showAgentIntegrations(workspaceContext()); break;
    case 'jev-settings': await openJevSettings(); break;
    case 'jev-tests': await openJevTests(); break;
    case 'jev-assist': await openJevAssist(); break;
    case 'agent-usage': await showAgentUsage(); break;
    case 'bots': await showBots(); break;
    case 'new-bot': hideCreateBotMenu(); await showBots({ startNew: true }); break;
    case 'new-bot-menu': await showCreateBotMenu(element); break;
    case 'new-channel': hideCreateBotMenu(); await createSharedChannel(); break;
    case 'open-shared-channel': if (element.dataset.channel) await openSharedChannel(element.dataset.channel); break;
    case 'close-shared-channel': closeSharedChannel(); break;
    case 'shared-channel-settings': if (state.sharedChannelId) { const { openSharedChannelSettings } = await import('./bot-shared-channels'); await openSharedChannelSettings(state.sharedChannelId, sharedChannelUi()); } break;
    case 'bot-settings': if (element.dataset.bot) await showBotSettings(element.dataset.bot, element.dataset.tab as import('./bots').Section | undefined); break;
    case 'bot-pause': if (element.dataset.bot) { const bot = sidebarBots.find(item => item.id === element.dataset.bot); if (bot) await setBotPaused(bot, !bot.paused); } break;
    case 'toggle-hidden-bots': hiddenBotsOpen = !hiddenBotsOpen; try { localStorage.setItem('pandacode.botsHiddenOpen', String(hiddenBotsOpen)); } catch { /* Keep the choice for this window. */ } renderBots(); break;
    case 'mark-bots-read': markAllBotsRead(sidebarBots, bot => state.sessions.filter(task => task.projectId === bot.projectId && task.lastResponseAt).map(task => task.lastResponseAt!)); renderBots(); break;
    case 'open-bot': if (element.dataset.bot) await openBot(element.dataset.bot); break;
    case 'computer-menu': await showComputerMenu(element); break;
    case 'remote-choose-computer': { const chip = document.querySelector<HTMLElement>('#composer-computer'); if (chip) await showComputerMenu(chip); break; }
    case 'bot-task-menu': await showBotTaskMenu(element); break;
    case 'cloud-menu': await showCloudMenu(element); break;
    case 'toggle-bots-view': setSidebarView(sidebarView === 'bots' ? 'tasks' : 'bots'); break;
    case 'import-conversations': await showConversationImport(); break;
    case 'agent-updates': await agentUpdates.show(); break;
    case 'goal': case 'jobs': case 'usage': { const s = session(); if (s && !isPendingDraft(s.id)) await performSlashAction(name, '', s); break; }
    case 'harness-console': { const s = session(); if (s && !isPendingDraft(s.id)) await openHarnessConsole(s); break; }
    case 'task-menu': await showTaskMenu(element); break;
    case 'pin-task': if (session()) await pinTask(session()!.id); break;
    case 'export-debug': if (session()) await exportDebugBundle(session()!, element); break;
    case 'rename': showRename(); break;
    case 'worktree': if (!isPendingDraft(state.sessionId)) worktrees.openDialog(newTaskView() ? 'attach' : 'new'); break;
    case 'branch-menu': if (!isPendingDraft(state.sessionId)) await worktrees.showMenu(element); break;
    case 'open-url': if (element.dataset.url) await openExternalUrl(element.dataset.url); break;
    case 'board-import': github.showImport(state.projectFilter || project()?.id || state.projects[0]?.id || ''); break;
    case 'model': await showModel(element, actionTask(element)); break;
    case 'change-task-project': await showProjectPicker(element); break;
    case 'mode': await showMode(element, actionTask(element)); break;
    case 'filter-projects': await showProjectFilter(element); break;
    case 'default-provider': await showDefaultProvider(element); break;
    case 'default-model': await showDefaultModel(element); break;
    case 'close-dialog': closeModal(); break;
    case 'copy-file': await copyToClipboard(state.selectedContent); notify('File copied'); break;
    case 'copy-path': await copyToClipboard(workspacePath()); notify(session()?.worktreePath ? 'Worktree path copied' : 'Project path copied'); break;
    case 'terminal': await toggleTerminal(); break;
    case 'toggle-inspector': toggleInspector(); break;
    case 'toggle-thread-pane': toggleThreadPane(); break;
    case 'toggle-files': design.cancelColdOpen('switch'); state.inspector = chooseInspector(inspectorSuppressed || !state.inspector || state.inspectorTab !== 'files'); inspectorSuppressed = false; state.inspectorTab = 'files'; state.selectedKind = ''; renderInspector(); break;
    case 'tab-vm': openInspectorTab('vm'); break;
    case 'tab-btw': openBtw(); btwPanel.focus(); break;
    case 'inspector-add-tab': await showInspectorViews(element); break;
    case 'close-inspector-tab': closeInspectorTab(element.dataset.view as PanelView); break;
    case 'toggle-file-editor': fileTabs.toggle(); break;
    case 'tab-design': design.cancelColdOpen('switch'); openInspectorTab('design'); break;
    case 'deploy': await showDeploy(element); break;
    case 'tab-simulator': case 'simulator': if (name === 'simulator' && state.inspector && state.inspectorTab === 'simulator' && !inspectorSuppressed) { design.cancelColdOpen('switch'); state.inspectorTab = 'changes'; renderInspector(); } else openInspectorTab('simulator'); break;
    case 'token-saver': if (!isPendingDraft(state.sessionId)) tokenSaver.open(element, state.sessionId); break;
    case 'council': if (!isPendingDraft(state.sessionId) && element.getAttribute('aria-disabled') !== 'true') council.open(element, state.sessionId, element.dataset.councilFocus === 'target' || element.dataset.councilFocus === 'maxRounds' ? element.dataset.councilFocus : undefined); break;
    case 'council-keep-fixing': case 'council-accept': if (!isPendingDraft(state.sessionId) && element.closest<HTMLElement>('.council-strip')?.dataset.sessionId === state.sessionId) await council.act(state.sessionId, name === 'council-accept' ? 'accept' : 'keep', element); break;
    case 'council-strip-toggle': if (!isPendingDraft(state.sessionId)) council.toggle(state.sessionId); break;
    case 'council-dismiss': if (!isPendingDraft(state.sessionId)) council.dismiss(state.sessionId); break;
    case 'design-mode': if (!isPendingDraft(state.sessionId) && element.getAttribute('aria-disabled') !== 'true') designMode.open(element, state.sessionId); break;
    case 'design-mode-advance': case 'design-mode-accept': if (!isPendingDraft(state.sessionId) && element.closest<HTMLElement>('.design-mode-strip')?.dataset.sessionId === state.sessionId) await designMode.act(state.sessionId, name === 'design-mode-accept' ? 'accept' : 'advance', element); break;
    case 'design-mode-strip-toggle': if (!isPendingDraft(state.sessionId)) designMode.toggle(state.sessionId); break;
    case 'design-mode-dismiss': if (!isPendingDraft(state.sessionId)) designMode.dismiss(state.sessionId); break;
    case 'design-mode-open-doc': await openFile('DESIGN.md', 'file'); break;
    case 'design-mode-open-studio': design.openTab(); break;
    case 'tab-pull': design.cancelColdOpen('switch'); state.inspectorTab = 'pull'; state.selectedKind = ''; renderInspector(); break;
    case 'open-pull': if (element.dataset.sessionId) await openPullRequest(element.dataset.sessionId); break;
    case 'tab-changes': case 'tab-files': design.cancelColdOpen('switch'); state.inspectorTab = name === 'tab-files' ? 'files' : 'changes'; state.selectedKind = ''; renderInspector(); break;
    case 'tab-search': design.cancelColdOpen('switch'); await searchPanel.ready(); state.inspectorTab = 'search'; state.selectedKind = ''; renderInspector(); document.querySelector<HTMLInputElement>('#inspector-content .search-input')?.focus(); break;
    case 'browser': openInspectorTab('browser'); break;
    case 'refresh-inspector': if (state.inspectorTab === 'btw') { await btwPanel.reload(); break; } if (state.inspectorTab === 'pull') { pullView.forget(state.sessionId); renderInspector(); break; } if (state.inspectorTab === 'search') searchPanel.refresh(); refreshFileLinks(workspaceContext()); await refreshInspector(); break;
    case 'locate-project-folder': await locateProjectFolder(); break;
    case 'file-menu': {
      const root = element.dataset.root || undefined;
      const ctx = root ? { ...workspaceContext(), root } : workspaceContext();
      fileExplorer.menu(element, ctx, element.dataset.path!, element.dataset.directory === 'true', undefined, element.dataset.rootRemovable === 'true' ? root : undefined);
      break;
    }
    case 'add-workspace-folder': { const p = project(); if (p) await addWorkspaceFolder(p.id).catch(report); break; }
    case 'select-repo-root': {
      const next = element.dataset.root ?? '';
      if (next && next !== state.selectedRepoRoot) {
        state.selectedRepoRoot = next;
        const active = activeRepoStatus();
        state.git = active?.git ?? null;
        state.gitError = active?.error ?? '';
        state.jj = null;
        disposeChangesView();
        renderInspector();
        const req = inspectorRequest, projId = state.projectId, ctx = workspaceContext();
        void call<JjStatus>('jj_status', { ...ctx, root: next, attended: true }).then(jj => {
          if (req !== inspectorRequest || state.selectedRepoRoot !== next || projId !== state.projectId) return;
          state.jj = jj;
          if (jj.isRepo) renderInspector();
        }).catch(() => {});
      }
      break;
    }
    case 'toggle-file-root': {
      const root = element.dataset.root ?? '';
      if (!root) break;
      if (!state.openRootFolders.delete(root)) state.openRootFolders.add(root);
      renderInspector();
      break;
    }
    case 'new-workspace-file': case 'new-workspace-folder': fileExplorer.edit(workspaceContext(), name === 'new-workspace-file' ? 'new-file' : 'new-folder', '', true); break;
    case 'toggle-file-folder': await toggleFolder(element.dataset.path!, element.dataset.root || undefined); break;
    case 'collapse-folders': state.openFolders = new Set(); state.folderFiles = new Map(); renderInspector(); document.querySelector<HTMLElement>('#inspector-content .file-row button')?.focus(); break;
    case 'run-project': if (!element.dataset.sessionId || element.dataset.sessionId === state.sessionId) await projectRunner.run(); break;
    case 'preview-file': await previewFile(element.dataset.path!, element.dataset.root ? { ...workspaceContext(), root: element.dataset.root } : workspaceContext()); break;
    case 'preview-selected-file': await previewFile(state.selectedFile, selectedFileContext); break;
    case 'open-file': await openFile(element.dataset.path!, 'file', false, element.dataset.root ? { ...workspaceContext(), root: element.dataset.root } : workspaceContext()); break;
    case 'open-message-attachment': await openMessageAttachment(element); break;
    case 'view-source': await openFile(element.dataset.path!, 'file', false, element.dataset.root ? { ...workspaceContext(), root: element.dataset.root } : workspaceContext(), true); break;
    case 'open-diff': await openFile(element.dataset.path!, 'diff', element.dataset.staged === 'true'); break;
    case 'back-inspector': state.selectedKind = ''; renderInspector(); break;
    case 'attach': await attachments.openMenu(element); break;
    case 'attach-file': attachFile(element.dataset.path!, element.dataset.root || undefined); break;
    case 'detach': state.attachments = state.attachments.filter(p => p !== element.dataset.path); renderComposer(); break;
    case 'detach-prompt': attachments.remove(state.sessionId, element.dataset.id!); break;
    case 'edit-sketch': { const image = attachments.find(state.sessionId, element.dataset.id!); if (image?.kind === 'image') await openSketch(state.sessionId, image); break; }
    case 'detach-browser': state.browserAttachments.set(state.sessionId, (state.browserAttachments.get(state.sessionId) ?? []).filter(a => a.id !== element.dataset.id)); renderBrowserAttachments(); break;
    case 'stage-file': case 'unstage-file': await stage([element.dataset.path!], name === 'stage-file'); break;
    case 'stage-all': case 'unstage-all': await stage(state.git?.files.map(f => f.path) ?? [], name === 'stage-all'); break;
    case 'toggle-diff-stage': await stage([state.selectedFile], !state.selectedStaged); break;
    case 'open-team-progress': case 'open-team-worker': {
      const taskId = element.closest<HTMLElement>('.team-progress, .council-strip, .council-summary, .design-mode-strip')?.dataset.sessionId;
      if (!taskId || taskId !== state.sessionId) break;
      const view = await ensureArchitectView();
      if (taskId !== state.sessionId) break;
      if (name === 'open-team-worker' && element.dataset.workerId) await view.openWorker(element.dataset.workerId, undefined, element);
      else view.open();
      break;
    }
    case 'architect-setup': await showArchitectSetup(element); break;
    case 'team-menu': await showTeamMenu(element); break;
    case 'retry-task-load': if (state.sessionId) await selectSession(state.sessionId, true); break;
    case 'steer': await steerFromComposer(); promptField()?.focus({ preventScroll: true }); break;
    case 'steer-edit': promptField()?.focus(); break;
    case 'steer-clear': {
      const prompt = promptField(); if (!prompt) break;
      voiceDictation.draftCleared(state.sessionId);
      prompt.value = ''; state.drafts.set(state.sessionId, '');
      prompt.dispatchEvent(new Event('input', { bubbles: true }));
      prompt.focus();
      break;
    }
    case 'remote-retry': await retryRemoteConnection(); break;
    case 'stop': { const task = actionTask(element); if (task) { notify('Stopping task…'); await stopTask(task); } break; }
    case 'approval-deny': await respondApproval(actionTask(element)?.id ?? state.sessionId, element.dataset.request!, false); break;
    case 'approval-allow': case 'approval-review': {
      const sessionId = actionTask(element)?.id ?? state.sessionId;
      const id = element.dataset.request;
      const row = element.closest('.approval-row');
      const list = row?.closest('.approval-list');
      const text = id && state.streams.get(sessionId)?.approvals.get(id);
      if (!row || !list || !id || text === undefined) break;
      const review = recordApprovalReview(sessionId, list).get(id);
      if (hasReviewedApproval(review, text)) {
        if (name === 'approval-allow') await respondApproval(sessionId, id, true);
        else row.querySelector<HTMLElement>('[data-action="approval-allow"]:enabled')?.focus();
      } else {
        const details = row.querySelector<HTMLElement>('.approval-full');
        if (details && review) focusApprovalDetails(details, review);
        else row.querySelector('.approval-summary')?.scrollIntoView({ block: 'center' });
      }
      break;
    }
    case 'approval-review-all': case 'approval-allow-all': case 'approval-deny-all': {
      const sessionId = actionTask(element)?.id ?? state.sessionId;
      const pending = state.streams.get(sessionId)?.approvals;
      const requests = new Map(pending);
      const ids = [...requests.keys()];
      const batch = JSON.stringify(ids);
      if (element.closest<HTMLElement>('.approval-bar')?.dataset.approvalIds !== batch) break;
      if (name === 'approval-review-all') {
        if (!approvalGroupsOpen.has(sessionId)) break;
        const owner = element.closest('.btw-panel, #approval-bar');
        const list = element.closest('.approval-bar')?.querySelector('.approval-list');
        if (!list) break;
        const seen = recordApprovalReview(sessionId, list);
        const unseen = ids.find(id => !hasReviewedApproval(seen.get(id), requests.get(id)!));
        if (unseen !== undefined) {
          const row = list.querySelector(`[data-request-id="${CSS.escape(unseen)}"]`);
          const summary = row?.querySelector('.approval-summary');
          const details = row?.querySelector<HTMLElement>('.approval-full');
          const review = seen.get(unseen);
          if (details && review) focusApprovalDetails(details, review);
          else summary?.scrollIntoView({ block: 'center' });
          break;
        }
        reviewedApprovalBatches.set(sessionId, ids);
        renderApprovalBar(); btwPanel.refresh();
        const focusApprove = () => owner?.querySelector<HTMLElement>('.approval-footer [data-action="approval-allow-all"]:enabled')?.focus({ preventScroll: true });
        if (owner?.matches('.btw-panel')) {
          requestAnimationFrame(() => {
            if (document.activeElement === document.body || document.activeElement === element) focusApprove();
          });
        } else focusApprove();
        break;
      }
      const approving = name === 'approval-allow-all';
      const reviewedIds = reviewedApprovalBatches.get(sessionId);
      if (approving && (!reviewedIds || JSON.stringify(reviewedIds) !== batch)) break;
      for (const id of (approving ? reviewedIds! : ids)) {
        if (pending?.get(id) === requests.get(id)) await respondApproval(sessionId, id, approving);
      }
      break;
    }
    case 'approval-group': {
      const id = actionTask(element)?.id ?? state.sessionId;
      reviewedApprovalBatches.delete(id);
      visibleApprovalRows.delete(id);
      if (!approvalGroupsOpen.delete(id)) approvalGroupsOpen.add(id);
      renderApprovalBar(); btwPanel.refresh();
      break;
    }
    case 'suggest': { const prompt = promptField(); if (prompt) { prompt.value = element.dataset.text!; prompt.dispatchEvent(new Event('input', { bubbles: true })); prompt.focus(); } break; }
  }
}
mountExternalLinks(document, url => openExternalUrl(url), report);
document.addEventListener('keydown', event => {
  if (event.repeat && (event.key === 'Enter' || event.key === ' ') && event.target instanceof Element
    && event.target.matches('[data-action="approval-allow-all"]')) event.preventDefault();
}, { capture: true });
document.addEventListener('scroll', event => {
  const target = event.target;
  if (!(target instanceof HTMLElement) || !target.matches('.approval-list, .approval-full')) return;
  const list = target.closest('.approval-list');
  if (!list) return;
  const sessionId = actionTask(list)?.id ?? state.sessionId;
  recordApprovalReview(sessionId, list);
}, { capture: true });
document.addEventListener('click', event => {
  const button = (event.target as Element | null)?.closest<HTMLButtonElement>('[data-shared-action]');
  if (!button || !state.sharedChannelId) return;
  const action = button.dataset.sharedAction;
  if (action === 'reassign-toggle') { const menu = button.nextElementSibling as HTMLElement | null; if (menu) { menu.hidden = !menu.hidden; button.setAttribute('aria-expanded', String(!menu.hidden)); } return; }
  const channelId = state.sharedChannelId, messageId = button.dataset.message;
  if (action === 'earlier') {
    const history = button.closest<HTMLElement>('.bc-history');
    state.sharedChannelLimits.set(channelId, (state.sharedChannelLimits.get(channelId) ?? CHANNEL_PAGE) + CHANNEL_PAGE);
    button.disabled = true;
    if (history) state.sharedChannelFromBottom = history.scrollHeight - history.scrollTop;
    run(refreshSharedChannel(channelId));
    return;
  }
  if (action === 'stop') run(call('bot_shared_channel_stop', { channelId }).then(() => refreshSharedChannel(channelId)).catch(error => notifyError(errorText(error))));
  else if (action === 'continue' && messageId) run(call('bot_shared_channel_continue', { channelId, messageId }).then(() => refreshSharedChannel(channelId)).catch(error => notifyError(errorText(error))));
  else if (action === 'reassign' && messageId && button.dataset.bot) run(call('bot_shared_channel_reassign', { channelId, messageId, botId: button.dataset.bot }).then(() => refreshSharedChannel(channelId)).catch(error => notifyError(errorText(error))));
});
document.addEventListener('click', event => { const target = event.target as Element; if (target.closest('.markdown,.streaming-content,.message-content') && !target.closest('.message-attachments')) return; const element = target.closest<HTMLElement>('[data-action]'); if (!element || element instanceof HTMLButtonElement && element.disabled) return; event.preventDefault(); run(action(element.dataset.action!, element)); });
document.addEventListener('click', event => {
  const button = (event.target as Element).closest<HTMLButtonElement>('[data-failover]');
  if (!button || button.disabled) return;
  const card = button.closest<HTMLElement>('.bot-failover'), sessionId = card?.dataset.failoverSession;
  const action = button.dataset.failover;
  if (!card || !sessionId || !botFailovers.has(sessionId) || (action !== 'send' && action !== 'wait')) return;
  event.preventDefault(); button.disabled = true;
  const always = card.querySelector<HTMLInputElement>('[data-failover-always]')?.checked ?? false;
  run((async () => {
    try {
      botFailoverErrors.delete(sessionId);
      await call('bot_failover_decide', { sessionId, action, always });
      botFailovers.delete(sessionId);
      if (state.sessionId === sessionId) renderComposer();
    } catch (error) {
      botFailoverErrors.set(sessionId, errorText(error));
      if (state.sessionId === sessionId) renderComposer();
      if (button.isConnected) button.disabled = false;
    }
  })());
});
document.addEventListener('submit', event => {
  const form = event.target as HTMLFormElement; event.preventDefault();
  if (form.id === 'shared-channel-composer' && state.sharedChannelId) {
    const channelId = state.sharedChannelId, text = String(new FormData(form).get('text') ?? '').trim();
    if (!text) return;
    state.drafts.delete(channelDraftKey(channelId));
    const channel = state.sharedChannelDetail;
    const recipients = (channel?.memberIds ?? []).filter(id => {
      const name = sidebarBots.find(bot => bot.id === id)?.name;
      return Boolean(name && new RegExp(`(?:^|\\s)@${name.replace(/[.*+?^${}()|[\\]\\]/g, '\\$&')}(?=$|\\s|[^\\p{L}\\p{N}_])`, 'iu').test(text));
    }).slice(0, 2);
    state.sharedChannelPosting.add(channelId); renderComposer();
    // A failed post goes back to its own channel's draft, unless something new was typed there.
    run(call('bot_shared_channel_post', { channelId, text, ...(recipients.length ? { recipients } : {}) }).then(() => { state.sharedChannelPosting.delete(channelId); return refreshSharedChannel(channelId); }).catch(error => {
      state.sharedChannelPosting.delete(channelId);
      if (!state.drafts.get(channelDraftKey(channelId))?.trim()) state.drafts.set(channelDraftKey(channelId), text);
      notifyError(errorText(error));
      if (channelId === state.sharedChannelId) renderComposer();
    }));
    return;
  }
  if (form.id === 'composer') { submitPrompt(false); return; }
  const data = new FormData(form); const submitter = form.querySelector<HTMLButtonElement>('button:not([type="button"])'); if (submitter) submitter.disabled = true;
  run((async () => {
    try {
      if (form.id === 'board-task-form') { await saveBoardTaskForm(form, data); }
      else if (form.id === 'open-project-form') {
        const path = String(data.get('path') || '').trim(); if (!path) return; await addProject(path, form);
      } else if (form.id === 'rename-form') { const title = String(data.get('title') || '').trim(); if (!title) return; await call('update_session', { attended: true, sessionId: form.dataset.sessionId || state.sessionId, title }); closeModal(); await reloadSessions(); }
      else if (form.id.startsWith('worktree-')) { await worktrees.submit(form, data); }
      else if (form.id.startsWith('github-')) { await github.submit(form, data); }
      else if (form.id === 'commit-form') { const message = document.querySelector<HTMLTextAreaElement>('#commit-message')!.value.trim(); if (!message) { notify('Enter a commit message.'); return; } const result = await call<string>('git_commit', { ...workspaceContext(), message, attended: true }); await refreshInspector(); notify(result || 'Changes committed'); }
    } finally { if (submitter?.isConnected) submitter.disabled = false; }
  })());
});
document.addEventListener('input', event => {
  const input = event.target as HTMLInputElement;
  if (input.id === 'command-query') renderCommands(input.value);
  if (input.id === 'prompt') {
    // App commands dispatch a plain Event after replacing text and can fit it in the same task.
    const editing = event.isTrusted || event instanceof InputEvent;
    if (!editing) pendingPromptResize = undefined;
    resizePrompt(false, editing);
    if (input.dataset.sessionId && !deletedSessions.has(input.dataset.sessionId)) state.drafts.set(input.dataset.sessionId, input.value);
  }
  if (input.id === 'shared-channel-prompt' && state.sharedChannelId) state.drafts.set(channelDraftKey(state.sharedChannelId), input.value);
  if (input.id === 'sidebar-filter') { state.query = input.value; renderNavigation(); }
});
document.addEventListener('scroll', event => {
  if (!state.sharedChannelId) return;
  const history = (event.target as Element | null)?.closest?.('.bc-history') as HTMLElement | null;
  if (history) { state.sharedChannelScrollTop = history.scrollTop; state.sharedChannelAtBottom = history.scrollHeight - history.clientHeight - history.scrollTop < 32; }
}, true);
document.addEventListener('change', event => {
  const input = event.target as HTMLInputElement;
  if (input.id === 'daily-wallpapers') { wallpapers.setEnabled(input.checked); document.querySelector('.settings-wallpapers')?.toggleAttribute('hidden', !input.checked); }
  if (input.id === 'turn-checks') turnChecksSetEnabled(input.checked);
  // A switch toggles natively (the data-action click path cancels the default), then saves.
  if (input.classList.contains('limit-resume-switch')) run(limitAction('limit-resume-at-reset', input));
  if (input.id === 'compact-mode') { document.body.classList.toggle('compact', input.checked); localStorage.setItem('pandacode.compact', String(input.checked)); }
  if (input.id === 'expand-tool-activity') {
    localStorage.setItem('pandacode.activityExpanded', String(input.checked));
    document.querySelectorAll<HTMLDetailsElement>('.turn-activity:not(.live-activity), .tool-group:not(.is-steps .tool-group)').forEach(group => { group.open = input.checked; });
  }
});
mountTextUndo();
document.addEventListener('keydown', event => {
  if (!(event.metaKey || event.ctrlKey) || event.shiftKey || event.altKey || isImeKey(event) || event.defaultPrevented || event.code !== 'KeyB' || state.view !== 'conversation' || dialogEl().open) return;
  event.preventDefault(); event.stopPropagation(); toggleSidebar();
}, true);
const threadFind = createThreadFind({
  pane: () => document.querySelector<HTMLElement>('.conversation-pane'),
  // Find asks for the transcript before each search: a query the reader gave this thread draws down to its newest
  // older match, and a closed tool whose details match draws its body so the match can be found.
  transcript: query => {
    const transcript = document.querySelector<HTMLElement>('#transcript');
    if (query) { transcriptView.showForFind(query); if (transcript) fillMatchingToolBodies(transcript, query, state.messages, (message, text) => findCounts.count(message, text, true)); }
    return transcript;
  },
  older: query => transcriptView.olderMatches(query),
  settled: () => transcriptView.countsSettled(),
  extend: (query, all, done) => transcriptView.extendFind(query, all, done),
  release: () => { stickToBottom = false; },
  openReply: keepReplyOpen,
  restoreFocus: () => promptField()?.focus(),
});
// Capture, so the thread is noted before the bar's own handler searches.
const noteFind = (): void => { finishPendingDraftOpen(); transcriptView.noteFind(state.sessionId); };
document.addEventListener('input', event => { if ((event.target as Element).matches?.('.thread-find input')) noteFind(); }, true);
document.addEventListener('keydown', event => { if (event.key === 'Enter' && (event.target as Element).matches?.('.thread-find input')) noteFind(); }, true);
document.addEventListener('click', event => { if ((event.target as Element).closest?.('.thread-find [data-find-step]')) noteFind(); }, true);
document.addEventListener('keydown', event => {
  // IME conversions own their keys; letter shortcuts otherwise follow the physical layout.
  if (event.defaultPrevented || isImeKey(event)) return;
  const command = (event.metaKey || event.ctrlKey) && !event.altKey;
  if (!command && !event.altKey && (event.key.length === 1 || event.key === 'Backspace' || event.key === 'Delete') && (event.target as HTMLElement | null)?.id === 'prompt') return;
  const dialog = dialogEl();
  // Escape during a cold Full View open (the Studio module still loading) cancels it at once.
  if (event.key === 'Escape' && !dialog.open && design.cancelColdOpen()) { event.preventDefault(); return; }
  // Full View owns Escape before Stop: with focus outside the Studio (plain Studio text, an inspector tab) it clears or
  // leaves Full View, and never stops a run the reader cannot see.
  // Settings opened but its module is still loading (no view yet to take Escape): Escape cancels that open at once,
  // so the page never sits in `settings-open` with Escape neither closing Settings nor reaching Full View.
  if (event.key === 'Escape' && !dialog.open && settingsOpening && !settingsView && $('.workspace').classList.contains('settings-open')) { event.preventDefault(); closeSettings(); return; }
  // Settings over Full View takes the first Escape (closing Settings below); Full View keeps the next one.
  if (event.key === 'Escape' && !dialog.open && !$('.workspace').classList.contains('settings-open') && design.handleFullEscape(event.target)) { event.preventDefault(); return; }
  if (command && event.code === 'KeyK') { event.preventDefault(); showCommands(); return; }
  if (dialog.open) {
    if (dialog.classList.contains('command-dialog') && ['ArrowUp', 'ArrowDown', 'Enter'].includes(event.key) && !isImeKey(event)) {
      event.preventDefault(); const buttons = [...dialog.querySelectorAll<HTMLButtonElement>('#command-results button')]; const current = buttons.findIndex(b => b.classList.contains('command-selected'));
      if (event.key === 'Enter') buttons[Math.max(current, 0)]?.click(); else { buttons[current]?.classList.remove('command-selected'); const index = (current + (event.key === 'ArrowDown' ? 1 : -1) + buttons.length) % buttons.length; buttons[index]?.classList.add('command-selected'); buttons[index]?.scrollIntoView({ block: 'nearest' }); }
    }
    return;
  }
  if (event.key === ' ' && !command && !event.altKey && !event.shiftKey && !isImeKey(event)) {
    const summary = (event.target as Element).closest<HTMLElement>('details[data-account-switch] > summary');
    if (summary) {
      // Moving the retained notice at handoff cancels WebKit's delayed native Space activation.
      event.preventDefault(); if (!event.repeat) summary.click(); return;
    }
  }
  // ⌘F finds in the open thread; ⌘G and ⇧⌘G step through its matches.
  // Full View covers the thread: its find bar and terminal stay shut rather than open hidden underneath.
  if (command && !event.shiftKey && event.code === 'KeyF') { if (session() && transcriptVisible() && !design.isFullView()) { event.preventDefault(); noteFind(); threadFind.open(); } return; }
  if (command && event.code === 'KeyG' && threadFind.isOpen()) { event.preventDefault(); noteFind(); threadFind.step(event.shiftKey ? -1 : 1); return; }
  if (sidebarShortcut(event)) return;
  if (command && event.code === 'KeyN') { event.preventDefault(); if (state.view === 'board') showBoardTaskForm(); else run(createTask()); }
  else if (command && event.code === 'KeyJ') { event.preventDefault(); if (!design.isFullView()) run(toggleTerminal()); }
  else if (command && event.code === 'Comma') { event.preventDefault(); run(showSettings()); }
  else if (command && event.shiftKey && event.code === 'KeyB') { event.preventDefault(); toggleInspector(); }
  else if (command && !event.shiftKey && event.code === 'Backslash') { event.preventDefault(); toggleThreadPane(); }
  else if (event.key === 'Enter' && (caretPark.keyTarget(event) as HTMLElement | null)?.id === 'prompt' && !event.shiftKey && !isImeKey(event)) {
    event.preventDefault();
    submitPrompt(event.metaKey || event.ctrlKey);
  }
  else if (event.key === 'Enter' && (event.target as HTMLElement).id === 'shared-channel-prompt' && !event.shiftKey && !isImeKey(event)) { event.preventDefault(); (event.target as HTMLTextAreaElement).form?.requestSubmit(); }
  else if (event.key === 'Enter' && (event.target as HTMLElement).classList.contains('queue-edit') && (event.metaKey || event.ctrlKey) && !isImeKey(event)) { event.preventDefault(); run(saveQueueEdit(actionTask(event.target as HTMLElement))); }
  // A toast the reader is in, or an urgent one (danger, Undo) that just appeared, takes Escape before Settings, the board panel and Stop do.
  else if (event.key === 'Escape' && toastVisible($('#toast')) && escapeClosesToast({ visible: true, focusInToast: $('#toast').contains(document.activeElement), urgent: $('#toast').hasAttribute('data-danger') || Boolean(toastUndo), shownAt: toastShownAt, now: Date.now(), blocked: escapeTaken(event) })) { event.preventDefault(); dismissToast(); }
  else if (event.key === 'Escape' && settingsView && !event.defaultPrevented && !dialogEl().open && !document.querySelector('.floating-menu')) { event.preventDefault(); closeSettings(); }
  else if (event.key === 'Escape' && state.view !== 'conversation' && state.boardPanel && !event.defaultPrevented) { event.preventDefault(); closeMenus(); state.boardPanel = false; renderBoardView(); }
  else if (event.key === 'Escape' && (event.target as Element).closest?.('.composer-steer-bar, #approval-bar') && !event.defaultPrevented) { event.preventDefault(); promptField()?.focus({ preventScroll: true }); }
  else if (event.key === 'Escape' && isRunning() && !terminalPanel.open && !event.defaultPrevented) { event.preventDefault(); if (session()) run(stopTask(session()!)); }
  // Last, so menus, dialogs, the composer and Stop keep Escape; it only closes a toast nothing else wanted it for. A lasting
  // notice (the crash notice) closes by Escape only with focus in it (toast-keys.ts).
  else if (event.key === 'Escape' && toastVisible($('#toast')) && !$('#toast').classList.contains('toast-dismissible') && !escapeTaken(event)) { event.preventDefault(); dismissToast(); }
});
/** `:popover-open` is WebKit 17+ (macOS 12's WKWebView throws a SyntaxError on it): the first query that throws switches
 * to any `[popover]` that has a box, so no caller (Escape, the caret park) ever sees the error. */
let openPopoverSelector = '[popover]:popover-open';
function popoverOpen(): boolean {
  let nodes: NodeListOf<Element>;
  try { nodes = document.querySelectorAll(openPopoverSelector); } catch { nodes = document.querySelectorAll(openPopoverSelector = '[popover]'); }
  return [...nodes].some(node => node.getClientRects().length > 0);
}
/** Escape belongs to something else: a handler already took it, an IME is composing, or a dialog or menu is open. */
function escapeTaken(event: KeyboardEvent): boolean {
  return event.defaultPrevented || isImeKey(event) || Boolean(dialogEl().open) || Boolean(document.querySelector('.floating-menu')) || popoverOpen();
}
let dialogBackdropPressed = false;
function outsideDialog(event: MouseEvent): boolean {
  const dialog = event.currentTarget as HTMLDialogElement, rect = dialog.getBoundingClientRect();
  return event.target === dialog && (event.clientX < rect.left || event.clientX > rect.right || event.clientY < rect.top || event.clientY > rect.bottom);
}
dialogEl().addEventListener('pointerdown', event => { dialogBackdropPressed = outsideDialog(event); });
dialogEl().addEventListener('click', event => { if (dialogBackdropPressed && outsideDialog(event)) closeModal(); dialogBackdropPressed = false; });
dialogEl().addEventListener('close', disposeSettingsViews);
dialogEl().addEventListener('cancel', () => { closeMenus(); openingProjectForTask = undefined; });
// Narrowing closes the docked inspector, but never ejects Design Full View (it covers the workspace at any width);
// its return state is kept and applied when Full View ends.
window.matchMedia('(max-width: 920px)').addEventListener('change', event => { if (event.matches && !design.isFullView()) { state.inspector = false; renderInspector(); } });
document.addEventListener('paste', event => { if ((event.target as HTMLElement | null)?.id === 'prompt' && !dialogEl().open) attachments.handlePaste(event); });
attachments.installDropZone(() => document.querySelector('#composer-area'));
installTooltips();
// Settings views render asynchronously into the dialog; fold their sublines as they land.
new MutationObserver(() => compactSublines(document.querySelector('#dialog')!)).observe(document.querySelector('#dialog')!, { childList: true, subtree: true });
window.addEventListener('focus', renderNavigation);
document.addEventListener('visibilitychange', () => {
  reportVisibleSessions();
  renderNavigation();
  if (!document.hidden) {
    // The threads shown again take their live text in observeThreadViews (refreshVisibleLive).
    renderHeader(); renderStream();
  }
  updateWorkTimer();
});
if (localStorage.getItem('pandacode.compact') === 'true') document.body.classList.add('compact');
// Material file icons arrive in a lazy chunk and have light-theme variants; markup is baked at render time.
// A full render() here would close open menus mid-click; other icon spots pick the icons up on their next render.
function refreshFileIcons(): void { if (state.inspector && state.inspectorTab === 'files' && !state.selectedFile) renderInspector(); }
/** Read before anything else marks this page alive. */
const windowDied = windowContentDied(localStorage);
// Startup work the first painted thread does not need waits until it has painted (src/boot-replay.ts).
const { afterBootPaint, flushBootWorkAfterPaint } = createBootWork(report);
afterBootPaint(() => {
  run(Promise.allSettled([loadCouncil(), loadDesignMode(), loadTokenSaver(), loadWorktrees()]).then(() => {
    afterTypingQuiet(refreshStartupComposerControls, typingSessionWait());
  }));
});
afterBootPaint(() => loadDesignHost().then(host => { host.queueOpenBoardSync(); return host.syncThreadTab(); }).catch(featureUnavailable('Design Studio', undefined)), true);
afterBootPaint(() => import('./local-monitor-hud').then(({ mountLocalMonitorHud }) => mountLocalMonitorHud(document.querySelector<HTMLElement>('#local-monitor-hud-host')!, { openSettings: () => showSettings('local-models') })).catch(featureUnavailable('Local monitor', undefined)), true);
afterBootPaint(() => Promise.allSettled([loadSlashCommands(), loadFileMentions(), loadSubagents()]), true);
afterBootPaint(() => sky.ready().catch(skyFailed));
if (nativeDesktop && /Mac/i.test(navigator.platform)) afterBootPaint(() => import('./native-composer').then(module =>
  module.default(submitPrompt, createTask, caretPark.schedule, state, voiceDictation, deletedSessions, report,
    paths => { void attachments.attachPaths(paths, 'unknown', false).catch(report); })));
afterBootPaint(() => {
  void import('./overlay-client').then(launcher => {
    syncOverlayContext = launcher.syncOverlayContext;
    if (pendingOverlayContext) syncOverlayContext(pendingOverlayContext);
    pendingOverlayContext = undefined;
  }).catch(featureUnavailable('Launcher context', undefined));
});
afterBootPaint(() => {
  void import('./thread-scroll-indicator').then(({ mountThreadScrollIndicator }) => {
    scrollIndicator = mountThreadScrollIndicator({
      pane: $('.conversation-pane'), scroller: transcriptScroller, composer: $('#composer-area'), workspace: $('.workspace'),
      getSnapshot: () => scrollSnapshot(),
      following: () => stickToBottom,
      jumpToTurn: (targetId, { viaKeyboard }) => jumpToTurn(targetId, viaKeyboard),
      jumpToLatest: ({ viaKeyboard }) => jumpToLatest(viaKeyboard),
      loadEarlier: () => { void loadEarlierTurns(); },
    });
    scrollIndicator.sync();
  }).catch(featureUnavailable('Thread scroll indicator', undefined));
});

let bootProviderDiscovery: Promise<void> | undefined;
function refreshStartupComposerControls(): void {
  // Fill only the missing controls. Keep the live prompt, menu anchors and focused controls in place.
  const task = session(), tools = document.querySelector('#composer .composer-tools');
  if (!task || !tools || !transcriptVisible()) return;
  const councilButton = tools.querySelector('.composer-council-button');
  const designModeButton = tools.querySelector('.composer-design-mode-button');
  if (!tools.querySelector('.composer-saver-button')) {
    const before = councilButton ?? designModeButton;
    (before ?? tools).insertAdjacentHTML(before ? 'beforebegin' : 'beforeend', tokenSaver.button(task.id));
  }
  if (!councilButton && !task.remoteDevice) {
    (designModeButton ?? tools).insertAdjacentHTML(designModeButton ? 'beforebegin' : 'beforeend', council.button(task.id));
  }
  if (!designModeButton && designModeAvailable(task)) {
    tools.insertAdjacentHTML('beforeend', designMode.button(task.id));
  }
  council.sync(task.id);
  designMode.sync(task.id);
  const bar = document.querySelector('#composer-context:empty');
  if (bar) bar.outerHTML = contextBarHtml(task, newTaskView());
  trayStateChanged();
}
function scheduleBootWorkAfterPaint(): void {
  // A fast New task can need the harness list while an optional job is still loading.
  bootProviderDiscovery ??= afterNextPaint().then(discoverBootProviders).catch(report);
  flushBootWorkAfterPaint();
}

let wakeupsStarted: Promise<void> | undefined;
function startWakeups({ initWakeups, scheduledTrace }: Awaited<ReturnType<typeof loadWakeups>>): Promise<void> {
  return wakeupsStarted ??= initWakeups({
    sessionId: () => isPendingDraft(state.sessionId) ? '' : state.sessionId, showChoices, notify, report, changed: scheduleNavigation,
    openSettings: intent => run(showSettings('schedules', intent)),
  }).then(() => {
    // Saved wake-up messages can paint before their markers are available.
    if (state.messages.some(message => message.role === 'user' && scheduledTrace(message.content))) renderTranscript(true);
  }).catch(report);
}
function openWakeComposer(anchor: HTMLElement, sessionId: string): void {
  const generation = state.generation;
  run(loadWakeups().then(wakeups => {
    if (generation !== state.generation) return;
    // initWakeups sets up the controls immediately, then listens and loads saved schedules.
    void startWakeups(wakeups);
    wakeups.openWakeComposer(liveAnchor(anchor) ?? $('#composer-area'), sessionId);
  }));
}
/** Listeners nothing on the first frame depends on (panels, bots, models): registered once the workspace is drawn, so
 *  none of their requests goes ahead of the first read. */
let listenedAfterBoot = false;
function listenAfterBoot(): void {
  if (listenedAfterBoot) return;
  listenedAfterBoot = true;
  // An agent booted or asked to show a simulator: bring the panel forward.
  // An agent started or asked to show a VM: bring the panel forward.
  // A panel the desktop pops (show) stays on the desktop; browser tabs only refresh what they show.
  run(subscribe('vm-changed', event => { if (!webMode && event && !Array.isArray(event) && event.show) openInspectorTab('vm', false); void vmPanel?.refresh(); }).then(() => undefined));
  run((subscribe as (name: string, callback: (event: DesignChange | null) => void) => Promise<() => void>)('design-changed', event => {
    design.changed(event);
    if (event?.kind === 'comments' || event?.kind === 'canvas') return;
    const source = event?.sessionId ? taskOf(event.sessionId) : undefined;
    const active = session();
    if (event?.sessionId) refreshDesignTeam(event.sessionId);
    if (active && active.id !== event?.sessionId
      && (!event?.projectId || active.projectId === event.projectId)
      && (!source || (source.projectId === active.projectId && source.worktreePath === active.worktreePath))) refreshDesignTeam(active.id);
  }).then(() => undefined));
  run(subscribe('agent-event', (event: AgentEvent) => {
    if (event.kind !== 'done') return;
    if (event.sessionId !== state.sessionId) {
      // Plain file tools send no design-changed event. Refresh cards and any Studio showing this checkout.
      const finished = state.sessions.find(task => task.id === event.sessionId);
      if (finished?.projectId) refreshBoardEmbeds(undefined, finished.projectId);
      if (finished && finished.projectId === state.projectId && (finished.worktreePath ?? '') === (session()?.worktreePath ?? '')) {
        design.refresh();
        void design.syncThreadTab();
      }
      return;
    }
    design.refresh();
    // Boards edited by plain file tools, git or a turn revert send no design-changed: redraw cards and the tab.
    refreshBoardEmbeds(undefined, state.projectId);
    void design.syncThreadTab();
    progressPip?.refresh(event.sessionId);
    if (document.hasFocus()) markTraySeen(event.sessionId);
  }).then(() => undefined));
  // The menu bar item is the desktop's: a connected browser tab never follows it to another task.
  // Main holds a menu bar selection until this listener is on (`tray_listener_ready`). While the task list loads,
  // a newer menu bar, launcher or dock pick or a manual thread or project switch supersedes the pending selection. The open thread
  // closing by itself (deleted, vanished) does not.
  if (!webMode) run((subscribe as (name: string, callback: (event: unknown) => void) => Promise<() => void>)('tray-open-session', event => {
    if (!event || typeof event !== 'object') return;
    // Only a held pick carries its click time. A live one counts from its arrival, like every page action.
    const { sessionId, at = Date.now() } = event as { sessionId?: unknown; at?: unknown };
    if (typeof sessionId !== 'string' || !sessionId.trim() || typeof at !== 'number' || !Number.isSafeInteger(at) || at <= 0) return;
    run(openTrayPick(sessionId, at));
  }).then(() => call('tray_listener_ready').catch(error => console.warn('Could not report tray listener readiness', error))));
  run((subscribe as (name: string, callback: (event: { sessionId?: string } | null) => void) => Promise<() => void>)('progress-changed', event => progressPip?.refresh(event?.sessionId)).then(() => undefined));
  run((subscribe as (name: string, callback: typeof onColabRuntime) => Promise<() => void>)('colab-runtime', onColabRuntime).then(() => undefined));
  run(subscribe('simulator-changed', event => { if (!webMode && event?.show) openInspectorTab('simulator', false); void simulatorPanel?.refresh(); }).then(() => undefined));
  run(subscribe('bots-changed', () => run((async () => { botProjectsLoad = reloadBotProjects(); await botProjectsLoad; botsView?.refresh(); })())).then(() => undefined));
  run(subscribe('bot-shared-channel-changed', event => { run(reloadBotProjects(false)); if (state.sharedChannelId && (!event?.channelId || event.channelId === state.sharedChannelId)) void refreshSharedChannel(); }).then(() => undefined));
  run(subscribe('bot-messages-changed', () => {
    botThreadMetaLoaded.clear();
    const bot = botForThread();
    if (bot && state.sessionId) void refreshBotThreadMeta(bot, state.sessionId, true);
  }).then(() => undefined));
  run(subscribe('bot-notification', event => { if (event?.text) notify(String(event.text).replace(/\s+/g, ' ').slice(0, 160)); }).then(() => undefined));
  run(subscribe('bot-failover', (ask: FailoverAsk) => {
    if (!ask?.sessionId) return;
    botFailovers.set(ask.sessionId, ask);
    if (state.sessionId === ask.sessionId) renderComposer();
  }).then(() => undefined));
  run(subscribe('bot-model-switch', (event: { botId?: string; at?: number; text?: string; detail?: Record<string, unknown> }) => {
    const sessionId = typeof event?.detail?.sessionId === 'string' ? event.detail.sessionId : '';
    const bot = sidebarBots.find(item => item.id === event?.botId);
    if (!sessionId || !bot) return;
    const activity: BotActivity = { id: Number(event.at) || Date.now(), kind: 'model-switch', summary: event.text ?? '', detail: event.detail ?? {}, at: Number(event.at) || Date.now() };
    botSwitches.set(sessionId, mergeBotSwitches(botSwitches.get(sessionId) ?? [], [activity]));
    if (state.sessionId === sessionId) renderTranscript(true);
    void refreshBotThreadMeta(bot, sessionId, true);
  }).then(() => undefined));
  run(subscribe('bot-pairing', event => { if (event?.code) notify(`${event.senderName || 'Someone'} wants to talk to a bot. Approve code ${event.code} in Bots.`, undefined, { important: true }); }).then(() => undefined));
  run(subscribe('provider-models-changed', event => invalidateModels(event.provider)).then(() => undefined));
  run(subscribe('local-models-changed', ({ reason }) => {
    if (!['install', 'installed', 'remove', 'removed', 'host', 'hostSaved', 'hostDeleted', 'hostTested', 'discovery', 'inventory', 'catalog', 'runtime'].includes(reason)) return;
    invalidateModels('local');
    modelPickerCleanup?.refreshLocal();
    if (session()?.provider === 'local') run(loadModels('local'));
  }).then(() => undefined));
  run(subscribe('local-monitor-open-settings', () => run(showSettings('local-models'))).then(() => undefined));
}
type OverlayTask = { sessionId: string; workerId?: string; subagentId?: string };
let overlayReady = false, queuedOverlayTask: OverlayTask | undefined, pendingDeepLink: Promise<string | null> | undefined;
async function openTrayPick(id: string, at: number): Promise<void> {
  if (!superseded(at)) return openPickedSession(id, beginOpen(undefined, at), 'tray');
  // Too late to win now, but it still comes back if everything pressed after it is refused.
  const request = ++openCount, later = openTurns.findIndex(turn => turn.at > at);
  openTurns = [...openTurns.slice(0, later), { request, at, open: () => openPickedSession(id, request, 'tray') }, ...openTurns.slice(later)];
}
function openPickedSession(id: string, request: number, source: 'tray' | 'overlay', opened?: () => Promise<void>, listed = false): Promise<void> {
  queuedOverlayTask = undefined;
  return settleOpen(request, async () => {
    if ((source === 'overlay' && !listed) || !taskOf(id)) {
      let listing = reloadSessions();
      for (;;) {
        await listing;
        if (deletedSessions.has(id)) return;
        if (request !== overlayOpenRequest) { holdOpen(request, () => openPickedSession(id, request, source, opened, true)); return; }
        if (taskOf(id)) break;
        if (!sessionsListDiscarded) return;
        // Deletion invalidated the listing. Join the replacement from sessions-changed if it already exists.
        listing = sessionsTrailing ?? sessionsLoading ?? reloadSessions();
      }
    }
    if (deletedSessions.has(id)) return;
    if (source === 'overlay' && state.view !== 'conversation') state.boardPanel = true;
    await selectSession(id, true, undefined, 'pick');
    await opened?.();
  });
}
async function openOverlayTask(event: OverlayTask, request = beginOpen()): Promise<void> {
  await openPickedSession(event.sessionId, request, 'overlay', async () => {
    if (request !== overlayOpenRequest || state.sessionId !== event.sessionId) return;
    const generation = state.generation;
    subagents.close(false); architectView?.close();
    if (event.workerId) {
      const view = await ensureArchitectView();
      if (request !== overlayOpenRequest || generation !== state.generation) return;
      await view.openWorker(event.workerId, event.subagentId);
    } else if (event.subagentId) {
      await subagents.showAgent(event.subagentId);
    }
  });
}
/** Feature wiring for the startup window and the jobs deferred until the first paint. */
function wireStartupFeatures(listening: Promise<unknown>[]): void {
  listening.push(subscribe('open-task', event => { if (event?.sessionId) run(openThread(event.sessionId, true)); }));
  // Follow-up changes are shared across clients. On the host, an idle, unheld task sends right away.
  listening.push(subscribe('queue-changed', payload => run((async () => {
    const id = payload?.sessionId; if (!id || deletedSessions.has(id)) return;
    const lastHoldSeq = queueHoldServerSeq.get(id);
    const staleHold = typeof payload.holdSeq === 'number' && lastHoldSeq !== undefined && payload.holdSeq <= lastHoldSeq;
    if (!staleHold && typeof payload.held === 'boolean') {
      if (typeof payload.holdSeq === 'number') queueHoldServerSeq.set(id, payload.holdSeq);
      queueHoldVersion.set(id, ++queueClock);
      if (payload.held) state.queueHolds.set(id, asHoldReason(payload.reason));
      else state.queueHolds.delete(id);
    }
    const seq = ++queueClock;
    queueListVersion.set(id, seq);
    const entries = await call<QueuedMessage[]>('queue_list', { sessionId: id });
    if (queueListVersion.get(id) !== seq || deletedSessions.has(id)) return;
    setQueue(id, entries);
    if (id === state.sessionId) renderComposer();
    if (staleHold || payload.held !== true) await dispatchQueue(id);
  })())));
  afterBootPaint(() => call<import('./connections').ConnectionSnapshot>('connections_list').then(onNamedConnections));
  afterBootPaint(ensureDefaultTeam);
  window.addEventListener(TEAM_MODE_EVENT, () => {
    if (modelPickerCleanup?.taskId) closeModelPicker();
    if (session()) renderComposer();
  });
  // Computer use's UI loads off the startup bundle. Computer tool rows drawn before they register (generic rows) are drawn again.
  const taskTitle = (id: string) => state.sessions.find(task => task.id === id)?.title;
  // Computer tool rows load their wording on first sight in any mode (web tab, non-Mac viewer, Mac with computer use off).
  whenComputerDrawn(() => void import('./tool-trace-computer').then(trace => {
    useComputerTrace(trace); renderTranscript(true);
  }).catch(error => console.error('Computer tool rows unavailable.', error)));
  // Native macOS desktop only (a web-access tab's host never answers computer_status): after first paint the lazy
  // app-mention-search chunk reads the status and loads the prompts (computer-ui) when needed.
  if (computerUseHost) afterBootPaint(() => import('./app-mention-search').then(search => search.startComputerUse({
    taskTitle, notifyError, importUi: () => import('./computer-ui'),
    loaded: trace => { useComputerTrace(trace); if (computerDrawnEarly()) renderTranscript(true); },
  })).catch(error => console.warn('Computer use unavailable.', error)));
  // The stop hotkey or the menu bar's Stop computer actions: prompts close on their own, so say it worked.
  afterBootPaint(() => subscribe('computer-stopped' as 'sessions-changed', () => notify('Stopped computer actions. Always-allowed apps will ask again.')));
  // A dropped or lagged event stream may have missed anything: reload the list, the open thread and its queue.
  if (webMode) window.addEventListener('pandacode:web-resync', event => run(webResync(event as CustomEvent<{ viewerId: string | null }>)));
  // `pandacode --port` run while this app is open starts web access here instead of a second app. Only the desktop
  // window says so (the preview listens too, for its tests): remote browser tabs did not run the command.
  // Registered once the first thread has painted: the command is run while the app is already open.
  if (!webMode) {
    afterBootPaint(() => subscribe('web-server-cli-started' as 'web-server-changed', event => run(webServerCliStarted(event))));
    afterBootPaint(() => subscribe('web-server-cli-failed' as 'web-server-changed', (event: { error?: unknown } | null) => notifyError(typeof event?.error === 'string' && event.error.trim() ? event.error : 'Could not start web access.')));
  }
  // Other computers and cloud machines only fill menus: asked once the first thread has painted (afterBootPaint).
  afterBootPaint(() => Promise.all([initRemote().catch(report), initCloudAgents().catch(report)]), true);
  // Machine orchestration, bots, wake-ups and agent UI actions draw nothing the first thread needs: they start once it
  // has painted, so none of their requests goes ahead of bootstrap_state.
  afterBootPaint(() => loadOrchestration().then(({ initOrchestration }) => initOrchestration({ call, listen: (name, callback) => (subscribe as (name: string, callback: (event: any) => void) => Promise<() => void>)(name, callback), notify, notifyError, modal, closeModal, openSession: id => run(selectSession(id, true)), sessionId: () => isPendingDraft(state.sessionId) ? '' : state.sessionId, running: () => isRunning(), visible: () => !$('.conversation-pane').hidden, title: id => taskOf(id)?.title })), true);
  // Dictation's keys, native events and saved preferences, behind the first frame (a press before then loads it at once).
  afterBootPaint(() => loadVoiceDictation().catch(featureUnavailable('dictation', undefined)), true);
  // Bots appear in the sidebar once loaded; startup does not wait for them. A bot's own thread opened at launch redraws
  // as the bot's once they are known.
  afterBootPaint(() => ensureBotProjects().then(() => { if (botForThread()) { renderTranscript(); renderComposer(); } }));
  // Wake-ups for the open thread and the sidebar's clocks; refreshed on schedules-changed.
  // Motion only when the user opens these: a remembered thread or a redraw restores them still.
  document.addEventListener('click', event => {
    const target = event.target as Element;
    target.closest('.turn-changes summary')?.parentElement?.setAttribute('data-opened', '');
    // schedules-thread.ts paints synchronously in its own click listener, so the body exists by the next frame.
    if (target.closest('[data-wake="expand"]')) requestAnimationFrame(() => { const body = document.querySelector<HTMLElement>('#wake-body'); if (body) settleUnfolded(body); });
  });
  // Not a late job: the open thread's wake-up strip changes the composer's height, so it lands before the optional loads.
  afterBootPaint(() => loadWakeups().then(startWakeups));
  // The launcher and Agents dock open a task in the desktop window; connected browser tabs keep their own.
  if (!webMode) {
    const subscribed = subscribe('overlay-open-task', event => {
      if (overlayReady) run(openOverlayTask(event));
      else { beginOpen(); queuedOverlayTask = event; }
    });
    listening.push(subscribed);
    if (nativeDesktop) pendingDeepLink = subscribed.then(() => call<string | null>('take_pending_deep_link')).catch(() => null);
  }
  // Agent UI actions drive the desktop window; a browser tab answering too would race it to resolve them.
  // Subscribed now, not after paint: an action the backend emits during boot has no replay and would be lost.
  if (!webMode) connectAgentUiActions(() => transcriptVisible() && !isPendingDraft(state.sessionId) ? state.sessionId : '', performAgentUiAction).catch(report);
  // The Changes view's module is fetched behind the first paint when the inspector is open to show it.
  afterBootPaint(() => state.inspector ? loadChangesModule().catch(() => undefined) : undefined);
}
/* Harnesses: `list_providers` answers at once (install state from path lookups, each version the cached one or ''), then
 * probes versions in the background and reports them with the `provider-versions` event. Until the list answers,
 * state.providers is the last launch's list (names, models and install state, PROVIDER_CATALOG_KEY), so names and
 * labels paint as before, and nothing judges what is installed: no "check your agent CLIs" note, no model discovery on a
 * stale answer. When it lands, labels refresh and the open thread's models load. */
const PROVIDER_CATALOG_KEY = 'pandacode.providerCatalog';
/** A choice (New task, New chat, a board task) waits this long for the real list before using the last launch's. */
const PROVIDER_CHOICE_WAIT_MS = 3_000;
/** Settings says "Checking…" for an installed harness with no version until `provider-versions` arrives, at most this long. */
const PROVIDER_VERSIONS_PATIENCE_MS = 60_000;
let providersKnown = false;
/** Set once the boot list is late (PROVIDER_CHOICE_WAIT_MS without an answer) or has failed: choices may then use the
 *  last launch's list, and drafts made from it are checked again when the real list lands (provisionalTasks). */
let providersOverdue = false;
let settleProviders: (providers: Provider[]) => void = () => {};
let failProviders: (error: Error) => void = () => {};
/** The real harness list, once `list_providers` or a Settings refresh has answered. Never the last launch's list:
 *  rejected only when every boot attempt failed before a Settings refresh answered. */
const providersReady = new Promise<Provider[]>((resolve, reject) => { settleProviders = resolve; failProviders = reject; });
providersReady.catch(() => undefined);
let markProvidersOverdue: () => void = () => {};
const providersOverdueNow = new Promise<void>(resolve => { markProvidersOverdue = () => { providersOverdue = true; resolve(); }; });
/** Tasks created from the last launch's list (the real one was late), checked again when the real list lands. */
const provisionalTasks = new Set<string>();
const provisionalCorrections = new Map<string, Promise<'ok' | 'missing' | 'stale'>>();
/** The list a choice can use right now: the real one, or the last launch's once the real one is overdue and the last
 *  launch's names an installed harness. */
/** The last launch's list names the default harness as installed: a New task can start from it at once (provisionally). */
function lastLaunchHasDefault(): boolean { return !providersKnown && state.providers.some(p => p.id === state.defaultProvider && p.installed); }
function providersForChoiceNow(): Provider[] | undefined {
  if (providersKnown) return state.providers;
  return providersOverdue && state.providers.some(p => p.installed) ? state.providers : undefined;
}
/** The harness list a choice relies on: the real one, waited for; the last launch's only when the real one has not
 *  answered within PROVIDER_CHOICE_WAIT_MS (or failed). Callers note `!providersKnown` afterwards to mark what they
 *  create as provisional. */
function providersForChoice(): Promise<Provider[]> | Provider[] {
  const now = providersForChoiceNow();
  if (now) return now;
  return Promise.race([providersReady, providersOverdueNow.then(() => providersForChoiceNow() ?? providersReady)]);
}
/** Marks a task made from the last launch's list, so the real list can correct its harness before its first Send.
 *  `provisional` is `!providersKnown` read before the create call was awaited: when the real list landed meanwhile, its
 *  correction pass has already run, so the caller checks again (checkProvisionalTasks) once the task is listed. */
function noteProvisional(task: Session, provisional: boolean): void { if (provisional) provisionalTasks.add(task.id); }
/** After a task joins state.sessions: one made from the last launch's list is checked now if the real list is in. */
function checkProvisionalTasks(): void { if (providersKnown && provisionalTasks.size) run(correctProvisionalTasks()); }
/** The real harness list, for anything that enumerates what is installed (team rosters, import sources). It waits for
 *  `list_providers` through boot's retries and never answers with the last launch's list, which may name CLIs removed
 *  since; it rejects when every boot attempt failed and no Settings refresh has answered. */
function knownProviders(): Promise<Provider[]> | Provider[] {
  return providersKnown ? state.providers : providersReady;
}
function lastProviderCatalog(): Provider[] {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(PROVIDER_CATALOG_KEY) ?? '[]');
    if (!Array.isArray(saved)) return [];
    return saved.filter((p): p is Pick<Provider, 'id' | 'name' | 'installed' | 'models'> => Boolean(p) && typeof p.id === 'string' && typeof p.name === 'string' && typeof p.installed === 'boolean' && Array.isArray(p.models))
      .map(({ id, name, installed, models }) => ({ id, name, installed, models, path: null, version: '' }));
  } catch { return []; }
}
function keepProviderCatalog(providers: Provider[]): void {
  try { localStorage.setItem(PROVIDER_CATALOG_KEY, JSON.stringify(providers.map(({ id, name, installed, models }) => ({ id, name, installed, models })))); }
  catch { /* the next launch waits for the list, as the first one does */ }
}
/* Versions. '' means not known yet (or not reported); only a real version replaced by a different real one is a new
 * CLI, whose cached models are dropped. */
/** The last real version seen per harness this launch. */
const realVersions = new Map<ProviderId, string>();
/** Versions `provider-versions` reported since the last list request, for a list answer that arrives after them. */
let reportedVersions = new Map<ProviderId, string>();
/** When the current probe round stops counting as pending: `done` from `provider-versions`, or the patience running out. */
let versionsPendingUntil = 0;
/** Whether a harness's version is still being probed: a round is out and has not reported this harness yet (a failed or
 *  timed-out probe reports ''). Settings says "Checking…" for an installed harness with no version only then. */
function providerVersionPending(id: ProviderId): boolean { return Date.now() < versionsPendingUntil && !reportedVersions.has(id); }
/** Before the real list lands, Settings shows the last launch's installed harnesses as pending, not as missing. */
function providerListPending(): boolean { return !providersKnown; }
/** Records a version; true when it replaces a different real one (a '' on either side never counts). */
function versionReplaced(id: ProviderId, version: string): boolean {
  if (!version) return false;
  const before = realVersions.get(id);
  realVersions.set(id, version);
  return Boolean(before && before !== version);
}
let providerListGeneration = 0;
let appliedProviderListGeneration = 0;
/** A list request is going out: its probe reports again, so earlier reports no longer apply. */
function askingProviderList(): number {
  reportedVersions = new Map();
  versionsPendingUntil = Date.now() + PROVIDER_VERSIONS_PATIENCE_MS;
  window.setTimeout(() => settingsView?.providersChanged(state.providers), PROVIDER_VERSIONS_PATIENCE_MS + 50);
  return ++providerListGeneration;
}
/** A landed list, merged: versions reported meanwhile fill its blanks, and a harness at the same path keeps the version
 *  shown until its probe reports (a refresh never blanks it); models found this launch stay unless `keep` says otherwise
 *  or the harness's version really changed. New objects throughout. */
function mergeProviderList(found: Provider[], keep: (entry: Provider, previous: Provider) => boolean): Provider[] {
  return found.map(entry => {
    const previous = provider(entry.id);
    const samePath = Boolean(entry.path && previous?.path === entry.path);
    const version = entry.version || reportedVersions.get(entry.id) || (samePath ? previous!.version : '') || '';
    if (versionReplaced(entry.id, version)) { modelCatalogs.delete(entry.id); return { ...entry, version, models: [] }; }
    return { ...entry, version, models: previous && keep(entry, previous) ? previous.models : entry.models };
  });
}
/** `provider-versions`: fills versions in place (Settings rows, no redraw, so open menus stay open) and drops the cached
 *  models of a harness whose real version changed. */
function providerVersionsReported(event: unknown): void {
  const payload = event && typeof event === 'object' ? event as { versions?: unknown; done?: unknown } : undefined;
  const versions = payload?.versions;
  if (!versions || typeof versions !== 'object' || Array.isArray(versions)) return;
  const reported = Object.entries(versions as Record<string, unknown>).filter((pair): pair is [ProviderId, string] => typeof pair[1] === 'string');
  reportedVersions = new Map([...reportedVersions, ...reported]);
  // Each reported harness (a failed probe as '') stops pending on its own; `done` ends the round for the rest.
  if (payload?.done === true) versionsPendingUntil = 0;
  const byId = new Map(reported), dropped: ProviderId[] = [];
  state.providers = state.providers.map(entry => {
    // A probe that found nothing keeps the version already shown.
    const version = byId.get(entry.id) || entry.version;
    const replaced = versionReplaced(entry.id, version);
    if (replaced) { modelCatalogs.delete(entry.id); dropped.push(entry.id); return { ...entry, version, models: [] }; }
    return version === entry.version ? entry : { ...entry, version };
  });
  settingsView?.providersChanged(state.providers);
  if (!dropped.length) return;
  const s = session();
  if (s && !s.remoteDevice && dropped.includes(s.provider)) void loadModels(s.provider).catch(() => { /* Keep the exact model ID if discovery is unavailable. */ });
  refreshModelLabels(); refreshTeamProgress();
}
/** After a failed `list_providers`, boot asks again this long after each failure; the last failure is reported and
 *  rejects providersReady. The first failure lets waiting choices use the last launch's list, so nothing hangs on the
 *  retries. A Settings refresh (discoverSettingsProviders) answers it too and ends the retries. */
const PROVIDER_RETRY_MS = [2_000, 5_000, 15_000];
/** Names and labels paint from the last launch's list now; the real list is asked once the first thread has painted,
 *  after the `provider-versions` listener is in place so no report is missed. Choices still wait at most
 *  PROVIDER_CHOICE_WAIT_MS from launch. */
function restoreBootProviders(): void {
  if (!state.providers.length) state.providers = lastProviderCatalog();
  window.setTimeout(() => { if (!providersKnown) markProvidersOverdue(); }, PROVIDER_CHOICE_WAIT_MS);
}
async function discoverBootProviders(): Promise<void> {
  const listen = subscribe as (name: string, callback: (event: unknown) => void) => Promise<() => void>;
  // Without the versions event the list still works; Settings then says "Not reported".
  await listen('provider-versions', providerVersionsReported).catch(error => console.warn('Could not listen for agent versions:', error));
  await askBootProviders(0);
}
function askBootProviders(attempt: number): Promise<void> {
  const generation = askingProviderList();
  return call<Provider[]>('list_providers').then(found => providersLanded(found, generation)).catch(error => {
    if (providersKnown) return;
    markProvidersOverdue();
    const wait = PROVIDER_RETRY_MS[attempt];
    if (wait === undefined) { failProviders(new Error('Could not list agent harnesses. Refresh them in Settings → Agents.')); throw error; }
    console.warn(`Could not list agent harnesses; trying again in ${wait / 1000} s:`, error);
    window.setTimeout(() => { if (!providersKnown) run(askBootProviders(attempt + 1)); }, wait);
  });
}
function providersLanded(found: Provider[], generation: number, force = false): void {
  if (!Array.isArray(found)) throw new Error('The agent harness list was not readable.');
  // A pending or failed refresh leaves this answer usable. A newer successful one has already replaced it.
  if (generation < appliedProviderListGeneration) return;
  // A first launch can paint sidebar labels with short names before the provider list arrives.
  const sidebarNamesChanged = found.some(entry => entry.name !== authorName(entry.id));
  state.providers = mergeProviderList(found, (entry, previous) => force ? previous.path === entry.path : modelCatalogs.has(entry.id));
  appliedProviderListGeneration = generation;
  keepProviderCatalog(state.providers);
  const firstKnown = !providersKnown;
  providersKnown = true;
  settleProviders(state.providers);
  const s = session();
  if ((!force || firstKnown) && s && !s.remoteDevice && provider(s.provider)?.installed) void loadModels(s.provider).catch(() => { /* Keep the exact model ID if discovery is unavailable. */ });
  // Names painted from the last launch's list (or the built-in short names) change in place: no transcript redraw, so a
  // menu open over it stays open.
  refreshModelLabels(); refreshAuthorNames(); refreshDefaultAgent(); renderHeader(); refreshTeamProgress();
  if (sidebarNamesChanged) navigationAfterPaint();
  settingsView?.providersChanged(state.providers);
  agentUpdates.providersChanged();
  if (s) architectView?.setTask(s.id, teams.get(s.id) ?? null, state.providers);
  // Restored queues name the agent they wait for; patch in place so open composer menus stay open.
  refreshQueueAgentNames();
  run(correctProvisionalTasks());
  if (!force && !preview && !state.providers.some(p => p.installed)) {
    const pending = bootPending;
    void (pending ?? Promise.resolve()).catch(() => undefined).then(() => notify('Open Settings to check your installed agent CLIs.'));
  }
}
/** Tasks created from the last launch's list while the real one was late: one whose harness turns out to be missing,
 *  and that has not been sent yet, moves to the harness a New task would pick now (or says to check Settings). */
async function correctProvisionalTasks(): Promise<void> {
  // Sends and explicit picker choices wait on the same per-task correction, including its native save.
  for (const id of [...provisionalTasks]) {
    // Read afresh after every earlier correction's await: a Send may have taken it or started it since.
    if (!provisionalTasks.has(id) || configuringSession(id)) continue;
    const task = taskOf(id);
    // Created but not listed yet (its creator is still finishing): it is checked once listed (checkProvisionalTasks).
    if (!task) { if (deletedSessions.has(id)) provisionalTasks.delete(id); continue; }
    if (task.lastPromptAt != null || isRunning(id)) { provisionalTasks.delete(id); continue; }
    const outcome = await correctProvisionalTask(task);
    if (outcome === 'missing') notify('Open Settings to check your installed agents.');
  }
}
/** Checks one provisional task against the real list: 'ok' when its harness is installed (or it moved to the harness a
 *  New task would pick now), 'missing' when no installed harness is left to move it to, 'stale' when it was deleted or
 *  started while configure_session was out (its newer row is kept). */
function correctProvisionalTask(task: Session): Promise<'ok' | 'missing' | 'stale'> {
  const pending = provisionalCorrections.get(task.id);
  if (pending) return pending;
  const correction = (async (): Promise<'ok' | 'missing' | 'stale'> => {
    let saved = task;
    while (provisionalTasks.has(task.id) && !explicitHarnessSaves.has(task.id)) {
      if (provider(saved.provider)?.installed) {
        provisionalTasks.delete(task.id);
        return 'ok';
      }
      const harness = pickHarness(state.providers);
      if (!harness?.installed) return 'missing';
      try {
        saved = await call<Session>('configure_session', { sessionId: task.id, provider: harness.id, model: rememberedModel(harness.id) });
      } catch (error) {
        if (deletedSessions.has(task.id)) { provisionalTasks.delete(task.id); return 'stale'; }
        throw error;
      }
      const index = state.sessions.findIndex(s => s.id === task.id);
      const live = index >= 0 ? state.sessions[index] : undefined;
      if (!live || deletedSessions.has(task.id) || live.lastPromptAt != null || isRunning(task.id)) {
        provisionalTasks.delete(task.id);
        return 'stale';
      }
      if (live.draft && !unreadableFields(live).length && live.id !== state.sessionId && !taskBusyConfiguring(live.id) && !explicitHarnessSaves.has(live.id) && !live.worktreePath && !teams.get(live.id) && !draftKept(live.id)) {
        state.sessions = state.sessions.filter(item => item.id !== live.id);
        state.drafts.delete(live.id);
        provisionalTasks.delete(live.id);
        deletedSessions.add(live.id);
        queueHoldServerSeq.delete(live.id);
        setQueueHold(live.id);
        void call<boolean>('discard_draft', { sessionId: live.id }).catch(() => undefined);
        return 'stale';
      }
      // A queued picker save can still fail. Publish the successful write before yielding to it.
      state.sessions[index] = saved;
      if (modelPickerCleanup?.taskId === task.id) modelPickerCleanup.refresh();
      if (task.id === state.sessionId) {
        if (modelPickerCleanup || architectSetupCleanup || projectPickerCleanup || choiceMenuCleanup || pendingMenuOpen) {
          refreshModelLabels();
          syncTeamButton();
        } else {
          renderComposer();
        }
        renderHeader();
      }
    }
    return 'stale';
  })().finally(() => {
    provisionalCorrections.delete(task.id);
  });
  provisionalCorrections.set(task.id, correction);
  return correction;
}
function showMissingHarness(s: Session): void {
  showComposerNote(s, 'This agent is not installed. Open Settings to check your installed agents.');
}
// PandaCode's own updates: checked on GitHub Releases, installed when no agent is working.
const updates = startAppUpdates({ busy: () => state.sessions.some(task => isRunning(task.id)), notify, notifyError });
mountUpdatePill($('#update-status') as HTMLButtonElement, updates);
const agentUpdates = initializeAgentUpdates({
  modal, closeModal, report, providers: () => state.providers,
  providersChanged: async () => { await discoverSettingsProviders(); refreshModelLabels(); slashPicker?.refresh(true); },
});
window.addEventListener('pagehide', () => agentUpdates.dispose(), { once: true });
// A New task's text is kept per project, since its draft session does not outlive the launch.
state.drafts.newTaskKey = id => { const task = taskOf(id); return task?.draft ? NEW_TASK_DRAFT + task.projectId : undefined; };
expireDraftsWhileRunning(state.drafts);
flushDraftsOnLeave(state.drafts);
bootMark('pre-shell');
if (!window.__bootHandoff?.pending) mountBootPrompt();
renderThemeToggle(); render(); renderInspector();
bootMark('shell-render');
/** Ends boot-only deferrals and flushes any queue dispatches held while startup settled. Idempotent so a failed boot still clears them. */
function finishBootDeferrals(): void {
  bootReplay.finish();
  bootSnapshot.hold(undefined);
  teamEventsDuringBoot = undefined;
  queueOps.finishBootQueues();
}

async function openStartupWorkspace(threadId: string | undefined, newTaskProject: string | undefined): Promise<void> {
  visibleReportsReady = true;
  const coldTask = await pendingDeepLink;
  // Only an untouched workspace may restore. The deferred draft keeps this request
  // through bootPending, so even a pick still waiting for its list supersedes it.
  const restore = overlayOpenRequest === 0;
  const startupTarget = queuedOverlayTask ?? (restore && coldTask ? { sessionId: coldTask } : undefined);
  if (restore && newTaskProject && !startupTarget && !pressInFlight) run(createTask(newTaskProject, overlayOpenRequest));
  // selectSession bumps the generation before its first await. A later bump means the user picked a task meanwhile.
  // The queued event already claimed its turn. A cold link predates any held tray click
  // (native clears older clicks when it receives the link).
  const selecting = startupTarget
    ? openOverlayTask(startupTarget, queuedOverlayTask ? overlayOpenRequest : beginOpen(undefined, 0))
    : restore && threadId ? selectSession(threadId, false, undefined, 'restore') : undefined;
  // A New task pressed during launch has the turn. If it opens nothing, launch ends as it would have without it.
  if (!restore && (coldTask || threadId)) holdOpen(0, () => coldTask ? openOverlayTask({ sessionId: coldTask }, 0) : selectSession(threadId!, false, undefined, 'restore'));
  const bootGeneration = state.generation;
  finishBootDeferrals();
  if (!selecting) render();
  focusPromptOnBoot();
  markStartupFrame();
  listenAfterBoot();
  scheduleBootWorkAfterPaint();
  showCrashNotice();
  await (selecting ?? refreshInspector());
  if (state.generation === bootGeneration) focusPromptOnBoot();
  run(fileIconsReady.then(refreshFileIcons));
  window.addEventListener('pandacode-theme-change', refreshFileIcons);
  if (state.view !== 'conversation' && state.generation === bootGeneration) {
    state.boardPanel = false;
    renderInspector();
    renderBoardView();
  }
  if (preview && new URLSearchParams(location.search).get('settings') === 'local-models') await showSettings('local-models');
  overlayReady = true;
  if (queuedOverlayTask) await openOverlayTask(queuedOverlayTask, overlayOpenRequest);
}

// A failed boot still ends in a usable empty state (its error is reported by run()).
bootMark('boot-start');
const bootComposerReady = nativeBootReady.then(() => {
  if (!bootPrompt) mountBootPrompt();
  const shortcut = takeLaunchNewTask();
  if (shortcut && !superseded(shortcut) && !pressInFlight) run(createTask(state.projectId, beginOpen(undefined, shortcut)));
  watchNativeBootPreferences();
});
bootPending = runStartup({
  state, bootReplay, bootSnapshot, windowDied, messageLimit: OPEN_PAGE_LIMIT, messageMaxBytes: OPEN_PAGE_BYTES,
  run, onArchitect, removeDeletedSessions, reloadSessions, refreshCheckoutDesign, mirrorMessages, wireStartupFeatures,
  checkCrashRecovery: () => crashRecovery.take(),
  bootComposerReady,
  restoreBootProviders,
  readStartupLists: async () => {
    [state.projects, state.sessions] = await Promise.all([call<Project[]>('list_projects'), call<Session[]>('list_sessions')]);
  },
  finishStartupHydration: async queues => {
    projectsListed = true;
    projectFilterMenu?.setItems(projectFilterItems());
    // The list leaves out older threads, so ask before dropping their drafts.
    void dropDeletedDrafts(state.drafts, ids => call<string[]>('sessions_missing', { ids }));
    // Confirm a potentially orphaned draft against the registry's IDs before removing it.
    if (Array.isArray(state.projects)) {
      const listedProjectIds = new Set(state.projects.map(project => project.id));
      if ([...state.drafts.keys()].some(key => key.startsWith(NEW_TASK_DRAFT) && !listedProjectIds.has(key.slice(NEW_TASK_DRAFT.length)))) {
        try {
          const registry = preview ? [...listedProjectIds] : await call<string[]>('list_projects', { idsOnly: true });
          if (!Array.isArray(registry) || !registry.every(id => typeof id === 'string')) throw new Error('Unreadable project registry.');
          dropRemovedProjectDrafts(state.drafts, state.projects.map(project => project.id).concat(registry));
        } catch (error) { console.warn('Could not verify the projects with saved drafts.', error); }
      }
    }
    replayDismissals();
    // The desktop pauses queues left over from an earlier launch. Browser tabs load the host's holds.
    queueOps.restoreRestartQueues(await queues);
    if (webMode) await refreshQueueHolds().catch(() => undefined);
    scheduleLimitResumes();
    if (state.projectFilter && !state.projects.some(p => p.id === state.projectFilter)) setProjectFilter('');
  },
  activateProject, openStartupWorkspace,
  setRestoreNotice: ({ death, heldBack, notLast, openedNothing }) => {
    windowDeath = death; heldBackThread = heldBack; heldBackNotLast = notLast; bootOpenedNothing = openedNothing;
  },
}).finally(async () => {
  // A failed startup read still hands off the launch field before settling it.
  await bootComposerReady;
  bootPending = undefined;
  visibleReportsReady = true;
  finishBootDeferrals();
  bootPrompt?.settle();
  listenAfterBoot();
  if (!projectsListed) { projectsListed = true; render(); }
  scheduleBootWorkAfterPaint();
  reportVisibleSessions();
});
run(bootPending);
// After a crash restart, say so once the tasks are listed (boot calls it); a failed boot still gets the notice.
function showCrashNotice(): void {
  crashRecovery.show({
    notify: (text, actions, holdMs, dismiss, quiet, tone) => notify(text, actions, { holdMs, dismiss, quiet, tone }), toast: $('#toast'), tasks: () => state.sessions, nothingOpened: () => bootOpenedNothing, openThread: id => run(selectSession(id)), openCrashSettings: () => run(showCrashSettings()), windowDied: () => windowDeath, hide: () => { toastDismiss = undefined; dismissToast(); },
    // Asked each time the notice is written: a thread deleted or archived since is no longer offered.
    heldBack: () => {
      const id = heldBackThread?.id, thread = id && !deletedSessions.has(id) ? state.sessions.find(s => s.id === id && !s.archived) : undefined;
      return thread && { id: thread.id, title: thread.title, notLast: heldBackNotLast };
    },
  });
}
// An orderly unload (reload, quit that reaches the page) is never a thread that took the app down.
// WKWebView may not fire pagehide on Cmd+Q, so a committed quit's native `app-quitting` event does the same.
const leave = () => { state.drafts.flush(); leavePage(localStorage); };
window.addEventListener('beforeunload', () => state.drafts.flush());
window.addEventListener('pagehide', leave);
void subscribe('app-quitting', leave).catch(error => console.warn('Could not listen for quitting:', error));
// A page that outlives the native reload budget is stable: an earlier window death is forgotten.
window.setTimeout(() => windowStable(localStorage), WINDOW_STABLE_AFTER);
wireToastKeys($('#toast'));
keepToastClear($('#toast'), $('#composer-area'));
void bootPending.catch(showCrashNotice);
// The diff engine (module, highlighter workers, themes) starts once a diff is likely: a change row, Open diff or the
// Changes tab hovered or focused, or a view that needs it mounting. There is no idle preload.
preloadDiffsWhenWanted();
// In a browser tab this only marks the surface solid with no traffic-light gutter.
if (!preview) initializeNativeAppearance();
