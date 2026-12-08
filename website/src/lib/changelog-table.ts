/* Inline formatting and pipe tables for the /changelog release notes (see changelog.ts). Kept free of
 * Astro-only imports so node:test can import this file directly. */

const escape = (text: string) => text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
export const inline = (text: string) => escape(text)
  .replace(/`([^`]+)`/g, '<code>$1</code>')
  .replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')
  .replace(/\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g, '<a href="$2" target="_blank" rel="noopener noreferrer">$1</a>');

/** Pipe tables in release notes use outer pipes and one delimiter cell per column. */
export function table(chunk: string): { kind: 'table'; headers: string[]; rows: string[][] } | undefined {
  const lines = chunk.split('\n');
  if (lines.length < 2 || !lines.every(line => line.startsWith('|') && line.endsWith('|'))) return;
  const [headers, delimiters, ...rows] = lines.map(line => line.slice(1, -1).split('|').map(cell => cell.trim()));
  if (delimiters.length !== headers.length || !delimiters.every(cell => /^:?-{3,}:?$/.test(cell))) return;
  if (rows.some(row => row.length !== headers.length)) return;
  return { kind: 'table', headers: headers.map(inline), rows: rows.map(row => row.map(inline)) };
}
