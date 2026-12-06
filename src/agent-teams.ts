/* Settings → Agents: the classic Team setup switch and named agent teams. A team is a name,
 * the models it may orchestrate and the one that leads; it appears in the model picker. */
import './agent-teams.css';
import type { TeamLibrary, TeamProfile } from './architect-types';
import { escape, icon, isImeKey } from './dom';
import { modelChoices } from './model-catalog';
import { providerLogo } from './provider-logos';
import { classicTeamSetup, modelKey, namedTeams, namedTeamSetup, setClassicTeamSetup, teamDetail, TEAM_MODELS_MAX, type TeamModel } from './team-mode';
import type { Provider, ProviderId, ProviderModel } from './types';

const TEAM_FULL = `${TEAM_MODELS_MAX} models is the limit, to keep the lead's prompt short.`;

export interface AgentTeamsOptions {
  providers: Provider[];
  loadModels(provider: ProviderId): Promise<ProviderModel[]>;
  call<T>(command: string, args?: Record<string, unknown>): Promise<T>;
}

export function mountAgentTeams(host: HTMLElement, options: AgentTeamsOptions): () => void {
  host.innerHTML = `<div class="settings-group agent-teams">
    <div class="setting-row"><div><strong>Classic team setup</strong><small>Team opens Architect & workers.</small></div><input type="checkbox" class="settings-switch" aria-label="Classic team setup" ${classicTeamSetup() ? 'checked' : ''}></div>
    <div class="setting-row"><div><strong>Agent teams</strong><small>Pick one in the model picker.</small></div><button type="button" class="secondary-button agent-team-new">${icon('plus')}New team</button></div>
    <div class="setting-row"><div><strong>Lead guidance</strong><small>Added to the architect's built-in rules for every team.</small></div><button type="button" class="secondary-button agent-guidance-save">Save</button></div>
    <div class="agent-guidance-row"><textarea class="agent-guidance" aria-label="Lead guidance" rows="3" spellcheck="false" placeholder="Leave empty for the built-in rules. For example: you only lead; never edit files yourself."></textarea></div>
    <p class="agent-guidance-status" role="status" hidden></p>
    <ul class="agent-team-list" aria-label="Agent teams"></ul>
    <form class="agent-team-editor" aria-label="Agent team" hidden>
      <label class="agent-team-field"><span>Team name</span><input type="text" maxlength="80" autocomplete="off" spellcheck="false" aria-label="Team name" placeholder="Reviewers"></label>
      <input type="search" class="agent-team-filter" aria-label="Filter models" placeholder="Filter models…" autocomplete="off" spellcheck="false">
      <div class="agent-team-models" role="group" aria-label="Team models"><p class="agent-team-loading" role="status">Loading models…</p></div>
      <label class="agent-team-field" hidden><span>Lead effort</span><select class="agent-team-lead-effort" aria-label="Lead effort"></select></label>
      <section class="agent-team-env" aria-label="Team environment" hidden>
        <h4 class="agent-team-env-title">Environment variables</h4>
        <p class="agent-team-env-note">Added to every harness this team starts, after the provider's own variables. Values are saved on this computer and never shown again.</p>
        <label class="agent-team-env-global"><input type="checkbox" class="agent-team-use-global"> Use global environment variables</label>
        <div class="agent-team-env-list" aria-label="Saved team variables"></div>
        <div class="agent-team-env-row"><input class="agent-team-env-name" aria-label="Variable name" placeholder="NAME" maxlength="128" autocomplete="off" spellcheck="false"><input class="agent-team-env-value" aria-label="Variable value" placeholder="value" maxlength="4096" autocomplete="off" spellcheck="false"><button type="button" class="secondary-button agent-team-env-add">Add</button></div>
      </section>
      <div class="agent-team-actions"><span class="agent-team-count" aria-live="polite"></span><button type="button" class="secondary-button agent-team-cancel">Cancel</button><button type="submit" class="primary-button">Save team</button></div>
    </form>
    <p class="agent-team-error" role="alert" hidden></p>
  </div>`;
  const classic = host.querySelector<HTMLInputElement>('.settings-switch')!;
  const list = host.querySelector<HTMLUListElement>('.agent-team-list')!;
  const create = host.querySelector<HTMLButtonElement>('.agent-team-new')!;
  const editor = host.querySelector<HTMLFormElement>('.agent-team-editor')!;
  const name = editor.querySelector<HTMLInputElement>('input[type=text]')!;
  const filter = editor.querySelector<HTMLInputElement>('.agent-team-filter')!;
  const models = editor.querySelector<HTMLElement>('.agent-team-models')!;
  const loading = models.querySelector<HTMLElement>('.agent-team-loading')!;
  const count = editor.querySelector<HTMLElement>('.agent-team-count')!;
  const leadEffort = editor.querySelector<HTMLSelectElement>('.agent-team-lead-effort')!;
  const envSection = editor.querySelector<HTMLElement>('.agent-team-env')!;
  const envList = editor.querySelector<HTMLElement>('.agent-team-env-list')!;
  const envGlobal = editor.querySelector<HTMLInputElement>('.agent-team-use-global')!;
  const envName = editor.querySelector<HTMLInputElement>('.agent-team-env-name')!;
  const envValue = editor.querySelector<HTMLInputElement>('.agent-team-env-value')!;
  const error = host.querySelector<HTMLElement>('.agent-team-error')!;
  const guidance = host.querySelector<HTMLTextAreaElement>('.agent-guidance')!;
  const guidanceSave = host.querySelector<HTMLButtonElement>('.agent-guidance-save')!;
  const guidanceStatus = host.querySelector<HTMLElement>('.agent-guidance-status')!;
  let guidanceEdited = false;
  const harnessName = (id: ProviderId) => options.providers.find(provider => provider.id === id)?.name ?? id;
  let library: TeamLibrary | null = null, editing: TeamProfile | null = null, leadSelected = '', disposed = false, busy = false;

  const showError = (cause: unknown) => { error.textContent = cause instanceof Error ? cause.message : String(cause); error.hidden = false; };
  function renderList(): void {
    const teams = library ? namedTeams(library) : [];
    list.hidden = !teams.length;
    list.innerHTML = teams.map(team => `<li class="agent-team-row" data-id="${escape(team.id)}"><span class="provider-small ${team.setup.architect.provider}">${providerLogo(team.setup.architect.provider)}</span><span class="agent-team-name"><strong>${escape(team.name)}</strong><small>${escape(teamDetail(team, harnessName))}</small></span><button type="button" class="secondary-button" data-team-edit aria-label="Edit ${escape(team.name)}">Edit</button><button type="button" class="icon-button" data-team-delete aria-label="Delete ${escape(team.name)}" title="Delete team">${icon('close')}</button></li>`).join('');
  }
  async function refresh(): Promise<void> {
    try {
      library = await options.call<TeamLibrary>('architect_profiles');
      if (disposed) return;
      if (!guidanceEdited) guidance.value = library.leadGuidance ?? '';
      renderList();
    } catch (cause) { if (!disposed) showError(cause); }
  }

  const installed = options.providers.filter(provider => provider.installed);
  const catalogs = new Map(installed.map(provider => [provider.id, provider.models]));
  const providerOrder = installed.map(provider => provider.id);
  type ModelRow = {
    element: HTMLElement;
    model: TeamModel;
    search: string;
    hidden: boolean;
    box: HTMLInputElement;
    radio: HTMLInputElement;
    effort?: HTMLSelectElement;
  };
  const rows = new Map<string, ModelRow>();
  const groups = new Map<ProviderId, { element: HTMLElement; rows: ModelRow[] }>();
  let pending = installed.length;
  let discoveryStarted = false;
  let draft = 0;

  function updateLoading(): void {
    loading.hidden = [...groups.values()].some(group => !group.element.hidden);
    if (loading.hidden) return;
    const message = pending ? 'Loading models…' : rows.size ? 'No matching models.' : 'No installed agents report models yet.';
    if (loading.textContent !== message) loading.textContent = message;
  }
  function discoverModels(): void {
    if (discoveryStarted) return;
    discoveryStarted = true;
    for (const provider of installed) {
      void (async () => {
        try {
          const catalog = await options.loadModels(provider.id);
          if (!disposed) {
            catalogs.set(provider.id, catalog);
            if (!editor.hidden) {
              renderProvider(provider.id);
              sync();
            }
          }
        } catch {} finally {
          pending--;
          if (!disposed && !editor.hidden) updateLoading();
        }
      })();
    }
  }
  function setEfforts(select: HTMLSelectElement, model: TeamModel | undefined, current: string): void {
    const efforts = model?.efforts ?? [];
    const choices = [new Option('Default effort', ''), ...efforts.map(effort => new Option(effort.name, effort.id))];
    if (current && !efforts.some(effort => effort.id === current)) choices.push(new Option(current, current));
    if (choices.length !== select.length || choices.some((option, index) => {
      const existing = select.options[index];
      return option.value !== existing.value || option.text !== existing.text;
    })) select.replaceChildren(...choices);
    select.value = current;
  }
  function filterGroup(group: { element: HTMLElement; rows: ModelRow[] }, query: string): void {
    let anyVisible = false;
    for (const row of group.rows) {
      const hidden = query !== '' && !row.search.includes(query);
      if (row.hidden !== hidden) row.element.hidden = row.hidden = hidden;
      if (!hidden) anyVisible = true;
    }
    if (group.element.hidden === anyVisible) group.element.hidden = !anyVisible;
  }
  const filterQuery = () => filter.value.trim().toLowerCase();

  function renderProvider(provider: ProviderId): void {
    const saved = new Map((editing?.setup.config.workers ?? []).filter(worker => worker.provider === provider)
      .map(worker => [modelKey(worker), worker]));
    const harness = harnessName(provider);
    const catalog = catalogs.get(provider);
    const choices = new Map<string, TeamModel>();
    if (catalog) {
      for (const model of modelChoices(provider, catalog)) {
        const choice = { provider, harness, model: model.id, name: model.name, efforts: model.reasoningEfforts };
        choices.set(modelKey(choice), choice);
      }
    }
    for (const [key, worker] of saved) {
      if (!choices.has(key)) choices.set(key, { provider, harness, model: worker.model, name: worker.name.split(' · ')[0] });
    }
    if (!choices.size) return;
    let group = groups.get(provider);
    if (!group) {
      const element = document.createElement('section');
      element.setAttribute('aria-label', harness);
      element.innerHTML = `<h4>${providerLogo(provider)}${escape(harness)}</h4>`;
      const index = providerOrder.indexOf(provider);
      const next = index < 0 ? undefined : providerOrder.slice(index + 1).find(id => groups.has(id));
      models.insertBefore(element, next ? groups.get(next)!.element : loading);
      group = { element, rows: [] };
      groups.set(provider, group);
    }
    group.rows = group.rows.filter(row => {
      const key = row.box.value;
      if (choices.has(key) || row.box.checked) return true;
      if (row.element.contains(document.activeElement)) filter.focus({ preventScroll: true });
      rows.delete(key);
      row.element.remove();
      return false;
    });
    const newRows = [...choices].filter(([key]) => !rows.has(key));
    const previousLast = group.element.lastElementChild!;
    group.element.insertAdjacentHTML('beforeend', newRows.map(([key]) => `<div class="agent-team-model" data-key="${escape(key)}"><label><input type="checkbox" value="${escape(key)}"><span></span></label><label class="agent-team-lead"><input type="radio" name="agent-team-lead" value="${escape(key)}"><span>Lead</span></label></div>`).join(''));
    let element = previousLast.nextElementSibling as HTMLElement;
    for (const [key, model] of newRows) {
      const box = element.querySelector<HTMLInputElement>('input[type=checkbox]')!;
      const radio = element.querySelector<HTMLInputElement>('input[type=radio]')!;
      box.checked = saved.has(key);
      radio.checked = box.checked && Boolean(editing && key === modelKey(editing.setup.architect));
      const row = { element, model, search: '', hidden: false, box, radio };
      rows.set(key, row);
      group.rows.push(row);
      element = element.nextElementSibling as HTMLElement;
    }
    for (const [key, model] of choices) {
      const row = rows.get(key)!;
      const label = `${model.name} · ${harness}`;
      const search = `${label} ${model.model}`.toLowerCase();
      const current = row.effort?.value ?? saved.get(key)?.reasoningEffort ?? '';
      row.model = { ...model, efforts: model.efforts?.length ? model.efforts : row.model.efforts, reasoningEffort: current || null };
      row.search = search;
      const text = row.box.nextElementSibling!;
      if (text.textContent !== model.name) text.textContent = model.name;
      row.box.setAttribute('aria-label', `Include ${label}`);
      row.radio.setAttribute('aria-label', `${label} leads`);
      if (row.model.efforts?.length) {
        if (!row.effort) {
          row.element.insertAdjacentHTML('beforeend', '<select class="agent-team-effort"></select>');
          row.effort = row.element.querySelector<HTMLSelectElement>('select')!;
        }
        row.effort.setAttribute('aria-label', `Worker effort for ${label}`);
        setEfforts(row.effort, row.model, current);
      }
    }
    filterGroup(group, filterQuery());
  }

  const checked = () => [...models.querySelectorAll<HTMLInputElement>('input[type=checkbox]:checked')];
  /** Only included models can lead; the first one leads until another is chosen. */
  function sync(): void {
    const included = checked();
    for (const { element, box, radio, effort } of rows.values()) {
      radio.disabled = !box.checked;
      if (!box.checked) radio.checked = false;
      box.disabled = !box.checked && included.length >= TEAM_MODELS_MAX;
      element.title = box.disabled ? TEAM_FULL : '';
      if (effort) effort.disabled = !box.checked;
    }
    if (included.length && !models.querySelector('input[type=radio]:checked')) rows.get(included[0].value)!.radio.checked = true;
    const lead = models.querySelector<HTMLInputElement>('input[type=radio]:checked')?.value ?? '';
    const leadModel = rows.get(lead)?.model;
    // The lead's effort applies to the lead only; its worker entry keeps the row's effort.
    setEfforts(leadEffort, leadModel, lead === leadSelected ? leadEffort.value : '');
    leadSelected = lead;
    leadEffort.parentElement!.hidden = !leadModel?.efforts?.length;
    count.textContent = included.length >= TEAM_MODELS_MAX ? TEAM_FULL : included.length ? `${included.length} model${included.length === 1 ? '' : 's'}` : 'Choose models';
  }
  function applyFilter(): void {
    const query = filterQuery();
    for (const group of groups.values()) filterGroup(group, query);
    updateLoading();
  }
  function openEditor(profile: TeamProfile | null): void {
    draft++;
    editing = profile; error.hidden = true;
    editor.hidden = false; create.hidden = true;
    name.value = profile?.name ?? ''; filter.value = '';
    name.focus();
    renderEnvironment();
    rows.clear();
    groups.clear();
    models.replaceChildren(loading);
    leadSelected = profile ? modelKey(profile.setup.architect) : '';
    setEfforts(leadEffort, undefined, profile?.setup.architect.reasoningEffort ?? '');
    const providers = new Set([...providerOrder, ...(profile?.setup.config.workers ?? []).map(worker => worker.provider)]);
    for (const provider of providers) renderProvider(provider);
    models.scrollTop = 0;
    sync();
    updateLoading();
    discoverModels();
  }
  /** The edited profile as the latest library holds it, after an environment write. */
  const currentEditing = (): TeamProfile | null => editing && library ? namedTeams(library).find(profile => profile.id === editing!.id) ?? null : null;
  /** The saved variables' names only; the values stay on this computer. */
  function renderEnvironment(): void {
    envSection.hidden = !editing;
    if (!editing) return;
    envGlobal.checked = editing.useGlobalEnvironment !== false;
    envList.replaceChildren(...editing.environmentNames.map(variable => {
      const row = document.createElement('span');
      row.className = 'agent-team-env-var';
      row.innerHTML = `<code>${escape(variable)}</code><button type="button" class="secondary-button" data-remove-env="${escape(variable)}" aria-label="Remove ${escape(variable)}">Remove</button>`;
      return row;
    }));
  }
  /** One environment write, then the fresh names-only list. False keeps the user's input. */
  async function saveEnvironment(operation: () => Promise<unknown>): Promise<boolean> {
    if (busy || !editing) return false;
    busy = true; error.hidden = true;
    try {
      await operation();
      await refresh();
      editing = currentEditing();
      if (disposed) return false;
      renderEnvironment();
      return true;
    } catch (cause) { if (!disposed) showError(cause); return false; }
    finally { busy = false; }
  }
  const submitEnvironment = (): void => {
    const variable = envName.value.trim();
    if (!variable) { envName.focus(); return; }
    const value = envValue.value;
    void saveEnvironment(() => options.call('architect_set_team_environment_variable', { profileId: editing!.id, name: variable, value })).then(saved => {
      if (saved) { envName.value = ''; envValue.value = ''; envName.focus(); }
    });
  };
  function closeEditor(): void { draft++; editor.hidden = true; create.hidden = false; editing = null; }
  async function save(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    if (busy) return;
    const teamName = name.value.trim();
    const included = checked().map((box): TeamModel => {
      const { model, effort } = rows.get(box.value)!;
      return { ...model, reasoningEffort: effort ? effort.value || null : model.reasoningEffort ?? null };
    });
    const leadKey = models.querySelector<HTMLInputElement>('input[type=radio]:checked')?.value;
    const leadModel = included.find(model => modelKey(model) === leadKey);
    const lead = leadModel && { ...leadModel, reasoningEffort: leadEffort.value || null };
    if (!teamName) { showError(new Error('Give this team a name.')); name.focus(); return; }
    if (!included.length || !lead) { showError(new Error('Choose at least one model for this team.')); return; }
    const savingDraft = draft;
    busy = true; error.hidden = true;
    try {
      const setup = namedTeamSetup(teamName, lead, included, editing?.setup.config ?? library?.lastSetup?.config);
      library = await options.call<TeamLibrary>('architect_save_profile', { id: editing?.id ?? null, name: teamName, setup });
      if (disposed) return;
      renderList();
      if (draft === savingDraft) { closeEditor(); create.focus(); }
    } catch (cause) { if (!disposed && draft === savingDraft) showError(cause); }
    finally { busy = false; }
  }
  async function remove(id: string): Promise<void> {
    if (busy) return;
    busy = true; error.hidden = true;
    try { library = await options.call<TeamLibrary>('architect_delete_profile', { id }); if (!disposed) { renderList(); create.focus(); } }
    catch (cause) { if (!disposed) showError(cause); }
    finally { busy = false; }
  }

  classic.addEventListener('change', () => setClassicTeamSetup(classic.checked));
  create.addEventListener('click', () => openEditor(null));
  editor.querySelector('.agent-team-cancel')!.addEventListener('click', () => { closeEditor(); create.focus(); });
  editor.addEventListener('submit', event => void save(event));
  models.addEventListener('change', sync);
  filter.addEventListener('input', applyFilter);
  envList.addEventListener('click', event => {
    const target = event.target instanceof Element ? event.target.closest<HTMLElement>('button') : null;
    const variable = target?.dataset.removeEnv;
    if (variable) void saveEnvironment(() => options.call('architect_remove_team_environment_variable', { profileId: editing!.id, name: variable }));
  });
  envGlobal.addEventListener('change', () => {
    const useGlobal = envGlobal.checked;
    void saveEnvironment(() => options.call('architect_set_team_use_global_environment', { profileId: editing!.id, useGlobalEnvironment: useGlobal })).then(saved => { if (!saved) envGlobal.checked = !useGlobal; });
  });
  envSection.addEventListener('click', event => {
    if (event.target instanceof Element && event.target.closest('.agent-team-env-add')) submitEnvironment();
  });
  envSection.addEventListener('keydown', event => {
    if (event.key === 'Enter' && !isImeKey(event) && event.target instanceof Element && (event.target as HTMLElement).matches('.agent-team-env-name,.agent-team-env-value')) { event.preventDefault(); submitEnvironment(); }
  });
  editor.addEventListener('keydown', event => {
    // Escape closes the editor, not the Settings dialog around it.
    if (event.key === 'Escape' && !isImeKey(event)) { event.preventDefault(); event.stopPropagation(); closeEditor(); create.focus(); }
  });
  list.addEventListener('click', event => {
    const target = event.target instanceof Element ? event.target : null;
    const id = target?.closest<HTMLElement>('.agent-team-row')?.dataset.id;
    const team = id && library ? namedTeams(library).find(profile => profile.id === id) : undefined;
    if (!team) return;
    if (target!.closest('[data-team-edit]')) openEditor(team);
    else if (target!.closest('[data-team-delete]')) void remove(team.id);
  });
  guidance.addEventListener('input', () => { guidanceEdited = true; guidanceStatus.hidden = true; });
  guidanceSave.addEventListener('click', () => {
    if (busy) return;
    busy = true; error.hidden = true; guidanceSave.disabled = true;
    const wanted = guidance.value.trim();
    void (async () => {
      try {
        library = await options.call<TeamLibrary>('architect_set_lead_guidance', { guidance: wanted || null });
        if (disposed) return;
        guidanceEdited = false; guidance.value = library.leadGuidance ?? '';
        guidanceStatus.textContent = wanted ? 'Lead guidance saved. Every team follows it from its next turn.' : 'Lead guidance cleared. Teams use the built-in rules.';
        guidanceStatus.hidden = false;
      } catch (cause) { if (!disposed) showError(cause); }
      finally { busy = false; if (!disposed) guidanceSave.disabled = false; }
    })();
  });
  void refresh();
  return () => { disposed = true; host.replaceChildren(); };
}
