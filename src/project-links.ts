/** Public project links. Opening one is user-initiated; only the update check runs on its own.
 *  Their own module, so the eager workspace (main.ts, app-updates.ts, star-panda.ts) does not pull Settings → About
 *  (about-settings.ts) into the startup bundle. */
export const PROJECT_LINKS = {
  repository: 'https://github.com/aicodeking/pandacode',
  issues: 'https://github.com/aicodeking/pandacode/issues',
  releases: 'https://github.com/aicodeking/pandacode/releases',
  license: 'https://github.com/aicodeking/pandacode/blob/main/LICENSE',
  /** The browser preview's fallback; the app opens its bundled copy (tauri.conf.json resources). */
  notices: 'https://github.com/aicodeking/pandacode/blob/main/THIRD_PARTY_NOTICES.md',
} as const;
