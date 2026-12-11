/** A keydown the IME owns: WKWebView sends the Enter committing a conversion after compositionend, with isComposing false and keyCode 229. */
export function isImeKey(event: KeyboardEvent): boolean {
  return event.isComposing || event.keyCode === 229;
}
