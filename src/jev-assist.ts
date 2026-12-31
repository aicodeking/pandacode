import './jev.css';
import './jev-assist.css';
import { call } from './bridge';
import { escape, icon } from './dom';
import { errorText } from './error-text';
import type { JevConfiguration } from './jev';

export type AssistKind = 'review' | 'rules' | 'context' | 'route';
export interface AssistEvidence { id: string; label: string; text: string; truncated: boolean; path?: string; changeId?: string; source?: string; origin?: 'state' | 'claim' | 'tool' | 'assertion'; bytes?: number; critical?: boolean; }
export interface AssistManifestEntry {
  id: string; label: string; source: string; origin: string;
  status: 'included' | 'shortened' | 'omitted'; bytes?: number; sentBytes?: number; reason?: string;
}
/** One requirement the user typed, associated with packed evidence by explicit id. */
export interface AssistCriterion { text: string; evidenceIds: string[]; missingEvidenceIds?: string[]; }
export interface AssistPreview {
  kind: AssistKind; title: string; query: string; rules: string[]; evidence: AssistEvidence[];
  candidateCount: number; inputBytes: number; truncated: boolean; enabled: boolean; keySaved: boolean;
  fingerprint: string; decisionProvider?: JevConfiguration['decisionProvider'];
  /** Deterministic coverage manifest of every source considered, including omissions. */
  manifest?: AssistManifestEntry[];
  /** Explicit user criteria with their resolved evidence association; empty when none were typed (absent in older previews). */
  criteria?: AssistCriterion[];
}
export interface AssistReport {
  id: string; sessionId: string; kind: AssistKind; title: string; createdAt: number; model: string;
  durationMs: number; inputTokens?: number; status: 'complete' | 'uncertain'; summary: string;
  findings: { id: string; label: string; result: 'supported' | 'not_supported' | 'uncertain'; probability?: number; confidence?: number; note?: string }[];
  matches: AssistEvidence[]; recommendation?: { id: string; label: string; detail: string };
  evidence: AssistEvidence[]; changeId?: string; truncated: boolean;
  manifest?: AssistManifestEntry[]; policy?: string;
}
type AssistContext = {
  sessionId: string; kind?: AssistKind; changeId?: string; query?: string;
  attach?(text: string): void; openDiff?(changeId: string, path: string): void; settings?(): void;
};
type Request = { kind: AssistKind; changeId?: string; browserReportId?: string; query?: string; rules?: string[]; criteria?: AssistCriterion[]; fingerprint?: string; expectedProvider?: JevConfiguration['decisionProvider'] };
const kinds: Record<AssistKind, { label: string; description: string; action: string }> = {
  review: { label: 'Work review', description: 'Check whether the saved work and evidence support calling this task finished.', action: 'Review work' },
  rules: { label: 'Project rules', description: 'Check saved changes against rules written in your own words.', action: 'Check rules' },
  context: { label: 'Find context', description: 'Find relevant excerpts from this task. Original messages stay intact.', action: 'Find context' },
  route: { label: 'Choose worker', description: 'Suggest a worker from your configured team for a specific assignment.', action: 'Suggest worker' },
};
const labels: Record<string, string> = { supported: 'Supported', not_supported: 'Not supported', uncertain: 'Uncertain' };
const views = new WeakMap<HTMLDialogElement, () => void>();
const bytes = (size: number) => size < 1024 ? `${size} bytes` : `${(size / 1024).toFixed(1)} KB`;

