import type { ProviderId } from './types';
import { escape, icon, isImeKey } from './dom';
import { providerLogo } from './provider-logos';
import { showPopover, hidePopover } from './popover-motion';
import { trackSegment } from './motion';
import { infoMark } from './tooltip';

/** Label plus detail up to this length fit on one row; longer details move behind an info mark. */
const BRIEF_ROW = 48;
/** Space between a menu and its trigger. */
const GAP = 4;

/** Keep focus and native popover dismissal from consuming the trigger's toggle click. */
export function guardMenuAnchorPress() {
  let active = false, timer = 0;
  function clear(): void {
    clearTimeout(timer);
    timer = 0;
    active = false;
  }
  function release(event: PointerEvent): void {
    if (active && event.pointerType === 'touch') {
      clearTimeout(timer);
      timer = window.setTimeout(clear, 0);
    } else clear();
  }
  document.addEventListener('pointerup', release, true);
  document.addEventListener('pointercancel', clear, true);
  window.addEventListener('blur', clear);
  return {
    get active() { return active; },
    start(event: PointerEvent): boolean {
      if (event.button !== 0) return false;
      clear();
      active = true;
      return true;
    },
    clear,
    dispose(): void {
      clear();
      document.removeEventListener('pointerup', release, true);
      document.removeEventListener('pointercancel', clear, true);
      window.removeEventListener('blur', clear);
    },
  };
}

/** A trigger toggles its pending open off when activated again before the data arrives. */
export function createPendingChoiceOpen() {
  let pending: AbortController | undefined;
  function cancel(): void {
    pending?.abort();
  }
  return {
    begin(anchor: HTMLElement, liveAnchor: () => HTMLElement | undefined = () => anchor) {
      if (pending) { cancel(); return; }
      const controller = pending = new AbortController();
      const { signal } = controller;
      const busy = anchor.getAttribute('aria-busy');
      anchor.setAttribute('aria-busy', 'true');
      const release = (): void => {
        if (pending !== controller) return;
        pending = undefined;
        document.removeEventListener('keydown', onEscape, true);
        document.removeEventListener('pointerdown', onOutside, true);
        document.removeEventListener('focusin', onOutside, true);
        window.removeEventListener('blur', cancel);
        if (busy === null) anchor.removeAttribute('aria-busy');
        else anchor.setAttribute('aria-busy', busy);
      };
      function onEscape(event: KeyboardEvent): void {
        if (event.key !== 'Escape' || isImeKey(event)) return;
        event.preventDefault();
        event.stopPropagation();
        cancel();
      }
      function onOutside(event: Event): void {
        if (event.target instanceof Node && !liveAnchor()?.contains(event.target)) cancel();
      }
      signal.addEventListener('abort', release, { once: true });
      document.addEventListener('keydown', onEscape, true);
      document.addEventListener('pointerdown', onOutside, true);
      document.addEventListener('focusin', onOutside, true);
      window.addEventListener('blur', cancel);
      return { signal, release };
    },
    cancel,
  };
}

type ChoiceItem = {
  id: string;
  label: string;
  description?: string;
  icon?: string;
  /** Ready-made leading markup (a project's app icon), used in place of `icon`. */
  leading?: string;
  provider?: ProviderId;
  selected?: boolean;
  disabled?: boolean;
  danger?: boolean;
  /** Starts a named group (radio groups in a settings menu); the name is shown above it. */
  heading?: string;
  /** Draws a line above the item, starting an unnamed group. */
  separator?: boolean;
  /** Consecutive items with the same `segment` share one row named by it, as a segmented choice
   * showing `short` (← and → move along it, like ↑ and ↓). Search results list them as plain rows. */
  segment?: string;
  short?: string;
};
type ChoiceMenuOptions = {
  anchor: HTMLElement;
  /** Opens at this viewport point (a right-click) instead of under the anchor, which still owns focus. */
  point?: { x: number; y: number };
  title: string;
  items: ChoiceItem[];
  onSelect: (id: string) => void | Promise<void>;
  onClose: () => void;
  /** Picking this id leaves the menu open (after `onSelect` resolves) for a follow-up choice in the same menu. */
  keepOpen?: (id: string) => boolean;
  /** Called once the menu is open with a way to replace its items while it stays open (the choices load after a pick). */
  onOpen?: (menu: { setItems(items: ChoiceItem[]): void }) => void;
  actions?: boolean;
  searchPlaceholder?: string;
  width?: number;
  /** A control below the list that never joins its row navigation: reached with Tab, and arrow keys skip it. */
  footer?: {
    /** Ready-made markup for the footer (a label wrapping a checkbox, say). */
    html: string;
    /** Wires the markup once, after the menu's own rows render. */
    setup: (footer: HTMLElement) => void;
  };
};

