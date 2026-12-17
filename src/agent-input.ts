import { t } from './i18n.ts';
import './agent-input.css';
import { call } from './bridge';
import { isImeKey } from './dom';
import type { RichContext } from './rich-markdown';
import type { AgentInputResponse, AgentQuestion, Session } from './types';
import { choiceRow, node, object, renderQuestion, text, type QuestionStep } from './agent-input-question';

export interface AgentInput { element: HTMLFormElement; focus(): void; dispose(): void; }
type ObjectValue = Record<string, unknown>;
const UNSUPPORTED_QUESTION = 'This question format is not supported. Skip it to let the agent continue.';
const BACK = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M14.5 6l-6 6 6 6"/></svg>';

export async function readAgentImageCheckout(sessionId: string, projectId?: string): Promise<string> {
  const owner = projectId ?? (await call<Session>('get_task', { sessionId })).projectId;
  if (!owner) throw new Error('This task has no local checkout.');
  const checkoutId = await call<string>('workspace_checkout_id', { projectId: owner, sessionId });
  if (!checkoutId) throw new Error('Could not verify the task checkout.');
  return checkoutId;
}

/** One retained panel per request; answers stay local and are never written to storage.
 *  Questions step one at a time; `form` and `url` requests share the same shell. */
export function createAgentInput(sessionId: string, requestId: string, data: unknown, resolved: () => void, remote = false, readCheckout = () => readAgentImageCheckout(sessionId)): AgentInput {
  const request = object(data) ? data : {};
  const questions = request.kind === 'questions';
  const element = node('form', 'agent-input');
  element.dataset.requestId = requestId; element.dataset.kind = text(request.kind);
  element.noValidate = questions;
  element.setAttribute('aria-label', questions ? t('Agent questions') : t('Integration request'));
  const progress = node('div', 'agent-input-progress'); progress.setAttribute('aria-hidden', 'true'); progress.hidden = true;
  const head = node('div', 'agent-input-head');
  const back = node('button', 'agent-input-back'); back.type = 'button'; back.innerHTML = BACK; back.append(t('Back')); back.hidden = true;
  const label = node('span', 'agent-input-label', questions ? 'Question' : t('Input needed'));
  const counter = node('span', 'agent-input-counter'); counter.setAttribute('aria-live', 'polite'); counter.hidden = true;
  head.append(back, label, counter);
  const fields = node('fieldset', 'agent-input-fields');
  const error = node('p', 'agent-input-error'); error.setAttribute('role', 'alert'); error.hidden = true;
  const actions = node('div', 'agent-input-actions');
  const cancel = node('button', 'agent-input-skip', questions ? 'Skip' : t('Cancel')); cancel.type = 'button';
  const hint = node('span', 'agent-input-hint'); hint.setAttribute('aria-hidden', 'true');
  const decline = node('button', 'ds-btn', t('Decline')); decline.type = 'button';
  const submit = node('button', 'ds-btn-primary', questions ? 'Submit' : t('Continue')); submit.type = 'submit';
  actions.append(cancel, hint); if (!questions) actions.append(decline); actions.append(submit);
  element.append(progress, head, fields, error, actions);
  let disposed = false, pending = false, step = 0;
  let steps: QuestionStep[] = [];
  let response: () => AgentInputResponse;
  const fail = (message: string) => { error.textContent = message; error.hidden = false; };
  const submitLabel = () => !questions ? t('Continue') : step < steps.length - 1 ? 'Next' : 'Submit';
  // Questions may carry Markdown, images from this task's workspace, charts and HTML views.
  let checkout: Promise<string> | undefined;
  const richContext: RichContext = { image: async path => {
    if (remote) return call<string>('remote_workspace_image', { sessionId, path });
    const expectedCheckout = await (checkout ??= readCheckout());
    return call<string>('workspace_image', { sessionId, path, expectedCheckout });
  } };

  function show(index: number): void {
    step = index;
    steps.forEach((item, at) => { item.group.hidden = at !== index; });
    const current = steps[index]!, many = steps.length > 1;
    label.replaceChildren(current.header);
    counter.hidden = !many; counter.textContent = `${index + 1} of ${steps.length}`;
    progress.hidden = !many;
    [...progress.children].forEach((segment, at) => { (segment as HTMLElement).dataset.state = at < index ? 'done' : at === index ? 'current' : ''; });
    back.hidden = index === 0; submit.textContent = submitLabel(); error.hidden = true;
    hint.textContent = `${current.hasOptions ? '1–9 choose · ' : ''}↵ ${index < steps.length - 1 ? 'next' : 'submit'} · esc back to prompt`;
  }

  try {
    if (questions) {
      if (!Array.isArray(request.questions) || !request.questions.length || request.questions.length > 20) throw new Error(UNSUPPORTED_QUESTION);
      const ids = new Set<string>();
      steps = request.questions.map(raw => {
        if (!object(raw) || !text(raw.id) || !text(raw.question) || ids.has(raw.id as string)) throw new Error(UNSUPPORTED_QUESTION);
        ids.add(raw.id as string);
        const item = renderQuestion(raw as unknown as AgentQuestion, richContext);
        fields.append(item.group); return item;
      });
      progress.append(...steps.map(() => node('i')));
      show(0);
      response = () => {
        const answers: Record<string, string[]> = {};
        for (const [index, item] of steps.entries()) {
          try { answers[item.id] = item.read(); } catch (cause) { show(index); item.focus(); throw cause; }
        }
        return { answers };
      };
    } else if (request.kind === 'form') {
      if (text(request.message)) fields.append(node('p', 'agent-input-message', text(request.message)));
      const readers = renderSchema(fields, request.schema);
      response = () => ({ action: 'accept', content: Object.fromEntries(readers.flatMap(reader => {
        const value = reader.read(); return value === undefined ? [] : [[reader.name, value]];
      })) });
    } else if (request.kind === 'url') {
      const url = new URL(text(request.url));
      if (!['https:', 'http:'].includes(url.protocol) || url.username || url.password) throw new Error(t('This request does not contain a supported web address.'));
      fields.append(node('p', 'agent-input-message', text(request.message) || t('Complete the requested step in your browser, then continue.')));
      fields.append(node('p', 'agent-input-url', url.origin));
      const open = node('button', 'ds-btn', t('Open in browser')); open.type = 'button';
      open.title = url.href;
      open.addEventListener('click', async () => {
        open.disabled = true;
        try { await call('open_external_url', { url: url.href }); }
        catch (cause) { if (!disposed) fail(cause instanceof Error ? cause.message : String(cause)); }
        finally { if (!disposed && !pending) open.disabled = false; }
      });
      fields.append(open);
      response = () => ({ action: 'accept', content: null });
    } else throw new Error(t('This input format is not supported. Cancel to let the agent continue.'));
  } catch (cause) {
    steps.forEach(item => item.dispose()); steps = [];
    fields.replaceChildren(); submit.hidden = true; decline.hidden = true; hint.hidden = true; counter.hidden = true; progress.hidden = true;
    label.textContent = questions ? 'Question' : 'Input needed';
    fail(cause instanceof Error ? cause.message : String(cause));
    response = () => { throw new Error(t('This input format is not supported.')); };
  }

  async function send(value: AgentInputResponse): Promise<void> {
    if (disposed || pending) return;
    pending = true; fields.disabled = true;
    element.querySelectorAll<HTMLButtonElement>('.agent-input-head button,.agent-input-actions button').forEach(button => { button.disabled = true; });
    error.hidden = true; submit.textContent = t('Sending…'); submit.setAttribute('aria-busy', 'true');
    try {
      await call('respond_user_input', { sessionId, requestId, response: value, attended: true });
      if (!disposed) resolved();
    } catch (cause) {
      if (!disposed) fail(cause instanceof Error ? cause.message : String(cause));
    } finally {
      pending = false;
      if (!disposed) {
        fields.disabled = false; element.querySelectorAll<HTMLButtonElement>('.agent-input-head button,.agent-input-actions button').forEach(button => { button.disabled = false; });
        submit.textContent = submitLabel(); submit.removeAttribute('aria-busy');
      }
    }
  }
  element.addEventListener('submit', event => {
    event.preventDefault(); event.stopPropagation();
    if (disposed || pending || submit.hidden) return;
    try {
      // Next validates only this step; the last step sends every answer.
      if (questions && step < steps.length - 1) { steps[step]!.read(); show(step + 1); steps[step]!.focus(); return; }
      if (element.reportValidity()) void send(response());
    } catch (cause) { fail(cause instanceof Error ? cause.message : String(cause)); }
  });
  back.addEventListener('click', () => { if (step > 0) { show(step - 1); steps[step]!.focus(); } });
  cancel.addEventListener('click', () => { void send(questions ? { answers: {} } : { action: 'cancel', content: null }); });
  decline.addEventListener('click', () => { void send({ action: 'decline', content: null }); });
  element.addEventListener('keydown', event => onKey(event));
  function onKey(event: KeyboardEvent): void {
    if (event.defaultPrevented || isImeKey(event) || event.metaKey || event.ctrlKey || event.altKey) return;
    const target = event.target as HTMLElement;
    const choice = target instanceof HTMLInputElement && (target.type === 'radio' || target.type === 'checkbox');
    if (event.key === 'Escape') {
      // Docked in the composer, Escape hands the keyboard back to the prompt; skipping stays the explicit Skip button.
      const prompt = element.closest('#composer')?.querySelector<HTMLTextAreaElement>('#prompt');
      if (prompt) { event.preventDefault(); prompt.focus(); }
      return;
    }
    if (pending) return;
    if (event.key === 'Enter' && choice && !event.shiftKey) { event.preventDefault(); element.requestSubmit(submit); return; }
    const current = steps[step];
    if (!current) return;
    const typing = target.matches('input:not([type=radio],[type=checkbox]),textarea,select');
    if (/^[1-9]$/.test(event.key) && !typing) { if (current.pick(Number(event.key) - 1)) event.preventDefault(); return; }
    if ((event.key === 'ArrowDown' || event.key === 'ArrowUp') && !event.shiftKey) {
      const rows = current.rows(), at = rows.indexOf(target);
      if (at < 0) return;
      event.preventDefault();
      rows[Math.max(0, Math.min(rows.length - 1, at + (event.key === 'ArrowDown' ? 1 : -1)))]!.focus();
    }
  }
  return { element,
    focus() { if (steps[step]) steps[step].focus(); else element.querySelector<HTMLElement>('input,select,.agent-input-fields button,.agent-input-actions button:not([hidden])')?.focus({ preventScroll: true }); },
    dispose() {
      disposed = true;
      steps.forEach(item => item.dispose());
      element.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>('input,textarea').forEach(input => { input.value = ''; });
      element.remove();
    } };
}

