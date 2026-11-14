import './change-review.css';
import { call } from './bridge';
import { escape, icon } from './dom';
import type { TurnChanges, TurnChangeDiff } from './types';
import { changeCounts, changeNotice, type SavedDiffComments } from './turn-changes';
import { mountDiffViewer, type DiffViewerController } from './diff-viewer';
import { errorText } from './error-text';
// Static: this module is itself loaded lazily (main.ts imports it on opening a saved diff), so the button's chunk comes with it.
import { mountSavedDiffSend } from './review-send';

/** `comments`: the shown thread's line comments, when the diff is one of its turns (docs/line-comments.md). */
export function mountChangeReview(host: HTMLElement, sessionId: string, changes: TurnChanges, initialPath?: string, review?: () => void, comments?: SavedDiffComments): () => void {
  let disposed = false, request = 0, controller: DiffViewerController | undefined;
  const notice = changeNotice(changes);
  host.innerHTML = `<div class="change-review-summary"><span>${changes.files.length} changed ${changes.files.length === 1 ? 'file' : 'files'}</span><span class="change-counts">${changeCounts(changes.additions, changes.deletions)}</span><small>Saved at turn completion</small></div>${notice ? `<p class="change-review-notice">${escape(notice)}</p>` : ''}<div class="change-review-workspace"><nav class="change-review-files" aria-label="Changed files">${changes.files.map(file => `<button type="button" data-path="${escape(file.path)}" aria-label="View diff for ${escape(file.path)}" title="${escape(file.oldPath ? file.oldPath + ' → ' + file.path : file.path)}" aria-pressed="false">${icon('file')}<span class="change-review-path">${escape(file.path)}</span><span class="change-counts">${file.binary ? '<span class="change-count-unknown">Binary</span>' : changeCounts(file.additions, file.deletions)}</span></button>`).join('')}</nav><section class="change-review-content" aria-label="Saved file diff"><div class="change-review-filename"></div><div class="change-review-viewer"></div></section></div>`;
  const viewer = host.querySelector<HTMLElement>('.change-review-viewer')!;
  if (review) {
    const button = document.createElement('button'); button.type = 'button'; button.className = 'secondary-button change-review-assist';
    button.innerHTML = `${icon('spark')}Review with Jev`;
    button.addEventListener('click', review);
    host.querySelector('.change-review-summary')!.append(button);
  }
  const send = comments && mountSavedDiffSend(host.querySelector('.change-review-summary')!, comments.store, sessionId, comment => comment.change === changes.id);
  async function select(path: string): Promise<void> {
    if (disposed) return;
    const file = changes.files.find(file => file.path === path); if (!file) return;
    const current = ++request;
    controller?.dispose(); controller = undefined;
    host.querySelectorAll<HTMLButtonElement>('.change-review-files button').forEach(button => button.setAttribute('aria-pressed', String(button.dataset.path === path)));
    host.querySelector<HTMLElement>('.change-review-filename')!.textContent = file.oldPath ? `${file.oldPath} → ${file.path}` : file.path;
    viewer.innerHTML = '<p class="change-review-loading" role="status">Loading saved diff…</p>';
    try {
      const [diff, ui] = await Promise.all([call<TurnChangeDiff>('turn_change_diff', { sessionId, changeId: changes.id, path }), comments && import('./review-comments-diff')]);
      if (disposed || current !== request) return;
      const hooks = comments && ui?.createDiffReview(comments.store, path, diff.patch, sessionId, { change: changes.id, turn: comments.turn(changes.id) });
      controller = mountDiffViewer(viewer, { ...diff, error: diff.error ?? undefined, layout: 'unified', review: hooks });
      await controller.ready;
    } catch (error) {
      if (disposed || current !== request) return;
      viewer.innerHTML = `<div class="change-review-error" role="alert"><p>${escape(errorText(error))}</p><button type="button" class="secondary-button">Retry</button></div>`;
      viewer.querySelector('button')!.addEventListener('click', () => { void select(path); });
    }
  }
  const click = (event: Event) => {
    const button = (event.target as Element).closest<HTMLButtonElement>('.change-review-files button');
    if (button?.dataset.path) void select(button.dataset.path);
  };
  host.addEventListener('click', click);
  const first = changes.files.find(file => file.path === initialPath) ?? changes.files[0];
  if (first) void select(first.path);
  return () => { disposed = true; request++; controller?.dispose(); send?.stop(); host.removeEventListener('click', click); };
}
