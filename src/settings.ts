import './settings.css';
import { mountSkillManager } from './skill-manager';
import type { SkillManagerHost } from './skill-manager-model';
import { mountProviderReadiness } from './provider-readiness';
import { escape, icon } from './dom';
import { normalizeProjectDisplayName, projectTitle } from './project-title';
import { infoMark } from './tooltip';
import { providerLogo } from './provider-logos';
import { uiSizeControls } from './ui-size';
import { mountReadingWidthControl, readingWidthControl } from './reading-width';
import { modelLimits } from './model-catalog';
import { SOLID_SURFACES_CHANGE, setSolidSurfacesEnabled, solidSurfacesEnabled } from './solid-surfaces';
import { USER_STYLESHEET_CHANGE, loadUserStylesheet, setUserStylesheetEnabled, userStylesheetEnabled, userStylesheetState, userStylesheetStatusText } from './user-stylesheet';
import { reducedMotionEnabled, setReducedMotionEnabled } from './reduced-motion';
import type { Project, Provider, ProviderId } from './types';
import { mountOverlaySettings } from './overlay-settings';
import { mountVoiceSettings } from './voice-settings';
import { mountSupportDetails } from './support-settings';
import { aboutSettingsHtml, mountAboutSettings } from './about-settings';
import { mountResourceUsage, resourceUsageHtml } from './resource-usage-settings';
import { mountModelRouting } from './model-routing';
import { mountAgentTeams, type AgentTeamsOptions } from './agent-teams';
import { mountCloudSettings, type CloudSettingsHost } from './cloud-settings';
import { mountComputerSettings } from './computer-settings';
import { mountBambooedSettings } from './bambooed-settings';
import { mountSkillsLibrary, type SkillsLibraryHost } from './skills-library';
import { call, subscribe, webMode, nativeDesktop } from './bridge';
import { settleIn, trackSegment } from './motion';
import { mount as mountCapabilities } from './capabilities-panel';
import { mountRemoteSettings } from './remote-settings';
import { mountWebServerSettings, type WebServerHost } from './web-server-settings';
import { mountPandaOsSettings, type PandaOsHost, type PandaOsSettingsView } from './pandaos-settings';
import { mountSchedulesSettings } from './schedules-settings';
import { appUpdates } from './app-updates';
import type { RemoteHost } from './remote-types';
import type { AgentsDockPreferences } from './agents-dock';
import { SECTIONS, type SettingsPage, type SettingsSection } from './settings-sections';
import { mountRecommended } from './recommended-settings';
import { enabled as turnChecksEnabled } from './turn-checks';
import { crashRestartSettingsHtml, mountCrashRestartSettings, type KeepDrafts } from './crash-restart-settings';
import { mountToolHealthPanel } from './tool-health-panel';
import { setStillSkyEnabled, stillSkyEnabled } from './sky-window';
import { prewarmEnabled, prewarmPersistFailed, setPrewarmEnabled } from './prewarm';
import { APPEARANCE_CHANGE_EVENT, setWindowGlass, WINDOW_GLASS_EVENT, windowAppearanceFailed, windowAppearancePending, windowGlassOn } from './appearance';
import { isMac } from './platform';
import { mountNotificationsSettings, notificationsSettingsHtml } from './notifications-settings';

/** Panels that live elsewhere and are embedded here: each mounts into a host and returns its cleanup. */
type Embed = (host: HTMLElement) => Promise<() => void>;

export type { SettingsSection };

interface SettingsOptions {
  providers: Provider[];
  defaultProvider: ProviderId;
  defaultModel: string;
  activityExpanded: boolean;
  compact: boolean;
  wallpapers: boolean;
  theme: 'light' | 'dark';
  preview: boolean;
  /** Runs the checkout's fast check after a clean turn and queues one repair on failure. */
  turnChecks: boolean;
  section?: SettingsSection;
  discover(): Promise<Provider[]>;
  /** True while this harness's version is still being probed: installed with no version, it says "Checking…". */
  versionPending?(id: Provider['id']): boolean;
  /** True until the real harness list has answered: rows are the last launch's, so none is called missing yet. */
  listPending?(): boolean;
  /** Mounts the optional GitHub row; returns its cleanup. */
  github?(host: HTMLElement): () => void;
  /** Projects listed under General; remove() rejects with the native refusal text, rename() changes only the in-app label.
   *  relocate() repoints a project at a folder picked on disk; null when the picker was cancelled. */
  projects?: { list(): Project[]; remove(id: string): Promise<void>; rename?(id: string, name: string): Promise<Project>; relocate?(id: string): Promise<Project | null>; addFolder?(id: string): Promise<Project | null>; removeFolder?(id: string, path: string): Promise<Project>; reorderFolders?(id: string, paths: string[]): Promise<Project> };
  /** Named agent teams and the classic Team setup switch. */
  teams?: Omit<AgentTeamsOptions, 'providers'>;
  /** Settings → Schedules: an optional editor intent, and how a row opens its thread. */
  schedules?: { intent?: { newForSession?: string; editScheduleId?: string }; openThread(sessionId: string): void };
  /** Cloud sandbox connections (Daytona, Cloudflare, AWS). */
  cloud?: CloudSettingsHost;
  /** Skills library and rules registry. */
  skills?: SkillsLibraryHost & Pick<SkillManagerHost, 'activeProject'>;
  /** PandaCode Connect: sign-in, remote control and devices. */
  remote?: RemoteHost;
  /** Settings › Connections › PandaOS: setup wizard, fleet and setup agents. */
  pandaos?: PandaOsHost;
  embed: { colors: Embed; wallpapers: Embed; providerConnections: Embed; localModels: Embed; openCodeModels: Embed; harnessPrivacy: Embed; commitMessage: Embed };
  /** Settings › General › Crash recovery: removes the saved composer drafts. */
  clearDrafts?(): void;
  /** Settings › General › Crash recovery: Keep unsent drafts. */
  keepDrafts?: KeepDrafts;
  /** Leaves Settings for the workspace. */
  close(): void;
}
export interface SettingsView {
  show(section: SettingsSection): void;
  /** Agents rows follow a changed harness list (versions reported later) in place: open rows stay open. */
  providersChanged(providers: Provider[]): void;
  dispose(): void;
}

const sectionOf = (page: SettingsPage) => SECTIONS.find(section => section.pages.some(item => item.id === page))!;

/** Key-based plans that run through Claude Code; they are set up under Providers, not listed as agents. */
/** How long a shortcut into another page waits for the part it points at (a page may draw it late). */
const REVEAL_WAIT_MS = 10_000;
const PLANS = new Set<ProviderId>(['glm', 'mimo', 'alibaba']);

/** A row: title, its control, then the info mark named after it (after the control in Tab order); the help's
 * text stays in the DOM for screen readers. */
export const settingRow = (title: string, control: string, detail = '') =>
  `<div class="setting-row"><div><strong>${title}</strong>${detail ? `<span class="sr-only">${detail}</span>` : ''}</div>${control}${detail ? infoMark(detail, `About ${title}`) : ''}</div>`;
