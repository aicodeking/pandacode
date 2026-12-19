import { launchComputerStatus, setComputerUseOn } from './app-mentions';
import './computer-use.css';
import { call, subscribe } from './bridge';
import { isImeKey } from './dom';
import { errorText } from './error-text';
import { isolate } from './computer-approval';
import { setIsolationActive } from './tool-trace-computer.ts';
import { type Busy, appList, busyShortText, busyText, busyTitle, HAND_BACK_HELP, handBackHelp, heldShortText, heldText, STOP_HELP, TAKE_OVER_HELP } from './computer-busy-text.ts';
export { busyText, busyShortText, busyTitle, heldShortText, heldText, HAND_BACK_HELP, STOP_HELP, TAKE_OVER_HELP };

/** `computer-busy` event: an act batch or app action started (`busy: true`) or ended (docs/computer-use.md). */
export type ComputerBusyEvent = { app: string; agent: string; busy: boolean; id?: number | string };

const listen = subscribe as (name: string, callback: (event: unknown) => void) => Promise<() => void>;
/** Gap between the chip and the composer / pane edge. */
const GAP = 12;
/** Settings: the chip's inset from the section list's edges, and that list's width before it has laid out. */
const SETTINGS_INSET = 8;
const SETTINGS_NAV = 220;
/** The held state's button. Not "Hand back": the handoff panel already has "Done — hand back". */
const LET_BACK = 'Let agents back in';
/** A Take over that native answers with no held app: the batch had already ended. */
export const NOTHING_HELD = 'Nothing to take over — the agent already finished';
/** The chip stays this long after the last batch ends, so back-to-back batches don't flicker or re-announce. */
export const BUSY_GRACE_MS = 1800;
/** Moves focus to the chip's first button and back, like the toast's and the handoff panel's F6 (they win while they show). */
const SHORTCUT = 'F6';
/** A `computer_take_over` with no reply by then counts as failed: Stop and Take over come back (a late reply still applies). */
export const TAKE_OVER_DEADLINE_MS = 5000;
const TAKE_OVER_LATE = 'Computer use didn’t answer in time.';

function valid(event: unknown): event is ComputerBusyEvent {
  const value = event as Partial<ComputerBusyEvent> | null;
  return Boolean(value) && typeof value!.app === 'string' && typeof value!.agent === 'string' && typeof value!.busy === 'boolean';
}
/** With ids, an id names the batch; without, the first batch of that app and agent. */
const idOf = (value: unknown) => typeof value === 'number' || typeof value === 'string' ? value : undefined;
const same = (a: Busy, b: Busy) => a.id !== undefined && b.id !== undefined ? a.id === b.id : a.app === b.app && a.agent === b.agent;

/** A small glass chip docked at the bottom right of the conversation, above the composer, while any computer batch
 *  runs: `<agent> is using <app> · Take over · Stop`. Take over calls `computer_take_over`: the running batches end
 *  (the agents get "the user took over") but nothing latches, and native keeps the agents out of those apps until Let
 *  agents back in (`computer_hand_back`); meanwhile the chip reads `You have control of <app> · Let agents back in`. A stop or turning
 *  computer use off ends that hold too (native, in memory). Stop is the emergency action:
 *  it calls `computer_stop` (the tray's Stop); native then sends `computer-stopped`, whose toast says it worked. Each batch edge is one event, so overlapping batches are counted. */
