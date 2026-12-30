/* Settings → Notifications: whether desktop notifications are enabled, which events count,
 * whether they are limited to when PandaCode is unfocused, the macOS sound, and how much of
 * the task a notice may name. Choices are plain localStorage (notifications-model.ts); the
 * banner itself is drawn natively (notifications_show in src-tauri/src/notifications.rs). */
import { readSettings, saveSetting, SOUNDS, SOUND_NONE } from './notifications-model';

export const MASTER_TITLE = 'Enable notifications';
export const MASTER_DETAIL = 'Show a desktop notification when a task needs you or finishes. Turning this off hides and disables the settings below.';
export const ONLY_UNFOCUSED_TITLE = 'Only notify when PandaCode is not focused';
export const ONLY_UNFOCUSED_DETAIL = 'Show banners only while another app is in front. When off, notifications can also show while you work in PandaCode.';
export const FOCUSED_SOUND_TITLE = 'Play sound when PandaCode is focused';
export const FOCUSED_SOUND_DETAIL = 'Play the chosen sound while PandaCode is in front. With “Only notify when PandaCode is not focused” on, this covers approvals and questions only.';
export const HIDE_DETAILS_TITLE = 'Hide task details';
export const HIDE_DETAILS_DETAIL = 'Notifications say only that PandaCode needs you, never the task’s name.';

const row = (title: string, control: string, detail = '') =>
  `<div class="setting-row"><div><strong>${title}</strong>${detail ? `<small>${detail}</small>` : ''}</div>${control}</div>`;
const switchRow = (id: string, title: string, detail: string, checked: boolean) =>
  row(title, `<input type="checkbox" role="switch" class="settings-switch" id="${id}" aria-label="${title}" ${checked ? 'checked' : ''}>`, detail);

/** The master switch, the three purpose groups and the sound picker, drawn before the stored
 * choices arrive and corrected on mount. */
export function notificationsSettingsHtml(): string {
  const sounds = [SOUND_NONE, ...SOUNDS].map(sound => `<option value="${sound}">${sound === SOUND_NONE ? 'None' : sound}</option>`).join('');
  return `<div id="notifications-settings">
    <div class="settings-group">
      ${switchRow('notifications-enabled', MASTER_TITLE, MASTER_DETAIL, true)}
    </div>
    <h3 class="settings-heading">Events</h3>
    <div class="settings-group notifications-dependent" id="notifications-events">
      ${switchRow('notifications-approval', 'Approval requested', '', true)}
      ${switchRow('notifications-input', 'Input requested', '', true)}
      ${switchRow('notifications-finished', 'Task finished', '', false)}
      ${switchRow('notifications-failed', 'Task failed', '', false)}
    </div>
    <h3 class="settings-heading">Behavior and focus</h3>
    <div class="settings-group notifications-dependent" id="notifications-behavior">
      ${switchRow('notifications-only-unfocused', ONLY_UNFOCUSED_TITLE, ONLY_UNFOCUSED_DETAIL, true)}
      ${switchRow('notifications-sound-focused', FOCUSED_SOUND_TITLE, FOCUSED_SOUND_DETAIL, false)}
    </div>
    <h3 class="settings-heading">Sound and privacy</h3>
    <div class="settings-group notifications-dependent" id="notifications-sound-privacy">
      ${row('Sound', `<select id="notifications-sound" class="settings-select" aria-label="Sound">${sounds}</select>`, 'The macOS system sound played with a notification.')}
      ${switchRow('notifications-hide-details', HIDE_DETAILS_TITLE, HIDE_DETAILS_DETAIL, false)}
    </div>
  </div>`;
}

/** Wires the rows to the stored settings; a flip saves at once and survives the reload of this page.
 * The master switch also dims and disables every dependent group while it is off. */
export function mountNotificationsSettings(host: HTMLElement): () => void {
  const saved = readSettings(localStorage);
  const switches: { id: string; key: 'enabled' | 'onlyWhenUnfocused' | 'approval' | 'input' | 'finished' | 'failed' | 'soundWhenFocused' | 'hideDetails' }[] = [
    { id: 'notifications-enabled', key: 'enabled' },
    { id: 'notifications-approval', key: 'approval' },
    { id: 'notifications-input', key: 'input' },
    { id: 'notifications-finished', key: 'finished' },
    { id: 'notifications-failed', key: 'failed' },
    { id: 'notifications-only-unfocused', key: 'onlyWhenUnfocused' },
    { id: 'notifications-sound-focused', key: 'soundWhenFocused' },
    { id: 'notifications-hide-details', key: 'hideDetails' },
  ];
  for (const { id, key } of switches) {
    const input = host.querySelector<HTMLInputElement>(`#${id}`);
    if (input) input.checked = saved[key];
  }
  const sound = host.querySelector<HTMLSelectElement>('#notifications-sound');
  if (sound) sound.value = saved.sound;
  const setDependentsDisabled = (disabled: boolean) => {
    host.querySelectorAll<HTMLElement>('.notifications-dependent').forEach(group => {
      group.classList.toggle('is-disabled', disabled);
      if (disabled) group.setAttribute('aria-disabled', 'true');
      else group.removeAttribute('aria-disabled');
      group.querySelectorAll<HTMLInputElement | HTMLSelectElement>('input, select').forEach(control => { control.disabled = disabled; });
    });
  };
  setDependentsDisabled(!saved.enabled);
  const change = (event: Event) => {
    const target = event.target as HTMLInputElement | HTMLSelectElement;
    if (target instanceof HTMLInputElement && target.type === 'checkbox') {
      const match = switches.find(item => item.id === target.id);
      if (match) saveSetting(localStorage, match.key, target.checked);
      if (target.id === 'notifications-enabled') setDependentsDisabled(!target.checked);
    }
    if (target instanceof HTMLSelectElement && target.id === 'notifications-sound') saveSetting(localStorage, 'sound', target.value);
  };
  host.addEventListener('change', change);
  return () => host.removeEventListener('change', change);
}
