import assert from 'node:assert/strict';
import { mkdir, mkdtemp, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { buildPlan } from './build.mjs';
import { root, targets } from './common.mjs';
import { buildSidecars, sidecars } from './sidecars.mjs';
import { prepareTauri } from './tauri.mjs';

const matrix = [
  ['darwin-aarch64', 'aarch64-apple-darwin', 'darwin', 'arm64'],
  ['darwin-x86_64', 'x86_64-apple-darwin', 'darwin', 'x64'],
  ['linux-x86_64', 'x86_64-unknown-linux-gnu', 'linux', 'x64'],
  ['linux-aarch64', 'aarch64-unknown-linux-gnu', 'linux', 'arm64'],
  ['windows-x86_64', 'x86_64-pc-windows-msvc', 'win32', 'x64'],
  ['windows-aarch64', 'aarch64-pc-windows-msvc', 'win32', 'arm64'],
];

for (const [target, triple, platform, arch] of matrix) {
  test(`${target} stages only its native engines and merges their paths into the release config`, async t => {
    const names = arch === 'arm64' || target === 'linux-x86_64' ? ['pandacode-speech', 'pandacode-profiler'] : ['pandacode-speech'];
    const extension = platform === 'win32' ? '.exe' : '';
    const bases = names.map(name => `target/sidecars/release/${name}`);
    const inherited = { TRANSCRIBE_CMAKE_ARGS: '-DA=ON -DB=OFF', RUSTFLAGS: '-C opt-level=3', TAURI_SIGNING_PRIVATE_KEY: 'test' };
    const plan = buildPlan(target, inherited, platform, arch);
    assert.deepEqual(plan.args.slice(0, -1), ['build', '--target', triple, '--bundles', targets[target].bundles, '--config']);
    const { bundle } = JSON.parse(plan.args.at(-1));
    assert.deepEqual(bundle.externalBin, bases);
    assert.equal(bundle.createUpdaterArtifacts, true);
    if (platform === 'linux') assert.equal(bundle.linux.appimage.files['/usr/bin/xdg-open'], '/usr/bin/xdg-open');
    if (platform === 'darwin') assert.equal(bundle.macOS.signingIdentity, '-');
    if (platform === 'win32') assert.equal(bundle.windows.nsis.installMode, 'currentUser');
    const unsigned = buildPlan(target, {}, platform, arch);
    assert.deepEqual(JSON.parse(unsigned.args.at(-1)).bundle, { ...bundle, createUpdaterArtifacts: false });
    assert.equal(plan.env.CARGO_TARGET_DIR, join(root, 'src-tauri/target'));

    const tauriDir = await mkdtemp(join(tmpdir(), 'pandacode sidecars-'));
    t.after(() => rm(tauriDir, { recursive: true, force: true }));
    const runCommand = async (command, args, { env }) => {
      assert.equal(command, 'cargo');
      assert.deepEqual(args, ['build', '--manifest-path', 'src-tauri/Cargo.toml', '--locked', '--release', '--target', triple,
        ...names.flatMap(name => ['-p', name])]);
      assert.equal(env.TRANSCRIBE_CMAKE_ARGS, inherited.TRANSCRIBE_CMAKE_ARGS);
      assert.equal(env.RUSTFLAGS, inherited.RUSTFLAGS);
      assert.equal(env.CARGO_TARGET_DIR, join(tauriDir, 'target'));
      if (platform === 'win32') assert.equal(env.STATIC_VCRUNTIME, 'true');
      const output = join(tauriDir, 'target', triple, 'release');
      await mkdir(output, { recursive: true });
      for (const name of names) await writeFile(join(output, name + extension), name, { mode: 0o600 });
    };
    await buildSidecars(target, { profile: 'release', stage: true, env: plan.env, runCommand, tauriDir });
    for (const [index, base] of bundle.externalBin.entries()) {
      // Reconstruct the input as Tauri does, independent of the staging helper.
      const file = join(tauriDir, `${base}-${triple}${extension}`);
      assert.equal(await readFile(file, 'utf8'), names[index]);
      if (platform !== 'win32' && process.platform !== 'win32') assert.equal((await stat(file)).mode & 0o777, 0o755);
    }
  });
}

test('native test helpers use the matching host profile without a target subdirectory', async () => {
  const calls = [];
  const runCommand = async (command, args) => calls.push([command, ...args]);
  await buildSidecars('linux-x86_64', { runCommand });
  await buildSidecars('darwin-aarch64', { profile: 'release', runCommand });
  const prefix = ['cargo', 'build', '--manifest-path', 'src-tauri/Cargo.toml', '--locked'];
  assert.deepEqual(calls, [
    [...prefix, '-p', 'pandacode-speech', '-p', 'pandacode-profiler'],
    [...prefix, '--release', '-p', 'pandacode-speech', '-p', 'pandacode-profiler'],
  ]);
  assert.equal(sidecars('linux-x86_64', 'debug')[0].staged, 'target/sidecars/debug/pandacode-speech-x86_64-unknown-linux-gnu');
  assert.throws(() => sidecars('unknown'), /Unsupported release target/);
  assert.throws(() => sidecars('darwin-aarch64', '../bad'), /profile/);
  await assert.rejects(buildSidecars('darwin-x86_64', { stage: true, runCommand: async () => { throw new Error('compile failed'); } }), /compile failed/);
});

test('native helpers target the oldest supported macOS in every build mode', async () => {
  const { bundle } = JSON.parse(await readFile(join(root, 'src-tauri/tauri.conf.json'), 'utf8'));
  const tauriDir = await mkdtemp(join(tmpdir(), 'pandacode-sidecars-'));
  try {
    for (const [target, triple, platform] of matrix) {
      for (const options of [{}, { profile: 'release' }, { stage: true }, { profile: 'release', stage: true }, { profile: 'fast-release', stage: true }]) {
        for (const inherited of [{ KEEP: 'yes' }, { KEEP: 'yes', MACOSX_DEPLOYMENT_TARGET: '27.0' }]) {
          let seen;
          await buildSidecars(target, { ...options, env: inherited, tauriDir, runCommand: async (command, args, { env }) => {
            seen = env;
            if (!options.stage) return;
            const output = join(tauriDir, 'target', triple, options.profile ?? 'debug');
            await mkdir(output, { recursive: true });
            for (const { filename } of sidecars(target)) await writeFile(join(output, filename), '');
          } });
          const expected = platform === 'darwin' ? { ...inherited, MACOSX_DEPLOYMENT_TARGET: bundle.macOS.minimumSystemVersion } : inherited;
          const { CARGO_TARGET_DIR: _, ...env } = seen;
          assert.deepEqual(env, expected, `${target} ${JSON.stringify(options)}`);
        }
      }
    }
  } finally {
    await rm(tauriDir, { recursive: true, force: true });
  }
});

test('the checked-in config never depends on staged engines or signing credentials', async () => {
  const { bundle } = JSON.parse(await readFile(join(root, 'src-tauri/tauri.conf.json'), 'utf8'));
  assert.equal(bundle.externalBin, undefined);
  assert.equal(bundle.createUpdaterArtifacts, undefined);
});

test('helper builds pass the requested offline and frozen flags to Cargo alongside --locked', async () => {
  for (const [options, flags] of [
    [{ offline: true }, ['--offline']],
    [{ frozen: true }, ['--frozen']],
    [{ offline: true, frozen: true }, ['--offline', '--frozen']],
  ]) {
    const calls = [];
    const runCommand = async (command, args) => calls.push([command, ...args]);
    await buildSidecars('linux-x86_64', { ...options, runCommand });
    assert.deepEqual(calls, [['cargo', 'build', '--manifest-path', 'src-tauri/Cargo.toml', '--locked', ...flags, '-p', 'pandacode-speech', '-p', 'pandacode-profiler']]);
  }
});

test('local desktop builds stage the selected profile, forwarding Tauri and Cargo options', async () => {
  const triple = 'aarch64-apple-darwin';
  const targetFlags = [[`-t=${triple}`], ['-t', triple], [`-t${triple}`], [`--target=${triple}`], ['--target', triple]];
  for (const [args, profile, target, offline = false, frozen = false] of [
    [['--verbose', 'build', '--', '--offline'], 'release', 'linux-x86_64', true, false],
    [['-v', 'dev', '--', '--frozen'], 'debug', 'linux-x86_64', false, true],
    [['-vv', '--verbose', 'build', '-d', '-t', 'aarch64-apple-darwin'], 'debug', 'darwin-aarch64'],
    [['-vvv', 'dev', '--release', '--', '--profile', 'fast-release'], 'fast-release', 'linux-x86_64'],
    [['build', '--', '--offline'], 'release', 'linux-x86_64', true, false],
    [['build', '--', '--frozen'], 'release', 'linux-x86_64', false, true],
    [['build', '--offline', '--', '--profile', 'fast-release', '--frozen'], 'fast-release', 'linux-x86_64', true, true],
    [['dev', '--frozen', '--', '--', '--offline'], 'debug', 'linux-x86_64', false, true],
    [['dev'], 'debug', 'linux-x86_64'],
    [['dev', '--release'], 'release', 'linux-x86_64'],
    [['dev', '--', '--', '--profile', 'personal', '--help', '--offline', '--frozen'], 'debug', 'linux-x86_64'],
    [['build', '--bundles', 'appimage'], 'release', 'linux-x86_64'],
    [['build', '--debug'], 'debug', 'linux-x86_64'],
    [['build', '--', '--profile', 'fast-release'], 'fast-release', 'linux-x86_64'],
    ...['build', 'bundle'].flatMap(command =>
      targetFlags.map(flags => [[command, ...flags], 'release', 'darwin-aarch64'])),
    [['bundle', '--bundles', 'app', '--target', 'aarch64-apple-darwin'], 'release', 'darwin-aarch64'],
    [['-v', 'bundle', '--debug'], 'debug', 'linux-x86_64'],
  ]) {
    const calls = [];
    const result = await prepareTauri(args, async (...call) => calls.push(call), 'linux', 'x64');
    assert.deepEqual(calls, [[target, { profile, stage: true, offline, frozen }]]);
    const insertAt = args.findIndex(arg => ['build', 'dev', 'bundle'].includes(arg)) + 1;
    assert.deepEqual(result.slice(0, insertAt + 1), [...args.slice(0, insertAt), '--config']);
    assert.deepEqual(result.slice(insertAt + 2), args.slice(insertAt));
    const expected = [`target/sidecars/${profile}/pandacode-speech`];
    if (target === 'darwin-aarch64' || target === 'linux-x86_64') expected.push(`target/sidecars/${profile}/pandacode-profiler`);
    assert.deepEqual(JSON.parse(result[insertAt + 1]), { bundle: { externalBin: expected } });
  }
  for (const args of [
    ['info'], ['build', '--help'], ['dev', '-V'], ['dev', '--target', 'unsupported'],
    ['bundle', '--help'], ['bundle', '--version'],
    ['-v', '--', 'dev'], ['--verbose', '--unknown', 'build'], ['-vv', 'help', 'build'],
    ['--help', 'dev'], ['-v', 'build', '--help'], ['--verbose'],
  ]) {
    assert.deepEqual(await prepareTauri(args, assert.fail, 'linux', 'x64'), args);
  }
});

const workflow = async file => (await readFile(join(root, '.github/workflows', file), 'utf8')).replaceAll('\r\n', '\n');
function job(text, name) {
  const body = text.split(`\n  ${name}:\n`)[1];
  assert.ok(body, `Missing workflow job: ${name}`);
  return body.split(/\n  [\w-]+:\n/)[0];
}

test('CI lints and tests every engine crate, builds siblings before app tests and preserves the macOS filters', async () => {
  const ci = await workflow('ci.yml');
  for (const name of ['rust', 'rust-platforms', 'router', 'computer']) {
    const body = job(ci, name);
    assert.match(body, /run: npm run engines:build\n[\s\S]*cargo test --locked --manifest-path src-tauri\/Cargo.toml --lib/);
    if (name === 'rust' || name === 'rust-platforms') {
      assert.match(body, /cargo clippy .*--workspace --all-targets -- -D warnings/);
      assert.match(body, /cargo test .* -p pandacode-engine-protocol -p pandacode-capture -p pandacode-speech -p pandacode-profiler/);
    }
  }
  const computer = job(ci, 'computer');
  assert.match(computer, /--lib --features tauri\/test --config 'build\.rustflags=\["--cfg","updater_loopback"\]' -- /);
  assert.match(computer, /grep -Eq '\^test app_updates::tests::loopback::verified_download\w+ /);
  const filters = computer.split(`"updater_loopback"]' -- `)[1].split('\n')[0].split(' ');
  for (const name of [
    'app_menu::tests::keep_editing_leaves_a_native_only_main_eligible_for_close',
    'tray::tests::deep_links_reopen_the_hidden_kept_editor_and_retry_only_once',
    'app_updates::tests::loopback::',
    'tray::tests::closing_before_first_frame_preserves_pending_native_draft',
    'deep_link::tests::deep_link_reaches_a_ready_main_with_a_browser_guest_and_requeues_after_reload',
  ]) assert.ok(filters.includes(name), name);
  // The platform-specific tests: database copies and restore, crash-safe replies and memory readings.
  const platformFilters = job(ci, 'rust-platforms').split('--lib -- ')[1].split("'")[0].split(' ');
  for (const name of ['storage::backup::', 'live_checkpoint::', 'early_startup::recover_tests::', 'local_models::hardware::memory_reading']) {
    assert.ok(platformFilters.includes(name), name);
  }
});

test('all six release rows use the CI speech CPU flags and gate the upload on packaged startup', async () => {
  const ci = await workflow('ci.yml');
  const release = job(await workflow('release.yml'), 'build');
  const platforms = job(ci, 'rust-platforms');
  for (const [target, triple] of matrix) {
    const row = release.split('\n').find(line => line.includes(`target: ${target}, triple: ${triple},`));
    assert.ok(row, target);
    const flags = row.match(/transcribe_cmake: '([^']*)'/)[1];
    if (target === 'linux-x86_64') assert.ok(job(ci, 'rust').includes(`TRANSCRIBE_CMAKE_ARGS: '${flags}'`));
    else assert.ok(platforms.includes(`target: ${target}, transcribe_cmake: '${flags}'`), target);
  }
  assert.match(release, /run: node scripts\/release\/build.mjs[\s\S]*run: node scripts\/release\/ci-startup-smoke.mjs\s+- uses: actions\/upload-artifact/);
  const smoke = release.split('- name: Check packaged app startup')[1].split('- uses:')[0];
  assert.doesNotMatch(smoke, /\bif:|continue-on-error:/);
});

test('unknown targets fail before packaging without helpers', async () => {
  for (const command of ['build', 'bundle']) {
    for (const flag of ['--target=unsupported', '--target==aarch64-apple-darwin', '-t==aarch64-apple-darwin']) {
      await assert.rejects(prepareTauri([command, flag], assert.fail), /Unsupported helper target/);
    }
  }
});

test('local universal builds fail before packaging without helpers', async () => {
  for (const flags of [['--target', 'universal-apple-darwin'], ['-t', 'universal-apple-darwin']]) {
    for (const command of ['build', 'bundle']) {
      await assert.rejects(prepareTauri([command, ...flags], assert.fail),
        /Universal builds are not supported\. Build each architecture separately/);
    }
  }
});
