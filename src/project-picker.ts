import { guardMenuAnchorPress } from './choice-menu';
import { projectTitle } from './project-title';
import type { Project } from './types';
import { escape, icon, isImeKey } from './dom';
import { showPopover, hidePopover } from './popover-motion';

type ProjectPickerOptions = {
  anchor: HTMLElement;
  projects: Project[];
  currentProjectId: string;
  onSelect: (projectId: string) => Promise<void>;
  onNewProject: () => void;
  onClose: () => void;
  onRemove?: (projectId: string) => Promise<boolean>;
  canRemove?: (project: Project) => boolean;
  /** Repoints a project at a folder picked on disk; the picker closes before it runs. */
  onRelocate?: (projectId: string) => Promise<void>;
  canRelocate?: (project: Project) => boolean;
  /** Attaches an extra folder to this workspace; the picker closes before it runs. */
  onAddFolder?: (projectId: string) => Promise<void>;
  canAddFolder?: (project: Project) => boolean;
};

/** A transient project chooser. It owns no application state or global actions. */
export function openProjectPicker(options: ProjectPickerOptions): () => void {
  const { anchor, currentProjectId, onSelect, onNewProject, onClose, onRemove, canRemove, onRelocate, canRelocate, onAddFolder, canAddFolder } = options;
  const projects = options.projects.map(project => ({ ...project }));
  const panel = document.createElement('section');
  panel.className = 'project-menu floating-menu';
  panel.setAttribute('role', 'dialog');
  panel.setAttribute('aria-label', 'Choose project');
  panel.innerHTML = `<div class="project-menu-search">${icon('search')}<input type="search" aria-label="Search projects" placeholder="Search projects…" autocomplete="off" spellcheck="false" maxlength="200"></div><div class="project-menu-list" role="listbox" aria-label="Projects"></div><p class="project-menu-count" role="status" hidden></p><p class="project-menu-empty" role="status" hidden></p><p class="project-menu-error" role="alert" hidden></p><p class="project-menu-pending" role="status" hidden>Opening…</p><div class="project-menu-footer"><button type="button" class="project-menu-open">${icon('plus')}Open project…</button></div>`;
  const search = panel.querySelector<HTMLInputElement>('input')!;
  const list = panel.querySelector<HTMLElement>('.project-menu-list')!;
  const count = panel.querySelector<HTMLElement>('.project-menu-count')!;
  const empty = panel.querySelector<HTMLElement>('.project-menu-empty')!;
  const error = panel.querySelector<HTMLElement>('.project-menu-error')!;
  const pendingStatus = panel.querySelector<HTMLElement>('.project-menu-pending')!;
  const openButton = panel.querySelector<HTMLButtonElement>('.project-menu-open')!;
  const anchorId = anchor.id;
  const originalExpanded = anchor.getAttribute('aria-expanded');
  let activeId = currentProjectId;
  let pending = false;
  let closed = false;
  let positionFrame = 0;
  const press = guardMenuAnchorPress();

  function close(returnFocus = true): void {
    if (closed) return;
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
    hidePopover(panel);
    if (originalExpanded === null) anchor.removeAttribute('aria-expanded');
    else anchor.setAttribute('aria-expanded', originalExpanded);
    if (returnFocus) (anchor.isConnected ? anchor : anchorId ? document.getElementById(anchorId) : null)?.focus({ preventScroll: true });
    onClose();
  }

  function position(): void {
    positionFrame = 0;
    if (closed) return;
    if (!anchor.isConnected) { close(); return; }
    const viewport = window.visualViewport;
    const leftEdge = (viewport?.offsetLeft ?? 0) + 12;
    const topEdge = (viewport?.offsetTop ?? 0) + 12;
    const width = Math.max(0, (viewport?.width ?? innerWidth) - 24);
    const height = Math.max(0, (viewport?.height ?? innerHeight) - 24);
    const rect = anchor.getBoundingClientRect();
    panel.style.width = `${Math.min(360, width)}px`;
    panel.style.maxHeight = `${Math.min(440, height)}px`;
    const desired = panel.offsetHeight;
    const above = Math.max(0, rect.top - topEdge - 8);
    const below = Math.max(0, topEdge + height - rect.bottom - 8);
    const placeBelow = below >= desired || below >= above;
    const available = placeBelow ? below : above;
    // On very short windows use the viewport, retaining access to search/footer.
    panel.style.maxHeight = `${Math.min(440, available >= 160 ? available : height)}px`;
    const panelHeight = panel.offsetHeight;
    const top = placeBelow ? rect.bottom + 8 : rect.top - panelHeight - 8;
    panel.style.left = `${Math.max(leftEdge, Math.min(rect.left, leftEdge + width - panel.offsetWidth))}px`;
    panel.style.top = `${Math.max(topEdge, Math.min(top, topEdge + height - panelHeight))}px`;
    panel.dataset.placement = placeBelow ? 'below' : 'above';
  }

  function schedulePosition(event?: Event): void {
    if (event?.target instanceof Node && panel.contains(event.target)) return;
    if (!closed && !positionFrame) positionFrame = requestAnimationFrame(position);
  }
  function choices(): HTMLButtonElement[] { return [...list.querySelectorAll<HTMLButtonElement>('.project-menu-option:not(:disabled)')]; }
  function setActive(button?: HTMLButtonElement, focus = false): void {
    list.querySelectorAll<HTMLButtonElement>('.project-menu-option').forEach(option => {
      option.classList.toggle('project-menu-active', option === button);
      option.tabIndex = option === button ? 0 : -1;
    });
    activeId = button?.dataset.projectId ?? '';
    if (focus && button) { button.focus({ preventScroll: true }); button.scrollIntoView({ block: 'nearest' }); }
  }
  function renderChoices(): void {
    if (closed) return;
    const query = search.value.trim().toLowerCase();
    const matches = projects.filter(project => `${projectTitle(project)}\n${project.name}\n${project.path}`.toLowerCase().includes(query));
    const visible = matches.slice(0, 100);
    list.innerHTML = visible.map(project => {
      const removable = Boolean(onRemove) && (canRemove ? canRemove(project) : true);
      const relocatable = Boolean(onRelocate) && (canRelocate ? canRelocate(project) : true);
      const expandable = Boolean(onAddFolder) && (canAddFolder ? canAddFolder(project) : true);
      const extraCount = project.additionalFolders?.length ?? 0;
      const pathHint = extraCount ? `${project.path} (+${extraCount} folder${extraCount === 1 ? '' : 's'})` : project.path;
      return `<div class="project-menu-row" role="none"><button type="button" role="option" class="project-menu-option" data-project-id="${escape(project.id)}" aria-label="${escape(projectTitle(project) + ' — ' + pathHint)}" aria-selected="${project.id === currentProjectId}" tabindex="-1" ${pending ? 'disabled' : ''}>${icon('folder')}<span class="project-menu-label"><span class="project-menu-name">${escape(projectTitle(project))}</span><span class="project-menu-path" title="${escape(pathHint)}">${escape(pathHint)}</span></span>${project.id === currentProjectId ? icon('check') : ''}</button>${expandable ? `<button type="button" class="project-menu-add-folder" data-add-folder-project-id="${escape(project.id)}" aria-label="${escape(`Add folder to ${projectTitle(project)} workspace`)}" title="Add Folder to Workspace…" ${pending ? 'disabled' : ''}>${icon('plus')}</button>` : ''}${relocatable ? `<button type="button" class="project-menu-change" data-relocate-project-id="${escape(project.id)}" aria-label="${escape(`Change folder for ${projectTitle(project)}`)}" title="Change folder…" ${pending ? 'disabled' : ''}>${icon('move')}</button>` : ''}${removable ? `<button type="button" class="project-menu-remove" data-remove-project-id="${escape(project.id)}" aria-label="${escape(`Remove ${projectTitle(project)} from list`)}" title="Remove from list" ${pending ? 'disabled' : ''}>${icon('trash')}</button>` : ''}</div>`;
    }).join('');
    empty.hidden = visible.length > 0;
    empty.textContent = projects.length ? 'No matching projects.' : 'No projects yet.';
    count.hidden = matches.length <= visible.length;
    count.textContent = count.hidden ? '' : `Showing ${visible.length} of ${matches.length} projects. Refine your search.`;
    pendingStatus.hidden = !pending;
    openButton.disabled = pending;
    list.setAttribute('aria-busy', String(pending));
    const buttons = choices();
    setActive(buttons.find(button => button.dataset.projectId === activeId) ?? buttons.find(button => button.dataset.projectId === currentProjectId) ?? buttons[0]);
    position();
  }
  async function select(button: HTMLButtonElement): Promise<void> {
    if (pending || closed || button.disabled) return;
    const id = button.dataset.projectId!;
    if (id === currentProjectId) { close(); return; }
    pending = true;
    error.hidden = true;
    renderChoices();
    try { await onSelect(id); close(); }
    catch (reason) {
      if (closed) return;
      pending = false;
      error.textContent = reason instanceof Error ? reason.message : String(reason);
      error.hidden = false;
      activeId = id;
      renderChoices();
      search.focus({ preventScroll: true });
    }
  }
  function onOutside(event: PointerEvent): void {
    const target = event.target as Node | null;
    if (target && anchor.contains(target)) {
      if (!press.start(event)) close(false);
      return;
    }
    press.clear();
    if (target && !panel.contains(target)) close(false);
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

  search.addEventListener('input', () => { activeId = ''; error.hidden = true; renderChoices(); });
  list.addEventListener('click', event => {
    const addFolderButton = (event.target as Element).closest<HTMLButtonElement>('.project-menu-add-folder');
    if (addFolderButton) {
      if (pending || closed || addFolderButton.disabled || !onAddFolder) return;
      const id = addFolderButton.dataset.addFolderProjectId;
      if (!id) return;
      event.preventDefault();
      event.stopPropagation();
      close();
      void onAddFolder(id);
      return;
    }
    const relocateButton = (event.target as Element).closest<HTMLButtonElement>('.project-menu-change');
    if (relocateButton) {
      if (pending || closed || relocateButton.disabled || !onRelocate) return;
      const id = relocateButton.dataset.relocateProjectId;
      if (!id) return;
      event.preventDefault();
      event.stopPropagation();
      close();
      void onRelocate(id);
      return;
    }
    const removeButton = (event.target as Element).closest<HTMLButtonElement>('.project-menu-remove');
    if (removeButton) {
      if (pending || closed || removeButton.disabled || !onRemove) return;
      const id = removeButton.dataset.removeProjectId;
      if (!id) return;
      event.preventDefault();
      event.stopPropagation();
      close();
      void onRemove(id);
      return;
    }
    const button = (event.target as Element).closest<HTMLButtonElement>('.project-menu-option');
    if (button) void select(button);
  });
  openButton.addEventListener('click', () => { if (!pending) { close(); onNewProject(); } });
  panel.addEventListener('keydown', event => {
    if (isImeKey(event)) return;
    const buttons = choices();
    const active = document.activeElement as Element | null;
    const currentButton = active?.matches('.project-menu-option')
      ? active as HTMLButtonElement
      : active?.closest('.project-menu-row')?.querySelector<HTMLButtonElement>('.project-menu-option:not(:disabled)') ?? null;
    const index = currentButton ? buttons.indexOf(currentButton) : -1;
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      if (!buttons.length) return;
      const next = index < 0 ? event.key === 'ArrowDown' ? 0 : buttons.length - 1 : (index + (event.key === 'ArrowDown' ? 1 : -1) + buttons.length) % buttons.length;
      setActive(buttons[next], true);
    } else if ((event.key === 'Home' || event.key === 'End') && document.activeElement !== search) {
      event.preventDefault();
      if (!buttons.length) return;
      setActive(buttons[event.key === 'Home' ? 0 : buttons.length - 1], true);
    } else if (event.key === 'Enter' && document.activeElement === search) {
      event.preventDefault();
      const button = buttons.find(button => button.dataset.projectId === activeId);
      if (button) void select(button);
    }
  });
  panel.addEventListener('focusout', event => {
    // Keep the menu open when a press focuses its trigger (or a focusable ancestor in WebKit) before click toggles it.
    if (press.active) return;
    const next = event.relatedTarget;
    if (next instanceof Node && !panel.contains(next) && !anchor.contains(next)) close(false);
  });

  anchor.setAttribute('aria-expanded', 'true');
  document.body.append(panel);
  renderChoices();
  if (closed) return () => {};
  showPopover(panel, anchor);
  search.focus({ preventScroll: true });
  document.addEventListener('pointerdown', onOutside, true);
  document.addEventListener('focusin', onFocusIn, true);
  document.addEventListener('keydown', onEscape, true);
  window.addEventListener('resize', schedulePosition);
  window.addEventListener('scroll', schedulePosition, true);
  window.visualViewport?.addEventListener('resize', schedulePosition);
  window.visualViewport?.addEventListener('scroll', schedulePosition);
  return () => close();
}