export const switchRow = (id: string, title: string, detail: string, checked: boolean) =>
  settingRow(title, `<input type="checkbox" class="settings-switch" id="${id}" aria-label="${title}" ${checked ? 'checked' : ''}>`, detail);
/** The translucent window is a macOS material; a browser tab has no window to make translucent. The first-launch
 *  default is decided by appearance.rs seed_window_glass_default on macOS and appearance.ts migrateWindowGlass in the
 *  browser preview. */
const WINDOW_GLASS_DETAIL = 'A solid window draws faster. Turn on for the translucent macOS glass window (enabling it from a solid session takes effect after relaunch; Solid surfaces overrides it).';
const WINDOW_GLASS_SOLID_NOTE = 'Overridden by Solid surfaces.';
const WINDOW_GLASS_RELAUNCH_NOTE = 'Takes effect after relaunch.';
const WINDOW_GLASS_UNAVAILABLE_NOTE = 'Window glass is unavailable in this session.';
const WINDOW_GLASS_SYSTEM_SOLID_NOTE = 'Solid while macOS Reduce transparency or Increase contrast is on.';
const REDUCED_TRANSPARENCY_QUERY = '(prefers-reduced-transparency: reduce)';
const INCREASED_CONTRAST_QUERY = '(prefers-contrast: more)';
const systemForcesSolidWindow = (): boolean =>
  window.matchMedia(REDUCED_TRANSPARENCY_QUERY).matches || window.matchMedia(INCREASED_CONTRAST_QUERY).matches;
const windowGlassNoteText = (solid = solidSurfacesEnabled()): string => {
  if (solid) return WINDOW_GLASS_SOLID_NOTE;
  if (windowGlassOn() && document.documentElement.dataset.nativeMaterial === 'solid') {
    if (systemForcesSolidWindow()) return WINDOW_GLASS_SYSTEM_SOLID_NOTE;
    // The native reply decides the material; a note now would flash before it lands.
    if (windowAppearancePending()) return '';
    return windowAppearanceFailed() ? WINDOW_GLASS_UNAVAILABLE_NOTE : WINDOW_GLASS_RELAUNCH_NOTE;
  }
  return '';
};
const windowGlassRow = () => {
  if (!isMac || webMode) return '';
  const solid = solidSurfacesEnabled();
  const note = windowGlassNoteText(solid);
  return `<div class="setting-row"><div><strong>Window glass</strong><small id="window-glass-note"${note ? '' : ' hidden'}>${note}</small><span class="sr-only">${WINDOW_GLASS_DETAIL}</span></div><input type="checkbox" class="settings-switch" id="window-glass" aria-label="Window glass"${note ? ' aria-describedby="window-glass-note"' : ''}${solid ? ' disabled' : ''} ${windowGlassOn() ? 'checked' : ''}>${infoMark(WINDOW_GLASS_DETAIL, 'About Window glass')}</div>`;
};
/** A closed fold; what it holds mounts the first time it opens. */
const fold = (title: string, body: string) => `<details class="settings-fold"><summary><h3>${title}</h3>${icon('chevron')}</summary>${body}</details>`;

function mountAgentsDockSettings(host: HTMLElement): () => void {
  let disposed = false;
  let preferences: AgentsDockPreferences = { enabled: false, keepOnScreen: true, pinned: false };
  let error = '';
  let unsubscribe: (() => void) | undefined;
  // Disabling a focused switch while saving blurs it, so the change handler remembers it.
  let refocus = '';
  // The rows last drawn: a preferences load that changes nothing keeps them, so they are never
  // swapped out from under a reader (or a test measuring them) right after the tab opens.
  let drawn = '';
  const draw = () => {
    if (disposed) return;
    const active = document.activeElement;
    const focused = refocus || (active instanceof HTMLElement && host.contains(active) ? active.id : '');
    refocus = '';
    const markup = `<div class="settings-group">${switchRow('agents-dock-enabled', 'Running agents widget', 'Show every running agent from a button at the top right of the window. Turning this off also closes the pinned window.', preferences.enabled)}${preferences.enabled ? switchRow('agents-dock-keep-on-screen', 'Keep pinned widget on screen', 'Keep the floating widget inside the current display when it expands.', preferences.keepOnScreen) : ''}${error ? `<small class="settings-embed-error" role="alert">${escape(error)}</small>` : ''}</div>`;
    if (markup === drawn) return;
    drawn = markup;
    host.innerHTML = markup;
    if (focused) host.querySelector<HTMLElement>(`#${focused}`)?.focus({ preventScroll: true });
  };
  const change = async (event: Event) => {
    const target = event.target instanceof HTMLInputElement ? event.target : null;
    if (!target || !['agents-dock-enabled', 'agents-dock-keep-on-screen'].includes(target.id)) return;
    const next = {
      enabled: target.id === 'agents-dock-enabled' ? target.checked : preferences.enabled,
      keepOnScreen: target.id === 'agents-dock-keep-on-screen' ? target.checked : preferences.keepOnScreen,
    };
    refocus = target.id;
    // The switches are disabled in place while saving, so the next draw must replace them.
    drawn = '';
    host.querySelectorAll<HTMLInputElement>('.settings-switch').forEach(input => { input.disabled = true; });
    try {
      preferences = { ...preferences, ...await call<AgentsDockPreferences>('agents_dock_save_preferences', next) };
      error = '';
    } catch (failure) {
      error = failure instanceof Error ? failure.message : String(failure);
    }
    draw();
  };
  host.addEventListener('change', change);
  void call<AgentsDockPreferences>('agents_dock_preferences').then(value => {
    if (!disposed) { preferences = { ...preferences, ...value }; draw(); }
  }).catch(() => undefined);
  const subscribeDockEvent = subscribe as unknown as <T>(name: string, callback: (event: T) => void) => Promise<() => void>;
  void subscribeDockEvent<Partial<AgentsDockPreferences>>('agents-dock-preferences-changed', value => {
    if (!disposed) { preferences = { ...preferences, ...value }; draw(); }
  }).then(cleanup => { if (disposed) cleanup(); else unsubscribe = cleanup; }).catch(() => undefined);
  draw();
  return () => {
    disposed = true;
    unsubscribe?.();
    host.removeEventListener('change', change);
    host.replaceChildren();
  };
}

