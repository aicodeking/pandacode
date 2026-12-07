import { t } from './i18n.ts';
import './browser.css';
import { call, preview, subscribe, webMode } from './bridge';
import { escape, icon } from './dom';
import { mountJevLive, type JevLiveView } from './jev-live';
import { pageZoom } from './ui-size';
import type { BrowserAttachment, BrowserBounds, BrowserElement, BrowserScreenshot, BrowserStatus, LocalServer } from './types';

export interface BrowserPanel { close(): Promise<void>; refresh(): void; navigate(url: string): Promise<BrowserStatus>; watchJev(runId: string): Promise<void>; }
type Options = { taskId?: string; task(): string | undefined; navigated?(url: string): void; attach(taskId: string, attachment: BrowserAttachment): void; close(): void; test?(url?: string, anchor?: HTMLElement): void; };
// Tauri 2 packs a Linux child webview into the window's GtkBox below the app
// instead of placing it at the given bounds (set_bounds is a no-op there), so
// the guest lands in a bottom pane and window resizes fight over the split.
// ponytail: system browser on Linux; embed again once the guest sits in a GtkOverlay.
export const embedsGuest = (platform: string, sample: boolean): boolean => sample || !/Linux/i.test(platform);
const LINUX_NOTICE = t('Opened in your system browser. Linux cannot show pages inside this pane yet.');
// The pop-up may be blocked, so this never claims the tab opened.
const WEB_NOTICE = 'Opening in a new browser tab. If nothing opened, allow pop-ups for this site. The embedded browser is available in the desktop app.';
/** The pane never embeds a page: Linux, or a browser tab (web mode), whose host's child webview is not this screen's. */
const opensOutside = (): boolean => webMode || !embedsGuest(navigator.platform, preview);
/** Every `browser_*` command goes through here: a browser tab never drives the host window's embedded webview. */
function guest<T = unknown>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (webMode) return Promise.resolve(undefined as T);
  return call<T>(command, args);
}
const emptyStatus = (): BrowserStatus => ({ url: '', title: '', loading: false, canGoBack: false, canGoForward: false, picking: false });

