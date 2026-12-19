/* Browser preview mocks for chosen project icons: `set_project_icon`, `project_icon_choice`, and
 * `project_icon` for a project with a choice (others keep the preview's sample icons). Checks
 * mirror native `project_icon::custom` closely enough for the menu flow; emoji and color draw
 * the same kind of SVG tile. `window.__projectIconCalls` records every `set_project_icon`. */
import type { Project } from './types';
import { projectTitle } from './project-title';

type Choice = { kind: 'image'; url: string } | { kind: 'emoji' | 'color'; value: string };
const chosen = new Map<string, Choice>();
const LIMIT = 256 * 1024;

export function hasChosenProjectIcon(projectId: unknown): boolean { return chosen.has(String(projectId)); }

export function invokeProjectIcons<T>(command: string, args: Record<string, any>, projects: Project[]): T {
  const project = projects.find(p => p.id === args.projectId);
  if (!project) throw new Error('Project not found.');
  const choice = chosen.get(project.id);
  if (command === 'project_icon') return (choice ? render(choice, projectTitle(project)) : null) as T;
  if (command === 'project_icon_choice') return summary(choice) as T;
  ((window as any).__projectIconCalls ??= []).push({ projectId: project.id, icon: args.icon ?? null });
  const next = parse(args.icon);
  if (next) chosen.set(project.id, next); else chosen.delete(project.id);
  return summary(next) as T;
}

function summary(choice: Choice | undefined | null): { kind: string; value?: string } {
  if (!choice) return { kind: 'auto' };
  return choice.kind === 'image' ? { kind: 'image' } : { kind: choice.kind, value: choice.value };
}

function parse(icon: any): Choice | null {
  if (!icon) return null;
  if (icon.kind === 'color') {
    const value = String(icon.value ?? '').trim();
    if (!/^#[0-9a-f]{6}$/i.test(value)) throw new Error('Choose a color as #rrggbb.');
    return { kind: 'color', value: value.toLowerCase() };
  }
  if (icon.kind === 'emoji') {
    const value = String(icon.value ?? '').trim();
    if (!value) throw new Error('Type or paste one emoji.');
    const glyphs = [...new Intl.Segmenter().segment(value)].length;
    if (glyphs !== 1 || /[\p{L}\p{N}\s]/u.test(value.replace(/\d️?⃣/u, ''))) throw new Error('Choose a single emoji.');
    return { kind: 'emoji', value };
  }
  if (icon.kind === 'image') {
    // The preview has no file system: a desktop path stands for a sample image.
    if (icon.path) return { kind: 'image', url: SAMPLE };
    const data = String(icon.data ?? '');
    const payload = data.split(',')[1] ?? '';
    if (!/^data:[^,]*;base64,/.test(data) || payload.length > Math.ceil(LIMIT / 3) * 4) throw new Error('Choose a PNG, SVG or ICO image.');
    const bytes = atob(payload);
    const type = bytes.startsWith('\x89PNG\r\n\x1a\n') ? 'image/png' : bytes.startsWith('\0\0\x01\0') ? 'image/x-icon' : bytes.slice(0, 1024).toLowerCase().includes('<svg') ? 'image/svg+xml' : '';
    if (!type) throw new Error('Choose a PNG, SVG or ICO image.');
    return { kind: 'image', url: `data:${type};base64,${payload}` };
  }
  throw new Error('Unknown icon.');
}

const SAMPLE = svgUrl("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 32 32'><circle cx='16' cy='16' r='14' fill='#30a46c'/></svg>");

function render(choice: Choice, title: string): string {
  if (choice.kind === 'image') return choice.url;
  const text = (value: string, attributes: string) => `<text x='16' y='16.5' text-anchor='middle' dominant-baseline='central' ${attributes}>${escapeXml(value)}</text>`;
  if (choice.kind === 'emoji') return svgUrl(`<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 32 32'>${text(choice.value, "font-size='27'")}</svg>`);
  const initial = [...title.trim()][0]?.toUpperCase() ?? '·';
  return svgUrl(`<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 32 32'><rect width='32' height='32' rx='7' fill='${choice.value}'/>${text(initial, "font-size='18' font-weight='600' fill='#ffffff'")}</svg>`);
}

function escapeXml(value: string): string {
  return value.replace(/[&<>"']/g, c => `&#${c.charCodeAt(0)};`);
}

function svgUrl(svg: string): string {
  return `data:image/svg+xml;base64,${btoa(String.fromCharCode(...new TextEncoder().encode(svg)))}`;
}
