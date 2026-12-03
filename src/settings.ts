import './settings.css';
import { mountSkillManager } from './skill-manager';
import type { SkillManagerHost } from './skill-manager-model';
import { mountProviderReadiness } from './provider-readiness';
import { escape, icon } from './dom';
import { infoMark } from './tooltip';
import { providerLogo } from './provider-logos';
import { uiSizeControls } from './ui-size';
import { mountReadingWidthControl, readingWidthControl } from './reading-width';
import { SOLID_SURFACES_CHANGE, setSolidSurfacesEnabled, solidSurfacesEnabled } from './solid-surfaces';
import type { Project, Provider, ProviderId } from './types';
import { mountOverlaySettings } from './overlay-settings';
import { mountVoiceSettings } from './voice-settings';
import { mountSupportDetails } from './support-settings';
import { aboutSettingsHtml, mountAboutSettings, PROJECT_LINKS } from './about-settings';
import { mountResourceUsage, resourceUsageHtml } from './resource-usage-settings';
import { mountModelRouting } from './model-routing';
import { mountAgentTeams, type AgentTeamsOptions } from './agent-teams';
import { mountCloudSettings, type CloudSettingsHost } from './cloud-settings';
import { mountSkillsLibrary, type SkillsLibraryHost } from './skills-library';
import { call, preview, subscribe, webMode } from './bridge';
import { settleIn, trackSegment } from './motion';
import { mount as mountCapabilities } from './capabilities-panel';
import { mountCustomTools } from './custom-tools-settings';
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
import { setStillSkyEnabled, stillSkyEnabled } from './sky-window';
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
  /** Projects listed under General; remove() rejects with the native refusal text. */
  projects?: { list(): Project[]; remove(id: string): Promise<void> };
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
  embed: { colors: Embed; wallpapers: Embed; providerConnections: Embed; openCodeModels: Embed; harnessPrivacy: Embed; commitMessage: Embed };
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
const PLANS = new Set<ProviderId>(['glm', 'mimo', 'alibaba']);

/** A row: title, its control, then the info mark named after it (after the control in Tab order); the help's
 * text stays in the DOM for screen readers. */
export const settingRow = (title: string, control: string, detail = '', status = false) =>
  `<div class="setting-row"><div><strong>${title}</strong>${detail ? `<span class="sr-only">${detail}</span>` : ''}${status ? '<small class="setting-status" hidden></small>' : ''}</div>${control}${detail ? infoMark(detail, `About ${title}`) : ''}</div>`;
/** \`native\` switches start disabled (until their value is read) and keep a status line for errors.
  * An \`action\` (such as a docs button) sits before the switch in the row's actions group. */
export const switchRow = (id: string, title: string, detail: string, checked: boolean, native = false, action = '') => {
  const input = `<input type="checkbox" class="settings-switch" id="${id}" aria-label="${title}" ${checked ? 'checked' : ''} ${native ? 'disabled' : ''}>`;
  return settingRow(title, action ? `<div class="settings-row-actions">${action}${input}</div>` : input, detail, native);
};
/** A closed fold; what it holds mounts the first time it opens. */
const fold = (title: string, body: string) => `<details class="settings-fold"><summary><h3>${title}</h3>${icon('chevron')}</summary>${body}</details>`;

const UNREADABLE = 'Couldn’t read this setting.';
/** Settings → Agents switches read and saved natively, each as `<name>_enabled` /
 * `set_<name>_enabled`; the row's id and default hint. */
