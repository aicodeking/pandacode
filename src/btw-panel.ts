// The inspector's "By the way" tab: one side thread beside the main thread (docs/btw.md).
// It draws the side thread with the main transcript's own renderers and composer pieces,
// supplied by main.ts through the host, so both read and behave alike.
import './btw.css';
import { escape, icon, isImeKey } from './dom';
import { TITLE_PREFIX, parseBtw } from './btw';
import { errorText } from './error-text';
import { applyRestoredDraft, type RestoredDraft } from './composer-restore';
import type { DraftRestoreLedger } from './response-handoff';
import { mountFileMentions, type MentionEntry } from './file-mentions';
import { mountSlashCommands, type SlashCommand } from './slash-commands';
import { cancelPassiveWork, cancelStreamWork, endTypingBurst, schedulePassiveWork, scheduleStreamWork } from './stream-priority';
import { noteBtwSession } from './transcript-view-memory';
import type { Message, MessagePage, ProviderId, Session } from './types';

/** Gives a new side thread the choices made in the panel before it existed; an error names the setting that failed.
 *  The draft stays until createBtw has finished, so a failure keeps the choices for another try. */
export async function applyBtwDraft(call: BtwPanelHost['call'], draft: Session, side: Session): Promise<Session> {
  const step = async <T>(setting: string, work: () => Promise<T>): Promise<T> => {
    try { return await work(); } catch (error) { throw new Error(`The side thread could not use the ${setting} you picked. ${errorText(error)}`); }
  };
  let current = side;
  if (draft.provider !== current.provider || (draft.model || 'default') !== (current.model || 'default')) current = await step('model', () => call<Session>('configure_session', { sessionId: current.id, provider: draft.provider, model: draft.model }));
  if ((draft.reasoningEffort ?? null) !== (current.reasoningEffort ?? null)) current = await step('reasoning effort', () => call<Session>('set_reasoning_effort', { sessionId: current.id, reasoningEffort: draft.reasoningEffort ?? null }));
  if (draft.mode !== current.mode) { await step('permissions', () => call('update_session', { attended: true, sessionId: current.id, mode: draft.mode })); current = { ...current, mode: draft.mode }; }
  return current;
}
export interface BtwPanelHost {
  committedDrafts: DraftRestoreLedger;
  call<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  mainId(): string;
  generation(): number;
  /** The side thread shown for the current main thread, if any. */
  side(mainId?: string): { session: Session; hiddenThrough: number } | undefined;
  running(sideId: string): boolean;
  reportVisible(): Promise<unknown> | undefined;
  hydrateLive(sideId: string, page: MessagePage): void;
  sendBlocked(sideId: string): boolean;
  /** A live or just-finished turn is on screen for the side thread. */
  streaming(sideId: string): boolean;
  waiting(sideId: string): boolean;
  mainRunning(): boolean;
  draft(sideId: string): string;
  setDraft(sideId: string, text: string): void;
  fullPrompt(): HTMLTextAreaElement | null;
  resizeFullPrompt(): void;
  /** The saved rows that show while `messages` stream (the main transcript's slice). */
  visible(sideId: string, messages: Message[]): Message[];
  /** Replaces every row of `log` before `region` with the saved turns, as the main transcript draws them. */
  renderRows(log: HTMLElement, region: HTMLElement, side: Session, visible: Message[], all: Message[], follow: () => void): void;
  paintStream(region: HTMLElement, sideId: string, log: HTMLElement): void;
  releaseStream(region: HTMLElement): void;
  /** The approval bar and queue above the prompt. */
  aboveHtml(side: Session): string;
  /** The composer toolbar: model, effort and permissions, then Steer and Send or Stop. */
  toolsHtml(side: Session | undefined): string;
  /** A menu is open or opening from an element inside `root`, so it must not be replaced. */
  menuBusy(root: HTMLElement): boolean;
  workspacePath(): string;
  providerFor(sideId: string): ProviderId | undefined;
  bindActions(root: HTMLElement): void;
  /** Sends for the original main thread, creating its side thread if needed. False if that composer lost ownership. */
  send(text: string, ownsPanel: () => boolean, mainId: string): Promise<boolean>;
  queue(side: Session, text: string): Promise<void>;
  steer(side: Session, text: string, original: string, submissionId: number): Promise<void>;
  /** Runs an app slash command on the side thread: false when `text` is not one, a string to send instead, else true. */
  command(side: Session, text: string, ownsPanel: () => boolean): Promise<boolean | string>;
  openFull(sideId: string): void;
  newThread(): void;
  close(): void;
  insertMain(text: string): void;
  report(error: unknown): void;
}