export function installComputerBusy(onError: (message: string) => void): () => void {
  const chip = document.createElement('div');
  chip.className = 'computer-busy';
  chip.setAttribute('role', 'group');
  chip.setAttribute('aria-label', 'Computer use');
  chip.hidden = true;
  chip.innerHTML = `<div class="computer-approval-glass computer-handoff-glass" aria-hidden="true"></div>
    <span class="computer-handoff-chip-dot" aria-hidden="true"></span><span class="computer-busy-text"></span>
    <button type="button" class="computer-busy-stop computer-busy-takeover" aria-describedby="computer-busy-takeover-help" aria-keyshortcuts="${SHORTCUT}" data-tip="${TAKE_OVER_HELP}">Take over</button>
    <button type="button" class="computer-busy-stop" aria-describedby="computer-busy-help" aria-keyshortcuts="${SHORTCUT}" data-tip="${STOP_HELP}">Stop</button>
    <button type="button" class="computer-busy-stop computer-busy-handback" aria-describedby="computer-busy-handback-help" aria-keyshortcuts="${SHORTCUT}" data-tip="${HAND_BACK_HELP}" hidden>${LET_BACK}</button>
    <span id="computer-busy-takeover-help" class="sr-only">${TAKE_OVER_HELP}</span>
    <span id="computer-busy-handback-help" class="sr-only">${HAND_BACK_HELP}</span>
    <span id="computer-busy-help" class="sr-only">${STOP_HELP}</span>`;
  // Announced once when the chip appears, not on every batch: coarse, so a long run is not a stream of updates.
  const live = document.createElement('p');
  live.className = 'sr-only computer-busy-live';
  live.setAttribute('aria-live', 'polite');
  document.body.append(chip, live);
  const text = chip.querySelector<HTMLElement>('.computer-busy-text')!;
  const stop = chip.querySelector<HTMLButtonElement>('.computer-busy-stop:not(.computer-busy-takeover, .computer-busy-handback)')!;
  const handBack = chip.querySelector<HTMLButtonElement>('.computer-busy-handback')!;
  const takeOver = chip.querySelector<HTMLButtonElement>('.computer-busy-takeover')!;
  /** A `computer_stop` or `computer_take_over` call is in flight: a batch that starts meanwhile must not re-enable
   *  Stop or Take over before the reply. */
  let pending = false;
  /** Both off while a call is in flight. With nothing running only Take over is off: native's Stop works between
   *  batches, Take over needs a running one. */
  const enable = (on: boolean) => {
    stop.disabled = !on || pending;
    takeOver.disabled = !on || pending || !busyText(busy);
  };
  const help = chip.querySelector<HTMLElement>('#computer-busy-help')!;
  /** One entry per running batch (an app may run two at once); a `busy: false` drops one. */
  let busy: readonly Busy[] = [];
  /** Pending hide after the last batch ended, and when the chip last hid (a quick return is not re-announced). */
  let hideTimer: ReturnType<typeof setTimeout> | undefined;
  let hiddenAt = -Infinity;
  /** What the chip last named: it keeps saying so through the grace period. */
  let named: readonly Busy[] = [];
  /** The apps the user holds after Take over (native's names), until Let agents back in, a stop or turning computer use off. */
  let heldApps: readonly string[] = [];
  /** Bumped by every stop (the chip's Stop, `computer-stopped`, computer use turned off): native drops its hold then,
   *  so a Take over reply that arrives after one is stale. */
  let stops = 0;
  /** A one-off line (`NOTHING_HELD`) shown until the chip hides or a batch starts. */
  let notice = '';
  /** The line the chip would say in full: the text's tip whenever the shown line is shorter or clipped. */
  let fullLine = '';
  const settingsPage = () => document.querySelector('#settings-page:not([hidden])');
  /** Settings gives the chip only the section list's width: the short form on its own line, the buttons wrapping below
   *  (`computer-busy-narrow`), and the full line in the text's tip. `short`: the short form on the chip's one line
   *  (stacked above the handoff panel in a narrow pane), the full line in the tip. */
  const label = (short = false) => {
    const narrow = Boolean(settingsPage());
    // Nothing runs while the user holds the apps: the chip says so, with Let agents back in alone.
    const holding = heldApps.length > 0 && !busyText(named);
    // Held apps while another app's batch runs: both lines show, the buttons wrap below (`computer-busy-mixed`).
    const mixed = heldApps.length > 0 && !holding && !notice;
    // Names are isolated on screen (an RTL name keeps the line's order); the buttons' names stay plain text.
    const busyNames = named.map(entry => ({ ...entry, app: isolate(entry.app), agent: isolate(entry.agent) }));
    const heldNames = heldApps.map(isolate);
    const full = holding ? heldText(heldNames) : notice || (mixed ? `${busyText(busyNames)}. ${heldText(heldNames)}.` : busyText(busyNames));
    fullLine = full;
    text.textContent = (narrow || short) && !notice ? (holding ? heldShortText(heldNames) : mixed ? `${busyShortText(busyNames)} · ${heldShortText(heldNames)}` : busyShortText(busyNames)) : full;
    if ((narrow || short) && text.textContent !== full) text.dataset.tip = full; else delete text.dataset.tip;
    chip.classList.toggle('computer-busy-narrow', narrow);
    chip.classList.toggle('computer-busy-mixed', mixed && !narrow);
    // Held: nothing runs, so the dot holds still.
    chip.classList.toggle('computer-busy-held', holding);
    if (notice && takeOver.contains(document.activeElement)) stop.focus({ preventScroll: true });
    takeOver.hidden = holding || Boolean(notice);
    stop.hidden = holding;
    handBack.hidden = !heldApps.length;
    handBack.setAttribute('aria-label', heldApps.length ? `${LET_BACK} to ${appList(heldApps)}` : LET_BACK);
    const backHelp = heldApps.length ? handBackHelp(heldApps) : HAND_BACK_HELP;
    handBack.dataset.tip = backHelp;
    chip.querySelector('#computer-busy-handback-help')!.textContent = backHelp;
  };

  /** The text ellipsizes when the chip is capped (a long app name next to the buttons): its tip carries the full line. */
  const tipIfClipped = () => { if (text.scrollWidth > text.clientWidth) text.dataset.tip = fullLine; };
  function place(): void {
    placeChip();
    tipIfClipped();
  }
  function placeChip(): void {
    // An open handoff panel owns F6 (see keydown): the chip stops advertising it meanwhile.
    if (chip.hidden) return;
    const handoffOwnsF6 = !!document.querySelector('dialog.computer-handoff[open]');
    for (const button of chip.querySelectorAll('button')) {
      if (handoffOwnsF6) button.removeAttribute('aria-keyshortcuts');
      else button.setAttribute('aria-keyshortcuts', SHORTCUT);
    }
    const rect = (element: Element | null) => {
      const box = element?.getBoundingClientRect();
      return box && box.width > 0 && box.height > 0 ? box : null;
    };
    // Settings: docked at the foot of the section list, like the handoff chip, never over a Settings control.
    label();
    const page = settingsPage();
    if (page) return placeInSettings(rect(page.querySelector('.settings-nav')) ?? new DOMRect(0, 0, SETTINGS_NAV, innerHeight), rect);
    chip.style.left = '';
    chip.style.removeProperty('--busy-max-w');
    const pane = rect(document.querySelector('.conversation-pane')) ?? rect(document.querySelector('.main-pane')) ?? new DOMRect(0, 0, innerWidth, innerHeight);
    const composer = rect(document.querySelector('.conversation-pane #composer-area'));
    let floor = Math.min(composer?.top ?? pane.bottom, pane.bottom) - GAP;
    let right = pane.right - GAP;
    // A narrow pane: the chip would run into the handoff panel docked bottom left, so it sits above it instead, in its
    // short form, its start edge lined up with the panel's (the full line is in the text's tip).
    const handoff = rect(document.querySelector('dialog.computer-handoff[open]'));
    if (handoff && right - chip.offsetWidth < handoff.right + GAP && handoff.top < floor) {
      label(true);
      chip.style.left = `${Math.round(handoff.left)}px`;
      chip.style.right = 'auto';
      chip.style.bottom = `${Math.round(innerHeight - (handoff.top - GAP))}px`;
      chip.style.setProperty('--busy-max-w', `${Math.max(120, Math.round(right - handoff.left))}px`);
      return;
    }
    // The app toast (an error from this chip's own Stop, say) docks bottom right too: the chip sits above it, so it stays readable.
    const toast = rect(document.querySelector('#toast:not([hidden])'));
    if (toast && toast.left < right && toast.right > right - chip.offsetWidth && toast.top < floor) floor = toast.top - GAP;
    // Raised that far it can reach the action dock on the pane's right edge: it moves left of the dock.
    const dock = rect(document.querySelector('#action-dock'));
    if (dock && dock.left < right && dock.top < floor && dock.bottom > floor - chip.offsetHeight) right = dock.left - GAP;
    chip.style.right = `${Math.round(innerWidth - right)}px`;
    chip.style.bottom = `${Math.round(innerHeight - floor)}px`;
  }
  function placeInSettings(nav: DOMRect, rect: (element: Element | null) => DOMRect | null): void {
    let floor = nav.bottom - GAP;
    // The handoff chip docks at the same foot: the busy chip sits above it.
    const handoff = rect(document.querySelector('dialog.computer-handoff[open]'));
    if (handoff && handoff.top < floor) floor = handoff.top - GAP / 2;
    chip.style.left = `${Math.round(nav.left + SETTINGS_INSET)}px`;
    chip.style.right = 'auto';
    chip.style.bottom = `${Math.round(innerHeight - floor)}px`;
    chip.style.setProperty('--busy-max-w', `${Math.max(120, Math.round(nav.width - 2 * SETTINGS_INSET))}px`);
  }
  /** A focused control in the chip would fall to <body> when it disables or hides: a visible control in the same surface
   *  takes focus first. In Settings (the composer is hidden there) that is the current section's tab, else the composer. */
  const release = () => {
    if (!chip.contains(document.activeElement)) return;
    const page = settingsPage();
    const candidates = page
      ? [page.querySelector<HTMLElement>('.settings-nav [role="tab"][aria-selected="true"]'), page.querySelector<HTMLElement>('.settings-back')]
      : [document.querySelector<HTMLElement>('#prompt')];
    candidates.find(element => element?.checkVisibility?.() ?? Boolean(element?.offsetParent))?.focus({ preventScroll: true });
  };
  function hide(): void {
    clearTimeout(hideTimer); hideTimer = undefined;
    if (chip.hidden) return;
    release();
    chip.hidden = true; hiddenAt = performance.now(); live.textContent = ''; notice = '';
  }
  /** The held state: `You have control of <app> · Let agents back in`, shown until the user lets agents back in. */
  function showHeld(): void {
    clearTimeout(hideTimer); hideTimer = undefined;
    named = [];
    chip.hidden = false;
    label();
    place();
  }
  function paint(): void {
    const line = busyText(busy);
    if (!line && heldApps.length) return showHeld();
    // Grace period: nothing runs, so there is nothing to take over; Stop still works. Focus stays on the chip.
    if (!line) {
      if (takeOver.contains(document.activeElement)) stop.focus({ preventScroll: true });
      takeOver.disabled = true;
      if (!chip.hidden && !hideTimer) hideTimer = setTimeout(hide, BUSY_GRACE_MS);
      return;
    }
    clearTimeout(hideTimer); hideTimer = undefined;
    const appearing = chip.hidden;
    chip.hidden = false;
    named = busy;
    notice = '';
    label();
    stop.setAttribute('aria-label', `Stop: ${line}`);
    takeOver.setAttribute('aria-label', `Take over: ${line}`);
    help.textContent = stop.dataset.tip = busyTitle(busy);
    if (!appearing && !takeOver.disabled) return;
    enable(true);
    if (!appearing) return;
    if (performance.now() - hiddenAt > BUSY_GRACE_MS) live.textContent = line;
    place();
  }
  function changed(event: unknown): void {
    if (!valid(event)) return;
    const entry: Busy = { app: event.app, agent: event.agent, id: idOf(event.id) };
    if (event.busy) {
      // An edge native already listed in `computer_status().busy` (it landed while that call was in flight) counts once.
      if (entry.id !== undefined && busy.some(other => other.id === entry.id)) return;
      busy = [...busy, entry];
    }
    else {
      const at = busy.findIndex(other => same(other, entry));
      if (at < 0) return;
      busy = busy.filter((_, index) => index !== at);
    }
    paint();
  }
  function stopped(): void { stops++; busy = []; heldApps = []; hide(); }
  /** Turning computer use off ends native's hold: the chip forgets it too. Also keeps the trace's Isolate agents hint
   *  in step with native's `isolationActive` and `forcedIsolation`. */
  async function changedSettings(): Promise<void> {
    try {
      const status = await call<{ enabled?: unknown; isolationActive?: unknown; forcedIsolation?: unknown }>('computer_status', {});
      setIsolationActive(status?.isolationActive === true, status?.forcedIsolation === true);
      setComputerUseOn(status?.enabled === true);
      if (status?.enabled === false) stops++;
      if (status?.enabled === false && heldApps.length) { heldApps = []; if (busyText(busy)) paint(); else hide(); }
    } catch (err) { console.error('computer busy: status', err); }
  }
  async function onStop(): Promise<void> {
    if (stop.disabled) return;
    release();
    stops++;
    pending = true;
    enable(false);
    try { await call('computer_stop', {}); }
    catch (err) { pending = false; if (!chip.hidden) enable(true); onError(`Couldn’t stop computer actions: ${errorText(err)}`); return; }
    pending = false;
    // A batch that started while the call ran is still listed: its controls come back.
    if (!chip.hidden && busyText(busy)) enable(true);
  }
  /** Ends the running batches without Stop's latch and holds their apps: the chip turns to `You have control of <app>`
   *  with Let agents back in (each batch's own `busy: false` follows). Focus that was on Take over moves to it.
   *  Only native's reply says what is held: an empty one (the batch already ended) claims nothing. */
  async function onTakeOver(): Promise<void> {
    if (takeOver.disabled) return;
    const focused = chip.contains(document.activeElement);
    release();
    const parked = document.activeElement;
    pending = true;
    enable(false);
    const reply = call<unknown>('computer_take_over', {});
    let timer: ReturnType<typeof setTimeout> | undefined;
    const late = new Error(TAKE_OVER_LATE);
    const deadline = new Promise<never>((_, reject) => { timer = setTimeout(() => reject(late), TAKE_OVER_DEADLINE_MS); });
    try {
      const names = await Promise.race([reply, deadline]);
      pending = false;
      tookOver(names, focused && document.activeElement === parked);
    }
    catch (err) {
      pending = false;
      if (!chip.hidden) enable(true);
      if (focused && document.activeElement === parked && !takeOver.disabled) takeOver.focus({ preventScroll: true });
      const message = `Couldn’t take over: ${errorText(err)}`;
      onError(message);
      // Past the deadline native may still answer: what it then holds must show, or nothing offers to let agents back in,
      // and the timeout toast goes. A stop in between ended native's hold: that reply is stale.
      if (err !== late) return;
      const since = stops;
      reply.then(names => {
        if (since !== stops) return;
        dismissToast(message);
        tookOver(names, false);
      }, failed => console.error('computer busy: late take over', failed));
    }
    finally { clearTimeout(timer); }
  }
  /** Dismisses the app toast (through its own Dismiss button) while it still says `message`. */
  function dismissToast(message: string): void {
    const toast = document.querySelector('#toast');
    if (toast?.querySelector(':scope>.toast-text')?.firstChild?.textContent !== message) return;
    toast.querySelector<HTMLButtonElement>(':scope>.toast-close')?.click();
  }
  /** Applies native's reply (the apps it now holds). A batch in an app it did not hold (one that started while the call
   *  ran) keeps running and stays on the chip. */
  function tookOver(names: unknown, refocus: boolean): void {
    if (disposed) return;
    heldApps = Array.isArray(names) ? names.filter((name): name is string => typeof name === 'string') : [];
    busy = busy.filter(entry => !heldApps.includes(entry.app.trim()));
    if (!heldApps.length) {
      if (!busyText(busy)) return nothingHeld(refocus);
      paint();
      if (refocus) takeOver.focus({ preventScroll: true });
      return;
    }
    if (busyText(busy)) paint(); else showHeld();
    live.textContent = `${heldText(heldApps)}. Agents stay out until you let them back in.`;
    if (refocus) handBack.focus({ preventScroll: true });
  }
  /** Native held nothing: say so briefly, with Stop alone, and hide after the grace period. */
  function nothingHeld(refocus: boolean): void {
    named = [];
    notice = NOTHING_HELD;
    stop.disabled = false;
    label();
    place();
    live.textContent = `${NOTHING_HELD}.`;
    if (refocus) stop.focus({ preventScroll: true });
    clearTimeout(hideTimer);
    hideTimer = setTimeout(hide, BUSY_GRACE_MS);
  }
  /** Lets the agents back into the held apps; the chip hides unless a batch runs elsewhere. */
  async function onHandBack(): Promise<void> {
    if (handBack.disabled || !heldApps.length) return;
    // The button disables while the call runs: focus moves to the composer first, not to <body>.
    release();
    handBack.disabled = true;
    try { await call('computer_hand_back', {}); }
    catch (err) { handBack.disabled = false; onError(`Couldn’t let agents back in: ${errorText(err)}`); return; }
    handBack.disabled = false;
    const apps = heldApps;
    heldApps = [];
    if (busyText(busy)) label(); else hide();
    // A batch right after letting agents back in is new work: it is announced, not folded into the grace period.
    hiddenAt = -Infinity;
    live.textContent = `Agents can use ${appList(apps)} again.`;
  }
  /** F6 into the chip's first usable button and back out, only while it shows; the toast (capture phase) and an open
   *  handoff panel own F6 first. A modal dialog makes the chip inert: F6 is then left alone. */
  let returnTo: HTMLElement | null = null;
  const keydown = (event: KeyboardEvent) => {
    if (event.key !== SHORTCUT || event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey || isImeKey(event) || chip.hidden) return;
    if (chip.contains(document.activeElement)) {
      event.preventDefault();
      const back = returnTo?.isConnected ? returnTo : document.querySelector<HTMLElement>('#prompt');
      returnTo = null;
      back?.focus({ preventScroll: true });
      return;
    }
    if (document.querySelector('dialog.computer-handoff[open]')) return;
    const target = [...chip.querySelectorAll<HTMLButtonElement>('button')].find(button => !button.hidden && !button.disabled);
    const from = document.activeElement instanceof HTMLElement && document.activeElement !== document.body ? document.activeElement : null;
    target?.focus({ preventScroll: true });
    if (!target || document.activeElement !== target) return;
    event.preventDefault();
    returnTo = from;
  };
  document.addEventListener('keydown', keydown);
  stop.addEventListener('click', () => void onStop());
  takeOver.addEventListener('click', () => void onTakeOver());
  handBack.addEventListener('click', () => void onHandBack());
  // Like the handoff panel: the window, composer, pane (thread switch), Settings and the handoff panel move the chip.
  const resized = new ResizeObserver(place);
  for (const element of [document.documentElement, ...document.querySelectorAll('#composer-area, .conversation-pane, dialog.computer-handoff')]) resized.observe(element);
  const watch = new MutationObserver(place);
  const settings = document.querySelector('#settings-page');
  if (settings) watch.observe(settings, { attributes: true, attributeFilter: ['hidden'] });
  const handoffDialog = document.querySelector('dialog.computer-handoff');
  if (handoffDialog) watch.observe(handoffDialog, { attributes: true, attributeFilter: ['open', 'data-chip'] });
  const toastElement = document.querySelector('#toast');
  if (toastElement) { watch.observe(toastElement, { attributes: true, attributeFilter: ['hidden', 'style', 'class'] }); resized.observe(toastElement); }

  const unlisten: (() => void)[] = [];
  let disposed = false;
  // After a reload no event says what is already running: native lists it in `computer_status().busy`. The listeners
  // come first and hold their events until that list is applied, then replay on top, so an edge that lands while the
  // status call is in flight is neither lost (a stuck chip) nor overwritten by the list.
  // A busy:true sent after native read the list but before its reply arrives is in both: `changed` skips it by its `id`.
  // ponytail: an older native build without ids still counts it twice (the chip outlives that batch until a stop).
  let early: (() => void)[] | null = [];
  const held = (callback: (event: unknown) => void) => (event: unknown) => { if (early) early.push(() => callback(event)); else callback(event); };
  const listening = ([['computer-busy', changed], ['computer-stopped', stopped], ['computer-changed', () => void changedSettings()]] as const).map(([name, callback]) =>
    listen(name, held(callback)).then(off => { if (disposed) off(); else unlisten.push(off); }).catch(err => console.error(`computer busy: ${name}`, err)));
  // `held` survives a reload the same way: the user still holds those apps, so the chip offers to let agents back in.
  void launchComputerStatus<{ busy?: unknown; held?: unknown; isolationActive?: unknown; forcedIsolation?: unknown; enabled?: unknown }>(Promise.all(listening)).then(status => {
    if (disposed) return;
    setIsolationActive(status?.isolationActive === true, status?.forcedIsolation === true);
    setComputerUseOn(status?.enabled === true);
    if (Array.isArray(status?.held)) heldApps = status.held.filter((name): name is string => typeof name === 'string' && name.trim() !== '');
    if (!Array.isArray(status?.busy)) return;
    busy = status.busy.filter((entry): entry is Busy => valid({ ...(entry as object), busy: true })).map(({ app, agent, id }) => ({ app, agent, id: idOf(id) }));
  }).catch(err => console.error('computer busy: status', err)).finally(() => {
    const replay = early ?? [];
    early = null;
    if (disposed) return;
    replay.forEach(run => run());
    if (busy.length || heldApps.length) paint();
  });
  return () => {
    disposed = true;
    document.removeEventListener('keydown', keydown);
    unlisten.forEach(off => off());
    clearTimeout(hideTimer);
    resized.disconnect(); watch.disconnect();
    chip.remove(); live.remove();
  };
}
