import { keepActiveBootPromptFor } from './boot-prompt.ts';
import type { ProviderId, Session } from './types';

/* ⌘N's placeholder draft: a New task opens at once as an empty, focused composer (a placeholder session with a local id)
 * while create_session runs, and the created draft then takes its place. This is the state machine for that handoff; the
 * workspace (src/main.ts) supplies what it draws and reads through `PendingDraftDeps`, so nothing here imports it. */
export type PendingDraft = { id: string; previousId: string; generation: number; created?: string; flushDraftPaint?: () => void };
/** A failed placeholder keeps its attachments, including imports in flight, until its project's next New task. */
export type RetryDraft = { id: string; projectId: string; provider: ProviderId; typed: string };
/** A project file attached to a message; `folder` names the task folder it came from (absent = the primary). */
export type DraftFile = { path: string; folder?: string };

export interface PendingDraftDeps {
  prefix: string;
  state: {
    view: string; sharedChannelId?: string | null; sessionId: string; generation: number; sessions: Session[];
    drafts: { get(id: string): string | undefined; set(id: string, text: string): unknown };
  };
  isBotProject(projectId: string): boolean;
  deleted(id: string): boolean;
  /** The task creation in flight, and whether the open thread is still loading. */
  taskCreation(): Promise<unknown> | undefined;
  threadLoading(): boolean;
  session(): Session | undefined;
  promptField(): HTMLTextAreaElement | null;
  run(work: Promise<unknown>): void;
  /** Known empty and teamless, and opened with the keyboard. */
  seedEmpty(id: string): void;
  clearTeam(id: string): void;
  select(id: string, focusComposer: boolean): Promise<unknown>;
  moveAttachments(fromId: string, toId: string): void;
  moveSideDraft(fromId: string, toId: string): void;
  /** Draws the chrome (scene, sidebar selection, panel, header, composer) around a placeholder that stays pending a frame. */
  paintChrome(createdReady: boolean): void;
  /** Main's local view state a placeholder resets (pickers, menus, transcript rows, follow, tail room). */
  resetView(): void;
  showWelcome(task: Session): void;
  /** Draws or retargets the composer; `adopt` keeps what was typed into the launch field. */
  drawComposer(task: Session): void;
  keepBootFor?(sessionId: string | undefined): boolean;
  readBootCaret(): unknown;
  adoptBootField(caret: unknown, id: string, kept: string): boolean;
  bindPrompt(prompt: HTMLTextAreaElement): void;
}

