import { t } from './i18n.ts';
import { escape, icon } from './dom';
import { copyToClipboard } from './clipboard.ts';
import './message-actions.css';

/** Keys identify saved messages or a live text buffer; never embed message text. */
export function messageActionsHtml(sessionId: string, key: string | number, canFork = true, canEdit = false): string {
  const data = `data-message-session="${escape(sessionId)}" data-message-key="${escape(key)}"`;
  return `<div class="message-actions" role="group" aria-label="${t('Message actions')}"><button type="button" data-message-action="copy" ${data} aria-label="${t('Copy message')}">${icon('copy')}</button>${canFork ? `<button type="button" data-message-action="fork" ${data} aria-label="${t('Fork from here')}" aria-description="${t('Fork through this message into a new task in the same checkout')}">${icon('branch')}</button>` : ''}${canEdit ? `<button type="button" data-message-action="edit" ${data} aria-label="${t('Edit and resend')}" aria-description="${t('Rewind to before this message in a new task and edit it there')}">${icon('edit')}</button>` : ''}<span class="message-action-status" role="status" aria-live="polite"></span></div>`;
}

/** Clipboard APIs can be unavailable in older desktop webviews. */
async function copyText(value: string | undefined | Promise<string | undefined>): Promise<void> {
  const resolved = Promise.resolve(value).then(text => {
    if (text === undefined) throw new Error(t('This message is no longer available. Please reopen the conversation.'));
    return text;
  });
  // The shared helper owns the WebKit-safe clipboard strategies; a missing message keeps its own reason,
  // while a clipboard refusal shows the localized hint.
  let missing = false;
  const tracked = resolved.catch(error => { missing = true; throw error; });
  try { await copyToClipboard(tracked); }
  catch (error) { if (missing) throw error; throw new Error(t('Could not copy this message. Please select its text and copy it manually.')); }
}

export function bindMessageActions(root: HTMLElement, options: {
  content: (sessionId: string, key: string) => string | undefined | Promise<string | undefined>;
  onFork?: (sessionId: string, messageId: number) => Promise<void>;
  onEdit?: (sessionId: string, messageId: number) => Promise<void>;
  report: (error: unknown) => void;
}): () => void {
  const pending = new Set<string>();
  const feedback = new Map<HTMLButtonElement, ReturnType<typeof setTimeout>>();
  const click = (event: MouseEvent) => {
    const button = event.target instanceof Element ? event.target.closest<HTMLButtonElement>('button[data-message-action]') : null;
    if (!button || !root.contains(button)) return;
    event.preventDefault(); event.stopPropagation();
    if (button.disabled) return;
    const sessionId = button.dataset.messageSession!, key = button.dataset.messageKey!;
    const action = button.dataset.messageAction;
    const token = JSON.stringify([sessionId, key, action]);
    if (pending.has(token)) return;
    const handler = action === 'fork' ? options.onFork : action === 'edit' ? options.onEdit : undefined;
    if (action !== 'copy' && (!handler || !Number.isSafeInteger(Number(key)) || Number(key) <= 0)) return;
    const hadFocus = document.activeElement === button;
    pending.add(token);
    // Keep Copy focused while text is fetched; disabling it blurs keyboard focus.
    button.disabled = action !== 'copy'; button.setAttribute('aria-busy', 'true'); button.setAttribute('aria-disabled', 'true');
    const work = (async () => handler ? handler(sessionId, Number(key)) : copyText(options.content(sessionId, key)))();
    void work.then(() => {
      if (action !== 'copy' || !button.isConnected) return;
      clearTimeout(feedback.get(button));
      button.innerHTML = icon('check'); button.dataset.copied = 'true';
      button.setAttribute('aria-label', t('Copied'));
      const status = button.parentElement?.querySelector<HTMLElement>('.message-action-status');
      if (status) status.textContent = t('Message copied');
      feedback.set(button, setTimeout(() => {
        feedback.delete(button); delete button.dataset.copied;
        button.innerHTML = icon('copy'); button.setAttribute('aria-label', t('Copy message'));
        if (status) status.textContent = '';
      }, 1600));
    }).catch(options.report).finally(() => {
      pending.delete(token); button.disabled = false; button.removeAttribute('aria-busy'); button.removeAttribute('aria-disabled');
      if (hadFocus && button.isConnected && document.activeElement === document.body) button.focus({ preventScroll: true });
    });
  };
  root.addEventListener('click', click);
  return () => { root.removeEventListener('click', click); feedback.forEach(clearTimeout); feedback.clear(); };
}
