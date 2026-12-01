import type { ContextUsage, Provider, ProviderId, ProviderModel } from './types';
import { advertisedModelsOnly, fallbackModel, modelChoices, modelEndpointLabels, showsInModelPicker, tokenCount } from './model-catalog';
import { escape, icon, isImeKey } from './dom';
import { providerLogo } from './provider-logos';
import { showPopover, hidePopover } from './popover-motion';
import { trackSegment } from './motion';
import { TEAM_MODELS_EVENT } from './team-catalog';
import type { AcpClientView } from './provider-settings';

/** A named agent team from Settings, offered beside the models. `detail` is one line ("lead · N workers"); `roster` its harnesses. */
export type PickerTeam = { id: string; name: string; detail: string; provider: ProviderId; roster?: ProviderId[]; selected: boolean };
type ModelPickerOptions = {
  teams?: PickerTeam[];
  onTeamSelect?: (id: string) => Promise<void>;
  anchor: HTMLElement;
  providers: Provider[];
  current: { provider: ProviderId; model: string; reasoningEffort?: string | null; serviceTier?: string | null; contextUsage?: ContextUsage | null };
  canSwitchProvider: boolean;
  allowLocal?: boolean;
  onSelect: (provider: ProviderId, model: string) => Promise<void>;
  onEffortSelect?: (effort: string | null) => Promise<void>;
  /** A speed tier from the model's `speedTiers`; null is the standard speed. */
  onSpeedSelect?: (tier: string | null) => Promise<void>;
  loadModels?: (provider: ProviderId) => Promise<ProviderModel[]>;
  /** Another computer's harnesses: the picker opens with a loading row, then lists them, or one disabled row with the error. */
  loadProviders?: () => Promise<Provider[]>;
  /** Opt in to local custom agents using the caller's transport. */
  customClients?: {
    list: () => Promise<AcpClientView[]>;
    loadModels: (provider: ProviderId, force: boolean) => Promise<ProviderModel[]>;
  };
  /** Model IDs to list first in a shortened catalog, newest first; null lists every model. Search always covers all. */
  recent?: (provider: ProviderId) => string[] | null;
  onClose?: () => void;
  placement?: 'above' | 'below';
};

const RECENT_LIMIT = 5;
const WIDTH = 520;
const HEIGHT = 440;
/** The harness list row while `loadProviders` is out; the search field then says "Loading models…". */
const PROVIDERS_LOADING = 'Loading…';
const recentKey = (provider: ProviderId) => `pandacode.recent-models.${provider}`;
function storedRecent(provider: ProviderId): string[] {
  try {
    const stored = JSON.parse(localStorage.getItem(recentKey(provider)) || '[]');
    return Array.isArray(stored) ? stored.filter((id): id is string => typeof id === 'string') : [];
  } catch { return []; }
}
function rememberRecent(provider: ProviderId, model: string): void {
  if (model === 'default') return;
  const recent = storedRecent(provider);
  if (recent[0] === model) return;
  try {
    localStorage.setItem(recentKey(provider), JSON.stringify([model, ...recent.filter(id => id !== model)].slice(0, RECENT_LIMIT)));
    window.dispatchEvent(new CustomEvent(TEAM_MODELS_EVENT, { detail: provider }));
  } catch { /* Ordering only. */ }
}

const optionKey = (button: HTMLElement) => `${button.dataset.provider}:${button.dataset.model}`;
const includes = (values: string[], query: string) => values.some(value => value.toLowerCase().includes(query));
let pickerCount = 0;

/** A harness's catalog and availability. */
type Group = { key: string; provider: Provider; name: string; locked: boolean; unavailable: boolean; failure: string; models: ProviderModel[]; endpoints: Map<string, string> };
type Row = { group: Group; model: ProviderModel; custom?: boolean };
/** The settings segments: reasoning effort and speed tier. */
type Kind = 'effort' | 'speed';
type Choice = { id: string; name: string; description: string };
type ModelPickerHandle = (() => void) & { refresh(): void; refreshLocal(): void };