type FieldReader = { name: string; read(): unknown };
function renderSchema(host: HTMLElement, raw: unknown): FieldReader[] {
  const unsupported = () => new Error(t('This integration asks for a form format that PandaCode cannot display yet. Cancel this request to continue.'));
  if (!object(raw) || raw.type !== 'object' || !object(raw.properties) || Object.keys(raw.properties).length > 30) throw unsupported();
  const topKeys = new Set(['type', 'properties', 'required', 'title', 'description', 'additionalProperties', '$schema', '$id']);
  if (Object.keys(raw).some(key => !topKeys.has(key))) throw unsupported();
  if (raw.required !== undefined && (!Array.isArray(raw.required) || raw.required.some(name => typeof name !== 'string' || !Object.hasOwn(raw.properties as object, name)))) throw unsupported();
  const required = new Set(Array.isArray(raw.required) ? raw.required : []);
  const keys = new Set(['type', 'title', 'description', 'default', 'enum', 'enumNames', 'minimum', 'maximum', 'minLength', 'maxLength', 'format', 'items', 'minItems', 'maxItems', 'uniqueItems']);
  return Object.entries(raw.properties).map(([name, schema]) => {
    if (!object(schema) || Object.keys(schema).some(key => !keys.has(key))) throw unsupported();
    if (!['string', 'number', 'integer', 'boolean', 'array'].includes(text(schema.type))) throw unsupported();
    const isRequired = required.has(name), title = text(schema.title) || name;
    const field = node('label', 'agent-input-field');
    field.append(node('span', '', title + (isRequired ? '' : t(' (optional)'))));
    if (text(schema.description)) field.append(node('small', '', text(schema.description)));
    host.append(field);
    if (schema.type === 'array') {
      if (!object(schema.items) || schema.items.type !== 'string' || !Array.isArray(schema.items.enum) || schema.items.enum.some(value => typeof value !== 'string') || schema.items.enum.length > 30 || new Set(schema.items.enum).size !== schema.items.enum.length || Object.keys(schema.items).some(key => !['type', 'enum', 'enumNames'].includes(key))) throw unsupported();
      const group = node('div', 'agent-input-options'); group.setAttribute('role', 'group'); group.setAttribute('aria-label', title);
      field.replaceWith(node('div', 'agent-input-field')); const wrapper = host.lastElementChild!; wrapper.append(...field.childNodes, group);
      const choices = schema.items.enum.map((value, index) => {
        const input = node('input'); input.type = 'checkbox'; input.value = value;
        input.checked = Array.isArray(schema.default) && schema.default.includes(value);
        const labels = object(schema.items) && Array.isArray(schema.items.enumNames) ? schema.items.enumNames : [];
        group.append(choiceRow(input, node('strong', '', text(labels[index]) || value))); return input;
      });
      return { name, read() {
        const value = choices.filter(input => input.checked).map(input => input.value);
        if (typeof schema.minItems === 'number' && value.length < schema.minItems || typeof schema.maxItems === 'number' && value.length > schema.maxItems) throw new Error(t`Choose the requested number of options for “${title}”.`);
        return !isRequired && !value.length ? undefined : [...new Set(value)];
      } };
    }
    if (Array.isArray(schema.enum)) {
      if (!schema.enum.length || schema.enum.length > 50 || schema.enum.some(value => value === null || !['string', 'number', 'boolean'].includes(typeof value))) throw unsupported();
      const select = node('select'); select.required = isRequired; select.setAttribute('aria-label', title);
      select.append(new Option(t('Choose…'), ''));
      schema.enum.forEach((value, index) => select.append(new Option(Array.isArray(schema.enumNames) ? text(schema.enumNames[index]) || String(value) : String(value), String(index))));
      const defaultIndex = schema.enum.indexOf(schema.default); if (defaultIndex >= 0) select.value = String(defaultIndex);
      field.append(select);
      return { name, read: () => select.value === '' ? undefined : validate((schema.enum as unknown[])[Number(select.value)], schema, title) };
    }
    const input = node('input'); input.setAttribute('aria-label', title); input.autocomplete = 'off';
    input.type = schema.type === 'boolean' ? 'checkbox' : schema.type === 'string' ? 'text' : 'number';
    if (schema.type === 'string') {
      const format = text(schema.format);
      if (format && !['email', 'uri', 'date', 'date-time', 'password'].includes(format)) throw unsupported();
      input.type = ({ email: 'email', uri: 'url', date: 'date', 'date-time': 'datetime-local', password: 'password' } as Record<string, string>)[format] || 'text';
      if (typeof schema.minLength === 'number') input.minLength = schema.minLength;
      input.maxLength = typeof schema.maxLength === 'number' ? Math.min(8192, schema.maxLength) : 8192;
    } else if (schema.type !== 'boolean') {
      input.step = schema.type === 'integer' ? '1' : 'any';
      if (typeof schema.minimum === 'number') input.min = String(schema.minimum);
      if (typeof schema.maximum === 'number') input.max = String(schema.maximum);
    }
    input.required = isRequired && schema.type !== 'boolean';
    if (schema.type === 'boolean') { input.checked = schema.default === true; input.className = 'ds-toggle'; input.setAttribute('role', 'switch'); field.classList.add('agent-input-switch'); }
    else if (['string', 'number'].includes(typeof schema.default)) input.value = String(schema.default);
    field.append(input);
    return { name, read() {
      if (schema.type === 'boolean') return input.checked;
      if (!input.value && !isRequired) return undefined;
      const value = schema.format === 'date-time' ? new Date(input.value).toISOString() : schema.type === 'string' ? input.value : input.valueAsNumber;
      return validate(value, schema, title);
    } };
  });
}

