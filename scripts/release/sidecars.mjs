import { chmod, copyFile, mkdir } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { hostTarget, isMain, root, run, targetConfig } from './common.mjs';

// Tauri resolves externalBin relative to tauri.conf.json, then appends
// -<target-triple>[.exe] on input and removes the triple inside the package.
export function sidecars(target, profile = 'release') {
  const { arch, platform, triple } = targetConfig(target);
  if (!['debug', 'release', 'fast-release'].includes(profile)) throw new Error('Unsupported engine build profile.');
  const extension = platform === 'win32' ? '.exe' : '';
  const names = ['pandacode-speech'];
  if (arch === 'arm64') names.push('pandacode-profiler');
  return names.map(name => {
    const externalBin = `target/sidecars/${profile}/${name}`;
    return { name, filename: name + extension, externalBin, staged: `${externalBin}-${triple}${extension}` };
  });
}

export function externalBin(target, profile) {
  return sidecars(target, profile).map(engine => engine.externalBin);
}

// A plain cargo test uses target/<profile>/deps. Leave the native executables
// alongside that directory. Only Tauri builds use an explicit --target and stage.
export async function buildSidecars(target, {
  profile = 'debug', stage = false, offline = false, frozen = false,
  env = process.env, runCommand = run, tauriDir = join(root, 'src-tauri'),
} = {}) {
  const { triple, platform } = targetConfig(target);
  const engines = sidecars(target, profile);
  const args = ['build', '--manifest-path', 'src-tauri/Cargo.toml', '--locked'];
  if (offline) args.push('--offline');
  if (frozen) args.push('--frozen');
  if (profile === 'release') args.push('--release');
  if (profile === 'fast-release') args.push('--profile', profile);
  if (stage) args.push('--target', triple);
  for (const { name } of engines) args.push('-p', name);
  // The staging source must match even when local Tauri builds use a custom
  // CARGO_TARGET_DIR for the app. Plain test builds keep the caller's directory.
  if (stage) env = { ...env, CARGO_TARGET_DIR: join(tauriDir, 'target') };
  await runCommand('cargo', args, { env });
  if (!stage) return;
  for (const { filename, staged } of engines) {
    const destination = join(tauriDir, staged);
    await mkdir(dirname(destination), { recursive: true });
    await copyFile(join(tauriDir, 'target', triple, profile, filename), destination);
    if (platform !== 'win32') await chmod(destination, 0o755);
  }
}

if (isMain(import.meta.url)) {
  await buildSidecars(hostTarget(), { profile: process.argv[2] });
}