type UnlinkedDraft = { mainId: string; text: string; sending: boolean; sideId?: string; forgotten?: boolean };
type DraftKey = string | UnlinkedDraft;
type ComposerBinding = { mainId: string; key: DraftKey; field: HTMLTextAreaElement };

/** The header, log and composer are built once; updates touch only what changed, so typing,
 *  the caret, IME composition, open menus and folded tools survive streaming. */
export class BtwPanel {
  private root?: HTMLElement;
  private messages: Message[] = [];
  private loadedFor = '';
  private rowsKey = '';
  private frame = 0;
  private retry = 0;
  private awaiting = false;
  /** Edit was pressed on a queued message here: the editor the next redraw adds takes focus. */
  private editing = false;
  private tick = 0;
  private pageRequest = 0;
  private stick = true;
  private pickers?: { sideId: string; dispose: () => void };
  private unlinkedDrafts = new Map<string, UnlinkedDraft>();
  private binding?: ComposerBinding;
  constructor(private host: BtwPanelHost) {}

  hasUnlinkedDraft(mainId: string): boolean {
    const draft = this.unlinkedDrafts.get(mainId);
    return Boolean(draft && (draft.text.trim() || draft.sending));
  }
  forgetUnlinkedDraft(mainId: string): void {
    const draft = this.unlinkedDrafts.get(mainId);
    if (draft) {
      draft.forgotten = true;
      this.host.committedDrafts.forget([draft]);
      this.unlinkedDrafts.delete(mainId);
    }
    if (this.binding && typeof this.binding.key !== 'string' && this.binding.key.mainId === mainId) {
      this.binding.key.forgotten = true;
      this.host.committedDrafts.forget([this.binding.key]);
    }
  }
  moveUnlinkedDraft(from: string, to: string): void {
    const draft = this.unlinkedDrafts.get(from);
    if (draft) {
      this.unlinkedDrafts.delete(from);
      draft.mainId = to;
      this.unlinkedDrafts.set(to, draft);
      if (this.binding?.key === draft) this.binding.mainId = to;
      return;
    }
    if (this.binding && typeof this.binding.key !== 'string' && this.binding.key.mainId === from) {
      this.binding.mainId = to;
      this.binding.key.mainId = to;
    }
  }

