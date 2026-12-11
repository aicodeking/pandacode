/* PandaOS setup model (Settings → Connections → PandaOS): a pure barrel kept for existing callers. Types, constants,
 * validation and the wire record live in pandaos-core.ts; the view-state selectors in pandaos-selectors.ts; the
 * copy-ready commands and checklist in pandaos-walkthrough.ts; the setup agent prompt in pandaos-prompt.ts; HTML view builders in
 * pandaos-markup.ts (not re-exported here). */
export * from './pandaos-core';
export * from './pandaos-selectors';
export * from './pandaos-walkthrough';
export * from './pandaos-prompt';
