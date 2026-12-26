import './file-mentions.css';
import { fileIcon, icon, isImeKey } from './dom';
import { hidePopover, showPopover } from './popover-motion';
import { APPS_AVAILABLE_EVENT, appsAvailable } from './app-mentions';
import type { FileEntry } from './types';

/** A row in the picker: a project file, or another reference with its own insertion text. */
/** `settings`: a hint row that opens this Settings page instead of inserting a mention. */
export type MentionEntry = FileEntry & { mention?: string; detail?: string; icon?: string; app?: boolean; settings?: string };
type Options = {
  contextKey(): string;
  search(query: string): Promise<MentionEntry[]>;
  select?(file: MentionEntry): void;
  /** Whether running Mac apps may join the list (a local task); app-mentions.ts still checks computer use itself. */
  apps?(): boolean;
  /** False where opening Settings would discard the draft (the board task dialog): apps only, no Settings hint row. */
  settingsHints?: boolean;
};
/** Longest the picker waits on the app lookup before showing files without apps (that lookup's result is dropped). */
const APPS_WAIT_MS = 300;
/** The running-app search (and its group labels), once the picker has loaded it. */
let appSearch: typeof import('./app-mention-search') | undefined;
/** Files shown before the Apps group when the query does not start an app's name, so apps stay reachable. */
const FILES_BEFORE_APPS = 8;
type Token = { start: number; end: number; query: string };
/** What one `refresh()` saw of the draft, and what `token()` then decided for it. Every field is a cheap read: the text and
 * caret, the context, and the flags `token()` itself and the picker's guard look at (composition, focus, a disabled or
 * read-only field, a dismissal). Nothing here reads layout, which is what a repeat event is spared. */
type Read = { value: string; start: number; end: number; key: string; composing: boolean; focused: boolean; editable: boolean; dismissed: string };
const sameRead = (a: Read, b: Read): boolean => a.value === b.value && a.start === b.start && a.end === b.end && a.key === b.key
  && a.composing === b.composing && a.focused === b.focused && a.editable === b.editable && a.dismissed === b.dismissed;
let pickerId = 0;

/** Plain references survive draft edits and work across harnesses without loading file contents. */
export function fileMention(path: string): string {
  return '@' + (/^[\p{L}\p{N}_./-]+$/u.test(path) ? path : JSON.stringify(path));
}