  show(target: HTMLElement): void {
    if (this.root?.parentElement !== target) {
      this.dispose();
      target.replaceChildren(this.build());
    }
    this.update();
  }
  /** Hidden: the next `show` reloads, so nothing stale comes back. */
  dispose(): void {
    cancelPassiveWork(this);
    cancelStreamWork(this);
    const region = this.root?.querySelector<HTMLElement>('.btw-stream-region');
    if (region) this.host.releaseStream(region);
    this.awaiting = false;
    this.pickers?.dispose(); this.pickers = undefined;
    this.root = undefined; this.loadedFor = ''; this.rowsKey = ''; this.messages = []; this.pageRequest++;
    noteBtwSession('');
    this.binding = undefined;
    cancelAnimationFrame(this.frame); this.frame = 0; clearTimeout(this.retry);
  }
  /** The id of the side thread on screen, if the panel shows one. */
  shownId(): string | undefined { return this.root?.isConnected ? this.loadedFor || undefined : undefined; }
  /** Passive events share a post-paint write. Approvals and prompts for input use the next frame. */
  event(sessionId: string, kind: string): void {
    if (!this.root?.isConnected || sessionId !== this.loadedFor) return;
    if (kind === 'steer') this.tick++;
    // A normal finish publishes its saved page itself. Reconnects can discard
    // the live stream first and need a fresh page here.
    if (kind === 'done' && !this.host.streaming(sessionId)) { this.awaiting = true; void this.reload(); return; }
    if (kind === 'turn_changes') void this.reload(true);
    const urgent = kind === 'steer' || kind === 'approval' || kind === 'approval_cancelled'
      || kind === 'input' || kind === 'input_request' || kind === 'input_cancelled';
    this.refresh(!urgent);
  }
  refresh(passive = true): void {
    if (!this.root?.isConnected || this.frame) return;
    if (passive) schedulePassiveWork(this, () => this.update());
    else {
      cancelPassiveWork(this);
      cancelStreamWork(this);
      this.frame = requestAnimationFrame(() => { this.frame = 0; this.update(); });
    }
  }
  /** The side thread's harness changed: its saved rows are re-read under the new one. */
  harnessChanged(): void { this.rowsKey = ''; void this.reload(); }
  /** A shown side-thread message, for its attachment chips and Copy. */
  message(id: number): Message | undefined { return this.messages.find(m => m.id === id); }
  async reload(passive = false): Promise<void> {
    const sideId = this.loadedFor;
    if (!sideId) return;
    const request = ++this.pageRequest;
    try {
      if (this.host.running(sideId)) await this.host.reportVisible();
      if (request !== this.pageRequest) return;
      const page = await this.host.call<MessagePage>('get_messages', { sessionId: sideId });
      if (request === this.pageRequest) this.acceptPage(sideId, page, passive);
    } catch (error) {
      if (request === this.pageRequest && sideId === this.shownId()) {
        this.awaiting = false;
        this.host.report(error);
      }
    }
  }
  /** The saved page from a reload or the completed response's handoff. */
  acceptPage(sideId: string, page: MessagePage, passive = true): void {
    if (sideId !== this.shownId()) return;
    this.pageRequest++;
    this.awaiting = false;
    this.host.hydrateLive(sideId, page);
    // Keep a sent message until its saved copy arrives while the run is still going.
    const pending = this.host.running(sideId) ? this.messages.filter(m => m.id < 0 && m.role === 'user' && !page.messages.some(saved => saved.role === 'user' && saved.content === m.content)) : [];
    this.messages = [...page.messages, ...pending];
    if (!passive) this.update();
    else if (!this.frame) scheduleStreamWork(this, () => this.update());
  }
  /** The same render that adopts the finished page removes its live turn. */
  finish(sideId: string, page: MessagePage): void {
    this.acceptPage(sideId, page, false);
  }
  focus(): void { this.root?.querySelector<HTMLTextAreaElement>('.btw-input')?.focus(); }
  /** Shows a sent message until the saved one arrives. */
  sent(sideId: string, message: Message): void {
    if (sideId !== this.loadedFor || this.messages.includes(message)) return;
    this.messages = [...this.messages, message]; this.stick = true; this.update();
  }
  unsent(sideId: string, message: Message): void {
    if (sideId !== this.loadedFor) return;
    this.messages = this.messages.filter(m => m !== message); this.update();
  }

  private resize(input = this.root?.querySelector<HTMLTextAreaElement>('.btw-input')): void {
    if (!input) return;
    input.style.height = 'auto';
    input.style.height = Math.min(input.scrollHeight, 180) + 'px';
    input.style.overflowY = input.scrollHeight > input.clientHeight + 1 ? 'auto' : 'hidden';
  }

  private ownsUnlinked(key: UnlinkedDraft): boolean {
    if (key.forgotten || key.sideId || !key.mainId) return false;
    const stored = this.unlinkedDrafts.get(key.mainId);
    return stored === key || (stored === undefined && this.binding?.key === key);
  }

  private syncUnlinkedDraft(key: UnlinkedDraft): void {
    if (key.forgotten || key.sideId || !key.mainId) return;
    if (key.text || key.sending) this.unlinkedDrafts.set(key.mainId, key);
    else if (this.unlinkedDrafts.get(key.mainId) === key) this.unlinkedDrafts.delete(key.mainId);
  }