function validate(value: unknown, schema: ObjectValue, title: string): unknown {
  const invalid = () => { throw new Error(t`Enter a valid value for “${title}”.`); };
  if (schema.type === 'string') {
    if (typeof value !== 'string') return invalid();
    if (typeof schema.minLength === 'number' && [...value].length < schema.minLength || typeof schema.maxLength === 'number' && [...value].length > schema.maxLength) return invalid();
    if (schema.format === 'email' && !/^[^\s@]+@[^\s@]+$/.test(value)) return invalid();
    if (schema.format === 'uri') { try { new URL(value); } catch { return invalid(); } }
    if (schema.format === 'date' && (!/^\d{4}-\d{2}-\d{2}$/.test(value) || !Number.isFinite(Date.parse(value)))) return invalid();
    if (schema.format === 'date-time' && (!/^\d{4}-\d{2}-\d{2}T.+(?:Z|[+-]\d\d:\d\d)$/i.test(value) || !Number.isFinite(Date.parse(value)))) return invalid();
  } else if (schema.type === 'number' || schema.type === 'integer') {
    if (typeof value !== 'number' || !Number.isFinite(value) || schema.type === 'integer' && !Number.isInteger(value)) return invalid();
    if (typeof schema.minimum === 'number' && value < schema.minimum || typeof schema.maximum === 'number' && value > schema.maximum) return invalid();
  } else if (schema.type === 'boolean' && typeof value !== 'boolean') return invalid();
  return value;
}
