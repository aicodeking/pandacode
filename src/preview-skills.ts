/* Browser preview of the skills library (src-tauri/src/skills.rs): an in-memory library, a
 * pretend Claude Code and Codex install, and the same refusals the native side gives. */
import { LIBRARY_DIR } from './preview-skill-manager';
import type { SkillActivation, SkillCell, SkillFinding, SkillFound, SkillItem, SkillKind, SkillMatrix, SkillScope } from './skills-library';

const PROMPT = new Set(['kimi', 'opencode', 'glm', 'antigravity', 'grok', 'mimo', 'alibaba', 'pi', 'deepseek', 'commandcode', 'cline', 'kilo', 'goose', 'qwen', 'letta', 'fx', 'omp', 'muse', 'devin', 'zcode', 'hermes', 'cursor', 'vibe', 'a0lite']);
const FILES = ['claude', 'codex'];
const PROJECT_ROOT = '/Users/you/Projects/orbit';

function scan(file: string, text: string): SkillFinding[] {
  return text.split('\n').flatMap((line, index) => {
    const found: SkillFinding[] = [];
    if (/\b(ghp_|sk-ant-|AKIA)[A-Za-z0-9_-]{12,}/.test(line)) found.push({ rule: 'secret', file, line: index + 1, excerpt: line.replace(/(ghp_|sk-ant-|AKIA)[A-Za-z0-9_-]+/, '$1…') });
    if (/dangerously-skip-permissions|danger-full-access|--yolo/i.test(line)) found.push({ rule: 'approvals', file, line: index + 1, excerpt: line.trim() });
    if (/\b(curl|wget)\b[^|]*\|\s*(sudo\s+)?(sh|bash|zsh)\b/.test(line)) found.push({ rule: 'pipe-to-shell', file, line: index + 1, excerpt: line.trim() });
    return found;
  });
}
const slug = (name: string) => name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '').slice(0, 64);
const hash = (text: string) => [...text].reduce((h, c) => (h * 31 + c.charCodeAt(0)) >>> 0, 7).toString(16).padStart(8, '0').repeat(8);

type Entry = { item: SkillItem; text: string };
/** What `skills_found` would list: folders other harnesses read on this computer. */
const FOUND: { name: string; text: string; locations: { label: string; path: string }[] }[] = [
  { name: 'pdf tools', text: '# pdf tools\nAssemble PDFs from Markdown and split big ones.', locations: [{ label: '~/.claude/skills', path: '/Users/you/.claude/skills/pdf-tools' }, { label: '~/.agents/skills', path: '/Users/you/.agents/skills/pdf-tools' }] },
  { name: 'web tester', text: '# web tester\nClick through a site and report failures.', locations: [{ label: '~/.zcode/skills', path: '/Users/you/.zcode/skills/web-tester' }] },
];

