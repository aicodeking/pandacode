import { copyToClipboard } from './clipboard.ts';
import type { BranchList, GitCompare, GitFile, GitStatus } from './types';
import type { DiffViewerController } from './diff-viewer';
import { escape, fileIcon, icon, isImeKey } from './dom';
import './changes-view.css';
import { errorText } from './error-text';

export interface ChangesViewDeps {
  loadDiff(path: string, staged: boolean, folder?: string): Promise<string>;
  stage(paths: string[], staged: boolean, folder?: string): Promise<void>;
  commit(message: string, folder?: string): Promise<void>;
  /** A commit message written by the configured agent (from the primary repository's staged files); text the user then edits. */
  generate(): Promise<string>;
  /** Opens a changed file; `folder` is the entry's repository qualifier, so the host never re-derives it from the qualified path. */
  openFile(path: string, folder?: string): void;
  refresh(): void;
  notify(message: string): void;
  notifyError?(message: string): void;
  choose(anchor: HTMLElement, title: string, items: { id: string; label: string; icon?: string; danger?: boolean; disabled?: boolean; selected?: boolean; heading?: string }[], onSelect: (id: string) => void, live?: ChooseLive): void;
  /** When given, "Compare with base" shows the branch's commits and files against another branch (`main`), or one of its commits. */
  compare?: {
    branches(): Promise<BranchList>;
    files(base: string, commit?: string): Promise<GitCompare>;
    diff(base: string, commit: string | undefined, path: string): Promise<string>;
  };
  /** When given, the … menu offers to move the work into an isolated worktree. */
  worktree?(): void;
}
/** A menu that stays open for a follow-up choice and takes new items while open. */
export interface ChooseLive {
  keepOpen?(id: string): boolean;
  onOpen?(menu: { setItems(items: { id: string; label: string; icon?: string; selected?: boolean; heading?: string }[]): void }): void;
  onClose?(): void;
}
export interface ChangesView {
  /** Re-renders from `status`. Loaded patches are quietly refetched (at most once a second) when
   * `status` is a new object, or always/never with an explicit `refetch`; a viewer re-mounts only
   * when its patch text changed. */
  update(status: GitStatus | null, error?: string, options?: { refetch?: boolean }): void;
  dispose(): void;
}

type Scope = 'all' | 'unstaged' | 'staged' | 'branch';
type Load = 'idle' | 'loading' | 'loaded' | 'error';
interface Entry {
  path: string; folder: string; staged: boolean; sig: string; code: string;
  el: HTMLElement; body: HTMLElement; stat: HTMLElement;
  load: Load; token: number; raw: string; patch: string; adds: number; dels: number;
  viewer?: DiffViewerController; slot?: HTMLElement; shown?: string;
  /** Viewers still on screen until their replacement has rendered. */
  stale: { viewer: DiffViewerController; slot: HTMLElement }[];
}
/** One repository's slice of the status; the single-folder task has one unnamed group. The
 * primary repository keeps bare paths: its `folder` qualifier is empty even when it has a label. */
interface RepoGroup { label: string; folder: string; branch: string; ahead: number; behind: number; files: GitFile[] }

const EAGER = 8;
/** A list hidden this long (the inspector closed or another tab shown) gives back its mounted diffs, so the diff engine
 *  can retire and free its workers; they mount again, from the kept patch text, once the list is shown. */
export const HIDDEN_RELEASE_MS = 10_000;
const REFETCH_GAP = 1_000;
// Added to each diff's shadow root (by the viewer, also for hunk groups that mount later): long lines scroll with a visible bar; wrapped code may break anywhere (so indentation never
// sits alone on a row), and hunk headers are one slim muted line.
const SHADOW_CSS = `
  pre[data-diff][data-overflow='wrap'] [data-line] { white-space: pre-wrap; word-break: break-all; overflow-wrap: anywhere; }
  pre[data-diff] [data-code] { scrollbar-gutter: stable; }
  pre[data-diff] [data-code]::-webkit-scrollbar { height: 10px; background: transparent; }
  pre[data-diff] [data-code]::-webkit-scrollbar-thumb { background: color-mix(in srgb, currentColor 35%, transparent); border-radius: var(--radius-chip); border: 2px solid transparent; background-clip: content-box; }
  pre[data-diff] [data-code]::-webkit-scrollbar-thumb:hover { background: color-mix(in srgb, currentColor 55%, transparent); background-clip: content-box; }
  [data-file-info] { border-block: 0; }
  pre[data-diff] [data-gutter] { background-color: color-mix(in srgb, var(--diffs-fg, currentColor) 5%, var(--diffs-bg)); }
  pre[data-diff] [data-separator='metadata'] { height: calc(var(--mono-size) * 5 / 3); }
  pre[data-diff] [data-separator='metadata'] [data-separator-wrapper] {
    font-size:var(--type-caption); line-height:calc(var(--mono-size) * 5 / 3); opacity: .8;
    background-color: color-mix(in srgb, var(--diffs-bg-separator) 45%, var(--diffs-bg));
  }
  /* The vendor sheet is one @layer base block; these unlayered rules win and put its literal radii (3px, 4px, 6px) on the scale. */
  [data-diff-span] { border-radius: var(--radius-hair); }
  [data-utility-button] { border-radius: var(--ds-control-radius); }
  [data-separator-content] { border-start-end-radius: var(--radius-chip); border-end-end-radius: var(--radius-chip); }`;
