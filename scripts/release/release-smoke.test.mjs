import test from 'node:test';
import { spawnSync } from 'node:child_process';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

// The real-audio smoke runs the crate the app records with, built as the app ships it. These checks
// keep ci.yml and release-smoke.yml on one command, and that command on the app's code and profile.
const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const read = (...path) => readFileSync(join(ROOT, ...path), 'utf8').replaceAll('\r\n', '\n');
const code = (text) => text.replace(/^\s*#.*$/gm, '');
const ci = code(read('.github/workflows/ci.yml'));
const smoke = code(read('.github/workflows/release-smoke.yml'));
const manifest = code(read('src-tauri/Cargo.toml'));
const crate = code(read('src-tauri/engines/capture/Cargo.toml'));
const FULL = 'cargo test --locked --release --manifest-path src-tauri/Cargo.toml --lib voice::tests::real_audio_in_the_app_build -- --exact --ignored --nocapture 2>&1 | tee "$RUNNER_TEMP/real-audio-app.log"';
const SMOKE = 'cargo run --locked --release --manifest-path src-tauri/Cargo.toml -p pandacode-capture --example real_audio 2>&1 | tee "$RUNNER_TEMP/real-audio.log"';

const smokeCommands = (text) =>
  text.split('\n').map((line) => line.trim()).filter((line) => /\bcargo\b/.test(line) && line.includes('real_audio'));

/** Everything that would build the smoke unlike the shipped app: a changed profile, or different code. */
function driftProblems({ workspace, member, workflows }) {
  const headers = [...workspace.matchAll(/^\s*\[(profile\.release[^\]]*)\]/gm)].map(([, name]) => name);
  const release = workspace.split(/^\[profile\.release\]$/m)[1]?.split(/^\[/m)[0].trim().split(/\s*\n\s*/);
  return [
    // `cargo --release` and `tauri build` both use [profile.release]; a per-package table splits them.
    ...headers.filter((name) => name !== 'profile.release').map((name) => `[${name}] applies to one package only`),
    ...(JSON.stringify(release) === JSON.stringify(['lto = "thin"', 'codegen-units = 1', 'opt-level = 3', 'strip = true', 'panic = "abort"'])
      ? [] : ['[profile.release] changed: check that the smoke still builds as the app does, then update this list']),
    ...(/^\s*\[profile/m.test(member) ? ['the capture crate has its own profile, which Cargo ignores'] : []),
    ...(/^pandacode-capture = \{ path = "engines\/capture" \}$/m.test(workspace) ? [] : ['the app does not use the plain capture crate']),
    ...(/^\s*(?:cpal\b|\[.*\bcpal\])/m.test(workspace) ? ['the app uses cpal directly, outside the code the smoke runs'] : []),
    ...(/^\s*\[(?:features|.*dependencies\.)/m.test(member) ? ['the capture crate has features, so the app and the smoke can build it differently'] : []),
    ...workflows.filter((text) => /--config[ =]\S*profile|CARGO_PROFILE_|codegen-units|RUSTFLAGS|target-cpu/.test(text)).map(() => 'a workflow overrides the release profile'),
  ];
}

test('every smoke row runs one identical command under the plain release profile', () => {
  assert.deepEqual(smokeCommands(smoke), [SMOKE, FULL]);
  assert.deepEqual(smokeCommands(ci), [SMOKE, SMOKE], 'ci.yml: the Linux x64 job and rust-platforms');
  for (const text of [smoke, ci]) {
    for (const part of text.split(SMOKE).slice(1)) assert.match(part, /^\n\s+grep -qx 'real_audio: ok' "\$RUNNER_TEMP\/real-audio\.log"\n/);
  }
});

test('the full app still runs the same smoke every week, and never holds up a dispatched run', () => {
  const [quick, full] = smoke.split(/^ {2}macos-app-smoke:$/m);
  assert.match(quick, /^ {2}schedule:\n {4}- cron: '17 4 \* \* 1'$/m);
  assert.doesNotMatch(quick.split(/^jobs:$/m)[1], /^ {4}if:/m, 'the release gate must always run the quick smoke');
  assert.match(full, /^ {4}if: github\.event_name == 'schedule'$/m);
  assert.doesNotMatch(full, /continue-on-error/);
  assert.match(full, /PANDACODE_REQUIRE_REAL_MIC: '1'/);
  assert.match(full, /npm run engines:build -- release\n/);
  assert.ok(full.includes(`${FULL}\n          grep -q 'test result: ok. 1 passed' "$RUNNER_TEMP/real-audio-app.log"`));
  const tests = read('src-tauri/src/voice/tests.rs');
  assert.match(tests, /#\[path = "\.\.\/\.\.\/engines\/capture\/examples\/real_audio\.rs"\]/);
  assert.match(tests, /fn real_audio_in_the_app_build\(\) \{\n {4}real_audio::run\(\);/);
});

function requiresMic(workflow) {
  const job = workflow.split(/^  macos-release-smoke:$/m)[1]?.split(/^  [\w-]+:$/m)[0];
  return /^          PANDACODE_REQUIRE_REAL_MIC: '1'$/m.test(job);
}

test('the weekly job cannot satisfy the dispatched microphone requirement', () => {
  assert.equal(requiresMic(smoke.replace("PANDACODE_REQUIRE_REAL_MIC: '1'", "PANDACODE_REQUIRE_REAL_MIC: '0'")), false);
});

test('the smoke keeps its platform rows and what each must record', () => {
  assert.match(ci, /if: runner\.os == 'macOS' \|\| matrix\.target == 'windows-x86_64' \|\| matrix\.target == 'linux-aarch64'\n\s+timeout-minutes: 20\n/);
  assert.match(ci, /PANDACODE_REQUIRE_REAL_MIC: \$\{\{ runner\.os != 'Windows' && '1' \|\| '' \}\}/);
  assert.match(ci, /PANDACODE_REQUIRE_REAL_MIC: '1'/);
  assert.ok(requiresMic(smoke));
  assert.equal(ci.split("grep -q 'fell back to the default input'").length, 3, 'both Linux rows check the fallback');
});

test('CI compiles the app library as it ships, since the smoke builds only the capture crate', () => {
  const job = ci.split(/^ {2}rust:$/m)[1].split(/^ {2}[\w-]+:$/m)[0];
  // Exact step text up to the next step: an `if:` or `continue-on-error:` here would let it be skipped.
  // Without tauri/custom-protocol, which `tauri build` adds, the crate compiles its cfg(dev) code.
  const step = `
      - name: App library check (release profile)
        run: cargo check --locked --release --manifest-path src-tauri/Cargo.toml --lib --features tauri/custom-protocol
      - `;
  const [before, after] = job.replace(/\n{2,}/g, '\n').split(step);
  assert.ok(after, 'ci.yml: the Linux Rust job lost its release-profile check');
  assert.match(before, /^ {6}- run: npm run build$/m, 'the check embeds dist/, so the frontend must be built first');
  assert.doesNotMatch(job, /^ {4}(?:if|continue-on-error):/m);
});

const current = { workspace: manifest, member: crate, workflows: [ci, smoke, code(read('.github/workflows/release.yml'))] };

test('the smoke builds the capture code with the app\'s release profile', () => {
  assert.deepEqual(driftProblems(current), []);
});

test('profile and code drift between the smoke and the app is caught', () => {
  const drifts = [
    { workspace: manifest.replace('opt-level = 3', 'opt-level = "s"') },
    { workspace: manifest.replace('panic = "abort"\n', '') },
    { workspace: `${manifest}\n[profile.release.package.pandacode-capture]\nopt-level = 1\n` },
    { workspace: `${manifest}\n[profile.release.package."*"]\ncodegen-units = 16\n` },
    { workspace: manifest.replace('[dependencies]\n', '[dependencies]\ncpal = "0.17"\n') },
    { workspace: manifest.replace('path = "engines/capture" }', 'path = "engines/capture", features = ["x"] }') },
    { member: `${crate}\n[profile.release]\nlto = false\n` },
    { member: `${crate}\n[features]\nfast = []\n` },
    { workflows: [ci.replace('--release --manifest-path', "--release --config 'profile.release.codegen-units=16' --manifest-path")] },
    { workflows: [`${smoke}\n  CARGO_PROFILE_RELEASE_LTO: 'false'\n`] },
  ];
  for (const drift of drifts) assert.equal(driftProblems({ ...current, ...drift }).length, 1, JSON.stringify(Object.keys(drift)));
});

const guide = read('docs/releasing.md');
const sha = 'a'.repeat(40);
const snippet = guide.split('```sh\n').find(block => block.includes('gh workflow run release-smoke.yml'))
  .split('```')[0].replace('<full 40-character commit to tag>', sha);

for (const shell of ['bash', 'zsh']) {
  const missing = spawnSync(shell, ['--version']).error?.code === 'ENOENT';
  const hasJq = spawnSync(shell, ['-f', '-c', 'command -v jq']).status === 0;
  for (const outcome of ['success', 'failure', 'missing', 'different SHA']) {
    const differentSha = outcome === 'different SHA';
    const noMatch = outcome === 'missing' || differentSha;
    test(`release smoke example in ${shell}: ${outcome}`, { skip: missing || (differentSha && !hasJq) }, () => {
      const script = `
        jq_path=$(command -v jq)
        PATH=/nonexistent
        git() { echo "git $*"; }
        sleep() { :; }
        gh() {
          echo "gh $*" >&2
          case "$1 $2" in
            "workflow run") return 0 ;;
            "run list")
              if [ "${outcome}" = "different SHA" ]; then
                while [ "$#" -gt 0 ] && [ "$1" != --jq ]; do shift; done
                echo '[{"databaseId":42,"headSha":"${'b'.repeat(40)}"}]' | "$jq_path" -r "$2"
              elif [ "${outcome}" != missing ]; then
                echo 42
              fi ;;
            "run watch") [ "${outcome}" = success ] ;;
            *) return 2 ;;
          esac
        }
        ${snippet}
        echo "returned $?"
      `;
      const run = spawnSync(shell, ['-f', '-c', script], { encoding: 'utf8' });
      assert.equal(run.status, 0, run.stderr || run.error?.message);
      const branch = `release-smoke-${sha}`;
      assert.deepEqual(run.stdout.trim().split('\n'), [
        `git push origin ${sha}:refs/heads/${branch}`,
        ...(noMatch ? [] : [`git push origin --delete ${branch}`]),
        `returned ${outcome === 'success' ? 0 : 1}`,
      ]);
      assert.ok(run.stderr.includes(`.headSha == "${sha}"`));
      if (differentSha) {
        assert.ok(run.stderr.includes(`no release-smoke run for ${sha} yet`), run.stderr);
        assert.ok(!run.stderr.includes('gh run watch '));
      }
      assert.equal(run.stderr.includes('gh run watch 42 --exit-status'), !noMatch);
    });
  }
}
