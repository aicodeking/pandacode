import type { RichContext } from './rich-markdown';
import type { AgentQuestion } from './types';

type ObjectValue = Record<string, unknown>;
export const object = (value: unknown): value is ObjectValue => typeof value === 'object' && value !== null && !Array.isArray(value);
export const text = (value: unknown) => typeof value === 'string' ? value : '';
let nextControlId = 0;

export function node<K extends keyof HTMLElementTagNameMap>(tag: K, className = '', content = ''): HTMLElementTagNameMap[K] {
  const result = document.createElement(tag); result.className = className; result.textContent = content; return result;
}

/** Renders Markdown into `target`, keeping the plain text if rendering fails. */
function rich(target: HTMLElement, source: string, context: RichContext): void {
  target.textContent = source;
  void import('./rich-markdown').then(({ richMarkdown }) => richMarkdown(target, source, context)).catch(() => { target.textContent = source; });
}

const CHECK = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12.5l4.5 4.5L19 7.5"/></svg>';

/** One full-width choice row: keycap, label (and muted description), selection glyph. The real input stays, visually hidden. */
export function choiceRow(input: HTMLInputElement, title: HTMLElement, detail?: HTMLElement, key?: number): HTMLLabelElement {
  const label = node('label', 'agent-input-option');
  input.className = 'agent-input-native'; input.dataset.row = '';
  const cap = node('span', 'agent-input-key', key && key <= 9 ? String(key) : ''); cap.setAttribute('aria-hidden', 'true');
  const copy = node('span'); copy.append(title); if (detail) copy.append(detail);
  const mark = node('span', 'agent-input-mark'); mark.dataset.multi = String(input.type === 'checkbox'); mark.innerHTML = CHECK;
  label.append(input, cap, copy, mark);
  return label;
}

export interface QuestionStep {
  id: string; group: HTMLFieldSetElement; header: HTMLElement; hasOptions: boolean;
  /** The answer, or throws when the question still needs one. */
  read(): string[];
  /** Focusable rows in order: each choice, then the Other or answer field. */
  rows(): HTMLElement[];
  /** Picks row `index` the way a click would; false when there is no such row. */
  pick(index: number): boolean;
  focus(): void;
  dispose(): void;
}

export function renderQuestion(question: AgentQuestion, context: RichContext): QuestionStep {
  const group = node('fieldset', 'agent-input-question');
  const legend = node('legend');
  const body = node('div', 'agent-input-question-text'); rich(body, question.question, context);
  const more = node('button', 'agent-input-more', 'Show more'); more.type = 'button'; more.hidden = true;
  body.dataset.clamped = '';
  more.addEventListener('click', () => { delete body.dataset.clamped; more.hidden = true; });
  // Long Markdown clamps to three lines; the observer sees the box settle once it is laid out and once Markdown lands.
  const clamp = new ResizeObserver(() => { if (body.dataset.clamped !== undefined) more.hidden = body.scrollHeight <= body.clientHeight + 1; });
  clamp.observe(body);
  legend.append(body); group.append(legend, more);
  const header = node('span', 'agent-input-header');
  if (question.header) rich(header, question.header, context); else header.textContent = 'Question';
  const list = node('div', 'agent-input-options');
  group.append(list);
  const name = `agent-question-${++nextControlId}`;
  const choices: HTMLInputElement[] = [];
  const options = Array.isArray(question.options) && !question.isSecret ? question.options : [];
  if (options.length > 30) throw new Error('This question has too many options to display.');
  for (const option of options) {
    if (!object(option) || !text(option.label)) throw new Error('This question contains an unsupported option.');
    const input = node('input'); input.type = question.multiSelect ? 'checkbox' : 'radio'; input.name = name; input.value = option.label;
    choices.push(input);
    const title = node('strong'); rich(title, option.label, context);
    let detail: HTMLElement | undefined;
    if (option.description) { detail = node('small'); rich(detail, option.description, context); }
    list.append(choiceRow(input, title, detail, choices.length));
  }
  let custom: HTMLInputElement | undefined, other: HTMLInputElement | undefined;
  if (!choices.length || question.isOther !== false) {
    custom = node('input', 'agent-input-text'); custom.type = question.isSecret ? 'password' : 'text'; custom.autocomplete = 'off'; custom.spellcheck = !question.isSecret; custom.maxLength = 8192;
    custom.setAttribute('aria-label', question.header || question.question); custom.dataset.row = '';
    if (choices.length) {
      // "Other…" is the last row: its radio is chosen by typing into the inline field.
      const label = node('label', 'agent-input-option agent-input-custom');
      other = node('input', 'agent-input-native'); other.type = question.multiSelect ? 'checkbox' : 'radio'; other.name = name; other.tabIndex = -1; other.setAttribute('aria-label', 'Use other answer');
      const cap = node('span', 'agent-input-key', choices.length < 9 ? String(choices.length + 1) : ''); cap.setAttribute('aria-hidden', 'true');
      const mark = node('span', 'agent-input-mark'); mark.dataset.multi = String(Boolean(question.multiSelect)); mark.innerHTML = CHECK;
      custom.placeholder = 'Other…';
      const field = custom;
      field.addEventListener('input', () => { other!.checked = Boolean(field.value); });
      other.addEventListener('change', () => { if (other!.checked) field.focus(); });
      other.addEventListener('focus', () => field.focus());
      label.append(other, cap, field, mark); list.append(label);
    } else {
      const field = node('div', 'agent-input-answer');
      custom.placeholder = question.isSecret ? 'Private answer' : 'Your answer';
      field.append(custom);
      if (question.isSecret) field.append(secretControls(custom));
      list.append(field);
    }
  }
  const rows = (): HTMLElement[] => [...choices, ...(custom ? [custom] : [])];
  return {
    id: question.id, group, header, hasOptions: choices.length > 0, rows,
    read() {
      const values = choices.filter(input => input.checked).map(input => input.value);
      if (custom && (!choices.length || other?.checked) && custom.value.trim()) values.push(custom.value);
      if (!values.length) throw new Error(`Answer “${question.header || question.question}” before continuing.`);
      return values;
    },
    pick(index) {
      const row = rows()[index]; if (!row) return false;
      if (row === custom) { if (other && !other.checked) other.checked = Boolean(custom.value) || other.type === 'radio'; custom.focus(); return true; }
      const input = row as HTMLInputElement;
      input.checked = input.type === 'radio' || !input.checked;
      input.dispatchEvent(new Event('change', { bubbles: true }));
      input.focus();
      return true;
    },
    focus() { (choices.find(input => input.checked) ?? rows()[0])?.focus({ preventScroll: true }); },
    dispose() { clamp.disconnect(); },
  };
}

function secretControls(field: HTMLInputElement): HTMLElement {
  const wrap = node('span', 'agent-input-secret');
  const toggle = node('button', 'agent-input-reveal', 'Show'); toggle.type = 'button'; toggle.setAttribute('aria-pressed', 'false');
  toggle.addEventListener('click', () => {
    const shown = field.type === 'password';
    field.type = shown ? 'text' : 'password'; toggle.textContent = shown ? 'Hide' : 'Show'; toggle.setAttribute('aria-pressed', String(shown));
  });
  wrap.append(toggle, node('small', 'agent-input-note', 'Not saved'));
  return wrap;
}