/** A transient picker with local state and listeners released on dismissal. */
export function openModelPicker(options: ModelPickerOptions): ModelPickerHandle {
  const { anchor, current, canSwitchProvider, onSelect, onEffortSelect, onSpeedSelect, loadModels, onClose } = options;
  const availableProviders = (providers: Provider[]) => providers
    .filter(provider => options.allowLocal !== false || provider.id !== 'local')
    .map(provider => ({ ...provider, models: [...provider.models] }));
  let providers = availableProviders(options.providers);
  const teams = (options.teams ?? []).filter(team => options.allowLocal !== false || (team.provider !== 'local' && !team.roster?.includes('local')));
  const teamSelected = teams.some(team => team.selected);
  const catalogErrors = new Map<ProviderId, string>();
  const catalogLoading = new Map<ProviderId, symbol>();
  const uid = `model-menu-${++pickerCount}`;
  const panel = document.createElement('section');
  panel.className = 'model-menu floating-menu';
  panel.setAttribute('role', 'dialog');
  panel.setAttribute('aria-label', 'Harness and model');
  panel.innerHTML = `<div class="model-menu-search">${icon('search')}<input type="search" role="combobox" aria-expanded="true" aria-autocomplete="list" aria-controls="${uid}-list" aria-label="Search harnesses and models" autocomplete="off" spellcheck="false" maxlength="200"></div><div class="model-menu-body"><div class="model-menu-rail" role="tablist" aria-orientation="vertical" aria-label="Harnesses"></div><div class="model-menu-list" id="${uid}-list" role="listbox" aria-label="Models"></div></div><p class="model-menu-error" role="alert" hidden></p><div class="model-menu-settings" hidden></div><p class="model-menu-pending" role="status" hidden>Applying…</p>`;
  const search = panel.querySelector<HTMLInputElement>('input')!;
  const rail = panel.querySelector<HTMLElement>('.model-menu-rail')!;
  const list = panel.querySelector<HTMLElement>('.model-menu-list')!;
  const settings = panel.querySelector<HTMLElement>('.model-menu-settings')!;
  const error = panel.querySelector<HTMLElement>('.model-menu-error')!;
  const pendingStatus = panel.querySelector<HTMLElement>('.model-menu-pending')!;
  const anchorId = anchor.id;
  const anchorAction = anchor.dataset.action;
  const originalExpanded = anchor.getAttribute('aria-expanded');
  let pending = false;
  let providersStatus = options.loadProviders ? PROVIDERS_LOADING : '';
  let closed = false;
  let activeKey = '';
  let positionFrame = 0;
  let listMarkup = '';
  let railMarkup = '';
  let settingsKey = '';
  let pendingChoice: { kind: Kind; id: string | null } | undefined;
  let hoveredChoice: { kind: Kind; id: string | null } | undefined;
  let view = teamSelected ? 'teams' : `h:${current.provider}`;

  function restoreFocus(): void {
    let target: HTMLElement | null = anchor.isConnected ? anchor : null;
    if (!target && anchorId) target = document.getElementById(anchorId);
    if (!target && anchorAction) target = document.querySelector<HTMLElement>(`[data-action="${CSS.escape(anchorAction)}"]`);
    target?.focus({ preventScroll: true });
  }

  function close(shouldRestoreFocus = true): void {
    if (closed) return;
    closed = true;
    cancelAnimationFrame(positionFrame);
    document.removeEventListener('pointerdown', onOutside, true);
    document.removeEventListener('keydown', onEscape, true);
    window.removeEventListener('resize', schedulePosition);
    window.removeEventListener('scroll', schedulePosition, true);
    window.visualViewport?.removeEventListener('resize', schedulePosition);
    window.visualViewport?.removeEventListener('scroll', schedulePosition);
    hidePopover(panel);
    if (originalExpanded === null) anchor.removeAttribute('aria-expanded');
    else anchor.setAttribute('aria-expanded', originalExpanded);
    if (shouldRestoreFocus) restoreFocus();
    onClose?.();
  }

  function position(): void {
    positionFrame = 0;
    if (closed) return;
    if (!anchor.isConnected) { close(); return; }
    const viewport = window.visualViewport;
    const viewportLeft = viewport?.offsetLeft ?? 0;
    const viewportTop = viewport?.offsetTop ?? 0;
    const width = viewport?.width ?? window.innerWidth;
    const height = viewport?.height ?? window.innerHeight;
    const rect = anchor.getBoundingClientRect();
    const gap = 8;
    const padding = 12;
    const below = options.placement === 'below';
    const room = below ? viewportTop + height - rect.bottom - gap - padding : height - padding * 2;
    // A fixed height keeps the panel still while the rail switches harnesses.
    const panelHeight = Math.max(120, Math.min(HEIGHT, room));
    panel.style.width = `${Math.max(0, Math.min(WIDTH, width - padding * 2))}px`;
    panel.style.height = panel.style.maxHeight = `${panelHeight}px`;
    // Prefer the space above the composer; clamp when the window is short.
    const left = Math.max(viewportLeft + padding, Math.min(rect.left, viewportLeft + width - panel.offsetWidth - padding));
    const top = Math.max(viewportTop + padding, Math.min(below ? rect.bottom + gap : rect.top - panelHeight - gap, viewportTop + height - panelHeight - padding));
    panel.style.left = `${left}px`;
    panel.style.top = `${top}px`;
    panel.dataset.placement = below ? 'below' : 'above';
    syncRailFade();
  }

  function schedulePosition(): void {
    if (!positionFrame && !closed) positionFrame = requestAnimationFrame(position);
  }

  // ----- Data -----

  /** Build the visible harness list without changing the task’s saved selection. */
  function groups(): Group[] {
    return providers.filter(provider => showsInModelPicker(provider.id) && (provider.installed || provider.id === 'local' || provider.id === current.provider)).map(provider => {
      // A harness whose catalog failed is disabled; hovering it shows why.
      const failure = catalogErrors.has(provider.id) ? catalogErrors.get(provider.id) || 'Could not load models.' : '';
      const models = modelChoices(provider.id, provider.models, provider.id === current.provider ? current.model : '');
      return {
        key: `h:${provider.id}`, provider, name: provider.name,
        locked: !canSwitchProvider && provider.id !== current.provider, unavailable: !provider.installed || Boolean(failure), failure,
        models, endpoints: modelEndpointLabels(provider.id, models),
      };
    });
  }
  const allowsCustom = (group: Group | undefined): group is Group =>
    Boolean(group?.provider.installed && !group.locked && !isCustom(group.provider.id) && !advertisedModelsOnly(group.provider.id));
  const isCurrent = (row: Row) => !teamSelected && !row.custom && row.group.provider.id === current.provider && row.model.id === (current.model || 'default');

  /** Default plus the most recent models, padded from the catalog, when the caller asks for a short list. */
  function shortList(provider: ProviderId, all: ProviderModel[]): ProviderModel[] {
    const recent = options.recent?.(provider);
    if (!recent) return all;
    const byId = new Map(all.map(model => [model.id, model]));
    const first = [...(provider === current.provider ? [current.model] : []), ...recent, ...storedRecent(provider)].filter(id => id !== 'default' && byId.has(id));
    const ids = [...new Set([...first, ...all.map(model => model.id).filter(id => id !== 'default')])].slice(0, RECENT_LIMIT);
    return [byId.get('default')!, ...ids.map(id => byId.get(id)!)];
  }

  /** The current pick, then each harness's latest stored picks, newest harness first. */
  function recentRows(all: Group[]): Row[] {
    const available = all.filter(group => !group.locked && !group.unavailable);
    const stored = available.map(group => ({ group, ids: storedRecent(group.provider.id) }));
    const picks: [Group | undefined, string][] = [[all.find(group => group.key === `h:${current.provider}`), current.model],
      ...stored.flatMap(({ group, ids }) => ids.slice(0, 1).map(id => [group, id] as [Group, string])), ...stored.flatMap(({ group, ids }) => ids.slice(1).map(id => [group, id] as [Group, string]))];
    const seen = new Set<string>();
    const rows: Row[] = [];
    for (const [group, id] of picks) {
      const model = group && id !== 'default' ? group.models.find(model => model.id === id) : undefined;
      if (!group || !model || seen.has(`${group.key}|${id}`)) continue;
      seen.add(`${group.key}|${id}`);
      rows.push({ group, model });
    }
    return rows.slice(0, RECENT_LIMIT);
  }

  // ----- Custom ACP agents -----

  const isCustom = (id: ProviderId) => id.startsWith('acp:');

  /** Enabled custom agents whose command resolves join the rail when this picker lists this
   *  computer's known harnesses: the remote flow (`loadProviders` answers another machine) and a
   *  boot-time unknown list never mix them in. Entries the caller already supplies are left alone. */
  function loadCustomClients(): void {
    if (options.loadProviders || !options.customClients) return;
    void options.customClients.list().then(clients => {
      if (closed) return;
      const known = new Set(providers.map(provider => provider.id));
      const added = clients.filter(client => client.enabled && client.resolved && !known.has(client.id as ProviderId));
      if (!added.length) return;
      providers.push(...added.map(client => ({ id: client.id as ProviderId, name: client.displayName, installed: true, path: client.resolved ?? null, version: '', models: [] as ProviderModel[] })));
      renderChoices();
      for (const client of added) void loadCustomCatalog(client.id as ProviderId, false);
    }).catch(() => { /* Custom agents are optional; the built-in harness list stands alone. */ });
  }

  /** Custom catalogs use the explicitly supplied custom-agent transport. */
  async function loadCustomCatalog(id: ProviderId, force: boolean): Promise<void> {
    if (!isCustom(id) || closed || !options.customClients) return;
    const request = Symbol();
    catalogLoading.set(id, request);
    const isCurrent = () => !closed && catalogLoading.get(id) === request;
    catalogErrors.delete(id);
    renderChoices();
    try {
      const models = await options.customClients.loadModels(id, force);
      if (!isCurrent()) return;
      const provider = providers.find(candidate => candidate.id === id);
      if (provider) provider.models = models;
    } catch (reason) {
      if (isCurrent()) catalogErrors.set(id, reason instanceof Error ? reason.message : String(reason));
    } finally {
      if (isCurrent()) { catalogLoading.delete(id); renderChoices(); }
    }
  }

  // ----- Rendering -----

  function teamLogos(team: PickerTeam): string {
    const roster = [...new Set(team.roster?.length ? team.roster : [team.provider])].slice(0, 3);
    return `<span class="model-menu-stack">${roster.map(id => providerLogo(id)).join('')}</span>`;
  }

  /** "lead · N workers": the lead may truncate, the count may not. */
  function teamDetail(detail: string): string {
    const split = detail.lastIndexOf(' · ');
    if (split < 0) return `<span class="model-menu-meta-lead">${escape(detail)}</span>`;
    return `<span class="model-menu-meta-lead">${escape(detail.slice(0, split))}</span><span class="model-menu-meta-count">${escape(detail.slice(split))}</span>`;
  }

  function teamRow(team: PickerTeam): string {
    return `<button type="button" role="option" tabindex="-1" class="model-menu-option model-menu-team${team.selected ? ' model-menu-current' : ''}" data-team="${escape(team.id)}" data-provider="team" data-model="${escape(team.id)}" data-available="true" aria-label="${escape(`Agent team · ${team.name}`)}" title="${escape(`${team.name} · ${team.detail}`)}" ${team.selected ? 'aria-current="true"' : ''}>${teamLogos(team)}<span class="model-menu-name">${escape(team.name)}</span><span class="model-menu-meta">${teamDetail(team.detail)}</span>${team.selected ? icon('check', 'model-menu-check') : ''}</button>`;
  }

  /** The name and endpoint share a column, with context and the current-model check to the right. */
  function modelRow(row: Row, mixed: boolean, query: string): string {
    const { group, model, custom } = row;
    const disabled = group.locked || (group.unavailable && !custom);
    const selected = isCurrent(row);
    const endpoint = custom ? '' : group.endpoints.get(model.id) ?? '';
    const context = model.contextWindow ? tokenCount(model.contextWindow) : '';
    const title = [endpoint, model.contextWindow ? `${context} context` : '', model.description || (model.name !== model.id && model.id !== 'default' ? model.id : '')].filter(Boolean).join(' · ');
    const local = group.provider.id === 'local';
    const builtin = model.localHostBuiltin ?? /^local-(?:mlx|ollama)\//.test(model.id);
    // Older inventory replies include the endpoint labels in a prefixed description.
    const legacy = local && (!model.localRuntime || !model.localHostScope || (!builtin && !model.localHostName))
      ? /^(?:Local )?(Ollama|MLX|OpenAI(?:-compatible)?)(?: · (Local|LAN|External))?(?: · (.+) · [^·]*)?/i.exec(model.description) : null;
    const runtime = local ? model.localRuntime ? { mlx: 'MLX', ollama: 'Ollama', openai: 'OpenAI-compatible' }[model.localRuntime] : legacy?.[1] : undefined;
    const scope = local ? model.localHostScope ? { loopback: 'Local', lan: 'LAN', external: 'External' }[model.localHostScope] : legacy?.[2] : undefined;
    const scopeBadge = scope === 'Local' ? undefined : scope;
    const hostName = local && !builtin ? model.localHostName || legacy?.[3] : undefined;
    const accessible = custom ? `Use "${model.id}" with ${group.name}` : [endpoint || group.name, model.name, runtime, scopeBadge, hostName].filter(Boolean).join(' · ');
    const meta = endpoint || (mixed && !runtime ? group.name : context);
    const badges = [runtime, hostName ? undefined : scopeBadge].filter(Boolean)
      .map(label => `<span class="model-menu-runtime">${escape(label === 'OpenAI-compatible' ? 'OpenAI' : label)}</span>`).join('');
    const name = custom ? `Use “${escape(query)}”` : escape(model.name);
    const nameHtml = `<span class="model-menu-name" title="${custom ? escape(query) : escape(model.name)}">${name}</span>`;
    const label = hostName ? `<span class="model-menu-label">${nameHtml}<span class="model-menu-endpoint">${escape(hostName)}</span></span>` : nameHtml;
    return `<button type="button" role="option" tabindex="-1" class="model-menu-option${hostName ? ' has-endpoint' : ''}${selected ? ' model-menu-current' : ''}${custom ? ' model-menu-custom' : ''}" data-provider="${group.provider.id}" data-model="${escape(model.id)}" data-available="${!disabled}" aria-label="${escape(accessible)}" title="${escape(custom ? accessible : group.failure || title)}" ${selected ? 'aria-current="true"' : ''} ${disabled ? 'aria-disabled="true" disabled' : ''}>${mixed ? providerLogo(group.provider.id, '', group.name) : ''}${label}${meta || badges ? `<span class="model-menu-meta">${badges}${escape(meta)}</span>` : ''}${selected ? icon('check', 'model-menu-check') : custom ? icon('plus', 'model-menu-check') : ''}</button>`;
  }

  function heading(logo: string, name: string, status = ''): string {
    return `<div class="model-menu-group-heading" role="presentation">${logo}<span class="model-menu-group-name">${escape(name)}</span>${status}</div>`;
  }

  function railItem(key: string, logo: string, name: string, count: string, classes: string, selected: boolean, label = name, tip = ''): string {
    return `<button type="button" role="tab" class="model-menu-tab${classes}" data-view="${escape(key)}" aria-selected="${selected}" aria-controls="${uid}-list" aria-label="${escape(label)}" ${tip ? `data-tip="${escape(tip)}"` : `title="${escape(name)}"`} tabindex="${key === view ? 0 : -1}">${logo}<span class="model-menu-tab-label">${escape(name)}</span><span class="model-menu-count">${escape(count)}</span></button>`;
  }

  function renderChoices(preserveScroll = false): void {
    if (closed) return;
    const scrollTop = preserveScroll ? list.scrollTop : 0;
    const focused = document.activeElement instanceof HTMLElement && panel.contains(document.activeElement) ? document.activeElement : null;
    const focusedView = focused?.dataset.view;
    const focusedOption = focused?.matches('.model-menu-option') ? optionKey(focused) : undefined;
    const query = search.value.trim();
    const normalized = query.toLowerCase();
    const all = groups();
    const recent = recentRows(all);
    const hidden = providers.some(provider => !showsInModelPicker(provider.id));
    const railKeys = [...(recent.length ? ['recent'] : []), ...(teams.length ? ['teams'] : []), ...all.map(group => group.key)];
    // Keep the initial harness view while harnesses are loading or unavailable so saved teams cannot hijack it.
    if (!providersStatus && !railKeys.includes(view)) view = railKeys.find(key => key === `h:${current.provider}`) ?? railKeys.find(key => key.startsWith('h:')) ?? railKeys[0] ?? '';
    const matchedTeams = query ? teams.filter(team => includes([team.name, team.detail, 'team'], normalized)) : teams;
    const namedHarness = all.some(group => [group.provider.id, group.provider.name, group.name].some(name => name.toLowerCase() === normalized));
    const hits = new Map<string, Row[]>();
    if (query) for (const group of all) {
      const groupMatches = includes([group.provider.id, group.provider.name, group.name], normalized);
      hits.set(group.key, group.models.filter(model => groupMatches || includes([model.id, model.name, group.endpoints.get(model.id) ?? '', ...(group.provider.id === 'local' ? [model.description] : [])], normalized)).map(model => ({ group, model })));
    }
    const viewed = all.find(group => group.key === view);
    const manual = viewed ?? (view === 'recent' ? all.find(group => group.provider.id === current.provider) : undefined);
    const custom = allowsCustom(manual) ? manual : undefined;
    // While the harness list loads there is nothing to count yet ("Search 0 models, 0 harnesses…").
    search.placeholder = providersStatus === PROVIDERS_LOADING ? 'Loading models…' : custom ? 'Search models or enter a model ID…' : `Search ${all.reduce((count, group) => count + group.models.length, 0)} models, ${all.length} harnesses…`;

    // Rail: a tab per view; while searching it is a hit map.
    const inUse = (key: string) => !teamSelected && key === `h:${current.provider}`;
    let railHtml = '';
    if (recent.length) railHtml += railItem('recent', icon('undo'), 'Recent', '', query ? ' is-dim' : '', !query && view === 'recent');
    if (teams.length) railHtml += railItem('teams', icon('team'), 'Teams', String(query ? matchedTeams.length || '' : teams.length), `${teamSelected ? ' has-current' : ''}${query && !matchedTeams.length ? ' is-dim' : ''}`, !query && view === 'teams', `Teams, ${teams.length}`);
    if (all.length) railHtml += '<div class="model-menu-rail-heading" role="presentation">Harnesses</div>';
    railHtml += all.map(group => {
      const count = query ? hits.get(group.key)!.length : 0;
      const classes = `${inUse(group.key) ? ' has-current' : ''}${group.locked || group.unavailable || (query && !count) ? ' is-dim' : ''}`;
      return railItem(group.key, providerLogo(group.provider.id, '', group.name), group.name, count ? String(count) : '', classes, !query && view === group.key, group.name, group.failure);
    }).join('');
    rail.hidden = !railKeys.length && hidden;
    list.style.gridColumn = rail.hidden ? '1 / -1' : '';
    list.setAttribute('role', rail.hidden ? 'group' : 'listbox');
    if (railHtml !== railMarkup) {
      const focused = rail.contains(document.activeElement);
      rail.innerHTML = railHtml;
      railMarkup = railHtml;
      if (focused) (rail.querySelector<HTMLElement>('[tabindex="0"]') ?? search).focus({ preventScroll: true });
      if (query) rail.querySelector('.model-menu-count:not(:empty)')?.parentElement?.scrollIntoView({ block: 'nearest' });
    }

    // List: the viewed harness, Recent, Teams, or flat search results.
    let markup = '';
    let total = 0;
    if (query) {
      total += matchedTeams.length;
      markup += matchedTeams.map(teamRow).join('');
      const rows = all.flatMap(group => hits.get(group.key)!);
      total += rows.length;
      markup += rows.map(row => modelRow(row, true, query)).join('');
      // An unavailable catalog cannot rule out an ID the harness lets the user type.
      if (custom && !namedHarness && (custom.failure || !custom.models.some(model => [model.id, model.name].some(value => value.toLowerCase() === normalized)))) {
        total++; markup += modelRow({ group: custom, model: fallbackModel(custom.provider.id, query), custom: true }, true, query);
      }
    } else if (view === 'recent') {
      total = recent.length;
      markup = heading(icon('undo'), 'Recent') + recent.map(row => modelRow(row, true, '')).join('');
    } else if (view === 'teams') {
      total = teams.length;
      markup = heading(icon('team'), 'Agent teams', '<span>Lead and workers</span>') + teams.map(teamRow).join('');
    } else {
      const group = all.find(group => group.key === view);
      if (group) {
        const visible = shortList(group.provider.id, group.models);
        total = visible.length;
        const status = group.locked ? '<span>New task required</span>' : group.failure ? `<span data-tip="${escape(group.failure)}">Unavailable</span>` : group.unavailable ? '<span>Unavailable</span>' : `<span data-catalog-loading="${group.provider.id}" hidden>Loading…</span>`;
        markup = heading(providerLogo(group.provider.id, '', group.name), group.name, status);
        if (group.provider.id === 'local' && !group.failure && !catalogLoading.has('local')) {
          if (!teamSelected && current.provider === 'local' && current.model && current.model !== 'default' && !currentModel().model) {
            const fallback = fallbackModel('local', current.model);
            markup += `<p class="model-menu-empty" role="status">${escape(fallback.name)}. ${escape(fallback.description)}</p>`;
          }
          if (!total) markup += '<p class="model-menu-empty">Install a model in Settings → Local Models to get started.</p>';
        }
        markup += visible.map(model => modelRow({ group, model }, false, '')).join('');
        // A custom agent that advertised no models runs on its own default: offer a fresh discovery.
        if (isCustom(group.provider.id) && !group.locked && !group.unavailable && !catalogLoading.has(group.provider.id) && !group.provider.models.some(model => model.id !== 'default')) {
          total++;
          markup += `<button type="button" role="option" tabindex="-1" class="model-menu-option model-menu-refresh" data-refresh-models="${escape(group.provider.id)}" data-available="true" aria-label="Refresh models for ${escape(group.name)}" title="Ask the agent for its models again">${icon('refresh')}<span class="model-menu-name">Refresh models</span></button>`;
        }
      }
    }
    if (providersStatus && (query ? !total : view !== 'teams')) markup = `<button type="button" role="option" tabindex="-1" class="model-menu-option" data-available="false" disabled>${icon('monitor')}<span class="model-menu-name">${escape(providersStatus)}</span></button>`;
    else if (!all.length && hidden) {
      const settingsLink = anchor.closest('.launcher')
        ? 'Open PandaCode Settings → Agents → Providers to show harnesses.'
        : '<button type="button" class="secondary-button" data-action="settings-page" data-id="providers">Open Provider Settings</button>';
      markup += `<div class="model-menu-empty">No harnesses are shown. ${settingsLink}</div>`;
    } else if (!total && !markup.includes('class="model-menu-empty"')) markup = '<p class="model-menu-empty">No matching models.</p>';
    // Loading and saving are in-place updates: retain rows and scroll position.
    const changed = markup !== listMarkup;
    if (changed) { list.innerHTML = markup; listMarkup = markup; }
    // Typing clears the active row even when the list is unchanged; pick one again.
    if (changed || !enabledButtons().some(button => optionKey(button) === activeKey)) {
      const buttons = enabledButtons();
      const next = buttons.find(button => optionKey(button) === activeKey) ?? (query ? buttons[0] : buttons.find(button => button.getAttribute('aria-current') === 'true') ?? buttons[0]);
      setActive(next, !preserveScroll);
    }
    list.querySelectorAll<HTMLElement>('[data-catalog-loading]').forEach(status => { status.hidden = !catalogLoading.has(status.dataset.catalogLoading as ProviderId); });
    updateControls();
    if (focused && !focused.isConnected && (focusedView || focusedOption)) {
      const replacement = focusedView ? rail.querySelector<HTMLElement>(`[data-view="${CSS.escape(focusedView)}"]`)
        : enabledButtons().find(button => optionKey(button) === focusedOption);
      (replacement ?? search).focus({ preventScroll: true });
    }
    position();
    if (preserveScroll && list.scrollTop !== scrollTop) list.scrollTop = scrollTop;
  }

  /** A fade at the rail's bottom edge while more harnesses sit below the fold. */
  function syncRailFade(): void {
    rail.classList.toggle('has-more', rail.scrollTop + rail.clientHeight < rail.scrollHeight - 1);
  }

  function enabledButtons(): HTMLButtonElement[] {
    return [...list.querySelectorAll<HTMLButtonElement>('.model-menu-option:not(:disabled)')];
  }

  function setActive(button?: HTMLButtonElement, reveal = true): void {
    list.querySelectorAll('.model-menu-option').forEach((row, index) => {
      row.id ||= `${uid}-option-${index}`;
      row.setAttribute('aria-selected', String(row === button));
      row.classList.toggle('model-menu-active', row === button);
    });
    if (!button) { activeKey = ''; search.removeAttribute('aria-activedescendant'); return; }
    activeKey = optionKey(button);
    search.setAttribute('aria-activedescendant', button.id);
    if (reveal) button.scrollIntoView({ block: 'nearest' });
  }

  function moveActive(step: number | 'first' | 'last'): void {
    const buttons = enabledButtons();
    if (!buttons.length) return;
    const index = buttons.findIndex(button => optionKey(button) === activeKey);
    const next = step === 'first' ? 0 : step === 'last' ? buttons.length - 1 : index < 0 ? (step > 0 ? 0 : buttons.length - 1) : (index + step + buttons.length) % buttons.length;
    setActive(buttons[next]);
  }

  function showView(key: string, focusTab = false): void {
    view = key;
    activeKey = '';
    if (search.value) search.value = '';
    renderChoices();
    if (focusTab) rail.querySelector<HTMLElement>(`[data-view="${CSS.escape(key)}"]`)?.focus({ preventScroll: true });
    rail.querySelector(`[data-view="${CSS.escape(key)}"]`)?.scrollIntoView({ block: 'nearest' });
  }

  function stepView(step: number | 'first' | 'last', focusTab: boolean): void {
    const keys = [...rail.querySelectorAll<HTMLElement>('[role="tab"]')].map(tab => tab.dataset.view!);
    if (!keys.length) return;
    const index = keys.indexOf(view);
    const next = step === 'first' ? 0 : step === 'last' ? keys.length - 1 : index < 0 ? (step > 0 ? 0 : keys.length - 1) : (index + step + keys.length) % keys.length;
    showView(keys[next], focusTab);
  }

  // ----- Effort -----

  function currentModel(): { provider?: Provider; model?: ProviderModel } {
    const provider = providers.find(provider => provider.id === current.provider);
    return { provider, model: modelChoices(current.provider, provider?.models ?? [], current.model).find(model => model.id === (current.model || 'default')) };
  }

  /** A choice saved earlier that the catalog no longer lists still shows as chosen. */
  function withSaved(choices: Choice[], chosen: string | null): Choice[] {
    return chosen && !choices.some(choice => choice.id === chosen) ? [...choices, { id: chosen, name: chosen, description: '' }] : choices;
  }
  const saved = (kind: Kind) => (kind === 'effort' ? current.reasoningEffort : current.serviceTier) ?? null;
  const chosenOf = (kind: Kind) => pendingChoice?.kind === kind ? pendingChoice.id : saved(kind);

  function segmentRow(kind: Kind, label: string, choices: Choice[], modelDefault?: string | null): string {
    return `<div class="model-menu-effort-row"><span class="model-menu-effort-label" id="${uid}-${kind}">${label}</span><div class="model-menu-effort" data-kind="${kind}" role="radiogroup" aria-labelledby="${uid}-${kind}">${choices.map(choice => `<button type="button" role="radio" data-${kind}="${escape(choice.id)}" title="${escape(choice.description || choice.name)}"${choice.id && choice.id === modelDefault ? ' data-model-default=""' : ''}>${escape(choice.name)}</button>`).join('')}</div></div>`;
  }

  function renderSettings(): void {
    const { provider, model } = currentModel();
    const efforts = withSaved(model?.reasoningEfforts ?? [], chosenOf('effort'));
    const tiers = model?.speedTiers ?? [];
    const modelDefault = model?.defaultReasoningEffort;
    const canSetEffort = Boolean(onEffortSelect && model && efforts.length);
    const canSetSpeed = Boolean(onSpeedSelect && tiers.length) && !teamSelected;
    settings.hidden = !canSetEffort && !canSetSpeed && !teamSelected;
    const disabled = pending || !provider?.installed;
    const defaultEffort = efforts.find(effort => effort.id === modelDefault);
    const choices: Record<Kind, Choice[]> = {
      effort: [{ id: '', name: 'Default', description: `Use the harness's saved setting.${defaultEffort ? ` Reported model default: ${defaultEffort.name}.` : ''}` }, ...efforts],
      speed: [{ id: '', name: 'Standard', description: "The model's standard speed." }, ...withSaved(tiers, chosenOf('speed'))],
    };
    const markup = teamSelected
      ? '<div class="model-menu-effort-row"><span class="model-menu-effort-label">Effort</span><span class="model-menu-effort-note">Set per worker</span></div>'
      : canSetEffort || canSetSpeed ? `${canSetEffort ? segmentRow('effort', 'Effort', choices.effort, modelDefault) : ''}${canSetSpeed ? segmentRow('speed', 'Speed', choices.speed) : ''}<p class="model-menu-effort-hint"></p>` : '';
    const focusedRadio = markup !== settingsKey && settings.contains(document.activeElement)
      ? radioChoice(document.activeElement as HTMLElement) : undefined;
    if (markup !== settingsKey) {
      settings.innerHTML = markup;
      settingsKey = markup;
    }
    settings.querySelectorAll<HTMLElement>('.model-menu-effort').forEach(group => {
      const kind = group.dataset.kind as Kind;
      let selected: HTMLElement | null = null;
      group.querySelectorAll<HTMLButtonElement>('[role="radio"]').forEach(button => {
        const on = button.dataset[kind] === (chosenOf(kind) ?? '');
        if (on) selected = button;
        button.setAttribute('aria-checked', String(on));
        button.classList.toggle('selected', on);
        button.tabIndex = on ? 0 : -1;
        button.disabled = disabled;
      });
      group.setAttribute('aria-disabled', String(disabled));
      trackSegment(group, selected);
    });
    if (focusedRadio) {
      const group = settings.querySelector<HTMLElement>(`[data-kind="${focusedRadio.kind}"]`);
      const radio = group?.querySelector<HTMLElement>(`[data-${focusedRadio.kind}="${CSS.escape(focusedRadio.id ?? '')}"]:not(:disabled)`);
      (radio ?? group?.querySelector<HTMLElement>('.selected:not(:disabled)') ?? search).focus({ preventScroll: true });
    }
    const hint = settings.querySelector<HTMLElement>('.model-menu-effort-hint');
    if (!hint) return;
    const kind: Kind = hoveredChoice?.kind ?? (canSetEffort ? 'effort' : 'speed');
    const shown = hoveredChoice ? hoveredChoice.id : chosenOf(kind);
    const text = choices[kind].find(choice => choice.id === (shown ?? ''))?.description ?? '';
    if (hint.textContent !== text) hint.textContent = text;
  }

  function updateControls(): void {
    panel.setAttribute('aria-busy', String(pending));
    pendingStatus.hidden = !pending;
    list.querySelectorAll<HTMLButtonElement>('.model-menu-option[data-available="true"]').forEach(button => { button.disabled = pending; });
    renderSettings();
  }

  async function saveChoice(kind: Kind, id: string | null): Promise<void> {
    const provider = providers.find(provider => provider.id === current.provider);
    const callback = kind === 'effort' ? onEffortSelect : onSpeedSelect;
    if (pending || closed || !callback || !provider?.installed) return;
    const model = provider.models.find(model => model.id === current.model);
    const supported = (kind === 'effort' ? model?.reasoningEfforts : model?.speedTiers) ?? [];
    if (id !== null && !supported.some(choice => choice.id === id)) {
      if (id === saved(kind)) return;
      error.textContent = kind === 'effort' ? 'This reasoning effort is no longer available. Choose another level.' : 'This speed is no longer available. Choose another speed.';
      error.hidden = false;
      renderSettings();
      return;
    }
    if (id === saved(kind)) { renderSettings(); return; }
    const focused = settings.contains(document.activeElement);
    pending = true;
    pendingChoice = { kind, id };
    error.hidden = true;
    updateControls();
    try {
      await callback(id);
      if (kind === 'effort') current.reasoningEffort = id; else current.serviceTier = id;
    } catch (reason) {
      if (closed) return;
      error.textContent = reason instanceof Error ? reason.message : String(reason);
      error.hidden = false;
    } finally {
      if (!closed) {
        pending = false;
        pendingChoice = undefined;
        updateControls();
        // A disabled control loses focus during the save; leave deliberate navigation alone.
        if (focused && (document.activeElement === document.body || settings.contains(document.activeElement))) (settings.querySelector<HTMLElement>(`[data-kind="${kind}"] .selected`) ?? search).focus({ preventScroll: true });
      }
    }
  }

  /** The segment a radio belongs to and the choice it stands for. */
  function radioChoice(radio: HTMLElement): { kind: Kind; id: string | null } {
    const kind = radio.closest<HTMLElement>('[role="radiogroup"]')!.dataset.kind as Kind;
    return { kind, id: radio.dataset[kind] || null };
  }

  // ----- Selection and events -----

  async function select(button: HTMLButtonElement): Promise<void> {
    if (pending || closed || button.disabled) return;
    // The refresh row re-runs a custom agent's discovery and keeps the picker open.
    if (button.dataset.refreshModels !== undefined) { void loadCustomCatalog(button.dataset.refreshModels as ProviderId, true); return; }
    pending = true;
    error.hidden = true;
    updateControls();
    try {
      if (button.dataset.team) await options.onTeamSelect?.(button.dataset.team);
      else {
        await onSelect(button.dataset.provider as ProviderId, button.dataset.model!);
        rememberRecent(button.dataset.provider as ProviderId, button.dataset.model!);
      }
      close();
    } catch (reason) {
      if (closed) return;
      pending = false;
      error.textContent = reason instanceof Error ? reason.message : String(reason);
      error.hidden = false;
      renderChoices();
      search.focus({ preventScroll: true });
    }
  }

  function onOutside(event: PointerEvent): void {
    const target = event.target as Node | null;
    // The trigger's own click toggles the picker.
    if (target && !panel.contains(target) && !anchor.contains(target)) close(false);
  }

  function onEscape(event: KeyboardEvent): void {
    if (event.key !== 'Escape' || isImeKey(event)) return;
    event.preventDefault();
    event.stopPropagation();
    // The first Esc clears the query; the next closes.
    if (search.value) { search.value = ''; activeKey = ''; renderChoices(); search.focus({ preventScroll: true }); return; }
    close();
  }

  /** Tab cycles search → rail → effort → speed inside the picker and never leaves it. */
  function cycleFocus(back: boolean): void {
    const stops = [search, rail.querySelector<HTMLElement>('[tabindex="0"]'), list.querySelector<HTMLElement>('[data-action="settings-page"]'), ...(settings.hidden ? [] : settings.querySelectorAll<HTMLElement>('.selected:not(:disabled)'))].filter((stop): stop is HTMLElement => Boolean(stop));
    const index = stops.findIndex(stop => stop.contains(document.activeElement));
    stops[(index + (back ? -1 : 1) + stops.length) % stops.length].focus({ preventScroll: true });
  }

  search.addEventListener('input', () => { activeKey = ''; renderChoices(); });
  rail.addEventListener('scroll', syncRailFade, { passive: true });
  rail.addEventListener('click', event => {
    const tab = (event.target as Element).closest<HTMLElement>('[role="tab"]');
    if (tab) { showView(tab.dataset.view!); search.focus({ preventScroll: true }); }
  });
  settings.addEventListener('click', event => {
    const radio = (event.target as Element).closest<HTMLButtonElement>('[role="radio"]');
    if (radio && !radio.disabled) { const { kind, id } = radioChoice(radio); void saveChoice(kind, id); }
  });
  settings.addEventListener('pointerover', event => {
    const radio = (event.target as Element).closest<HTMLElement>('[role="radio"]');
    hoveredChoice = radio ? radioChoice(radio) : undefined;
    renderSettings();
  });
  settings.addEventListener('pointerleave', () => { hoveredChoice = undefined; renderSettings(); });
  list.addEventListener('click', event => {
    const button = (event.target as Element).closest<HTMLButtonElement>('.model-menu-option');
    if (button) void select(button);
  });
  list.addEventListener('keydown', event => {
    const button = (event.target as Element).closest<HTMLButtonElement>('.model-menu-option');
    if (button && button.dataset.refreshModels !== undefined && (event.key === 'Enter' || event.key === ' ') && !isImeKey(event)) { event.preventDefault(); void loadCustomCatalog(button.dataset.refreshModels as ProviderId, true); }
  });
  list.addEventListener('pointermove', event => {
    const button = (event.target as Element).closest<HTMLButtonElement>('.model-menu-option');
    if (button && !pending && !button.disabled && !button.classList.contains('model-menu-active')) setActive(button);
  });
  panel.addEventListener('click', event => {
    if ((event.target as Element).closest('[data-action="settings-page"]')) close(false);
    else event.stopPropagation();
  });
  panel.addEventListener('keydown', event => {
    const target = event.target as HTMLElement;
    const key = event.key;
    if (isImeKey(event)) return;
    if (key === 'Tab') { event.preventDefault(); cycleFocus(event.shiftKey); return; }
    // Typing always goes to search.
    if (target !== search && key.length === 1 && key !== ' ' && !event.metaKey && !event.ctrlKey && !event.altKey) { search.focus({ preventScroll: true }); return; }
    const radio = target.closest<HTMLButtonElement>('[role="radio"]');
    if (radio) {
      const radios = [...radio.closest('[role="radiogroup"]')!.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
      const index = radios.indexOf(radio);
      const next = key === 'ArrowRight' || key === 'ArrowDown' ? Math.min(radios.length - 1, index + 1) : key === 'ArrowLeft' || key === 'ArrowUp' ? Math.max(0, index - 1) : key === 'Home' ? 0 : key === 'End' ? radios.length - 1 : -1;
      if (next < 0) return;
      event.preventDefault();
      if (pending || radio.disabled) return;
      radios[next].focus({ preventScroll: true });
      const { kind, id } = radioChoice(radios[next]);
      void saveChoice(kind, id);
      return;
    }
    if (target.closest('[role="tab"]')) {
      const step = key === 'ArrowDown' ? 1 : key === 'ArrowUp' ? -1 : key === 'Home' ? 'first' : key === 'End' ? 'last' : null;
      if (step !== null) { event.preventDefault(); stepView(step, true); }
      else if (key === 'Enter' || key === 'ArrowRight') { event.preventDefault(); search.focus({ preventScroll: true }); }
      return;
    }
    if (target !== search) return;
    if (key === 'ArrowDown' || key === 'ArrowUp') { event.preventDefault(); moveActive(key === 'ArrowDown' ? 1 : -1); }
    else if (key === 'Home' || key === 'End') { event.preventDefault(); moveActive(key === 'Home' ? 'first' : 'last'); }
    else if ((key === 'ArrowLeft' || key === 'ArrowRight') && !search.value) { event.preventDefault(); stepView(key === 'ArrowRight' ? 1 : -1, false); }
    else if (key === 'Enter') {
      event.preventDefault();
      const button = enabledButtons().find(button => optionKey(button) === activeKey);
      if (button) void select(button);
    }
  });

  anchor.setAttribute('aria-expanded', 'true');
  // Keep a picker opened from a modal inside that modal's interactive top layer.
  (anchor.closest('dialog[open]') ?? document.body).append(panel);
  renderChoices();
  showPopover(panel, anchor);
  search.focus({ preventScroll: true });
  rail.querySelector('[tabindex="0"]')?.scrollIntoView({ block: 'nearest' });
  document.addEventListener('pointerdown', onOutside, true);
  document.addEventListener('keydown', onEscape, true);
  window.addEventListener('resize', schedulePosition);
  window.addEventListener('scroll', schedulePosition, true);
  window.visualViewport?.addEventListener('resize', schedulePosition);
  window.visualViewport?.addEventListener('scroll', schedulePosition);
  function loadCatalog(provider: Provider, preserveScroll = false): void {
    if (!loadModels) return;
    const id = provider.id;
    const request = Symbol();
    catalogErrors.delete(id);
    catalogLoading.set(id, request);
    const isCurrent = () => !closed && catalogLoading.get(id) === request;
    void Promise.resolve().then(() => loadModels(id)).then(models => {
      if (!isCurrent()) return;
      provider.models = models;
      if (id === 'local' && models.length) provider.installed = true;
    }).catch(reason => {
      if (isCurrent()) catalogErrors.set(id, reason instanceof Error ? reason.message : String(reason ?? ''));
    }).finally(() => {
      if (!isCurrent()) return;
      catalogLoading.delete(id);
      renderChoices(preserveScroll);
    });
  }
  function loadCatalogs(): void {
    for (const provider of providers) {
      if (!showsInModelPicker(provider.id) || (!provider.installed && provider.id !== 'local') || (!canSwitchProvider && provider.id !== current.provider)) continue;
      loadCatalog(provider);
    }
    renderChoices();
  }
  if (options.loadProviders) {
    void options.loadProviders().then(found => {
      if (closed) return;
      providers = availableProviders(found);
      providersStatus = providers.length ? '' : 'No harnesses on this computer';
      loadCatalogs();
      rail.querySelector('[tabindex="0"]')?.scrollIntoView({ block: 'nearest' });
    }).catch(failure => {
      if (closed) return;
      providersStatus = failure instanceof Error ? failure.message : String(failure);
      renderChoices();
    });
  } else loadCatalogs();
  loadCustomClients();
  return Object.assign(() => close(), {
    refresh: () => renderChoices(),
    refreshLocal() {
      if (closed || options.loadProviders || (!canSwitchProvider && current.provider !== 'local')) return;
      const local = providers.find(provider => provider.id === 'local');
      if (!local) return;
      loadCatalog(local, true);
      renderChoices(true);
    },
  });
}