function sectionHtml(id: SettingsPage, options: SettingsOptions): string {
  const defaultName = options.providers.find(provider => provider.id === options.defaultProvider)?.name ?? options.defaultProvider;
  const defaultModel = options.providers.find(provider => provider.id === options.defaultProvider)?.models.find(model => model.id === options.defaultModel);
  const defaultLimits = defaultModel ? modelLimits(defaultModel) : '';
  switch (id) {
    case 'recommended': return '<div id="recommended-settings"></div>';
    case 'voice': return '<div id="voice-settings"></div>';
    case 'general': return `<div class="settings-group">${uiSizeControls()}${switchRow('compact-mode', 'Compact conversation', '', options.compact)}${switchRow('expand-tool-activity', 'Expand tool activity', '', options.activityExpanded)}</div>
      <h3 class="settings-heading">Quick launcher</h3><div id="launcher-settings"></div><h3 class="settings-heading">Running agents widget</h3><div id="agents-dock-settings"></div><h3 class="settings-heading">Crash recovery</h3>${crashRestartSettingsHtml()}${options.projects ? '<h3 class="settings-heading">Projects</h3><div id="projects-settings" class="settings-group"></div>' : ''}`;
    case 'notifications': return notificationsSettingsHtml();
    case 'appearance': return `<div class="settings-group">
        ${settingRow('Theme', `<button type="button" class="secondary-button" data-action="toggle-theme">${icon(options.theme === 'dark' ? 'sun' : 'moon')}Use ${options.theme === 'dark' ? 'light' : 'dark'}</button>`, 'Imported VS Code themes keep their own.')}
        ${switchRow('solid-surfaces', 'Solid surfaces', 'Hide the live sky and wallpapers and use opaque menus and panels. Faster on slower computers and basic graphics.', solidSurfacesEnabled())}
        ${switchRow('reduce-motion', 'Reduce animations', 'Stop the interface’s animations and transitions. Your system Reduce Motion setting applies on its own either way.', reducedMotionEnabled())}
        ${switchRow('daily-wallpapers', 'Wallpapers', 'Off, the thread shows a live sky that follows the time of day.', options.wallpapers)}
        ${switchRow('still-sky', 'Still sky', 'Keep the live sky as a still frame without animating clouds or pointer motion.', stillSkyEnabled())}
        ${windowGlassRow()}
        ${switchRow('user-stylesheet', 'Custom stylesheet', 'Load user.css from your app data folder after the app’s own styles. CSS only: no scripts and no network requests.', userStylesheetEnabled())}
        ${settingRow('Stylesheet file', `<button type="button" class="secondary-button" data-action="reload-user-stylesheet">${icon('refresh')}Reload</button>`, 'Changes apply when you reload. Turning the switch off removes the rules at once.')}
        <p class="settings-preview-note" id="user-stylesheet-status" role="status" aria-live="polite"></p>
        ${settingRow('Reading width', readingWidthControl(), 'Comfortable keeps thread lines near 100 characters. Wide fits more code and tables, at longer lines.')}
      </div>
      <h3 class="settings-heading">Colors</h3><div class="settings-embed settings-colors" data-embed="colors"></div>
      <div class="settings-wallpapers" ${options.wallpapers ? '' : 'hidden'}><h3 class="settings-heading">Wallpapers</h3><div class="settings-embed" data-embed="wallpapers"></div></div>`;
    case 'agents': return `<div class="settings-group">
        <div class="setting-row settings-default-row"><div><strong>Default agent</strong></div><button type="button" id="default-provider" class="settings-select" data-action="default-provider" aria-label="Default agent for new tasks" aria-haspopup="dialog" aria-expanded="false">${providerLogo(options.defaultProvider)}<span>${escape(defaultName)}</span>${icon('down')}</button></div>
        <div class="setting-row settings-default-row"><div><strong>Default model</strong>${defaultLimits ? `<small>${escape(defaultLimits)}</small>` : ''}</div><button type="button" id="default-model" class="settings-select" data-action="default-model" aria-label="Default model for new tasks" aria-haspopup="dialog" aria-expanded="false"><span>${escape(options.defaultModel)}</span>${icon('down')}</button></div>
        <div class="setting-row"><div><strong>Agent updates</strong></div><button type="button" class="secondary-button" data-action="agent-updates" aria-haspopup="dialog">Check updates</button></div>
        ${switchRow('turn-checks', 'Project checks after turns', 'When a turn ends, runs the project’s own test or check command with your environment (your shell, PATH and credentials); a failure queues one fix.', options.turnChecks)}
        ${nativeDesktop ? switchRow('prewarm-claude', 'Warm up Claude ahead of time', 'Starts Claude Code and your configured MCP servers in the background before you send, so replies begin sooner. Off, they start when you send.', prewarmEnabled()) +
          `<small id="prewarm-claude-warning" class="settings-embed-error" role="alert"${prewarmPersistFailed() ? '' : ' hidden'}>Your Claude warm-up choice applies for this session but couldn’t be saved to storage.</small>` : ''}
      </div>
      <div class="settings-heading settings-agents-heading"><h3>Installed agents</h3><button type="button" class="settings-refresh" aria-label="Refresh agents" title="Refresh agents">${icon('refresh')}</button></div>
      <div class="settings-provider-status" role="status" hidden></div>
      <div class="provider-diagnostics settings-group"></div>
      ${options.preview ? '<p class="settings-preview-note">Browser preview · sample agent availability.</p>' : ''}
      ${fold('Advanced', '<h3 class="settings-heading">Privacy</h3><div class="settings-embed" data-embed="harnessPrivacy"></div><h3 class="settings-heading">OpenCode models</h3><div class="settings-embed" data-embed="openCodeModels"></div>')}`;
    case 'local-models': return '<div class="settings-embed" data-embed="localModels"></div>';
    case 'providers': return '<div id="bambooed-settings"></div><div class="settings-embed" data-embed="providerConnections"></div>';
    case 'teams': return '<div id="agent-teams-settings"></div>';
    case 'routing': return '<div id="model-routing-settings"></div>';
    case 'tools': return `<div class="settings-group">
        <div class="setting-row"><div><strong>Tools & integrations</strong></div><button type="button" class="secondary-button" data-action="agent-integrations">Manage</button></div>
        ${settingRow('Jev', '<button type="button" class="secondary-button" data-action="jev-settings">Set up Jev</button>', 'Optional add-on for browser tests and decision assistance. Your agents work without it.')}
      </div>
      ${fold('Capabilities and cache', '<div id="capabilities-settings"></div>')}`;
    case 'tool-health': return '<div id="tool-health-settings"></div>';
    case 'schedules': return '<div id="schedules-settings"></div>';
    case 'skills': return '<div id="skill-manager"></div>';
    case 'rules': return '<div id="skills-library"></div>';
    case 'computer': return '<div id="computer-settings"></div>';
    case 'cloud': return '<div id="cloud-settings"></div>';
    case 'remote': return '<div id="remote-settings"></div><h3 class="settings-heading">Web access</h3><div id="web-server-settings"></div><p class="web-server-notice" role="status" aria-live="polite"></p><p class="web-server-notice web-server-notice-error" role="alert"></p>';
    case 'github': return '<div id="github-settings"></div>';
    case 'pandaos': return '<div id="pandaos-settings"></div>';
    case 'commits': return '<div class="settings-embed" data-embed="commitMessage"></div>';
    case 'about': return `${aboutSettingsHtml()}${resourceUsageHtml()}
      <div class="settings-group settings-support"><div class="setting-row"><div><strong>Help & support</strong></div><button type="button" class="secondary-button" data-action="support">Open issues${icon('forward')}</button></div><details class="support-details"><summary>App details for support${icon('chevron')}</summary><p>Only the app version, platform, and architecture. Nothing is sent automatically.</p><textarea aria-label="App details for support" rows="3" readonly spellcheck="false"></textarea><div class="support-details-actions"><button type="button" class="secondary-button support-copy" disabled>${icon('copy')}Copy app details</button><button type="button" class="secondary-button support-retry" hidden>Try again</button></div><p role="status" aria-live="polite"></p></details></div>`;
  }
}