function mentionToken(textarea: HTMLTextAreaElement): Token | undefined {
  const caret = textarea.selectionStart;
  if (caret !== textarea.selectionEnd) return;
  const before = textarea.value.slice(0, caret);
  // An email address or package@version is ordinary text, not a file mention. macOS smart quotes
  // can curl the quotes around a finished `@"path with spaces"`, so curly quotes delimit it too.
  const match = /(?:^|[\s([{])(@(?:["\u201C](?:[^"\u201C\u201D\\\r\n]|\\.)*|[^\s"\u201C\u201D@()[\]{},;]*))$/.exec(before);
  if (!match) return;
  const raw = match[1], start = caret - raw.length;
  let end = caret, query = raw.slice(1);
  if (/^@["\u201C]/.test(raw)) {
    query = raw.slice(2);
    try { query = JSON.parse('"' + query + '"'); } catch { /* A partially typed escape is still searchable. */ }
    let escaped = false;
    while (end < textarea.value.length && !/[\r\n]/.test(textarea.value[end])) {
      const next = textarea.value[end++];
      if (!escaped && (next === '"' || next === '\u201D')) break;
      escaped = !escaped && next === '\\';
    }
  } else {
    end += /^[^\s"\u201C\u201D@()[\]{},;]*/.exec(textarea.value.slice(caret))![0].length;
  }
  return query.length <= 256 ? { start, end, query } : undefined;
}

export function mountFileMentions(textarea: HTMLTextAreaElement, options: Options): { refresh(): void; dispose(): void } {
  const panel = document.createElement('section');
  panel.className = 'file-mention-menu floating-menu';
  panel.setAttribute('role', 'dialog'); panel.setAttribute('aria-label', 'Mention a file');
  panel.innerHTML = `<header>${icon('file')}<strong>Project files</strong><span>@</span></header><div class="file-mention-list" id="file-mentions-${++pickerId}" role="listbox" aria-label="Project files"></div><p class="file-mention-status" role="status" aria-live="polite"></p><footer><span>↑ ↓ navigate</span><span>Tab or ↵ mention</span></footer>`;
  const list = panel.querySelector<HTMLElement>('.file-mention-list')!;
  const status = panel.querySelector<HTMLElement>('.file-mention-status')!;
  const controlled = textarea.getAttribute('aria-controls');
  const ownedByOther = Boolean(controlled && /^(?:slash-commands|file-mentions)-\d+$/.test(controlled));
  const original = new Map(['role', 'aria-autocomplete', 'aria-haspopup', 'aria-controls', 'aria-expanded', 'aria-activedescendant'].map(name => [name, ownedByOther ? null : textarea.getAttribute(name)]));
  const listeners = new AbortController(), signal = listeners.signal;
  const rows = new Map<string, HTMLButtonElement>();
  // Only a handful of queries from the current composer are retained; native discovery
  // caches the bounded file index so keystrokes do not repeatedly walk the checkout.
  const cache = new Map<string, { files: MentionEntry[]; at: number }>();
  let context = '', query: string | undefined, files: MentionEntry[] = [], active = '';
  let opened = false, disposed = false, composing = false, loading = false, dismissed = '';
  let read: Read | undefined;
  let generation = 0, searchTimer = 0, positionFrame = 0, rowId = 0, error = '';

  function token(): Token | undefined {
    if (composing || textarea.disabled || textarea.readOnly || document.activeElement !== textarea) return;
    // The picker only exists behind an `@`: a message without one never pays for the text scans mentionToken does, nor for
    // the line-box measurement below, which reads layout. Upstream's order is kept — the token is parsed first, and only a
    // token the draft really holds is checked against the box.
    if (!textarea.value.includes('@')) return;
    const found = mentionToken(textarea);
    return found && textarea.getClientRects().length ? found : undefined;
  }
  function invalidate(): void { generation++; clearTimeout(searchTimer); searchTimer = 0; loading = false; query = undefined; }
  /** Drops the remembered read of the draft for a close the draft cannot explain — a blur, a composition start, the
   * composer going out of sight: the text, the caret and the context may all come back unchanged, so only a fresh read
   * can decide to open again. */
  function reread(): void { read = undefined; }
  function close(suppress = false): void {
    if (suppress) dismissed = textarea.value;
    invalidate();
    if (!opened) return;
    opened = false; cancelAnimationFrame(positionFrame); positionFrame = 0;
    // A slash-command picker may have claimed this same textarea in this event.
    if (textarea.getAttribute('aria-controls') === list.id) {
      for (const [name, value] of original) {
        if (value === null) textarea.removeAttribute(name); else textarea.setAttribute(name, value);
      }
    }
    hidePopover(panel);
  }
  function position(): void {
    positionFrame = 0;
    if (!opened) return;
    if (!textarea.isConnected || !textarea.getClientRects().length) { reread(); close(); return; }
    const viewport = window.visualViewport;
    const left = (viewport?.offsetLeft ?? 0) + 12, top = (viewport?.offsetTop ?? 0) + 12;
    const width = Math.max(0, (viewport?.width ?? innerWidth) - 24), height = Math.max(0, (viewport?.height ?? innerHeight) - 24);
    const anchor = textarea.closest('.composer, .launcher-compose') ?? textarea;
    const rect = anchor.getBoundingClientRect(), above = rect.top - top - 8, below = top + height - rect.bottom - 8;
    const placement = above >= Math.min(240, height / 2) || above >= below ? 'above' : 'below';
    const room = placement === 'above' ? above : below;
    panel.style.width = `${Math.min(400, width)}px`;
    panel.style.maxHeight = `${Math.min(380, Math.max(120, room), height)}px`;
    panel.style.left = `${Math.max(left, Math.min(rect.left, left + width - panel.offsetWidth))}px`;
    panel.style.top = `${Math.max(top, Math.min(placement === 'above' ? rect.top - panel.offsetHeight - 8 : rect.bottom + 8, top + height - panel.offsetHeight))}px`;
    panel.dataset.placement = placement;
  }
  function schedulePosition(event?: Event): void {
    if (event?.target instanceof Node && panel.contains(event.target)) return;
    if (opened && !positionFrame) positionFrame = requestAnimationFrame(position);
  }
  function setActive(path: string, scroll = false): void {
    active = path;
    for (const [key, row] of rows) row.setAttribute('aria-selected', String(key === path));
    const row = rows.get(path);
    if (row && !loading) {
      textarea.setAttribute('aria-activedescendant', row.id);
      if (scroll) row.scrollIntoView({ block: 'nearest' });
    } else textarea.removeAttribute('aria-activedescendant');
  }
  function render(): void {
    if (!opened) return;
    const keyOf = (file: MentionEntry) => file.root ? `${file.root}\0${file.path}` : file.path;
    const visible = new Set(files.map(keyOf));
    for (const [key, row] of rows) if (!visible.has(key)) { row.remove(); rows.delete(key); }
    panel.querySelectorAll('.file-mention-group').forEach(group => group.remove());
    for (const [index, file] of files.entries()) {
      const key = keyOf(file);
      const displayPath = file.rootAlias ? `${file.rootAlias}/${file.path}` : file.path;
      let row = rows.get(key);
      if (!row) {
        row = document.createElement('button'); row.type = 'button'; row.tabIndex = -1;
        row.className = 'file-mention-option'; row.dataset.filePath = key;
        row.setAttribute('role', 'option'); row.id = `${list.id}-option-${++rowId}`; row.title = file.app || file.settings ? file.name : displayPath;
        const copy = document.createElement('span'), name = document.createElement('strong'), directory = document.createElement('small');
        name.textContent = file.isDir ? file.name + '/' : file.name;
        directory.textContent = file.detail ?? (file.rootAlias ? (file.path.includes('/') ? `${file.rootAlias}/${file.path.slice(0, file.path.lastIndexOf('/'))}` : file.rootAlias) : (file.path.includes('/') ? file.path.slice(0, file.path.lastIndexOf('/')) : 'Project root'));
        copy.append(name, directory); row.innerHTML = file.icon ? icon(file.icon) : fileIcon(file.name, file.isDir); row.append(copy); rows.set(key, row);
        if (file.mention && !file.app) row.classList.add('file-mention-reference');
        if (file.isDir) row.classList.add('file-mention-folder');
        if (file.app) row.classList.add('file-mention-app');
        if (file.settings) row.classList.add('file-mention-hint');
      } else if (file.settings) {
        // A kept hint row follows the status it reports (off, then on without Accessibility).
        row.title = file.name; row.querySelector('strong')!.textContent = file.name; row.querySelector('small')!.textContent = file.detail ?? '';
      }
      row.disabled = loading;
      if (list.children[index] !== row) list.insertBefore(row, list.children[index] ?? null);
    }
    // App rows exist only once app-mention-search.ts has loaded: it labels their groups.
    appSearch?.labelGroups(list, files, rows);
    setActive(visible.has(active) ? active : files[0] ? keyOf(files[0]) : '');
    list.setAttribute('aria-busy', String(loading));
    const apps = files.filter(file => file.app).length, references = files.filter(file => file.mention && !file.app).length;
    const hints = files.filter(file => file.settings).length;
    const folders = files.filter(file => file.isDir && !file.mention).length, plain = files.length - apps - references - folders - hints;
    // The title and the listbox's name say what the list holds: apps beside files read as "Apps and files".
    const title = apps ? (apps === files.length ? 'Apps' : references ? 'Apps, files and GitHub' : 'Apps and files') : references ? 'Files and GitHub' : 'Project files';
    panel.querySelector('header strong')!.textContent = title;
    list.setAttribute('aria-label', title);
    status.textContent = loading ? 'Searching…' : error || (files.length === hints ? 'No matching files in this project.' : [plain ? `${plain === 40 ? 'Top ' : ''}${plain} file${plain === 1 ? '' : 's'}` : '', folders ? `${folders} folder${folders === 1 ? '' : 's'}` : '', references ? `${references} on GitHub` : '', apps ? `${apps} app${apps === 1 ? '' : 's'}` : ''].filter(Boolean).join(' · '));
    // A lone Settings hint: Tab closes and Enter opens Settings (keydown), so the footer says that.
    panel.lastElementChild!.lastElementChild!.textContent = hints && files.length === hints ? '↵ open Settings' : 'Tab or ↵ mention';
    position();
  }
  async function search(value: string, ticket: number, key: string): Promise<void> {
    searchTimer = 0;
    const current = () => !disposed && opened && ticket === generation && key === options.contextKey();
    // Running apps join only while host computer use is on. A failed file search still lists them; an older query is
    // dropped by the ticket.
    // A slow app lookup is waited on for APPS_WAIT_MS only: the files show first and the apps are added when they land.
    const lookup = options.apps?.() ? import('./app-mention-search').then(module => (appSearch = module).appMentions(value)) : null;
    const late = Symbol('late');
    const [result, early] = await Promise.allSettled([options.search(value),
      lookup && Promise.race([lookup, new Promise<typeof late>(resolve => setTimeout(resolve, APPS_WAIT_MS, late))])]);
    if (!current()) return;
    let found: MentionEntry[] = [];
    if (result.status === 'fulfilled') {
      const seen = new Set<string>();
      // Folders are offered as `@path/` so an agent can be pointed at an area of the checkout.
      found = result.value.filter(file => {
        const key = file.root ? `${file.root}\0${file.path}` : file.path;
        if (!file.path || seen.has(key)) return false;
        seen.add(key); return true;
      }).slice(0, 50);
    } else error = result.reason instanceof Error ? result.reason.message : String(result.reason);
    const merge = (looked: Awaited<typeof lookup> | undefined) => {
      // Apps lead when the query starts an app's name; otherwise they follow the first few files.
      const at = looked?.lead ? 0 : Math.min(FILES_BEFORE_APPS, found.length);
      const hint = options.settingsHints !== false ? looked?.hint : undefined;
      files = [...found.slice(0, at), ...looked?.apps ?? [], ...found.slice(at), ...(hint ? [hint] : [])];
    };
    const pending = early.status === 'fulfilled' && early.value === late;
    merge(early.status === 'fulfilled' && !pending ? early.value as Awaited<typeof lookup> : undefined);
    loading = false; render();
    if (pending) void lookup!.then(looked => {
      if (!current()) return;
      merge(looked); render();
      if (result.status === 'fulfilled') cache.set(value, { files, at: Date.now() });
    }, () => {});
    if (result.status === 'rejected') return;
    cache.delete(value); cache.set(value, { files, at: Date.now() });
    if (cache.size > 12) cache.delete(cache.keys().next().value!);
  }
  // One keystroke fires input, keyup and selectionchange against the same draft, and an event cannot decide differently
  // from the last one unless one of the cheap reads in `read` moved: a repeat costs a comparison instead of a token scan,
  // its line-box measurement and a render. Both paths are covered, not just the open one — a closed composer holding an
  // `@` in an ordinary word or an email address scans once per keystroke, where every event used to. What the key cannot
  // see is layout, and a close the draft cannot explain (blur, composition start, the composer hidden), so `reread()`
  // drops it there: a panel closed by a blur still opens again on the refocus that restores the same text and caret.
  function refresh(): void {
    if (disposed) return;
    const value = textarea.value;
    if (!opened && !value.includes('@')) { reread(); return; }
    const key = options.contextKey();
    if (key !== context) { close(); context = key; cache.clear(); files = []; active = ''; error = ''; dismissed = ''; }
    const now: Read = { value, start: textarea.selectionStart, end: textarea.selectionEnd, key,
      composing, focused: document.activeElement === textarea, editable: !textarea.disabled && !textarea.readOnly, dismissed };
    if (read && sameRead(read, now)) return;
    read = now;
    const current = key ? token() : undefined;
    if (!current || dismissed === textarea.value) { close(); return; }
    const entering = !opened;
    if (entering) {
      opened = true;
      textarea.setAttribute('role', 'combobox'); textarea.setAttribute('aria-autocomplete', 'list'); textarea.setAttribute('aria-haspopup', 'listbox');
      textarea.setAttribute('aria-expanded', 'true'); textarea.setAttribute('aria-controls', list.id);
      (textarea.closest('dialog[open]') ?? document.body).append(panel);
    }
    if (query !== current.query) {
      invalidate(); query = current.query; error = '';
      const cached = cache.get(query);
      if (cached && Date.now() - cached.at < 5000) files = cached.files;
      else {
        loading = true;
        const ticket = generation, value = query;
        searchTimer = window.setTimeout(() => void search(value, ticket, key), 110);
      }
    }
    render();
    if (entering) showPopover(panel, textarea);
  }
  function choose(path: string): void {
    const keyOf = (item: MentionEntry) => item.root ? `${item.root}\0${item.path}` : item.path;
    const current = token(), file = files.find(item => keyOf(item) === path);
    if (!current || !file || loading || context !== options.contextKey()) return;
    if (file.settings) { close(true); openSettings(file.settings); return; }
    const targetPath = file.rootAlias ? `${file.rootAlias}/${file.path}` : file.path;
    const reference = file.mention ?? fileMention(file.isDir ? targetPath.replace(/\/?$/, '/') : targetPath);
    const suffix = textarea.value.slice(current.end);
    const insertion = reference + (/^\s/.test(suffix) ? '' : ' ');
    if (textarea.maxLength >= 0 && textarea.value.length - (current.end - current.start) + insertion.length > textarea.maxLength) {
      status.textContent = 'There is not enough room for this reference. Shorten your message first.'; return;
    }
    textarea.setRangeText(insertion, current.start, current.end, 'end');
    if (/^\s/.test(suffix)) textarea.setSelectionRange(current.start + reference.length + 1, current.start + reference.length + 1);
    close(); textarea.dispatchEvent(new Event('input', { bubbles: true }));
    options.select?.(file);
  }
  function keydown(event: KeyboardEvent): void {
    if (!opened || composing || isImeKey(event) || event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
    if (event.key === 'Escape') { event.preventDefault(); event.stopImmediatePropagation(); close(true); return; }
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault(); event.stopImmediatePropagation();
      if (!loading && files.length) {
        const keyOf = (item: MentionEntry) => item.root ? `${item.root}\0${item.path}` : item.path;
        const index = files.findIndex(file => keyOf(file) === active);
        setActive(keyOf(files[(index + (event.key === 'ArrowDown' ? 1 : -1) + files.length) % files.length]), true);
      }
    } else if (event.key === 'Enter' || event.key === 'Tab') {
      // A lone settings hint (computer use off): Tab acts as on an empty picker; Enter opens it, like a click.
      const empty = !files.some(file => !file.settings);
      if (event.key === 'Tab' && empty && !loading) { close(true); return; }
      event.preventDefault(); event.stopImmediatePropagation();
      const pick = empty ? event.key === 'Enter' && files[0]?.path : active;
      if (!loading && pick) choose(pick);
    }
  }
  // Computer use turned off: cached lists must not keep offering apps (the next search adds the hint instead).
  window.addEventListener(APPS_AVAILABLE_EVENT, () => {
    if (appsAvailable()) return;
    for (const [key, entry] of cache) cache.set(key, { ...entry, files: entry.files.filter(file => !file.app) });
    if (files.some(file => file.app)) { files = files.filter(file => !file.app); render(); }
  }, { signal });
  const input = () => { dismissed = ''; refresh(); };
  textarea.addEventListener('input', input, { signal }); textarea.addEventListener('focus', input, { signal });
  textarea.addEventListener('keydown', keydown, { signal, capture: true });
  for (const name of ['click', 'keyup']) textarea.addEventListener(name, refresh, { signal });
  textarea.addEventListener('blur', () => { reread(); close(); }, { signal });
  textarea.addEventListener('compositionstart', () => { composing = true; reread(); close(); }, { signal });
  textarea.addEventListener('compositionend', () => { composing = false; input(); }, { signal });
  document.addEventListener('selectionchange', refresh, { signal });
  document.addEventListener('pointerdown', event => {
    if (event.target instanceof Node && event.target !== textarea && !panel.contains(event.target)) close(true);
  }, { signal, capture: true });
  panel.addEventListener('pointerdown', event => { if ((event.target as Element).closest('button')) event.preventDefault(); }, { signal });
  panel.addEventListener('click', event => {
    const path = (event.target as Element).closest<HTMLElement>('[data-file-path]')?.dataset.filePath;
    if (path) choose(path);
  }, { signal });
  window.addEventListener('resize', schedulePosition, { signal }); window.addEventListener('scroll', schedulePosition, { signal, capture: true });
  window.visualViewport?.addEventListener('resize', schedulePosition, { signal }); window.visualViewport?.addEventListener('scroll', schedulePosition, { signal });
  const resize = new ResizeObserver(() => schedulePosition()); resize.observe(textarea);
  refresh();
  return { refresh, dispose() {
    if (disposed) return;
    close(); disposed = true; listeners.abort(); resize.disconnect(); cache.clear(); rows.clear(); files = [];
  } };
}

/** Opens a Settings page through the window's `settings-page` action (main.ts), as a Settings link would. */
function openSettings(page: string): void {
  const link = document.createElement('button');
  link.type = 'button'; link.hidden = true; link.dataset.action = 'settings-page'; link.dataset.id = page;
  document.body.append(link); link.click(); link.remove();
}