  /** A linked draft follows its side id. An inspector textarea only owns what it last rendered. */
  private draftField(key: DraftKey): HTMLTextAreaElement | undefined {
    if (typeof key === 'string') {
      const full = this.host.fullPrompt();
      if (full?.dataset.sessionId === key) return full;
    } else if (!this.ownsUnlinked(key)) return undefined;
    const binding = this.binding;
    if (binding?.key === key && binding.mainId === this.host.mainId() && binding.field.isConnected) return binding.field;
    return undefined;
  }

  private storedDraft(key: DraftKey): string {
    return typeof key === 'string' ? this.host.draft(key) : key.text;
  }

  private writeDraft(key: DraftKey, edit: string | ((current: string) => RestoredDraft)): void {
    const field = this.draftField(key);
    const current = field?.value ?? this.storedDraft(key);
    const { text, at } = typeof edit === 'string' ? { text: edit, at: undefined } : edit(current);
    if (typeof key === 'string') this.host.setDraft(key, text);
    else {
      if (!this.ownsUnlinked(key)) return;
      key.text = text;
      this.syncUnlinkedDraft(key);
    }
    if (!field) return;
    if (current !== text) {
      if (at === undefined) field.value = text;
      else applyRestoredDraft(field, current, text, at);
    }
    if (field === this.binding?.field) this.resize(field);
    else this.host.resizeFullPrompt();
  }

  private restoreDraft(key: DraftKey, original: string, id: number): void {
    this.writeDraft(key, current => this.host.committedDrafts.restore(key, original, current, id));
  }

  /** A regular send from a full thread can fail after navigation back to its inspector. */
  restorePanelDraft(sideId: string, edit: (current: string) => RestoredDraft): boolean {
    if (!this.binding || this.draftField(sideId) !== this.binding.field) return false;
    this.writeDraft(sideId, edit);
    return true;
  }

  /** Move staging into the linked draft before the new sidebar row can be opened. */
  linkDraft(mainId: string, sideId: string): void {
    const draft = this.unlinkedDrafts.get(mainId);
    if (!draft) return;
    this.unlinkedDrafts.delete(mainId);
    draft.sideId = sideId; // A pending first question can still fail after the link is created.
    this.host.committedDrafts.link(draft, sideId);
    if (!draft.text) return;
    this.writeDraft(sideId, current => ({ text: current ? current + '\n\n' + draft.text : draft.text, at: current.length }));
  }

