import { call, webMode } from './bridge';
import { readLinks, writeLink, type BtwLink } from './btw';
import { errorText } from './error-text';
import { onQueueReorder, type QueueEdit, type HoldReason, type QueuedMessage } from './message-queue';
import { remoteStart } from './remote-target';
import { limitActive } from './usage-limit';
import type { PromptAttachment } from './attachments';
import type { Message, Session } from './types';

type SteerMode = 'live' | 'next-turn';
type SteerStatus = 'pending' | 'delivered' | 'failed';
/** `own`: this window sent it (`steer`), so a failed one is queued again as attended. */
interface Steer { sessionId: string; text: string; mode: SteerMode; status: SteerStatus; messageId?: number; original?: string; submissionId?: number; own?: boolean; retainedId?: Promise<string | undefined> }
type SteerEvent = { sessionId: string; text: string; data?: unknown };
export type SendFirst = { id: string; stopping?: boolean; hold?: HoldReason; holdVersion?: number };
/** A made-up turn's origin (no queue id): a click's (`attended`) or an automatic follow-up's (takes the run's). */
export type SendOrigin = { attended: true } | { followUp: true };
const STEER_LOST = 'The agent could not take that message, and the queue was full, so it was not delivered and not queued.';
/** Native refused a queued entry nobody at this Mac wrote into a run with computer tools (`Not delivered: …`). */
const NOT_FROM_YOU = 'PandaCode can’t confirm this message was sent at this Mac, so it can’t go into a run that uses your apps. It will send when the run ends. To send it now as yours, copy it into the composer.';

/** The workspace state the queue reads and writes (src/main.ts's `state`). */
export interface QueueState {
  sessionId: string;
  sessions: Session[];
  messages: Message[];
  queues: Map<string, QueuedMessage[]>;
  pendingQueueAdds?: Map<string, number>;
  queueHolds: Map<string, HoldReason>;
  queueBusy: Set<string>;
  queueEditing: Map<string, QueueEdit>;
  drafts: { reclaim(id: string): void };
}

/** What queue operations need from the workspace (src/main.ts). */
export interface QueueDeps {
  state: QueueState;
  deletedSessions: ReadonlySet<string>;
  teams: { get(id: string): unknown; has(id: string): boolean };
  runEndings: Map<string, 'failed' | 'stopped' | 'limited'>;
  sendFirst: Map<string, SendFirst>;
  finishingStreams: { has(id: string): boolean };
  pendingPromptActivity: Map<string, number>;
  /** The By the way panel (declared later in main.ts, so read lazily). */
  btw(): { event(id: string, kind: string): void; sent(id: string, message: Message): void; unsent(id: string, message: Message): void; refresh(): void };
  isBotProject(projectId: string): boolean;
  ensureBotProjects(): Promise<void>;
  run(work: Promise<unknown>): void; report(error: unknown): void; notify(text: string): void; notifyError(text: string): void;
  render(): void; renderComposer(): void; renderTranscript(preservePosition?: boolean): void; renderNavigation(): void;
  sentPrompt(task: Session, content: string, createdAt: number): Message;
  dropMirrorPrompt(id: string, message: Message): void;
  restoreComposer(s: Session, text: string, promptItems: [], paths: [], submissionId?: number): void;
  remoteRefusal(s: Session, error: unknown): boolean;
  actionTask(element: Element): Session | undefined;
  isRunning(id: string): boolean;
  threadLoading(): boolean;
  configuringSession(id: string): boolean;
  resetPrewarm(): void;
  nextTransientId(): number;
  stream(id: string): { lastPromptAt?: number; startedAt: number; status: string };
  deleteStream(id: string): void;
  projectFileText(s: Session, path: string): Promise<string>;
  btwMainOf(sideId: string): { main: Session; link: BtwLink } | undefined;
  btwContext(main: Session, link: BtwLink): Promise<{ text: string; link: BtwLink } | undefined>;
  attachments: { contextFor(items: PromptAttachment[]): string; imageIds(items: PromptAttachment[]): string[] };
  queueHoldVersion?(sessionId: string): number | undefined;
  noteQueueHold?(sessionId: string): void;
}

