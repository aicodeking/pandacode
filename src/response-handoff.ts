import { escape, icon, markdownCache, markdownHtml } from './dom';
import { errorText } from './error-text';
import type { MessagePage } from './types';
import type { RestoredDraft } from './composer-restore';

type DraftKey = string | object;
type DraftSubmission = { readonly id: number; readonly text: string; readonly restored: boolean };

/** One submission order for a session's full composer, side panel and not-yet-linked draft. */
export function createDraftRestoreLedger() {
  let serial = 0;
  let drafts = new Map<DraftKey, readonly DraftSubmission[]>();
  const update = (key: DraftKey, entries: readonly DraftSubmission[]) => { drafts = new Map(drafts).set(key, entries); };
  return {
    note(key: DraftKey, text: string): number {
      const id = ++serial;
      if (text.trim()) {
        const kept = (drafts.get(key) ?? []).filter(entry => !entry.restored).slice(-15);
        update(key, [...kept, { id, text, restored: false }]);
      }
      return id;
    },
    restore(key: DraftKey, text: string, current: string, id?: number): RestoredDraft {
      if (!text) return { text: current, at: 0 };
      const entries = drafts.get(key) ?? [];
      const own = entries.find(entry => !entry.restored && (id === undefined ? entry.text.trim() === text.trim() : entry.id === id));
      const previous = entries.filter(entry => entry.restored);
      const prefix = previous.map(entry => entry.text).join('\n');
      const present = Boolean(prefix) && (current === prefix || current.startsWith(prefix + '\n'));
      const kept = present ? entries : entries.filter(entry => !entry.restored);
      if (own) update(key, kept.map(entry => entry === own ? { ...entry, text, restored: true } : entry));
      if (!present && current === text) return { text, at: 0 };
      const before = own && present ? previous.filter(entry => entry.id < own.id) : [];
      const at = before.reduce((offset, entry) => offset + entry.text.length + 1, 0);
      if (at > current.length) return { text: current + '\n' + text, at: current.length };
      return { text: current.slice(0, at) + text + (at < current.length ? '\n' : '') + current.slice(at), at };
    },
    /** Preserve the first submission's id when its staged draft gets a session. */
    link(from: DraftKey, to: string): void {
      const entries = drafts.get(from);
      if (!entries) return;
      const next = new Map(drafts);
      next.delete(from);
      next.set(to, [...(drafts.get(to) ?? []), ...entries].sort((a, b) => a.id - b.id));
      drafts = next;
    },
    forget(keys: Iterable<DraftKey>): void {
      const next = new Map(drafts);
      for (const key of keys) next.delete(key);
      drafts = next;
    },
  };
}
export type DraftRestoreLedger = ReturnType<typeof createDraftRestoreLedger>;

export type FinishingStream<Stream> = { stream: Stream; finishedAt: number; error?: string };

interface HandoffHost<Stream> {
  streams: Map<string, FinishingStream<Stream>>;
  hasLiveStream(id: string): boolean;
  visible(id: string): boolean;
  /** The selected pane still needs its saved page when the window is covered or hidden. */
  mounted?(id: string): boolean;
  released?(stream: Stream): void;
  generation(): number;
  reloadSessions(): Promise<void>;
  latestMessagePage(id: string): Promise<MessagePage>;
  redraw(id: string): void;
  acceptPage(id: string, page: MessagePage, generation: number): Promise<void>;
  dispatchQueue(id: string): Promise<void>;
  report(error: unknown): void;
}