  private build(): HTMLElement {
    this.pickers?.dispose(); this.pickers = undefined; this.rowsKey = '';
    const root = this.root = document.createElement('div');
    root.className = 'btw-panel';
    root.innerHTML = `<header class="btw-head"><div><strong></strong><small role="status"></small></div><div class="btw-actions"><button class="icon-button" data-btw="new" aria-label="New side thread" title="New side thread">${icon('plus')}</button><button class="icon-button" data-btw="open" aria-label="Open side thread as a full thread" title="Open as full thread">${icon('external')}</button><button class="icon-button" data-btw="close" aria-label="Close side thread panel" title="Close">${icon('close')}</button></div></header><div class="inspector-empty btw-empty">${icon('chat')}<h3>No side thread yet</h3><p>Ask something on the side while this task keeps working. Type <code>/btw</code> and a question in the prompt, or write it here.</p></div><div class="transcript btw-transcript" role="log" aria-label="Side thread conversation" aria-live="off" tabindex="0"><div class="btw-stream-region"></div></div><div class="btw-composer-area"><div class="btw-above"></div><form class="composer btw-composer"><textarea class="btw-input" rows="2" spellcheck="false" autocorrect="off" autocapitalize="off" aria-label="Message the side thread"></textarea><div class="composer-toolbar btw-toolbar"></div></form></div>`;
    const input = root.querySelector<HTMLTextAreaElement>('.btw-input')!, log = root.querySelector<HTMLElement>('.btw-transcript')!;
    input.addEventListener('input', () => {
      const binding = this.binding;
      if (binding?.field !== input) return;
      if (this.draftField(binding.key) === input) this.writeDraft(binding.key, input.value);
      else { input.value = this.storedDraft(binding.key); this.resize(input); }
    });
    log.addEventListener('scroll', () => { this.stick = log.scrollHeight - log.scrollTop - log.clientHeight < 48; }, { passive: true });
    root.querySelector('form')!.addEventListener('submit', event => { event.preventDefault(); this.submit(input, false); });
    // Listening on the form lets the slash and @ pickers (on the textarea) take Enter first.
    root.querySelector('form')!.addEventListener('keydown', event => {
      if (event.target !== input || event.key !== 'Enter' || event.shiftKey || isImeKey(event) || event.defaultPrevented) return;
      event.preventDefault(); this.submit(input, event.metaKey || event.ctrlKey);
    });
    // Esc leaves the panel for the main prompt; it never reaches the global stop-the-agent key.
    root.addEventListener('keydown', event => {
      if (event.key !== 'Escape' || isImeKey(event) || event.defaultPrevented) return;
      event.preventDefault(); event.stopPropagation();
      document.querySelector<HTMLTextAreaElement>('#prompt')?.focus();
    });
    // Header and Insert buttons act without taking focus or the text selection.
    root.addEventListener('mousedown', event => { if ((event.target as HTMLElement).closest('.btw-head button, [data-btw-insert]')) event.preventDefault(); });
    root.addEventListener('click', event => {
      if ((event.target as HTMLElement).closest('[data-action="queue-edit"]')) this.editing = true;
      const button = (event.target as HTMLElement).closest<HTMLButtonElement>('[data-btw], [data-btw-insert]');
      const binding = this.binding;
      if (!button || button.disabled || binding?.field !== input || this.draftField(binding.key) !== input) return;
      if (button.dataset.btw === 'new') this.host.newThread();
      else if (button.dataset.btw === 'open' && typeof binding.key === 'string') this.host.openFull(binding.key);
      else if (button.dataset.btw === 'close') this.host.close();
      else if (button.dataset.btw === 'steer') this.submit(input, true);
      else if (button.dataset.btwInsert) {
        const message = this.messages.find(m => String(m.id) === button.dataset.btwInsert);
        if (message) this.host.insertMain(message.content);
      }
    });
    this.host.bindActions(root);
    return root;
  }

  /** Enter sends (a new turn) while idle and queues while the side agent works; ⌘/Ctrl Enter or Steer steers. */
  private submit(input: HTMLTextAreaElement, steer: boolean): void {
    const root = this.root, binding = this.binding;
    if (!root || !binding?.mainId || binding.field !== input || this.draftField(binding.key) !== input) return;
    const { mainId, key } = binding;
    const side = this.host.side(mainId)?.session;
    if (side?.id !== (typeof key === 'string' ? key : undefined)) return;
    const generation = this.host.generation(), unlinked = typeof key === 'string' ? undefined : key;
    if (unlinked?.sending) return;
    const original = input.value, typed = original.trim();
    // `/btw` here just means this side thread.
    const text = parseBtw(typed) ?? typed;
    if (!text) { this.writeDraft(key, ''); return; }
    if (side && this.host.sendBlocked(side.id)) return;
    endTypingBurst();
    const ownsPanel = (owner: string) => this.root === root && root.isConnected && this.host.mainId() === owner;
    this.stick = true;
    if (unlinked) { unlinked.sending = true; this.syncUnlinkedDraft(unlinked); }
    this.writeDraft(key, '');
    const submissionId = this.host.committedDrafts.note(key, original);
    const restore = () => this.restoreDraft(unlinked?.sideId ?? key, original, submissionId);
    const ownsSide = () => ownsPanel(mainId) && this.host.generation() === generation && this.host.side(mainId)?.session.id === side?.id;
    let work: Promise<boolean | void>;
    if (unlinked) {
      work = this.host.send(text, () => ownsPanel(unlinked.mainId), mainId);
    } else if (side) {
      work = this.host.running(side.id) ? (steer ? this.host.steer(side, text, original, submissionId) : this.host.queue(side, text))
        : this.host.command(side, text, ownsSide).then(done => done === true ? undefined : this.host.send(done || text, ownsSide, mainId));
    } else return;
    void work.then(sent => {
      if (sent === false) restore();
    }, error => {
      restore();
      this.host.report(error);
    }).finally(() => { if (unlinked) { unlinked.sending = false; this.syncUnlinkedDraft(unlinked); } this.refresh(false); });
  }

