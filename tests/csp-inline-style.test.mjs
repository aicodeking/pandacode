import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

// Tauri gives every inline <style> in a bundled HTML page a nonce and adds that nonce to the page's `style-src`
// (tauri `manager::replace_csp_nonce`). A nonce makes the browser ignore `'unsafe-inline'`, so every other inline style
// is blocked: design boards (srcdoc frames inherit the policy) render unstyled, and `style` attributes written as HTML stop
// applying. 0.3.179 added the boot composer's inline <style> to index.html and shipped exactly that. The policy already
// allows inline styles, so `style-src` is left as written.
const config = JSON.parse(readFileSync(new URL('../src-tauri/tauri.conf.json', import.meta.url), 'utf8'));
const security = config.app.security;
const html = readFileSync(new URL('../index.html', import.meta.url), 'utf8');

test("style-src keeps 'unsafe-inline' working: Tauri adds no style nonce", () => {
  assert.match(security.csp, /style-src[^;]*'unsafe-inline'/);
  const disabled = security.dangerousDisableAssetCspModification;
  const styleUntouched = disabled === true || (Array.isArray(disabled) && disabled.includes('style-src'));
  // Without inline <style> in index.html Tauri has nothing to nonce; with one, style-src must be left alone.
  if (/<style[\s>]/i.test(html)) assert.ok(styleUntouched, 'index.html has an inline <style>: set app.security.dangerousDisableAssetCspModification to ["style-src"]');
  // Only style-src: script-src keeps Tauri's nonces and hashes.
  assert.ok(disabled === undefined || (Array.isArray(disabled) && !disabled.includes('script-src')), 'script-src must keep its CSP modification');
});