export function createResponseHandoff<Stream extends { revision: number }>(host: HandoffHost<Stream>) {
  const { streams } = host;
  const needed = (id: string): boolean => Boolean(host.mounted?.(id) || host.visible(id));

  function release(id: string): void {
    const finishing = streams.get(id);
    streams.delete(id);
    announcedLoadErrors.delete(id);
    if (finishing) host.released?.(finishing.stream);
  }

  async function finish(id: string, finishing: FinishingStream<Stream>): Promise<void> {
    const current = () => streams.get(id) === finishing && !host.hasLiveStream(id);
    if (!retrying.has(id)) finishing.error = undefined;
    finishing.stream.revision++;
    host.redraw(id);
    let saved: MessagePage, generation: number;
    try {
      await host.reloadSessions(); generation = host.generation();
      if (!current() || !needed(id)) return;
      saved = await host.latestMessagePage(id);
      if (!current() || !needed(id)) return;
      // Format before swapping so the saved card is measured at its final height.
      const reply = [...saved.messages].reverse().find(message => message.role === 'assistant')?.content;
      if (reply && !markdownCache.get(reply)) await (markdownCache.settle(reply) ?? markdownHtml(reply)).catch(() => undefined);
      if (!current() || !needed(id)) return;
      finishing.error = undefined;
    } catch (error) {
      if (!current()) return;
      finishing.error = errorText(error); finishing.stream.revision++;
      if (host.visible(id)) host.redraw(id);
      return;
    } finally {
      // Visible failures keep the response and Retry until recovery or the last view closes.
      if (streams.get(id) === finishing && (!finishing.error || !needed(id))) release(id);
    }
    try { await host.acceptPage(id, saved, generation); }
    catch (error) { host.report(error); }
  }

  async function retry(id: string): Promise<void> {
    const finishing = streams.get(id);
    if (!finishing?.error) return;
    if (retrying.has(id)) return;
    const rows = [...document.querySelectorAll<HTMLElement>('.live-retry')].filter(row => row.dataset.sessionId === id);
    const row = rows.find(row => row.contains(document.activeElement)) ?? rows[0];
    const button = row?.querySelector<HTMLButtonElement>('[data-action="retry-response"]');
    const composer = !row ? undefined : row.closest('.btw-panel')?.querySelector<HTMLTextAreaElement>('.btw-input')
      ?? document.querySelector<HTMLTextAreaElement>('#prompt');
    const composerSession = composer?.dataset.sessionId;
    let movedFocus = false;
    const onFocus = (event: FocusEvent) => { if (event.target !== button) movedFocus = true; };
    document.addEventListener('focusin', onFocus);
    retrying.add(id);
    try {
      await finish(id, finishing);
    } finally {
      retrying.delete(id);
      document.removeEventListener('focusin', onFocus);
      if (button) { button.disabled = false; button.setAttribute('aria-busy', 'false'); }
      if (finishing.error && streams.get(id) === finishing) host.redraw(id);
    }
    if (button && !movedFocus) {
      if (finishing.error) button.focus();
      else if (host.visible(id) && composer?.isConnected && composer.dataset.sessionId === composerSession) composer.focus();
    }
    await host.dispatchQueue(id);
  }

  function releaseHidden(includePending = false): void {
    for (const [id, finishing] of streams) {
      if ((!includePending && !finishing.error) || needed(id)) continue;
      release(id);
      // A pending handoff's caller dispatches when the in-flight read settles.
      if (finishing.error && !retrying.has(id)) void host.dispatchQueue(id).catch(host.report);
    }
  }

  return { finish, retry, release, releaseHidden };
}

/** The load error each session's Retry row has already announced. */
const announcedLoadErrors = new Map<string, string>();
const retrying = new Set<string>();
/** A failed saved-page load has its own row after the live errors, rewritten only when its text changes. */
export function paintRetryRow(container: HTMLElement, sessionId: string, loadError?: string): void {
  let retry = container.querySelector<HTMLElement>(':scope>.live-retry');
  if (!loadError) { retry?.remove(); announcedLoadErrors.delete(sessionId); return; }
  if (retry) {
    const button = retry.querySelector<HTMLButtonElement>('[data-action="retry-response"]')!;
    button.disabled = retrying.has(sessionId);
    button.setAttribute('aria-busy', String(button.disabled));
    if (retry.dataset.loadError !== loadError) {
      retry.dataset.loadError = loadError;
      retry.querySelector('.error-row-summary')!.textContent = `Couldn't load the saved response. ${loadError}`;
    }
    return;
  }
  retry = document.createElement('div');
  retry.dataset.sessionId = sessionId;
  retry.className = 'message-error error-row live-retry'; retry.dataset.loadError = loadError;
  if (announcedLoadErrors.get(sessionId) !== loadError) { retry.setAttribute('role', 'alert'); announcedLoadErrors.set(sessionId, loadError); }
  retry.innerHTML = `<div class="error-row-head"><span class="error-row-icon" data-state-tone="danger" aria-hidden="true">${icon('alert')}</span><span class="error-row-summary">Couldn't load the saved response. ${escape(loadError)}</span><button type="button" class="secondary-button" data-action="retry-response">Retry loading response</button></div>`;
  const button = retry.querySelector<HTMLButtonElement>('[data-action="retry-response"]')!;
  button.disabled = retrying.has(sessionId);
  button.setAttribute('aria-busy', String(button.disabled));
  container.append(retry);
}