  private mountPickers(field: HTMLTextAreaElement, side: Session): () => void {
    const context = () => this.draftField(side.id) === field ? `${side.id}:${this.host.workspacePath()}` : '';
    const provider = () => this.host.providerFor(side.id) ?? side.provider;
    const slash = mountSlashCommands(field, {
      contextKey: () => `${context()}:${provider()}`, provider,
      snapshot: () => this.host.call<{ commands: SlashCommand[]; warnings: string[] }>('list_slash_commands', { attended: true, sessionId: side.id, cachedOnly: true }),
      load: force => this.host.call<{ commands: SlashCommand[]; warnings: string[] }>('list_slash_commands', { attended: true, sessionId: side.id, force }),
      select: () => {}, // Both pickers dispatch input after changing the field.
    });
    const mentions = mountFileMentions(field, {
      contextKey: context,
      search: query => this.host.call<MentionEntry[]>('search_files', { projectId: side.projectId, sessionId: side.id, query, limit: 40 }),
    });
    return () => { slash.dispose(); mentions.dispose(); };
  }

  private update(): void {
    cancelPassiveWork(this);
    cancelStreamWork(this);
    const root = this.root;
    if (!root?.isConnected) return;
    const side = this.host.side(), input = root.querySelector<HTMLTextAreaElement>('.btw-input')!;
    const mainId = this.host.mainId();
    let key: DraftKey;
    if (side) key = side.session.id;
    else key = this.unlinkedDrafts.get(mainId)
      ?? (this.binding && typeof this.binding.key !== 'string' && this.binding.mainId === mainId && this.ownsUnlinked(this.binding.key)
        ? this.binding.key
        : { mainId, text: '', sending: false });
    if (this.binding?.key !== key || this.binding.mainId !== mainId) {
      this.binding = { mainId, key, field: input };
      const text = this.storedDraft(key);
      if (input.value !== text) { input.value = text; this.resize(input); }
    }
    if (!side) { this.loadedFor = ''; this.messages = []; this.pickers?.dispose(); this.pickers = undefined; }
    else if (side.session.id !== this.loadedFor) {
      this.loadedFor = side.session.id; this.messages = []; this.rowsKey = ''; this.stick = true;
      void this.reload();
    }
    noteBtwSession(this.shownId() ?? '');
    const log = root.querySelector<HTMLElement>('.btw-transcript')!;
    root.querySelector<HTMLElement>('.btw-head')!.hidden = !side;
    root.querySelector<HTMLElement>('.btw-empty')!.hidden = Boolean(side);
    log.hidden = !side;
    this.paintComposer(root, side?.session);
    if (!side) {
      this.clearStream(log.querySelector<HTMLElement>('.btw-stream-region')!);
      return;
    }
    const id = side.session.id, running = this.host.running(id), waiting = this.host.waiting(id);
    const title = side.session.title.startsWith(TITLE_PREFIX) ? side.session.title.slice(TITLE_PREFIX.length) : side.session.title;
    const head = root.querySelector<HTMLElement>('.btw-head strong')!;
    if (head.textContent !== title) { head.textContent = title; head.title = title; }
    const state = waiting ? 'Needs your input' : running ? 'Working' : 'Ready', main = this.host.mainRunning();
    const status = state + (main ? ' · main running' : '');
    const small = root.querySelector<HTMLElement>('.btw-head small')!;
    if (small.textContent !== status) { small.textContent = status; small.title = state + (main ? ' · the main thread is still running' : ''); }
    if (this.pickers?.sideId !== id) {
      this.pickers?.dispose();
      this.pickers = { sideId: id, dispose: this.mountPickers(input, side.session) };
    }
    this.paintThread(log, side.session, side.hiddenThrough);
    if (this.stick) log.scrollTop = log.scrollHeight;
  }

