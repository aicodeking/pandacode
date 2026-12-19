import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';

const DESKTOP_RELEASE = 'release.yml';
const SKIP_MARKER = /\[(?:skip ci|ci skip|no ci|skip actions|actions skip)\]|skip-checks:\s*true/i;

// Joins shell line continuations so a flag on a later line belongs to its command.
export function logicalLines(text) {
  return text.replace(/\\\r?\n\s*/g, ' ').split(/\r?\n/).filter((line) => !/^\s*#/.test(line));
}

export function releaseCreateProblems(name, text) {
  if (name === DESKTOP_RELEASE) return [];
  return logicalLines(text)
    .filter((line) => /\bgh\s+release\s+create\b/.test(line) && !/--latest=false(?![\w-])/.test(line))
    .map((line) => `${name}: gh release create without --latest=false: ${line.trim()}`);
}

function pushesMain(line) {
  const push = line.match(/\bgit\s+push\b(.*)$/);
  if (!push) return false;
  const args = push[1].split(/[;&|]/)[0].trim().split(/\s+/).filter((arg) => arg && !arg.startsWith('-'));
  if (args.length < 2) return true; // bare push follows the checked-out branch, which may be main
  return args.slice(1).some((ref) => /(?:^|:)(?:refs\/heads\/)?main$/.test(ref.replace(/^["']|["']$/g, '')));
}

export function skipCiProblems(name, text) {
  const lines = logicalLines(text);
  if (!lines.some((line) => SKIP_MARKER.test(line))) return [];
  return lines.filter(pushesMain).map((line) => `${name}: pushes a [skip ci] commit to main: ${line.trim()}`);
}

export function workflowProblems(directory) {
  return readdirSync(directory).filter((file) => /\.ya?ml$/.test(file)).sort().flatMap((file) => {
    const text = readFileSync(join(directory, file), 'utf8');
    return [...releaseCreateProblems(file, text), ...skipCiProblems(file, text)];
  });
}
