import { t } from './i18n.ts';
import { call } from './bridge';
import { icon } from './dom';
import { errorText } from './error-text';

export interface RunContext { projectId: string; sessionId?: string }
export interface RunScript { path: string; previewUrl?: string; previewPath?: string }
interface RunPreviewBinding { terminalId?: string; exited(): boolean }
type RunPreview = RunPreviewBinding & { awaitingRetry?: boolean };
const key = (context: RunContext) => `${context.projectId}:${context.sessionId ?? ''}`;

/** Availability is refreshed on task selection/completion, never on streamed tokens. */
export class ProjectRunner {
  private fail(text: string): void { (this.options.notifyError ?? this.options.notify)(text); }
  private scripts = new Map<string, RunScript | null>();
  private revisions = new Map<string, number>();
  private starting = new Set<string>();
  private failures = new Map<string, string>();
  private previewBindings = new Map<string, RunPreview>();
  private exits = new Map<string, () => boolean>();
  constructor(private options: {
    context(): RunContext | undefined;
    start(requestId?: string): Promise<RunPreviewBinding & { started: boolean }>;
    reveal?(): void;
    navigate(url: string, context: RunContext, canNavigate: () => boolean): Promise<void>;
    notify(message: string): void;
    notifyError?(message: string): void;
  }) {
    window.addEventListener('pandacode:terminal-exit', () => {
      for (const [id, binding] of this.previewBindings) {
        if (binding.awaitingRetry && binding.exited()) this.previewBindings.delete(id);
      }
      this.paint();
    });
  }
  private livePreview(id: string): RunPreview | undefined {
    const binding = this.previewBindings.get(id);
    return binding && !binding.exited() ? binding : undefined;
  }
  available(context = this.options.context()): boolean {
    return Boolean(context && (this.livePreview(key(context)) || this.scripts.get(key(context))));
  }
  /** The Run terminal's script is up: from its start until it exits or its tab closes. */
  running(context = this.options.context()): boolean { return Boolean(context && this.exits.get(key(context))?.() === false); }
  paint(): void {
    const context = this.options.context(), available = this.available(context);
    const busy = Boolean(context && this.starting.has(key(context))), running = !busy && this.running(context);
    document.querySelectorAll<HTMLButtonElement>('[data-action="run-project"]').forEach(button => {
      button.hidden = !available || Boolean(button.dataset.sessionId && button.dataset.sessionId !== context?.sessionId);
      button.disabled = busy;
      button.setAttribute('aria-busy', String(busy));
      button.toggleAttribute('data-running', running);
      if (running) button.setAttribute('aria-description', 'Running'); else button.removeAttribute('aria-description');
      const label = busy ? t('Starting…') : t('Run');
      if (button.dataset.label !== label) { button.innerHTML = `${icon('play')}<span>${label}</span>`; button.dataset.label = label; }
    });
  }
  async refresh(context = this.options.context()): Promise<void> {
    if (!context) { this.paint(); return; }
    const id = key(context);
    if (this.livePreview(id)) { this.paint(); return; }
    const revision = (this.revisions.get(id) ?? 0) + 1;
    this.revisions.set(id, revision);
    // Malformed or removed scripts should not leave a stale launch affordance.
    let script: RunScript | null = null, failure = '';
    try { script = await call<RunScript | null>('get_run_script', { ...context }); }
    catch (error) { failure = errorText(error, 'Could not read the run script.'); }
    if (this.revisions.get(id) !== revision) return;
    this.scripts.set(id, script); this.paint();
    // Tell the user once per distinct failure, not on every task selection.
    if (failure && this.failures.get(id) !== failure) this.fail(`${t('Run')} is unavailable: ${failure}`);
    if (failure) this.failures.set(id, failure); else this.failures.delete(id);
  }
  async run(requestId?: string, active?: () => Promise<void>): Promise<{ started: boolean; previewPending: boolean }> {
    const context = this.options.context();
    if (!context) throw new Error(t('Open a project to run it.'));
    const id = key(context);
    if (this.starting.has(id)) return { started: false, previewPending: true };
    this.starting.add(id); this.paint();
    try {
      const live = this.livePreview(id);
      if (live) {
        await active?.();
        if (key(this.options.context() ?? { projectId: '' }) !== id) throw new Error('Task changed before the preview could be checked.');
        if (this.livePreview(id) === live) {
          const binding = { terminalId: live.terminalId, exited: live.exited };
          this.previewBindings.set(id, binding);
          this.options.reveal?.();
          void this.openWhenReady(context, binding);
          return { started: false, previewPending: true };
        }
      }
      const script = await call<RunScript | null>('get_run_script', { ...context });
      if (!script) throw new Error(t('Add pandacode-run.sh to this checkout to run the project.'));
      this.scripts.set(id, script);
      await active?.();
      if (key(this.options.context() ?? { projectId: '' }) !== id) throw new Error(t('Task changed before the script could start.'));
      const { started, exited, terminalId } = await this.options.start(requestId);
      this.exits.set(id, exited);
      const previous = this.previewBindings.get(id);
      const reuse = terminalId && previous?.terminalId === terminalId && !previous.exited() && !exited();
      // A retry supersedes the in-flight poll while keeping its original launch identity.
      const binding = started
        ? (script.previewUrl || script.previewPath ? { terminalId, exited } : undefined)
        : reuse ? { terminalId, exited: previous.exited } : undefined;
      if (binding) {
        this.previewBindings.set(id, binding);
        void this.openWhenReady(context, binding);
      } else {
        this.previewBindings.delete(id);
      }
      return { started, previewPending: Boolean(binding) };
    } finally { this.starting.delete(id); this.paint(); }
  }
  private async openWhenReady(context: RunContext, binding: RunPreview): Promise<void> {
    const id = key(context);
    const current = () => this.previewBindings.get(id) === binding && key(this.options.context() ?? { projectId: '' }) === id;
    const canNavigate = () => current() && !binding.exited();
    const finish = (error?: string) => {
      if (!current()) return;
      this.previewBindings.delete(id);
      if (error) this.fail(error);
    };
    const exitedError = 'The script exited before its preview was available. Check the Run terminal.';
    const args = { ...context, ...(binding.terminalId ? { terminalId: binding.terminalId } : {}) };
    // Dev servers can take a few seconds; poll a bounded native readiness check,
    // with no cross-origin browser fetch, no reload loop, and no task switching.
    for (let attempt = 0; attempt < 30 && current(); attempt++) {
      if (binding.exited()) return finish(exitedError);
      let url: string | null;
      try { url = await call<string | null>('get_run_script_preview', args); }
      catch (error) {
        if (!current()) return;
        if (binding.exited()) return finish(exitedError);
        binding.awaitingRetry = true;
        this.fail(`${errorText(error)} Click Run to check again.`);
        return;
      }
      if (!current()) return;
      if (binding.exited()) return finish(exitedError);
      if (url) {
        try { await this.options.navigate(url, context, canNavigate); }
        catch (error) { return finish(errorText(error)); }
        return finish();
      }
      await new Promise(resolve => setTimeout(resolve, Math.min(250 + attempt * 100, 1000)));
    }
    if (!current()) return;
    if (binding.exited()) return finish(exitedError);
    binding.awaitingRetry = true;
    this.options.notify(t('The script is running. Preview is not ready yet; click Run to check again.'));
  }
}
