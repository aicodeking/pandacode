/* The project icon menu (a sidebar task row's Project icon…): Automatic (the icon found in the
 * folder), a picked PNG, SVG or ICO image, one emoji, or the initial-letter tile on a preset
 * color. The choice is checked, stored and drawn natively (`set_project_icon`,
 * `project_icon::custom`), so the sidebar and paired phones show the same icon. */
import { escape, isImeKey } from './dom';
import { nativeDesktop } from './bridge';

/** As native `project_icon::LIMIT`: larger images are refused before they are sent. */
const MAX_IMAGE_BYTES = 256 * 1024;
const IMAGE_TYPES = '.png,.svg,.ico,image/png,image/svg+xml,image/x-icon,image/vnd.microsoft.icon';

/** The tile colors on offer: the user's pick is stored as its `#rrggbb` value. */
export const PROJECT_ICON_COLORS: readonly { name: string; value: string }[] = [
  { name: 'Red', value: '#e5484d' },
  { name: 'Orange', value: '#f76b15' },
  { name: 'Yellow', value: '#ffc53d' },
  { name: 'Green', value: '#30a46c' },
  { name: 'Teal', value: '#12a594' },
  { name: 'Blue', value: '#0090ff' },
  { name: 'Indigo', value: '#3e63dd' },
  { name: 'Purple', value: '#8e4ec6' },
  { name: 'Pink', value: '#d6409f' },
  { name: 'Graphite', value: '#646464' },
];

/** `project_icon_choice` and `set_project_icon` reply: which icon the project uses. */
export type ProjectIconSummary = { kind: 'auto' | 'image' | 'emoji' | 'color'; value?: string };
/** What `set_project_icon` takes as `icon`; null resets to Automatic. */
type IconRequest = { kind: 'image'; path?: string; data?: string } | { kind: 'emoji' | 'color'; value: string } | null;

export type ProjectIconHost = {
  call<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  modal(title: string, body: string, cls?: string): HTMLDialogElement;
  closeModal(): void;
  notifyError(text: string): void;
  /** The icon changed: forget the cached one and redraw. */
  changed(projectId: string): void;
};

type MenuItem = { id: string; label: string; icon?: string; leading?: string; description?: string; selected?: boolean; heading?: string; separator?: boolean };
export type ProjectIconMenu = { title: string; actions: true; width: number; point?: { x: number; y: number }; items: MenuItem[]; onSelect(id: string): Promise<void> };

/** The menu for one project, built from its current choice. */
export async function projectIconMenu(host: ProjectIconHost, project: { id: string; title: string }, point?: { x: number; y: number }): Promise<ProjectIconMenu> {
  const current = await host.call<ProjectIconSummary>('project_icon_choice', { projectId: project.id });
  const set = async (icon: IconRequest): Promise<void> => {
    await host.call<ProjectIconSummary>('set_project_icon', { projectId: project.id, icon });
    host.changed(project.id);
  };
  return {
    title: `Icon for ${project.title}`, actions: true, width: 260, point,
    items: [
      { id: 'auto', label: 'Automatic', icon: 'spark', description: 'From the project folder', selected: current.kind === 'auto' },
      { id: 'image', label: 'Choose image…', icon: 'images', selected: current.kind === 'image' },
      { id: 'emoji', label: 'Emoji…', icon: 'edit', description: current.kind === 'emoji' ? current.value : undefined, selected: current.kind === 'emoji' },
      ...PROJECT_ICON_COLORS.map((color, index) => ({
        id: `color:${color.value}`, label: color.name, heading: index ? undefined : 'Color',
        leading: `<span class="project-icon-swatch" style="--swatch:${color.value}" aria-hidden="true"></span>`,
        selected: current.kind === 'color' && current.value === color.value,
      })),
    ],
    async onSelect(id) {
      if (id === 'auto') await set(null);
      else if (id === 'image') await chooseImage(host, set);
      else if (id === 'emoji') showEmojiDialog(host, project.title, current.kind === 'emoji' ? current.value ?? '' : '', set);
      else if (id.startsWith('color:')) await set({ kind: 'color', value: id.slice('color:'.length) });
    },
  };
}

/** The desktop picks a path natively (read once there); a browser reads the file and sends its bytes. */
async function chooseImage(host: ProjectIconHost, set: (icon: IconRequest) => Promise<void>): Promise<void> {
  if (nativeDesktop) {
    const path = await (await import('@tauri-apps/plugin-dialog')).open({ title: 'Choose a project icon', multiple: false, filters: [{ name: 'Images', extensions: ['png', 'svg', 'ico'] }] });
    if (typeof path === 'string') await set({ kind: 'image', path });
    return;
  }
  const input = document.createElement('input');
  input.type = 'file';
  input.accept = IMAGE_TYPES;
  input.hidden = true;
  input.dataset.projectIconFile = '';
  input.addEventListener('change', () => {
    const file = input.files?.[0];
    input.remove();
    if (!file) return;
    if (file.size > MAX_IMAGE_BYTES) { host.notifyError('Choose an image up to 256 KB.'); return; }
    void readDataUrl(file).then(data => set({ kind: 'image', data })).catch(error => host.notifyError(error instanceof Error ? error.message : String(error)));
  }, { once: true });
  input.addEventListener('cancel', () => input.remove(), { once: true });
  document.body.append(input);
  input.click();
}

function readDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(new Error('That image could not be read.'));
    reader.readAsDataURL(file);
  });
}

/** One emoji, typed or picked with the system emoji picker; the native check has the last word. */
function showEmojiDialog(host: ProjectIconHost, title: string, current: string, set: (icon: IconRequest) => Promise<void>): void {
  const dialog = host.modal(`Emoji for ${title}`, `<form id="project-emoji-form"><label for="project-emoji" class="field-label">Emoji</label><input id="project-emoji" name="emoji" value="${escape(current)}" maxlength="32" autocomplete="off" spellcheck="false" placeholder="🐼" required><p class="project-emoji-error" role="alert" hidden></p><div class="dialog-footer"><button type="button" class="secondary-button" data-action="close-dialog">Cancel</button><button type="submit" class="primary-button">Save</button></div></form>`, 'compact-dialog');
  const form = dialog.querySelector<HTMLFormElement>('#project-emoji-form')!;
  const input = form.querySelector<HTMLInputElement>('#project-emoji')!;
  const error = form.querySelector<HTMLElement>('.project-emoji-error')!;
  input.select();
  // A composing Enter (keyCode 229 in WKWebView) must not submit the form.
  input.addEventListener('keydown', event => { if (event.key === 'Enter' && isImeKey(event)) event.preventDefault(); });
  input.addEventListener('input', () => { error.hidden = true; });
  form.addEventListener('submit', event => {
    event.preventDefault();
    event.stopPropagation();
    const submit = form.querySelector<HTMLButtonElement>('[type="submit"]')!;
    if (submit.disabled) return;
    submit.disabled = true;
    void set({ kind: 'emoji', value: input.value }).then(() => {
      if (dialog.open && form.isConnected) host.closeModal();
    }, failure => {
      error.textContent = failure instanceof Error ? failure.message : String(failure);
      error.hidden = false;
      input.focus();
    }).finally(() => { submit.disabled = false; });
  });
}