const NATIVE_SWITCHES = [
  { id: 'warm-spares', name: 'warm_spares', title: 'Warm Claude spares', hint: 'Off by default. Keeps up to 4 pooled Claude Code processes (~195–255 MiB). Saves ~0.16–0.26 s of CLI startup offline, not shown end to end (~0.38–0.62 s signed-in, uncommitted). Contacts Anthropic or your configured Claude endpoint before prompts, starts MCP servers and SessionStart hooks, checks git status, skips low memory, backs off.' },
  { id: 'worker-skills', name: 'worker_skills', title: 'Workers can use skills', hint: 'Applies to Claude Code, GLM, MiMo and Alibaba Token Plan team workers; off removes Skill next run.' },
  { id: 'worker-trim', name: 'worker_trim', title: 'Trim worker tools', hint: 'Fewer tools for team workers; no measured saving yet.' },
  { id: 'explore-tool', name: 'explore', title: 'Local code explorer (pandacode_explore)', hint: 'Off by default. Applies next run. OpenCode checks native read, grep, glob and list rules. Claude Code and its relays (such as GLM and MiMo) check applicable read deny/ask rules, PreToolUse hooks, plugins and managed preferences. Restrictions can withhold the explorer.' },
] as const;
/** The warm spares row's docs button: full limits and trade-offs, opened in the browser. */
const WARM_SPARES_DOCS = `<button type="button" class="secondary-button" data-action="open-url" data-url="${PROJECT_LINKS.warmSpares}" aria-label="Warm Claude spares limits and trade-offs">Docs${icon('forward')}</button>`;
/** The explorer's harnesses (`providers::explore_name`): the main switch includes Claude Code, and each
 * other harness opts in with its own switch, stored natively as an `explore-on-<provider>` marker. */
const EXPLORE_HARNESSES: { id: ProviderId; name: string }[] = [
  { id: 'claude', name: 'Claude Code' }, { id: 'glm', name: 'GLM' }, { id: 'mimo', name: 'MiMo' }, { id: 'alibaba', name: 'Alibaba Token Plan' }, { id: 'codex', name: 'Codex' },
  { id: 'kimi', name: 'Kimi Code' }, { id: 'opencode', name: 'OpenCode' }, { id: 'pi', name: 'Pi' }, { id: 'omp', name: 'Oh My Pi' }, { id: 'grok', name: 'Grok Build' },
];
const CLAUDE_EXPLORE_INACTIVE = 'Included when Local code explorer is on.';
const exploreHarnessRow = ({ id, name }: { id: ProviderId; name: string }) => {
  const hint = id === 'claude' ? 'Included while the switch above is on.'
    : 'Off by default: not measured. Takes effect while the switch above is on.';
  return settingRow(`Explorer · ${name}`, `<input type="checkbox" class="settings-switch" id="explore-${id}" aria-label="Local code explorer for ${name}" disabled>`, hint, true);
};
/** Settings → Tools & add-ons → Agent-made tools: opt-in, off by default. */
const CUSTOM_TOOLS_SWITCH = { id: 'custom-tools-enabled', name: 'custom_tools', title: 'Agent-made tools', hint: 'Agents save and run project scripts. Off by default: no measured gain.' } as const;

/** One warm pool's totals since launch (`warm_spare_stats`, `providers/warm/stats.rs`). */
type WarmPoolStats = {
  started: number; adopted: number; missed: number; expired: number; evicted: number;
  replaced: number; discarded: number; coldWithoutSpare: number; churnSkipped: number;
  /** Live state: spares idle right now, and seconds left in a churn pause (0 when warming). */
  idleNow?: number; pausedSecs?: number;
  /** Starts skipped by the low-memory guard (`warm/memory.rs`). */
  memorySkipped?: number;
};
/** Starts skipped across both pools: the Claude config could not be fingerprinted (too large or
 * unreadable, so no warm key), or a worktree operation held the checkout. A Turn check never skips one. */
type WarmSkips = { configUnkeyed?: number; checkoutReserved?: number };
type WarmStatsSnapshot = { ordinary: WarmPoolStats; lead: WarmPoolStats; skipped?: WarmSkips };

const count = (value: unknown) => (typeof value === 'number' && Number.isFinite(value) && value >= 0 ? Math.floor(value) : 0);

