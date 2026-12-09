/** Settings → Agents → Providers: the Bambooed card (`src-tauri/src/bambooed.rs`). One Connect button
 * opens bambooed.ai in the browser; the key comes back to the app natively and never reaches this page.
 * Plan and usage are fetched natively by `bambooed_status`, and only while connected. */
import { call, subscribe } from './bridge';
import { escape } from './dom';

export interface BambooedUsage {
  plan: string;
  month: string;
  requests: number;
  flagshipWordsUsed: number;
  flagshipWordsMonthly: number;
  flagshipWordsRemaining: number;
  creditsUsd: number;
}
export interface BambooedStatus { connected: boolean; signingIn: boolean; usage?: BambooedUsage; usageError?: string }
/** A `bambooed-sign-in` event. */
export interface BambooedSignIn { state: 'waiting' | 'done' | 'failed' | 'cancelled'; message?: string }

type View = 'loading' | 'disconnected' | 'waiting' | 'connected';

const TITLE = 'Panda-1 for writing, PanDesign-1 for design';
const numbers = new Intl.NumberFormat();
const dollars = new Intl.NumberFormat(undefined, { style: 'currency', currency: 'USD' });

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error || 'Something went wrong.');
}

function planName(plan: string): string {
  return plan ? `${plan[0].toUpperCase()}${plan.slice(1)} plan` : 'Connected';
}

function usageRows(status: BambooedStatus): string {
  const row = (title: string, meta: string) => `<div class="ds-row"><span class="ds-row-main"><span class="ds-row-sub">${escape(title)}</span></span><span class="ds-row-meta">${escape(meta)}</span></div>`;
  if (status.usageError) return `<div class="ds-row"><span class="ds-row-main"><span class="ds-row-sub" role="alert">Usage unavailable: ${escape(status.usageError)}</span></span></div>`;
  const usage = status.usage;
  if (!usage) return '';
  return [
    usage.flagshipWordsMonthly > 0 ? row('Flagship words this month', `${numbers.format(usage.flagshipWordsUsed)} of ${numbers.format(usage.flagshipWordsMonthly)}`) : '',
    row('Requests this month', numbers.format(usage.requests)),
    row('Credits', dollars.format(usage.creditsUsd)),
  ].join('');
}

function cardHtml(view: View, status: BambooedStatus | undefined, message: string): string {
  const sub = {
    loading: 'Checking…',
    disconnected: 'Not connected',
    waiting: 'Finish connecting in your browser…',
    connected: planName(status?.usage?.plan ?? ''),
  }[view];
  const action = {
    loading: '',
    disconnected: '<button type="button" class="ds-btn-primary" data-bambooed="connect">Connect</button>',
    waiting: '<button type="button" class="ds-btn" data-bambooed="cancel">Cancel</button>',
    connected: '<button type="button" class="ds-btn" data-bambooed="disconnect">Disconnect</button>',
  }[view];
  return `<section class="ds-card bambooed-card" aria-labelledby="bambooed-title" data-bambooed-state="${view}" aria-busy="${view === 'loading' || view === 'waiting'}">
    <header class="ds-section-head"><h3 id="bambooed-title">Bambooed</h3></header>
    <div class="ds-card-inner">
      <div class="ds-row"><span class="ds-row-main"><span class="ds-row-title">${TITLE}</span><span class="ds-row-sub" role="status" aria-live="polite">${escape(sub)}</span></span><span class="ds-row-trail">${action}</span></div>
      ${view === 'connected' && status ? usageRows(status) : ''}
    </div>
    ${message ? `<p class="settings-embed-error bambooed-message" role="alert">${escape(message)}</p>` : ''}
  </section>`;
}

export function mountBambooedSettings(host: HTMLElement): () => void {
  let disposed = false, view: View = 'loading', status: BambooedStatus | undefined, message = '';
  let unlisten: (() => void) | undefined;
  const draw = () => {
    if (disposed) return;
    const focused = host.contains(document.activeElement);
    host.innerHTML = cardHtml(view, status, message);
    // Keep keyboard focus on the card's one button as it changes from Connect to Cancel to Disconnect.
    if (focused) host.querySelector<HTMLButtonElement>('[data-bambooed]')?.focus();
  };
  const refresh = async () => {
    try {
      status = await call<BambooedStatus>('bambooed_status');
      if (disposed) return;
      view = status.connected ? 'connected' : status.signingIn ? 'waiting' : 'disconnected';
    } catch (error) {
      if (disposed) return;
      view = 'disconnected'; message = errorText(error);
    }
    draw();
  };
  const onSignIn = (event: BambooedSignIn) => {
    if (disposed) return;
    if (event.state === 'waiting') { view = 'waiting'; message = ''; draw(); return; }
    if (event.state === 'done') { message = ''; view = 'loading'; draw(); void refresh(); return; }
    view = 'disconnected';
    message = event.state === 'failed' ? event.message || 'The sign-in didn’t finish. Try again.' : '';
    draw();
  };
  host.addEventListener('click', event => {
    const button = (event.target as Element).closest<HTMLButtonElement>('[data-bambooed]');
    if (!button || button.disabled) return;
    button.disabled = true;
    const action = button.dataset.bambooed;
    const fail = (error: unknown) => { if (!disposed) { message = errorText(error); draw(); } };
    if (action === 'connect') {
      message = '';
      call('bambooed_sign_in_start').then(() => { if (!disposed && view === 'disconnected') { view = 'waiting'; draw(); } }, fail);
    } else if (action === 'cancel') {
      call('bambooed_sign_in_cancel').catch(fail);
    } else if (action === 'disconnect') {
      call('bambooed_sign_out').then(() => { if (!disposed) { status = undefined; view = 'disconnected'; message = ''; draw(); } }, fail);
    }
  });
  draw();
  void subscribe('bambooed-sign-in', onSignIn).then(stop => { if (disposed) stop(); else unlisten = stop; });
  void refresh();
  return () => { disposed = true; unlisten?.(); };
}
