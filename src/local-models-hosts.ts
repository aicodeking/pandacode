import { escape, icon, isImeKey, morph } from './dom';
import { errorText } from './error-text';
import { defaultHostPorts, externalHostApiKeyError, localHostCapacity, localHostStatus, localHostVramMaxGb, validateHostUrlInput } from './local-models-catalog';
import type { EndpointScope, LocalHostInfo, LocalHostInput, LocalHostTestResult, LocalRuntime } from './local-models-types';

export const localRuntimeLabels: Record<LocalRuntime, string> = { mlx: 'MLX', ollama: 'Ollama', openai: 'OpenAI' };
const scopeLabels: Record<EndpointScope, string> = { loopback: 'Local', lan: 'LAN', external: 'External' };
const modelCount = (count: number) => `${count} ${count === 1 ? 'model' : 'models'}`;
const latency = (ms: number | null) => ms == null ? '' : `${Math.round(ms)} ms`;
const message = (cause: unknown) => errorText(cause, 'An unexpected error occurred.');
const unattendedNotice = 'Ollama cannot enforce local-only dispatch on the server. Enable only for a host you trust.';

interface LocalModelsHostsOptions {
  test(args: { hostId: string } | { input: LocalHostInput; hostId?: string; originHostId?: string }): Promise<LocalHostTestResult>;
  save(input: LocalHostInput): Promise<LocalHostInfo>;
  remove(id: string): Promise<unknown>;
  refresh(probeHostId?: string): Promise<void>;
}

function hostInput(host: LocalHostInfo): LocalHostInput {
  const { id, name, runtime, url, enabled, hardwareRamGb, hardwareVramGb, hardwareBandwidthGbs, allowUnattendedOllama } = host;
  return { id, name, runtime, url, enabled, hardwareRamGb, hardwareVramGb, hardwareBandwidthGbs, allowUnattendedOllama };
}

function testMessage(result: LocalHostTestResult): string {
  if (!result.ok) return [result.error || 'Could not connect to this host.', result.warning].filter(Boolean).join(' ');
  return ['Connected', latency(result.latencyMs), result.version, modelCount(result.installedModels.length),
    `${result.loadedModels.length} loaded`, result.warning].filter(Boolean).join(' · ');
}

interface HostFeedback { text: string; error: boolean }

function rowHtml(host: LocalHostInfo, busy: boolean, confirming: boolean, feedback?: HostFeedback): string {
  const status = localHostStatus(host);
  const tone = status === 'Connected' ? ' ds-success' : status === 'Offline' ? ' ds-danger' : '';
  const detail = [status, status === 'Connected' ? latency(host.latencyMs) : null,
    modelCount(host.installedModelCount), `${host.loadedModelCount} loaded`].filter(Boolean).join(' · ');
  return `<div class="lm-host-item" role="listitem" data-id="${escape(host.id)}">
    <div class="ds-row lm-host-row">
      <div class="ds-row-main">
        <div class="lm-inline">
          <strong class="ds-row-title">${escape(host.name)}</strong>
          <span class="ds-chip ds-chip-text">${scopeLabels[host.scope]}</span>
          <span class="ds-chip ds-chip-text">${localRuntimeLabels[host.runtime]}</span>
        </div>
        <code class="lm-host-url">${escape(host.url)}</code>
        <div class="lm-inline lm-meta">
          <span class="lm-inline lm-status"><span class="ds-dot${tone}" aria-hidden="true"></span><span>${detail}</span></span>
        </div>
      </div>
      <div class="lm-actions">
        ${confirming ? `<button type="button" class="ds-btn lm-danger" data-lm-host-action="confirm-remove" aria-disabled="${busy}">Confirm remove</button>
          <button type="button" class="ds-btn" data-lm-host-action="cancel-remove" aria-disabled="${busy}">Cancel</button>`
          : `<button type="button" class="ds-btn" data-lm-host-action="test" aria-disabled="${busy}">Test</button>
          <button type="button" class="ds-btn" data-lm-host-action="edit" aria-disabled="${busy}">Edit</button>
          ${host.builtin ? '' : `<button type="button" class="ds-btn" data-lm-host-action="remove" aria-disabled="${busy}">Remove</button>`}`}
        <input type="checkbox" class="ds-toggle" role="switch" data-lm-host-enable aria-label="Enable ${escape(host.name)}"${host.enabled ? ' checked' : ''} aria-disabled="${busy}">
      </div>
    </div>
    <p class="lm-host-feedback lm-meta${feedback?.error ? ' lm-danger' : ''}" role="status">${escape(feedback?.text ?? '')}</p>
    ${host.warning || (!feedback && host.enabled && host.lastError) ? `<p class="lm-host-feedback lm-meta">${escape(host.warning || host.lastError)}</p>` : ''}
  </div>`;
}

