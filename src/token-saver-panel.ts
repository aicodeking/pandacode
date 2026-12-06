import { t } from './i18n.ts';
import './token-saver.css';
import { escape, icon, morph } from './dom';
import { trackSegment } from './motion';
import { hidePopover, showPopover } from './popover-motion';
import { tokenCount } from './model-catalog';
import { LEVELS, PACKS, availablePacks, contextFor, defaults, estimate, packAvailable, packEnabled, savedPrefs, setDefaults, setPackEnabled, suggestion, threadSaver, updateThread, type PackContext, type PackId } from './token-saver';
import { NO_TOOLS, toolInfo, type Tools } from './saver-tools.ts';
import type { TaskTokenUsage } from './types';
import { errorText } from './error-text';

/* The composer's Saver control and its panel: per-thread token-saving packs. */

export type TokenSaverHost = {
  call<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  notify(text: string): void;
  notifyError?(text: string): void;
  /** The thread's saver changed; the composer redraws its button. */
  changed(sessionId: string): void;
  /** The thread's context reading, when it is the open thread; null otherwise. */
  contextUsage?(sessionId: string): { usedTokens: number; contextWindow?: number | null } | null;
  /** The thread's provider and model, for a pack that depends on the model. */
  sessionModel?(sessionId: string): { provider: string; model: string } | null;
  /** Models of eligible workers in this thread, for packs they can use. */
  workerModels?(sessionId: string): { provider: string; model: string }[];
};

/** Rough age for a measured-usage line: one precision step is enough. */
function ago(at: number): string {
  const minutes = Math.max(1, Math.round((Date.now() - at) / 60000));
  return minutes < 60 ? `${minutes}m ago` : `${Math.round(minutes / 60)}h ago`;
}

/** The measured totals for a window, as one quiet line. */
function measuredText(changedAt: number, usage: TaskTokenUsage): string {
  const parts = [`${tokenCount(usage.input)} in`, `${tokenCount(usage.output)} out`];
  const cached = usage.input + usage.cacheRead + usage.cacheWrite;
  if (cached > 0) parts.push(`${Math.round(usage.cacheRead / cached * 100)}% cache reads`);
  return `Since the packs changed ${ago(changedAt)}: ${parts.join(' · ')}`;
}

