import { modelPickerVisibilityKey, showsInModelPicker } from './model-catalog';
import './provider-settings.css';
import { call, nativeDesktop, preview } from './bridge';
import { escape, icon, isImeKey } from './dom';
import { providerLogo } from './provider-logos';
import { infoMark } from './tooltip';
import type { ConnectionSnapshot } from './connections';
import type { ProviderId } from './types';
import { errorText } from './error-text';

type ClaudeMode = 'inherit' | 'subscription';
interface ClaudeStatus { mode: ClaudeMode; source: string; environmentVariables: string[]; endpoint: string | null; savedLogin: 'signedIn' | 'notSignedIn' | 'otherCredentials' | 'unknown'; conflict: boolean; }
const howProvidersWork = 'Each sign-in, key or plan here is used only by the agent it belongs to — the global environment variables are the one thing every harness gets. GLM Coding Plan, MiMo Token Plan and Alibaba Token Plan run through your installed Claude Code, and you pick them in the model selector. Named connections are extra setups of one agent. PandaCode needs no provider of its own: titles come from the agent running the task, project checks run your own test command, and Jev uses its own keys. Codex, when installed, also lists integrations and imports Codex conversations.';
const claudeHelp = 'Use current environment preserves your existing Claude setup. Prefer saved Claude login removes inherited API credentials, endpoints, and model routing overrides from new Claude processes in PandaCode. Claude settings, credential helpers, profiles, and organization policies can still affect authentication. Check /status in Claude to confirm.';
const refreshHelp = 'On by default. When PandaCode can’t read Claude usage — an expired login, a login it can’t read, a network error, or a rate limit once the server’s wait is over — it runs your own Claude Code at most once every 15 minutes (claude -p /usage, a local command: no model call, nothing billed). This lets Claude Code refresh and save its own login if it needs to, as when you open it, and PandaCode shows the usage it prints. PandaCode never writes Claude Code credentials. Off: an expired login shows the last saved usage until you open Claude Code.';
const codeModeHelp = 'Experimental and off by default. Opts in at startup for Claude Code 2.1.332 or newer. Applies on the next turn. Keep this on to resume tasks that started in Code Mode.';
const globalEnvHelp = 'These variables are added to every agent harness PandaCode starts — for example HTTP_PROXY, HTTPS_PROXY and NO_PROXY behind a proxy. Each provider can leave the global set out in its own card, and provider sign-in and endpoint settings always win. Values are saved on this computer: plain values are shown here and can be replaced, and secrets are kept in secure storage and never shown again.';
const envHelp = 'These variables are added whenever PandaCode starts this harness — for example HTTP_PROXY, HTTPS_PROXY and NO_PROXY behind a proxy. Provider sign-in and endpoint settings always win, and a named connection adds its own environment on top; values are saved on this computer, where plain values are shown and can be replaced, while secrets are kept in secure storage and never shown again.';
/** Shown on the Secret tickbox when the platform has no secure store (the browser preview, or a build without one). */
const secretUnavailable = 'Secrets need the desktop app’s secure storage. Plain variables still work here.';

/** One saved environment variable. A plain variable carries `value`; a secret one has no `value` at all. */
interface EnvEntry { name: string; secret: boolean; value?: string }


interface Configuration {
  executablePaths: Record<string, string>;
  globalEnvironment?: EnvEntry[];
  environment?: Record<string, EnvEntry[]>;
  useGlobalEnvironment?: Record<string, boolean>;
  providers?: [string, string][];
  glmKeySaved: boolean;
  glmKeyFromEnvironment: boolean;
  deepseekKeySaved: boolean;
  deepseekKeyFromEnvironment: boolean;
  commandcodeKeySaved: boolean;
  commandcodeKeyFromEnvironment: boolean;
  mimoKeySaved: boolean;
  mimoKeyFromEnvironment: boolean;
  alibabaKeySaved: boolean;
  alibabaKeyFromEnvironment: boolean;
  mimoEndpoint: string | null;
  mimoEndpoints: { id: string; url: string; label: string }[];
  secureStorageAvailable: boolean;
  credentialStorageError?: string | null;
  claudeConnectionMode?: ClaudeMode;
  /** Usage checks may run Claude Code to refresh an expired login (on by default). */
  claudeCliRefresh?: boolean;
  /** Claude Code Mode is enabled for new Claude turns (off by default). */
  claudeCodeMode?: boolean;
}

/** Key-based connections share one form/status/remove pattern; the native side owns the secret. */
const keyed = {
  glm: { env: 'ZAI_API_KEY', save: 'provider_save_glm_key', remove: 'provider_remove_glm_key', saved: 'GLM key saved. Choose GLM Coding Plan in the model selector.', savedFlag: 'glmKeySaved', envFlag: 'glmKeyFromEnvironment' },
  mimo: { env: 'MIMO_API_KEY', save: 'provider_save_mimo_key', remove: 'provider_remove_mimo_key', saved: 'MiMo key saved. Choose MiMo Token Plan in the model selector.', savedFlag: 'mimoKeySaved', envFlag: 'mimoKeyFromEnvironment' },
  alibaba: { env: 'ALIBABA_TOKEN_PLAN_API_KEY', save: 'provider_save_alibaba_key', remove: 'provider_remove_alibaba_key', saved: 'Alibaba Token Plan key saved. Choose Alibaba Token Plan in the model selector.', savedFlag: 'alibabaKeySaved', envFlag: 'alibabaKeyFromEnvironment' },
  deepseek: { env: 'DEEPSEEK_API_KEY', save: 'provider_save_deepseek_key', remove: 'provider_remove_deepseek_key', saved: 'DeepSeek key saved. Choose DeepSeek in the model selector.', savedFlag: 'deepseekKeySaved', envFlag: 'deepseekKeyFromEnvironment' },
  commandcode: { env: 'COMMAND_CODE_API_KEY', save: 'provider_save_commandcode_key', remove: 'provider_remove_commandcode_key', saved: 'Command Code key saved. Choose Command Code in the model selector.', savedFlag: 'commandcodeKeySaved', envFlag: 'commandcodeKeyFromEnvironment' },
} as const;
type KeyedProvider = keyof typeof keyed;

// ----- Custom ACP agents -----
// The list in the native registry (`acp-clients.json`) is the source of truth; these
// views carry names only — secret values never reach the webview, and plain values
// come back only when the host includes them (see `AcpClientView.env[].value`).

/** One configured generic ACP client, as `acp_client_list` returns it. `resolved` is the
 *  command's discovered executable, or null while it cannot be found. */
export interface AcpClientView {
  id: string; displayName: string; command: string; args: string[];
  env: { name: string; secret: boolean; /** The stored value, plain entries only, echoed back so an edit never resets a saved variable. Secret values never round-trip. */ value?: string }[];
  cwd: string | null; enabled: boolean; liveSteering: boolean; icon: string | null; color: string | null; createdAt: number; resolved: string | null;
  /** In the architect team pool; absent in older replies reads as false. */
  teamPool?: boolean;
}
/** The full editable form `acp_client_create`/`acp_client_update` take; update replaces the whole entry,
 *  so every field is sent. `enabled: null` keeps the entry's current state. */
export interface AcpClientInput {
  displayName: string; command: string; args: string[];
  env: { name: string; value: string; secret: boolean }[];
  cwd: string | null; enabled: boolean | null; liveSteering: boolean; icon: string | null; color: string | null; teamPool: boolean;
}
/** One `acp_client_test` outcome: a discovery session (`initialize`, `session/new`), never a prompt. */
export interface AcpTestOutcome { ok: boolean; error?: string; models: number }
const acpClientsHelp = 'Any agent that speaks the Agent Client Protocol over stdio can be added here. PandaCode launches it with exactly the command, arguments and environment saved below and discovers its models when you test the connection. Secret values are stored in the app’s secure storage and never shown again.';
const acpPoolHelp = 'Architect teams can staff workers on this agent only after Model routing settings (Panda Router) also give it a tier ranking. Auto-routing never picks an agent without one.';

/** The saved-variable list and add form for one provider, or `*` for the global set. */
function envEditor(key: string): string {
  return `<div class="connection-env-list" data-env-list="${key}"></div>
    <form data-env-provider="${key}"><div class="connection-input-row"><input class="connection-env-name" aria-label="Variable name" placeholder="NAME" maxlength="128" autocomplete="off" spellcheck="false"><input class="connection-env-value" aria-label="Variable value" placeholder="value" maxlength="4096" autocomplete="off" spellcheck="false"><label class="connection-secret"><input type="checkbox" data-env-secret> Secret</label><button class="secondary-button" type="submit">Add</button></div></form>`;
}

/** A saved variable's value area: its plain value, or a mask for a secret. Never the real secret. */
function envValueArea(entry: EnvEntry): string {
  return entry.secret
    ? '<span class="connection-env-masked" title="Hidden value"><span aria-hidden="true">••••••••</span><span class="sr-only">Hidden value</span></span>'
    : `<code class="connection-env-value">${escape(entry.value ?? '')}</code>`;
}

/** Per-provider collapsed environment section with the global-set toggle. */
function envDetails(provider: string): string {
  return `<div class="ds-row"><label class="ds-row-title" for="model-picker-show-${provider}">Show in model picker</label><input type="checkbox" role="switch" class="ds-toggle" id="model-picker-show-${provider}" data-model-picker-show="${provider}" ${showsInModelPicker(provider as ProviderId) ? 'checked' : ''}></div>
  <details class="connection-env"><summary>Environment variables ${icon('chevron')}</summary>
    <label class="connection-env-global"><input type="checkbox" data-use-global="${provider}"> Use global environment variables</label>
    ${envEditor(provider)}
    <small>${escape(envHelp)}</small>
  </details>`;
}

