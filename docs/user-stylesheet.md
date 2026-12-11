# Custom stylesheet

Settings → Appearance → **Custom stylesheet** loads one local CSS file after the app's own styles,
for a font, spacing, a pane tint or an accessibility tweak that should survive an update.

- The file is `user.css` in the app data directory:
  - macOS: `~/Library/Application Support/ai.pandacode.desktop/user.css`
  - Linux: `~/.local/share/ai.pandacode.desktop/user.css`
  - Windows: `%APPDATA%\ai.pandacode.desktop\user.css`
- Settings shows the exact path, whether the file exists, and its size. **Reload** re-reads it after
  an edit; turning the switch off removes every rule at once. The choice is remembered per user.
- Only CSS is read: no scripts run and no network request is made. `@import` rules and `url()`
  values with a remote address are stripped before the text is applied, a `</style>` in the text is
  escaped, and the file is cut at 256 KB.
- Data URLs and relative URLs stay. Relative paths resolve against the app's own origin, not the
  file's folder.
- A missing file is not an error: the switch stays on and Settings says where to create it.