export function normalizeUrl(input: string): string {
  const value = input.trim();
  if (!value || value.length > 8192) throw new Error(t('Enter a website address or localhost port.'));
  const candidate = /^\d{2,5}$/.test(value) ? `http://localhost:${value}`
    : /^[a-z][a-z\d+.-]*:\/\//i.test(value) ? value
    : /^(localhost|127\.\d+\.\d+\.\d+|\[::1\])(?::\d+)?(?:[/?#]|$)/i.test(value) ? `http://${value}`
    : /^[a-z][a-z\d+.-]*:/i.test(value) ? value : `https://${value}`;
  const url = new URL(candidate);
  if (!['http:', 'https:'].includes(url.protocol) || !url.hostname || url.username || url.password) throw new Error(t('Use an HTTP or HTTPS address without embedded credentials.'));
  return url.href;
}

export async function mountBrowser(host: HTMLElement, options: Options): Promise<BrowserPanel> {
  const { taskId } = options;
  let disposed = false, status = emptyStatus(), home = true, busy = false, request = 0, frame = 0;
  let pickTask: string | undefined, servers: LocalServer[] = [], lastBounds = '';
  let watching = false, jevAvailable = false, live: JevLiveView | undefined;
  let operations = Promise.resolve();
  const enqueue = <T>(work: () => Promise<T>): Promise<T> => {
    const next = operations.then(work); operations = next.then(() => {}, () => {}); return next;
  };
  const tool = (action: string, label: string, symbol: string) => `<button type="button" class="browser-tool" data-browser-action="${action}" aria-label="${label}" title="${label}">${icon(symbol)}</button>`;
  host.innerHTML = `<div class="browser-toolbar">
    ${tool('back', t('Go back'), 'back')}${tool('forward', t('Go forward'), 'forward')}${tool('reload', t('Reload page'), 'refresh')}
    <form class="browser-address"><span>${icon('globe')}</span><input aria-label="${t('Browser URL')}" placeholder="${t('Enter URL or localhost port')}" autocomplete="off" spellcheck="false" inputmode="url"><button type="submit" aria-label="${t('Open URL')}">${icon('arrow')}</button></form>
    ${tool('pick', t('Attach an element'), 'select')}${tool('capture', t('Attach screenshot'), 'camera')}${options.test ? tool('test', t('Test with Jev'), 'spark') : ''}${tool('close', t('Close browser'), 'close')}
  </div><div class="browser-location"><button type="button" data-browser-action="home">${icon('server')}${t('Local servers')}</button><span class="browser-page-title"></span><button type="button" class="browser-watch-jev" data-browser-action="watch-jev" hidden>${icon('spark')}${t('Watch Jev')}</button></div>
  <div class="browser-notice" role="status" hidden></div><div class="browser-viewport"><section class="browser-home"><div class="browser-home-heading"><h2>${t('Local servers')}</h2>${tool('refresh-ports', t('Refresh local servers'), 'refresh')}</div><div class="browser-servers" aria-label="${t('Local servers')}"></div><p class="browser-home-hint">${t('Open a server, or enter any website above.')}</p></section><div class="browser-guest-placeholder" hidden></div></div>`;
  const query = <T extends HTMLElement = HTMLElement>(selector: string) => host.querySelector<T>(selector)!;
  const address = query<HTMLInputElement>('.browser-address input'), viewport = query('.browser-viewport');
  const notice = query('.browser-notice'), placeholder = query('.browser-guest-placeholder');
  const button = (action: string) => query<HTMLButtonElement>(`[data-browser-action="${action}"]`);
  function tell(message: string): void { notice.textContent = message; notice.hidden = !message; scheduleBounds(); }
  function fail(error: unknown): void { if (!disposed) tell(error instanceof Error ? error.message : String(error)); }
  function updateControls(): void {
    if (disposed) return;
    button('back').disabled = watching || home || !status.canGoBack || busy;
    button('forward').disabled = watching || home || !status.canGoForward || busy;
    button('reload').disabled = watching || home || busy;
    for (const action of ['pick', 'capture']) button(action).disabled = watching || home || status.loading || busy || !options.task();
    button('pick').setAttribute('aria-pressed', String(status.picking));
    query('.browser-page-title').textContent = watching || home ? '' : status.title || status.url;
    query('.browser-page-title').title = watching ? '' : status.url;
    query('.browser-home').hidden = watching || !home;
    placeholder.hidden = watching || home;
    // While Jev drives, only the navigation hides: Test with Jev and Close browser stay in the row.
    query('.browser-toolbar').toggleAttribute('data-watching', watching);
    button('watch-jev').hidden = watching || !jevAvailable;
    // The home view's own heading names it; the way back only shows away from it.
    button('home').hidden = watching || home;
    host.classList.toggle('browser-loading', !watching && status.loading);
    if (document.activeElement !== address) address.value = home ? '' : status.url;
    if (status.picking) tell(t('Click an element to attach it. Press Esc to cancel.'));
    else if (notice.textContent?.startsWith(t('Click an element'))) tell('');
  }
  // The native view is placed in window points; under interface zoom one CSS pixel is `pageZoom()` points.
  function bounds(): BrowserBounds { const rect = viewport.getBoundingClientRect(), zoom = pageZoom(); return { x: rect.x * zoom, y: rect.y * zoom, width: rect.width * zoom, height: rect.height * zoom }; }
  // The native window owns visibility. WebKit may mark the host document hidden
  // when its sibling guest gains focus, even though the window remains on screen.
  function obscured(rect: BrowserBounds): boolean {
    // A modal's scrim covers the whole app. Other menus only obscure the guest
    // when they overlap it; composer completions normally sit beside the browser.
    // So does the full-page Settings.
    // So does a closing inspector: the native view leaves at once instead of hanging over the fading panel.
    if (document.querySelector('dialog[open], #settings-page:not([hidden]), #inspector[data-leaving]')) return true;
    return [...document.querySelectorAll<HTMLElement>('.floating-menu:not([aria-hidden="true"]), .file-window:not([hidden])')].some(menu => {
      const box = menu.getBoundingClientRect();
      return box.width > 0 && box.height > 0 && getComputedStyle(menu).visibility !== 'hidden'
        && box.left < rect.x + rect.width && box.right > rect.x
        && box.top < rect.y + rect.height && box.bottom > rect.y;
    });
  }
  function syncBounds(force = false): void {
    if (disposed || home) return;
    const rect = bounds(), visible = !watching && !obscured(rect) && rect.width > 1 && rect.height > 1;
    const key = JSON.stringify({ ...rect, visible });
    if (!force && key === lastBounds) return;
    // Remember attempted geometry even on failure: rendering its notice must
    // not create a timer retry loop. Reload/focus/navigation explicitly retry.
    lastBounds = key;
    void enqueue(async () => { if (!disposed) await guest('browser_bounds', { bounds: rect, visible }); }).catch(fail);
  }
  function scheduleBounds(): void {
    if (disposed || frame) return;
    // WebKit can pause the host view's animation frames while the guest has focus.
    frame = window.setTimeout(() => {
      frame = 0;
      syncBounds();
    }, 16);
  }
  function renderServers(): void {
    query('.browser-servers').innerHTML = servers.length ? servers.map(server => `<button class="browser-server" type="button" data-server-url="${escape(server.url)}"><span class="browser-server-icon">${icon('terminal')}</span><span><strong>${escape(server.process || t('Local server'))}</strong><small>${escape(new URL(server.url).host)}</small></span><span class="browser-server-dot" aria-label="${t('Listening')}"></span>${icon('chevron')}</button>`).join('') : `<div class="browser-no-servers">${t('No local servers found.')}<small>${t('Start your app in the terminal, then refresh.')}</small></div>`;
  }
  async function refreshServers(): Promise<void> {
    const ticket = ++request;
    button('refresh-ports').disabled = true;
    try { const found = await call<LocalServer[]>('list_local_servers'); if (!disposed && ticket === request) { servers = found; renderServers(); } }
    catch (error) { if (!disposed && ticket === request) { renderServers(); fail(error); } }
    finally { if (!disposed && ticket === request) button('refresh-ports').disabled = false; }
  }
  async function navigate(input: string): Promise<void> {
    const url = normalizeUrl(input);
    if (opensOutside()) { await call('open_external_url', { url }); if (!disposed) { address.value = ''; tell(webMode ? WEB_NOTICE : LINUX_NOTICE); } return; }
    options.navigated?.(url);
    live?.leave();
    busy = true; tell(''); updateControls();
    try {
      const next = await enqueue(() => guest<BrowserStatus>('browser_open', { url, bounds: bounds(), ...(taskId ? { taskId } : {}) }));
      if (disposed) return;
      status = next; home = false; pickTask = undefined; lastBounds = ''; options.navigated?.(status.url);
      address.blur();
      if (preview) showSamplePage();
    } finally {
      busy = false; updateControls();
      // Restored threads must show their new guest immediately. WebKit may
      // suspend the host's timer after the sibling guest gains focus.
      syncBounds(true);
    }
  }
  function showSamplePage(): void {
    placeholder.innerHTML = `<div class="browser-preview-label">${t('Browser preview · sample page')}</div><div class="browser-sample"><span class="browser-sample-kicker">${t('LOCAL PREVIEW')}</span><h2>${t('Your app, right here.')}</h2><p>${t('Inspect the page beside your conversation.')}</p><button type="button" class="browser-sample-button">${t('Try the interaction')}</button></div>`;
  }
  function attachElement(element: BrowserElement): void {
    if (disposed || !pickTask) return;
    const task = pickTask; pickTask = undefined; status.picking = false; updateControls();
    try { options.attach(task, { ...element, kind: 'element', id: crypto.randomUUID() }); tell(t('Element attached to your message.')); }
    catch (error) { fail(error); }
  }
  const unlisten = await Promise.all([
    subscribe('browser-state', next => { if (disposed || home && !busy) return; status = next; if (status.url) options.navigated?.(status.url); updateControls(); scheduleBounds(); }),
    subscribe('browser-element', attachElement),
  ]);
  const liveHost = document.createElement('section'); viewport.append(liveHost);
  live = await mountJevLive(liveHost, { session: () => taskId, returned() { button('watch-jev').focus({ preventScroll: true }); }, changed(next, available) {
    if (disposed) return;
    watching = next; jevAvailable = available;
    if (watching && status.picking) {
      pickTask = undefined; status.picking = false;
      void enqueue(() => guest('browser_pick', { enabled: false })).catch(fail);
    }
    updateControls(); syncBounds();
  } });
  async function act(action: string, anchor?: HTMLElement): Promise<void> {
    if (disposed) return;
    if (action === 'test') { options.test?.(watching ? live?.url() : status.url || undefined, anchor); return; }
    if (action === 'watch-jev') { await live?.watch(); return; }
    if (action === 'close') { options.close(); return; }
    if (action === 'refresh-ports') { await refreshServers(); return; }
    if (action === 'home') { options.navigated?.(''); live?.leave(); await enqueue(() => guest('browser_close')); if (disposed) return; home = true; status = emptyStatus(); pickTask = undefined; tell(''); updateControls(); await refreshServers(); return; }
    if (action === 'pick') {
      const target = options.task(); if (!target) return;
      pickTask = status.picking ? undefined : target;
      await enqueue(() => guest('browser_pick', { enabled: !status.picking }));
      return;
    }
    if (action === 'capture') {
      const target = options.task(); if (!target) return;
      busy = true; tell(''); updateControls();
      try { const screenshot = await enqueue(() => guest<BrowserScreenshot>('browser_capture')); options.attach(target, { ...screenshot, kind: 'screenshot' }); if (!disposed) tell(t('Screenshot attached to your message.')); }
      finally { busy = false; updateControls(); }
      return;
    }
    await enqueue(() => guest('browser_action', { action: action === 'reload' && status.loading ? 'stop' : action }));
    // An explicit page action is also a recovery point for native visibility;
    // identical geometry must not keep a hidden guest hidden after a task switch.
    syncBounds(true);
  }
  function click(event: MouseEvent): void {
    const target = (event.target as Element).closest<HTMLElement>('[data-browser-action],[data-server-url]');
    if (target) { event.preventDefault(); event.stopPropagation(); if (target instanceof HTMLButtonElement && target.disabled) return; void (target.dataset.serverUrl ? navigate(target.dataset.serverUrl) : act(target.dataset.browserAction!, target)).catch(fail); }
    else if (preview && status.picking && (event.target as Element).closest('.browser-sample')) {
      const element = event.target as HTMLElement;
      attachElement({ url: status.url, title: status.title, tag: element.tagName.toLowerCase(), selector: element.className ? '.' + element.className : element.tagName.toLowerCase(), text: element.textContent?.slice(0, 4000) || '', html: element.outerHTML.slice(0, 8000), bounds: { x: 0, y: 0, width: 180, height: 44 } });
      void enqueue(() => guest('browser_pick', { enabled: false })).catch(fail);
    }
  }
  function submit(event: SubmitEvent): void { if (event.target === query('.browser-address')) { event.preventDefault(); event.stopPropagation(); void navigate(address.value).catch(fail); } }
  function keydown(event: KeyboardEvent): void {
    if (event.key === 'Escape' && status.picking) { event.preventDefault(); event.stopPropagation(); pickTask = undefined; void enqueue(() => guest('browser_pick', { enabled: false })).catch(fail); }
  }
  host.addEventListener('click', click); host.addEventListener('submit', submit); host.addEventListener('keydown', keydown);
  const resize = new ResizeObserver(scheduleBounds); resize.observe(viewport);
  const menus = new Set<Element>();
  function observeMenus(): void {
    const current = new Set(document.querySelectorAll('.floating-menu,.file-window'));
    for (const menu of menus) if (!current.has(menu)) { resize.unobserve(menu); menus.delete(menu); }
    for (const menu of current) if (!menus.has(menu)) { menus.add(menu); resize.observe(menu); }
  }
  // Native guests sit above HTML. Recheck overlap when menus move, grow, settle
  // from their entrance animation, or dismiss; unrelated streaming DOM is ignored.
  const overlays = new MutationObserver(records => {
    // Dismissal becomes effective before the menu's exit animation finishes.
    // Do not wait for WebKit's animation/timer callbacks to reveal the guest.
    const selector = '.floating-menu,.file-window,dialog,#settings-page,#inspector';
    if (records.some(record => record.type === 'attributes'
      ? record.target === document.documentElement || record.target instanceof Element && record.target.matches(selector)
      : [...record.addedNodes, ...record.removedNodes].some(node => node instanceof Element && (node.matches(selector) || node.querySelector(selector))))) {
      observeMenus(); syncBounds();
    }
  });
  overlays.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ['aria-hidden', 'open', 'style', 'hidden', 'data-popover-state', 'data-leaving'] });
  overlays.observe(document.documentElement, { attributes: true, attributeFilter: ['data-native-material', 'data-theme'] });
  observeMenus();
  window.addEventListener('resize', scheduleBounds);
  function restoreVisibility(): void { if (!document.hidden) syncBounds(true); }
  window.addEventListener('focus', restoreVisibility);
  document.addEventListener('visibilitychange', restoreVisibility);
  updateControls(); void refreshServers(); if (!watching) address.focus();
  return {
    async navigate(url) {
      if (disposed) throw new Error(t('Browser is closed.'));
      await navigate(url);
      // Agents must not drive a page they cannot read; tell them where it went.
      if (opensOutside()) throw new Error(webMode ? WEB_NOTICE : LINUX_NOTICE);
      return status;
    },
    async watchJev(runId) { if (disposed) throw new Error(t('Browser is closed.')); await live?.watch(runId); },
    refresh() { live?.refresh(); if (pickTask && pickTask !== options.task()) { pickTask = undefined; void enqueue(() => guest('browser_pick', { enabled: false })).catch(fail); } updateControls(); scheduleBounds(); },
    async close() {
      disposed = true; ++request; clearTimeout(frame); resize.disconnect(); menus.clear(); overlays.disconnect();
      // Hide promptly even when a navigation operation has not returned yet.
      const hiding = guest('browser_bounds', { bounds: bounds(), visible: false }).catch(() => {});
      unlisten.forEach(stop => stop()); window.removeEventListener('resize', scheduleBounds);
      window.removeEventListener('focus', restoreVisibility); document.removeEventListener('visibilitychange', restoreVisibility);
      host.removeEventListener('click', click); host.removeEventListener('submit', submit); host.removeEventListener('keydown', keydown);
      await Promise.all([hiding, live?.close(), enqueue(() => guest('browser_close'))]); host.replaceChildren();
    },
  };
}