const remoteSignIn = '<p class="connection-remote-sign-in">Signing Claude Code or Codex in on another of your computers? <button type="button" class="connection-link-button" data-section="remote" data-reveal="#agent-sign-in" data-reveal-missing="Couldn’t find the agent sign-in section. Open Settings → Remote access.">Remote access › Agent sign-in</button></p>';

/** A plain card for a harness without setup copy of its own: executable location and environment variables. */
function generatedCard(id: string, name: string): string {
  if (id === 'local') return `<details class="connection-card"><summary><h3>${providerLogo('local')}Local Models</h3><span class="connection-state">Built in</span>${icon('chevron')}</summary><button type="button" class="secondary-button" data-action="local-models-settings">Open Local Models Settings</button></details>`;
  return `<details class="connection-card"><summary><h3>${providerLogo(id as ProviderId)}${escape(name)}</h3><span class="connection-state"></span>${icon('chevron')}</summary>${id === 'codex' ? remoteSignIn : ''}${pathForm(id, `${name} executable`, `/path/to/${id}`)}${envDetails(id)}</details>`;
}

function keyForm(provider: KeyedProvider, label: string): string {
  return `<form id="${provider}-key-form" data-key-provider="${provider}"><label for="${provider}-key">${escape(label)}</label><div class="connection-input-row"><input id="${provider}-key" type="password" autocomplete="off" spellcheck="false" placeholder="Enter API key" maxlength="4096"><button class="primary-button" type="submit">Save key</button></div></form>
      <div class="connection-key-status"><span id="${provider}-key-status" role="status">Checking connection…</span><button type="button" class="secondary-button" id="remove-${provider}-key" data-remove-key="${provider}" hidden>Remove saved key</button></div>`;
}