const hostForm = `<form class="ds-card-inner lm-host-form" hidden>
  <h4 data-lm-host-form-title>Connect LAN computer</h4>
  <div class="lm-host-fields">
    <label>Name<input class="lm-field" name="name" maxlength="100" placeholder="Mac Studio · Office" autocomplete="off" required></label>
    <label>Runtime<select class="lm-field" name="runtime"><option value="ollama">Ollama</option><option value="mlx">MLX</option><option value="openai">OpenAI-Compatible</option></select></label>
    <label class="lm-host-wide">Host IP / URL<input class="lm-field" name="url" inputmode="url" autocapitalize="off" autocomplete="off" spellcheck="false" required></label>
    <p class="lm-host-wide lm-meta" data-lm-url-feedback aria-live="polite"></p>
    <label hidden>System RAM (GB, optional)<input class="lm-field" name="hardwareRamGb" type="number" min="${localHostCapacity.min}" max="${localHostCapacity.max}" step="any" inputmode="decimal"></label>
    <label hidden>GPU VRAM (GB)<input class="lm-field" name="hardwareVramGb" type="number" min="1" max="${localHostVramMaxGb}" step="1" inputmode="numeric"></label>
    <label class="lm-host-wide" hidden>Bandwidth (GB/s, optional)<input class="lm-field" name="hardwareBandwidthGbs" type="number" min="${localHostCapacity.min}" max="${localHostCapacity.max}" step="any" inputmode="decimal"></label>
    <p class="lm-host-wide lm-meta" data-lm-vram-note hidden>Leave GPU VRAM blank for unified memory (Apple Silicon). Enter the dedicated VRAM for a discrete GPU, such as 24 GB.</p>
    <label class="lm-inline lm-host-wide" hidden><input type="checkbox" name="allowUnattendedOllama">Allow unattended Ollama runs (workers &amp; headless)</label>
    <p class="lm-host-wide lm-meta" data-lm-unattended-note hidden></p>
    <label class="lm-host-wide"><span>API key <span class="lm-meta">(optional)</span></span><input class="lm-field" name="apiKey" type="password" autocomplete="off" spellcheck="false"></label>
    <p class="lm-host-wide lm-meta" data-lm-key-note>API keys are stored in native secure storage.</p>
    <label class="lm-inline lm-host-wide" data-lm-clear-api hidden><input type="checkbox" name="clearApiKey">Remove saved API key</label>
  </div>
  <div class="lm-actions">
    <button type="button" class="ds-btn" data-lm-test-draft>Test connection</button>
    <button type="submit" class="ds-btn-primary" data-lm-save-host>Save host</button>
    <button type="button" class="ds-btn" data-lm-close-host>Cancel</button>
  </div>
  <p class="lm-meta" data-lm-form-feedback role="status"></p>
</form>`;

let hostFormSequence = 0;

