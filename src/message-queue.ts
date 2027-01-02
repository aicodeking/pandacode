/** The queue above the composer: follow-ups typed while an agent works, delivered in order. */
import { escape, icon } from './dom';
import { unattendedMarks } from './app-mentions';

export interface QueuedMessage {
  id: string;
  sessionId: string;
  position: number;
  text: string;
  /** Prompt attachments and mentioned file paths, as the composer described them. */
  attachments: QueuedAttachment[];
  createdAt: number;
  updatedAt: number;
  /** Nobody at this Mac queued it (native sets it; a value sent back is ignored). */
  unattended?: boolean;
  /** Meant for another computer (a start there that made no task, or linked before this came): native never sends it here by itself. */
  elsewhere?: boolean;
}
export type QueuedAttachment = { kind: 'path'; path: string } | ({ kind: 'image' | 'document' | 'folder' | 'sketch' } & Record<string, unknown>);

export type HoldReason = 'restart' | 'failed' | 'stopped' | 'limited' | 'reset';
export const HOLD_LABEL: Record<HoldReason, string> = {
  restart: 'Paused after restart',
  failed: 'Paused after the run failed',
  stopped: 'Paused after you stopped the run',
  limited: 'Paused until the usage limit resets',
  reset: 'The usage limit has reset',
};

/** Shown instead of a hold's label while such a queue waits, with the button that sends it here after all. */
const ELSEWHERE_LABEL = 'Meant for another computer. Not sent.', RUN_HERE = 'Run on this computer';

export interface QueueView {
  entries: QueuedMessage[];
  hold: HoldReason | null;
  running: boolean;
  steerable: boolean;
  /** Send now can start a turn here (bot conversations drain natively, so they cannot). */
  sendable: boolean;
  editingId: string | null;
  busy: boolean;
  /** Entries whose steer is in flight; they leave the queue once it is taken. */
  steering: ReadonlySet<string>;
  /** Entries whose last steer did not land, with the reason (shown as a "Not steered" badge). */
  notSteered?: ReadonlyMap<string, string>;
  /** The computer a pending start of this task is on: nothing runs yet, so no entry can be steered, sent or resumed. */
  starting?: string;
  /** Name of the agent holding the queue, for "Waiting – {name} is working". */
  agentName?: string;
}
const SPINNER = '<span class="support-spinner" aria-hidden="true"></span>';

function attachmentLabel(entry: QueuedMessage): string {
  const count = entry.attachments.length;
  return count ? `<span class="queue-attachments" title="${count} ${count === 1 ? 'attachment' : 'attachments'}">${icon('attach')}${count}</span>` : '';
}