const TRUNCATED = /\n*\[Preview truncated at [^\]]*\]\n*$/;
const SCOPES: Record<Scope, string> = { all: 'All changes', unstaged: 'Unstaged', staged: 'Staged', branch: 'Branch vs base' };
const STATUS: Record<string, string> = { A: 'Added', M: 'Modified', D: 'Deleted', R: 'Renamed', C: 'Copied', T: 'Modified', U: 'Conflict', '?': 'Untracked' };
const FOLD = '<svg class="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m7 4 5 5 5-5M7 20l5-5 5 5"/></svg>';
const UNFOLD = '<svg class="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m7 9 5-5 5 5M7 15l5 5 5-5"/></svg>';

export const isStaged = (f: GitFile): boolean => ![' ', '?', '!', '.'].includes(f.index);
export const isUnstaged = (f: GitFile): boolean => ![' ', '!', '.'].includes(f.working) || f.index === '?';

/** Added and removed lines inside hunks; file headers (`---`/`+++`) never count. */
export function countLines(patch: string): { adds: number; dels: number } {
  let adds = 0, dels = 0, hunk = false;
  for (const line of patch.split('\n')) {
    if (line.startsWith('diff ')) hunk = false;
    else if (line.startsWith('@@')) hunk = true;
    else if (hunk && line[0] === '+') adds++;
    else if (hunk && line[0] === '-') dels++;
  }
  return { adds, dels };
}

function iconButton(action: string, label: string, svg: string, extra = ''): string {
  return `<button type="button" class="cv-icon" data-cv-action="${action}" title="${escape(label)}" aria-label="${escape(label)}" ${extra}>${svg}</button>`;
}