export function createTokenSaver(host: TokenSaverHost) {
  let tools: Tools = NO_TOOLS;
  let loading: Promise<void> | undefined;
  let panel: HTMLElement | undefined, panelSession = '', cleanup: (() => void) | undefined;
  /** The pack whose tool is installing right now; one at a time, and only its row shows progress. */
  let installing: PackId | undefined;
  /** Usage since the packs changed; undefined while loading, null when the harness keeps no logs. */
  let measured: TaskTokenUsage | null | undefined;
  let measuredToken = 0;

  const available = (sessionId: string): PackContext => ({ level: threadSaver(sessionId).level, tools, model: host.sessionModel?.(sessionId) ?? null, workerModels: host.workerModels?.(sessionId) ?? null, prefs: savedPrefs() });
  function loadTools(force = false): Promise<void> {
    if (!loading || force) loading = host.call<Tools>('token_saver_tools').then(value => { tools = value; }).catch(() => { /* Optional tools stay off. */ });
    return loading;
  }

  /** Measured usage since the configuration was sent; harnesses without local logs report nothing. */
  function loadMeasured(sessionId: string): void {
    const saver = threadSaver(sessionId);
    const active = availablePacks(saver.packs, available(sessionId));
    // Only a configuration that has gone out has a meaningful window; a just-toggled one has not.
    if (!saver.changedAt || !active.length || saver.sentKey !== `${active.join(',')}:${saver.level}`) { measured = undefined; return; }
    measured = undefined;
    const token = ++measuredToken;
    void host.call<TaskTokenUsage | null>('task_token_usage', { sessionId, since: saver.changedAt }).then(value => {
      if (token !== measuredToken || panelSession !== sessionId) return;
      measured = value ?? null;
      render(sessionId);
    }).catch(() => {
      if (token === measuredToken && panelSession === sessionId) { measured = null; render(sessionId); }
    });
  }

  /** The composer control: a leaf that glows and counts packs while the thread saves. */
  function button(sessionId: string): string {
    const saver = threadSaver(sessionId), context = available(sessionId), on = availablePacks(saver.packs, context);
    const label = on.length ? t`Token saver: ${on.length} on, about ${estimate(saver.packs, context)}% fewer tokens` : t('Token saver: off');
    return `<button type="button" class="composer-saver-button" data-action="token-saver" aria-haspopup="dialog" aria-expanded="${panel && panelSession === sessionId ? 'true' : 'false'}" aria-pressed="${on.length > 0}" aria-label="${escape(label)}" data-tip="${escape(label)}">${icon('leaf')}<span class="sr-only">${t('Saver')}</span>${on.length ? `<b>${on.length}</b>` : ''}</button>`;
  }

  /** One quiet list: name, an info mark with what it does, and a switch. */
  function render(sessionId: string): void {
    if (!panel) return;
    const saver = threadSaver(sessionId), context = available(sessionId), saving = estimate(saver.packs, context), on = new Set(saver.packs);
    const active = availablePacks(saver.packs, context);
    const sentKey = active.length ? `${active.join(',')}:${saver.level}` : '';
    const preset = defaults();
    const sameAsDefault = Boolean(preset) && preset!.level === saver.level && preset!.packs.join() === saver.packs.join();
    const usage = host.contextUsage?.(sessionId) ?? null, fill = usage?.contextWindow ? Math.round(usage.usedTokens / usage.contextWindow * 100) : 0;
    const tighten = suggestion(saver.packs, saver.level, usage);
    const tightenLabel = tighten ? [tighten.level === 'ultra' ? 'Ultra' : '', ...tighten.addPacks.map(id => PACKS.find(item => item.id === id)!.title)].filter(Boolean).join(' + ') : '';
    const hint = tighten ? `<div class="saver-hint"><span>Context <b>${fill}%</b> full.</span><button type="button" class="saver-tighten" data-tighten aria-label="Tighten the saver: ${escape(tightenLabel)}">Tighten: ${escape(tightenLabel)}</button></div>` : '';
    // Any pack with a saved switch and its tool present gets a checkbox here.
    const settings = PACKS.filter(pack => pack.setting && (!pack.needs || toolInfo(tools, pack.needs)?.installed)).map(pack => `<label class="saver-setting"><input type="checkbox" data-setting="${pack.id}" ${packEnabled(pack.id) ? 'checked' : ''}><span>${escape(pack.setting!.label)}</span></label>`).join('');
    const row = (id: PackId) => {
      const pack = PACKS.find(item => item.id === id)!, info = pack.needs ? toolInfo(tools, pack.needs) : undefined;
      const missing = Boolean(pack.needs && !info?.installed), off = Boolean(pack.setting && !packEnabled(id)), blocked = !missing && !off && !packAvailable(id, context);
      const enabled = on.has(id) && !missing && !off && !blocked;
      const about = t`${pack.summary} Saves ${pack.saves}.${missing ? (info?.installable ? t` Not installed yet: turning it on installs it (${info.install}).` : ` Not installed yet: install it with \`${info?.install ?? ''}\`, then reopen this panel.`) : off ? ' Turned off under the list.' : blocked ? ` ${pack.blockedReason ?? 'Not available here.'}` : info?.installed && info.version ? info.id === 'rtk' ? t` rtk ${info.version} installed.` : ` ${info.id} ${info.version} installed.` : ''}`;
      const levels = id === 'caveman' && enabled ? `<div class="saver-levels" data-segmented role="radiogroup" aria-label="${t('Caveman intensity')}"><span class="segment-thumb" aria-hidden="true"></span>${LEVELS.map(level => `<button type="button" role="radio" class="${saver.level === level.id ? 'selected' : ''}" aria-checked="${saver.level === level.id}" data-level="${level.id}" title="${escape(level.hint)}">${level.label}</button>`).join('')}</div>` : '';
      const install = missing && info?.installable && installing === id ? `<span class="saver-installing" role="status">${t('Installing…')}</span>` : '';
      return `<li class="saver-row ${missing || off || blocked ? 'saver-missing' : ''}"><span class="saver-name" id="saver-${id}" data-tip="${escape(about)}">${pack.title}</span><span class="sr-only" id="saver-${id}-about">${escape(about)}</span>${install}<button type="button" role="switch" class="saver-switch" data-pack="${id}" aria-labelledby="saver-${id}" aria-describedby="saver-${id}-about" aria-checked="${enabled}" ${missing && info?.installable ? `data-install="${pack.needs}"` : ''} ${(missing && !info?.installable) || off || blocked ? 'aria-disabled="true"' : ''} ${missing && info?.installable && installing === id ? 'aria-busy="true" aria-disabled="true"' : ''}></button></li>${levels ? `<li class="saver-levels-row">${levels}</li>` : '<li class="saver-levels-row" hidden></li>'}`;
    };
    // morph drops what trackSegment wrote on the group: put it back first, so the thumb slides from where it was.
    const track = panel.querySelector<HTMLElement>('.saver-levels');
    const thumbAt = track?.getAttribute('style') ?? null, thumbReady = track?.hasAttribute('data-segment-ready');
    morph(panel, `<header class="saver-head"><strong id="saver-title" data-tip="${t("Applies to this thread. Guidance rides along folded with your next message, then every few messages. Savings are estimates from each project's benchmarks.")}">${t('Token saver')}</strong><span class="saver-total" aria-label="${saving ? t`About ${saving}% fewer tokens` : t('Off')}">${saving ? `−${saving}%` : t('Off')}</span></header>
      ${saver.changedAt !== undefined && measured && saver.sentKey === sentKey ? `<div class="saver-measured">${escape(measuredText(saver.changedAt, measured))}</div>` : ''}
      <ul class="saver-list">${PACKS.map(pack => row(pack.id)).join('')}</ul>${hint}${settings}
      <footer class="saver-foot"><label class="saver-default"><input type="checkbox" ${sameAsDefault ? 'checked' : ''} ${saver.packs.length ? '' : 'disabled'}><span>${t('Start new threads like this')}</span></label><button type="button" class="saver-off" ${saver.packs.length ? '' : 'disabled'}>${t('Turn all off')}</button></footer>`, 6);
    // morph sets attributes; a checkbox the user has clicked only follows its property.
    panel.querySelector<HTMLInputElement>('.saver-default input')!.checked = sameAsDefault;
    panel.querySelectorAll<HTMLInputElement>('[data-setting]').forEach(input => { input.checked = packEnabled(input.dataset.setting as PackId); });
    const levels = panel.querySelector<HTMLElement>('.saver-levels');
    if (levels) {
      if (levels === track && thumbAt !== null) levels.setAttribute('style', thumbAt);
      if (levels === track && thumbReady) levels.setAttribute('data-segment-ready', '');
      trackSegment(levels, levels.querySelector<HTMLElement>('.selected'));
    }
  }

  function place(anchor: HTMLElement): void {
    if (!panel) return;
    const rect = anchor.getBoundingClientRect(), width = Math.min(272, window.innerWidth - 24);
    panel.style.width = `${width}px`;
    panel.style.left = `${Math.max(12, Math.min(window.innerWidth - width - 12, rect.left + rect.width / 2 - width / 2))}px`;
    panel.style.bottom = `${Math.max(12, window.innerHeight - rect.top + 10)}px`;
    panel.dataset.placement = 'above';
  }

  function close(): void {
    if (!panel) return;
    const closing = panel, session = panelSession;
    panel = undefined; panelSession = ''; cleanup?.(); cleanup = undefined;
    measured = undefined;
    hidePopover(closing);
    host.changed(session);
  }

  function open(anchor: HTMLElement, sessionId: string): void {
    if (panel && panelSession === sessionId) { close(); return; }
    close();
    panel = document.createElement('div');
    panel.className = 'floating-menu saver-panel';
    panel.setAttribute('role', 'dialog');
    panel.setAttribute('aria-labelledby', 'saver-title');
    panelSession = sessionId;
    document.body.append(panel);
    render(sessionId); place(anchor); showPopover(panel, anchor);
    anchor.setAttribute('aria-expanded', 'true');
    panel.querySelector<HTMLElement>('.saver-switch')?.focus({ preventScroll: true });
    loadMeasured(sessionId);
    // Re-checked on every open, so a tool installed meanwhile shows up without a restart.
    void loadTools(true).then(() => { if (panelSession === sessionId) render(sessionId); });

    const update = (patch: Parameters<typeof updateThread>[1]) => {
      const next = updateThread(sessionId, patch);
      // A thread that matched the default keeps doing so while the box stays checked.
      if (panel?.querySelector<HTMLInputElement>('.saver-default input')?.checked) setDefaults(next.packs.length ? next : null);
      render(sessionId); host.changed(sessionId);
    };
    const onClick = (event: MouseEvent) => {
      const target = event.target as Element;
      if (target.closest('[data-tighten]')) {
        const now = threadSaver(sessionId), next = suggestion(now.packs, now.level, host.contextUsage?.(sessionId) ?? null);
        if (next) update({ packs: [...now.packs, ...next.addPacks], level: next.level ?? now.level });
        return;
      }
      const toggle = target.closest<HTMLElement>('[data-pack]');
      if (toggle?.dataset.install) { if (!installing) void install(toggle.dataset.pack as PackId); return; }
      if (toggle && toggle.getAttribute('aria-disabled') !== 'true') {
        const id = toggle.dataset.pack as PackId, packs = threadSaver(sessionId).packs;
        update({ packs: packs.includes(id) ? packs.filter(pack => pack !== id) : [...packs, id] });
        panel?.querySelector<HTMLElement>(`[data-pack="${id}"]`)?.focus({ preventScroll: true });
        return;
      }
      const level = target.closest<HTMLElement>('[data-level]');
      if (level) { update({ level: level.dataset.level as typeof LEVELS[number]['id'] }); panel?.querySelector<HTMLElement>(`[data-level="${level.dataset.level}"]`)?.focus(); return; }
      if (target.closest('.saver-off')) update({ packs: [] });
    };
    /** Turning on a pack whose tool is missing installs the tool, then turns the pack on. */
    const install = async (id: PackId) => {
      const need = PACKS.find(pack => pack.id === id)?.needs, info = need ? toolInfo(tools, need) : undefined;
      if (!need || !info?.installable) return;
      installing = id; render(sessionId);
      host.notify(t`Installing ${info.name}…`);
      try {
        tools = await host.call<Tools>('token_saver_install', { tool: need });
        loading = Promise.resolve();
        installing = undefined;
        const after = toolInfo(tools, need), packs = threadSaver(sessionId).packs;
        if (after?.installed) update({ packs: packs.includes(id) ? packs : [...packs, id] });
        host.notify(after?.installed ? `${info.name} ${after.version} installed and on` : `${info.name} is still not available`);
      } catch (error) {
        installing = undefined;
        (host.notifyError ?? host.notify)(errorText(error));
      }
      if (panelSession === sessionId) render(sessionId);
    };
    const onChange = (event: Event) => {
      const input = event.target as HTMLInputElement;
      if (input.dataset.setting) {
        const id = input.dataset.setting as PackId, pack = PACKS.find(item => item.id === id);
        setPackEnabled(id, input.checked);
        render(sessionId); host.changed(sessionId);
        host.notify(`${pack?.title ?? 'Pack'} ${input.checked ? 'on' : 'off'}`);
        return;
      }
      if (!input.closest('.saver-default')) return;
      const saver = threadSaver(sessionId);
      setDefaults(input.checked ? saver : null);
      host.notify(input.checked ? t('New threads start with these savers') : t('New threads start with savers off'));
    };
    const onKey = (event: KeyboardEvent) => { if (event.key === 'Escape') { event.preventDefault(); close(); anchor.isConnected && anchor.focus(); } };
    const onOutside = (event: PointerEvent) => {
      const target = event.target as Element;
      if (panel && !panel.contains(target) && !target.closest('[data-action="token-saver"]')) close();
    };
    panel.addEventListener('click', onClick);
    panel.addEventListener('change', onChange);
    document.addEventListener('keydown', onKey, true);
    document.addEventListener('pointerdown', onOutside, true);
    cleanup = () => { document.removeEventListener('keydown', onKey, true); document.removeEventListener('pointerdown', onOutside, true); };
  }

  return {
    button, open, close, loadTools,
    /** The folded guidance block for an outgoing message, if one is due. */
    contextFor: (sessionId: string) => contextFor(sessionId, available(sessionId)),
  };
}