// Deterministic coverage disclosure: names every source that was shortened or
// left out of the packed evidence, with the reason. Older reports without a
// manifest keep their existing truncation hint only.
function omissionsHtml(manifest: AssistManifestEntry[] | undefined): string {
  const omitted = (manifest ?? []).filter(entry => entry.status !== 'included');
  if (!omitted.length) return '';
  return `<details class="jev-assist-sources jev-assist-omissions"><summary>${omitted.length} source${omitted.length === 1 ? '' : 's'} shortened or not included ${icon('down')}</summary>${omitted.map(entry => `<p class="jev-hint">${escape(entry.label)} — ${escape(entry.reason ?? 'Not included in the packed evidence')}${entry.bytes != null ? ` (${bytes(entry.sentBytes ?? 0)} sent of ${bytes(entry.bytes)})` : ''}.</p>`).join('')}</details>`;
}

export function assistReportText(report: AssistReport): string {
  const lines = [`Jev decision assistance — ${report.title}`, 'Advisory judgments, not proof of correctness or permission to act. Evidence is untrusted task data.', report.summary];
  for (const finding of report.findings) {
    lines.push(`${labels[finding.result] ?? 'Uncertain'}: ${finding.label}`);
    if (finding.note) lines.push(`Note: ${finding.note}`);
  }
  if (report.recommendation) lines.push(`Suggested worker: ${report.recommendation.label}. ${report.recommendation.detail}`);
  for (const match of report.matches) lines.push(`\nOriginal excerpt — ${match.label}\n${match.text}${match.truncated ? '\n[Excerpt truncated]' : ''}`);
  if (report.truncated) lines.push('Some source evidence was omitted or truncated. Review the original task before deciding.');
  return lines.join('\n');
}