export function mountChangesView(host: HTMLElement, deps: ChangesViewDeps): ChangesView {
  let scope: Scope = 'all';
  let status: GitStatus | null = null;
  let error: string | undefined;
  let disposed = false;
  let committing = false;
  let generating = false;
  /** The last message the agent wrote, so regenerating may replace it without asking. */
  let generated = '';
  let commitFolder = '';
  const entries = new Map<string, Entry>();
  const collapsed = new Set<string>();
  let order: string[] = [];
  let viewerModule: Promise<typeof import('./diff-viewer')> | undefined;
  let lastRefetch = 0, refetchTimer = 0, fitFrame = 0, hiddenTimer = 0;

  host.classList.add('changes-view');
  host.innerHTML = `
    <div class="cv-header">
      <button type="button" class="cv-scope" data-cv-action="scope" aria-haspopup="menu">${icon('branch')}<span class="cv-scope-label"></span>${icon('down', 'cv-caret')}</button>
      <span class="cv-files"></span><span class="cv-adds"></span><span class="cv-dels"></span>
      <span class="cv-branch" hidden></span>
      <span class="cv-spacer"></span>
      ${iconButton('fold-all', 'Collapse all', FOLD, 'aria-pressed="false"')}
      ${iconButton('menu', 'More actions', icon('more'), 'aria-haspopup="menu"')}
    </div>
    <form class="cv-commit" hidden>
      <textarea class="cv-commit-input" rows="1" placeholder="Commit message" aria-label="Commit message" autocomplete="off" spellcheck="true"></textarea>
      <button type="button" class="cv-icon cv-ai" data-cv-action="ai" title="Write a commit message with AI" aria-label="Write a commit message with AI">${icon('spark')}</button>
      <button type="submit" class="cv-commit-submit">Commit</button>
    </form>
    <div class="cv-body" tabindex="-1"><div class="cv-list"></div></div>`;
  const q = <T extends HTMLElement>(s: string) => host.querySelector<T>(s)!;
  const body = q('.cv-body'), list = q('.cv-list'), scopeLabel = q('.cv-scope-label'), filesLabel = q('.cv-files');
  const addsLabel = q('.cv-adds'), delsLabel = q('.cv-dels'), branchLabel = q('.cv-branch'), foldButton = q<HTMLButtonElement>('[data-cv-action="fold-all"]');
  const commitBar = q<HTMLFormElement>('.cv-commit'), commitInput = q<HTMLTextAreaElement>('.cv-commit-input'), commitSubmit = q<HTMLButtonElement>('.cv-commit-submit'), commitAi = q<HTMLButtonElement>('.cv-ai');

  /** The list has a real box: a hidden or closed inspector gives it 0×0, where every row "intersects" the empty root.
   *  Nothing loads or mounts then, so a closed inspector never starts the diff engine. */
  const hasSize = (): boolean => {
    if (!body.isConnected) return false;
    const rect = body.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  };
  /** Set when something was skipped for want of a size: the next resize with a size runs reveal(). */
  let skipped = false;
  /** Mounts parked while the list had no size: each runs once it has one. */
  const parked = new Set<Entry>();
  /** Entries are keyed by folder label plus path, so paths never collide across repositories. */
  const entryKey = (path: string, folder: string): string => folder ? `${folder}\0${path}` : path;
  const keyOf = (entry: Entry): string => entryKey(entry.path, entry.folder);
  const multi = (): boolean => (status?.repos?.length ?? 0) > 1;
  const groups = (): RepoGroup[] => {
    if (!status?.isRepo) return [];
    if (multi()) return (status.repos ?? []).map((repo, index) => ({ label: repo.label, folder: index === 0 ? '' : repo.label, branch: repo.branch, ahead: repo.ahead, behind: repo.behind, files: repo.files }));
    return [{ label: '', folder: '', branch: '', ahead: 0, behind: 0, files: status.files }];
  };
  const filesOf = (folder: string): GitFile[] => folder ? groups().find(group => group.folder === folder)?.files ?? [] : status?.isRepo ? status.files : [];
  const stagedFiles = (folder = '') => filesOf(folder).filter(isStaged);
  const unstagedFiles = (folder = '') => filesOf(folder).filter(isUnstaged);

  const observer = new IntersectionObserver(records => {
    if (!hasSize()) { skipped = true; return; }
    for (const record of records) {
      if (!record.isIntersecting) continue;
      const entry = entries.get(entryKey((record.target as HTMLElement).dataset.path ?? '', (record.target as HTMLElement).dataset.repo ?? ''));
      if (entry && entry.load === 'idle') void load(entry);
    }
  }, { root: body, rootMargin: '800px 0px' });
  const resizer = new ResizeObserver(() => {
    scheduleFit();
    if (hasSize()) {
      clearTimeout(hiddenTimer); hiddenTimer = 0;
      // Mounting diffs resizes the panel: inside this delivery that is a ResizeObserver loop, so it waits a frame.
      if (skipped) requestAnimationFrame(() => { if (!disposed && skipped && hasSize()) reveal(); });
    } else if (!hiddenTimer) hiddenTimer = window.setTimeout(releaseHidden, HIDDEN_RELEASE_MS);
  });
  /** Still hidden: dispose every mounted viewer and park its entry, so reveal() mounts it again. */
  function releaseHidden(): void {
    hiddenTimer = 0;
    if (disposed || hasSize()) return;
    for (const entry of entries.values()) {
      if (!entry.viewer && !entry.stale.length) continue;
      drop(entry);
      entry.body.innerHTML = '<div class="cv-placeholder">Loading diff…</div>';
      if (entry.load === 'loaded') { parked.add(entry); skipped = true; }
    }
  }
  resizer.observe(body);

  // "Compare with base": the branch against `base` (default `main`), all its commits or just `commit`.
  let base = '', commit = '', cmp: GitCompare | null = null, cmpError = '', cmpToken = 0, branchList: BranchList | null = null;
  const compareKey = (): string => scope === 'branch' ? `${base}:${commit}` : '';
  async function loadCompare(): Promise<void> {
    const compare = deps.compare;
    if (!compare) return;
    const token = ++cmpToken;
    try {
      if (!base) {
        branchList = await compare.branches();
        if (disposed || token !== cmpToken) return;
        const { defaultBranch, current, branches } = branchList;
        base = defaultBranch && defaultBranch !== current ? defaultBranch : branches.find(name => name !== current) ?? '';
      }
      if (!base) { cmp = null; cmpError = 'There is no other branch to compare with'; render(); return; }
      const next = await compare.files(base, commit || undefined);
      if (disposed || token !== cmpToken) return;
      if (commit && !next.commits.length) { commit = ''; void loadCompare(); return; }
      if (JSON.stringify(next) !== JSON.stringify(cmp)) cmp = next;
      cmpError = '';
    } catch (reason) {
      if (disposed || token !== cmpToken) return;
      cmp = null;
      cmpError = errorText(reason, 'Unable to compare');
    }
    render();
    refreshScopeMenu?.();
  }

  function visible(): { file: GitFile; staged: boolean; folder: string }[] {
    if (scope === 'branch') return (cmp?.files ?? []).map(file => ({ file, staged: true, folder: '' })).sort((a, b) => a.file.path.localeCompare(b.file.path));
    return groups().flatMap(group => group.files.flatMap(file => {
      const s = isStaged(file), u = isUnstaged(file);
      if (scope === 'staged') return s ? [{ file, staged: true, folder: group.folder }] : [];
      if (scope === 'unstaged') return u ? [{ file, staged: false, folder: group.folder }] : [];
      return s || u ? [{ file, staged: !u, folder: group.folder }] : [];
    }).sort((a, b) => a.file.path.localeCompare(b.file.path)));
  }

  function setStat(entry: Entry): void {
    const parts: string[] = [];
    if (entry.load === 'loaded') {
      if (entry.adds) parts.push(`<span class="cv-add">+${entry.adds}</span>`);
      if (entry.dels) parts.push(`<span class="cv-del">-${entry.dels}</span>`);
    }
    entry.stat.innerHTML = parts.join('');
    scheduleFit();
  }

  /** Directories lose leading segments (`…/components`), never a mid-word fragment. Every path is written, then every
   *  width read in one layout; the shortened candidates are measured off-layout on a canvas in the paths' font. */
  function fitDirs(els: readonly HTMLElement[]): void {
    for (const el of els) el.textContent = el.dataset.dir ?? '';
    // While a path overflows, flex shrinks its box to the room there is: its width is that room.
    const over = els.flatMap(el => el.clientWidth && el.scrollWidth > el.clientWidth ? [{ el, room: el.clientWidth }] : []);
    if (!over.length) return;
    // The canvas measures only what its font shorthand says: spacing or font features it cannot see, or a shorthand the
    // engine leaves empty, fall back to measuring each candidate in place.
    const style = getComputedStyle(over[0].el);
    const plain = Boolean(style.font) && (style.letterSpacing === 'normal' || parseFloat(style.letterSpacing) === 0) && (style.wordSpacing === 'normal' || parseFloat(style.wordSpacing) === 0) && style.fontFeatureSettings === 'normal' && (style.fontKerning === 'auto' || style.fontKerning === 'normal' || !style.fontKerning);
    const context = plain ? document.createElement('canvas').getContext('2d') : null;
    if (context) context.font = style.font;
    for (const { el, room } of over) {
      const parts = (el.dataset.dir ?? '').split('/');
      const fits = (text: string): boolean => context ? Math.ceil(context.measureText(text).width) <= room : (el.textContent = text, el.scrollWidth <= el.clientWidth);
      let shown = '';
      for (let i = 1; i < parts.length && !shown; i++) if (fits(`…/${parts.slice(i).join('/')}`)) shown = `…/${parts.slice(i).join('/')}`;
      // No room for even the last folder: the full path stays in the title.
      el.textContent = shown;
    }
  }
  /** The paths last fitted, with their rows' text (a row's counts take room from its path) and the list's width: the
   *  same nodes with the same text in the same width fit the same, so they are not measured again. */
  let fitted: { els: HTMLElement[]; texts: string[]; width: number } | undefined;
  const rowText = (el: HTMLElement): string => `${el.dataset.dir ?? ''}\n${el.closest('.cv-file-header')?.textContent ?? el.textContent}`;
  function scheduleFit(): void {
    fitFrame ||= requestAnimationFrame(() => {
      fitFrame = 0;
      if (disposed) return;
      const els = [...body.querySelectorAll<HTMLElement>('.cv-dir')], width = body.clientWidth, texts = els.map(rowText);
      if (fitted && fitted.width === width && fitted.els.length === els.length && els.every((el, i) => el === fitted!.els[i] && texts[i] === fitted!.texts[i])) return;
      fitDirs(els);
      fitted = { els, texts: els.map(rowText), width };
    });
  }

  function totals(): void {
    let adds = 0, dels = 0;
    for (const entry of entries.values()) if (entry.load === 'loaded') { adds += entry.adds; dels += entry.dels; }
    const n = entries.size;
    filesLabel.textContent = n ? `${n} file${n === 1 ? '' : 's'}` : '';
    addsLabel.textContent = n ? `+${adds}` : '';
    delsLabel.textContent = n ? `-${dels}` : '';
    const allFolded = n > 0 && [...entries.keys()].every(p => collapsed.has(p));
    foldButton.innerHTML = allFolded ? UNFOLD : FOLD;
    foldButton.title = allFolded ? 'Expand all' : 'Collapse all';
    foldButton.setAttribute('aria-label', foldButton.title);
    foldButton.setAttribute('aria-pressed', String(allFolded));
    foldButton.disabled = !n;
    commitSubmit.disabled = committing || generating || !stagedFiles(commitFolder).length || !commitInput.value.trim();
    // The agent reads the primary repository's staged files, so it writes no message for another repository.
    commitAi.disabled = generating || Boolean(commitFolder) || !stagedFiles(commitFolder).length;
    commitAi.setAttribute('aria-busy', String(generating));
  }

  function element(path: string, folder: string): Entry['el'] {
    const slash = path.lastIndexOf('/');
    const name = path.slice(slash + 1), dir = slash > 0 ? path.slice(0, slash) : '';
    const el = document.createElement('section');
    el.className = 'cv-file';
    el.dataset.path = path;
    if (folder) el.dataset.repo = folder;
    el.innerHTML = `
      <div class="cv-file-header">
        <button type="button" class="cv-toggle" data-cv-action="toggle" aria-expanded="true" aria-label="Collapse ${escape(path)}">${icon('chevron', 'cv-chevron')}</button>
        <span class="cv-file-icon">${fileIcon(name, false)}</span>
        <button type="button" class="cv-file-name" data-cv-action="toggle" title="${escape(path)}"><span class="cv-name">${escape(name)}</span>${dir ? `<span class="cv-dir" data-dir="${escape(dir)}" title="${escape(dir)}">${escape(dir)}</span>` : ''}</button>
        ${iconButton('copy', 'Copy path', icon('copy'), 'tabindex="-1"').replace('cv-icon', 'cv-icon cv-copy')}
        <span class="cv-stat"></span>
        <span class="cv-pill"></span>
        ${iconButton('file-menu', 'File actions', icon('more'), 'aria-haspopup="menu"')}
      </div>
      <div class="cv-file-body"><div class="cv-placeholder">Loading diff…</div></div>`;
    return el;
  }

  /** The slim per-repository heading shown only when the task spans several. */
  function repoHeading(group: RepoGroup): HTMLElement {
    const el = document.createElement('div');
    el.className = 'cv-repo';
    el.dataset.repo = group.label;
    const counts = [
      group.ahead ? `<span class="cv-repo-ahead" title="${group.ahead} ahead of the remote">↑${group.ahead}</span>` : '',
      group.behind ? `<span class="cv-repo-behind" title="${group.behind} behind the remote">↓${group.behind}</span>` : '',
    ].join('');
    el.innerHTML = `<span class="cv-repo-name" title="${escape(group.label)}">${escape(group.label)}</span>` +
      (group.branch ? `<span class="cv-repo-branch" title="Branch ${escape(group.branch)}">${escape(group.branch)}</span>` : '') +
      counts +
      `<span class="cv-spacer"></span>` +
      iconButton('repo-menu', `${group.label} actions`, icon('more'), 'aria-haspopup="menu"').replace('data-cv-action', `data-repo="${escape(group.label)}" data-cv-action`);
    return el;
  }

  function drop(entry: Entry): void {
    parked.delete(entry);
    entry.viewer?.dispose();
    for (const old of entry.stale.splice(0)) old.viewer.dispose();
    entry.viewer = entry.slot = entry.shown = undefined;
  }

  function reset(entry: Entry): void {
    drop(entry);
    entry.token++;
    entry.load = 'idle';
    entry.raw = entry.patch = '';
    entry.adds = entry.dels = 0;
    entry.body.innerHTML = '<div class="cv-placeholder">Loading diff…</div>';
    setStat(entry);
  }

  function paint(entry: Entry, code: string): void {
    entry.code = code;
    const label = STATUS[code] ?? 'Modified';
    const pill = entry.el.querySelector<HTMLElement>('.cv-pill')!;
    pill.textContent = label;
    pill.dataset.status = label.toLowerCase();
    const folded = collapsed.has(keyOf(entry));
    entry.el.classList.toggle('collapsed', folded);
    const toggle = entry.el.querySelector<HTMLElement>('.cv-toggle')!;
    toggle.setAttribute('aria-expanded', String(!folded));
    toggle.setAttribute('aria-label', `${folded ? 'Expand' : 'Collapse'} ${entry.path}`);
    entry.body.hidden = folded;
  }

  /** A quiet load keeps the current diff on screen and changes nothing when the text is unchanged. */
  async function load(entry: Entry, quiet = false): Promise<void> {
    const token = ++entry.token;
    if (!quiet) entry.load = 'loading';
    try {
      const text = scope === 'branch' && deps.compare ? await deps.compare.diff(base, commit || undefined, entry.path) : await deps.loadDiff(entry.path, entry.staged, entry.folder || undefined);
      if (disposed || entries.get(keyOf(entry)) !== entry || token !== entry.token) return;
      if (quiet && entry.load === 'loaded' && text === entry.raw) { mountViewer(entry); return; }
      entry.raw = text;
      const truncated = TRUNCATED.test(text);
      entry.patch = truncated ? text.replace(TRUNCATED, '\n') : text;
      Object.assign(entry, countLines(entry.patch), { load: 'loaded' as Load });
      entry.el.dataset.truncated = String(truncated);
      setStat(entry);
      totals();
      mountViewer(entry);
    } catch (reason) {
      if (disposed || token !== entry.token || (quiet && entry.load === 'loaded')) return;
      drop(entry);
      entry.load = 'error';
      entry.body.innerHTML = `<div class="cv-placeholder cv-error">${icon('alert')}<span>${escape(reason instanceof Error ? reason.message : String(reason || 'Unable to load diff'))}</span><button type="button" class="cv-link" data-cv-action="retry-file">Retry</button></div>`;
    }
  }

  /** Mounts the patch, or swaps in a new viewer once it has rendered so the old one never flashes away. */
  function mountViewer(entry: Entry): void {
    if (entry.load !== 'loaded' || (entry.viewer && entry.shown === entry.raw)) return;
    if (!hasSize()) { parked.add(entry); skipped = true; return; }
    parked.delete(entry);
    const token = entry.token, raw = entry.raw;
    viewerModule ??= import('./diff-viewer');
    viewerModule.then(({ mountDiffViewer }) => {
      if (disposed || token !== entry.token || (entry.viewer && entry.shown === raw)) return;
      // Hidden while the module loaded: mount once the list is shown again.
      if (!hasSize()) { parked.add(entry); skipped = true; return; }
      const slot = document.createElement('div');
      slot.className = 'cv-diff';
      if (entry.viewer && entry.slot) {
        entry.stale.push({ viewer: entry.viewer, slot: entry.slot });
        slot.classList.add('cv-diff-next');
        entry.body.append(slot);
      } else entry.body.replaceChildren(slot);
      const viewer = mountDiffViewer(slot, { patch: entry.patch, path: entry.path, layout: 'unified', truncated: entry.el.dataset.truncated === 'true', scrollRoot: body, shadowCSS: SHADOW_CSS });
      Object.assign(entry, { viewer, slot, shown: raw });
      void viewer.ready.then(() => {
        if (disposed || entry.viewer !== viewer) return;
        for (const old of entry.stale.splice(0)) { old.viewer.dispose(); old.slot.remove(); }
        slot.classList.remove('cv-diff-next');
      });
    }, () => { if (!disposed && token === entry.token) entry.body.innerHTML = `<pre class="cv-raw">${escape(entry.patch)}</pre>`; });
  }

  /** The list got a size: load the eager patches, mount the parked ones, and observe the idle rows again so the
   *  IntersectionObserver reports the ones really in view (it reported them while the box was empty). */
  function reveal(): void {
    if (disposed) return;
    skipped = false;
    for (const entry of [...parked]) { parked.delete(entry); mountViewer(entry); }
    for (const entry of entries.values()) {
      if (entry.load !== 'idle') continue;
      if (order.indexOf(entry.path) < EAGER) { void load(entry); continue; }
      observer.unobserve(entry.el);
      observer.observe(entry.el);
    }
  }

  function refetch(): void {
    lastRefetch = Date.now();
    for (const entry of entries.values()) if (entry.load === 'loaded' || entry.load === 'error') void load(entry, true);
  }
  function scheduleRefetch(): void {
    const wait = lastRefetch + REFETCH_GAP - Date.now();
    if (wait <= 0) { clearTimeout(refetchTimer); refetchTimer = 0; refetch(); }
    else refetchTimer ||= window.setTimeout(() => { refetchTimer = 0; if (!disposed) refetch(); }, wait);
  }

  function message(html: string, cls = ''): void {
    for (const entry of entries.values()) { drop(entry); observer.unobserve(entry.el); }
    entries.clear();
    order = [];
    list.innerHTML = `<div class="cv-state ${cls}">${html}</div>`;
  }

  function render(): void {
    const picked = cmp?.commits.find(c => c.hash === commit);
    scopeLabel.textContent = scope !== 'branch' ? SCOPES[scope] : !base ? 'Branch vs base' : picked ? `${base} · ${picked.short}` : `vs ${base}`;
    const branch = status?.isRepo ? status.branch || 'No commits yet' : '';
    branchLabel.hidden = !branch;
    branchLabel.textContent = branch;
    branchLabel.title = branch && `Branch ${branch}`;
    if (error) message(`${icon('alert')}<span>${escape(error)}</span><button type="button" class="cv-link" data-cv-action="retry">Retry</button>`, 'cv-state-error');
    else if (!status) message('<span>Loading changes…</span>');
    else if (!status.isRepo) message(`${icon('branch')}<span>Not a Git repository</span>`);
    else if (scope === 'branch' && cmpError) message(`${icon('alert')}<span>${escape(cmpError)}</span><button type="button" class="cv-link" data-cv-action="retry-compare">Retry</button>`, 'cv-state-error');
    else if (scope === 'branch' && !cmp) message('<span>Loading comparison…</span>');
    else {
      const wanted = visible();
      if (!wanted.length) message(scope === 'branch' ? `${icon('check')}<span>${commit ? 'This commit changes no files' : `No changes against ${escape(base)}`}</span>` : `${icon('check')}<span>${scope === 'all' ? 'Working tree clean' : scope === 'staged' ? 'No staged changes' : 'No unstaged changes'}</span>`, 'cv-state-clean');
      else sync(wanted);
    }
    totals();
  }

  function sync(wanted: { file: GitFile; staged: boolean; folder: string }[]): void {
    list.querySelector('.cv-state')?.remove();
    const keep = new Set(wanted.map(w => entryKey(w.file.path, w.folder)));
    for (const [key, entry] of entries) {
      if (keep.has(key)) continue;
      drop(entry);
      observer.unobserve(entry.el);
      entry.el.remove();
      entries.delete(key);
    }
    let previous: Element | null = null;
    const fresh: Entry[] = [];
    const place = (el: HTMLElement): void => {
      const next: Element | null = previous ? previous.nextElementSibling : list.firstElementChild;
      if (next !== el) list.insertBefore(el, next);
      previous = el;
    };
    // A multi-folder task interleaves one heading per repository with its own files; a single
    // folder keeps the flat list. Headings are few and static, so they redraw with the groups.
    const sections = multi() && scope !== 'branch' ? groups().map(group => ({ group, rows: wanted.filter(w => w.folder === group.folder) })).filter(section => section.rows.length)
      : [{ group: { label: '', folder: '', branch: '', ahead: 0, behind: 0, files: [] }, rows: wanted }];
    for (const heading of [...list.querySelectorAll('.cv-repo')]) heading.remove();
    for (const { group, rows } of sections) {
      if (multi()) place(repoHeading(group));
      for (const { file, staged, folder } of rows) {
        const key = entryKey(file.path, folder), sig = `${file.index}${file.working}:${staged ? 1 : 0}:${compareKey()}`;
        let entry = entries.get(key);
        if (!entry) {
          const el = element(file.path, folder);
          entry = { path: file.path, folder, staged, sig, code: '', el, body: el.querySelector('.cv-file-body')!, stat: el.querySelector('.cv-stat')!, load: 'idle', token: 0, raw: '', patch: '', adds: 0, dels: 0, stale: [] };
          entries.set(key, entry);
          observer.observe(el);
          fresh.push(entry);
        } else if (entry.sig !== sig) {
          entry.sig = sig;
          entry.staged = staged;
          const wasLoaded = entry.load !== 'idle';
          reset(entry);
          if (wasLoaded) void load(entry);
        }
        const side = staged ? file.index : (file.index === '?' ? '?' : file.working);
        paint(entry, side);
        place(entry.el);
      }
    }
    order = wanted.map(w => entryKey(w.file.path, w.folder));
    const eager = fresh.filter(entry => order.indexOf(keyOf(entry)) < EAGER && entry.load === 'idle');
    if (eager.length && !hasSize()) skipped = true;
    else for (const entry of eager) void load(entry);
    if (fresh.length) scheduleFit();
  }

  function toggle(path: string, folded = !collapsed.has(path)): void {
    if (folded) collapsed.add(path); else collapsed.delete(path);
    const entry = entries.get(path);
    if (!entry) return;
    paint(entry, entry.code);
    // Folding a long file leaves the scroll offset deep in what is now other content: bring the header back.
    // Measure against the list's own scroller, which need not sit at the top of the window.
    if (!folded) return;
    const above = entry.el.getBoundingClientRect().top - body.getBoundingClientRect().top;
    if (above < 0) body.scrollTop += above;
  }

  async function run(task: Promise<void>, failure: string): Promise<void> {
    try { await task; } catch (reason) { (deps.notifyError ?? deps.notify)(errorText(reason, failure)); }
  }

  function openCommit(folder = '', write = false): void {
    commitFolder = folder;
    commitBar.hidden = false;
    totals();
    commitInput.focus();
    resizeMessage();
    if (write) void writeMessage();
  }
  function closeCommit(): void {
    commitBar.hidden = true;
    commitInput.value = '';
    commitFolder = '';
    generated = '';
    resizeMessage();
    totals();
  }
  /** Grows the box with the message, up to a few lines, then it scrolls. */
  function resizeMessage(): void {
    commitInput.style.height = 'auto';
    commitInput.style.height = `${Math.min(commitInput.scrollHeight, 132)}px`;
  }
  async function writeMessage(): Promise<void> {
    if (generating || commitFolder || !stagedFiles(commitFolder).length) return;
    const typed = commitInput.value.trim();
    // Never throw away words the user wrote; a message the agent wrote may be replaced.
    if (typed && typed !== generated) {
      deps.choose(commitAi, 'Replace your message?', [
        { id: 'replace', label: 'Write a new one', icon: 'spark' },
        { id: 'keep', label: 'Keep mine', icon: 'close' },
      ], id => { if (id === 'replace') void askAgent(); });
      return;
    }
    await askAgent();
  }
  async function askAgent(): Promise<void> {
    generating = true;
    commitInput.readOnly = true;
    totals();
    try {
      const message = await deps.generate();
      // The bar may have been closed while the agent worked: a hidden box keeps nothing.
      if (disposed || commitBar.hidden) return;
      generated = message;
      commitInput.value = message;
      resizeMessage();
      commitInput.focus();
      commitInput.setSelectionRange(message.length, message.length);
    } catch (reason) {
      if (!disposed) (deps.notifyError ?? deps.notify)(errorText(reason, 'Could not write a commit message'));
    } finally {
      generating = false;
      commitInput.readOnly = false;
      if (!disposed) totals();
    }
  }
  async function submitCommit(): Promise<void> {
    const text = commitInput.value.trim();
    if (!text || committing || generating || !stagedFiles(commitFolder).length) return;
    committing = true;
    totals();
    try {
      await deps.commit(text, commitFolder || undefined);
      if (!disposed) closeCommit();
    } catch (reason) {
      (deps.notifyError ?? deps.notify)(errorText(reason, 'Commit failed'));
    } finally {
      committing = false;
      if (!disposed) totals();
    }
  }

  function copy(path: string, folder = ''): void {
    const full = folder ? `${folder}/${path}` : path;
    void copyToClipboard(full).then(() => deps.notify('Copied path'), error => (deps.notifyError ?? deps.notify)(`Unable to copy path: ${error instanceof Error ? error.message : String(error)}`));
  }

  function fileMenu(anchor: HTMLElement, path: string, folder: string): void {
    const file = scope === 'branch' ? undefined : filesOf(folder).find(f => f.path === path);
    if (!file && scope !== 'branch') return;
    const items = [
      ...(file && isUnstaged(file) ? [{ id: 'stage', label: 'Stage file', icon: 'plus' }] : []),
      ...(file && isStaged(file) ? [{ id: 'unstage', label: 'Unstage file', icon: 'minimize' }] : []),
      { id: 'open', label: 'Open file', icon: 'file', disabled: scope === 'branch' ? entries.get(path)?.code === 'D' : file!.working === 'D' || (file!.index === 'D' && file!.working === ' ') },
      { id: 'copy', label: 'Copy path', icon: 'copy' },
    ];
    deps.choose(anchor, path, items, id => {
      if (id === 'stage' || id === 'unstage') void run(deps.stage([path], id === 'stage', folder || undefined), id === 'stage' ? 'Unable to stage file' : 'Unable to unstage file');
      else if (id === 'open') deps.openFile(folder ? `${folder}/${path}` : path, folder || undefined);
      else if (id === 'copy') copy(path, folder);
    });
  }

  /** One repository's stage/commit actions; each names its repo, the flow stays the single commit bar. */
  function repoMenu(anchor: HTMLElement, folder: string): void {
    const staged = stagedFiles(folder).map(f => f.path), unstaged = unstagedFiles(folder).map(f => f.path);
    deps.choose(anchor, folder, [
      { id: 'stage-all', label: 'Stage all', icon: 'plus', disabled: !unstaged.length },
      { id: 'unstage-all', label: 'Unstage all', icon: 'minimize', disabled: !staged.length },
      { id: 'commit', label: 'Commit…', icon: 'check' },
    ], id => {
      if (id === 'stage-all' && unstaged.length) void run(deps.stage(unstaged, true, folder || undefined), 'Unable to stage files');
      else if (id === 'unstage-all' && staged.length) void run(deps.stage(staged, false, folder || undefined), 'Unable to unstage files');
      else if (id === 'commit') openCommit(folder);
    });
  }

  /** One menu: the scopes, and with Branch vs base the branches to compare with and the commits. */
  /** The scope menu's items: the scopes, and with Branch vs base the branches to compare with and the commits. */
  function scopeItems(): { id: string; label: string; icon?: string; selected: boolean; heading?: string }[] {
    const names = scope === 'branch' ? (branchList?.branches ?? []).filter(name => name !== branchList?.current) : [];
    const list = scope === 'branch' ? cmp?.commits ?? [] : [];
    const scopes = (Object.keys(SCOPES) as Scope[]).filter(id => id !== 'branch' || deps.compare);
    return [
      ...scopes.map((id, index) => ({ id, label: SCOPES[id], selected: id === scope, ...(index ? {} : { heading: 'Show' }) })),
      ...names.map((name, index) => ({ id: `base:${name}`, label: name, icon: 'branch', selected: name === base, ...(index ? {} : { heading: 'Compare with' }) })),
      ...(scope === 'branch' && cmp ? [
        { id: 'commit:', label: `All commits (${list.length})`, selected: !commit, heading: 'Commits' },
        ...list.map(c => ({ id: `commit:${c.hash}`, label: `${c.short} ${c.subject}`, selected: c.hash === commit })),
      ] : []),
    ];
  }
  /** Set while the scope menu is open: pushes the current items into it. */
  let refreshScopeMenu: (() => void) | undefined;
  function openScopeMenu(target: HTMLElement): void {
    deps.choose(target, 'Show', scopeItems(), id => {
      // Scopes are their plain names; branches and commits are `base:<name>` and `commit:<hash>`.
      const colon = id.indexOf(':'), kind = colon < 0 ? 'scope' : id.slice(0, colon), value = colon < 0 ? id : id.slice(colon + 1);
      if (kind === 'scope') {
        if (value === scope || !(value in SCOPES)) return;
        scope = value as Scope;
        render();
        // The menu stays open; the branches and commits appear in it as they load.
        if (scope === 'branch') void loadCompare();
      } else if (kind === 'base') {
        if (value === base || !(branchList?.branches ?? []).includes(value)) return;
        base = value; commit = ''; cmp = null; cmpError = '';
        render();
        void loadCompare();
      } else if (kind === 'commit') {
        if (value === commit || (value && !cmp?.commits.some(c => c.hash === value))) return;
        commit = value; cmp = null; cmpError = '';
        render();
        void loadCompare();
      }
    }, {
      keepOpen: id => id === 'branch',
      onOpen: menu => { refreshScopeMenu = () => menu.setItems(scopeItems()); },
      onClose: () => { refreshScopeMenu = undefined; },
    });
  }

  function onClick(event: MouseEvent): void {
    const target = (event.target as HTMLElement).closest<HTMLElement>('[data-cv-action]');
    if (!target || !host.contains(target)) return;
    event.stopPropagation();
    const row = target.closest<HTMLElement>('.cv-file');
    const path = row?.dataset.path ?? '';
    const folder = row?.dataset.repo ?? '';
    const key = entryKey(path, folder);
    switch (target.dataset.cvAction) {
      case 'scope': openScopeMenu(target); break;
      case 'retry-compare': void loadCompare(); break;
      case 'fold-all': {
        const fold = ![...entries.keys()].every(p => collapsed.has(p));
        for (const p of entries.keys()) toggle(p, fold);
        totals();
        break;
      }
      case 'menu': {
        // Per-repository stage and commit live in each group's own menu; the top menu stays global.
        const grouped = multi();
        const staged = stagedFiles().map(f => f.path), unstaged = unstagedFiles().map(f => f.path);
        deps.choose(target, 'Changes', [
          ...(!grouped ? [
            { id: 'stage-all', label: 'Stage all', icon: 'plus', disabled: !unstaged.length },
            { id: 'unstage-all', label: 'Unstage all', icon: 'minimize', disabled: !staged.length },
            { id: 'commit', label: 'Commit…', icon: 'check', disabled: !status?.isRepo },
            { id: 'ai-commit', label: 'Commit with AI…', icon: 'spark', disabled: !status?.isRepo || !stagedFiles().length },
          ] : []),
          { id: 'refresh', label: 'Refresh', icon: 'refresh' },
          ...(deps.worktree ? [{ id: 'worktree', label: 'Create isolated worktree…', icon: 'branch' }] : []),
        ], id => {
          if (id === 'stage-all' && unstaged.length) void run(deps.stage(unstaged, true), 'Unable to stage files');
          else if (id === 'unstage-all' && staged.length) void run(deps.stage(staged, false), 'Unable to unstage files');
          else if (id === 'commit') openCommit();
          else if (id === 'ai-commit') openCommit('', true);
          else if (id === 'refresh') deps.refresh();
          else if (id === 'worktree') deps.worktree?.();
        });
        break;
      }
      case 'repo-menu': repoMenu(target, target.dataset.repo ?? ''); break;
      case 'toggle': toggle(key); totals(); break;
      case 'ai': void writeMessage(); break;
      case 'copy': copy(path, folder); break;
      case 'file-menu': fileMenu(target, path, folder); break;
      case 'retry': deps.refresh(); break;
      case 'retry-file': { const entry = entries.get(key); if (entry) { reset(entry); void load(entry); } break; }
    }
  }

  const listeners = new AbortController();
  host.addEventListener('click', onClick, { signal: listeners.signal });
  commitBar.addEventListener('submit', event => { event.preventDefault(); event.stopPropagation(); void submitCommit(); }, { signal: listeners.signal });
  commitInput.addEventListener('input', () => { resizeMessage(); totals(); }, { signal: listeners.signal });
  commitInput.addEventListener('keydown', event => {
    if (isImeKey(event)) return;
    // Enter is a newline (a message may have a body); the shortcut commits.
    if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); closeCommit(); }
    else if (event.key === 'Enter' && (event.metaKey || event.ctrlKey)) { event.preventDefault(); event.stopPropagation(); void submitCommit(); }
  }, { signal: listeners.signal });

  render();
  return {
    update(next, nextError, options) {
      if (disposed) return;
      const changed = next !== status && status !== null;
      const moved = next !== status && scope === 'branch';
      status = next;
      error = nextError;
      render();
      if (moved) void loadCompare();
      if (options?.refetch === true) { clearTimeout(refetchTimer); refetchTimer = 0; refetch(); }
      else if (options?.refetch ?? changed) scheduleRefetch();
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      listeners.abort();
      observer.disconnect();
      resizer.disconnect();
      clearTimeout(refetchTimer);
      clearTimeout(hiddenTimer);
      cancelAnimationFrame(fitFrame);
      for (const entry of entries.values()) drop(entry);
      entries.clear();
      host.replaceChildren();
      host.classList.remove('changes-view');
    },
  };
}