function row(entry: QueuedMessage, index: number, view: QueueView): string {
  if (entry.id === view.editingId) {
    return `<li class="queue-row editing" data-queue-id="${escape(entry.id)}" tabindex="-1"><div class="queue-edit-head"><span class="queue-badge">Editing</span><span class="queue-edit-notice" role="note">You are editing a queued message. Save or cancel the edit to let it run.</span></div><textarea class="queue-edit" aria-label="Edit queued message" rows="2">${escape(entry.text)}</textarea>
      <div class="queue-edit-actions"><button type="button" class="secondary-button" data-action="queue-cancel">Cancel edit</button><button type="button" class="primary-button" data-action="queue-save">Save</button></div></li>`;
  }
  const preview = escape(entry.text.slice(0, 60));
  if (view.steering.has(entry.id)) {
    return `<li class="queue-row steering" data-queue-id="${escape(entry.id)}" aria-busy="true"><span class="queue-index" aria-hidden="true">${icon('spark')}</span>
    <span class="queue-text" title="${escape(entry.text)}">${escape(entry.text.split('\n')[0] || '(attachments only)')}</span><span class="queue-status" role="status">${SPINNER}Steering…</span></li>`;
  }
  const failure = view.notSteered?.get(entry.id);
  // Pre-upgrade rows read as unattended (column DEFAULT 1): the mark means something only while computer use is on
  // (the switch alone: computer tools are offered without Accessibility, and a steer into such a run is refused).
  // ponytail: read at render time, so a flip shows on the composer's next render, not at once.
  const marks = entry.unattended === true ? unattendedMarks()?.(entry.id, failure) : undefined;
  const steer = !view.starting && !marks?.refused && view.running && view.steerable && !view.busy && !entry.attachments.length ? `<button type="button" class="queue-now" data-action="queue-steer" title="${marks?.steerTitle ?? 'Steer message'}" aria-label="Steer now: ${preview}">${icon('spark')}<span>Steer</span></button>` : '';
  // Refused into this run: Send now could only repeat the refusal. The badge's help says how to send it as the user's.
  const here = Boolean(entry.elsewhere) && !view.running;
  const sendNow = !view.starting && view.sendable && !view.busy && !(marks?.refused && view.running) ? `<button type="button" class="queue-now" data-action="queue-send-now" title="${here ? RUN_HERE : !view.running ? 'Send this now' : view.steerable && !entry.attachments.length ? 'Send into the running turn' : 'Stop the run and send this next'}" aria-label="${here ? RUN_HERE : 'Send now'}: ${preview}">${icon('forward')}<span>${here ? RUN_HERE : 'Send now'}</span></button>` : '';
  const movable = !view.busy && view.entries.length > 1;
  const reorder = movable ? 'Drag to reorder, or press Alt with an arrow key.' : '';
  // The "Not started here" badge already carries the refusal in its help text.
  const description = failure === undefined || marks ? reorder : `Not steered. ${failure} ${reorder}`.trim();
  const feedback = marks ? `<span class="queue-feedback">${marks.badge}</span>` : failure === undefined ? '' : `<span class="queue-feedback"><span class="queue-badge warn" title="${escape(failure)}" tabindex="0" aria-description="${escape(failure)}">${icon('alert')}Not steered</span><span class="queue-reason">${escape(failure)}</span></span>`;
  return `<li class="queue-row" data-queue-id="${escape(entry.id)}" draggable="${movable ? 'true' : 'false'}" tabindex="0" aria-label="Queued message ${index + 1}${marks ? ', not started here' : ''}: ${preview}"${description ? ` aria-description="${escape(description)}"` : ''}${movable ? ' aria-keyshortcuts="Alt+ArrowUp Alt+ArrowDown"' : ''}><span class="queue-index" aria-hidden="true">${icon('spark')}${movable ? icon('grip', 'queue-grip') : ''}</span>
    <span class="queue-content"><span class="queue-text" title="${escape(entry.text)}">${escape(entry.text.split('\n')[0] || '(attachments only)')}</span>${attachmentLabel(entry)}${feedback}</span>
    <span class="queue-actions">${steer}${sendNow}<button type="button" class="icon-button" data-action="queue-edit" aria-label="Edit queued message ${index + 1}" title="Edit message" ${view.busy ? 'disabled' : ''}>${icon('edit')}</button><button type="button" class="icon-button" data-action="queue-remove" aria-label="Remove queued message ${index + 1}" title="Delete message" data-held="${view.hold ? '1' : ''}" ${view.busy ? 'disabled' : ''}>${icon('trash')}</button></span></li>`;
}

/** The running queue's status markup; main.ts patches it in place with the same markup when the agent's name lands. */
export function waitingStatus(agentName?: string): string {
  return agentName ? `Waiting<span class="queue-agent"> – ${escape(agentName)} is working</span>` : 'Sends when the agent finishes';
}

/** Markup for the queue panel, or an empty string when nothing is queued. */
export function queuePanel(view: QueueView): string {
  if (!view.entries.length) return '';
  const count = view.entries.length;
  // A limit is resolved from its banner (Continue now or Resume at reset), so the queue offers no Resume then.
  // Running: its start is still pending, or this is another run.
  const elsewhere = !view.running && view.entries.some(entry => entry.elsewhere);
  const resume = view.hold === 'limited' && !elsewhere ? '' : `<button type="button" class="queue-resume" data-action="queue-resume" ${view.busy ? 'disabled' : ''}>${elsewhere ? RUN_HERE : view.running ? 'Resume after this run' : 'Resume'}</button>`;
  const status = view.starting ? `<span class="queue-hold">Sends after ${escape(view.starting)} starts the task.</span>` : view.hold || elsewhere ? `<span class="queue-hold">${elsewhere ? ELSEWHERE_LABEL : HOLD_LABEL[view.hold!]}</span>${resume}`
    : `<span class="queue-next">${view.running ? waitingStatus(view.agentName) : `${SPINNER}Sending next…`}</span>`;
  return `<section class="queue-panel" aria-label="Queued messages"><header class="queue-heading"><strong>Queued</strong><span class="queue-count">${count}</span>${status}</header><ol class="queue-list">${view.entries.map((entry, index) => row(entry, index, view)).join('')}</ol></section>`;
}