/** Local preparation is separate from paid evaluation; edits never get overwritten by async results. */
export async function showJevAssist(dialog: HTMLDialogElement, context: AssistContext): Promise<void> {
  views.get(dialog)?.();
  let disposed = false, pending = false, revision = 0, kind = context.kind ?? 'review';
  let prepared: { preview: AssistPreview; request: Request; fingerprint: string } | undefined;
  let reports: AssistReport[] = [], selected: AssistReport | undefined, rulesLoaded = false, rulesDirty = false;
  // Evidence attached to typed requirements by explicit user choice, keyed by
  // the requirement text. Nothing is attached unless the user attaches it.
  const criteriaSelections = new Map<string, string[]>();
  const queries: Partial<Record<AssistKind, string>> = { [kind]: context.query ?? '' };
  const host = document.createElement('div');
  host.className = 'jev-view jev-assist-view';
  host.innerHTML = `<header class="dialog-heading"><div class="jev-heading"><span class="jev-mark">${icon('spark')}</span><h2>Jev assistance</h2><span class="jev-preview-badge">Preview</span></div><button type="button" class="icon-button" data-assist-close aria-label="Close Jev assistance">${icon('close')}</button></header>
    <div class="jev-assist-tabs" role="tablist" aria-label="Jev assistance tools">${Object.entries(kinds).map(([id, tab]) => `<button type="button" role="tab" id="jev-assist-tab-${id}" data-assist-tab="${id}" aria-controls="jev-assist-panel">${tab.label}</button>`).join('')}</div>
    <section id="jev-assist-panel" role="tabpanel"><p class="jev-assist-description"></p>
      <form class="jev-assist-form"><div class="jev-assist-query-field"><label for="jev-assist-query"></label><textarea id="jev-assist-query" rows="2" maxlength="4000"></textarea></div>
        <div class="jev-assist-criteria-field" hidden><label for="jev-assist-criteria">Requirements to check (optional)</label><textarea id="jev-assist-criteria" rows="3" maxlength="13012" placeholder="The settings panel opens with the keyboard shortcut&#10;A saved browser run shows the menu closes"></textarea><div class="jev-assist-rules-footer"><small>One requirement per line · up to 13 · 500 characters each · written by you, never guessed from the task</small></div></div>
        <div class="jev-assist-rules-field" hidden><label for="jev-assist-rules">Rules for this project</label><textarea id="jev-assist-rules" rows="4" maxlength="4008" placeholder="No hardcoded service URLs.\nNew behavior has meaningful validation."></textarea><div class="jev-assist-rules-footer"><small>One rule per line · up to 8 rules</small><button type="button" class="jev-text-button" data-assist-save-rules>Save rules</button></div></div>
        <div class="jev-assist-setup" role="status" hidden><span></span><button type="button" class="jev-text-button" data-assist-settings>Set up Jev ${icon('forward')}</button></div>
        <div class="jev-assist-preview"></div><p class="jev-feedback" role="status" aria-live="polite"></p>
        <div class="jev-assist-run-row"><button type="button" class="secondary-button" data-assist-prepare>${icon('file')}Preview evidence</button><button type="submit" class="primary-button" data-assist-run disabled>${icon('spark')}<span></span></button></div>
        <p class="jev-assist-disclosure">Optional · selected task evidence is sent to your configured decision provider when you run. Provider usage charges apply. PandaCode works without Jev. Advice does not change files, models, or permissions.</p>
      </form>
    </section><section class="jev-assist-results" aria-label="Saved Jev reports"><div class="jev-assist-history-heading"><h3>Reports</h3><select aria-label="Saved Jev report" hidden></select></div><div class="jev-assist-report"><p class="jev-empty">Your reports will appear here and stay on this device.</p></div></section>`;
  dialog.className = 'settings-dialog jev-dialog jev-assist-dialog';
  dialog.replaceChildren(host);
  const el = <T extends HTMLElement = HTMLElement>(selector: string) => host.querySelector<T>(selector)!;
  const query = el<HTMLTextAreaElement>('#jev-assist-query'), rules = el<HTMLTextAreaElement>('#jev-assist-rules'), criteria = el<HTMLTextAreaElement>('#jev-assist-criteria');
  const alive = () => !disposed && host.isConnected && dialog.contains(host);
  const dispose = () => { if (disposed) return; disposed = true; revision++; observer.disconnect(); dialog.removeEventListener('close', dispose); if (views.get(dialog) === dispose) views.delete(dialog); };
  const observer = new MutationObserver(() => { if (!dialog.open || !host.isConnected || !dialog.contains(host)) dispose(); });
  observer.observe(dialog, { childList: true, attributes: true, attributeFilter: ['open'] });
  dialog.addEventListener('close', dispose, { once: true });
  views.set(dialog, dispose);
  el('[data-assist-close]').addEventListener('click', () => { dispose(); dialog.close(); });
  if (!dialog.open) dialog.showModal();
  function tell(message: string, error = false) { if (alive()) { el('.jev-feedback').textContent = message; el('.jev-feedback').classList.toggle('error', error); } }
  let decisionProvider: JevConfiguration['decisionProvider'] | undefined;
  function showDisclosure(provider: JevConfiguration['decisionProvider'] | undefined) {
    decisionProvider = provider;
    const destination = decisionProvider === 'typesafe' ? 'TypeSafe' : decisionProvider === 'openrouter' ? 'OpenRouter' : decisionProvider === 'laya' ? 'your configured Local Laya server' : 'your configured decision provider';
    el('.jev-assist-disclosure').textContent = `Optional · selected task evidence is sent to ${destination} when you run. ${decisionProvider === 'laya' ? 'Local Laya needs no API key.' : 'Provider usage charges apply.'} PandaCode works without Jev. Advice does not change files, models, or permissions.`;
  }
  async function refreshDisclosure() {
    const configuration = await call<JevConfiguration>('jev_configuration').catch(() => undefined);
    if (alive() && !prepared) showDisclosure(configuration?.decisionProvider);
  }
  function request(): Request {
    const result: Request = { kind };
    if (context.changeId && (kind === 'review' || kind === 'rules')) result.changeId = context.changeId;
    if (query.value.trim()) result.query = query.value.trim();
    if (kind === 'rules' && (rulesLoaded || rulesDirty)) result.rules = readRules();
    if (kind === 'review') { const items = readCriteria(); if (items.length) result.criteria = items; }
    return result;
  }
  /** Explicit requirements only: typed by the user, one line each, associated with evidence ids they chose. */
  function readCriteria(): AssistCriterion[] {
    const lines = criteria.value.split('\n').map(line => line.trim()).filter(Boolean);
    if (lines.length > 13 || lines.some(line => Array.from(line).length > 500)) throw new Error('Use up to 13 requirements, with no more than 500 characters per requirement.');
    return lines.map(text => ({ text, evidenceIds: criteriaSelections.get(text) ?? [] }));
  }
  function readRules(): string[] {
    const lines = rules.value.split('\n').map(line => line.trim()).filter(Boolean);
    if (lines.length > 8 || lines.some(line => line.length > 500)) throw new Error('Use up to 8 rules, with no more than 500 characters per rule.');
    return lines;
  }
  function fingerprint(): string { try { return JSON.stringify(request()); } catch { return ''; } }
  function controls() {
    if (!alive()) return;
    el<HTMLButtonElement>('[data-assist-prepare]').disabled = pending;
    el<HTMLButtonElement>('[data-assist-save-rules]').disabled = pending || !rulesDirty;
    el<HTMLButtonElement>('[data-assist-run]').disabled = pending || !prepared?.preview.enabled || !prepared.preview.keySaved || prepared.fingerprint !== fingerprint() || !prepared.preview.candidateCount;
    host.setAttribute('aria-busy', String(pending));
  }
  function invalidate() { revision++; prepared = undefined; el('.jev-assist-preview').replaceChildren(); el('.jev-assist-setup').hidden = true; tell(''); controls(); }
  function tab(next: AssistKind) {
    queries[kind] = query.value; kind = next; query.value = queries[next] ?? '';
    host.querySelectorAll<HTMLButtonElement>('[data-assist-tab]').forEach(button => { const active = button.dataset.assistTab === kind; button.setAttribute('aria-selected', String(active)); button.tabIndex = active ? 0 : -1; });
    el('#jev-assist-panel').setAttribute('aria-labelledby', `jev-assist-tab-${kind}`);
    el('.jev-assist-description').textContent = kinds[kind].description;
    el('.jev-assist-query-field').hidden = kind === 'rules';
    el('.jev-assist-criteria-field').hidden = kind !== 'review';
    el('.jev-assist-rules-field').hidden = kind !== 'rules';
    el('.jev-assist-query-field label').textContent = kind === 'context' ? 'What are you looking for?' : kind === 'route' ? 'Assignment for the worker' : 'Review focus (optional)';
    query.placeholder = kind === 'context' ? 'e.g. Failed approaches to the login bug' : kind === 'route' ? 'e.g. Add keyboard navigation to the settings panel' : 'e.g. Missing tests or unsupported completion claims';
    query.required = kind === 'context' || kind === 'route';
    el('[data-assist-run] span').textContent = kinds[kind].action;
    invalidate();
  }
  function evidenceHtml(items: AssistEvidence[]): string {
    return items.map((item, index) => `<details class="jev-assist-evidence"><summary>${icon('file')}<span>${escape(item.label)}</span>${item.truncated ? '<small>Excerpt</small>' : ''}${icon('down')}</summary><pre>${escape(item.text)}</pre>${context.openDiff && item.path && (item.changeId || context.changeId) ? `<button type="button" class="jev-text-button" data-assist-diff="${index}">Open saved diff ${icon('forward')}</button>` : ''}</details>`).join('');
  }
  /** Typed requirements with their evidence association, attached only by explicit user choice. */
  function criteriaHtml(preview: AssistPreview): string {
    return `<div class="jev-assist-criteria"><h4>Your requirements</h4>${(preview.criteria ?? []).map((criterion, index) => `<div class="jev-assist-criterion"><p class="jev-assist-criterion-text">${escape(criterion.text)}</p>${criterion.evidenceIds.length ? '' : '<p class="jev-hint">No shown evidence is attached. This stays uncertain until you attach evidence below and prepare again.</p>'}${criterion.missingEvidenceIds?.length ? `<p class="jev-hint">Attached evidence not included in the packed review: ${criterion.missingEvidenceIds.map(id => escape(id)).join(', ')}.</p>` : ''}<div class="jev-assist-attach-row" role="group" aria-label="Attach evidence to requirement ${index + 1}">${preview.evidence.map(item => `<button type="button" class="jev-text-button jev-assist-attach-evidence" data-assist-criterion="${index}" data-assist-evidence-id="${escape(item.id)}" title="${escape(item.id)}" aria-pressed="${criterion.evidenceIds.includes(item.id)}">${escape(item.label)}</button>`).join('')}</div></div>`).join('')}</div>`;
  }
  function bindCriteria(box: HTMLElement, preview: AssistPreview) {
    box.querySelectorAll<HTMLButtonElement>('.jev-assist-attach-evidence').forEach(button => button.addEventListener('click', () => {
      const criterion = preview.criteria?.[Number(button.dataset.assistCriterion)];
      const id = button.dataset.assistEvidenceId;
      if (!criterion || !id || !alive()) return;
      const attached = new Set(criteriaSelections.get(criterion.text) ?? []);
      if (attached.has(id)) attached.delete(id); else attached.add(id);
      criteriaSelections.set(criterion.text, [...attached]);
      invalidate();
      tell('Evidence attached to the requirement. Preview the evidence again to include this choice.');
    }));
  }
  function bindDiffs(target: HTMLElement, items: AssistEvidence[]) {
    target.querySelectorAll<HTMLButtonElement>('[data-assist-diff]').forEach(button => button.addEventListener('click', () => {
      const item = items[Number(button.dataset.assistDiff)];
      if (item?.path && (item.changeId || context.changeId)) context.openDiff?.(item.changeId || context.changeId!, item.path);
    }));
  }
  async function prepare() {
    if (pending || !alive()) return;
    let payload: Request;
    try { payload = request(); if ((kind === 'context' || kind === 'route') && !payload.query) throw new Error('Describe what you want Jev to help with first.'); }
    catch (error) { tell(errorText(error), true); return; }
    const ticket = ++revision; pending = true; controls(); tell('Preparing saved evidence…');
    try {
      const result = await call<AssistPreview>('jev_assist_prepare', { sessionId: context.sessionId, request: payload });
      if (!alive() || ticket !== revision) return;
      if (!result.decisionProvider) await refreshDisclosure();
      if (!alive() || ticket !== revision) return;
      if (kind === 'rules' && !rulesLoaded && !rulesDirty) { rules.value = result.rules.join('\n'); rulesLoaded = true; payload.rules = [...result.rules]; }
      showDisclosure(result.decisionProvider || decisionProvider);
      prepared = { preview: { ...result, decisionProvider }, request: payload, fingerprint: JSON.stringify(payload) };
      const box = el('.jev-assist-preview');
      box.innerHTML = `<div class="jev-assist-evidence-heading"><strong>${result.evidence.length} evidence ${result.evidence.length === 1 ? 'item' : 'items'}</strong><span>${bytes(result.inputBytes)} · ${result.candidateCount} ${kind === 'route' ? 'workers' : 'checks'}</span></div>${result.truncated ? '<p class="jev-hint">Some evidence is omitted or shortened. Results only cover what is shown here.</p>' : ''}<div class="jev-assist-evidence-list">${evidenceHtml(result.evidence)}</div>${result.criteria?.length ? criteriaHtml(result) : ''}${omissionsHtml(result.manifest)}`;
      bindDiffs(box, result.evidence);
      bindCriteria(box, result);
      const setup = el('.jev-assist-setup'); setup.hidden = result.enabled && result.keySaved;
      setup.querySelector('span')!.textContent = !result.enabled ? 'Enable decision assistance to run this check.' : decisionProvider === 'typesafe' ? 'Add your TypeSafe key to run this check.' : decisionProvider === 'openrouter' ? 'Add your OpenRouter key to run this check.' : 'Check your decision provider setup to run this check.';
      el<HTMLButtonElement>('[data-assist-settings]').hidden = !context.settings;
      tell(result.candidateCount ? 'Evidence prepared locally. Run when you’re ready.' : kind === 'route' ? 'Add worker profiles to this task’s team first.' : kind === 'rules' ? 'Add a project rule before checking changes.' : 'No saved evidence is available for this task yet.');
    } catch (error) { if (alive() && ticket === revision) { prepared = undefined; tell(errorText(error), true); } }
    finally { pending = false; controls(); }
  }
  function selectReport(report: AssistReport) {
    selected = report;
    const target = el('.jev-assist-report');
    target.innerHTML = `<div class="jev-assist-report-title"><h4>${escape(report.title)}</h4><span class="jev-assist-advisory" data-status="${report.status === 'complete' ? 'complete' : 'uncertain'}">${report.status === 'complete' ? 'Advisory' : 'Needs judgment'}</span></div><p class="jev-assist-report-meta">${escape(report.model)} · ${(report.durationMs / 1000).toFixed(1)}s${report.inputTokens != null ? ` · ${report.inputTokens.toLocaleString()} input tokens` : ''}</p><p class="jev-assist-summary">${escape(report.summary)}</p>${report.findings.length ? `<ul class="jev-assist-findings">${report.findings.map(finding => `<li><span>${escape(finding.label)}</span><span class="jev-assist-finding-state" data-result="${finding.result in labels ? finding.result : 'uncertain'}">${labels[finding.result] ?? 'Uncertain'}${Number.isFinite(finding.probability) && finding.probability! >= 0 && finding.probability! <= 1 ? `<small>${Math.round(finding.probability! * 100)}% probability</small>` : ''}</span>${finding.note ? `<p class="jev-hint jev-assist-finding-note">${escape(finding.note)}</p>` : ''}</li>`).join('')}</ul>` : ''}${report.recommendation ? `<div class="jev-assist-recommendation">${icon('worktree')}<div><strong>${escape(report.recommendation.label)}</strong><p>${escape(report.recommendation.detail)}</p><small>Suggested only. Your configured models stay unchanged.</small></div></div>` : ''}${report.matches.length ? `<div class="jev-assist-matches"><h4>Matching excerpts</h4>${evidenceHtml(report.matches)}</div>` : ''}${report.truncated ? '<p class="jev-hint">Evidence was truncated. Review the original task before deciding.</p>' : ''}<details class="jev-assist-sources"><summary>Evidence used ${icon('down')}</summary>${evidenceHtml(report.evidence)}</details>${omissionsHtml(report.manifest)}${report.policy ? `<p class="jev-hint">Packing policy: ${escape(report.policy)}</p>` : ''}${context.attach ? `<button type="button" class="secondary-button jev-assist-attach">${icon('attach')}Use report in prompt</button>` : ''}`;
    bindDiffs(target.querySelector<HTMLElement>('.jev-assist-matches') ?? document.createElement('div'), report.matches);
    bindDiffs(target.querySelector<HTMLElement>('.jev-assist-sources')!, report.evidence);
    target.querySelector('.jev-assist-attach')?.addEventListener('click', () => { if (alive()) context.attach?.(assistReportText(report)); });
    el<HTMLSelectElement>('.jev-assist-history-heading select').value = report.id;
  }
  function history() {
    reports.sort((a, b) => b.createdAt - a.createdAt);
    const select = el<HTMLSelectElement>('.jev-assist-history-heading select');
    select.hidden = !reports.length;
    select.innerHTML = reports.map(report => `<option value="${escape(report.id)}">${escape(report.title)} · ${new Date(report.createdAt).toLocaleString([], { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' })}</option>`).join('');
    if (selected) select.value = selected.id; else if (reports[0]) selectReport(reports[0]);
  }
  query.addEventListener('input', invalidate);
  criteria.addEventListener('input', invalidate);
  rules.addEventListener('input', () => { rulesDirty = true; invalidate(); });
  host.querySelectorAll<HTMLButtonElement>('[data-assist-tab]').forEach(button => button.addEventListener('click', () => { tab(button.dataset.assistTab as AssistKind); if (!pending && (kind === 'review' || kind === 'rules')) void prepare(); }));
  el('.jev-assist-tabs').addEventListener('keydown', event => {
    if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
    event.preventDefault();
    const ids = Object.keys(kinds) as AssistKind[], next = event.key === 'Home' ? 0 : event.key === 'End' ? ids.length - 1 : (ids.indexOf(kind) + (event.key === 'ArrowRight' ? 1 : -1) + ids.length) % ids.length;
    el<HTMLButtonElement>(`[data-assist-tab="${ids[next]}"]`).click(); el(`[data-assist-tab="${ids[next]}"]`).focus();
  });
  el('[data-assist-settings]').addEventListener('click', () => { context.settings?.(); });
  el('[data-assist-prepare]').addEventListener('click', () => { void prepare(); });
  el<HTMLSelectElement>('.jev-assist-history-heading select').addEventListener('change', event => { const found = reports.find(report => report.id === (event.target as HTMLSelectElement).value); if (found) selectReport(found); });
  el('[data-assist-save-rules]').addEventListener('click', () => { void (async () => {
    if (pending || !alive()) return;
    let values: string[]; try { values = readRules(); } catch (error) { tell(errorText(error), true); return; }
    const draft = rules.value; pending = true; controls(); tell('Saving project rules…');
    try {
      await call<string[]>('jev_assist_save_rules', { sessionId: context.sessionId, rules: values });
      if (!alive()) return;
      if (rules.value === draft) { rulesDirty = false; rulesLoaded = true; }
      tell('Rules saved for this project. No model call was made.');
    } catch (error) { tell(errorText(error), true); }
    finally { pending = false; controls(); }
  })(); });
  el<HTMLFormElement>('form').addEventListener('submit', event => {
    event.preventDefault(); event.stopPropagation();
    if (pending || !prepared || prepared.fingerprint !== fingerprint() || !prepared.preview.enabled || !prepared.preview.keySaved || !prepared.preview.candidateCount) return;
    const payload: Request = { ...structuredClone(prepared.request), fingerprint: prepared.preview.fingerprint, expectedProvider: prepared.preview.decisionProvider }; pending = true; controls(); tell('Jev is reviewing the prepared evidence…');
    void call<AssistReport>('jev_assist_run', { sessionId: context.sessionId, request: payload }).then(report => {
      if (!alive() || report.sessionId !== context.sessionId) return;
      reports = [report, ...reports.filter(item => item.id !== report.id)]; selectReport(report); history(); tell('Report saved. Review the advice before acting.');
    }).catch(error => { tell(`Jev is unavailable. ${errorText(error)} Your task is unchanged.`, true); })
      .finally(() => { pending = false; controls(); });
  });
  tab(kind);
  await Promise.allSettled([
    call<AssistReport[]>('jev_assist_list', { sessionId: context.sessionId }).then(saved => { if (!alive()) return; const ids = new Set(reports.map(report => report.id)); reports.push(...saved.filter(report => report.sessionId === context.sessionId && !ids.has(report.id))); history(); }).catch(() => { if (alive() && !reports.length) el('.jev-empty').textContent = 'Saved reports could not be loaded. You can still prepare a new check.'; }),
    kind === 'review' || kind === 'rules' ? prepare() : refreshDisclosure(),
  ]);
}
