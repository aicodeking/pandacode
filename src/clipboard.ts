/** WKWebView may reject Clipboard API writes outside its focus/activation rules, so retry with a focused-page textarea. */
export async function copyToClipboard(value: string | Promise<string>): Promise<void> {
  if (typeof value !== 'string' && typeof ClipboardItem !== 'undefined' && typeof navigator !== 'undefined' && navigator.clipboard?.write) {
    const blob = value.then(text => new Blob([text], { type: 'text/plain' }));
    void blob.catch(() => {});
    try { await navigator.clipboard.write([new ClipboardItem({ 'text/plain': blob })]); return; }
    catch { /* Retry the resolved text through writeText or the textarea fallback. */ }
  }
  // On WebKit an immediate string must reach writeText before the first await.
  const text = typeof value === 'string' ? value : await value;
  try {
    if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) { await navigator.clipboard.writeText(text); return; }
  } catch { /* WKWebView can reject despite exposing Clipboard API. */ }

  const focused = document.activeElement as HTMLElement | null;
  const input = focused instanceof HTMLInputElement || focused instanceof HTMLTextAreaElement ? focused : null;
  const inputSelection = input ? [input.selectionStart, input.selectionEnd, input.selectionDirection] as const : null;
  const selection = window.getSelection();
  const ranges = selection ? Array.from({ length: selection.rangeCount }, (_, index) => selection.getRangeAt(index).cloneRange()) : [];
  const field = document.createElement('textarea');
  field.value = text;
  field.readOnly = true;
  field.style.cssText = 'position:fixed;left:-9999px;top:0;opacity:0';
  (focused?.closest('dialog[open]') ?? document.body).append(field);
  try {
    field.select();
    if (!document.execCommand('copy')) throw new Error('The clipboard is unavailable. Please select the text and copy it manually.');
  } catch (error) {
    throw new Error(`Could not copy to the clipboard. ${error instanceof Error ? error.message : String(error)}`);
  } finally {
    field.remove();
    focused?.focus({ preventScroll: true });
    if (input && inputSelection && inputSelection[0] !== null && inputSelection[1] !== null) input.setSelectionRange(inputSelection[0], inputSelection[1], inputSelection[2] ?? undefined);
    if (selection && ranges.length) { selection.removeAllRanges(); ranges.forEach(range => selection.addRange(range)); }
  }
}