export function mountLocalModelsHosts(section: HTMLElement, options: LocalModelsHostsOptions) {
  const formId = `local-models-host-form-${++hostFormSequence}`;
  section.innerHTML = `<header class="ds-section-head lm-section-head">
    <h3>Local &amp; LAN Endpoints</h3>
    <button type="button" class="ds-btn" data-lm-connect aria-controls="${formId}" aria-expanded="false">${icon('plus')} Connect LAN computer</button>
  </header>
  <div class="ds-card-inner" data-lm-host-warning hidden>
    <div class="ds-row lm-split">
      <p class="lm-meta lm-warning" role="alert"></p>
      <button type="button" class="ds-btn" data-lm-dismiss-host-warning>Dismiss</button>
    </div>
  </div>
  ${hostForm}
  <div class="ds-card-inner lm-host-list" role="list" aria-label="Local and LAN endpoints">
    <p class="lm-empty" role="listitem">Loading endpoints…</p>
  </div>`;
  const list = section.querySelector<HTMLElement>('.lm-host-list')!;
  const connect = section.querySelector<HTMLButtonElement>('[data-lm-connect]')!;
  const warning = section.querySelector<HTMLElement>('[data-lm-host-warning]')!;
  const warningText = warning.querySelector<HTMLElement>('[role="alert"]')!;
  const dismissWarning = warning.querySelector<HTMLButtonElement>('[data-lm-dismiss-host-warning]')!;
  const form = section.querySelector<HTMLFormElement>('.lm-host-form')!;
  form.id = formId;
  const name = form.querySelector<HTMLInputElement>('[name="name"]')!;
  const url = form.querySelector<HTMLInputElement>('[name="url"]')!;
  const runtime = form.querySelector<HTMLSelectElement>('[name="runtime"]')!;
  const key = form.querySelector<HTMLInputElement>('[name="apiKey"]')!;
  const clear = form.querySelector<HTMLInputElement>('[name="clearApiKey"]')!;
  const ram = form.querySelector<HTMLInputElement>('[name="hardwareRamGb"]')!;
  const vram = form.querySelector<HTMLInputElement>('[name="hardwareVramGb"]')!;
  const vramNote = form.querySelector<HTMLElement>('[data-lm-vram-note]')!;
  const bandwidth = form.querySelector<HTMLInputElement>('[name="hardwareBandwidthGbs"]')!;
  const hardwareFields = [ram, vram, bandwidth];
  vramNote.id = `${formId}-vram-note`;
  vram.setAttribute('aria-describedby', vramNote.id);
  const unattended = form.querySelector<HTMLInputElement>('[name="allowUnattendedOllama"]')!;
  const unattendedNote = form.querySelector<HTMLElement>('[data-lm-unattended-note]')!;
  const urlFeedback = form.querySelector<HTMLElement>('[data-lm-url-feedback]')!;
  const urlFeedbackId = `${formId}-url-feedback`;
  urlFeedback.id = urlFeedbackId;
  url.setAttribute('aria-describedby', urlFeedbackId);
  const feedback = form.querySelector<HTMLElement>('[data-lm-form-feedback]')!;
  const test = form.querySelector<HTMLButtonElement>('[data-lm-test-draft]')!;
  const save = form.querySelector<HTMLButtonElement>('[data-lm-save-host]')!;
  const close = form.querySelector<HTMLButtonElement>('[data-lm-close-host]')!;
  const handlers = new AbortController();
  const { signal } = handlers;

  let hosts: readonly LocalHostInfo[] = [];
  let editing: LocalHostInfo | undefined;
  let confirming: string | undefined;
  let saving = false;
  let testing = false;
  let canEnableUnattended = false;
  let revision = 0;
  let warningVersion = 0;
  const busy = new Set<string>();
  const results = new Map<string, HostFeedback>();

  function showWarning(text = '') {
    warningVersion++;
    warning.hidden = !text;
    warningText.textContent = text;
  }

  function clearRetriedWarning(previous: number) {
    if (previous !== warningVersion || warning.hidden) return;
    if (document.activeElement === dismissWarning) connect.focus({ preventScroll: true });
    showWarning();
  }

  function focusRow(id: string, action: string) {
    const row = list.querySelector<HTMLElement>(`[data-id="${CSS.escape(id)}"]`);
    const target = row?.querySelector<HTMLElement>(`[data-lm-host-action="${CSS.escape(action)}"]`)
      ?? row?.querySelector<HTMLElement>('[data-lm-host-enable]') ?? connect;
    target.focus({ preventScroll: true });
  }

  function render() {
    const active = document.activeElement;
    const id = active?.closest<HTMLElement>('.lm-host-item')?.dataset.id;
    const action = active?.getAttribute('data-lm-host-action');
    const html = hosts.map(host => rowHtml(host, busy.has(host.id), confirming === host.id, results.get(host.id))).join('');
    morph(list, html || '<p class="lm-empty" role="listitem">No endpoints found.</p>', 8);
    // A checkbox's live value can differ from the checked attribute after interaction.
    for (const toggle of list.querySelectorAll<HTMLInputElement>('[data-lm-host-enable]')) {
      const host = hosts.find(item => item.id === toggle.closest<HTMLElement>('[data-id]')?.dataset.id);
      if (host && toggle.checked !== host.enabled) toggle.checked = host.enabled;
    }
    if (id && active && !list.contains(active)) focusRow(id, action ?? '');
  }

  function showFeedback(text = '', failed = false) {
    feedback.textContent = text;
    feedback.classList.toggle('lm-danger', failed);
  }

  function validateUrl(force = false) {
    const runtimeId = runtime.value as LocalRuntime;
    const port = defaultHostPorts[runtimeId];
    url.placeholder = `192.168.1.50:${port} or mac-studio.local`;
    const endpoint = validateHostUrlInput(url.value, runtimeId);
    const retainedKey = editing?.hasApiKey && !clear.checked && endpoint.ok && endpoint.url === editing.url && runtimeId === editing.runtime;
    const keyError = endpoint.ok ? externalHostApiKeyError(endpoint.scope, endpoint.url, Boolean(key.value.trim() || retainedKey)) : null;
    const result = keyError ? { ok: false as const, error: keyError } : endpoint;
    const lan = !editing?.builtin && (result.ok ? result.scope === 'lan' : !url.value.trim());
    const retargeted = editing && (!result.ok || result.url !== editing.url || runtimeId !== editing.runtime);
    canEnableUnattended = runtimeId === 'ollama' && !retargeted;
    if (retargeted) unattended.checked = false;
    for (const field of hardwareFields) {
      field.closest('label')!.hidden = !lan;
      field.disabled = saving || !lan;
    }
    vramNote.hidden = !lan;
    unattended.closest('label')!.hidden = unattendedNote.hidden = runtimeId !== 'ollama';
    unattended.disabled = saving || !canEnableUnattended;
    unattendedNote.textContent = retargeted ? 'Save the endpoint before allowing unattended runs.' : unattendedNotice;
    const showError = !result.ok && (force || Boolean(url.value.trim()));
    urlFeedback.textContent = result.ok
      ? [`${scopeLabels[result.scope]} · ${result.url}`, result.warning].filter(Boolean).join(' · ')
      : showError ? result.error : `IP addresses and hostnames use port ${port} by default.`;
    urlFeedback.classList.toggle('lm-danger', showError);
    urlFeedback.classList.toggle('lm-warning', result.ok && Boolean(result.warning));
    url.setAttribute('aria-invalid', String(showError));
    return result;
  }

  function updateFormBusy() {
    test.setAttribute('aria-disabled', String(testing || saving));
    save.setAttribute('aria-disabled', String(saving));
    close.setAttribute('aria-disabled', String(saving));
    form.setAttribute('aria-busy', String(saving));
    for (const field of [name, runtime, key, clear]) field.disabled = saving || Boolean(editing?.builtin);
    for (const field of hardwareFields) field.disabled = saving || field.closest('label')!.hidden;
    unattended.disabled = saving || !canEnableUnattended;
    url.disabled = saving;
  }

  function openForm(host?: LocalHostInfo) {
    if (saving) return;
    revision++;
    testing = false;
    editing = host;
    form.reset();
    name.value = host?.name ?? '';
    runtime.value = host?.runtime ?? 'ollama';
    url.value = host?.url ?? '';
    ram.value = host?.hardwareRamGb?.toString() ?? '';
    vram.value = host?.hardwareVramGb?.toString() ?? '';
    bandwidth.value = host?.hardwareBandwidthGbs?.toString() ?? '';
    unattended.checked = host?.allowUnattendedOllama === true;
    key.placeholder = host?.hasApiKey ? 'Saved key' : '';
    const builtin = Boolean(host?.builtin);
    key.closest('label')!.hidden = builtin;
    form.querySelector<HTMLElement>('[data-lm-key-note]')!.hidden = builtin;
    clear.closest('label')!.hidden = builtin || !host?.hasApiKey;
    form.querySelector<HTMLElement>('[data-lm-host-form-title]')!.textContent = host ? `Edit ${host.name}` : 'Connect LAN computer';
    form.hidden = false;
    connect.setAttribute('aria-expanded', 'true');
    updateFormBusy();
    validateUrl();
    showFeedback();
    (builtin ? url : name).focus();
  }

  function closeForm(savedId?: string) {
    if (saving) return;
    const id = savedId ?? editing?.id;
    revision++;
    testing = false;
    form.reset();
    form.hidden = true;
    connect.setAttribute('aria-expanded', 'false');
    editing = undefined;
    if (id) focusRow(id, 'edit');
    else connect.focus({ preventScroll: true });
  }

  function draft(forTest: boolean): LocalHostInput | undefined {
    const valid = validateUrl(true);
    if (!valid.ok) { url.focus(); return; }
    const trimmedName = name.value.trim();
    if (!forTest && !trimmedName) {
      showFeedback('Enter a name for this host.', true);
      name.focus();
      return;
    }
    const runtimeId = runtime.value as LocalRuntime;
    const apiKey = key.value.trim();
    const savedUrl = editing && validateHostUrlInput(editing.url, editing.runtime);
    const sameTarget = editing?.runtime === runtimeId && savedUrl?.ok && savedUrl.url === valid.url;
    // A saved credential belongs to the endpoint it was entered for.
    const clearApiKey = !apiKey && Boolean(clear.checked || (editing?.hasApiKey && !sameTarget));
    const enabled = hosts.find(host => host.id === editing?.id)?.enabled ?? true;
    const hardware = !editing?.builtin && valid.scope === 'lan';
    if (hardware && hardwareFields.some(field => !field.reportValidity())) return;
    return {
      id: forTest && !sameTarget ? undefined : editing?.id,
      name: trimmedName || new URL(valid.url).host,
      runtime: runtimeId, url: valid.url, enabled,
      apiKey: apiKey || undefined, clearApiKey: clearApiKey || undefined,
      ...(!editing?.builtin ? {
        hardwareRamGb: hardware && ram.value ? ram.valueAsNumber : null,
        hardwareVramGb: hardware && vram.value ? vram.valueAsNumber : null,
        hardwareBandwidthGbs: hardware && bandwidth.value ? bandwidth.valueAsNumber : null,
      } : {}),
      allowUnattendedOllama: canEnableUnattended && unattended.checked,
    };
  }

  async function testDraft() {
    if (testing || saving) return;
    const input = draft(true);
    if (!input) return;
    const current = revision;
    testing = true;
    updateFormBusy();
    showFeedback('Testing connection…');
    try {
      const result = await options.test({
        input,
        ...(input.id ? { hostId: input.id, originHostId: input.id } : editing ? { originHostId: editing.id } : {}),
      });
      if (current === revision && !signal.aborted) showFeedback(testMessage(result), !result.ok);
    } catch (cause) {
      if (current === revision && !signal.aborted) showFeedback(message(cause), true);
    } finally {
      if (current === revision && !signal.aborted) {
        testing = false;
        updateFormBusy();
      }
    }
  }

  async function saveDraft() {
    if (saving) return;
    const input = draft(false);
    if (!input) return;
    const focused = form.contains(document.activeElement) ? document.activeElement as HTMLElement : null;
    revision++;
    testing = false;
    saving = true;
    updateFormBusy();
    showFeedback('Saving host…');
    const previousWarning = warningVersion;
    try {
      const host = await options.save(input);
      if (signal.aborted) return;
      results.delete(host.id);
      saving = false;
      closeForm(host.id);
      if (host.warning?.trim()) showWarning(host.warning);
      else clearRetriedWarning(previousWarning);
      void options.refresh(host.id);
    } catch (cause) {
      if (!signal.aborted) showFeedback(message(cause), true);
    } finally {
      saving = false;
      if (!signal.aborted) {
        updateFormBusy();
        if (!form.hidden && document.activeElement === document.body) focused?.focus({ preventScroll: true });
      }
    }
  }

  async function runRow(host: LocalHostInfo, action: 'test' | 'enable' | 'confirm-remove', enabled = host.enabled) {
    if (busy.has(host.id)) return;
    busy.add(host.id);
    results.set(host.id, { text: action === 'test' ? 'Testing connection…' : action === 'enable' ? 'Updating host…' : 'Removing host…', error: false });
    render();
    const previousWarning = warningVersion;
    try {
      if (action === 'test') {
        const result = await options.test({ hostId: host.id });
        results.set(host.id, { text: testMessage(result), error: !result.ok });
      } else {
        if (action === 'enable') await options.save({ ...hostInput(host), enabled });
        else {
          await options.remove(host.id);
          if (confirming === host.id) confirming = undefined;
        }
        if (!signal.aborted) clearRetriedWarning(previousWarning);
        results.delete(host.id);
      }
      if (!signal.aborted) await options.refresh(action === 'enable' && enabled ? host.id : undefined);
    } catch (cause) {
      if (action === 'confirm-remove') {
        results.delete(host.id);
        if (!signal.aborted) {
          showWarning(`${host.name} · ${message(cause)}`);
          // Native deletion can commit before stored credentials are cleaned up.
          await options.refresh();
        }
      } else results.set(host.id, { text: message(cause), error: true });
    } finally {
      busy.delete(host.id);
      if (!signal.aborted) render();
    }
  }

  section.addEventListener('click', event => {
    const button = (event.target as Element).closest<HTMLButtonElement>('button');
    if (!button || button.getAttribute('aria-disabled') === 'true') return;
    if (button === dismissWarning) { showWarning(); connect.focus({ preventScroll: true }); return; }
    if (button === connect) { if (form.hidden || editing) openForm(); else closeForm(); return; }
    if (button === test) { void testDraft(); return; }
    if (button === close) { closeForm(); return; }
    const host = hosts.find(item => item.id === button.closest<HTMLElement>('.lm-host-item')?.dataset.id);
    if (!host) return;
    switch (button.dataset.lmHostAction) {
      case 'edit': openForm(host); break;
      case 'remove':
        confirming = host.id;
        render();
        focusRow(host.id, 'confirm-remove');
        break;
      case 'cancel-remove':
        confirming = undefined;
        render();
        focusRow(host.id, 'remove');
        break;
      case 'test': void runRow(host, 'test'); break;
      case 'confirm-remove': void runRow(host, 'confirm-remove'); break;
    }
  }, { signal });
  list.addEventListener('change', event => {
    const toggle = event.target;
    if (!(toggle instanceof HTMLInputElement) || !toggle.hasAttribute('data-lm-host-enable')) return;
    const host = hosts.find(item => item.id === toggle.closest<HTMLElement>('.lm-host-item')?.dataset.id);
    if (!host) return;
    if (busy.has(host.id)) { toggle.checked = host.enabled; return; }
    void runRow(host, 'enable', toggle.checked);
  }, { signal });
  form.addEventListener('input', event => {
    if (event.target === clear && clear.checked) key.value = '';
    if (event.target === key && key.value) clear.checked = false;
    if ([url, key, clear].some(field => field === event.target) && !(event instanceof InputEvent && event.isComposing)) validateUrl();
    if (event.target === url || event.target === runtime || event.target === key || event.target === clear) {
      revision++;
      testing = false;
      updateFormBusy();
      showFeedback();
    }
  }, { signal });
  form.addEventListener('compositionend', event => {
    if (event.target === url) validateUrl();
  }, { signal });
  runtime.addEventListener('change', () => validateUrl(), { signal });
  form.addEventListener('submit', event => {
    event.preventDefault();
    void saveDraft();
  }, { signal });
  form.addEventListener('keydown', event => {
    if (isImeKey(event)) {
      if (event.key === 'Enter') event.preventDefault();
      return;
    }
    if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); closeForm(); }
  }, { signal });

  return {
    update(next: readonly LocalHostInfo[]) {
      hosts = next;
      if (confirming && !hosts.some(host => host.id === confirming)) confirming = undefined;
      render();
    },
    dispose() {
      handlers.abort();
      form.reset();
    },
  };
}
