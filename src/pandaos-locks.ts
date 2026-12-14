/* Lock copy shared by main.ts and pandaos-core.ts so startup does not pull in the full PandaOS core module. */
export const PANDAOS_INSTALL_TEAM_LOCKED = 'PandaOS OS-install chats cannot use Agent Teams or background full-access workers so every disk-writing command stays behind Ask first approval.';
export const PANDAOS_INSTALL_MODE_LOCKED = 'PandaOS OS-install chats stay locked in Ask first mode so every disk-writing command requires your approval.';