export function mountProviderSettings(host: HTMLElement, saved: () => Promise<unknown>, named?: { harnesses: { id: ProviderId; name: string; installed?: boolean }[]; saved: (snapshot: ConnectionSnapshot) => void }): () => void {
  let disposed = false, pending = false, unmountNamed: (() => void) | undefined;
  let configurationRevision = 0, generatedMounted = false;
  const editedPaths = new Set<HTMLInputElement>();
  host.classList.add('provider-connections');
  host.innerHTML = `<div class="settings-heading"><h3>Sign-ins and keys</h3>${infoMark(howProvidersWork, 'How providers relate to agents')}<span class="sr-only">${escape(howProvidersWork)}</span></div>${named ? '<section id="named-connections"></section>' : ''}
    <section class="connection-card" id="custom-agents" aria-label="Custom ACP agents"><div class="settings-heading"><h3>Custom ACP agents</h3>${infoMark(acpClientsHelp, 'About custom ACP agents')}<span class="sr-only">${escape(acpClientsHelp)}</span></div><ul class="named-connections" data-acp-list></ul><div data-acp-slot></div></section>
    <details class="connection-card" id="global-environment"><summary><h3>Global environment variables</h3><span class="connection-state"></span>${icon('chevron')}</summary>
      <p>Added to every agent harness PandaCode starts — for example <code>HTTP_PROXY</code>, <code>HTTPS_PROXY</code> and <code>NO_PROXY</code> behind a proxy.${infoMark(globalEnvHelp, 'How the global environment is applied')}<span class="sr-only">${escape(globalEnvHelp)}</span></p>
      ${envEditor('*')}
    </details>
    <details class="connection-card" id="claude-connection"><summary><h3>${providerLogo('claude')}Claude Code</h3><span class="connection-state"></span>${icon('chevron')}</summary>
      <div class="connection-auth-label"><label for="claude-connection-mode">Claude connection</label><span class="sr-only" id="claude-connection-help">${escape(claudeHelp)}</span></div>
      <div class="connection-select"><select id="claude-connection-mode" aria-describedby="claude-connection-help"><option value="inherit">Use current environment</option><option value="subscription">Prefer saved Claude login</option></select>${infoMark(claudeHelp, 'About Claude connection')}</div>
      <div class="ds-row connection-renew-row"><span class="ds-row-main"><label class="ds-row-title" for="claude-cli-refresh">Let PandaCode ask Claude Code for usage when it can’t read it</label><span class="sr-only" id="claude-cli-refresh-help">${escape(refreshHelp)}</span></span><span class="ds-row-trail">${infoMark(refreshHelp, 'About asking Claude Code for usage')}<input type="checkbox" role="switch" class="ds-toggle" id="claude-cli-refresh" aria-describedby="claude-cli-refresh-help" checked></span></div>
      <div class="ds-row connection-renew-row"><span class="ds-row-main"><label class="ds-row-title" for="claude-code-mode">Enable Claude Code Mode</label><span class="sr-only" id="claude-code-mode-help">${escape(codeModeHelp)}</span></span><span class="ds-row-trail">${infoMark(codeModeHelp, 'About Claude Code Mode')}<input type="checkbox" role="switch" class="ds-toggle" id="claude-code-mode" aria-describedby="claude-code-mode-help"></span></div>
      <div class="connection-key-status"><span class="claude-auth-source" role="status">Checking Claude login…</span><button type="button" class="secondary-button" data-check-claude>Check login</button><span class="claude-auth-details"></span></div>
      <p class="claude-auth-endpoint" hidden></p><p class="claude-auth-conflict" hidden>Environment credentials can override your saved Claude login.</p><p class="claude-auth-login" hidden></p>
      <a href="https://code.claude.com/docs/en/authentication" target="_blank" rel="noopener noreferrer">Claude sign-in help ${icon('forward')}</a>
      ${remoteSignIn}
      ${pathForm('claude', 'Claude Code executable', '/path/to/claude')}
      ${envDetails('claude')}
    </details>
    <details class="connection-card"><summary><h3>${providerLogo('glm')}GLM Coding Plan<small>via Claude Code</small></h3><span class="connection-state"></span>${icon('chevron')}</summary>
      <p>Use a Z.ai Coding Plan key with your installed Claude Code. Your regular Claude account stays separate.</p>
      ${keyForm('glm', 'Z.ai API key')}
      <a href="https://docs.z.ai/devpack/tool/claude" target="_blank" rel="noopener noreferrer">Coding Plan setup ${icon('forward')}</a>
      ${envDetails('glm')}
    </details>
    <details class="connection-card"><summary><h3>${providerLogo('mimo')}MiMo Token Plan<small>Xiaomi, via Claude Code</small></h3><span class="connection-state"></span>${icon('chevron')}</summary>
      <p>Use your Token Plan (or pay-as-you-go) key with your installed Claude Code. Pick the cluster shown on your Token Plan page; keys look like <code>tp-…</code>, <code>ttp-…</code> or <code>sk-…</code>.</p>
      <label for="mimo-endpoint">Endpoint</label><div class="connection-select"><select id="mimo-endpoint" aria-describedby="mimo-endpoint-hint"><option value="">Choose your cluster…</option></select></div>
      <small id="mimo-endpoint-hint" class="connection-endpoint-hint" data-live></small>
      ${keyForm('mimo', 'MiMo API key')}
      <a href="https://platform.xiaomimimo.com/token-plan" target="_blank" rel="noopener noreferrer">Token Plan ${icon('forward')}</a>
      ${envDetails('mimo')}
    </details>
    <details class="connection-card"><summary><h3>${providerLogo('alibaba')}Alibaba Token Plan<small>Model Studio, via Claude Code</small></h3><span class="connection-state"></span>${icon('chevron')}</summary>
      <p>Use your Model Studio Token Plan key (it starts with <code>sk-sp-</code>) with your installed Claude Code. A Coding Plan or pay-as-you-go key is rejected with 401.</p>
      <small class="connection-endpoint-hint">https://token-plan.ap-southeast-1.maas.aliyuncs.com/apps/anthropic</small>
      ${keyForm('alibaba', 'Alibaba Token Plan API key')}
      <a href="https://www.alibabacloud.com/help/en/model-studio/claude-code-token-plan" target="_blank" rel="noopener noreferrer">Token Plan setup ${icon('forward')}</a>
      ${envDetails('alibaba')}
    </details>
    <details class="connection-card"><summary><h3>${providerLogo('opencode')}OpenCode</h3><span class="connection-state"></span>${icon('chevron')}</summary><p>Uses the accounts and models configured in OpenCode. Sign in once with <code>opencode auth login</code>.</p><p>Choose which OpenCode models appear in the model selector in Settings → Agents.</p><a href="https://opencode.ai/docs/" target="_blank" rel="noopener noreferrer">Install & sign in ${icon('forward')}</a>${pathForm('opencode', 'OpenCode executable', '/path/to/opencode')}${envDetails('opencode')}</details>
    <details class="connection-card"><summary><h3>${providerLogo('antigravity')}Antigravity</h3><span class="connection-state"></span>${icon('chevron')}</summary><p>Connect the official Google Antigravity ACP server. Without it, PandaCode uses the <code>agy</code> CLI's <code>agy acp --process-per-session</code> server.</p><a href="https://antigravity.google/docs/ide/extensions" target="_blank" rel="noopener noreferrer">Get the official ACP server ${icon('forward')}</a>${pathForm('antigravity', 'Antigravity ACP executable', '/path/to/agy_acp_server.par')}${envDetails('antigravity')}</details>
    <details class="connection-card"><summary><h3>${providerLogo('grok')}Grok Build<small>xAI, via ACP</small></h3><span class="connection-state"></span>${icon('chevron')}</summary><p>Uses your Grok sign-in and models. Install with <code>curl -fsSL https://x.ai/cli/install.sh | bash</code>, then run <code>grok login</code> once; PandaCode talks to <code>grok agent stdio</code>.</p><a href="https://docs.x.ai/build/overview" target="_blank" rel="noopener noreferrer">Grok Build docs ${icon('forward')}</a>${pathForm('grok', 'Grok executable', '/path/to/grok')}${envDetails('grok')}</details>
    <details class="connection-card"><summary><h3>${providerLogo('pi')}Pi</h3><span class="connection-state"></span>${icon('chevron')}</summary><p>Uses the accounts, models and extensions configured in Pi. Install Pi and sign in from its CLI before starting a task.</p><a href="https://github.com/earendil-works/pi" target="_blank" rel="noopener noreferrer">Install Pi ${icon('forward')}</a>${pathForm('pi', 'Pi executable', '/path/to/pi')}${envDetails('pi')}</details>
    <details class="connection-card"><summary><h3>${providerLogo('omp')}Oh My Pi<small>omp</small></h3><span class="connection-state"></span>${icon('chevron')}</summary><p>A Pi fork with its own accounts and models. Install it with <code>bun install -g @oh-my-pi/pi-coding-agent</code>, then sign in from the <code>omp</code> CLI before starting a task.</p><a href="https://github.com/can1357/oh-my-pi" target="_blank" rel="noopener noreferrer">Install omp ${icon('forward')}</a>${pathForm('omp', 'omp executable', '/path/to/omp')}${envDetails('omp')}</details>
    <details class="connection-card"><summary><h3>${providerLogo('deepseek')}DeepSeek<small>DeepSeek Harness, via ACP</small></h3><span class="connection-state"></span>${icon('chevron')}</summary><p>Install with <code>npm i -g @deepseek-ai/dsh</code>. A key is optional: DeepSeek can use its own stored credentials.</p>
      ${keyForm('deepseek', 'DeepSeek API key')}
      <a href="https://platform.deepseek.com/api_keys" target="_blank" rel="noopener noreferrer">Get an API key ${icon('forward')}</a>${pathForm('deepseek', 'DeepSeek executable', '/path/to/dsh')}${envDetails('deepseek')}</details>
    <details class="connection-card"><summary><h3>${providerLogo('commandcode')}Command Code<small>via ACP</small></h3><span class="connection-state"></span>${icon('chevron')}</summary><p>Install with <code>npm i -g command-code</code>, then sign in once with <code>command-code login</code>. A key is optional: either one authenticates the same account.</p>
      ${keyForm('commandcode', 'Command Code API key')}
      <a href="https://commandcode.ai/docs/acp" target="_blank" rel="noopener noreferrer">Command Code docs ${icon('forward')}</a>${pathForm('commandcode', 'Command Code executable', '/path/to/command-code')}${envDetails('commandcode')}</details>
    <details class="connection-card"><summary><h3>${providerLogo('cline')}Cline<small>via ACP</small></h3><span class="connection-state"></span>${icon('chevron')}</summary><p>Install with <code>npm i -g cline</code>, then sign in once with <code>cline auth</code> (or set <code>CLINE_API_KEY</code>). PandaCode talks to <code>cline --acp</code> and uses the provider and models chosen in Cline.</p><div class="connection-model-actions"><a href="https://docs.cline.bot/usage/cli-overview" target="_blank" rel="noopener noreferrer">Cline CLI docs ${icon('forward')}</a><a href="https://docs.cline.bot/usage/acp" target="_blank" rel="noopener noreferrer">ACP details ${icon('forward')}</a><a href="https://docs.cline.bot/usage/tui" target="_blank" rel="noopener noreferrer">TUI docs ${icon('forward')}</a></div>${pathForm('cline', 'Cline executable', '/path/to/cline')}${envDetails('cline')}</details>
    <details class="connection-card"><summary><h3>${providerLogo('github-copilot')}GitHub Copilot CLI<small>GitHub Copilot, via ACP</small></h3><span class="connection-state"></span>${icon('chevron')}</summary><p>Install with <code>npm install -g @github/copilot</code>, then run <code>copilot login</code> in a terminal. PandaCode uses the CLI sign-in; GitHub credentials stay with Copilot CLI.</p><div class="connection-model-actions"><a href="https://docs.github.com/en/copilot/how-tos/set-up/install-copilot-cli" target="_blank" rel="noopener noreferrer">Install and sign in ${icon('forward')}</a><a href="https://docs.github.com/en/copilot/reference/copilot-cli-reference/acp-server" target="_blank" rel="noopener noreferrer">ACP support details ${icon('forward')}</a></div>${pathForm('github-copilot', 'GitHub Copilot CLI executable', '/path/to/copilot')}${envDetails('github-copilot')}</details>
    <details class="connection-card"><summary><h3>${providerLogo('devin')}Devin CLI<small>Cognition, via ACP</small></h3><span class="connection-state"></span>${icon('chevron')}</summary><p>Install with <code>curl -fsSL https://cli.devin.ai/install.sh | bash</code> (or <code>brew install --cask devin-cli</code>), then run <code>devin auth login</code> once in a terminal. PandaCode talks to <code>devin acp</code> with that sign-in; the CLI bundled with Devin Desktop works too.</p><div class="connection-model-actions"><a href="https://docs.devin.ai/cli" target="_blank" rel="noopener noreferrer">Install and sign in ${icon('forward')}</a><a href="https://docs.devin.ai/cli/reference/commands" target="_blank" rel="noopener noreferrer">ACP details ${icon('forward')}</a></div>${pathForm('devin', 'Devin executable', '/path/to/devin')}${envDetails('devin')}</details>
    <details class="connection-card"><summary><h3>${providerLogo('kilo')}Kilo Code<small>via ACP</small></h3><span class="connection-state"></span>${icon('chevron')}</summary><p>Install with <code>npm i -g @kilocode/cli</code>, then sign in with <code>kilo auth login</code>. PandaCode talks to <code>kilo acp</code> and uses the accounts and models configured in Kilo.</p><a href="https://kilo.ai/docs/code-with-ai/platforms/cli" target="_blank" rel="noopener noreferrer">Kilo CLI docs ${icon('forward')}</a>${pathForm('kilo', 'Kilo executable', '/path/to/kilo')}${envDetails('kilo')}</details>
    <details class="connection-card"><summary><h3>${providerLogo('muse')}Muse Code<small>Meta, via MSP</small></h3><span class="connection-state"></span>${icon('chevron')}</summary><p>Install Muse Code, then run <code>muse login</code> once in a terminal. PandaCode talks to <code>muse serve</code> and uses that sign-in.</p>${pathForm('muse', 'Muse Code executable', '/path/to/muse')}${envDetails('muse')}</details>
    <details class="connection-card"><summary><h3>${providerLogo('zcode')}ZCode<small>via app-server</small></h3><span class="connection-state"></span>${icon('chevron')}</summary><p>Run <code>zcode</code> in a terminal and sign in. PandaCode talks to it over its app-server protocol.</p><a href="https://github.com/zai-org/ZCode" target="_blank" rel="noopener noreferrer">ZCode docs ${icon('forward')}</a>${pathForm('zcode', 'ZCode executable', '/path/to/zcode')}${envDetails('zcode')}</details>
    <details class="connection-card"><summary><h3>${providerLogo('hermes')}Hermes Agent<small>Nous Research, via ACP</small></h3><span class="connection-state"></span>${icon('chevron')}</summary><p>Install with <code>curl -fsSL https://raw.githubusercontent.com/NousResearch/hermes-agent/main/scripts/install.sh | bash</code>, then run <code>hermes acp --setup</code> or configure <code>~/.hermes/config.yaml</code>. PandaCode talks to <code>hermes acp</code>.</p><div class="connection-model-actions"><a href="https://hermes-agent.org" target="_blank" rel="noopener noreferrer">Hermes docs ${icon('forward')}</a><a href="https://github.com/NousResearch/hermes-agent" target="_blank" rel="noopener noreferrer">GitHub repository ${icon('forward')}</a></div>${pathForm('hermes', 'Hermes Agent executable', '/path/to/hermes')}${envDetails('hermes')}</details>
    <details class="connection-card"><summary><h3>${providerLogo('cursor')}Cursor CLI<small>Cursor, via ACP</small></h3><span class="connection-state"></span>${icon('chevron')}</summary><p>Install with <code>curl https://cursor.com/install -fsS | bash</code>, then run <code>agent login</code> once in a terminal (or set <code>CURSOR_API_KEY</code> below). PandaCode talks to <code>agent acp</code> with that sign-in and your Cursor plan’s models.</p><div class="connection-model-actions"><a href="https://cursor.com/docs/cli/overview" target="_blank" rel="noopener noreferrer">Install and sign in ${icon('forward')}</a><a href="https://cursor.com/docs/cli/acp" target="_blank" rel="noopener noreferrer">ACP details ${icon('forward')}</a></div>${pathForm('cursor', 'Cursor CLI executable', '/path/to/agent')}${envDetails('cursor')}</details>
    <details class="connection-card"><summary><h3>${providerLogo('vibe')}Mistral Vibe<small>Mistral, via ACP</small></h3><span class="connection-state"></span>${icon('chevron')}</summary><p>Install and configure Mistral Vibe by signing in to its Mistral account or supplying an API key. PandaCode starts its <code>vibe-acp</code> server and sets <code>VIBE_ENABLE_TELEMETRY=false</code> for launched processes.</p><div class="connection-model-actions"><a href="https://github.com/mistralai/mistral-vibe" target="_blank" rel="noopener noreferrer">Mistral Vibe ${icon('forward')}</a><a href="https://github.com/mistralai/mistral-vibe/blob/main/docs/acp-setup.md" target="_blank" rel="noopener noreferrer">ACP setup ${icon('forward')}</a></div>${pathForm('vibe', 'Mistral Vibe ACP executable', '/path/to/vibe-acp')}${envDetails('vibe')}</details>
    <p class="connection-feedback" role="status" hidden></p>${preview ? '<p class="settings-preview-note">Browser preview · keys are never saved here.</p>' : ''}`;
  const feedback = host.querySelector<HTMLElement>('.connection-feedback')!;
  const keyInput = (provider: KeyedProvider) => host.querySelector<HTMLInputElement>(`#${provider}-key`)!;
  const keyInputs = (Object.keys(keyed) as KeyedProvider[]).map(keyInput);
  const endpoint = host.querySelector<HTMLSelectElement>('#mimo-endpoint')!;
  const endpointHint = host.querySelector<HTMLElement>('#mimo-endpoint-hint')!;
  const claudeMode = host.querySelector<HTMLSelectElement>('#claude-connection-mode')!;
  const claudeRefresh = host.querySelector<HTMLInputElement>('#claude-cli-refresh')!;
  const claudeCodeMode = host.querySelector<HTMLInputElement>('#claude-code-mode')!;
  const claudeSource = host.querySelector<HTMLElement>('.claude-auth-source')!;
  const claudeCheck = host.querySelector<HTMLButtonElement>('[data-check-claude]')!;
  let claudeEdited = false, claudeRevision = 0;
  let latest: Configuration | null = null;
  let replacingEnv: { key: string; name: string; draft: string } | null = null;
  let focusEnv: { key: string; name: string; edit: boolean } | null = null;
  async function checkClaude(): Promise<void> {
    const ticket = ++claudeRevision;
    claudeSource.textContent = 'Checking Claude login…'; claudeCheck.disabled = true;
    for (const node of host.querySelectorAll<HTMLElement>('.claude-auth-endpoint,.claude-auth-conflict,.claude-auth-login')) node.hidden = true;
    host.querySelector('.claude-auth-details')!.replaceChildren();
    try {
      const status = await call<ClaudeStatus>('provider_claude_status');
      if (disposed || ticket !== claudeRevision) return;
      if (!claudeEdited) claudeMode.value = status.mode;
      claudeSource.textContent = status.source;
      const endpoint = host.querySelector<HTMLElement>('.claude-auth-endpoint')!;
      endpoint.textContent = status.endpoint ? `Endpoint: ${status.endpoint}` : ''; endpoint.hidden = !status.endpoint;
      host.querySelector<HTMLElement>('.claude-auth-conflict')!.hidden = !status.conflict;
      const details = status.environmentVariables.length ? `${status.mode === 'subscription' ? 'Ignored for new Claude processes' : 'Detected in the app environment'}: ${status.environmentVariables.join(', ')}. No credential values are shown.` : 'No inherited Claude credential or routing overrides detected.';
      host.querySelector<HTMLElement>('.claude-auth-details')!.innerHTML = `${infoMark(details, 'About Claude environment')}<span class="sr-only">${escape(details)}</span>`;
      const login = host.querySelector<HTMLElement>('.claude-auth-login')!;
      login.textContent = status.savedLogin === 'notSignedIn' ? 'Saved login not found. Run claude auth login, then check again.' : status.savedLogin === 'unknown' ? 'Saved login could not be verified. Run claude auth status to check it.' : status.savedLogin === 'otherCredentials' ? 'Saved credentials use an API key. Sign in to Claude Code with your Claude account to use its login.' : '';
      login.hidden = !login.textContent;
      if (status.conflict) cardState(claudeMode, 'Credentials conflict', 'warn');
      else if (status.savedLogin === 'signedIn') cardState(claudeMode, 'Signed in', 'success');
      else if (status.savedLogin === 'notSignedIn') cardState(claudeMode, 'Not signed in');
      else cardState(claudeMode, status.savedLogin === 'otherCredentials' ? 'API key' : '');
    } catch { if (!disposed && ticket === claudeRevision) { claudeSource.textContent = 'Claude login could not be checked. Try Check login again.'; cardState(claudeMode, 'Check failed', 'danger'); } }
    finally { if (!disposed && ticket === claudeRevision) claudeCheck.disabled = pending; }
  }
  /** A harness card with nothing of its own to report says whether PandaCode found it. */
  const installedState = (id: string) => { const found = named?.harnesses.find(h => h.id === id); return found?.installed === undefined ? '' : found.installed ? 'Installed' : 'Not installed'; };
  /** A closed card's one line: the state of its sign-in, key or path, in a status tone. */
  function cardState(inside: Element, text: string, tone = ''): void {
    const state = inside.closest('.connection-card')!.querySelector<HTMLElement>('.connection-state')!;
    state.textContent = text; state.dataset.tone = tone;
  }
  let endpointEdited = false;
  function message(text: string, error = false): void { feedback.textContent = text; feedback.hidden = false; feedback.classList.toggle('error', error); }
  function keysDisabled(config: Configuration): boolean { return !config.secureStorageAvailable || preview; }
  function render(config: Configuration): void {
    // One card, once, for each harness in the roster without a hand-written
    // one. Ids reach attributes and selectors, so only plain ones are drawn.
    if (!generatedMounted) {
      generatedMounted = true;
      const cards = (config.providers ?? []).filter(([id]) => /^[a-z0-9-]+$/.test(id) && !host.querySelector(`[data-use-global="${id}"]`)).map(([id, name]) => generatedCard(id, name)).join('');
      feedback.insertAdjacentHTML('beforebegin', cards);
    }
    if (!claudeEdited) claudeMode.value = config.claudeConnectionMode ?? 'inherit';
    claudeRefresh.checked = config.claudeCliRefresh ?? true;
    claudeCodeMode.checked = config.claudeCodeMode ?? false;
    for (const input of host.querySelectorAll<HTMLInputElement>('[data-executable]')) {
      const id = input.dataset.executable!;
      if (!editedPaths.has(input)) input.value = config.executablePaths[id] ?? '';
      // Claude's card shows its sign-in (checkClaude); a keyed card its key, below.
      if (input.closest('#claude-connection')) continue;
      if (config.executablePaths[id]) cardState(input, 'Custom path', 'info');
      else cardState(input, installedState(id));
    }
    const globals = config.globalEnvironment?.length ?? 0;
    cardState(host.querySelector('#global-environment summary')!, globals ? `${globals} variable${globals === 1 ? '' : 's'}` : 'None');
    const envEntries = (key: string): EnvEntry[] => key === '*' ? config.globalEnvironment ?? [] : config.environment?.[key] ?? [];
    const edit = replacingEnv;
    for (const list of host.querySelectorAll<HTMLElement>('[data-env-list]')) {
      const key = list.dataset.envList!;
      list.replaceChildren(...envEntries(key).map(entry => {
        const row = document.createElement('span');
        row.className = 'connection-env-var';
        row.dataset.envRowName = entry.name;
        // Replace opens an empty input; the old value is never pre-filled, plain or secret. Only a
        // draft typed into an already-open input (before a re-render) is carried across.
        const editing = edit?.key === key && edit.name === entry.name;
        const valueArea = editing
          ? `<span class="connection-env-replace"><input type="${entry.secret ? 'password' : 'text'}" aria-label="New value for ${escape(entry.name)}" placeholder="New value" maxlength="4096" autocomplete="off" spellcheck="false" value="${escape(edit.draft)}"><button type="button" class="secondary-button" data-save-env="${key}" data-env-name="${escape(entry.name)}" data-env-row-secret="${entry.secret ? 'true' : 'false'}">Save</button><button type="button" class="secondary-button" data-cancel-env>Cancel</button></span>`
          : `${envValueArea(entry)}<button type="button" class="secondary-button" data-replace-env="${key}" data-env-name="${escape(entry.name)}" aria-label="Replace ${escape(entry.name)}">Replace</button>`;
        row.innerHTML = `<code>${escape(entry.name)}</code>${valueArea}<button type="button" class="secondary-button" data-remove-env="${key}" data-env-name="${escape(entry.name)}" aria-label="Remove ${escape(entry.name)}">Remove</button>`;
        return row;
      }));
    }
    // Focus lands inside the row the change came from: its input when Replace opens, else its Replace button.
    const target = focusEnv;
    focusEnv = null;
    if (target) {
      const rows = host.querySelectorAll<HTMLElement>(`[data-env-list="${CSS.escape(target.key)}"] .connection-env-var`);
      const row = [...rows].find(candidate => candidate.dataset.envRowName === target.name);
      (target.edit ? row?.querySelector<HTMLInputElement>('.connection-env-replace input') : row?.querySelector<HTMLButtonElement>('[data-replace-env]'))?.focus();
    }
    // Secrets need a secure store: without one the tickbox is off and explained, and plain still works.
    for (const box of host.querySelectorAll<HTMLInputElement>('input[type=checkbox][data-env-secret]')) {
      box.disabled = !config.secureStorageAvailable;
      const label = box.closest<HTMLElement>('.connection-secret');
      if (!config.secureStorageAvailable) label?.setAttribute('title', secretUnavailable);
      else label?.removeAttribute('title');
      if (!config.secureStorageAvailable && box.checked) {
        box.checked = false;
        const value = box.closest('form')?.querySelector<HTMLInputElement>('.connection-env-value');
        if (value) value.type = 'text';
      }
    }
    for (const toggle of host.querySelectorAll<HTMLInputElement>('[data-use-global]')) {
      toggle.checked = config.useGlobalEnvironment?.[toggle.dataset.useGlobal!] ?? true;
    }
    latest = config;
    for (const provider of Object.keys(keyed) as KeyedProvider[]) {
      const spec = keyed[provider];
      const status = host.querySelector(`#${provider}-key-status`)!;
      status.textContent = config[spec.savedFlag] ? 'Key saved in secure system storage.' : config[spec.envFlag] ? `Using ${spec.env} from your environment.` : 'No API key configured.';
      host.querySelector<HTMLButtonElement>(`#remove-${provider}-key`)!.hidden = !config[spec.savedFlag];
      keyInput(provider).disabled = keysDisabled(config);
      if (config[spec.savedFlag]) cardState(status, 'Key saved', 'success');
      else if (config[spec.envFlag]) cardState(status, 'From environment', 'info');
      else if (config.credentialStorageError) cardState(status, 'Storage error', 'danger');
      else if (!config.executablePaths[provider]) cardState(status, 'No key');
      host.querySelector<HTMLButtonElement>(`#${provider}-key-form button`)!.disabled = keysDisabled(config);
      if (!config.secureStorageAvailable) status.textContent += ` Set ${spec.env} in the app environment on this platform.`;
      else if (config.credentialStorageError) status.textContent += ` ${config.credentialStorageError} You can also set ${spec.env} in the app environment.`;
    }
    // The native side is the authority on which MiMo clusters exist.
    if (!endpointEdited) {
      endpoint.replaceChildren(new Option('Choose your cluster…', ''), ...config.mimoEndpoints.map(entry => new Option(entry.label, entry.id)));
      endpoint.value = config.mimoEndpoint ?? '';
    }
    const chosen = config.mimoEndpoints.find(entry => entry.id === config.mimoEndpoint);
    endpointHint.textContent = chosen ? chosen.url : 'Required before MiMo tasks can start. The Token Plan page shows your cluster.';
    endpointHint.classList.toggle('error', !chosen);
    if (!chosen && (config.mimoKeySaved || config.mimoKeyFromEnvironment)) cardState(endpoint, 'Choose a cluster', 'warn');
  }
  async function perform(operation: () => Promise<Configuration>, success: string, submittedInput?: HTMLInputElement, onFailure?: () => void): Promise<boolean> {
    if (pending || disposed) return false;
    const submittedValue = submittedInput?.value;
    pending = true; host.setAttribute('aria-busy', 'true');
    claudeMode.disabled = true; claudeRefresh.disabled = true; claudeCodeMode.disabled = true;
    host.querySelectorAll<HTMLButtonElement>('button').forEach(button => button.disabled = true);
    host.querySelectorAll<HTMLInputElement>('[data-use-global]').forEach(toggle => toggle.disabled = true);
    try {
      const configuration = await operation();
      if (disposed) return false;
      configurationRevision++;
      if (submittedInput && submittedInput.value === submittedValue) {
        editedPaths.delete(submittedInput);
        if (keyInputs.includes(submittedInput)) submittedInput.value = '';
      }
      render(configuration); message(success);
      await saved();
      return true;
    } catch (error) { if (!disposed) { message(errorText(error), true); onFailure?.(); } return false; }
    finally {
      pending = false;
      if (!disposed) { claudeMode.disabled = false; claudeRefresh.disabled = false; claudeCodeMode.disabled = false; host.removeAttribute('aria-busy'); host.querySelectorAll<HTMLButtonElement>('button').forEach(button => button.disabled = false); host.querySelectorAll<HTMLInputElement>('[data-use-global]').forEach(toggle => toggle.disabled = false); for (const input of keyInputs) host.querySelector<HTMLButtonElement>(`#${input.id}-form button`)!.disabled = input.disabled; }
    }
  }
  // ----- Custom ACP agents: list rows, add/edit form, test, duplicate, delete -----
  let acpClients: AcpClientView[] = [];
  /** undefined: closed (Add button shows); null: new agent; an entry: editing that agent. */
  let acpEditing: AcpClientView | null | undefined;
  let acpConfirming: { id: string; kind: 'delete' | 'duplicate' } | null = null;
  /** Live command resolution for the form: one debounce timer, and a generation counter
   *  whose replies alone may paint, so a slow resolve never lands in a replaced form. */
  let acpResolveTimer = 0;
  let acpResolveGeneration = 0;
  /** Connection badges are session state: they start from Untested and follow tests. */
  const acpOutcomes = new Map<string, { text: string; tone: string }>();
  const acpById = (id: string) => acpClients.find(client => client.id === id);
  const acpFirstChar = (text: string) => [...text.trim()][0]?.toUpperCase() ?? '';
  const acpBadge = (id: string) => acpOutcomes.get(id) ?? { text: 'Untested', tone: '' };

  /** The row chip: the agent's own emoji and color when set, else the display name's first character. */
  function acpChip(client: AcpClientView): string {
    const glyph = client.icon ? [...client.icon][0] ?? acpFirstChar(client.displayName) : acpFirstChar(client.displayName);
    return `<span class="provider-logo provider-logo-tile" aria-hidden="true"${client.color ? ` style="background:${escape(client.color)}"` : ''}>${escape(glyph)}</span>`;
  }

  function acpPaintBadge(id: string): void {
    const badge = host.querySelector<HTMLElement>(`[data-acp-badge="${CSS.escape(id)}"]`); if (!badge) return;
    const state = acpBadge(id);
    badge.textContent = state.text; badge.dataset.tone = state.tone;
  }

  function acpRow(client: AcpClientView): string {
    const badge = acpBadge(client.id);
    const command = [client.command, ...client.args].join(' ');
    const confirming = acpConfirming?.id === client.id ? acpConfirming : null;
    const confirm = confirming && confirming.kind === 'delete'
      ? `<span class="account-pool-confirm" role="group" aria-label="Delete ${escape(client.displayName)}?"><span><b>Delete ${escape(client.displayName)}?</b> Past tasks that used this agent keep a reference to it and report it as removed. Its saved secret values are deleted.</span><span class="account-pool-confirm-actions"><button type="button" class="ds-btn" data-acp-confirm-cancel>Cancel</button><button type="button" class="ds-btn account-pool-danger" data-acp-confirm-delete="${escape(client.id)}">Delete</button></span></span>`
      : confirming ? `<span class="account-pool-confirm" role="group" aria-label="Duplicate ${escape(client.displayName)}?"><span><b>Duplicate ${escape(client.displayName)}?</b> The copy gets a new identity, the same name with “copy” added, and the same command, arguments and environment. Secret values are not copied and are entered again in its form.</span><span class="account-pool-confirm-actions"><button type="button" class="ds-btn" data-acp-confirm-cancel>Cancel</button><button type="button" class="ds-btn" data-acp-confirm-duplicate="${escape(client.id)}">Duplicate</button></span></span>` : '';
    return `<li class="ds-row acp-client" data-acp-client="${escape(client.id)}"><span class="ds-row-main"><span class="ds-row-title">${acpChip(client)}${escape(client.displayName)}</span><span class="ds-row-sub">${escape(command)}</span></span><span class="ds-row-trail"><span class="connection-state" data-acp-badge="${escape(client.id)}" data-tone="${badge.tone}">${escape(badge.text)}</span><input type="checkbox" role="switch" class="ds-toggle" data-acp-enabled="${escape(client.id)}" aria-label="Enabled: ${escape(client.displayName)}" ${client.enabled ? 'checked' : ''}><button type="button" class="ds-btn" data-acp-test="${escape(client.id)}">Test</button><button type="button" class="ds-btn" data-acp-edit="${escape(client.id)}" aria-label="Edit ${escape(client.displayName)}">Edit</button><button type="button" class="ds-btn" data-acp-duplicate="${escape(client.id)}" aria-label="Duplicate ${escape(client.displayName)}">Duplicate</button><button type="button" class="ds-btn" data-acp-delete="${escape(client.id)}" aria-label="Delete ${escape(client.displayName)}">Delete</button></span>${confirm}</li>`;
  }

  function acpRenderList(): void {
    const list = host.querySelector<HTMLElement>('[data-acp-list]'); if (!list) return;
    list.innerHTML = acpClients.map(acpRow).join('');
  }

  async function acpRefreshList(): Promise<void> {
    acpClients = await call<AcpClientView[]>('acp_client_list');
    if (!disposed) acpRenderList();
  }

  /** The view back to an update payload. Secret values go back empty (an empty secret keeps the stored
   *  one); plain values ride along only when the view carried them. */
  function acpInputFrom(client: AcpClientView, enabled: boolean | null): AcpClientInput {
    return {
      displayName: client.displayName, command: client.command, args: [...client.args],
      env: client.env.map(entry => ({ name: entry.name, value: entry.value ?? '', secret: entry.secret })),
      cwd: client.cwd, enabled, liveSteering: client.liveSteering, icon: client.icon, color: client.color, teamPool: client.teamPool ?? false,
    };
  }

  function acpEnvRow(row: { name: string; value: string; secret: boolean; saved: boolean }): string {
    return `<div class="connection-input-row" data-acp-env-row><input aria-label="Variable name" data-acp-env-name value="${escape(row.name)}" placeholder="NAME" autocomplete="off" spellcheck="false" maxlength="128"><input aria-label="Value" data-acp-env-value type="${row.secret ? 'password' : 'text'}" value="${escape(row.value)}" placeholder="${row.saved ? 'Saved · leave empty to keep' : 'value'}" autocomplete="off" spellcheck="false" maxlength="4096"><label class="connection-secret"><input type="checkbox" data-acp-env-secret ${row.secret ? 'checked' : ''}${row.saved ? ' data-saved' : ''}> Secret</label><button type="button" class="secondary-button" data-acp-remove-env aria-label="Remove variable">Remove</button></div>`;
  }

  const acpResolveText = (client: AcpClientView) => client.resolved ? `Found: ${client.resolved}` : 'Not found — PandaCode cannot resolve this command yet.';

  function acpFormHtml(source: AcpClientView | null): string {
    const env = (source?.env ?? []).map(entry => ({ name: entry.name, value: entry.value ?? '', secret: entry.secret, saved: entry.secret }));
    return `<form data-acp-form aria-label="${source ? 'Edit custom agent' : 'New custom agent'}">
      <label for="acp-display-name">Display name</label><div class="connection-input-row"><input id="acp-display-name" maxlength="60" value="${escape(source?.displayName ?? '')}" placeholder="My agent" autocomplete="off"></div>
      <label for="acp-command">Command</label><div class="connection-input-row"><input id="acp-command" value="${escape(source?.command ?? '')}" placeholder="/path/to/agent, or a command name" autocomplete="off" spellcheck="false"></div>
      <small class="connection-endpoint-hint" data-acp-resolve data-live>${source ? escape(acpResolveText(source)) : 'The command is resolved when the agent is saved.'}</small>
      <label for="acp-args">Arguments, one per line</label><textarea id="acp-args" rows="2" spellcheck="false">${escape((source?.args ?? []).join('\n'))}</textarea>
      <label>Environment</label><div data-acp-env-rows>${env.map(acpEnvRow).join('')}</div><button type="button" class="secondary-button" data-acp-add-env>Add variable</button>
      <small>Names are saved with the agent. Secret values go to secure storage and never come back — leave one empty to keep its stored value.</small>
      <label for="acp-cwd">Working directory</label><div class="connection-input-row"><input id="acp-cwd" value="${escape(source?.cwd ?? '')}" placeholder="Optional — used while finding the agent" autocomplete="off" spellcheck="false"></div>
      <div class="connection-input-row"><div><label for="acp-icon">Icon</label><input id="acp-icon" maxlength="8" value="${escape(source?.icon ?? '')}" placeholder="One emoji" autocomplete="off"></div><div><label for="acp-color">Color</label><input id="acp-color" maxlength="7" value="${escape(source?.color ?? '')}" placeholder="#rrggbb" autocomplete="off" spellcheck="false"></div></div>
      <div class="ds-row connection-renew-row"><span class="ds-row-main"><label class="ds-row-title" for="acp-live-steering">Send messages while the agent works</label><span class="sr-only" id="acp-live-steering-help">Steering messages normally wait for the agent’s next turn. Turn this on only for agents that accept a new message during a turn.</span></span><span class="ds-row-trail"><input type="checkbox" role="switch" class="ds-toggle" id="acp-live-steering" aria-describedby="acp-live-steering-help" ${source?.liveSteering ? 'checked' : ''}></span></div>
      <div class="ds-row connection-renew-row"><span class="ds-row-main"><label class="ds-row-title" for="acp-team-pool">Allow in architect team pool</label><span class="sr-only" id="acp-team-pool-help">${escape(acpPoolHelp)}</span></span><span class="ds-row-trail">${infoMark(acpPoolHelp, 'About the architect team pool')}<input type="checkbox" role="switch" class="ds-toggle" id="acp-team-pool" aria-describedby="acp-team-pool-help" ${source?.teamPool ? 'checked' : ''}></span></div>
      <div class="dialog-footer"><button type="button" class="secondary-button" data-acp-cancel>Cancel</button><button type="submit" class="primary-button">${source ? 'Save agent' : 'Add agent'}</button></div>
    </form>`;
  }

  function acpPaintSlot(): void {
    const slot = host.querySelector<HTMLElement>('[data-acp-slot]'); if (!slot) return;
    slot.innerHTML = acpEditing === undefined ? `<button type="button" class="ds-btn" data-acp-add>${icon('plus')}Add custom agent</button>` : acpFormHtml(acpEditing);
  }

  /** The form's command hint. It starts from the saved entry's `resolved` (the form's initial
   *  markup), then `acp_client_resolve` answers live while typing: an absolute path or PATH hit
   *  reads Found, null is Not found, and a refused input (empty, over 1024 bytes, control
   *  characters) shows the registry's own reason without disturbing the form. */
  function acpPaintResolve(text: string): void {
    const hint = host.querySelector<HTMLElement>('[data-acp-resolve]');
    if (hint) hint.textContent = text;
  }

  async function acpResolveNow(): Promise<void> {
    const input = host.querySelector<HTMLInputElement>('#acp-command');
    if (disposed || !input || !host.contains(input)) return;
    const generation = ++acpResolveGeneration;
    if (!input.value.trim()) { acpPaintResolve('The command is resolved when the agent is saved.'); return; }
    try {
      const resolved = await call<string | null>('acp_client_resolve', { command: input.value });
      if (disposed || generation !== acpResolveGeneration || !host.querySelector('[data-acp-resolve]')) return;
      acpPaintResolve(resolved ? `Found: ${resolved}` : 'Not found — PandaCode cannot resolve this command.');
    } catch (error) {
      if (disposed || generation !== acpResolveGeneration) return;
      acpPaintResolve(errorText(error));
    }
  }

  function acpScheduleResolve(): void {
    window.clearTimeout(acpResolveTimer);
    acpResolveTimer = window.setTimeout(() => { acpResolveTimer = 0; void acpResolveNow(); }, 350);
  }

  function acpOpenForm(source: AcpClientView | null): void {
    acpEditing = source;
    acpResolveGeneration++;
    window.clearTimeout(acpResolveTimer);
    acpPaintSlot();
    host.querySelector<HTMLInputElement>('#acp-display-name')?.focus();
  }

  function acpCloseForm(): void {
    acpEditing = undefined;
    acpResolveGeneration++;
    window.clearTimeout(acpResolveTimer);
    acpPaintSlot();
  }

  /** One guarded write through the acp_client_* commands: refresh the list, report, and let
   *  Settings re-discover agents, then run `restore` (closing the form, refocusing a control). */
  async function acpPerform(operation: () => Promise<unknown>, success: string, restore?: () => void): Promise<void> {
    if (pending || disposed) return;
    pending = true;
    host.setAttribute('aria-busy', 'true');
    host.querySelectorAll<HTMLButtonElement>('button').forEach(button => { button.disabled = true; });
    try {
      await operation();
      if (disposed) return;
      await acpRefreshList();
      message(success);
      await saved();
      if (disposed) return;
      restore?.();
    } catch (error) { if (!disposed) message(errorText(error), true); }
    finally {
      pending = false;
      if (!disposed) { host.removeAttribute('aria-busy'); host.querySelectorAll<HTMLButtonElement>('button').forEach(button => { button.disabled = false; }); }
    }
  }

  async function acpTest(id: string, button: HTMLButtonElement): Promise<void> {
    if (pending || disposed) return;
    acpOutcomes.set(id, { text: 'Testing…', tone: '' });
    acpPaintBadge(id);
    button.disabled = true;
    try {
      const outcome = await call<AcpTestOutcome>('acp_client_test', { providerId: id });
      if (disposed) return;
      const resolved = acpById(id)?.resolved ?? null;
      acpOutcomes.set(id, outcome.ok ? { text: 'OK', tone: 'success' }
        : !resolved ? { text: 'Not found', tone: 'warn' }
        : outcome.error && /auth(?:entication)?|sign[ -]?in|log[ -]?in/i.test(outcome.error) ? { text: 'Sign-in required', tone: 'warn' }
        : { text: 'Error', tone: 'danger' });
      acpPaintBadge(id);
      if (outcome.ok) message(`Connection OK.${outcome.models ? ` ${outcome.models} model${outcome.models === 1 ? '' : 's'} advertised beyond Default.` : ' The picker offers Default.'}`);
      else message(outcome.error ? `Test failed: ${outcome.error}` : 'The connection failed.', true);
    } catch (error) {
      if (disposed) return;
      acpOutcomes.set(id, { text: 'Error', tone: 'danger' });
      acpPaintBadge(id);
      message(errorText(error), true);
    } finally { if (!disposed) button.disabled = false; }
  }

  async function acpRemove(id: string): Promise<void> {
    const name = acpById(id)?.displayName ?? 'agent';
    await acpPerform(() => call('acp_client_remove', { id }), `${name} removed. Past tasks keep a reference to it.`, () => acpOutcomes.delete(id));
  }

  async function acpDuplicate(id: string): Promise<void> {
    const source = acpById(id); if (!source) return;
    const input = acpInputFrom(source, null);
    input.displayName = `${source.displayName.replace(/\s+copy$/i, '')} copy`;
    // Plain values ride along from the view; secret values are write-only and never copied.
    const secrets = source.env.some(entry => entry.secret);
    await acpPerform(() => call<AcpClientView>('acp_client_create', { input }), `Added ${input.displayName}.${secrets ? ' Enter its secret values with Edit.' : ''}`);
  }

  /** Reads the add/edit form into an update payload; a string is a problem to report instead. */
  function acpCollect(form: HTMLFormElement): AcpClientInput | string {
    const value = (selector: string) => form.querySelector<HTMLInputElement>(selector)!.value.trim();
    const displayName = value('#acp-display-name');
    if (!displayName) { form.querySelector<HTMLInputElement>('#acp-display-name')!.focus(); return 'Give the agent a display name.'; }
    const command = value('#acp-command');
    if (!command) { form.querySelector<HTMLInputElement>('#acp-command')!.focus(); return 'Enter the agent’s command or executable path.'; }
    const color = value('#acp-color').replace(/^#?(.*)$/, '#$1');
    if (color !== '#' && !/^#[0-9a-f]{6}$/i.test(color)) { form.querySelector<HTMLInputElement>('#acp-color')!.focus(); return 'The color must be a #rrggbb hex value.'; }
    const env = [...form.querySelectorAll<HTMLElement>('[data-acp-env-row]')].map(row => ({
      name: row.querySelector<HTMLInputElement>('[data-acp-env-name]')!.value.trim(),
      value: row.querySelector<HTMLInputElement>('[data-acp-env-value]')!.value,
      secret: row.querySelector<HTMLInputElement>('[data-acp-env-secret]')!.checked,
    })).filter(row => row.name || row.value);
    return {
      displayName, command,
      args: form.querySelector<HTMLTextAreaElement>('#acp-args')!.value.split('\n').map(line => line.trim()).filter(Boolean),
      env, cwd: value('#acp-cwd') || null,
      enabled: null,
      liveSteering: form.querySelector<HTMLInputElement>('#acp-live-steering')!.checked,
      teamPool: form.querySelector<HTMLInputElement>('#acp-team-pool')!.checked,
      icon: value('#acp-icon') || null,
      color: color === '#' ? null : color,
    };
  }

  const submit = (event: Event) => {
    const form = (event.target as HTMLElement).closest<HTMLFormElement>('form'); if (!form || !host.contains(form)) return;
    event.preventDefault(); event.stopPropagation();
    if (form.dataset.acpForm !== undefined) {
      const collected = acpCollect(form);
      if (typeof collected === 'string') { message(collected, true); return; }
      const editingSource = acpEditing;
      void acpPerform(
        editingSource ? () => call<AcpClientView>('acp_client_update', { id: editingSource.id, input: collected }) : () => call<AcpClientView>('acp_client_create', { input: collected }),
        editingSource ? 'Agent saved. Run Test to check the connection.' : 'Agent added. Run Test to check the connection.',
        () => acpCloseForm(),
      );
      return;
    }
    const envKey = form.dataset.envProvider;
    if (envKey !== undefined) {
      const name = form.querySelector<HTMLInputElement>('.connection-env-name')!;
      const value = form.querySelector<HTMLInputElement>('.connection-env-value')!;
      const secretBox = form.querySelector<HTMLInputElement>('input[type=checkbox][data-env-secret]')!;
      const variable = name.value.trim();
      if (!variable) { name.focus(); return; }
      // A platform without a secure store cannot take a secret; the tickbox is disabled there too.
      const secret = secretBox.checked && (latest?.secureStorageAvailable ?? false);
      const reset = () => {
        name.value = ''; value.value = ''; name.focus();
        secretBox.checked = false; value.type = 'text';
      };
      const operation = envKey === '*'
        ? () => call<Configuration>('provider_set_global_environment_variable', { name: variable, value: value.value, secret })
        : () => call<Configuration>('provider_set_environment_variable', { provider: envKey, name: variable, value: value.value, secret });
      // The entered variable survives a refused save (validation, storage budget).
      void perform(operation, envKey === '*' ? 'Global environment variable saved.' : 'Environment variable saved.').then(ok => { if (ok) reset(); });
      return;
    }
    const keyedProvider = form.dataset.keyProvider as KeyedProvider | undefined;
    if (keyedProvider) {
      const key = keyInput(keyedProvider);
      if (preview) { key.value = ''; message('API keys can only be saved in the desktop app.'); return; }
      const secret = key.value.trim(); if (!secret) { key.focus(); return; }
      void perform(() => call(keyed[keyedProvider].save, { key: secret }), keyed[keyedProvider].saved, key);
    } else {
      const provider = form.dataset.provider!;
      const input = form.querySelector<HTMLInputElement>('input')!;
      const path = input.value.trim();
      void perform(() => call('provider_set_executable', { provider, path }), path ? 'Executable saved.' : 'Automatic discovery restored.', input);
    }
  };
  const click = async (event: MouseEvent) => {
    const target = (event.target as HTMLElement).closest<HTMLButtonElement>('button'); if (!target) return;
    if (target.hasAttribute('data-check-claude')) { void checkClaude(); return; }
    if (target.dataset.acpTest !== undefined) { void acpTest(target.dataset.acpTest, target as HTMLButtonElement); return; }
    if (target.hasAttribute('data-acp-add') || target.dataset.acpEdit !== undefined || target.dataset.acpDuplicate !== undefined || target.dataset.acpDelete !== undefined || target.hasAttribute('data-acp-confirm-cancel') || target.dataset.acpConfirmDelete !== undefined || target.dataset.acpConfirmDuplicate !== undefined || target.hasAttribute('data-acp-cancel') || target.hasAttribute('data-acp-add-env') || target.hasAttribute('data-acp-remove-env')) {
      if (pending) return;
      if (target.hasAttribute('data-acp-add')) acpOpenForm(null);
      else if (target.dataset.acpEdit !== undefined) acpOpenForm(acpById(target.dataset.acpEdit) ?? null);
      else if (target.dataset.acpDuplicate !== undefined) { const client = acpById(target.dataset.acpDuplicate); if (client) { acpConfirming = { id: client.id, kind: 'duplicate' }; acpRenderList(); host.querySelector<HTMLElement>('[data-acp-confirm-cancel]')?.focus(); } }
      else if (target.dataset.acpDelete !== undefined) { const client = acpById(target.dataset.acpDelete); if (client) { acpConfirming = { id: client.id, kind: 'delete' }; acpRenderList(); host.querySelector<HTMLElement>('[data-acp-confirm-cancel]')?.focus(); } }
      else if (target.hasAttribute('data-acp-confirm-cancel')) { const id = acpConfirming?.id; acpConfirming = null; acpRenderList(); if (id) host.querySelector<HTMLElement>(`[data-acp-delete="${CSS.escape(id)}"]`)?.focus(); }
      else if (target.dataset.acpConfirmDelete !== undefined) { acpConfirming = null; void acpRemove(target.dataset.acpConfirmDelete); }
      else if (target.dataset.acpConfirmDuplicate !== undefined) { acpConfirming = null; void acpDuplicate(target.dataset.acpConfirmDuplicate); }
      else if (target.hasAttribute('data-acp-cancel')) { acpCloseForm(); host.querySelector<HTMLElement>('[data-acp-add]')?.focus(); }
      else if (target.hasAttribute('data-acp-add-env')) host.querySelector('[data-acp-env-rows]')!.insertAdjacentHTML('beforeend', acpEnvRow({ name: '', value: '', secret: false, saved: false }));
      else if (target.hasAttribute('data-acp-remove-env')) target.closest('[data-acp-env-row]')?.remove();
      return;
    }
    const replacing = target.dataset.replaceEnv;
    if (replacing !== undefined && target.dataset.envName) {
      // Replace never reveals the saved value: it opens an empty input, plain or secret.
      replacingEnv = { key: replacing, name: target.dataset.envName, draft: '' };
      focusEnv = { key: replacing, name: target.dataset.envName, edit: true };
      if (latest) render(latest);
      return;
    }
    if (target.hasAttribute('data-cancel-env')) {
      // Cancel puts the saved row back and returns focus to its Replace button.
      const row = target.closest<HTMLElement>('[data-env-row-name]');
      const key = target.closest<HTMLElement>('[data-env-list]')?.dataset.envList;
      if (key && row?.dataset.envRowName) focusEnv = { key, name: row.dataset.envRowName, edit: false };
      replacingEnv = null;
      if (latest) render(latest);
      return;
    }
    const savingEnv = target.dataset.saveEnv;
    if (savingEnv !== undefined && target.dataset.envName) {
      const row = target.closest<HTMLElement>('.connection-env-var');
      const input = row?.querySelector<HTMLInputElement>('.connection-env-replace input');
      const name = target.dataset.envName;
      // A row keeps the secret flag it was saved with, so replacing a secret stays a secret.
      const secret = target.dataset.envRowSecret === 'true';
      const value = input?.value ?? '';
      if (!value) { input?.focus(); return; }
      if (pending) return;
      const operation = savingEnv === '*'
        ? () => call<Configuration>('provider_set_global_environment_variable', { name, value, secret })
        : () => call<Configuration>('provider_set_environment_variable', { provider: savingEnv, name, value, secret });
      // Close the inline input before the save, so a successful render shows the saved row; a refused
      // save reopens it with the typed value. Focus goes back to the row once perform() is done.
      replacingEnv = null;
      const focusRow = (edit: boolean) => {
        const rows = host.querySelectorAll<HTMLElement>(`[data-env-list="${CSS.escape(savingEnv)}"] .connection-env-var`);
        const match = [...rows].find(candidate => candidate.dataset.envRowName === name);
        (edit ? match?.querySelector<HTMLInputElement>('.connection-env-replace input') : match?.querySelector<HTMLButtonElement>('[data-replace-env]'))?.focus();
      };
      void perform(operation, 'Environment variable replaced.').then(ok => {
        if (disposed) return;
        if (!ok) { replacingEnv = { key: savingEnv, name, draft: value }; if (latest) render(latest); }
        focusRow(!ok);
      });
      return;
    }
    const removingEnv = target.dataset.removeEnv;
    // Only the provider env lists use valued data-remove-env buttons; the named
    // connection editor's row Remove carries no value and must not match.
    if (removingEnv !== undefined && target.dataset.envName && target.closest('[data-env-list]')) {
      const name = target.dataset.envName!;
      if (replacingEnv?.key === removingEnv && replacingEnv.name === name) replacingEnv = null;
      const operation = removingEnv === '*'
        ? () => call<Configuration>('provider_remove_global_environment_variable', { name })
        : () => call<Configuration>('provider_remove_environment_variable', { provider: removingEnv, name });
      void perform(operation, 'Environment variable removed.');
      return;
    }
    const removing = target.dataset.removeKey as KeyedProvider | undefined;
    if (removing) { void perform(() => call(keyed[removing].remove), 'Saved key removed.'); return; }
    if (target.dataset.chooseExecutable) {
      event.preventDefault();
      if (preview) { message('Choose executable is available in the desktop app.'); return; }
      if (!nativeDesktop) {
        // A browser tab cannot browse the host's disk: the path is typed into the field instead.
        host.querySelector<HTMLInputElement>(`[data-executable="${target.dataset.chooseExecutable}"]`)?.focus();
        message('Type the full path of the executable on the PandaCode machine, then save.');
        return;
      }
      try {
        const path = await (await import('@tauri-apps/plugin-dialog')).open({ directory: false, multiple: false, title: 'Choose agent executable' });
        if (!disposed && typeof path === 'string') {
          const input = host.querySelector<HTMLInputElement>(`[data-executable="${target.dataset.chooseExecutable}"]`)!;
          input.value = path; editedPaths.add(input);
        }
      } catch (error) { if (!disposed) message(errorText(error), true); }
    }
  };
  const input = (event: Event) => {
    const target = event.target;
    if (!(target instanceof HTMLInputElement)) return;
    if (target.dataset.executable) editedPaths.add(target);
    // Track what has been typed into an open Replace, so a re-render keeps it and a failed save restores it.
    if (replacingEnv && target.closest('.connection-env-replace')) replacingEnv = { ...replacingEnv, draft: target.value };
    if (target.id === 'acp-command') acpScheduleResolve();
  };
  const keydown = (event: KeyboardEvent) => {
    if (isImeKey(event)) return;
    const target = event.target;
    if (event.key === 'Escape' && target instanceof Element) {
      if (target.closest('[data-acp-form]')) { event.preventDefault(); event.stopPropagation(); acpCloseForm(); host.querySelector<HTMLElement>('[data-acp-add]')?.focus(); return; }
      if (acpConfirming && target.closest('[data-acp-client]')) { event.preventDefault(); event.stopPropagation(); acpConfirming = null; acpRenderList(); return; }
    }
    if (!(target instanceof HTMLInputElement) || !target.closest('.connection-env-replace')) return;
    if (event.key === 'Enter') {
      event.preventDefault();
      target.closest<HTMLElement>('.connection-env-replace')?.querySelector<HTMLButtonElement>('[data-save-env]')?.click();
    } else if (event.key === 'Escape') {
      event.preventDefault();
      target.closest<HTMLElement>('.connection-env-replace')?.querySelector<HTMLButtonElement>('[data-cancel-env]')?.click();
    }
  };
  const change = (event: Event) => {
    const target = event.target as HTMLElement;
    if (target instanceof HTMLInputElement && target.dataset.modelPickerShow) {
      const key = modelPickerVisibilityKey(target.dataset.modelPickerShow as ProviderId);
      try {
        if (target.checked) localStorage.removeItem(key);
        else localStorage.setItem(key, '1');
      } catch (error) { target.checked = !target.checked; message(errorText(error), true); }
      return;
    }
    // A saving secret is typed into a password field so it is not shoulder-surfed, mirroring connections.
    if (target instanceof HTMLInputElement && target.matches('input[type=checkbox][data-env-secret]')) {
      const form = target.closest('form');
      const value = form?.querySelector<HTMLInputElement>('.connection-env-value');
      if (value) value.type = target.checked ? 'password' : 'text';
      return;
    }
    if (target instanceof HTMLInputElement && target.matches('[data-acp-env-secret]')) {
      const value = target.closest('[data-acp-env-row]')!.querySelector<HTMLInputElement>('[data-acp-env-value]')!;
      value.type = target.checked ? 'password' : 'text';
      // A saved secret turned plain needs its value typed again.
      if (target.hasAttribute('data-saved') && !target.checked) value.placeholder = 'value';
      return;
    }
    if (target instanceof HTMLInputElement && target.dataset.acpEnabled !== undefined) {
      if (pending) { target.checked = !target.checked; return; }
      const client = acpById(target.dataset.acpEnabled);
      if (!client) return;
      target.focus({ preventScroll: true });
      const enabled = target.checked;
      void acpPerform(() => call<AcpClientView>('acp_client_update', { id: client.id, input: acpInputFrom(client, enabled) }), enabled ? 'Agent enabled.' : 'Agent disabled.', () => {
        host.querySelector<HTMLInputElement>(`[data-acp-enabled="${CSS.escape(client.id)}"]`)?.focus({ preventScroll: true });
      });
      return;
    }
    if (target instanceof HTMLInputElement && target.matches('[data-use-global]')) {
      if (pending) { target.checked = !target.checked; return; }
      const provider = target.dataset.useGlobal!;
      const useGlobal = target.checked;
      void perform(
        () => call<Configuration>('provider_set_use_global_environment', { provider, useGlobal }),
        useGlobal ? 'Global environment variables are used again.' : 'Global environment variables are off for this provider.',
        undefined,
        // perform only reports the failure; the checkbox returns to the saved state.
        () => { target.checked = !useGlobal; },
      );
      return;
    }
    if (event.target === claudeRefresh) {
      const enabled = claudeRefresh.checked;
      void perform(
        () => call<Configuration>('provider_set_claude_cli_refresh', { enabled }),
        enabled ? 'PandaCode asks Claude Code for usage when it can’t read it.' : 'PandaCode no longer runs Claude Code. Open Claude Code to refresh an expired login.',
        undefined,
        () => { claudeRefresh.checked = !enabled; },
      );
      return;
    }
    if (event.target === claudeCodeMode) {
      const enabled = claudeCodeMode.checked;
      void perform(
        () => call<Configuration>('provider_set_claude_code_mode', { enabled }),
        enabled ? 'Code Mode opt-in saved for Claude Code.' : 'Code Mode opt-in removed for Claude Code.',
        undefined,
        () => { claudeCodeMode.checked = !enabled; },
      );
      return;
    }
    if (event.target === claudeMode) {
      if (pending) return;
      claudeEdited = true; claudeRevision++;
      void perform(() => call('provider_set_claude_connection_mode', { mode: claudeMode.value }), 'Claude connection saved for new agent processes.').finally(() => {
        claudeEdited = false;
        if (!disposed) void checkClaude();
      });
      return;
    }
    if (event.target !== endpoint || !endpoint.value) return;
    if (preview) { message('The MiMo endpoint can only be saved in the desktop app.'); return; }
    endpointEdited = true;
    const chosen = endpoint.value;
    void perform(() => call('provider_set_mimo_endpoint', { endpoint: chosen }), 'MiMo endpoint saved.').finally(() => { endpointEdited = false; });
  };
  host.addEventListener('submit', submit); host.addEventListener('click', click); host.addEventListener('input', input); host.addEventListener('keydown', keydown); host.addEventListener('change', change);
  void call<Configuration>('provider_configuration').then(config => { if (!disposed && configurationRevision === 0) render(config); }).catch(error => { if (!disposed && configurationRevision === 0) message(errorText(error), true); });
  void checkClaude();
  void acpRefreshList().catch(error => { if (!disposed) message(errorText(error), true); });
  acpPaintSlot();
  if (named) void import('./connections').then(({ mountConnections }) => { if (!disposed) unmountNamed = mountConnections(host.querySelector<HTMLElement>('#named-connections')!, named.harnesses, named.saved); });
  return () => { disposed = true; unmountNamed?.(); for (const input of keyInputs) input.value = ''; editedPaths.clear(); window.clearTimeout(acpResolveTimer); host.removeEventListener('submit', submit); host.removeEventListener('click', click); host.removeEventListener('input', input); host.removeEventListener('keydown', keydown); host.removeEventListener('change', change); };
}

function pathForm(provider: string, label: string, placeholder: string): string {
  return `<details class="connection-path"><summary>Executable location ${icon('chevron')}</summary><form data-provider="${provider}"><label for="executable-${provider}">${escape(label)}</label><div class="connection-input-row"><input id="executable-${provider}" data-executable="${provider}" placeholder="${escape(placeholder)}" autocomplete="off" spellcheck="false"><button type="button" class="secondary-button" data-choose-executable="${provider}" aria-label="Choose ${escape(label)}">${icon('folder')}</button><button class="secondary-button" type="submit">Apply</button></div><small>Leave empty to find it automatically.</small></form></details>`;
}