/** Remembers the queue control that has focus in `root`. The result, called after a redraw, gives focus back to that
 * control (preserving `.queue-edit`'s text and selection while editing), or to its row (the first one for the heading's button) when it is gone. */
export function queueFocus(root: ParentNode & Node): (() => void) | undefined {
  const active = document.activeElement as HTMLElement | null;
  if (!active?.closest('.queue-panel') || !root.contains(active)) return undefined;
  const id = active.closest<HTMLElement>('[data-queue-id]')?.dataset.queueId, action = active.dataset.action;
  const editing = Boolean(active.classList?.contains('queue-edit'));
  const editValue = editing && 'value' in active ? (active as HTMLTextAreaElement).value : undefined;
  const editStart = editing && 'selectionStart' in active ? (active as HTMLTextAreaElement).selectionStart : null;
  const editEnd = editing && 'selectionEnd' in active ? (active as HTMLTextAreaElement).selectionEnd : null;
  const editDir = editing && 'selectionDirection' in active ? (active as HTMLTextAreaElement).selectionDirection : undefined;
  return () => {
    if (active.isConnected || (document.activeElement && document.activeElement !== document.body)) return;
    const row = root.querySelector<HTMLElement>(id ? `.queue-row[data-queue-id="${CSS.escape(id)}"]` : '.queue-row');
    if (editing) {
      const edit = row?.querySelector<HTMLTextAreaElement>('.queue-edit');
      if (edit) {
        if (editValue !== undefined && edit.value !== editValue) edit.value = editValue;
        edit.focus({ preventScroll: true });
        if (editStart !== null && editEnd !== null && typeof edit.setSelectionRange === 'function') {
          edit.setSelectionRange(editStart, editEnd, editDir ?? undefined);
        }
        return;
      }
      row?.focus({ preventScroll: true });
      return;
    }
    const scope = id ? row : root.querySelector<HTMLElement>('.queue-heading');
    const again = action ? scope?.querySelector<HTMLElement>(`button[data-action="${CSS.escape(action)}"]:not(:disabled)`) : null;
    (again ?? row)?.focus({ preventScroll: true });
  };
}

/** The order of ids once `id` has moved to `target`: dragged down it lands after that row, dragged up before it. */
export function moved(ids: readonly string[], id: string, target: number): string[] {
  const from = ids.indexOf(id), to = Math.max(0, Math.min(ids.length - 1, target));
  if (from < 0 || from === to) return [...ids];
  const rest = ids.filter(other => other !== id);
  return [...rest.slice(0, to), id, ...rest.slice(to)];
}

const LIVE = 'queue-live';
function announce(text: string): void {
  let live = document.getElementById(LIVE);
  if (!live) { live = document.createElement('div'); live.id = LIVE; live.className = 'sr-only'; live.setAttribute('role', 'status'); live.setAttribute('aria-live', 'polite'); document.body.append(live); }
  live.textContent = '';
  live.textContent = text;
}
const rowOf = (id: string): HTMLElement | null => document.querySelector<HTMLElement>(`.queue-row[data-queue-id="${CSS.escape(id)}"]`);
/** Each list is its own thread's queue: the main prompt's, or the By the way panel's beside it. */
const idsIn = (list: Element): string[] => [...list.querySelectorAll<HTMLElement>(':scope > .queue-row')].map(row => row.dataset.queueId ?? '');

let reorder: (row: HTMLElement, ids: string[]) => Promise<boolean> = async () => false;
/** main.ts saves the order for the thread the row belongs to; false when it could not. */
export function onQueueReorder(handler: typeof reorder): void { reorder = handler; }