/** Settings as a full page: groups on the left, the chosen group's settings on the right. */
export function mountSettings(host: HTMLElement, options: SettingsOptions): SettingsView {
  host.classList.add('settings-page-root');
  host.innerHTML = `<nav class="settings-nav" aria-label="Settings sections">
      <div class="settings-nav-head" data-tauri-drag-region><button type="button" class="settings-back" data-settings-close aria-label="Back to the workspace" title="Back (Esc)">${icon('back')}<span>Back</span></button></div>
      <h1 class="settings-nav-title" data-tauri-drag-region>Settings</h1>
      <div class="settings-nav-list" role="tablist" aria-orientation="vertical" aria-label="Settings">${SECTIONS.map(section => `<button type="button" role="tab" id="settings-tab-${section.id}" data-section="${section.id}" title="${section.label}" aria-controls="settings-panel-${section.id}" aria-selected="false" tabindex="-1">${icon(section.icon)}<span>${section.label}</span></button>`).join('')}</div>
    </nav>
    <div class="settings-content">${SECTIONS.filter(section => section.pages.length > 1).map(section => `<div class="settings-subnav" data-section-pages="${section.id}" data-tauri-drag-region hidden><div class="ds-seg" role="tablist" aria-label="${section.label}">${section.pages.map(page => `<button type="button" role="tab" id="settings-subtab-${page.id}" data-section="${page.id}" aria-controls="settings-panel-${page.id}" aria-selected="false" tabindex="-1">${page.label}</button>`).join('')}</div></div>`).join('')}${SECTIONS.flatMap(section => section.pages.map(page => {
      const paged = section.pages.length > 1;
      return `<section class="settings-panel${paged ? ' settings-panel-paged' : ''}" id="settings-panel-${page.id}" role="tabpanel" aria-labelledby="${paged ? `settings-subtab-${page.id}` : `settings-tab-${section.id}`}" hidden><header class="settings-panel-head" data-tauri-drag-region><h2${paged ? ' class="sr-only"' : ''}>${page.label}</h2></header><div class="settings-panel-body">${sectionHtml(page.id, options)}</div></section>`;
    })).join('')}</div>`;
  const tabs = [...host.querySelectorAll<HTMLButtonElement>('.settings-nav-list>[role="tab"]')];
  const subnavs = [...host.querySelectorAll<HTMLElement>('.settings-subnav')];
  const pageTabs = subnavs.flatMap(subnav => [...subnav.querySelectorAll<HTMLButtonElement>('[role="tab"]')]);
  const panels = new Map(SECTIONS.flatMap(section => section.pages).map(page => [page.id, host.querySelector<HTMLElement>(`#settings-panel-${page.id}`)!]));
  const cleanups: (() => void)[] = [];
  const mounted = new Set<SettingsPage>();
  let disposed = false;

  const list = host.querySelector<HTMLElement>('.provider-diagnostics')!;
  const refreshButton = host.querySelector<HTMLButtonElement>('.settings-refresh')!;
  const status = host.querySelector<HTMLElement>('.settings-provider-status')!;
  let pending = false, discovered = false;
  const readinessCleanup: (() => void)[] = [];
  const live = () => !disposed && host.isConnected && !host.hidden;

  let providersNow = options.providers;
  function updateProviders(all: Provider[]): void {
    providersNow = all;
    const providers = all.filter(provider => !PLANS.has(provider.id));
    const rows = new Map(Array.from(list.querySelectorAll<HTMLDetailsElement>('details')).map(row => [row.dataset.provider!, row]));
    for (const [index, provider] of providers.entries()) {
      let row = rows.get(provider.id);
      if (!row) {
        row = document.createElement('details');
        row.className = 'provider-diagnostic'; row.dataset.provider = provider.id;
        row.innerHTML = `<summary aria-label="${escape(provider.name)} details"><span class="provider-avatar ${provider.id}">${providerLogo(provider.id)}</span><strong></strong><span class="provider-availability"><span class="status-dot"></span><span class="settings-installed"></span></span>${icon('chevron')}</summary><div class="settings-provider-details"><span>Version</span><span class="settings-provider-version"></span><span>Location</span><code></code></div>`;
      }
      if (provider.id === 'antigravity' && !row.querySelector('.provider-readiness')) {
        const check = document.createElement('div');
        row.append(check); readinessCleanup.push(mountProviderReadiness(check));
      }
      row.querySelector('strong')!.textContent = provider.name;
      row.querySelector('summary')!.setAttribute('aria-label', `${provider.name} details, ${provider.installed ? 'Installed' : 'Not installed'}`);
      row.querySelector('.provider-availability')!.classList.toggle('available', provider.installed);
      // `providers.rs` reports "ACP" only for the standalone server binary; an `agy` CLI that
      // answers no version reports "", so it reads as any other installed agent.
      const antigravityAcpOnly = provider.id === 'antigravity' && provider.version.trim() === 'ACP';
      row.querySelector('.settings-installed')!.textContent = provider.installed ? (antigravityAcpOnly ? 'ACP installed' : 'Installed') : 'Not installed';
      // The last launch's installed harness, before the real list answers: pending, never "Install the agent".
      const listing = provider.installed && !provider.path && Boolean(options.listPending?.());
      const version = row.querySelector('.settings-provider-version')!;
      const versionText = provider.version || (provider.installed && (listing || options.versionPending?.(provider.id)) ? 'Checking…' : 'Not reported');
      if (version.textContent !== versionText) version.textContent = versionText;
      const location = row.querySelector('code')!, locationText = provider.id === 'local' ? 'Settings → Local Models' : provider.path || (listing ? 'Checking…' : 'Install the agent, then refresh.');
      if (location.textContent !== locationText) location.textContent = locationText;
      if (list.children[index] !== row) list.insertBefore(row, list.children[index] ?? null);
      rows.delete(provider.id);
    }
    rows.forEach(row => row.remove());
  }
  async function refresh(): Promise<void> {
    if (!live() || pending) return;
    pending = true; refreshButton.disabled = true;
    status.hidden = false; status.textContent = 'Checking agents…';
    try {
      const providers = await options.discover();
      if (!live()) return;
      updateProviders(providers);
      mountRouting();
      discovered = true;
      status.textContent = ''; status.hidden = true;
    } catch {
      if (!live()) return;
      status.textContent = 'Couldn’t check agents. Try refreshing again.';
    } finally { pending = false; if (live()) refreshButton.disabled = false; }
  }

  /** Projects: each row can take an in-app display name, or be removed after an inline confirmation; the folder stays on disk. */
  function mountProjects(slot: HTMLElement, projects: NonNullable<SettingsOptions['projects']>): () => void {
    let confirming = '', editing = '', error = '', renameError = '', folderError: { id: string; message: string } | null = null;
    const draw = () => {
      const rows = projects.list();
      slot.innerHTML = rows.length ? rows.map(project => {
        if (confirming === project.id) return `<div class="setting-row project-row" data-project="${escape(project.id)}"><div><strong>Remove ${escape(projectTitle(project))}?</strong><small>Its tasks are removed from PandaCode. The folder stays on disk.</small>${error ? `<small class="settings-embed-error" role="alert">${escape(error)}</small>` : ''}</div><div class="project-row-actions"><button type="button" class="secondary-button" data-project-cancel>Cancel</button><button type="button" class="secondary-button" data-project-confirm>Remove project</button></div></div>`;
        if (editing === project.id) return `<div class="setting-row project-row" data-project="${escape(project.id)}"><div><strong>Display name for ${escape(projectTitle(project))}</strong><small>The folder stays ${escape(project.name)}; only this label changes.</small>${renameError ? `<small class="settings-embed-error" role="alert">${escape(renameError)}</small>` : ''}</div><div class="project-row-actions"><input type="text" name="displayName" aria-label="Display name" placeholder="${escape(project.name)}" value="${escape(project.displayName ?? '')}" spellcheck="false"><button type="button" class="primary-button" data-project-rename-save>Save</button><button type="button" class="secondary-button" data-project-cancel>Cancel</button>${project.displayName ? '<button type="button" class="secondary-button" data-project-use-folder>Use folder name</button>' : ''}</div></div>`;
        const rowError = folderError?.id === project.id ? folderError.message : '';
        const extras = project.additionalFolders ?? [];
        const extrasHtml = extras.length ? `<div class="project-extra-folders">${extras.map((extra, index) => `<div class="project-extra-folder" data-extra-path="${escape(extra.path)}"><small class="project-path" title="${escape(extra.path)}">${escape(extra.alias ? `${extra.alias}: ` : '')}${escape(extra.path)}</small><span class="project-extra-actions">${projects.reorderFolders && extras.length > 1 ? `<button type="button" class="secondary-button" data-folder-move="-1" data-folder-index="${index}" aria-label="Move folder up"${index === 0 ? ' disabled' : ''}>↑</button><button type="button" class="secondary-button" data-folder-move="1" data-folder-index="${index}" aria-label="Move folder down"${index === extras.length - 1 ? ' disabled' : ''}>↓</button>` : ''}${projects.removeFolder ? `<button type="button" class="secondary-button" data-folder-remove="${escape(extra.path)}" aria-label="Remove folder from workspace">Remove</button>` : ''}</span></div>`).join('')}</div>` : '';
        return `<div class="setting-row project-row" data-project="${escape(project.id)}"><div><strong>${escape(projectTitle(project))}</strong><small class="project-path">${escape(project.path)}</small>${extrasHtml}${rowError ? `<small class="settings-embed-error" role="alert">${escape(rowError)}</small>` : ''}</div><div class="project-row-actions">${projects.addFolder ? `<button type="button" class="secondary-button" data-project-add-folder aria-label="Add folder to ${escape(projectTitle(project))} workspace">Add folder…</button>` : ''}${projects.rename ? `<button type="button" class="secondary-button" data-project-rename aria-label="Rename ${escape(projectTitle(project))}">Rename</button>` : ''}${projects.relocate ? `<button type="button" class="secondary-button" data-project-change-folder aria-label="Change folder for ${escape(projectTitle(project))}">Change folder…</button>` : ''}<button type="button" class="secondary-button" data-project-remove aria-label="Remove ${escape(projectTitle(project))}">Remove</button></div></div>`;
      }).join('') : '<div class="setting-row"><div><small>No projects yet.</small></div></div>';
    };
    const onClick = async (event: MouseEvent) => {
      const target = event.target instanceof Element ? event.target : null;
      const row = target?.closest<HTMLElement>('[data-project]');
      const id = row?.dataset.project;
      if (!target || !id) return;
      if (target.closest('[data-project-remove]')) { confirming = id; editing = ''; error = ''; renameError = ''; folderError = null; draw(); }
      else if (target.closest('[data-project-rename]')) {
        editing = id; confirming = ''; error = ''; renameError = ''; folderError = null; draw();
        Array.from(slot.querySelectorAll<HTMLElement>('[data-project]')).find(r => r.dataset.project === id)?.querySelector<HTMLInputElement>('input[name="displayName"]')?.focus();
      }
      else if (target.closest('[data-project-cancel]')) { confirming = ''; editing = ''; error = ''; renameError = ''; folderError = null; draw(); }
      else if (target.closest('[data-project-confirm]')) {
        const button = target.closest<HTMLButtonElement>('button')!;
        button.disabled = true;
        try { await projects.remove(id); confirming = ''; error = ''; }
        catch (failure) { error = failure instanceof Error ? failure.message : String(failure); }
        if (live()) draw();
      } else if (target.closest('[data-project-add-folder]')) {
        if (!projects.addFolder) return;
        const button = target.closest<HTMLButtonElement>('button')!;
        button.disabled = true; folderError = null;
        try { await projects.addFolder(id); }
        catch (failure) { folderError = { id, message: failure instanceof Error ? failure.message : String(failure) }; }
        if (live()) draw();
      } else if (target.closest('[data-folder-remove]')) {
        if (!projects.removeFolder) return;
        const btn = target.closest<HTMLButtonElement>('[data-folder-remove]')!;
        btn.disabled = true; folderError = null;
        try { await projects.removeFolder(id, btn.dataset.folderRemove!); }
        catch (failure) { folderError = { id, message: failure instanceof Error ? failure.message : String(failure) }; }
        if (live()) draw();
      } else if (target.closest('[data-folder-move]')) {
        if (!projects.reorderFolders) return;
        const btn = target.closest<HTMLButtonElement>('[data-folder-move]')!;
        const current = projects.list().find(p => p.id === id);
        if (!current?.additionalFolders?.length) return;
        const paths = current.additionalFolders.map(f => f.path);
        const idx = Number(btn.dataset.folderIndex);
        const next = idx + Number(btn.dataset.folderMove);
        if (next < 0 || next >= paths.length) return;
        [paths[idx], paths[next]] = [paths[next], paths[idx]];
        btn.disabled = true; folderError = null;
        try { await projects.reorderFolders(id, paths); }
        catch (failure) { folderError = { id, message: failure instanceof Error ? failure.message : String(failure) }; }
        if (live()) draw();
      } else if (target.closest('[data-project-change-folder]')) {
        if (!projects.relocate) return;
        const button = target.closest<HTMLButtonElement>('button')!;
        button.disabled = true; folderError = null;
        try { await projects.relocate(id); }
        catch (failure) { folderError = { id, message: failure instanceof Error ? failure.message : String(failure) }; }
        if (live()) draw();
      } else if (target.closest('[data-project-rename-save]') || target.closest('[data-project-use-folder]')) {
        if (!projects.rename) return;
        const clear = Boolean(target.closest('[data-project-use-folder]'));
        const button = target.closest<HTMLButtonElement>('button')!;
        let name = '';
        try {
          if (!clear) name = normalizeProjectDisplayName(row?.querySelector<HTMLInputElement>('input[name="displayName"]')?.value ?? '') ?? '';
          button.disabled = true;
          await projects.rename(id, name);
          editing = ''; renameError = '';
        } catch (failure) { renameError = failure instanceof Error ? failure.message : String(failure); }
        if (live()) draw();
      }
    };
    slot.addEventListener('click', onClick); draw();
    return () => slot.removeEventListener('click', onClick);
  }

  /** Each answer is local, and one that fails leaves its row without a status. */
  const askRecommended = async () => {
    const read = <T>(command: string, pick: (value: T) => boolean | undefined): Promise<boolean | null> => call<T>(command).then(value => pick(value) ?? null, () => null);
    const [telemetryOff, routingOn, connectSignedIn] = await Promise.all([
      read<{ off: boolean }>('harness_privacy', value => value.off),
      read<{ enabled: boolean }>('model_routing_status', value => value.enabled),
      read<{ signedIn: boolean }>('remote_status', value => value.signedIn),
    ]);
    return { telemetryOff, routingOn, connectSignedIn };
  };
  const knownRecommended = () => {
    const updates = appUpdates();
    return {
      agentInstalled: providersNow.some(provider => provider.installed && !PLANS.has(provider.id)),
      updateMode: updates?.supported ? updates.mode : null,
      telemetryOff: null, routingOn: null, connectSignedIn: null,
      turnChecks: turnChecksEnabled(),
    };
  };
  let recommended: ReturnType<typeof mountRecommended> | undefined;
  let routing: ReturnType<typeof mountModelRouting> | undefined;
  let pandaos: PandaOsSettingsView | undefined;
  let teamsCleanup: (() => void) | undefined;
  let teamsKey = '';
  const providerRosterKey = (all: Provider[]) => options.listPending?.()
    ? 'pending'
    : `ready:${all.map(p => `${p.id}:${p.installed ? 1 : 0}:${p.name}`).join('\n')}`;

  function mountRouting(): void {
    if (!options.teams || !mounted.has('routing')) return;
    const slot = panels.get('routing')!.querySelector<HTMLElement>('#model-routing-settings')!;
    if (options.listPending?.()) {
      if (!routing) slot.innerHTML = '<p class="dialog-loading">Loading…</p>';
      return;
    }
    if (routing) routing.refresh(providersNow);
    else routing = mountModelRouting(slot, { ...options.teams, providers: providersNow });
  }

  function mountTeams(): void {
    if (!options.teams || !mounted.has('teams')) return;
    const slot = panels.get('teams')!.querySelector<HTMLElement>('#agent-teams-settings')!;
    const key = providerRosterKey(providersNow);
    if (key === 'pending') {
      if (!teamsCleanup) slot.innerHTML = '<p class="dialog-loading">Loading…</p>';
      return;
    }
    if (teamsCleanup && teamsKey === key) return;
    // Keep an open team edit form intact until the editor closes or the tab is revisited.
    if (teamsCleanup && slot.querySelector('.agent-team-editor:not([hidden])')) return;
    teamsCleanup?.();
    teamsCleanup = mountAgentTeams(slot, { ...options.teams, providers: providersNow });
    teamsKey = key;
  }

  /** A group's live parts mount the first time it opens, and stay mounted while Settings is open. */
  function mountSection(id: SettingsPage): void {
    if (mounted.has(id)) return;
    mounted.add(id);
    const panel = panels.get(id)!;
    if (id === 'recommended') {
      recommended = mountRecommended(panel.querySelector<HTMLElement>('#recommended-settings')!, knownRecommended, askRecommended);
      cleanups.push(() => recommended?.dispose());
    }
    // In a browser tab the microphone would be this device's, not the PandaCode machine's: say so instead of failing voice_* calls.
    if (id === 'voice' && webMode) panel.querySelector<HTMLElement>('#voice-settings')!.innerHTML = '<div class="settings-group"><div class="setting-row"><div><strong>Voice input</strong><small>Voice dictation uses the microphone on the PandaCode machine and is only available in the desktop app.</small></div></div></div>';
    else if (id === 'voice') cleanups.push(mountVoiceSettings(panel.querySelector<HTMLElement>('#voice-settings')!));
    if (id === 'tool-health') cleanups.push(mountToolHealthPanel(panel.querySelector<HTMLElement>('#tool-health-settings')!));
    if (id === 'appearance') {
      const stillSky = panel.querySelector<HTMLInputElement>('#still-sky')!;
      const row = stillSky.closest<HTMLElement>('.setting-row')!;
      const wallpapers = panel.querySelector<HTMLElement>('.settings-wallpapers')!;
      const syncVisibility = () => { row.hidden = !wallpapers.hidden; };
      const observer = new MutationObserver(syncVisibility);
      observer.observe(wallpapers, { attributes: true, attributeFilter: ['hidden'] });
      syncVisibility();
      cleanups.push(() => observer.disconnect());
      stillSky.addEventListener('change', () => setStillSkyEnabled(stillSky.checked));
      // Saved, then re-sent via appearance.ts (enabling glass from a solid launch stays solid until relaunch).
      const windowGlass = panel.querySelector<HTMLInputElement>('#window-glass');
      const windowGlassNote = panel.querySelector<HTMLElement>('#window-glass-note');
      windowGlass?.addEventListener('change', () => setWindowGlass(windowGlass.checked));
      const solidSurfaces = panel.querySelector<HTMLInputElement>('#solid-surfaces')!;
      solidSurfaces.addEventListener('change', () => setSolidSurfacesEnabled(solidSurfaces.checked));
      const reduceMotion = panel.querySelector<HTMLInputElement>('#reduce-motion')!;
      reduceMotion.addEventListener('change', () => setReducedMotionEnabled(reduceMotion.checked));
      // The app menu's Solid Surfaces checkbox, Window glass toggles, and native material updates keep this row in sync.
      const syncWindowGlass = () => {
        const solid = solidSurfacesEnabled();
        const note = windowGlassNoteText(solid);
        solidSurfaces.checked = solid;
        if (windowGlass) {
          windowGlass.disabled = solid;
          windowGlass.checked = windowGlassOn();
          if (note) windowGlass.setAttribute('aria-describedby', 'window-glass-note');
          else windowGlass.removeAttribute('aria-describedby');
        }
        if (windowGlassNote) {
          windowGlassNote.hidden = !note;
          windowGlassNote.textContent = note;
        }
      };
      const reducedTransparency = window.matchMedia(REDUCED_TRANSPARENCY_QUERY);
      const increasedContrast = window.matchMedia(INCREASED_CONTRAST_QUERY);
      syncWindowGlass();
      window.addEventListener(SOLID_SURFACES_CHANGE, syncWindowGlass);
      window.addEventListener(WINDOW_GLASS_EVENT, syncWindowGlass);
      window.addEventListener(APPEARANCE_CHANGE_EVENT, syncWindowGlass);
      reducedTransparency.addEventListener('change', syncWindowGlass);
      increasedContrast.addEventListener('change', syncWindowGlass);
      const materialObserver = new MutationObserver(syncWindowGlass);
      materialObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['data-native-material'] });
      cleanups.push(() => {
        window.removeEventListener(SOLID_SURFACES_CHANGE, syncWindowGlass);
        window.removeEventListener(WINDOW_GLASS_EVENT, syncWindowGlass);
        window.removeEventListener(APPEARANCE_CHANGE_EVENT, syncWindowGlass);
        reducedTransparency.removeEventListener('change', syncWindowGlass);
        increasedContrast.removeEventListener('change', syncWindowGlass);
        materialObserver.disconnect();
      });
      const userStylesheet = panel.querySelector<HTMLInputElement>('#user-stylesheet')!;
      const userStylesheetStatus = panel.querySelector<HTMLElement>('#user-stylesheet-status')!;
      const describeUserStylesheet = () => { userStylesheetStatus.textContent = userStylesheetStatusText(userStylesheetState()); };
      userStylesheet.addEventListener('change', () => { setUserStylesheetEnabled(userStylesheet.checked); describeUserStylesheet(); });
      const reloadUserStylesheet = panel.querySelector<HTMLButtonElement>('[data-action="reload-user-stylesheet"]')!;
      reloadUserStylesheet.addEventListener('click', () => { void loadUserStylesheet().then(describeUserStylesheet); });
      window.addEventListener(USER_STYLESHEET_CHANGE, describeUserStylesheet);
      cleanups.push(() => window.removeEventListener(USER_STYLESHEET_CHANGE, describeUserStylesheet));
      describeUserStylesheet();
      cleanups.push(mountReadingWidthControl(panel));
    }
    if (id === 'agents') {
      const prewarm = panel.querySelector<HTMLInputElement>('#prewarm-claude');
      const warning = panel.querySelector<HTMLElement>('#prewarm-claude-warning');
      if (prewarm && warning) prewarm.addEventListener('change', () => { warning.hidden = setPrewarmEnabled(prewarm.checked); });
    }
    if (id === 'general') {
      // The global shortcut belongs to the desktop app; a browser tab would only show preview data.
      if (webMode) panel.querySelector<HTMLElement>('#launcher-settings')!.innerHTML = '<div class="settings-group"><div class="setting-row"><div><strong>Quick launcher</strong><small>The global quick launcher shortcut is only available in the desktop app.</small></div></div></div>';
      else cleanups.push(mountOverlaySettings(panel.querySelector<HTMLElement>('#launcher-settings')!));
      cleanups.push(mountAgentsDockSettings(panel.querySelector<HTMLElement>('#agents-dock-settings')!));
      cleanups.push(mountCrashRestartSettings(panel.querySelector<HTMLElement>('#crash-restart-settings')!, options.clearDrafts, options.keepDrafts));
    }
    if (id === 'notifications') cleanups.push(mountNotificationsSettings(panel.querySelector<HTMLElement>('#notifications-settings')!));
    if (id === 'remote' && options.remote) cleanups.push(mountRemoteSettings(panel.querySelector<HTMLElement>('#remote-settings')!, options.remote));
    if (id === 'remote') {
      // Without the app's notifier: confirmations go to a polite status that clears itself; errors to an
      // alert that stays until the next notice or until Settings closes.
      const notice = panel.querySelector<HTMLElement>('.web-server-notice[role="status"]');
      const alertNotice = panel.querySelector<HTMLElement>('.web-server-notice[role="alert"]');
      let noticeTimer: number | undefined;
      const clearNotices = () => { window.clearTimeout(noticeTimer); if (notice) notice.textContent = ''; if (alertNotice) alertNotice.textContent = ''; };
      const inlineNotify = (text: string) => { clearNotices(); if (!notice) return; notice.textContent = text; noticeTimer = window.setTimeout(() => { notice.textContent = ''; }, 4000); };
      // The danger tone goes on a leading icon; the message stays a text node in normal ink (never parsed as HTML).
      const inlineError = (text: string) => {
        clearNotices();
        if (!alertNotice) return;
        const mark = document.createElement('span');
        mark.className = 'web-server-notice-icon'; mark.dataset.stateTone = 'danger'; mark.setAttribute('aria-hidden', 'true');
        mark.innerHTML = icon('alert');
        alertNotice.replaceChildren(mark, document.createTextNode(text));
      };
      cleanups.push(clearNotices);
      const webHost: WebServerHost = options.remote ?? { call, listen: (_name, cb) => subscribe('web-server-changed', cb), notify: inlineNotify, notifyError: inlineError, openUrl: url => call('open_external_url', { url }) };
      cleanups.push(mountWebServerSettings(panel.querySelector<HTMLElement>('#web-server-settings')!, webHost));
    }
    if (id === 'pandaos' && options.pandaos) {
      pandaos = mountPandaOsSettings(panel.querySelector<HTMLElement>('#pandaos-settings')!, options.pandaos);
      cleanups.push(() => { pandaos?.dispose(); pandaos = undefined; });
    }
    if (id === 'general' && options.projects) cleanups.push(mountProjects(panel.querySelector<HTMLElement>('#projects-settings')!, options.projects));
    if (id === 'github' && options.github) cleanups.push(options.github(panel.querySelector<HTMLElement>('#github-settings')!));
    if (id === 'routing' && options.teams) mountRouting();
    if (id === 'teams' && options.teams) mountTeams();
    if (id === 'schedules') cleanups.push(mountSchedulesSettings(panel.querySelector<HTMLElement>('#schedules-settings')!, options.schedules ?? { openThread: () => {} }));
    if (id === 'tools') {
      const slot = panel.querySelector<HTMLElement>('#capabilities-settings')!;
      slot.closest('details')!.addEventListener('toggle', () => cleanups.push(mountCapabilities(slot, call)), { once: true });
    }
    if (id === 'skills' && options.skills) cleanups.push(mountSkillManager(panel.querySelector<HTMLElement>('#skill-manager')!, options.skills));
    if (id === 'rules' && options.skills) cleanups.push(mountSkillsLibrary(panel.querySelector<HTMLElement>('#skills-library')!, options.skills));
    // Computer use drives the PandaCode Mac's own apps: a browser tab or another OS gets a note instead of failing computer_* calls.
    if (id === 'computer' && (webMode || !isMac)) panel.querySelector<HTMLElement>('#computer-settings')!.innerHTML = `<div class="settings-group"><div class="setting-row"><div><strong>Computer use</strong><small>${webMode ? 'Computer use controls apps on the PandaCode machine and is only available in the desktop app.' : 'Computer use is only available on macOS.'}</small></div></div></div>`;
    else if (id === 'computer') cleanups.push(mountComputerSettings(panel.querySelector<HTMLElement>('#computer-settings')!));
    if (id === 'providers') cleanups.push(mountBambooedSettings(panel.querySelector<HTMLElement>('#bambooed-settings')!));
    if (id === 'cloud' && options.cloud) cleanups.push(mountCloudSettings(panel.querySelector<HTMLElement>('#cloud-settings')!, options.cloud));
    if (id === 'about') {
      cleanups.push(mountSupportDetails(panel.querySelector<HTMLDetailsElement>('.support-details')!));
      cleanups.push(mountAboutSettings(panel.querySelector<HTMLElement>('.settings-about')!));
      cleanups.push(mountResourceUsage(panel.querySelector<HTMLElement>('.settings-resources')!));
    }
    if (id === 'agents' && !discovered) void refresh();
    for (const slot of panel.querySelectorAll<HTMLElement>('[data-embed]')) {
      const mount = () => {
        const embed = options.embed[slot.dataset.embed as keyof SettingsOptions['embed']];
        slot.innerHTML = '<p class="dialog-loading">Loading…</p>';
        embed(slot).then(cleanup => { if (disposed) cleanup(); else cleanups.push(cleanup); })
          .catch(() => { if (!disposed) slot.innerHTML = '<p class="settings-embed-error" role="alert">This section couldn’t load. Close Settings and try again.</p>'; });
      };
      const closed = slot.closest<HTMLDetailsElement>('details.settings-fold');
      if (closed) closed.addEventListener('toggle', mount, { once: true }); else mount();
    }
  }

  let shown: SettingsPage | undefined;
  function show(id: SettingsSection, focus = false): void {
    if (disposed) return;
    const page = id === 'connections' ? 'cloud' : id === 'git' ? 'commits' : id, section = sectionOf(page);
    tabs.forEach(tab => {
      const on = tab.dataset.section === section.id;
      tab.setAttribute('aria-selected', String(on)); tab.tabIndex = on ? 0 : -1;
      if (on) tab.setAttribute('aria-controls', `settings-panel-${page}`);
    });
    pageTabs.forEach(tab => { const on = tab.dataset.section === page; tab.setAttribute('aria-selected', String(on)); tab.tabIndex = on ? 0 : -1; });
    subnavs.forEach(subnav => { subnav.hidden = subnav.dataset.sectionPages !== section.id; });
    panels.forEach((panel, key) => { panel.hidden = key !== page; });
    if (page === 'recommended' && mounted.has(page)) recommended?.refresh();
    // Back on PandaOS: a boat connected or disconnected under Cloud sandboxes shows at once (hero, form, checklist).
    if (page === 'pandaos' && mounted.has(page)) pandaos?.refresh();
    if (page === 'teams' && mounted.has(page)) mountTeams();
    mountSection(page);
    const selected = pageTabs.find(tab => tab.dataset.section === page);
    if (selected) trackSegment(selected.parentElement!, selected);
    const content = host.querySelector<HTMLElement>('.settings-content')!;
    content.scrollTop = 0;
    // The first section settles with the page (main.ts); a change settles here, opacity only.
    if (shown && shown !== page) settleIn(content, 0);
    shown = page;
    if (focus) (selected && section.pages[0].id !== page ? selected : tabs.find(tab => tab.dataset.section === section.id))?.focus({ preventScroll: true });
  }

  const click = (event: MouseEvent) => {
    const target = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-section], [data-settings-close]') : null;
    if (!target || !host.contains(target)) return;
    if ('settingsClose' in target.dataset) { options.close(); return; }
    // A recommendation's button goes away with its page, so focus moves to the page it opened.
    show(target.dataset.section as SettingsSection, Boolean(target.closest('#recommended-settings')));
    if (target.dataset.fold) {
      const fold = [...panels.get(target.dataset.section as SettingsPage)!.querySelectorAll<HTMLDetailsElement>('details.settings-fold')].find(item => item.querySelector('summary')?.textContent?.trim() === target.dataset.fold);
      if (fold) { fold.open = true; fold.scrollIntoView({ block: 'nearest' }); }
    }
    if (target.dataset.reveal) reveal(panels.get(target.dataset.section as SettingsPage)!, target.dataset.reveal, target.dataset.revealMissing);
  };
  /** Scrolls to and focuses `selector` on the page just shown, waiting up to 10 s for a page that draws it late. If it
   * never comes and the page is still shown, `missing` is said politely and focus goes to the page's heading. */
  const reveal = (panel: HTMLElement, selector: string, missing?: string) => {
    const go = () => { const found = panel.querySelector<HTMLElement>(selector); found?.scrollIntoView({ block: 'start' }); found?.focus({ preventScroll: true }); return !!found; };
    if (go()) return;
    const watch = new MutationObserver(() => { if (go()) { watch.disconnect(); window.clearTimeout(giveUp); } });
    watch.observe(panel, { childList: true, subtree: true });
    const giveUp = window.setTimeout(() => {
      watch.disconnect();
      if (!missing || panel.hidden) return;
      let note = panel.querySelector<HTMLElement>('[data-reveal-note]');
      if (!note) { note = document.createElement('p'); note.className = 'sr-only'; note.setAttribute('role', 'status'); note.setAttribute('aria-live', 'polite'); note.dataset.revealNote = ''; panel.append(note); }
      const heading = panel.querySelector<HTMLElement>('.settings-panel-head h2');
      if (heading) { heading.tabIndex = -1; heading.focus(); }
      // Set after the region is in place, so it is announced.
      const text = missing;
      window.setTimeout(() => { note!.textContent = text; }, 50);
    }, REVEAL_WAIT_MS);
  };
  /** The section list moves like a native sidebar and a section's pages like a segmented control: arrows, Home and End. */
  const keydown = (event: KeyboardEvent) => {
    const target = event.target as HTMLButtonElement;
    const vertical = tabs.includes(target), group = vertical ? tabs : pageTabs.includes(target) ? pageTabs.filter(tab => tab.parentElement === target.parentElement) : [];
    const [back, forward] = vertical ? ['ArrowUp', 'ArrowDown'] : ['ArrowLeft', 'ArrowRight'];
    if (!group.length || ![back, forward, 'Home', 'End'].includes(event.key)) return;
    event.preventDefault();
    const index = group.indexOf(target);
    const next = group[event.key === 'Home' ? 0 : event.key === 'End' ? group.length - 1 : (index + (event.key === forward ? 1 : -1) + group.length) % group.length];
    show(next.dataset.section as SettingsSection);
    next.focus({ preventScroll: true });
  };
  /** An update waiting shows on the About row and its status line. */
  const updates = appUpdates();
  if (updates?.supported) {
    const about = tabs.find(tab => tab.dataset.section === 'about')!;
    const paint = () => {
      const kind = updates.state.kind;
      const tone = kind === 'available' || kind === 'ready' ? 'info' : kind === 'error' ? 'danger' : '';
      if (tone) host.dataset.updateTone = tone; else delete host.dataset.updateTone;
      about.title = tone === 'info' ? 'About · update available' : 'About';
    };
    cleanups.push(updates.subscribe(paint)); paint();
  }
  updateProviders(options.providers);
  host.addEventListener('click', click);
  host.addEventListener('keydown', keydown);
  refreshButton.addEventListener('click', refresh);
  show(options.section ?? 'recommended', true);
  return {
    show: id => show(id, true),
    providersChanged: providers => {
      if (disposed) return;
      updateProviders(providers);
      recommended?.refresh();
      pandaos?.providersChanged();
      mountRouting();
      mountTeams();
    },
    dispose: () => {
      if (disposed) return;
      disposed = true; readinessCleanup.forEach(cleanup => cleanup());
      routing?.dispose(); routing = undefined;
      teamsCleanup?.(); teamsCleanup = undefined;
      cleanups.forEach(cleanup => cleanup());
      host.removeEventListener('click', click); host.removeEventListener('keydown', keydown);
      refreshButton.removeEventListener('click', refresh);
      host.replaceChildren(); host.classList.remove('settings-page-root'); delete host.dataset.updateTone;
    },
  };
}
