import { call, webMode } from './bridge';
import { escape } from './dom';
import { errorText } from './error-text';

export type CodeSearchStatus = {
  id: string;
  name: string;
  installed: boolean;
  version: string;
  install: string;
  installable: boolean;
  path: string;
};

const OPTIONAL = 'Not installed · optional: powers agent code search; agents work without it';

/** Settings → Tools → Add-ons: the optional codedb CLI behind the agent's code search tool. */
export function mountCodeSearchSettings(host: HTMLElement): () => void {
  if (webMode) {
    host.innerHTML = '<div class="setting-row"><div><strong>Code search</strong><small>Manage Code search in the desktop app.</small></div></div>';
    return () => host.replaceChildren();
  }

  let status: CodeSearchStatus | null = null;
  let installing = false;
  let error = '';
  let disposed = false;

  const statusLine = (): string => {
    if (!status?.installed) return OPTIONAL;
    const version = status.version ? ` · ${/^v/i.test(status.version) ? status.version : `v${status.version}`}` : '';
    return `Installed${version}`;
  };

  const draw = (): void => {
    if (disposed) return;
    const installable = status ? status.installable : true;
    const button = !status?.installed && installable
      ? `<button type="button" class="secondary-button" data-code-search-install ${installing ? 'disabled' : ''}>${installing ? 'Installing…' : 'Install'}</button>`
      : '';
    host.innerHTML = `<div class="setting-row"><div><strong>Code search</strong><small${status?.path ? ` title="${escape(status.path)}"` : ''}>${escape(statusLine())}</small>${error ? `<small class="settings-embed-error" role="alert">${escape(error)}</small>` : ''}</div>${button}</div>`;
  };

  const load = async (): Promise<void> => {
    try {
      status = await call<CodeSearchStatus>('code_search_status');
    } catch {
      status = null;
    }
    draw();
  };

  const install = async (): Promise<void> => {
    if (installing) return;
    installing = true;
    error = '';
    draw();
    try {
      await call<CodeSearchStatus>('code_search_install');
      await load();
    } catch (failure) {
      error = errorText(failure);
    } finally {
      installing = false;
      draw();
    }
  };

  const onClick = (event: MouseEvent): void => {
    if (event.target instanceof Element && event.target.closest('[data-code-search-install]')) void install();
  };

  host.addEventListener('click', onClick);
  void load();
  return () => {
    disposed = true;
    host.removeEventListener('click', onClick);
    host.replaceChildren();
  };
}