async function moveTo(row: HTMLElement, target: number): Promise<void> {
  const list = row.closest('.queue-list'), id = row.dataset.queueId ?? '';
  if (!list) return;
  const ids = idsIn(list), next = moved(ids, id, target);
  if (next.join('\0') === ids.join('\0') || !await reorder(row, next)) return;
  announce(`Moved queued message to position ${next.indexOf(id) + 1} of ${next.length}.`);
  // The By the way panel redraws on the next frame.
  requestAnimationFrame(() => rowOf(id)?.focus());
}

let dragged: HTMLElement | null = null;
function dropTarget(event: DragEvent): HTMLElement | null { return (event.target as HTMLElement | null)?.closest<HTMLElement>('.queue-list > .queue-row') ?? null; }
const clearDropLine = (): void => document.querySelectorAll('.queue-row.drag-over').forEach(other => other.classList.remove('drag-over', 'drag-over-after'));
function installQueueInteractions(): void {
  document.addEventListener('dragstart', event => {
    const row = dropTarget(event); if (!row || row.classList.contains('editing')) return;
    dragged = row; row.classList.add('dragging');
    event.dataTransfer?.setData('text/plain', row.dataset.queueId ?? ''); if (event.dataTransfer) event.dataTransfer.effectAllowed = 'move';
  });
  document.addEventListener('dragover', event => {
    if (!dragged) return;
    const row = dropTarget(event), list = dragged.closest('.queue-list');
    clearDropLine();
    if (!row || !list || row.parentElement !== list) return;
    event.preventDefault();
    if (row === dragged) return;
    // The line shows where it lands: below the row when it moves down, above it when it moves up.
    const ids = idsIn(list), down = ids.indexOf(dragged.dataset.queueId ?? '') < ids.indexOf(row.dataset.queueId ?? '');
    row.classList.add('drag-over'); row.classList.toggle('drag-over-after', down);
  });
  document.addEventListener('dragend', () => { dragged = null; clearDropLine(); document.querySelectorAll('.queue-row.dragging').forEach(row => row.classList.remove('dragging')); });
  document.addEventListener('drop', event => {
    const row = dropTarget(event), source = dragged, list = source?.closest('.queue-list');
    if (!row || !source || !list || row.parentElement !== list) return;
    event.preventDefault();
    void moveTo(source, idsIn(list).indexOf(row.dataset.queueId ?? ''));
  });
  document.addEventListener('keydown', event => {
    if (!event.altKey || (event.key !== 'ArrowUp' && event.key !== 'ArrowDown')) return;
    const row = (event.target as HTMLElement | null)?.closest<HTMLElement>('.queue-list > .queue-row'); if (!row || row.getAttribute('draggable') !== 'true') return;
    event.preventDefault();
    void moveTo(row, idsIn(row.parentElement!).indexOf(row.dataset.queueId ?? '') + (event.key === 'ArrowUp' ? -1 : 1));
  });
  // Deleting while the queue is held asks first: the held message would otherwise vanish unseen.
  document.addEventListener('click', event => {
    const target = event.target as HTMLElement | null, button = target?.closest<HTMLElement>('[data-action="queue-remove"]');
    if (button && button.dataset.held === '1' && !button.dataset.confirmed) {
      event.stopImmediatePropagation(); event.preventDefault();
      const row = button.closest<HTMLElement>('.queue-row'); if (!row || row.querySelector('.queue-confirm')) return;
      row.insertAdjacentHTML('beforeend', `<div class="queue-confirm" role="alertdialog" aria-label="Delete queued message?"><strong>Delete queued message?</strong><button type="button" class="secondary-button" data-queue-keep>Keep</button><button type="button" class="primary-button" data-action="queue-remove" data-confirmed="1">Delete</button></div>`);
      row.querySelector<HTMLElement>('[data-queue-keep]')?.focus(); return;
    }
    if (target?.closest('[data-queue-keep]')) { const row = target.closest<HTMLElement>('.queue-row'); row?.querySelector('.queue-confirm')?.remove(); row?.focus(); }
  }, true);
}
installQueueInteractions();
