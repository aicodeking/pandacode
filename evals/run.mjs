import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { cp, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.dirname(fileURLToPath(import.meta.url));
export function wilsonInterval(successes, total, z = 1.96) {
  if (!Number.isInteger(successes) || !Number.isInteger(total) || total < 0 || successes < 0 || successes > total) throw new RangeError('invalid binomial counts');
  if (total === 0) return [0, 0];
  const p = successes / total, z2 = z * z, denom = 1 + z2 / total;
  const center = (p + z2 / (2 * total)) / denom;
  const margin = z * Math.sqrt((p * (1 - p) + z2 / (4 * total)) / total) / denom;
  return [Math.max(0, center - margin), Math.min(1, center + margin)];
}

async function main() {
  const args = new Set(process.argv.slice(2));
  const dry = args.has('--dry-run'), live = args.has('--live');
  if (dry === live) throw new Error('choose exactly one of --dry-run or --live');
  if (live && !process.env.EVAL_COMMAND) throw new Error('--live requires EVAL_COMMAND');
  const tasks = JSON.parse(await readFile(path.join(root, 'tasks.json'), 'utf8'));
  const model = process.env.EVAL_MODEL || 'fixture-model';
  const results = [];
  for (const task of tasks) {
    const temp = await mkdtemp(path.join(tmpdir(), 'pandacode-eval-'));
    const workspace = path.join(temp, 'workspace');
    try {
      await cp(path.join(root, task.fixtureWorkspace), workspace, { recursive: true });
      let output;
      if (dry) {
        output = await readFile(path.join(root, path.dirname(task.fixtureWorkspace), 'response.txt'), 'utf8');
        if (task.recordedFile) { const target = path.join(workspace, task.recordedFile); await import('node:fs/promises').then(({ mkdir }) => mkdir(path.dirname(target), { recursive: true })); await writeFile(target, output); }
      }
      else {
        const proc = spawnSync(process.env.EVAL_COMMAND, [], { cwd: workspace, encoding: 'utf8', shell: true, env: { ...process.env, EVAL_MODEL: model, EVAL_PROMPT: task.prompt, EVAL_WORKSPACE: workspace } });
        if (proc.error) throw proc.error;
        output = proc.stdout || '';
      }
      const checks = task.checks.map(check => {
        if (check.type === 'file-exists') return { ...check, passed: existsSync(path.join(workspace, check.path)) };
        if (check.type === 'output-contains') return { ...check, passed: output.includes(check.text) };
        if (check.type === 'command-exit') { const p = spawnSync(check.command[0], check.command.slice(1), { cwd: workspace, encoding: 'utf8' }); return { ...check, passed: !p.error && p.status === 0, exitCode: p.status }; }
        throw new Error(`unknown check: ${check.type}`);
      });
      results.push({ taskId: task.id, checks, passed: checks.every(c => c.passed) });
    } finally { await rm(temp, { recursive: true, force: true }); }
  }
  const passed = results.filter(r => r.passed).length, [low, high] = wilsonInterval(passed, results.length);
  const report = { model, mode: dry ? 'dry-run' : 'live', passed, total: results.length, passRate: passed / results.length, wilson95: [low, high], results };
  const stamp = new Date().toISOString().replaceAll(':', '-');
  await writeFile(path.join(root, 'results', `${stamp}.json`), `${JSON.stringify(report, null, 2)}\n`);
  await writeFile(path.join(root, 'results', `${stamp}.md`), `# Model evaluation\n\nModel: **${model}** (${report.mode})\n\n| Passed | Total | Pass rate | Wilson 95% interval |\n|---:|---:|---:|---:|\n| ${passed} | ${results.length} | ${(report.passRate * 100).toFixed(1)}% | ${(low * 100).toFixed(1)}–${(high * 100).toFixed(1)}% |\n`);
  console.log(`${model}: ${passed}/${results.length} tasks passed`);
  if (results.some(r => !r.passed)) process.exitCode = 1;
}
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main().catch(error => { console.error(error.message); process.exitCode = 1; });