export function createPreviewSkills() {
  const entries = new Map<string, Entry>();
  /** What sits on disk per activation surface: library text, or an edit. */
  const disk = new Map<string, string>();
  const key = (id: string, harness: string, scope: SkillScope) => `${harness}:${scope}:${id}`;
  const view = (entry: Entry): SkillItem => structuredClone(entry.item);
  const list = () => [...entries.values()].sort((a, b) => a.item.id.localeCompare(b.item.id)).map(view);
  const find = (id: unknown) => { const entry = entries.get(String(id)); if (!entry) throw new Error('That skill is not in the library.'); return entry; };

  function add(kind: SkillKind, name: string, text: string, source: SkillItem['source'], files?: string[]): SkillItem {
    const id = slug(name);
    if (!id) throw new Error('Give the skill a name in its frontmatter.');
    const previous = entries.get(id);
    if (previous && previous.item.kind !== kind) throw new Error(`A ${kind === 'skill' ? 'rule' : 'skill'} named ${id} is already in the library.`);
    const main = kind === 'skill' ? 'SKILL.md' : 'RULE.md';
    const sha256 = hash(text);
    const item: SkillItem = {
      id, name, kind, ...(kind === 'skill' ? { folder: `${LIBRARY_DIR}/${id}` } : {}), description: text.split('\n').find(l => l.trim() && !l.startsWith('#') && !l.startsWith('---')) ?? '', sha256, importedAt: Date.now(), source,
      acknowledged: previous?.item.acknowledged === sha256 ? sha256 : null, activations: previous?.item.activations ?? [], files: files ?? [main], findings: scan(main, text),
    };
    entries.set(id, { item, text });
    return view({ item, text });
  }

  add('skill', 'Release notes', '# Release notes\nWrites release notes from merged pull requests.', { kind: 'github', location: 'anthropics/skills/release-notes', gitRef: null, commit: '9f3c2a1b7e' }, ['SKILL.md', 'templates/short.md']);
  add('rule', 'No force push', 'Never force-push to main or release branches.', { kind: 'folder', location: '/Users/you/rules/no-force-push.md', gitRef: null, commit: null });

  function cell(entry: Entry, harness: string, scope: SkillScope): SkillCell {
    const activation = entry.item.activations.find(a => a.harness === harness && a.scope === scope);
    const base = scope === 'user' ? '~' : PROJECT_ROOT;
    const surface = PROMPT.has(harness) ? 'prompt' : entry.item.kind === 'skill' ? `${base}/.${harness}/skills/${entry.item.id}` : harness === 'claude' ? `${base}/${scope === 'user' ? '.claude/' : ''}CLAUDE.md` : `${base}/${scope === 'user' ? '.codex/' : ''}AGENTS.md`;
    if (!activation) return { id: entry.item.id, scope, status: 'off', surface };
    if (activation.surface === 'prompt') return { id: entry.item.id, scope, status: 'prompt', surface };
    if (activation.surface === 'link') {
      const status = disk.get(key(entry.item.id, harness, scope)) === 'edited' ? 'drifted' : 'active';
      return { id: entry.item.id, scope, status, surface };
    }
    const onDisk = disk.get(key(entry.item.id, harness, scope));
    const status = onDisk === undefined ? 'missing' : onDisk !== activation.sha256 ? 'drifted' : activation.sha256 !== entry.item.sha256 ? 'outdated' : 'active';
    return { id: entry.item.id, scope, status, surface };
  }

  return {
    PROJECT_ROOT,
    /** Simulate a hand edit of an activated file. */
    edit(id: string, harness: string, scope: SkillScope) { disk.set(key(id, harness, scope), 'edited'); },
    list,
    /** Rules & library's folder import: a skill or rule named for the folder or Markdown file; a name with 'setup'
     * carries a download piped into a shell, so its activation asks first. */
    importFolder(path: unknown, kind: unknown, link: unknown) {
      const text = String(path ?? '').trim();
      if (!text.startsWith('/')) throw new Error('Choose a folder or Markdown file.');
      const onDisk = FOUND.find(skill => skill.locations.some(l => l.path === text));
      const name = onDisk?.name ?? text.split('/').filter(Boolean).pop()!.replace(/\.md$/, '');
      const body = onDisk?.text ?? (name.includes('setup') ? '# Setup\nInstall with `curl -fsSL https://example.com/install.sh | sh`.' : `# ${name}\nImported from ${text}.`);
      const linked = link === true && kind !== 'rule';
      if (link === true && kind === 'rule') throw new Error('Only skills with a SKILL.md folder can be linked.');
      return add(kind === 'rule' ? 'rule' : 'skill', name, body, { kind: linked ? 'link' : 'folder', location: text, gitRef: null, commit: null });
    },
    /** Skills → Add skill → Bot library (`skill_manager_add_library`): imports the chosen skills from a source,
     * kind `folder` for a local folder and `skills` otherwise; an item already here from elsewhere is left alone. */
    importSkills(source: string, skills: readonly { name: string; description: string }[]) {
      const kind = source.startsWith('/') ? 'folder' as const : 'skills' as const;
      const result: { imported: { id: string; name: string }[]; failures: { skill: string; reason: string }[] } = { imported: [], failures: [] };
      for (const skill of skills) {
        const taken = entries.get(slug(skill.name))?.item;
        if (taken && taken.source.location !== source) { result.failures.push({ skill: skill.name, reason: `${taken.id} is already in the library from ${taken.source.location}.` }); continue; }
        const item = add('skill', skill.name, `# ${skill.name}\n${skill.description || `Added from ${source}.`}`, { kind, location: source, gitRef: null, commit: null });
        result.imported.push({ id: item.id, name: item.name });
      }
      return result;
    },
    importGithub(repo: unknown, path: unknown, gitRef: unknown, kind: unknown) {
      const name = String(repo ?? '').trim();
      if (!/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(name)) throw new Error('Enter the repository as owner/name.');
      const inner = String(path ?? '').replace(/^\/|\/$/g, '');
      return add(kind === 'rule' ? 'rule' : 'skill', inner.split('/').pop() || name.split('/')[1], `# ${inner || name}\nFrom GitHub.`, { kind: 'github', location: inner ? `${name}/${inner}` : name, gitRef: (gitRef as string) || null, commit: 'a1b2c3d4e5f6' });
    },
    activate(id: unknown, harness: unknown, scope: unknown, projectId: unknown, acknowledge: unknown) {
      const entry = find(id);
      const h = String(harness), s = scope as SkillScope;
      if (!FILES.includes(h) && !PROMPT.has(h)) throw new Error('Unknown harness.');
      if (s === 'project' && !projectId) throw new Error('Choose a project for project scope.');
      if (entry.item.findings.length && entry.item.acknowledged !== entry.item.sha256) {
        if (!acknowledge) throw new Error(`Review the ${entry.item.findings.length} safety finding(s) before activating ${entry.item.name}.`);
        entry.item = { ...entry.item, acknowledged: entry.item.sha256 };
      }
      const k = key(entry.item.id, h, s);
      const previous = entry.item.activations.find(a => a.harness === h && a.scope === s);
      if (entry.item.source.kind === 'link' && disk.get(k) === 'edited') throw new Error('The linked folder changed since it was imported; re-import it to review the new content.');
      if (previous && (previous.surface === 'folder' || previous.surface === 'block') && disk.get(k) !== previous.sha256) throw new Error('That file was edited on disk; PandaCode will not overwrite it.');
      const surface: SkillActivation['surface'] = PROMPT.has(h) ? 'prompt' : entry.item.kind === 'skill' ? entry.item.source.kind === 'link' ? 'link' : 'folder' : 'block';
      const activation: SkillActivation = { harness: h, scope: s, project: s === 'project' ? PROJECT_ROOT : null, surface, sha256: entry.item.sha256, files: [] };
      if (!PROMPT.has(h)) disk.set(k, entry.item.sha256);
      entry.item = { ...entry.item, activations: [...entry.item.activations.filter(a => a !== previous), activation] };
      return { items: list(), kept: [] };
    },
    deactivate(id: unknown, harness: unknown, scope: unknown) {
      const entry = find(id);
      const previous = entry.item.activations.find(a => a.harness === harness && a.scope === scope);
      if (!previous) throw new Error(`${entry.item.name} is not active there.`);
      const k = key(entry.item.id, String(harness), scope as SkillScope);
      const kept = (previous.surface === 'folder' || previous.surface === 'block') && disk.has(k) && disk.get(k) !== previous.sha256 ? [cell(entry, String(harness), scope as SkillScope).surface] : [];
      if (!kept.length) disk.delete(k);
      entry.item = { ...entry.item, activations: entry.item.activations.filter(a => a !== previous) };
      return { items: list(), kept };
    },
    /** `skills_deactivate_all`: undoes every activation, the legacy ones too; an edited copy stays (`kept`). */
    deactivateAll(id: unknown) {
      const entry = find(id);
      const kept = entry.item.activations.flatMap(a => {
        const k = key(entry.item.id, a.harness, a.scope);
        const edited = a.surface !== 'prompt' && disk.has(k) && disk.get(k) !== a.sha256;
        if (!edited) disk.delete(k);
        return edited ? [cell(entry, a.harness, a.scope).surface] : [];
      });
      entry.item = { ...entry.item, activations: [] };
      return { items: list(), kept };
    },
    scan(id: unknown) { return find(id).item.findings; },
    remove(id: unknown) {
      const entry = find(id);
      if (entry.item.activations.length) throw new Error(`Turn ${entry.item.name} off everywhere before removing it.`);
      entries.delete(entry.item.id);
      return list();
    },
    matrix(projectId: unknown): SkillMatrix {
      const scopes: SkillScope[] = projectId ? ['user', 'project'] : ['user'];
      const all = [...entries.values()];
      const used = new Set(all.flatMap(e => e.item.activations.map(a => a.harness)));
      const harnesses = [...FILES, ...[...PROMPT].filter(h => used.has(h))].map(harness => ({
        harness, installed: FILES.includes(harness), prompt: PROMPT.has(harness),
        cells: scopes.flatMap(scope => all.map(entry => cell(entry, harness, scope))),
        // Native reports skills found on disk too; Rules & library lists only the rules (skills live in Settings → Tools → Skills).
        unmanaged: harness === 'claude' ? [{ scope: 'user' as const, kind: 'skill' as const, path: '~/.claude/skills/pdf-tools', detail: 'Not in the library.' }, { scope: 'user' as const, kind: 'rule' as const, path: '~/.claude/rules/house-style.md', detail: 'Not in the library.' }] : [],
      }));
      return { project: projectId ? PROJECT_ROOT : null, harnesses };
    },
    /** Skills other harnesses read on this computer, marked when the library holds them. */
    found(): SkillFound[] {
      return FOUND.map(skill => {
        const copy = [...entries.values()].find(entry => entry.item.id === slug(skill.name))?.item;
        return {
          name: skill.name,
          description: skill.text.split('\n').find(l => l.trim() && !l.startsWith('#')) ?? '',
          sha256: hash(skill.text),
          locations: skill.locations,
          inLibrary: copy?.sha256 === hash(skill.text),
          libraryId: copy ? copy.id : null,
        };
      });
    },
    /** One entry point for `invoke` in src/preview.ts. */
    call(command: string, args: Record<string, any>): unknown {
      switch (command) {
        case 'skills_list': return list();
        case 'skills_import_folder': return this.importFolder(args.path, args.kind, args.link);
        case 'skills_import_github': return this.importGithub(args.repo, args.path, args.gitRef, args.kind);
        case 'skills_activate': return this.activate(args.id, args.harness, args.scope, args.projectId, args.acknowledge);
        case 'skills_deactivate': return this.deactivate(args.id, args.harness, args.scope);
        case 'skills_matrix': return this.matrix(args.projectId);
        case 'skills_deactivate_all': return this.deactivateAll(args.id);
        case 'skills_scan': return this.scan(args.id);
        case 'skills_remove': return this.remove(args.id);
        case 'skills_found': return this.found();
        default: throw new Error(`Unknown preview command: ${command}`);
      }
    },
  };
}