/** This launch's spare adoption: the ordinary pool first, then the lead pool on its own, so a lead
 * miss is never counted as an ordinary one. Adoption shows against spares started, and unused
 * expiries, evictions, replacements, discards and starts skipped by churn pauses or low memory are named, so waste
 * never reads as zero. Live state (spares idle now, time left in a pause) follows adoption; with the
 * switch off the pause is moot, so its time left is hidden while the historical starts it skipped stay.
 * Starts skipped for a config that cannot be fingerprinted or a worktree operation follow both pools.
 * Dock and Finder launches keep no stderr. */
function warmStatsCaption(snapshot: WarmStatsSnapshot, enabled = true): string {
  const pool = (stats: WarmPoolStats | undefined) => ({
    started: count(stats?.started), adopted: count(stats?.adopted), missed: count(stats?.missed),
    expired: count(stats?.expired), evicted: count(stats?.evicted), replaced: count(stats?.replaced),
    discarded: count(stats?.discarded),
    cold: count(stats?.coldWithoutSpare), churnSkipped: count(stats?.churnSkipped), memorySkipped: count(stats?.memorySkipped),
    idleNow: count(stats?.idleNow), pausedSecs: enabled ? count(stats?.pausedSecs) : 0,
  });
  const ordinary = pool(snapshot?.ordinary), lead = pool(snapshot?.lead);
  const unkeyed = count(snapshot?.skipped?.configUnkeyed), reserved = count(snapshot?.skipped?.checkoutReserved);
  const skips = [
    unkeyed > 0 ? `${unkeyed} unavailable (Claude config too large or unreadable to fingerprint)` : '',
    reserved > 0 ? `${reserved} skipped (worktree operation in progress)` : '',
  ].filter(Boolean).join(', ');
  const empty = (p: ReturnType<typeof pool>) => p.started === 0 && p.cold === 0 && p.idleNow === 0 && p.pausedSecs === 0 && p.churnSkipped === 0 && p.memorySkipped === 0;
  if (empty(ordinary) && empty(lead) && !skips) return 'This launch: no spares started yet.';
  const formatPaused = (secs: number) => (secs < 60 ? '<1 min' : `${Math.ceil(secs / 60)} min`);
  const formatPool = (p: ReturnType<typeof pool>, prefix = '') => {
    const parts = [
      p.started > 0 ? `${p.adopted}/${p.started} adopted` : '',
      p.idleNow > 0 ? `${p.idleNow} idle now` : '',
      p.pausedSecs > 0 ? `paused (${formatPaused(p.pausedSecs)} left)` : '',
      p.missed > 0 ? `${p.missed} not used` : '',
      p.expired > 0 ? `${p.expired} expired` : '',
      p.evicted > 0 ? `${p.evicted} evicted` : '',
      p.replaced > 0 ? `${p.replaced} replaced` : '',
      p.discarded > 0 ? `${p.discarded} discarded` : '',
      p.cold > 0 ? `${p.cold} cold` : '',
      p.churnSkipped > 0 ? `${p.churnSkipped} starts paused` : '',
      p.memorySkipped > 0 ? `${p.memorySkipped} skipped (low memory)` : '',
    ].filter(Boolean);
    if (!parts.length) return '';
    return prefix ? `${prefix} ${parts.join(', ')}` : parts.join(', ');
  };
  return `This launch: ${[formatPool(ordinary), formatPool(lead, 'lead'), skips].filter(Boolean).join(' · ')}`;
}

const warmStatsLine = async (enabled: boolean) => warmStatsCaption(await call<WarmStatsSnapshot>('warm_spare_stats'), enabled);

/** How often an open Agents page re-reads the warm spare totals; only the browser preview (not
 * the desktop app or a remote web tab) accepts `?warm-spares-refresh-ms=N` (N ≥ 50) so a spec
 * need not wait 30 s. */
const WARM_STATS_REFRESH_MS = 30_000;
const warmStatsRefreshMs = () => {
  if (!preview) return WARM_STATS_REFRESH_MS;
  const raw = new URLSearchParams(location.search).get('warm-spares-refresh-ms');
  const value = raw === null ? NaN : Number(raw);
  return Number.isFinite(value) && value >= 50 ? value : WARM_STATS_REFRESH_MS;
};