/** A bounded, transient menu. Callbacks own all application changes. */
export function openChoiceMenu(options: ChoiceMenuOptions): () => void {
  const { anchor, title, onSelect, onClose, actions = false, searchPlaceholder } = options;
  let items: ChoiceItem[] = [], buttons: HTMLButtonElement[] = [], matches = 0;
  const panel = document.createElement('section');
  panel.className = 'choice-menu floating-menu';
  panel.id = `choice-menu-${crypto.randomUUID()}`;
  panel.tabIndex = -1;
  panel.setAttribute('role', 'dialog');
  panel.setAttribute('aria-label', title);
  panel.innerHTML = `${searchPlaceholder ? `<div class="choice-menu-search">${icon('search')}<input type="search" aria-label="${escape(searchPlaceholder.replace(/(?:…|\.{3})$/, ''))}" placeholder="${escape(searchPlaceholder)}" autocomplete="off" spellcheck="false" maxlength="200"></div>` : ''}<div class="choice-menu-list" role="menu" aria-label="${escape(title)}"></div><p class="choice-menu-error" role="alert" hidden></p><p class="choice-menu-status" role="status" hidden></p>${options.footer ? `<div class="choice-menu-foot">${options.footer.html}</div>` : ''}`;
  // The search field only: a menu's footer can hold its own inputs (a checkbox, say).
  const search = panel.querySelector<HTMLInputElement>('.choice-menu-search input');
  const list = panel.querySelector<HTMLElement>('.choice-menu-list')!;
  const error = panel.querySelector<HTMLElement>('.choice-menu-error')!;
  const status = panel.querySelector<HTMLElement>('.choice-menu-status')!;
  const footer = panel.querySelector<HTMLElement>('.choice-menu-foot');
  const originalExpanded = anchor.getAttribute('aria-expanded');
  const originalControls = anchor.getAttribute('aria-controls');
  const anchorId = anchor.id;
  let closed = false, pending = false, positionFrame = 0;
  const press = guardMenuAnchorPress();
  let active = -1;
  let typed = '', typedAt = 0;

  function close(returnFocus = true): void {
    if (closed) return;
    const focused = document.activeElement;
    const restoreFocus = returnFocus && (panel.contains(focused) || focused === document.body);
    closed = true;
    press.dispose();
    cancelAnimationFrame(positionFrame);
    document.removeEventListener('pointerdown', onOutside, true);
    document.removeEventListener('focusin', onFocusIn, true);
    document.removeEventListener('keydown', onEscape, true);
    window.removeEventListener('resize', schedulePosition);
    window.removeEventListener('scroll', schedulePosition, true);
    window.visualViewport?.removeEventListener('resize', schedulePosition);
    window.visualViewport?.removeEventListener('scroll', schedulePosition);
    if (originalExpanded === null) anchor.removeAttribute('aria-expanded');
    else anchor.setAttribute('aria-expanded', originalExpanded);
    if (originalControls === null) anchor.removeAttribute('aria-controls');
    else anchor.setAttribute('aria-controls', originalControls);
    if (restoreFocus) {
      const trigger = anchor.isConnected ? anchor : anchorId ? document.getElementById(anchorId) : null;
      trigger?.focus({ preventScroll: true });
      // Clearing aria-expanded hides More if the row moved away from the pointer.
      if (trigger?.matches('.task-more') && document.activeElement !== trigger) {
        trigger.closest('.task-row')?.querySelector<HTMLElement>('.task-item')?.focus({ preventScroll: true });
      }
    }
    hidePopover(panel);
    onClose();
  }
  function position(): void {
    positionFrame = 0;
    if (closed) return;
    if (!anchor.isConnected) { close(false); return; }
    const viewport = window.visualViewport;
    const leftEdge = (viewport?.offsetLeft ?? 0) + 12, topEdge = (viewport?.offsetTop ?? 0) + 12;
    const width = Math.max(0, (viewport?.width ?? innerWidth) - 24);
    const height = Math.max(0, (viewport?.height ?? innerHeight) - 24);
    // A sidebar refresh can move the same More button into a new row.
    const row = anchor.matches('.task-more') && anchor.closest('.task-row');
    const rect = options.point ? new DOMRect(options.point.x, options.point.y, 0, 0) : (row || anchor).getBoundingClientRect();
    panel.style.position = 'fixed';
    // One-line rows need room for a label and its detail: 280px unless the caller sizes it.
    panel.style.width = `${Math.min(340, options.width ?? Math.max(280, rect.width), width)}px`;
    panel.style.maxHeight = `${Math.min(400, height)}px`;
    const desired = panel.offsetHeight;
    const above = Math.max(0, rect.top - topEdge - GAP), below = Math.max(0, topEdge + height - rect.bottom - GAP);
    const placeBelow = below >= desired || below >= above;
    const available = placeBelow ? below : above;
    panel.style.maxHeight = `${Math.min(400, available >= 120 ? available : height)}px`;
    const panelHeight = panel.offsetHeight;
    const top = placeBelow ? rect.bottom + GAP : rect.top - panelHeight - GAP;
    panel.style.left = `${Math.max(leftEdge, Math.min(rect.left, leftEdge + width - panel.offsetWidth))}px`;
    panel.style.top = `${Math.max(topEdge, Math.min(top, topEdge + height - panelHeight))}px`;
    panel.dataset.placement = placeBelow ? 'below' : 'above';
  }
  function schedulePosition(event?: Event): void {
    if (event?.target instanceof Node && panel.contains(event.target)) return;
    if (!closed && !positionFrame) positionFrame = requestAnimationFrame(position);
  }
  function focusItem(index: number): void {
    if (pending || closed || !buttons[index] || buttons[index].disabled) return;
    markActive(index);
    buttons[active].focus({ preventScroll: true });
    buttons[active].scrollIntoView({ block: 'nearest' });
  }
  function markActive(index: number): void {
    active = index;
    buttons.forEach((button, n) => {
      button.tabIndex = n === active ? 0 : -1;
      button.classList.toggle('choice-menu-active', n === active);
    });
  }
  function renderChoices(): void {
    const query = search?.value.trim().toLocaleLowerCase() ?? '';
    items = []; matches = 0;
    let selected: ChoiceItem | undefined;
    for (const item of options.items) {
      if (query && !item.label.toLocaleLowerCase().includes(query) && !item.description?.toLocaleLowerCase().includes(query)) continue;
      matches++;
      if (items.length < 100) items.push({ ...item });
      if (item.selected) selected = item;
    }
    // Keep a later current project visible on reopening, without rendering the
    // full catalog. Search still reaches every option, not only this first page.
    if (!query && selected && !items.some(item => item.id === selected.id)) items[items.length - 1] = { ...selected };
    // Groups only make sense over the full list, not search results.
    const grouped = !query;
    let open = false;
    list.innerHTML = items.map((item, index) => {
      if (grouped && item.segment) {
        const first = items[index - 1]?.segment !== item.segment, last = items[index + 1]?.segment !== item.segment;
        const start = first ? `${open ? '</div>' : ''}${index ? '<div class="choice-menu-separator" role="separator"></div>' : ''}<div class="choice-menu-segments" role="group" aria-label="${escape(item.segment)}"><span class="choice-menu-label" aria-hidden="true">${escape(item.segment)}</span><span class="choice-menu-segment-list">` : '';
        if (first) open = false;
        return `${start}<button type="button" class="choice-menu-option choice-menu-segment${item.selected ? ' selected' : ''}" role="menuitemradio" aria-checked="${Boolean(item.selected)}" aria-label="${escape(item.label)}" data-choice-index="${index}" tabindex="-1" ${item.disabled ? 'disabled aria-disabled="true"' : ''}>${escape(item.short ?? item.label)}</button>${last ? '</span></div>' : ''}`;
      }
      const heading = grouped && item.heading ? `${open ? '</div>' : ''}${index ? '<div class="choice-menu-separator" role="separator"></div>' : ''}<div class="choice-menu-group" role="group" aria-label="${escape(item.heading)}"><div class="choice-menu-heading" aria-hidden="true">${escape(item.heading)}</div>` : '';
      if (heading) open = true;
      const separator = grouped && !item.heading && item.separator && index ? '<div class="choice-menu-separator" role="separator"></div>' : '';
      const descriptionId = `${panel.id}-description-${index}`;
      // Rows stay one line: a short detail sits beside the label, a long one behind a mark.
      const brief = Boolean(item.description) && item.label.length + item.description!.length <= BRIEF_ROW;
      const detail = item.description ? brief
        ? `<span id="${descriptionId}" class="choice-menu-description">${escape(item.description)}</span>`
        : `<span id="${descriptionId}" class="sr-only">${escape(item.description)}</span>` : '';
      // In an action menu a selected row is the current state (the branch checked out): checked, never re-run.
      return `${heading}${separator}<button type="button" class="choice-menu-option${item.danger ? ' is-danger' : ''}" role="${actions ? 'menuitem' : 'menuitemradio'}" ${actions ? item.selected ? 'aria-current="true"' : '' : `aria-checked="${Boolean(item.selected)}"`} aria-label="${escape(item.label)}" ${item.description ? `aria-describedby="${descriptionId}"` : ''} data-choice-index="${index}" tabindex="-1" ${item.disabled ? 'disabled aria-disabled="true"' : ''}>${item.provider ? providerLogo(item.provider) : item.leading ? item.leading : item.icon ? icon(item.icon) : ''}<span class="choice-menu-copy"><span class="choice-menu-label">${escape(item.label)}</span>${detail}</span>${item.description && !brief ? infoMark(item.description, undefined, true) : ''}${item.selected ? icon('check') : ''}</button>`;
    }).join('') + (open ? '</div>' : '');
    buttons = [...list.querySelectorAll<HTMLButtonElement>('.choice-menu-option')];
    for (const group of list.querySelectorAll<HTMLElement>('.choice-menu-segment-list')) trackSegment(group, group.querySelector<HTMLElement>(':scope>.selected'));
    const current = actions ? -1 : items.findIndex(item => item.selected && !item.disabled);
    markActive(current >= 0 ? current : items.findIndex(item => !item.disabled && !(actions && item.selected)));
    renderPending();
    buttons[active]?.scrollIntoView({ block: 'nearest' });
  }
  function renderPending(): void {
    buttons.forEach((button, index) => { button.disabled = pending || Boolean(items[index].disabled); });
    if (search) search.disabled = pending;
    // Controls the caller disables stay disabled (a conversation with no team cannot set a default).
    footer?.querySelectorAll<HTMLInputElement | HTMLButtonElement | HTMLSelectElement>('input,button,select').forEach(control => { if (!control.dataset.locked) control.disabled = pending; });
    list.setAttribute('aria-busy', String(pending));
    status.textContent = pending ? 'Applying…' : !items.length ? search?.value.trim() ? 'No matching options.' : 'No options available.' : matches > items.length ? `Showing ${items.length} of ${matches} options.${search ? ' Search to narrow the list.' : ''}` : '';
    status.hidden = !status.textContent;
    position();
  }
  async function select(index: number): Promise<void> {
    if (closed || pending || !items[index] || items[index].disabled) return;
    if (actions && items[index].selected) { close(); return; }
    pending = true; error.hidden = true;
    panel.focus({ preventScroll: true });
    renderPending();
    const id = items[index].id;
    try {
      await onSelect(id);
      if (closed) return;
      if (!options.keepOpen?.(id)) { close(); return; }
      // Stays open: the list is live again, focus back on the current row.
      pending = false;
      renderChoices();
      focusItem(Math.max(0, active));
    }
    catch (reason) {
      if (closed) return;
      pending = false;
      error.textContent = reason instanceof Error ? reason.message : String(reason);
      error.hidden = false;
      renderPending();
      focusItem(index);
    }
  }
  function onOutside(event: PointerEvent): void {
    const target = event.target;
    if (target instanceof Node && anchor.contains(target)) {
      if (!press.start(event)) close(false);
      return;
    }
    press.clear();
    if (target instanceof Node && !panel.contains(target)) close(false);
  }
  function onFocusIn(event: FocusEvent): void {
    if (press.active) return;
    const next = event.target;
    if (next instanceof Node && !panel.contains(next) && !anchor.contains(next)) close(false);
  }
  function onEscape(event: KeyboardEvent): void {
    if (event.key !== 'Escape') return;
    event.preventDefault(); event.stopPropagation(); close();
  }

  list.addEventListener('click', event => {
    const button = event.target instanceof Element ? event.target.closest<HTMLButtonElement>('.choice-menu-option') : null;
    if (button && list.contains(button)) void select(Number(button.dataset.choiceIndex));
  });
  list.addEventListener('focusin', event => {
    const index = buttons.indexOf(event.target as HTMLButtonElement);
    if (index >= 0) markActive(index);
  });
  search?.addEventListener('input', () => {
    if (closed || pending) return;
    error.hidden = true; typed = ''; renderChoices();
  });
  panel.addEventListener('keydown', event => {
    if (isImeKey(event)) return;
    // A footer control is reached with Tab from a row, then leaves normally. Every other Tab restores
    // the trigger before the browser's default step, so the menu does not jump to the body or a parent dialog.
    if (event.key === 'Tab') {
      // A footer holding only a disabled control cannot take focus, so it is not a Tab stop.
      const reachable = footer && !footer.hidden && footer.querySelector('input:not(:disabled),button:not(:disabled),select:not(:disabled)');
      if (reachable && !event.shiftKey && event.target instanceof Node && list.contains(event.target)) return;
      close(); return;
    }
    // Arrow keys belong to the rows; a control in the footer keeps its native keys.
    if (footer && event.target instanceof Node && footer.contains(event.target)) return;
    if (pending) return;
    const enabled = buttons.flatMap((button, index) => button.disabled ? [] : [index]);
    if (!enabled.length) return;
    if (event.target === search && (event.key === 'Home' || event.key === 'End')) return;
    // Along a segmented row, → and ← step like ↓ and ↑.
    const segment = event.target instanceof Element && event.target.classList.contains('choice-menu-segment');
    const key = segment && event.key === 'ArrowRight' ? 'ArrowDown' : segment && event.key === 'ArrowLeft' ? 'ArrowUp' : event.key;
    if (['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(key)) {
      event.preventDefault();
      const current = enabled.indexOf(active);
      const step = (from: number) => (from + (key === 'ArrowDown' ? 1 : -1) + enabled.length) % enabled.length;
      let next = event.target === search ? key === 'ArrowUp' ? enabled.length - 1 : Math.max(0, current) : key === 'Home' ? 0 : key === 'End' ? enabled.length - 1 : step(current);
      // ↓ and ↑ leave a segmented row whole (← and → move along it), and enter one at its current choice.
      const group = (n: number) => items[enabled[n]]?.segment;
      if (segment && event.key !== 'ArrowRight' && event.key !== 'ArrowLeft' && (key === 'ArrowDown' || key === 'ArrowUp')) {
        for (let n = 0; n < enabled.length && group(next) === group(current); n++) next = step(next);
      }
      const entered = group(next) && group(next) !== group(current) ? enabled.findIndex(index => items[index].segment === group(next) && items[index].selected) : -1;
      focusItem(enabled[entered >= 0 ? entered : next]);
    } else if (event.key === 'Enter' && event.target === search) {
      event.preventDefault(); void select(active);
    } else if (event.target !== search && event.key.length === 1 && event.key !== ' ' && !event.metaKey && !event.ctrlKey && !event.altKey) {
      event.preventDefault();
      const now = performance.now();
      typed = ((now - typedAt < 700 ? typed : '') + event.key.toLocaleLowerCase()).slice(-100); typedAt = now;
      const query = [...typed].every(character => character === typed[0]) ? typed[0] : typed;
      const start = enabled.indexOf(active) + (query.length === 1 ? 1 : 0);
      for (let n = 0; n < enabled.length; n++) {
        const index = enabled[(start + n + enabled.length) % enabled.length];
        if (items[index].label.trimStart().toLocaleLowerCase().startsWith(query)) { focusItem(index); break; }
      }
    }
    // Enter and Space retain native button activation.
  });
  panel.addEventListener('focusout', event => {
    // Keep the menu open when a press focuses its trigger (or a focusable ancestor in WebKit) before click toggles it.
    if (press.active) return;
    const next = event.relatedTarget;
    if (next instanceof Node && !panel.contains(next) && !anchor.contains(next)) close(false);
  });

  options.onOpen?.({
    setItems(next) {
      if (closed) return;
      const scroll = list.scrollTop, focusedIn = list.contains(document.activeElement);
      options.items = next;
      renderChoices();
      list.scrollTop = scroll;
      if (focusedIn || document.activeElement === panel) focusItem(Math.max(0, active));
    },
  });
  anchor.setAttribute('aria-expanded', 'true');
  anchor.setAttribute('aria-controls', panel.id);
  (anchor.closest('dialog[open]') ?? document.body).append(panel);
  renderChoices();
  if (closed) return () => {};
  if (footer) options.footer!.setup(footer);
  showPopover(panel, anchor);
  if (search) search.focus({ preventScroll: true });
  else if (active >= 0 && buttons[active] && !buttons[active].disabled) focusItem(active);
  else panel.focus({ preventScroll: true });
  document.addEventListener('pointerdown', onOutside, true);
  document.addEventListener('focusin', onFocusIn, true);
  document.addEventListener('keydown', onEscape, true);
  window.addEventListener('resize', schedulePosition);
  window.addEventListener('scroll', schedulePosition, true);
  window.visualViewport?.addEventListener('resize', schedulePosition);
  window.visualViewport?.addEventListener('scroll', schedulePosition);
  return () => close();
}
