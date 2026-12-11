/* The optional local tools a token-saver pack can lean on. Detection and installation are
 * native (`token_saver_tools`, `token_saver_install`); this is the shape they answer with, so
 * the packs and the panel stay generic as tools are added. Add a tool in two places:
 * `TOOL_IDS` here and `TOOLS` in `src-tauri/src/token_saver.rs`. */

export const TOOL_IDS = ['rtk', 'gortex', 'pxpipe'] as const;
export type ToolId = typeof TOOL_IDS[number];

export type ToolInfo = {
  id: ToolId;
  name: string;
  installed: boolean;
  version: string;
  /** The full command a person runs to install it. */
  install: string;
  /** Whether the panel may run that install itself. */
  installable: boolean;
  /** The detected executable, for guidance that names it. Desktop only. */
  path?: string;
};

export type Tools = { tools: ToolInfo[] };

export const NO_TOOLS: Tools = { tools: [] };

export function toolInfo(tools: Tools, id: ToolId): ToolInfo | undefined {
  return tools.tools.find(item => item.id === id);
}