export function createPendingDrafts(deps: PendingDraftDeps) {
  const { state } = deps;
  let pendingDraftCount = 0;
  const retryDrafts = new Map<string, RetryDraft>();
  /** Project files from drafts that are away or about to take over a placeholder. */
  const parkedDraftFiles = new Map<string, DraftFile[]>();
  /** The handoff being opened. Actions that span hydration keep their own reference to it. */
  let handoff: PendingDraft | undefined;

  function retryDraftForProject(projectId: string): RetryDraft | undefined {
    for (const draft of retryDrafts.values()) if (draft.projectId === projectId) return draft;
  }
  function canPaintDraftFirst(projectId: string): boolean {
    return state.view === 'conversation' && !state.sharedChannelId && !deps.isBotProject(projectId);
  }
  function pendingDraftPaintActive(id = state.sessionId): boolean {
    const draft = handoff;
    return Boolean(id && draft && (draft.id === id || draft.created === id)
      && (draft.flushDraftPaint || (deps.taskCreation() && deps.threadLoading())));
  }
  function flushPendingDraftPaint(id: string): boolean {
    const draft = handoff;
    if (!draft || (draft.id !== id && draft.created !== id) || !draft.flushDraftPaint) return false;
    draft.flushDraftPaint();
    return true;
  }
  /** Give idle creation a paint, while letting explicit actions or a hidden window proceed immediately. */
  function afterDraftPaint(draft: PendingDraft): Promise<void> {
    if (document.hidden) return Promise.resolve();
    return new Promise(resolve => {
      let timer: ReturnType<typeof setTimeout> | undefined;
      const frame = requestAnimationFrame(() => { timer = setTimeout(done, 0); });
      function done(): void {
        draft.flushDraftPaint = undefined;
        cancelAnimationFrame(frame);
        clearTimeout(timer);
        document.removeEventListener('visibilitychange', done);
        resolve();
      }
      draft.flushDraftPaint = done;
      document.addEventListener('visibilitychange', done);
    });
  }
  /** Gives the placeholder one frame on screen, then refreshes its chrome. The saved draft takes over task-specific
   *  chrome when creation has already answered. */
  function paintDraftFirst(projectId: string, draft: PendingDraft, createdReady: () => boolean, finishOpen?: () => void): Promise<void> | undefined {
    if (!canPaintDraftFirst(projectId)) return undefined;
    const painted = afterDraftPaint(draft);
    deps.run(painted.then(() => {
      if (state.generation !== draft.generation || state.sessionId !== draft.id) return;
      finishOpen?.();
      if (deps.session()) deps.paintChrome(createdReady());
    }));
    return painted;
  }
  /** Paint the draft welcome and composer with the same controls as the hydrated thread. */
  function renderPendingDraft(task: Session): void {
    const oldPrompt = deps.promptField();
    if (oldPrompt?.dataset.sessionId && !deps.deleted(oldPrompt.dataset.sessionId)) state.drafts.set(oldPrompt.dataset.sessionId, oldPrompt.value);
    deps.resetView();
    deps.showWelcome(task);
    if (deps.keepBootFor ? deps.keepBootFor(task.id) : keepActiveBootPromptFor(task.id)) return;
    const bootCaret = deps.readBootCaret();
    deps.drawComposer(task);
    // The field typed into during launch, when this draft is the first composer drawn, keeps its text after the kept one.
    const kept = state.drafts.get(task.id) ?? '', adopted = deps.adoptBootField(bootCaret, task.id, kept);
    const prompt = deps.promptField()!;
    if (!adopted && prompt.value !== kept) prompt.value = kept;
    deps.bindPrompt(prompt);
    if (document.activeElement !== prompt) prompt.focus({ preventScroll: true });
  }
  /** Opens ⌘N's placeholder draft now: an empty, focused composer with the harness, model and effort the draft is created with. */
  function openPendingDraft(projectId: string, providerId: ProviderId, model: string, effort: string | null, retry?: RetryDraft): PendingDraft {
    const previousId = state.sessionId, now = Date.now();
    const placeholder = { id: `${deps.prefix}${++pendingDraftCount}`, projectId, provider: providerId, model, mode: 'full', reasoningEffort: effort, draft: true, title: 'New conversation', status: 'idle', createdAt: now, updatedAt: now, archived: false, worktreePath: null, resumeId: null, lastResponseAt: null, lastPromptAt: null, pinned: false, sidebarOrder: null, contextUsage: null, taskStage: 'pending', taskDescription: '', completedAt: null } as Session;
    state.sessions = [placeholder, ...state.sessions];
    if (retry) {
      retryDrafts.delete(retry.id);
      deps.moveAttachments(retry.id, placeholder.id);
      deps.moveSideDraft(retry.id, placeholder.id);
      // Another kept draft can claim the project's persisted key before this retry.
      if (retry.typed) state.drafts.set(placeholder.id, retry.typed);
    }
    // Known to be empty and teamless: it draws with no loading state and its prompt takes the keyboard on this frame.
    deps.seedEmpty(placeholder.id); deps.clearTeam(placeholder.id);
    deps.run(deps.select(placeholder.id, true));
    return handoff = { id: placeholder.id, previousId, generation: state.generation };
  }
  return {
    retryDrafts, parkedDraftFiles, retryDraftForProject, pendingDraftPaintActive, flushPendingDraftPaint,
    paintDraftFirst, canPaintDraftFirst, renderPendingDraft, openPendingDraft,
    /** The handoff being opened (undefined once none is). */
    handoff: (): PendingDraft | undefined => handoff,
  };
}