// IDs distinguish harnesses and keep a reopened Settings view behind any unfinished save.
const nativeSwitchSaves = new Map<string, Promise<void>>();

/** One native switch: disabled until read, so an unreadable value is never shown; read at each
 * run, so it needs nothing from the window; a refused save puts the switch back and says why.
 * An optional \`caption\` fills the status line while no error shows, read once the switch's value
 * is known and after each save (given that value); failing, it shows nothing. With \`refreshMs\`
 * it is also re-read on that interval and when the window becomes visible, while the page is open.
 * An optional \`onValue\` runs with the switch's value once read (false if unreadable) and after each save. */
function mountNativeSwitch(panel: HTMLElement, { id, name, args = {}, locked = false, caption: readCaption, refreshMs, onValue }: { id: string; name: string; hint?: string; args?: Record<string, unknown>; locked?: boolean; caption?: (enabled: boolean) => Promise<string>; refreshMs?: number; onValue?: (enabled: boolean) => void }): () => void {
  const input = panel.querySelector<HTMLInputElement>(`#${id}`)!;
  let disposed = false;
  // The hint sits behind the title's mark; the row's status line shows an error, else the caption.
  const status = input.closest('.setting-row')!.querySelector<HTMLElement>('.setting-status')!;
  let caption = '';
  let error: { message: string; alert: boolean } | null = null;
  const render = () => {
    const message = error?.message || caption;
    status.textContent = message;
    status.hidden = !message;
    if (error?.alert) status.setAttribute('role', 'alert'); else status.removeAttribute('role');
  };
  const say = (message: string, alert = false) => { error = message ? { message, alert } : null; render(); };
  // Read once the value is known and again after every save (turning spares off changes the
  // totals); only the newest read lands, and an error on the line always outranks it.
  let captionReads = 0;
  const refreshCaption = () => {
    if (!readCaption || disposed) return;
    const read = ++captionReads;
    void readCaption(input.checked).then(text => { if (!disposed && read === captionReads) { caption = text; render(); } }, (err) => { console.warn('Setting status read failed:', err); });
  };
  input.setAttribute('aria-busy', 'true');
  void (async () => {
    try {
      await nativeSwitchSaves.get(id);
      const on = await call<boolean>(`${name}_enabled`, args);
      if (!disposed) { input.checked = on === true; input.disabled = locked; refreshCaption(); onValue?.(input.checked); }
    } catch {
      if (!disposed) { say(UNREADABLE); onValue?.(false); }
    } finally {
      if (!disposed) input.removeAttribute('aria-busy');
    }
  })();
  const change = (event: Event) => {
    if (event.target !== input || input.disabled || nativeSwitchSaves.has(id)) return;
    const on = input.checked;
    const focused = document.activeElement === input;
    input.disabled = true;
    input.setAttribute('aria-busy', 'true');
    say('');
    const save = call<void>(`set_${name}_enabled`, { ...args, enabled: on }).catch(error => {
      if (!disposed) { input.checked = !on; say(error instanceof Error ? error.message : String(error), true); }
    }).finally(() => {
      nativeSwitchSaves.delete(id);
      if (disposed) return;
      refreshCaption();
      onValue?.(input.checked);
      input.disabled = locked;
      input.removeAttribute('aria-busy');
      if (focused && (document.activeElement === document.body || document.activeElement === input)) input.focus({ preventScroll: true });
    });
    nativeSwitchSaves.set(id, save);
  };
  panel.addEventListener('change', change);
  // Live while visible: skipped while the document or this Settings panel is hidden, unread or saving;
  // visibility and tab-switch observers catch up at once.
  const refreshLive = () => { if (!document.hidden && !panel.hidden && !input.disabled) refreshCaption(); };
  const timer = readCaption && refreshMs ? window.setInterval(refreshLive, refreshMs) : 0;
  let panelObserver: MutationObserver | null = null;
  if (timer) {
    document.addEventListener('visibilitychange', refreshLive);
    panelObserver = new MutationObserver(refreshLive);
    panelObserver.observe(panel, { attributes: true, attributeFilter: ['hidden'] });
  }
  return () => {
    disposed = true;
    panel.removeEventListener('change', change);
    if (timer) {
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', refreshLive);
      panelObserver?.disconnect();
    }
  };
}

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
  switch (id) {
    case 'recommended': return '<div id="recommended-settings"></div>';
    case 'voice': return '<div id="voice-settings"></div>';
    case 'general': return `<div class="settings-group">${uiSizeControls()}${switchRow('compact-mode', 'Compact conversation', '', options.compact)}${switchRow('expand-tool-activity', 'Expand tool activity', '', options.activityExpanded)}</div>
      <h3 class="settings-heading">Quick launcher</h3><div id="launcher-settings"></div><h3 class="settings-heading">Running agents widget</h3><div id="agents-dock-settings"></div><h3 class="settings-heading">Crash recovery</h3>${crashRestartSettingsHtml()}${options.projects ? '<h3 class="settings-heading">Projects</h3><div id="projects-settings" class="settings-group"></div>' : ''}`;
    case 'notifications': return notificationsSettingsHtml();
    case 'appearance': return `<div class="settings-group">
        ${settingRow('Theme', `<button type="button" class="secondary-button" data-action="toggle-theme">${icon(options.theme === 'dark' ? 'sun' : 'moon')}Use ${options.theme === 'dark' ? 'light' : 'dark'}</button>`, 'Imported VS Code themes keep their own.')}
        ${switchRow('solid-surfaces', 'Solid surfaces', 'Hide the live sky and wallpapers and use opaque menus and panels. Faster on slower computers and basic graphics.', solidSurfacesEnabled())}
        ${switchRow('daily-wallpapers', 'Wallpapers', 'Off, the thread shows a live sky that follows the time of day.', options.wallpapers)}
        ${switchRow('still-sky', 'Still sky', 'Keep the live sky as a still frame without animating clouds or pointer motion.', stillSkyEnabled())}
        ${settingRow('Reading width', readingWidthControl(), 'Comfortable keeps thread lines near 100 characters. Wide fits more code and tables, at longer lines.')}
      </div>
      <h3 class="settings-heading">Colors</h3><div class="settings-embed settings-colors" data-embed="colors"></div>
      <div class="settings-wallpapers" ${options.wallpapers ? '' : 'hidden'}><h3 class="settings-heading">Wallpapers</h3><div class="settings-embed" data-embed="wallpapers"></div></div>`;
    case 'agents': return `<div class="settings-group">
        <div class="setting-row settings-default-row"><div><strong>Default agent</strong></div><button type="button" id="default-provider" class="settings-select" data-action="default-provider" aria-label="Default agent for new tasks" aria-haspopup="dialog" aria-expanded="false">${providerLogo(options.defaultProvider)}<span>${escape(defaultName)}</span>${icon('down')}</button></div>
        <div class="setting-row settings-default-row"><div><strong>Default model</strong></div><button type="button" id="default-model" class="settings-select" data-action="default-model" aria-label="Default model for new tasks" aria-haspopup="dialog" aria-expanded="false"><span>${escape(options.defaultModel)}</span>${icon('down')}</button></div>
        <div class="setting-row"><div><strong>Agent updates</strong></div><button type="button" class="secondary-button" data-action="agent-updates" aria-haspopup="dialog">Check updates</button></div>
        ${switchRow('turn-checks', 'Project checks after turns', 'Runs the project’s own test or check command once per folder after runs there finish, with your environment (your shell, PATH and credentials). A failure queues one fix, and each new message you send allows one more fix attempt. A running check holds the folder for up to 2 minutes, so worktree merges and branch switches wait for it.', options.turnChecks)}
        ${NATIVE_SWITCHES.map(row => switchRow(row.id, row.title, row.hint, false, true, row.id === 'warm-spares' ? WARM_SPARES_DOCS : '')).join('')}
        ${EXPLORE_HARNESSES.map(exploreHarnessRow).join('')}
      </div>
      <div class="settings-heading settings-agents-heading"><h3>Installed agents</h3><button type="button" class="settings-refresh" aria-label="Refresh agents" title="Refresh agents">${icon('refresh')}</button></div>
      <div class="settings-provider-status" role="status" hidden></div>
      <div class="provider-diagnostics settings-group"></div>
      ${options.preview ? '<p class="settings-preview-note">Browser preview · sample agent availability.</p>' : ''}
      ${fold('Advanced', '<h3 class="settings-heading">Privacy</h3><div class="settings-embed" data-embed="harnessPrivacy"></div><h3 class="settings-heading">OpenCode models</h3><div class="settings-embed" data-embed="openCodeModels"></div>')}`;
    case 'providers': return '<div class="settings-embed" data-embed="providerConnections"></div>';
    case 'teams': return '<div id="agent-teams-settings"></div>';
    case 'routing': return '<div id="model-routing-settings"></div>';
    case 'tools': return `<div class="settings-group">
        <div class="setting-row"><div><strong>Tools & integrations</strong></div><button type="button" class="secondary-button" data-action="agent-integrations">Manage</button></div>
        ${settingRow('Jev', '<button type="button" class="secondary-button" data-action="jev-settings">Set up Jev</button>', 'Optional add-on for browser tests and decision assistance. Your agents work without it.')}
        ${switchRow(CUSTOM_TOOLS_SWITCH.id, CUSTOM_TOOLS_SWITCH.title, CUSTOM_TOOLS_SWITCH.hint, false, true)}
      </div>
      <div id="custom-tools-settings"></div>
      ${fold('Capabilities and cache', '<div id="capabilities-settings"></div>')}`;
    case 'schedules': return '<div id="schedules-settings"></div>';
    case 'skills': return '<div id="skill-manager"></div>';
    case 'rules': return '<div id="skills-library"></div>';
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
      const location = row.querySelector('code')!, locationText = provider.path || (listing ? 'Checking…' : 'Install the agent, then refresh.');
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

  /** Projects: each row removes its project after an inline confirmation; the folder stays on disk. */
  function mountProjects(slot: HTMLElement, projects: NonNullable<SettingsOptions['projects']>): () => void {
    let confirming = '', error = '';
    const draw = () => {
      const rows = projects.list();
      slot.innerHTML = rows.length ? rows.map(project => confirming === project.id
        ? `<div class="setting-row project-row" data-project="${escape(project.id)}"><div><strong>Remove ${escape(project.name)}?</strong><small>Its tasks are removed from PandaCode. The folder stays on disk.</small>${error ? `<small class="settings-embed-error" role="alert">${escape(error)}</small>` : ''}</div><div class="project-row-actions"><button type="button" class="secondary-button" data-project-cancel>Cancel</button><button type="button" class="secondary-button" data-project-confirm>Remove project</button></div></div>`
        : `<div class="setting-row project-row" data-project="${escape(project.id)}"><div><strong>${escape(project.name)}</strong><small class="project-path">${escape(project.path)}</small></div><button type="button" class="secondary-button" data-project-remove aria-label="Remove ${escape(project.name)}">Remove</button></div>`).join('')
        : '<div class="setting-row"><div><small>No projects yet.</small></div></div>';
    };
    const onClick = async (event: MouseEvent) => {
      const target = event.target instanceof Element ? event.target : null;
      const id = target?.closest<HTMLElement>('[data-project]')?.dataset.project;
      if (!target || !id) return;
      if (target.closest('[data-project-remove]')) { confirming = id; error = ''; draw(); }
      else if (target.closest('[data-project-cancel]')) { confirming = ''; error = ''; draw(); }
      else if (target.closest('[data-project-confirm]')) {
        const button = target.closest<HTMLButtonElement>('button')!;
        button.disabled = true;
        try { await projects.remove(id); confirming = ''; error = ''; }
        catch (failure) { error = failure instanceof Error ? failure.message : String(failure); }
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
      const solidSurfaces = panel.querySelector<HTMLInputElement>('#solid-surfaces')!;
      solidSurfaces.addEventListener('change', () => setSolidSurfacesEnabled(solidSurfaces.checked));
      // The app menu's Solid Surfaces checkbox can change it while this page is open.
      const syncSolid = () => { solidSurfaces.checked = solidSurfacesEnabled(); };
      window.addEventListener(SOLID_SURFACES_CHANGE, syncSolid);
      cleanups.push(() => window.removeEventListener(SOLID_SURFACES_CHANGE, syncSolid));
      cleanups.push(mountReadingWidthControl(panel));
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
    if (id === 'tools') cleanups.push(mountNativeSwitch(panel, CUSTOM_TOOLS_SWITCH));
    if (id === 'tools') cleanups.push(mountCustomTools(panel.querySelector<HTMLElement>('#custom-tools-settings')!, call, subscribe as (name: string, callback: () => void) => Promise<() => void>));
    if (id === 'tools') {
      const slot = panel.querySelector<HTMLElement>('#capabilities-settings')!;
      slot.closest('details')!.addEventListener('toggle', () => cleanups.push(mountCapabilities(slot, call)), { once: true });
    }
    if (id === 'skills' && options.skills) cleanups.push(mountSkillManager(panel.querySelector<HTMLElement>('#skill-manager')!, options.skills));
    if (id === 'rules' && options.skills) cleanups.push(mountSkillsLibrary(panel.querySelector<HTMLElement>('#skills-library')!, options.skills));
    if (id === 'cloud' && options.cloud) cleanups.push(mountCloudSettings(panel.querySelector<HTMLElement>('#cloud-settings')!, options.cloud));
    if (id === 'about') {
      cleanups.push(mountSupportDetails(panel.querySelector<HTMLDetailsElement>('.support-details')!));
      cleanups.push(mountAboutSettings(panel.querySelector<HTMLElement>('.settings-about')!));
      cleanups.push(mountResourceUsage(panel.querySelector<HTMLElement>('.settings-resources')!));
    }
    if (id === 'agents') {
      let exploreReady = false;
      let exploreOn = false;
      let claudeLoaded = false;
      let claudeBackendOn = false;
      const claudeInput = panel.querySelector<HTMLInputElement>('#explore-claude')!;
      const claudeStatus = claudeInput.closest('.setting-row')!.querySelector<HTMLElement>('.setting-status')!;
      // Claude Code stays disabled and mirrors the master explorer switch so off defaults don't show a checked row below an unchecked master.
      const syncClaude = () => {
        if (disposed || !claudeLoaded) return;
        claudeInput.checked = exploreOn && claudeBackendOn;
        const note = exploreReady && !exploreOn ? CLAUDE_EXPLORE_INACTIVE : '';
        claudeStatus.textContent = note;
        claudeStatus.hidden = !note;
        claudeStatus.removeAttribute('role');
      };
      cleanups.push(...NATIVE_SWITCHES.map(row => mountNativeSwitch(panel,
        row.id === 'warm-spares' ? { ...row, caption: warmStatsLine, refreshMs: warmStatsRefreshMs() }
          : row.id === 'explore-tool' ? { ...row, onValue: enabled => { exploreReady = true; exploreOn = enabled; syncClaude(); } }
            : row)));
      claudeInput.setAttribute('aria-busy', 'true');
      void (async () => {
        try {
          const on = await call<boolean>('explore_harness_enabled', { provider: 'claude' });
          if (!disposed) { claudeLoaded = true; claudeBackendOn = on === true; syncClaude(); }
        } catch {
          if (!disposed) { claudeStatus.textContent = UNREADABLE; claudeStatus.hidden = false; claudeStatus.removeAttribute('role'); }
        } finally {
          if (!disposed) claudeInput.removeAttribute('aria-busy');
        }
      })();
      cleanups.push(...EXPLORE_HARNESSES.filter(({ id: provider }) => provider !== 'claude').map(({ id: provider }) => mountNativeSwitch(panel, { id: `explore-${provider}`, name: 'explore_harness', hint: '', args: { provider } })));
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