  private paintThread(log: HTMLElement, side: Session, hiddenThrough: number): void {
    const region = log.querySelector<HTMLElement>('.btw-stream-region')!;
    if (this.awaiting) return;
    // Messages a worktree fork copied from the main thread stay hidden.
    const own = this.messages.filter(m => m.id < 0 || m.id > hiddenThrough);
    const visible = this.host.visible(side.id, own);
    const streaming = this.host.streaming(side.id);
    const key = `${side.id}:${side.provider}:${this.tick}:${streaming}:` + visible.map(m => `${m.id}.${m.content.length}`).join(',');
    if (key !== this.rowsKey) {
      this.rowsKey = key;
      this.host.renderRows(log, region, side, visible, own, () => { if (this.stick) log.scrollTop = log.scrollHeight; });
      // Each final answer can go into the main prompt.
      for (const actions of log.querySelectorAll<HTMLElement>('.message.agent-message[data-message-id] > .message-actions')) {
        const messageId = actions.parentElement!.dataset.messageId!;
        actions.insertAdjacentHTML('beforeend', `<button type="button" class="btw-insert" data-btw-insert="${escape(messageId)}" aria-label="Insert this answer into the main prompt" title="Insert into main prompt">${icon('forward')}</button>`);
      }
      if (!visible.length && !streaming) region.insertAdjacentHTML('beforebegin', '<p class="inspector-hint">No messages yet.</p>');
    }
    if (streaming) this.host.paintStream(region, side.id, log);
    // The live turn stays until the saved copy that replaces it has loaded.
    else this.clearStream(region);
  }

  private clearStream(region: HTMLElement): void {
    if (!region.firstChild) return;
    this.host.releaseStream(region);
    region.replaceChildren();
    delete region.dataset.sessionId;
  }

  private paintComposer(root: HTMLElement, side: Session | undefined): void {
    const above = root.querySelector<HTMLElement>('.btw-above')!, toolbar = root.querySelector<HTMLElement>('.btw-toolbar')!;
    const aboveHtml = side ? this.host.aboveHtml(side) : '', toolsHtml = this.host.toolsHtml(side);
    // A control with its menu open is redrawn once the menu has closed.
    const held = (above.dataset.html !== aboveHtml && this.host.menuBusy(above)) || (toolbar.dataset.html !== toolsHtml && this.host.menuBusy(toolbar));
    if (held) { clearTimeout(this.retry); this.retry = window.setTimeout(() => this.refresh(), 150); }
    if (above.dataset.html !== aboveHtml && !this.host.menuBusy(above)) {
      const editing = above.querySelector('.queue-edit');
      above.innerHTML = aboveHtml; above.dataset.html = aboveHtml;
      // Edit on a queued message moves focus into the editor this redraw adds.
      if (!editing && this.editing) above.querySelector<HTMLTextAreaElement>('.queue-edit')?.focus();
      this.editing = false;
    }
    if (toolbar.dataset.html !== toolsHtml && !this.host.menuBusy(toolbar)) {
      // Keep keyboard focus on the same control when it is redrawn.
      const focused = toolbar.contains(document.activeElement) ? (document.activeElement as HTMLElement).dataset.action ?? (document.activeElement as HTMLElement).dataset.btw : undefined;
      toolbar.innerHTML = toolsHtml; toolbar.dataset.html = toolsHtml;
      if (focused) toolbar.querySelector<HTMLElement>(`[data-action="${focused}"], [data-btw="${focused}"]`)?.focus({ preventScroll: true });
    }
    const input = root.querySelector<HTMLTextAreaElement>('.btw-input')!;
    const running = side ? this.host.running(side.id) : false;
    const placeholder = running ? 'Queue a follow-up · ⌘↩ steers now' : 'Ask on the side…';
    if (input.placeholder !== placeholder) {
      input.placeholder = placeholder;
      input.setAttribute('aria-description', running ? 'Enter to queue for when the side agent finishes. Command Enter to steer its running turn.' : 'Enter to send. Shift Enter for a new line. Type / for commands or @ to mention a project file.');
    }
  }
}