export function createQueueOps(d: QueueDeps) {
  const { state, deletedSessions, teams, sendFirst } = d;
  // Stop completion replaces sendFirst with just the id. Keep the clicked content across that handoff.
  const clicked = new Map<string, Pick<QueuedMessage, 'id' | 'text' | 'attachments'>>();
  /** Per-task reads and mutations that have landed during boot take precedence over the startup snapshot, even when empty. */
  let queueUpdatesDuringBoot: Set<string> | undefined = new Set();
  /** Queue events can land before the restart holds. Retry dispatch once startup has applied those holds. */
  let queueDispatchesDuringBoot: Set<string> | undefined = new Set();
  /** Persisted entry IDs that still justify each task's restart hold. */
  const restartQueueEntries = new Map<string, Set<string>>();
  /** Orders reads and mutations for each task so a slow reply cannot overwrite newer queue state. */
  const queueReadTokens = new Map<string, number>();
  /** The newest outstanding queue event read for each task, including any replacement for a stale read. */
  const queueChangeReads = new Map<string, number>();
  /** Steers by native id. Events can arrive before `steer_task` resolves, so either side may create the entry. */
  const steers = new Map<string, Steer>();
  /** Draft ownership until the native steer id is known (events may arrive first). */
  let pendingSteers: readonly Steer[] = [];
  /** Queue entries whose steer is in flight. */
  const steeringQueued = new Set<string>();
  /** Queued entries whose steer did not land, with the reason (the queue shows "Not steered"). */
  const notSteered = new Map<string, string>();

  function queueOf(id: string): QueuedMessage[] { return state.queues.get(id) ?? []; }
  function setQueue(id: string, entries: QueuedMessage[], fromRead = false): void {
    if (!fromRead) queueReadTokens.set(id, (queueReadTokens.get(id) ?? 0) + 1);
    queueUpdatesDuringBoot?.add(id);
    if (notSteered.size) {
      for (const item of queueOf(id)) {
        if (notSteered.has(item.id) && !entries.some(next => next.id === item.id)) notSteered.delete(item.id);
      }
    }
    if (entries.length) state.queues.set(id, entries);
    else state.queues.delete(id);
    const editing = state.queueEditing.get(id);
    if (editing && !entries.some(item => item.id === editing.id)) state.queueEditing.delete(id);
    reconcileRestartQueue(id, entries);
    d.btw().event(id, 'queue');
    // The mutation's result can omit an agent follow-up that the invalidated read was about to show.
    if (!fromRead && queueChangeReads.has(id)) d.run(refreshChangedQueue(id));
  }
  function applyQueueUpdate(id: string, token: number | undefined, entries: () => QueuedMessage[]): void {
    if (deletedSessions.has(id)) return;
    if (queueReadTokens.get(id) === token) setQueue(id, entries());
    else d.run(refreshChangedQueue(id));
  }
  async function mutateQueue<T>(id: string, mutation: () => Promise<T>, entries: (result: T) => QueuedMessage[]): Promise<T> {
    const token = queueReadTokens.get(id);
    const result = await mutation();
    applyQueueUpdate(id, token, () => entries(result));
    return result;
  }
  /** Every caller is the person at this Mac (the composer, a steer of theirs that did not land): attended. */
  async function addQueueEntry(id: string, text: string, attachments: QueuedMessage['attachments'] = []): Promise<QueuedMessage> {
    // The composer clears before queue_add resolves. Several submissions can overlap.
    const pending = state.pendingQueueAdds ??= new Map<string, number>();
    pending.set(id, (pending.get(id) ?? 0) + 1);
    try {
      return await mutateQueue(id, () => call<QueuedMessage>('queue_add', { sessionId: id, text, attachments, attended: true }),
        entry => [...queueOf(id).filter(item => item.id !== entry.id), entry]);
    } finally {
      const remaining = pending.get(id)! - 1;
      if (remaining) pending.set(id, remaining); else pending.delete(id);
    }
  }
  function reconcileRestartQueue(id: string, entries: QueuedMessage[]): void {
    const saved = restartQueueEntries.get(id); if (!saved) return;
    const surviving = new Set(entries.filter(entry => saved.has(entry.id)).map(entry => entry.id));
    if (surviving.size) restartQueueEntries.set(id, surviving);
    else {
      restartQueueEntries.delete(id);
      if (state.queueHolds.get(id) === 'restart') setQueueHold(id, undefined, true);
    }
  }
  function readQueue(id: string): Promise<QueuedMessage[]> {
    return call<QueuedMessage[]>('queue_list', { sessionId: id });
  }
  async function refreshChangedQueue(id: string): Promise<void> {
    if (deletedSessions.has(id)) return;
    const token = (queueReadTokens.get(id) ?? 0) + 1;
    queueReadTokens.set(id, token);
    queueChangeReads.set(id, token);
    let fresh: QueuedMessage[];
    try { fresh = await readQueue(id); }
    finally { if (queueChangeReads.get(id) === token) queueChangeReads.delete(id); }
    if (queueReadTokens.get(id) !== token || deletedSessions.has(id)) return;
    setQueue(id, fresh, true);
    if (id === state.sessionId) d.renderComposer();
    await dispatchQueue(id);
  }
  /** Rereads the open thread's queue after its messages refresh; a newer read or mutation wins. */
  async function reloadOpenQueue(id: string): Promise<void> {
    const token = (queueReadTokens.get(id) ?? 0) + 1;
    queueReadTokens.set(id, token);
    const fresh = await readQueue(id);
    if (id !== state.sessionId || queueReadTokens.get(id) !== token) return;
    setQueue(id, fresh, true);
    d.renderComposer();
  }
  // An event can clear the visible hold before the release call returns. `asked`: a dispatch came meanwhile and waits for it.
  const releasing = new Map<string, { asked: boolean }>();
  function applyHoldSnapshot(id: string, version: number | undefined, holds: Record<string, HoldReason>): void {
    if (deletedSessions.has(id) || version !== d.queueHoldVersion?.(id)) return;
    d.noteQueueHold?.(id);
    if (Object.hasOwn(holds, id)) state.queueHolds.set(id, holds[id]);
    else state.queueHolds.delete(id);
  }
  async function releaseQueue(id: string, previous: HoldReason, settled: boolean): Promise<void> {
    const key = { asked: releasing.get(id)?.asked ?? false };
    releasing.set(id, key);
    try {
      await call('set_queue_hold', { sessionId: id, held: false, ...(settled ? { settled } : {}) });
      if (releasing.get(id) !== key || deletedSessions.has(id)) return;
      // The command returns void even when Undo keeps the hold. A newer event wins over this read.
      const version = d.queueHoldVersion?.(id);
      const holds = await call<Record<string, HoldReason>>('queue_holds');
      if (releasing.get(id) !== key || deletedSessions.has(id)) return;
      applyHoldSnapshot(id, version, holds);
    } catch (error) {
      if (releasing.get(id) !== key || deletedSessions.has(id)) return;
      d.noteQueueHold?.(id);
      if (!state.queueHolds.has(id)) state.queueHolds.set(id, previous);
      d.notifyError(errorText(error));
    } finally {
      if (releasing.get(id) === key) releasing.delete(id);
    }
    const task = state.sessions.find(item => item.id === id);
    if (task) refreshComposer(task);
    if (key.asked && !state.queueHolds.has(id)) await dispatchQueue(id);
  }
  /** Native team wakes only need to know whether the desktop is holding the queue. `settled`: no person freed it, its
   *  restart entries are gone. Native then keeps a hold that a phone's Undo made meanwhile, and says so. */
  function setQueueHold(sessionId: string, reason?: HoldReason, settled = false): void {
    const prev = state.queueHolds.get(sessionId);
    const wasHeld = prev !== undefined;
    const held = reason !== undefined && !deletedSessions.has(sessionId)
      && (reason !== 'restart' || restartQueueEntries.has(sessionId));
    d.noteQueueHold?.(sessionId);
    if (held) {
      const pending = releasing.delete(sessionId);
      state.queueHolds.set(sessionId, reason);
      if (pending || prev !== reason) void call('set_queue_hold', { sessionId, held: true, reason }).catch(() => undefined);
    } else {
      restartQueueEntries.delete(sessionId);
      if (deletedSessions.has(sessionId)) { state.queueHolds.delete(sessionId); state.queueEditing.delete(sessionId); }
      if (wasHeld) d.run(releaseQueue(sessionId, prev, settled));
    }
  }
  /** Queues from an earlier launch wait for an explicit Resume. A browser tab only lists them: the host holds or sends its own. */
  function restoreRestartQueues(queued: unknown): void {
    const savedQueues = new Map<string, QueuedMessage[]>();
    for (const entry of Array.isArray(queued) ? queued as QueuedMessage[] : []) {
      if (deletedSessions.has(entry.sessionId)) continue;
      const entries = savedQueues.get(entry.sessionId);
      if (entries) entries.push(entry);
      else savedQueues.set(entry.sessionId, [entry]);
    }
    for (const [id, entries] of savedQueues) {
      if (webMode) { if (!queueUpdatesDuringBoot?.has(id)) state.queues.set(id, entries); continue; }
      restartQueueEntries.set(id, new Set(entries.map(entry => entry.id)));
      if (queueUpdatesDuringBoot?.has(id)) reconcileRestartQueue(id, queueOf(id));
      else state.queues.set(id, entries);
      if (restartQueueEntries.has(id)) setQueueHold(id, 'restart');
    }
    queueUpdatesDuringBoot = undefined;
  }
  /** Ends boot's deferrals (idempotent) and sends what was held while startup settled. */
  function finishBootQueues(): void {
    queueUpdatesDuringBoot = undefined;
    const deferredDispatches = queueDispatchesDuringBoot;
    queueDispatchesDuringBoot = undefined;
    for (const id of deferredDispatches ?? []) d.run(dispatchQueue(id));
  }
  /** Sends text into the running turn and shows it at once as a pending user message. `queueEntryId` names the queued
   *  entry it steers, so native code refuses an unattended one into a run with computer tools. */
  async function steer(s: Session, text: string, original = text, submissionId?: number, queueEntryId?: string, retainedId?: Promise<string | undefined>): Promise<boolean> {
    const message = d.sentPrompt(s, text, Date.now());
    if (s.id === state.sessionId) { state.messages = [...state.messages, message]; d.renderTranscript(true); }
    d.btw().sent(s.id, message);
    const pending: Steer = { sessionId: s.id, text, original, submissionId, retainedId, mode: 'live', status: 'pending', messageId: message.id, own: true };
    pendingSteers = [...pendingSteers, pending];
    try {
      const result = await call<{ id?: string; mode?: SteerMode; unsaved?: boolean } | null>('steer_task', { sessionId: s.id, text, queueEntryId, attended: true });
      const known = result?.id ? steers.get(result.id) : undefined;
      if (result?.id) steers.set(result.id, { ...pending, mode: known?.mode ?? result.mode ?? 'live', status: known?.status ?? 'pending' });
      if (result?.unsaved && !queueEntryId) d.notifyError('The agent accepted this message, but it could not be saved to the thread.');
      return !result?.unsaved;
    } catch (error) {
      d.dropMirrorPrompt(s.id, message);
      if (s.id === state.sessionId) { state.messages = state.messages.filter(item => item !== message); d.renderTranscript(true); }
      d.btw().unsent(s.id, message);
      throw error;
    } finally { pendingSteers = pendingSteers.filter(item => item !== pending); }
  }
  function steerEvent(event: SteerEvent): void {
    const data = event.data as { id?: string; status?: SteerStatus; mode?: SteerMode } | undefined;
    if (!data?.id || !data.status) return;
    const linked = new Set([...steers.values()].map(item => item.messageId));
    const known = steers.get(data.id) ?? pendingSteers.find(item => item.sessionId === event.sessionId && item.text === event.text && !linked.has(item.messageId));
    if (known?.status === 'failed') return;
    // A steer this window did not send (a bot routes Enter natively) still shows as the user's message.
    // The event can beat `steer_task`'s reply: then the bubble sendSteer already drew is this steer.
    const drawn = !known && event.sessionId === state.sessionId ? state.messages.find(m => m.id < 0 && m.role === 'user' && m.content === event.text && !linked.has(m.id)) : undefined;
    const shown = drawn ? drawn.id : !known && data.status !== 'failed' && event.text && event.sessionId === state.sessionId ? d.nextTransientId() : undefined;
    if (shown !== undefined && !drawn) state.messages = [...state.messages, { id: shown, sessionId: event.sessionId, role: 'user', content: event.text, createdAt: Date.now() }];
    steers.set(data.id, { sessionId: event.sessionId, text: event.text, ...known, ...(shown !== undefined ? { messageId: shown } : {}), mode: data.mode ?? known?.mode ?? 'live', status: data.status, ...(drawn ? { own: true } : {}) });
    // Native code already queued an unattended steer again (`requeued`). Any other failed steer is queued here so nothing
    // typed is lost; one this window did not send (a reload, another thread on screen) has no known origin: unattended.
    if (data.status === 'failed') {
      const settled = event.data as { requeued?: boolean; lost?: boolean };
      // Native could not queue it again (the queue was full): it is gone, and the webview must not queue it attended.
      if (settled.lost) d.notifyError(STEER_LOST);
      else if (settled.requeued) d.notifyError('The agent could not take that message, so it was queued.');
      else void requeueSteer(event.sessionId, event.text || known?.text || '', (event.data as { reason?: string } | undefined)?.reason || 'The agent could not take it during this turn.', known?.original, known?.submissionId, Boolean(known?.own || drawn), known?.retainedId);
    }
    if (event.sessionId === state.sessionId && (known?.messageId !== undefined || shown !== undefined)) d.renderTranscript(true);
    d.btw().event(event.sessionId, 'steer');
  }
  /** Steers a finished run no longer tracks. */
  function forgetSteers(sessionId: string): void {
    for (const [id, item] of steers) if (item.sessionId === sessionId) steers.delete(id);
  }
  /** A steer the agent could not take goes back to the queue, so nothing typed is lost. */
  async function requeueSteer(sessionId: string, text: string, reason: string, original = text, submissionId?: number, attended = false, retainedId?: Promise<string | undefined>): Promise<void> {
    if (!text) return;
    // Failure can precede even the steer reply. Only failed cleanup leaves a reusable original.
    const id = retainedId && await retainedId;
    const retained = id ? queueOf(sessionId).find(item => item.id === id && item.text === text) : undefined;
    // Without `attended` native gives the entry no origin, which reads as unattended (fails closed).
    const unattended = () => mutateQueue(sessionId, () => call<QueuedMessage>('queue_add', { sessionId, text, attachments: [] }),
      entry => [...queueOf(sessionId).filter(item => item.id !== entry.id), entry]);
    const entry = retained ?? await (attended ? addQueueEntry(sessionId, text) : unattended()).catch(() => null);
    const s = state.sessions.find(item => item.id === sessionId);
    if (entry) notSteered.set(entry.id, reason);
    if (entry) d.notifyError('The agent could not take that message, so it was queued.');
    else { if (s) d.restoreComposer(s, original, [], [], submissionId); d.notifyError('The agent could not take that message; it is back in the prompt.'); }
    if (sessionId === state.sessionId) d.renderComposer();
  }
  /** Steers `text` into the running turn of `s`; whatever cannot steer is queued, or put back in its composer. */
  async function steerOrQueue(s: Session, text: string, original = text, submissionId?: number): Promise<void> {
    // A mirror whose start has not attached has no run to steer yet: the message waits in the queue.
    const starting = remoteStart(s.id);
    if (starting && starting.stage !== 'error') {
      const entry = await addQueueEntry(s.id, text).catch(() => null);
      if (entry) d.notify(`${starting.device} is still starting this task; your message is queued for after it.`);
      else d.restoreComposer(s, original, [], [], submissionId);
      refreshComposer(s);
      return;
    }
    try {
      await steer(s, text, original, submissionId);
    } catch (error) {
      // A host that has not approved this device would refuse it queued too: say so, keep the text.
      if (d.remoteRefusal(s, error)) { d.restoreComposer(s, original, [], [], submissionId); refreshComposer(s); return; }
      // Not taken mid-turn: keep it for after the run instead of losing it.
      const reason = errorText(error);
      d.notifyError(/\bqueued\b/i.test(reason) ? reason : `${reason} Queued instead.`);
      const entry = await addQueueEntry(s.id, text).catch(() => null);
      if (entry) notSteered.set(entry.id, reason);
      else d.restoreComposer(s, original, [], [], submissionId);
      refreshComposer(s);
    }
  }
  /** Steers a queued entry; it leaves the queue only once the running turn has taken it. */
  async function steerQueued(s: Session, id: string, sendNow = false): Promise<void> {
    const entry = queueOf(s.id).find(item => item.id === id); if (!entry || steeringQueued.has(id)) return;
    if (entry.attachments.length) { d.notify('Queued messages with attachments are sent after the run.'); return; }
    const starting = remoteStart(s.id);
    if (starting && starting.stage !== 'error') { d.notify(`${starting.device} is still starting this task; the message stays queued.`); return; }
    // Refused once already: it waits for the run to end rather than failing on every click.
    if (notSteered.get(id) === NOT_FROM_YOU) { d.notifyError(NOT_FROM_YOU); return; }
    let retained: string | undefined;
    let finishCleanup!: (retained?: string) => void;
    const retainedId = new Promise<string | undefined>(resolve => { finishCleanup = resolve; });
    function cleanupFailed(): void {
      retained = id;
      setQueueHold(s.id, 'failed');
      d.notifyError('The agent accepted this message, but it could not be removed from the queue. Remove it before resuming to avoid sending it again.');
    }
    let fallingBack = false, accepted = false;
    steeringQueued.add(id); refreshComposer(s);
    try {
      const saved = await steer(s, entry.text, entry.text, undefined, id, retainedId);
      accepted = true;
      if (!saved) return cleanupFailed();
      const token = queueReadTokens.get(s.id);
      const taken = await call('queue_take_steered', { id, text: entry.text });
      // Another tab saved an edit after delivery. Never fall back to Stop and Send if the reread fails.
      if (taken === false) await refreshChangedQueue(s.id).catch(d.report);
      else applyQueueUpdate(s.id, token, () => queueOf(s.id).filter(item => item.id !== id));
    } catch (error) {
      if (accepted) return cleanupFailed();
      // The agent-facing refusal is for agents; the person at this Mac reads why, and the entry stays queued.
      const reason = errorText(error);
      if (/^This message is already being steered\./.test(reason)) { d.notifyError(reason); return; }
      if (/^Not delivered:/.test(reason)) {
        if (queueOf(s.id).some(item => item.id === id)) notSteered.set(id, NOT_FROM_YOU);
        d.notifyError(NOT_FROM_YOU); return;
      }
      // Send now must not stop the run for an entry that is gone, or take text edited elsewhere. Respect native's refusal
      // even if the refresh fails or the edit has already been undone.
      const token = queueReadTokens.get(s.id);
      const fresh = await readQueue(s.id).catch(() => undefined);
      const saved = fresh?.find(item => item.id === id);
      if (!/^This queued message was changed\b/.test(reason) && (!fresh || saved?.text === entry.text)) {
        fallingBack = sendNow;
        throw error;
      }
      if (fresh) applyQueueUpdate(s.id, token, () => fresh);
      d.notifyError(reason);
    } finally {
      finishCleanup(retained);
      steeringQueued.delete(id); refreshComposer(s);
      // Run end may have skipped this entry during the reread. Send now owns its own fallback.
      if (!fallingBack && !d.isRunning(s.id) && queueOf(s.id).some(item => item.id === id)) d.run(dispatchQueue(s.id));
    }
  }
  async function saveQueueEdit(s: Session | undefined): Promise<void> {
    if (!s) return;
    const edit = state.queueEditing.get(s.id);
    const entry = queueOf(s.id).find(item => item.id === edit?.id);
    if (!edit || !entry) return;
    const original = edit.text, text = original.trim();
    await mutateQueue(s.id, () => call<QueuedMessage>('queue_update', { id: entry.id, text, attachments: entry.attachments, attended: true }),
      updated => queueOf(s.id).map(item => item.id === entry.id ? updated : item));
    if (state.queueEditing.get(s.id) === edit && edit.text === original) state.queueEditing.delete(s.id);
    refreshComposer(s);
  }
  /** Redraws the composer that shows `s`: the main one, or the By the way panel's. */
  function refreshComposer(s: Session): void { if (s.id === state.sessionId) d.renderComposer(); else d.btw().refresh(); }
  onQueueReorder(async (row, ids) => {
    const s = d.actionTask(row); if (!s) return false;
    try {
      await mutateQueue(s.id, () => call<QueuedMessage[]>('queue_reorder', { sessionId: s.id, ids }), entries => entries);
      refreshComposer(s);
      return true;
    }
    catch (error) { d.report(error); return false; }
  });
  async function queueAction(action: string, element: HTMLElement): Promise<void> {
    const s = d.actionTask(element); if (!s) return;
    const id = element.closest<HTMLElement>('[data-queue-id]')?.dataset.queueId ?? '';
    if (action === 'queue-steer') return steerQueued(s, id).catch(error => { if (!d.remoteRefusal(s, error)) throw error; });
    if (action === 'queue-send-now') return sendQueuedNow(s, id);
    if (action === 'queue-edit') {
      const entry = queueOf(s.id).find(item => item.id === id); if (!entry) return;
      state.queueEditing.set(s.id, { id, text: entry.text });
      refreshComposer(s);
      if (s.id === state.sessionId) document.querySelector<HTMLTextAreaElement>('#composer .queue-edit')?.focus();
      return;
    }
    if (action === 'queue-cancel') { state.queueEditing.delete(s.id); refreshComposer(s); return dispatchQueue(s.id); }
    if (action === 'queue-save') return saveQueueEdit(s);
    if (action === 'queue-remove') {
      await mutateQueue(s.id, () => call('queue_remove', { id }), () => queueOf(s.id).filter(item => item.id !== id));
      refreshComposer(s);
      return;
    }
    if (action === 'queue-resume') { setQueueHold(s.id); refreshComposer(s); await dispatchQueue(s.id); }
  }
  /** Sends this entry now: right away when idle, into the running turn when it can steer, otherwise after stopping the run. */
  async function sendQueuedNow(s: Session, id: string): Promise<void> {
    const entry = queueOf(s.id).find(item => item.id === id); if (!entry) return;
    if (d.isRunning(s.id) && !teams.get(s.id) && !entry.attachments.length) {
      // A refusal (an unattended entry into a run with computer tools) is settled in steerQueued: it stays queued,
      // with no stop and no send.
      try { return await steerQueued(s, id, true); } catch { /* Fall back to a new turn. */ }
    }
    for (const key of clicked.keys()) if (!sendFirst.has(key)) clicked.delete(key);
    clicked.set(s.id, { id, text: entry.text, attachments: entry.attachments });
    if (!d.isRunning(s.id)) { sendFirst.set(s.id, { id }); return dispatchQueue(s.id); }
    sendFirst.set(s.id, { id, stopping: true, hold: state.queueHolds.get(s.id), holdVersion: d.queueHoldVersion?.(s.id) });
    d.runEndings.set(s.id, 'stopped');
    const team = teams.get(s.id) && !s.remoteDevice;
    await call(team ? 'architect_control' : 'stop_session', { attended: true, sessionId: s.id, ...(team ? { action: 'stop' } : {}) });
    d.notify('Stopping the run to send this message…');
  }
  const taking = new Map<string, { asked: boolean }>();
  /** Sends a task's next queued message once it is idle and its queue is not held (Send now skips the hold). */
  async function dispatchQueue(id: string): Promise<void> {
    if (!queueOf(id).length) return;
    // A browser tab never drains on its own: the desktop window (or the headless host) already does, and two
    // drainers would race for the same entry. Explicit Send now (sendFirst) still goes out from here.
    if (webMode && !sendFirst.has(id)) return;
    if (queueDispatchesDuringBoot) { queueDispatchesDuringBoot.add(id); return; }
    await d.ensureBotProjects();
    const task = state.sessions.find(item => item.id === id);
    let first = sendFirst.get(id);
    const next = queueOf(id).find(item => item.id === first?.id) ?? queueOf(id)[0];
    // The clicked message is gone: what is left goes as it would without the click.
    if (first && next?.id !== first.id) { sendFirst.delete(id); clicked.delete(id); first = undefined; }
    // The open thread's team may not be known yet: like sendDraft, wait for its load (openThread dispatches again then),
    // so a team thread's message never goes out as a plain one.
    if (id === state.sessionId && d.threadLoading()) return;
    const release = releasing.get(id);
    if (release && next?.id !== first?.id) { release.asked = true; return; }
    const pendingTake = taking.get(id);
    if (pendingTake) { pendingTake.asked = true; return; }
    if (!task || !next || d.isBotProject(task.projectId) || (state.queueHolds.has(id) && next.id !== first?.id) || state.queueBusy.has(id) || steeringQueued.has(next.id) || next.id === state.queueEditing.get(id)?.id || d.isRunning(id) || d.finishingStreams.has(id) || d.configuringSession(id) || task.archived) return;
    if (limitActive(task)) { setQueueHold(id, 'limited'); if (id === state.sessionId) d.renderComposer(); return; }
    const take = { asked: false };
    taking.set(id, take);
    state.queueBusy.add(id);
    try {
      const expected = first && clicked.get(id);
      clicked.delete(id);
      if (first) sendFirst.delete(id);
      const token = queueReadTokens.get(id);
      const entry = await call<QueuedMessage | null>('queue_take', { id: next.id, automatic: !first, ...(expected ? { expected } : {}) });
      if (!entry) {
        // Undo held the queue before the native take. A newer hold event wins over the snapshot.
        const version = d.queueHoldVersion?.(id);
        const holds = await call<Record<string, HoldReason>>('queue_holds').catch(() => ({ [id]: 'stopped' as const }));
        applyHoldSnapshot(id, version, holds);
      } else {
        applyQueueUpdate(id, token, () => queueOf(id).filter(item => item.id !== entry.id));
        if (id === state.sessionId) d.resetPrewarm();
        await deliverQueued(task, entry);
        return;
      }
    } catch (error) {
      if (first && /^This queued message was changed\b/.test(errorText(error))) {
        const token = queueReadTokens.get(id);
        const fresh = await readQueue(id).catch(() => undefined);
        if (fresh) applyQueueUpdate(id, token, () => fresh);
        // Or the next queue event would send the new text by itself.
        if (!state.queueHolds.has(id)) setQueueHold(id, 'stopped');
        d.notifyError(errorText(error));
        return;
      }
      // Another client (the host window, another tab) took the entry first: show the queue as it is now, no failure.
      if (await queueEntryClaimed(id, next.id, error)) return;
      setQueueHold(id, 'failed'); if (!d.remoteRefusal(task, error)) d.notifyError(errorText(error));
      return;
    } finally { taking.delete(id); state.queueBusy.delete(id); if (id === state.sessionId) d.renderComposer(); d.renderNavigation(); }
    // Resume may have tried to dispatch while the null take was still busy reading holds.
    if (take.asked && !state.queueHolds.has(id) && !deletedSessions.has(id)) await dispatchQueue(id);
  }
  /** Whether a failed `queue_take` lost the entry to another client; refreshes the queue when it did. */
  async function queueEntryClaimed(id: string, entryId: string, error: unknown): Promise<boolean> {
    if (!/not found|already|missing/i.test(errorText(error))) return false;
    try {
      const token = queueReadTokens.get(id);
      const fresh = await readQueue(id);
      if (fresh.some(item => item.id === entryId)) return false;
      applyQueueUpdate(id, token, () => fresh);
      return true;
    } catch (cause) {
      console.warn('Could not refresh the queue after a claimed entry:', cause);
      return false;
    }
  }
  /** Starts a turn with a queued message (keeps its native origin) or a made-up one (no id) with a click's or follow-up's `origin`. */
  async function deliverQueued(task: Session, entry: QueuedMessage, origin?: SendOrigin): Promise<void> {
    const promptItems = entry.attachments.filter(item => item.kind !== 'path') as unknown as PromptAttachment[];
    const paths = entry.attachments.flatMap(item => item.kind === 'path' ? [item.path] : []);
    let sent: Message | undefined;
    try {
      const files = await Promise.all(paths.map(async path => { const content = await d.projectFileText(task, path); return `\n\nFile context: ${path}\n\`\`\`\n${content.slice(0, 32768)}\n\`\`\``; }));
      // A side thread's queued follow-up carries the main thread's news like any /btw message.
      const btw = d.btwMainOf(task.id), context = btw ? await d.btwContext(btw.main, btw.link) : undefined;
      const content = entry.text + files.join('') + d.attachments.contextFor(promptItems) + (context?.text ?? '');
      const sentAt = Date.now();
      task.lastPromptAt = sentAt; task.draft = false; d.pendingPromptActivity.set(task.id, sentAt);
      // Published: text typed since the message was queued is the thread's own now, not its project's New task text.
      state.drafts.reclaim(task.id);
      d.stream(task.id).lastPromptAt = sentAt; d.stream(task.id).startedAt = Math.min(d.stream(task.id).startedAt, sentAt); d.stream(task.id).status = 'Starting agent'; task.status = 'running'; task.taskStage = 'in_progress'; task.completedAt = null;
      sent = d.sentPrompt(task, content, sentAt);
      if (task.id === state.sessionId) { state.messages = [...state.messages, sent]; d.render(); } else d.renderNavigation();
      d.btw().sent(task.id, sent);
      await call(teams.get(task.id) && !task.remoteDevice ? 'architect_start' : 'send_message', { sessionId: task.id, text: content, imageIds: d.attachments.imageIds(promptItems), moodboardIds: [], ...(entry.id ? { queueEntryId: entry.id } : {}), ...origin });
      // Recorded once sent, unless a New side thread replaced the link meanwhile.
      if (btw && context && readLinks(localStorage)[btw.main.id]?.sideId === task.id) writeLink(localStorage, btw.main.id, { ...readLinks(localStorage)[btw.main.id], seenId: context.link.seenId });
    } catch (error) {
      // Put it back at the front and hold, so nothing is lost or sent out of order.
      setQueueHold(task.id, 'failed');
      d.pendingPromptActivity.delete(task.id); task.status = 'idle'; d.deleteStream(task.id); if (sent) d.dropMirrorPrompt(task.id, sent);
      // A synthetic entry (no id, e.g. continuing after a limit) was never queued.
      if (entry.id) {
        const restored = await mutateQueue(task.id, () => call<QueuedMessage>('queue_restore', { entry }),
          item => [item, ...queueOf(task.id).filter(queued => queued.id !== item.id)]).catch(() => null);
        if (!restored) d.notifyError('A queued message could not be put back; it was not sent.');
      }
      throw error;
    }
  }
  return {
    steeringQueued, notSteered,
    queueOf, setQueue, mutateQueue, addQueueEntry, refreshChangedQueue, reloadOpenQueue, setQueueHold,
    restoreRestartQueues, finishBootQueues,
    steers, steer, steerEvent, forgetSteers, steerOrQueue, saveQueueEdit, refreshComposer, queueAction,
    dispatchQueue, deliverQueued,
  };
}
