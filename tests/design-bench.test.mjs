import { brotliCompressSync, crc32, deflateSync } from "node:zlib";
import { createHash } from "node:crypto";
import test from "node:test";
import { existsSync, renameSync, symlinkSync } from "node:fs";
import assert from "node:assert/strict";
import { copyFile, mkdtemp, readFile, rm, writeFile, chmod, realpath, symlink, mkdir, link, lstat, readdir, open, truncate, rename, utimes } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, win32 } from "node:path";
import { EventEmitter } from "node:events";
import { PassThrough } from "node:stream";
import { fileURLToPath, pathToFileURL } from "node:url";
import { spawnSync } from "node:child_process";
import {
  collectDom,
  collectThemeEvidence,
  computeContrastRatio,
  compositeAlpha,
  compareRevision,
  analyzeCssTokens,
  detectAntiSlop,
  computeOverallScore,
  computeSharedCraftScore,
  computeConsistency,
  auditDirectory,
  artboardScreenshotStems,
  browserEnvironment,
  launchBrowser,
  ownBrowserServer,
  renderBoard,
  checkBrowserMemory,
  parseLinuxSmapsRollupPssBytes,
  parseLinuxStatusMemoryBytes,
  sampleBrowserRssBytes,
  sampleGroupRssBytes,
  sampleLinuxProcessMemoryBytes,
  MAX_BROWSER_RSS_BYTES,
  OFFLINE_CSP_META,
  artboardViewportStyle,
  artboardWidth,
  buildInertArtboardDocument,
  freezeCssMotion,
  offlineCss,
  previewUrl,
  posixProcessSnapshot,
  processHelperCommand,
  processHelperOptions,
  sanitizeUntrustedHtmlString,
  validateArtboardFilename,
  validateChromeExecutable,
} from "../benchmarks/design-bench/audit.mjs";
import { resolveChromeExecutable } from "../benchmarks/design-bench/audit-browser.mjs";
import {
  comparePngOutsideRegions,
  decodePng,
} from "../benchmarks/design-bench/pixels.mjs";
import { tasks, V1_PROMPT } from "../benchmarks/design-bench/tasks.mjs";
import {
  filterAbsolutePathEntries,
  invokeProvider,
  providerVersion,
  providerEnvironment,
  readClarification,
  resolvePosixProviderExecutable,
  resolveWindowsProviderExecutable,
} from "../benchmarks/design-bench/providers.mjs";
import { buildRefinementPrompt, compileTokensCss, compileWorkspaceTokens, generationPrompt, createTaskWorkspace } from "../benchmarks/design-bench/run.mjs";
import * as benchmarkRunner from "../benchmarks/design-bench/run.mjs";
import { mockFiles } from "../benchmarks/design-bench/mock.mjs";
import { generateReport } from "../benchmarks/design-bench/report.mjs";

// `npm test` stays fast: the benchmark CLI always requires a browser and never fabricates render results, and
// real-Chrome checks take 10-40 s each, so they are opt-in like the heavy tests below. CI's design-bench job sets
// DESIGN_BENCH_FULL=1 and CI=true, where a missing Chrome or uncached Rust crates fail instead of skipping.
let CHROME = null;
try { CHROME = resolveChromeExecutable(); } catch {}
const requireToolchain = process.env.DESIGN_BENCH_FULL === "1" && process.env.CI === "true";
const browserSkip = process.env.DESIGN_BENCH_FULL !== "1"
  ? "launches real Chrome; set DESIGN_BENCH_FULL=1 to run"
  : CHROME || requireToolchain
    ? false
    : "Chrome unavailable; set PANDACODE_TEST_CHROME to run real browser checks";

// The full mock benchmark run and the cargo-compiled Rust parity checks take minutes
// and time out on loaded machines, so `npm test` skips them unless opted in.
const fullSkip = process.env.DESIGN_BENCH_FULL === "1"
  ? browserSkip
  : "heavy test (live Chrome mock run or cargo compile); set DESIGN_BENCH_FULL=1 to run";
const cargoSkip = process.env.DESIGN_BENCH_FULL === "1"
  ? false
  : "compiles Rust with cargo; set DESIGN_BENCH_FULL=1 to run";

// Gallery interaction tests need direct page access for trusted fixtures.
async function launchFixtureBrowser() {
  const { chromium } = await import("@playwright/test");
  return chromium.launch({
    chromiumSandbox: true,
    executablePath: resolveChromeExecutable(),
    args: ["--disable-gpu", "--disable-dev-shm-usage", "--host-resolver-rules=MAP * ~NOTFOUND", "--disable-background-networking"],
  });
}

const near = (actual, expected, tolerance = 0.001) =>
  assert.ok(Math.abs(actual - expected) < tolerance, `${actual} ≠ ${expected}`);
test("WCAG sRGB luminance, symmetry and reference contrasts", () => {
  near(computeContrastRatio("#000", "#fff"), 21);
  near(computeContrastRatio("#777777", "#fff"), 4.478089);
  near(computeContrastRatio("#fff", "#777"), 4.478089);
  near(computeContrastRatio([255, 255, 255], [255, 255, 255]), 1);
  assert.throws(() => computeContrastRatio("nonsense", "#fff"));
});
test("alpha compositing preserves fractional channels and output alpha", () => {
  assert.deepEqual(
    compositeAlpha([0, 0, 0, 0.5], [255, 255, 255, 1]),
    [127.5, 127.5, 127.5, 1],
  );
  assert.deepEqual(compositeAlpha([1, 2, 3, 0], [4, 5, 6, 0]), [0, 0, 0, 0]);
  const result = compositeAlpha([255, 0, 0, 0.5], [0, 0, 255, 0.5]);
  near(result[0], 170);
  near(result[2], 85);
  near(result[3], 0.75);
});
test("token parsing handles comments, mixed values, quoted semicolons, nested rules and inline styles", () => {
  const parsed = analyzeCssTokens(
    "/* color: red */ :root{--color-bg:#fff} @media(min-width:1px){.x{color:var(--ink);padding:var(--s) 2px;border-radius:8px;font-size:var(--body)}}",
  );
  assert.equal(parsed.total, 4);
  assert.equal(parsed.tokenized, 3);
  near(parsed.tokenAdherence, 75);
  assert.equal(parsed.hardcodedColors.length, 0);
  assert.equal(
    analyzeCssTokens('.a{color:red; font-family:"a;b";margin:0}')
      .tokenAdherence,
    0,
  );
  assert.equal(analyzeCssTokens(".a{color:var(--x)}", false).tokenAdherence, 0);
  assert.equal(
    analyzeCssTokens(".a{background:linear-gradient(red, blue)}")
      .hardcodedColors.length,
    1,
  );
  const vhOnly = analyzeCssTokens(".a{padding:calc(var(--pandacode-vh, 1vh) * 5);color:#222}");
  assert.equal(vhOnly.total, 2);
  assert.equal(vhOnly.tokenized, 0);
  assert.equal(vhOnly.tokenAdherence, 0);
  assert.deepEqual(vhOnly.hardcodedColors, ["color: #222"]);
  assert.equal(
    analyzeCssTokens(".a{background:#ff0000 0 calc(var(--pandacode-vh, 1vh) * 10)}").hardcodedColors.length,
    1,
  );
});
test("anti-slop detects clichés without penalizing a single restrained shadow", () => {
  assert.equal(
    detectAntiSlop({
      text: "Build carefully",
      gradients: [],
      shadows: ["0px 1px 3px rgba(0,0,0,.1)"],
    }).score,
    100,
  );
  const result = detectAntiSlop({
    text: "Lorem ipsum Acme Corp 🚀",
    gradients: [
      "linear-gradient(45deg, rgb(120, 0, 255), rgb(255, 0, 190), rgb(0, 255, 255))",
    ],
    shadows: Array(5).fill("0 0 60px purple"),
  });
  assert.ok(result.score < 40);
  assert.ok(result.warnings.length >= 5);
  assert.equal(
    detectAntiSlop({ gradients: ["linear-gradient(white, #eee, #ddd)"] }).score,
    100,
  );
  assert.equal(
    detectAntiSlop({
      shadows: Array(3).fill("0px 0px 60px 0px rgba(0,0,0,.5)"),
    }).score,
    75,
  );
});
test("weighted score is transparent, bounded and rejects missing metrics", () => {
  const metrics = {
    tokenAdherence: 100,
    wcagContrastPassRate: 100,
    layoutIntegrity: 100,
    typographyCraft: 100,
    antiSlopScore: 100,
    crossScreenConsistency: 100,
  };
  assert.equal(computeOverallScore(metrics), 100);
  assert.equal(computeOverallScore({ ...metrics, tokenAdherence: 0 }), 90);
  assert.equal(
    computeOverallScore({ ...metrics, wcagContrastPassRate: 0 }),
    75,
  );
  assert.throws(() => computeOverallScore({}), /metric/i);
  assert.throws(() =>
    computeOverallScore({ ...metrics, layoutIntegrity: 101 }),
  );
});
test("cross-screen consistency compares computed palettes, radii and families", () => {
  const a = {
    palette: ["black", "white"],
    radii: ["8px"],
    fonts: ["system-ui"],
  };
  assert.equal(computeConsistency([a, a]), 100);
  assert.equal(
    computeConsistency([
      a,
      { palette: ["red"], radii: ["30px"], fonts: ["serif"] },
    ]),
    0,
  );
  assert.equal(computeConsistency([a]), 100);
});
test("six diverse tasks include exact v1 instruction and deterministic revision/profile fixtures", () => {
  assert.equal(tasks.length, 6);
  assert.equal(new Set(tasks.map((t) => t.id)).size, 6);
  assert.match(V1_PROMPT, /scripts don't run, remote assets are blocked/);
  assert.equal(
    tasks.find((t) => t.id === "mobile-fintech").artboards.length,
    2,
  );
  assert.equal(
    tasks.find((t) => t.id === "comment-revision").comments.length,
    4,
  );
  assert.ok(
    tasks.find((t) => t.id === "underspecified-brief").profile.audience,
  );
});
test(
  "mock end-to-end produces genuine PNGs, audits, refinement evidence and blind gallery",
  { timeout: 600_000, skip: fullSkip },
  async () => {
    const out = await mkdtemp(join(tmpdir(), "design-bench-test-"));
    try {
      const run = spawnSync(
        process.execPath,
        [
          "benchmarks/design-bench/run.mjs",
          "--arm",
          "both",
          "--provider",
          "mock",
          "--tasks",
          "mobile-fintech,underspecified-brief,comment-revision,repo-matched-panel",
          "--out",
          out,
        ],
        { encoding: "utf8", timeout: 540_000 },
      );
      assert.equal(run.status, 0, run.stderr + "\n" + run.stdout);
      const summary = JSON.parse(
        await readFile(join(out, "summary.json"), "utf8"),
      );
      assert.equal(summary.runs.length, 8);
      assert.equal(summary.synthetic, true);
      for (const row of summary.runs) {
        assert.ok(row.wallClockMs > 0);
        assert.ok(row.bytesWritten > 0);
        assert.ok(row.files.length);
        const definition = tasks.find((t) => t.id === row.task);
        assert.equal(
          row.audit.artboards.length,
          (definition.artboards.length + (row.arm === "after" ? 1 : 0)) *
            definition.themes.length,
        );
        assert.ok(Number.isFinite(row.audit.metrics.overallScore));
        const png = await readFile(
          join(out, row.audit.artboards[0].screenshot),
        );
        assert.deepEqual(
          [...png.subarray(0, 8)],
          [137, 80, 78, 71, 13, 10, 26, 10],
        );
        if (row.arm === "after") {
          assert.ok(row.initialAudit);
          assert.equal(row.refinementPasses, 1);
        }
      }
      const revision = summary.runs.find(
        (r) => r.task === "comment-revision" && r.arm === "after",
      );
      assert.equal(revision.audit.revision.commentPassRate, 100);
      assert.equal(revision.audit.revision.unintendedRegressions.length, 0);
      assert.equal(revision.audit.revision.regressionFree, true);
      assert.ok(
        revision.audit.revision.pixelComparisons.every(
          (p) => p.changedPixels === 0,
        ),
      );
      const profile = summary.runs.find(
        (r) => r.task === "underspecified-brief" && r.arm === "after",
      );
      assert.ok(profile.clarification.questions.length >= 2);
      const repo = summary.runs.find(
        (r) => r.task === "repo-matched-panel" && r.arm === "after",
      );
      assert.ok(Number.isFinite(repo.audit.repoTokenFidelity));
      const repoDir = join(out, "after/repo-matched-panel/workspace/.pandacode/design");
      assert.equal(await readFile(join(repoDir, "tokens.css"), "utf8"), compileTokensCss(JSON.parse(await readFile(join(repoDir, "tokens.json"), "utf8"))));
      const gallery = await readFile(join(out, "gallery.html"), "utf8");
      assert.match(gallery, /Reveal before &amp; after/);
      assert.match(gallery, /data:image\/png;base64/);
      assert.doesNotMatch(
        gallery,
        /<(?:script|link)[^>]+(?:src|href)=["']https?:/,
      );
      assert.match(
        await readFile(join(out, "comparison.md"), "utf8"),
        /Synthetic mock/,
      );
      const again = join(out, "report-again");
      await generateReport(
        join(out, "before", "summary.json"),
        join(out, "after", "summary.json"),
        again,
      );
      assert.match(
        await readFile(join(again, "comparison.md"), "utf8"),
        /mobile-fintech/,
      );
      // Summary metadata is untrusted; neither markup nor file paths may escape.
      const beforePath = join(out, "before", "summary.json");
      const clean = JSON.parse(await readFile(beforePath, "utf8"));
      const hostile = structuredClone(clean);
      hostile.runs[0].audit.artboards[0].width = '390;" onmouseover="alert(1)';
      await writeFile(beforePath, JSON.stringify(hostile));
      await generateReport(beforePath, join(out, "after", "summary.json"), again);
      assert.doesNotMatch(await readFile(join(again, "gallery.html"), "utf8"), /onmouseover/);
      for (const path of ["../escape.png", "/tmp/external.png", "sub/../../escape.png"]) {
        hostile.runs[0].audit.artboards[0].screenshot = path;
        await writeFile(beforePath, JSON.stringify(hostile));
        await assert.rejects(generateReport(beforePath, join(out, "after", "summary.json"), again), /screenshot.*path|outside.*artifact/i);
      }
      const externalDir = await mkdtemp(join(tmpdir(), "design-bench-external-"));
      try {
        await writeFile(join(externalDir, "outside.png"), await readFile(join(out, clean.runs[0].audit.artboards[0].screenshot)));
        await symlink(join(externalDir, "outside.png"), join(out, "escaping-link.png"));
        hostile.runs[0].audit.artboards[0].screenshot = "escaping-link.png";
        await writeFile(beforePath, JSON.stringify(hostile));
        await assert.rejects(generateReport(beforePath, join(out, "after", "summary.json"), again), /Screenshot path refused:.*(?:Linked|symbolic links)/is);
      } finally { await rm(externalDir, { recursive: true, force: true }); }
      await writeFile(beforePath, JSON.stringify(clean));
      const browser = await launchFixtureBrowser();
      try {
        const page = await browser.newPage({
          viewport: { width: 1280, height: 900 },
        });
        const errors = [],
          external = [];
        page.on("pageerror", (e) => errors.push(e.message));
        page.on("request", (r) => {
          if (/^https?:/.test(r.url())) external.push(r.url());
        });
        await page.goto(pathToFileURL(join(out, "gallery.html")).href);
        await page.setViewportSize({ width: 1440, height: 900 });
        const sliderLayout = await page.locator(".slider-label").first().evaluate((label) => {
          const range = document.createRange();
          range.selectNodeContents(label.querySelector("span") || label.firstChild);
          const text = range.getBoundingClientRect();
          const input = label.querySelector("input").getBoundingClientRect();
          return { lines: range.getClientRects().length, textRight: text.right, inputLeft: input.left };
        });
        assert.equal(sliderLayout.lines, 1, "comparison caption stays on one line at 1440px");
        assert.ok(sliderLayout.textRight <= sliderLayout.inputLeft, "caption and slider do not overlap");
        assert.equal(await page.locator(".deltas").isVisible(), false);
        await page.locator("select").first().selectOption({ label: "A" });
        await page
          .locator("input[type=range]")
          .first()
          .evaluate((input) => {
            input.value = "73";
            input.dispatchEvent(new Event("input", { bubbles: true }));
          });
        assert.equal(
          await page
            .locator(".compare")
            .first()
            .evaluate((el) => el.style.getPropertyValue("--position")),
          "73%",
        );
        await page.locator(".vote-label select").evaluateAll(selects => selects.forEach(select => { select.value = "A"; select.dispatchEvent(new Event("change")); }));
        await page.locator("#reveal").click();
        assert.equal(await page.locator(".deltas").isVisible(), true);
        assert.equal(
          await page.locator("#reveal").getAttribute("aria-pressed"),
          null,
        );
        assert.equal(await page.locator("select").first().inputValue(), "A");
        assert.equal(await page.locator('#reveal').innerText(), 'Hide before & after');
      await page.locator('#reveal').click();
      assert.equal(await page.locator('#reveal').getAttribute('aria-pressed'), null);
      assert.equal(await page.locator('#reveal').innerText(), 'Reveal before & after');
      assert.deepEqual(errors, []);
        assert.deepEqual(external, []);
      } finally {
        await browser.close();
      }
    } finally {
      await rm(out, { recursive: true, force: true });
    }
  },
);

test("browser environment forwards only essential OS/display vars and command.env without provider secrets", () => {
  const env = browserEnvironment(
    {
      PATH: "/usr/bin:/bin",
      HOME: "/home/tester",
      TMPDIR: "/tmp",
      TEMP: "/tmp",
      TMP: "/tmp",
      USER: "tester",
      LOGNAME: "tester",
      LANG: "en_US.UTF-8",
      LC_ALL: "C.UTF-8",
      LC_CTYPE: "en_US.UTF-8",
      TZ: "UTC",
      DISPLAY: ":99",
      WAYLAND_DISPLAY: "wayland-0",
      XDG_RUNTIME_DIR: "/run/user/1000",
      XDG_CONFIG_HOME: "/home/tester/.config",
      XDG_CACHE_HOME: "/home/tester/.cache",
      XAUTHORITY: "/home/tester/.Xauthority",
      DBUS_SESSION_BUS_ADDRESS: "unix:path=/run/user/1000/bus",
      FONTCONFIG_FILE: "/etc/fonts/fonts.conf",
      FONTCONFIG_PATH: "/etc/fonts",
      SYSTEMROOT: "C:\\Windows",
      COMSPEC: "C:\\Windows\\System32\\cmd.exe",
      WINDIR: "C:\\Windows",
      LOCALAPPDATA: "C:\\Users\\t\\AppData\\Local",
      APPDATA: "C:\\Users\\t\\AppData\\Roaming",
      USERPROFILE: "C:\\Users\\t",
      PATHEXT: ".COM;.EXE",
      ProgramData: "C:\\ProgramData",
      SystemDrive: "C:",
      OPENAI_API_KEY: "sk-openai-secret",
      ANTHROPIC_API_KEY: "sk-ant-secret",
      GEMINI_API_KEY: "gemini-secret",
      GOOGLE_API_KEY: "google-secret",
      GITHUB_TOKEN: "ghp_secret",
      AWS_ACCESS_KEY_ID: "AKIASECRET",
      AWS_SECRET_ACCESS_KEY: "aws-secret",
      AWS_SESSION_TOKEN: "aws-session",
      NODE_OPTIONS: "--require=/tmp/hook.js",
      ARBITRARY_SECRET: "top-secret",
      UNDEFINED_VAR: undefined,
    },
    { PANDACODE_JOB_NAME: "job-1", PANDACODE_TEST_CHROME: "/opt/chrome", OMITTED: undefined },
    "linux",
  );
  for (const secret of [
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GITHUB_TOKEN",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "NODE_OPTIONS",
    "ARBITRARY_SECRET",
    "UNDEFINED_VAR",
    "OMITTED",
  ]) {
    assert.equal(Object.hasOwn(env, secret), false, `${secret} must not be forwarded`);
  }
  for (const allowed of [
    "PATH", "HOME", "TMPDIR", "TEMP", "TMP", "USER", "LOGNAME", "LANG", "LC_ALL", "LC_CTYPE", "TZ",
    "DISPLAY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XAUTHORITY",
    "DBUS_SESSION_BUS_ADDRESS", "FONTCONFIG_FILE", "FONTCONFIG_PATH", "SYSTEMROOT", "COMSPEC", "WINDIR",
    "LOCALAPPDATA", "APPDATA", "USERPROFILE", "PATHEXT", "ProgramData", "SystemDrive",
  ]) {
    assert.ok(env[allowed], `${allowed} must be preserved`);
  }
  assert.equal(env.PANDACODE_JOB_NAME, "job-1");
  assert.equal(env.PANDACODE_TEST_CHROME, "/opt/chrome");

  const winEnv = browserEnvironment(
    { Path: "C:\\Windows\\System32", SystemRoot: "C:\\Windows", PROGRAMDATA: "C:\\ProgramData", openai_api_key: "sk-win", AWS_SECRET_ACCESS_KEY: "aws-win" },
    { SYSTEMROOT: "D:\\Windows", PANDACODE_JOB: "win-1" },
    "win32",
  );
  assert.deepEqual(winEnv, { Path: "C:\\Windows\\System32", PROGRAMDATA: "C:\\ProgramData", SYSTEMROOT: "D:\\Windows", PANDACODE_JOB: "win-1" });
});

test("offline Chrome enables the OS sandbox, disables networking, strips parent secrets and pins a private temp cwd", { timeout: 15000, skip: process.platform === "win32" }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'design-bench-chrome-flags-'));
  try {
    // Observe launchBrowser's actual spawned argv, env and cwd without depending on CDP's
    // optional --enable-automation permission for Browser.getBrowserCommandLine.
    const executable = join(dir, 'chrome.mjs'), argsFile = join(dir, 'args.json'), envFile = join(dir, 'env.json'), cwdFile = join(dir, 'cwd.json');
    await writeFile(executable, `#!/usr/bin/env node\nimport { statSync, writeFileSync } from 'node:fs'; writeFileSync(${JSON.stringify(argsFile)}, JSON.stringify(process.argv.slice(2))); writeFileSync(${JSON.stringify(envFile)}, JSON.stringify(Object.keys(process.env))); writeFileSync(${JSON.stringify(cwdFile)}, JSON.stringify({ cwd: process.cwd(), mode: statSync(process.cwd()).mode & 0o777 }));`);
    await chmod(executable, 0o755);
    const run = spawnSync(process.execPath, ['--input-type=module', '-e', `
      import { launchBrowser } from './benchmarks/design-bench/audit.mjs';
      try { await launchBrowser(); } catch {}
    `], {
      encoding: 'utf8',
      timeout: 10000,
      env: {
        ...process.env,
        PANDACODE_TEST_CHROME: executable,
        OPENAI_API_KEY: 'sk-openai-leak-check',
        ANTHROPIC_API_KEY: 'sk-ant-leak-check',
        GEMINI_API_KEY: 'gemini-leak-check',
        GITHUB_TOKEN: 'ghp_leak_check',
        AWS_SECRET_ACCESS_KEY: 'aws-leak-check',
        ARBITRARY_SECRET: 'custom-leak-check',
      },
    });
    assert.equal(run.status, 0, run.stderr);
    const args = JSON.parse(await readFile(argsFile, 'utf8'));
    const envKeys = new Set(JSON.parse(await readFile(envFile, 'utf8')));
    const observedCwd = JSON.parse(await readFile(cwdFile, 'utf8'));
    assert.ok(!args.includes('--no-sandbox'), 'Playwright must launch with the Chromium OS sandbox');
    assert.ok(!args.includes('--disable-software-rasterizer'), 'GPU-less Linux Chrome needs its software rasterizer fallback when --disable-gpu is set');
    for (const flag of ['--disable-gpu', '--renderer-process-limit=1', '--disable-dev-shm-usage', '--js-flags=--max-old-space-size=256', '--host-resolver-rules=MAP * ~NOTFOUND', '--proxy-server=http://127.0.0.1:1', '--proxy-bypass-list=<-loopback>', '--disable-background-networking', '--remote-debugging-pipe']) assert.ok(args.includes(flag), `Missing offline Chrome flag: ${flag}`);
    for (const secret of ['OPENAI_API_KEY', 'ANTHROPIC_API_KEY', 'GEMINI_API_KEY', 'GITHUB_TOKEN', 'AWS_SECRET_ACCESS_KEY', 'ARBITRARY_SECRET']) {
      assert.equal(envKeys.has(secret), false, `Chromium child must not inherit ${secret}`);
    }
    assert.equal(envKeys.has('PATH'), true, 'Chromium child must keep PATH');
    const canonicalTmp = await realpath(tmpdir());
    assert.ok(observedCwd.cwd.startsWith(canonicalTmp), `Chromium cwd must live under tmpdir (${canonicalTmp}), got ${observedCwd.cwd}`);
    assert.notEqual(observedCwd.cwd, await realpath(process.cwd()), 'Chromium must not inherit the checkout cwd');
    assert.equal(observedCwd.mode, 0o700, 'Chromium private temp cwd must be mode 0700');
    assert.equal(existsSync(observedCwd.cwd), false, 'Chromium private temp cwd must be removed on teardown');
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test(
  "browser measures alpha backgrounds, contrast thresholds, overflow, clipping and touch targets",
  { timeout: 180_000, skip: browserSkip },
  async () => {
    const dir = await mkdtemp(join(tmpdir(), "design-bench-dom-"));
    const browser = await launchBrowser();
    try {
      await writeFile(
        join(dir, "test.html"),
        `<!doctype html><meta name="artboard-width" content="390"><style>
      body{height:6300px;margin:0;background:white;color:black;font:16px/1.5 system-ui}h1{font-size:32px}
      #alpha{background:rgba(0,0,0,.5);color:white}#bad{color:#aaa}#large{font-size:24px;color:#777}
      #clip{width:30px;white-space:nowrap;overflow:hidden}#small{width:30px;height:30px}
      #overflow{width:391px}#hidden{display:none;color:#eee}
    </style><h1>Contrast evidence</h1><p id="alpha">Alpha-composited text</p><p id="bad">Too faint</p><p id="large">Large type passes</p><p id="clip">A sentence that cannot fit</p><button id="small">Go</button><div id="overflow">Wide</div><p id="hidden">Hidden low contrast</p><input id="input-value" style="color:#aaa;background:white" value="250.00">`,
      );
      const result = await auditDirectory({
        dir,
        out: join(dir, "audit"),
        browser,
        task: { themes: ["light"], artboards: ["test.html"] },
      });
      const board = result.artboards[0];
      assert.ok(board.layoutIssues.some(issue => issue.type === "vertical-clip" && issue.pixels >= 300));
      assert.ok(board.contrastFailures.some((f) => f.selector === "#bad"));
      assert.ok(
        board.contrastFailures.some((f) => f.selector === "#input-value"),
      );
      assert.ok(
        board.contrastFailures.some(
          (f) => f.selector === "#alpha" && Math.abs(f.ratio - 3.98) < 0.02,
        ),
      );
      assert.ok(
        !board.contrastFailures.some(
          (f) => f.selector === "#large" || f.selector === "#hidden",
        ),
      );
      for (const type of [
        "horizontal-overflow",
        "clipped-text",
        "small-touch-target",
      ])
        assert.ok(board.layoutIssues.some((i) => i.type === type));
      const readCapture = async (arm) => {
        const png = await readFile(join(dir, arm, "test-light.png"));
        const { width, height, channels, pixels } = decodePng(png);
        assert.equal(width, 780);
        assert.equal(height, board.height * 2);
        // The fixture is blank after y=400 CSS px. Check both PNGs in case
        // Chromium duplicates the same content in both and the comparison passes.
        assert.ok(pixels.subarray(800 * width * channels).every(channel => channel === 255),
          `${arm} capture contains unexpected paint below the fixture content`);
        return png;
      };
      const png = await readCapture("audit");
      const same = comparePngOutsideRegions(png, png, []);
      assert.equal(same.changedPixels, 0);
      assert.ok(same.comparedPixels > 0);
      assert.throws(() => decodePng(Buffer.from("not a PNG")), /PNG/);
      const html = await readFile(join(dir, "test.html"), "utf8");
      await writeFile(
        join(dir, "test.html"),
        html.replace("#bad{color:#aaa}", "#bad{color:#242423}"),
      );
      const changed = await auditDirectory({
        dir,
        out: join(dir, "changed"),
        browser,
        task: { themes: ["light"], artboards: ["test.html"] },
      });
      const changedPng = await readCapture("changed");
      assert.ok(
        comparePngOutsideRegions(png, changedPng, []).changedPixels > 0,
      );
      assert.equal(
        comparePngOutsideRegions(png, changedPng, [board.snapshots["#bad"]])
          .changedPixels,
        0,
      );
    } finally {
      await browser.close();
      await rm(dir, { recursive: true, force: true });
    }
  },
);

test(
  "live CLI adapters pass prompts without a shell, retain logs and enforce timeouts using local stubs",
  { timeout: 60000 },
  async () => {
    const dir = await mkdtemp(join(tmpdir(), "design-bench-adapters-"));
    const fake = join(dir, "fake-cli.mjs"),
      slow = join(dir, "slow-cli.mjs");
    const keys = [
      "PANDACODE_BENCH_CODEX",
      "PANDACODE_BENCH_CLAUDE",
      "PANDACODE_BENCH_KIMI",
      "PANDACODE_BENCH_ANTIGRAVITY",
      "PANDACODE_BENCH_OPENCODE",
    ];
    const original = Object.fromEntries(keys.map((k) => [k, process.env[k]]));
    try {
      await writeFile(
        fake,
        `#!/usr/bin/env node
if(process.argv.includes('--version')){console.log('fake-cli 1.0');process.exit(0);}
let input='';for await(const chunk of process.stdin)input+=chunk;
console.log(JSON.stringify({args:process.argv.slice(2),input}));`,
      );
      await chmod(fake, 0o755);
      for (const provider of [
        "codex",
        "claude",
        "kimi",
        "antigravity",
        "opencode",
      ]) {
        process.env["PANDACODE_BENCH_" + provider.toUpperCase()] = fake;
        assert.equal((await providerVersion(provider)).providerVersion, "fake-cli 1.0");
        const prompt = 'Literal prompt: $(printf unwanted), quotes "stay".';
        const result = await invokeProvider({
          provider,
          allowUnsandboxed: true,
          cwd: await realpath(await mkdir(join(dir, "workspace"), { recursive: true }).then(() => join(dir, "workspace"))),
          logDir: await mkdir(join(dir, "logs"), { recursive: true }).then(() => join(dir, "logs")),
          phase: provider,
          prompt,
          model: "pinned-model",
          images: ["codex", "antigravity", "opencode"].includes(provider)
            ? ["/tmp/reference.png"]
            : [],
        });
        const output = JSON.parse(result.stdout);
        assert.ok(output.args.includes("pinned-model"));
        if (provider === "kimi") {
          assert.equal(output.input, "");
          assert.ok(!output.args.includes("--auto"));
          assert.ok(!output.args.includes("--yolo"));
          assert.ok(
            output.args.some((a) => a.includes(provider + "-prompt.md")),
          );
        } else if (provider === "antigravity") {
          assert.equal(output.input, "");
          assert.ok(!output.args.includes("--dangerously-skip-permissions"));
          assert.ok(output.args.includes("--disable-slash-commands"));
          assert.ok(output.args.includes("--settings"));
          assert.ok(
            output.args.some(
              (a) =>
                a.includes('write_file(') && a.includes('/workspace/**)') && !a.includes('write_file(*)') && a.includes('"run_command(*)"'),
            ),
          );
          assert.ok(output.args.includes("--print"));
          assert.ok(output.args.includes(prompt));
        } else if (provider === "opencode") {
          assert.equal(output.input, "");
          assert.equal(output.args[0], "run");
          assert.ok(output.args.includes("--auto"));
          assert.ok(output.args.includes("--archived"));
          assert.ok(output.args.includes("--file"));
          assert.ok(output.args.includes("/tmp/reference.png"));
          assert.ok(output.args.includes(prompt));
        } else assert.equal(output.input, prompt);
        if (provider === "codex") {
          assert.ok(output.args.includes("/tmp/reference.png"));
          assert.deepEqual(output.args.filter((_, index) => output.args[index - 1] === "-c"), [
            'sandbox_mode="workspace-write"',
            "sandbox_workspace_write.network_access=false",
            'approval_policy="never"',
          ]);
        }
        assert.match(
          await readFile(join(dir, "logs", provider + "-prompt.md"), "utf8"),
          /Literal prompt/,
        );
      }
      await writeFile(slow, "#!/usr/bin/env node\nsetInterval(()=>{},1000);");
      await chmod(slow, 0o755);
      process.env.PANDACODE_BENCH_CODEX = slow;
      await assert.rejects(
        invokeProvider({
          provider: "codex", allowUnsandboxed: true,
          cwd: await realpath(await mkdir(join(dir, "workspace"), { recursive: true }).then(() => join(dir, "workspace"))),
          logDir: await mkdir(join(dir, "logs"), { recursive: true }).then(() => join(dir, "logs")),
          phase: "timeout",
          prompt: "test",
          timeoutMs: 100,
        }),
        /timed out/,
      );
      assert.equal(
        JSON.parse(await readFile(join(dir, "logs", "timeout-invocation.json"), "utf8"))
          .timedOut,
        true,
      );
    } finally {
      for (const key of keys)
        if (original[key] === undefined) delete process.env[key];
        else process.env[key] = original[key];
      await rm(dir, { recursive: true, force: true });
    }
  },
);

test("all six mock task templates preserve the baseline/v2 artifact contracts", async () => {
  for (const task of tasks)
    for (const arm of ["before", "after"]) {
      const files = await mockFiles(task, arm, "generate");
      for (const name of task.artboards) {
        assert.ok(files[name]);
        assert.match(
          files[name],
          new RegExp('artboard-width" content="' + task.width),
        );
      }
      if (arm === "after") {
        for (const name of [
          "tokens.json",
          "tokens.css",
          "system.md",
          "foundations.html",
        ])
          assert.ok(files[name]);
        const tokens = JSON.parse(files["tokens.json"]);
        assert.ok(tokens.colors.light);
        assert.ok(tokens.colors.dark);
      } else
        for (const name of [
          "tokens.json",
          "tokens.css",
          "system.md",
          "foundations.html",
        ])
          assert.equal(files[name], undefined);
    }
});

test("refinement receives exact audit evidence, screenshot paths and clarified preferences in its fresh session", () => {
  const task = tasks.find((t) => t.id === "underspecified-brief");
  const audit = {
    metrics: { overallScore: 65 },
    contrastFailures: [{ selector: "#label", ratio: 2.1, required: 4.5 }],
  };
  const answers = [
    {
      key: "workflow",
      question: "What matters each morning?",
      answer: task.profile.workflow,
    },
  ];
  const prompt = buildRefinementPrompt({
    task,
    audit,
    images: ["/tmp/screen-light.png"],
    clarification: { answers },
  });
  assert.ok(prompt.includes(JSON.stringify(audit, null, 2)));
  assert.ok(prompt.includes(JSON.stringify(answers, null, 2)));
  assert.ok(prompt.includes("/tmp/screen-light.png"));
  assert.match(prompt, /ONE refinement pass/);
  assert.match(prompt, /at most three high-impact fixes/);
  assert.match(prompt, /at most eight file-tool calls/);
});

test("refinement strips hidden characters from live artboard evidence and prompt fields", { timeout: 60_000, skip: browserSkip }, async () => {
  const chrome = await launchFixtureBrowser();
  const hidden = "\u202e\u{e0061}\u{e007f}\u2066\u034f\u200d\u000b";
  try {
    const html = `<p id="la${hidden.slice(0, -1)}bel">Low${hidden} contrast</p>`;
    const dom = await renderBoard(chrome, html, "", "light", null, 390, 30_000, undefined, null);
    const [sample] = dom.textSamples;
    assert.ok(sample.selector.includes("\u202e"));
    assert.ok(sample.text.includes("\u{e0061}"));
    const task = { ...tasks[0], brief: `Keep${hidden} this brief` };
    const audit = {
      contrastFailures: [{ ...sample, pair: `Ink${hidden} on paper` }],
      warnings: [`Check${hidden} spacing`],
      hardcodedColors: [`#12${hidden}3456`],
      layoutIssues: [{ [`la${hidden}bel`]: `Element${hidden} label` }],
    };
    const prompt = buildRefinementPrompt({ task, audit, images: [`/tmp/board${hidden}.png`],
      clarification: { answers: [{ answer: `Plain${hidden} text` }] } });
    for (const scalar of hidden) assert.ok(!prompt.includes(scalar));
    assert.doesNotMatch(prompt, /\\u000b/i);
    for (const evidence of ["#label", "Low contrast", "Ink on paper", "Check spacing", "#123456",
      '"label": "Element label"', "Keep this brief", "/tmp/board.png", "Plain text"])
      assert.ok(prompt.includes(evidence), evidence);
  } finally { await chrome.close(); }
});

test("revision credit requires a complete Studio pin resolved at the original artboard and selector", () => {
  const [comment] = tasks.find(t => t.id === "comment-revision").comments;
  const { expect: expectedEdit, ...pin } = comment;
  const resolved = { ...pin, status: "resolved" };
  const final = [{ name: pin.artboard, theme: "light", snapshots: { [pin.selector]: expectedEdit } }];
  const compare = (record) => compareRevision([], final, [comment], [record]);
  assert.equal(compare(resolved).commentPassRate, 100);
  assert.equal(compare({ ...resolved, createdAt: 0, note: null }).commentPassRate, 100);
  assert.equal(compare({ ...resolved, note: "Applied", replies: [{
    id: "reply-1", author: "agent", text: "Updated heading", createdAt: 1700000000001,
  }] }).commentPassRate, 100);
  for (const record of [
    { id: pin.id, status: "resolved" },
    { ...resolved, artboard: "other.html" },
    { ...resolved, selector: "#another-element" },
    { ...resolved, bbox: { ...pin.bbox, x: NaN } },
    { ...resolved, bbox: { ...pin.bbox, height: "42" } },
    { ...resolved, text: "   " },
    { ...resolved, text: "Invisible\u202e override" },
    { ...resolved, createdAt: 1.5 },
    { ...resolved, createdAt: -1 },
    { ...resolved, createdAt: Number.MAX_SAFE_INTEGER + 1 },
    { ...resolved, createdAt: undefined },
    { ...resolved, note: false },
    { ...resolved, replies: [{ id: "reply-1", author: "other", text: "Reply", createdAt: 1 }] },
    null,
  ]) {
    const result = compare(record);
    assert.equal(result.commentPassRate, 0, JSON.stringify(record));
    assert.equal(result.outcomes[0].resolved, false);
  }
});

test("revision credit uses the first valid pin for each ID", () => {
  const [comment] = tasks.find(t => t.id === "comment-revision").comments;
  const { expect: edit, ...pin } = comment;
  const openPin = { ...pin, status: "open" };
  const resolved = { ...pin, status: "resolved" };
  const final = [{ name: pin.artboard, theme: "light", snapshots: { [pin.selector]: edit } }];
  const score = (pins) => compareRevision([], final, [comment], pins).commentPassRate;
  assert.equal(score([openPin, resolved]), 0);
  assert.equal(score([{ ...resolved, selector: "#other" }, resolved]), 0);
  assert.equal(score([resolved, openPin]), 100);
  assert.equal(score([{ id: pin.id, status: "open" }, resolved]), 100);
});

test("benchmark, Preview and native Rust validate raw timestamps and admit the first 500 unique valid comment IDs", { timeout: 90_000, skip: cargoSkip }, async t => {
  const [comment] = tasks.find(t => t.id === "comment-revision").comments;
  const { expect: edit, ...pin } = comment;
  const resolved = { ...pin, status: "resolved" };
  const final = [{ name: pin.artboard, theme: "light", snapshots: { [pin.selector]: edit } }];
  const timestampCases = [
    ["0", true], ["9007199254740991", true], ["-1", false], ["9007199254740992", false],
    ["9007199254740991.1", false], ["1.0", false], ["1e3", false], ["-0", false],
  ].flatMap(([timestamp, valid], index) => {
    const createdAt = JSON.rawJSON(timestamp);
    return [
      [{ ...resolved, id: `comment-time-${index}`, createdAt }, valid],
      [{ ...resolved, id: `reply-time-${index}`, replies: [{
        id: "reply", author: "agent", text: "Timestamp boundary", createdAt,
      }] }, valid],
    ];
  });
  const unique = Array.from({ length: 497 }, (_, index) => ({ ...resolved, id: `pin-${index + 1}` }));
  const [first] = unique;
  const literalTimestamp = 'Keep the JSON example {"createdAt": 9007199254740991.1, "extra": 1e999} in this comment.';
  const records = [null, { ...first, text: "" }, { ...first, status: "open", createdAt: 1.5 },
    { ...first, note: null, text: literalTimestamp }, { ...first, status: "open" },
    ...timestampCases.map(([record]) => record), ...unique.slice(1)];
  const raw = JSON.stringify(records);
  const corruptCases = [
    ["timestamp overflow", JSON.stringify([first, { ...resolved, id: "overflow", createdAt: JSON.rawJSON("1e999") }])],
    ["bbox.x overflow", JSON.stringify([first, { ...resolved, id: "overflow-bbox", bbox: { ...pin.bbox, x: JSON.rawJSON("1e999") } }])],
    ["unknown field overflow", JSON.stringify([first, { ...resolved, id: "overflow-extra", extra: JSON.rawJSON("1e999") }])],
  ];
  const validTimestamps = timestampCases.filter(([, valid]) => valid).map(([record]) => record);
  const admitted = [first, ...validTimestamps, ...unique.slice(1)].slice(0, 500).map(({ id }) => id);
  const expectedPins = admitted.map(id => `${id} resolved`);
  const targets = [first, ...timestampCases.map(([record]) => record), ...unique.slice(1)]
    .map(record => ({ ...record, expect: edit }));
  const bench = compareRevision([], final, targets, raw);
  assert.deepEqual(bench.outcomes.filter(outcome => outcome.passed).map(({ id }) => id), admitted);

  const preview = spawnSync(process.execPath, ["--experimental-strip-types", "--input-type=module", "-e", `
    import { readFileSync } from 'node:fs';
    import { createPreviewDesign } from './src/preview-design.ts';
    const preview = createPreviewDesign();
    const { raw, corruptCases } = JSON.parse(readFileSync(0, 'utf8'));
    preview.setCommentsFile(raw);
    const pins = preview.comments().comments.map(({ id, status }) => id + ' ' + status);
    const corruptResults = corruptCases.map(([label, corruptRaw]) => {
      preview.setCommentsFile(corruptRaw);
      const { corrupt, comments } = preview.comments();
      return { label, corrupt, comments };
    });
    console.log(JSON.stringify({ pins, corruptResults }));
  `], {
    cwd: new URL("..", import.meta.url), input: JSON.stringify({ raw, corruptCases }), encoding: "utf8", timeout: 15_000,
  });
  assert.ifError(preview.error);
  assert.equal(preview.status, 0, preview.stderr);
  const { pins: previewPins, corruptResults } = JSON.parse(preview.stdout);
  assert.equal(previewPins[0], expectedPins[0], "Preview must admit the null note after rejecting the fractional timestamp");
  assert.deepEqual(previewPins, expectedPins);
  for (const { label, corrupt, comments } of corruptResults) {
    assert.equal(corrupt, true, `Preview rejects the entire file on ${label}`);
    assert.deepEqual(comments, [], `Preview does not keep the valid pin on ${label}`);
  }

  const dir = await mkdtemp(join(tmpdir(), "design-bench-comment-parity-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const native = new URL("../src-tauri/src/design/", import.meta.url);
  const [commentsRs, readRs, modRs] = await Promise.all(["comments.rs", "comments/read.rs", "mod.rs"].map(file =>
    readFile(new URL(file, native), "utf8")));
  // The comment model and its validation, up to the free-text normaliser.
  const declarations = commentsRs.match(/^const MAX_SAFE_TIMESTAMP[^]*?(?=^\/\/\/ The emoji presentation selector)/m)?.[0];
  const admission = readRs.match(/^fn salvage_comments\([^]*?\n\}\n/m)?.[0];
  const limits = modRs.match(/^(?:pub\(crate\) )?const MAX_(?:COMMENTS|SELECTOR|COMMENT_BYTES): usize = \d+;/gm);
  assert.ok(declarations && admission && limits?.length === 3, "native comment declarations, validation and limits must be present");
  // Compile the real native types, deserialization and admission without linking Tauri.
  // These records all use a known artboard name and plain text.
  await Promise.all([
    // Seed the app lock: a fresh resolve could pick a version CI never fetched (a yanked serde broke --offline).
    copyFile(new URL("../src-tauri/Cargo.lock", import.meta.url), join(dir, "Cargo.lock")),
    writeFile(join(dir, "comments.json"), raw),
    writeFile(join(dir, "overflow.json"), JSON.stringify(corruptCases)),
    writeFile(join(dir, "Cargo.toml"), `
[package]
name = "design-comment-parity"
version = "0.0.0"
edition = "2021"
[[bin]]
name = "design-comment-parity"
path = "main.rs"
[dependencies]
serde = { version = "1", features = ["derive"] }
serde_json = "1"
`),
    writeFile(join(dir, "main.rs"), `
#![allow(dead_code)]
mod comments {
    use serde::{Deserialize, Serialize};
    use serde_json::Value;
    use std::collections::HashSet;
    use std::path::Path;
    type Result<T> = std::result::Result<T, String>;
    // No record carries a provenance signature, so trust leaves each comment as read.
    mod provenance {
        use super::*;
        pub const NOTE_TRUSTED_FIELD: &str = "noteTrusted";
        pub fn stored_sig(_: &Value) -> Option<String> { None }
        pub fn trusted(_: &Path, _: Option<&str>, _: Option<&str>, comment: Comment) -> Comment { comment }
    }
    fn has_disallowed_invisible(_: &str, _: bool) -> bool { false }
    fn artboard_name(name: &str) -> Result<String> { Ok(name.into()) }
    fn bounded_warning(_: &[String]) -> Option<String> { None }
    // Only CommentMutation's Restore variant names the Delete result (comments/restore.rs).
    type DeletedComment = Comment;
    ${limits.join("\n")}
    ${declarations}
    ${admission}
    pub fn run() {
        let cases: Vec<(String, String)> = serde_json::from_reader(std::fs::File::open("overflow.json").unwrap()).unwrap();
        // Use the same whole-file parse as comments_snapshot_from.
        for (label, overflow) in cases {
            let error = serde_json::from_str::<Value>(&overflow).unwrap_err();
            assert!(error.to_string().contains("number out of range"), "{label}: {error}");
        }
        let records = serde_json::from_reader(std::fs::File::open("comments.json").unwrap()).unwrap();
        for (_, pin) in salvage_comments(records, Path::new("."), None).0 {
            let status = serde_json::to_value(pin.status).unwrap();
            println!("{} {}", pin.id, status.as_str().unwrap());
        }
    }
}
fn main() { comments::run(); }
`),
  ]);
  const rust = spawnSync("cargo", ["run", "--quiet", "--offline"], {
    cwd: dir, encoding: "utf8", timeout: 70_000,
  });
  for (const [label, corruptRaw] of corruptCases) {
    assert.throws(() => compareRevision([], final, targets, corruptRaw), /outside the JSON number range/,
      `Benchmark rejects the entire file on ${label}`);
  }
  if (!requireToolchain && (rust.error?.code === "ENOENT" || /no matching package named|attempting to make an HTTP request, but --offline was specified/.test(rust.stderr ?? ""))) {
    t.diagnostic("Rust toolchain or cached crates unavailable; checked benchmark and Preview admission");
    return;
  }
  assert.ifError(rust.error);
  assert.equal(rust.status, 0, rust.stderr);
  const rustPins = rust.stdout.trim().split(/\r?\n/);
  assert.equal(rustPins[0], expectedPins[0], "Rust must admit the null note after rejecting the fractional timestamp");
  assert.deepEqual(rustPins, expectedPins);
});

test("audit reads comments.json up to exactly 512 KiB of UTF-8", async t => {
  const dir = await mkdtemp(join(tmpdir(), "design-bench-comment-size-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const file = join(dir, "comments.json");
  const browser = { newContext() { throw new Error("Reached browser"); } };
  const audit = () => auditDirectory({ dir, out: join(dir, "out"), browser,
    seed: [], task: { themes: ["light"], artboards: ["board.html"], comments: [] } });
  const contents = '[{"unknown":"' + "é".repeat((512 * 1024 - 16) / 2) + '"}]';
  assert.equal(Buffer.byteLength(contents), 512 * 1024);
  await writeFile(join(dir, "board.html"), "<p>Board</p>");
  await writeFile(file, contents);
  await assert.rejects(audit, /Reached browser/);
  await writeFile(file, contents + " ");
  await assert.rejects(audit, /byte limit/i);
});


test("shared craft is normalized and independent of token adherence", () => {
  const metrics = { tokenAdherence: 0, wcagContrastPassRate: 100, layoutIntegrity: 100, typographyCraft: 100, antiSlopScore: 100, crossScreenConsistency: 100 };
  assert.equal(computeSharedCraftScore(metrics), 100);
  assert.equal(computeSharedCraftScore({ ...metrics, tokenAdherence: 100 }), 100);
  assert.throws(() => computeSharedCraftScore({}), /metric/i);
});

test("provider environment forwards only base and selected provider variables", () => {
  const env = providerEnvironment("antigravity", { PATH: "/bin", HOME: "/home/test", XDG_CONFIG_HOME: "/config", AGY_API_KEY: "selected", OPENAI_API_KEY: "unrelated", AWS_SECRET_ACCESS_KEY: "secret", NODE_OPTIONS: "--require malicious", CLAUDECODE: "nested", RANDOM_SECRET: "secret" });
  assert.deepEqual(env, { PATH: "/bin", HOME: "/home/test", XDG_CONFIG_HOME: "/config", AGY_API_KEY: "selected" });
});

test("task workspaces are fresh and outside repository ancestry", async () => {
  const one = await createTaskWorkspace(), two = await createTaskWorkspace();
  try {
    assert.notEqual(one, two);
    assert.ok(!one.startsWith(process.cwd() + "/"));
    assert.ok(one.startsWith((await realpath(tmpdir())).replace(/\/$/, "") + "/"));
    assert.equal(existsSync(join(one, "AGENTS.md")), false);
  } finally { await rm(one, { recursive: true, force: true }); await rm(two, { recursive: true, force: true }); }
});

/** The native design tests (`design/tests.rs` and every split `design/tests/*.rs`) plus extra `design/` sources. */
async function readNativeDesignTests(extra = []) {
  const design = new URL("../src-tauri/src/design/", import.meta.url);
  const split = (await readdir(new URL("tests/", design))).filter(file => file.endsWith(".rs")).sort().map(file => `tests/${file}`);
  return (await Promise.all(["tests.rs", ...split, ...extra].map(file => readFile(new URL(file, design), "utf8")))).join("\n");
}

/** `source.match(pattern)`, failing with a named message instead of a TypeError when the Rust code moved. */
function mustMatch(source, pattern, what) {
  const match = source.match(pattern);
  assert.ok(match, `Could not find ${what}; update this test if the Rust code moved`);
  return match;
}

test("Rust, Studio TypeScript and benchmark compilers share canonical defaults, CSS and rejections", async () => {
  // system.rs and, once split, its system/*.rs modules (the token store lives in system/store.rs).
  const systemDir = new URL("../src-tauri/src/design/system/", import.meta.url);
  const systemSplit = existsSync(systemDir) ? (await readdir(systemDir)).filter(file => file.endsWith(".rs")).sort().map(file => `system/${file}`) : [];
  const rust = await readNativeDesignTests(['system.rs', ...systemSplit]);
  const contract = mustMatch(rust, /fn round16_css_token_values_require_balanced_delimiters_and_quotes\(\) \{([^]*?)\n\}/,
    'round16_css_token_values_require_balanced_delimiters_and_quotes in src-tauri/src/design/tests{.rs,/*.rs}')[1];
  const cases = [...contract.matchAll(/for value in (\[[^]*?\]) \{\s*assert!\((!?)safe_css_value/g)]
    .map(([, list, negated]) => ({ values: JSON.parse(list.replace(/,\s*\]$/, "]")), valid: !negated }));
  assert.deepEqual(cases.map(group => group.valid), [false, true]);
  // Import the real module in Node; do not extract/transpile a copied function.
  const run = spawnSync(process.execPath, ["--experimental-strip-types", "--input-type=module", "-e", `
    import { DEFAULT_TOKENS, compileTokensCss } from './src/design-tokens.ts';
    const valid = [
      DEFAULT_TOKENS,
      { ...DEFAULT_TOKENS, extra: ${JSON.stringify(Object.fromEntries(
        [...mustMatch(rust, /fn round6_canonical_compiler_golden_matches_typescript_and_benchmark[^]*?extra: map\(&\[([^]*?)\]\)/,
          'round6_canonical_compiler_golden_matches_typescript_and_benchmark in src-tauri/src/design/tests{.rs,/*.rs}')[1]
          .matchAll(/\("([^"]+)", "([^"]+)"\)/g)].map(([, key, value]) => [key, value])
      ))} },
      { ...DEFAULT_TOKENS, typeScale: { URLValue: '20px', BG: '16px', XMLHttpRequest: '24px' } },
      { ...DEFAULT_TOKENS, extra: { '--ds-card': 'var(--color-bg)', 'dark.ds-card': '#222', BG: '#fff', 'dark.BG': '#111' } },
      { ...DEFAULT_TOKENS, extra: { 'dark-accent': '#fff', 'dark.accent': '#111' } },
      { ...DEFAULT_TOKENS, space: { '0.5': '2px', '1.5': '6px', '2': '8px', '10': '40px' } },
    ];
    const invalid = [null, [], {}, ...[null, [], '', 1, true].map(extra => ({ ...DEFAULT_TOKENS, extra }))];
    const change = (path, value, remove = false) => {
      const tokens = structuredClone(DEFAULT_TOKENS), keys = path.split('.');
      let parent = tokens; for (const key of keys.slice(0, -1)) parent = parent[key];
      if (remove) delete parent[keys.at(-1)]; else parent[keys.at(-1)] = value;
      invalid.push(tokens);
    };
    for (const path of ['fonts', 'colors', 'colors.light', 'colors.dark', 'typeScale', 'space', 'radius', 'shadow']) {
      change(path, null); change(path, []); change(path, undefined, true);
    }
    for (const name of ['', 'x'.repeat(201), 'é'.repeat(101)]) change('name', name);
    for (const version of [0, -1, 1.5, 0x100000000, '1']) change('version', version);
    change('fonts.display', undefined, true); change('fonts.body', 1);
    for (const key of ['', 'bad!', 'é', 'x'.repeat(101)]) change('space', { [key]: '4px' });
    change('space', { textMuted: '4px', 'text-muted': '8px' });
    change('space', Object.fromEntries(Array.from({ length: 257 }, (_, i) => ['step' + i, '1px'])));
    for (const value of ['', 1, 'x'.repeat(2049), 'é'.repeat(1025), 'red; color: blue', '{red}', '<style>',
      String.fromCharCode(92), String.fromCharCode(0), String.fromCharCode(127), String.fromCharCode(159),
      'URL(https://invalid.example)', '@IMPORT', 'Expression(1)', '/* comment */',
      ...['image-set("https://x")', '-webkit-image-set("x")', 'src("https://x")', 'cross-fade(...)'].flatMap(value => [value, value.toUpperCase()])]) change('colors.light.bg', value);
    for (const value of ${JSON.stringify([JSON.parse('"\\ud800"'), JSON.parse('"\\udfff"')])}) {
      change('extra', { probe: value });
      change('extra', { [value]: '1px' });
      change('name', value);
    }
    valid.push({ ...DEFAULT_TOKENS, extra: { probe: '🌿' } });
    for (const key of ['dark.', '0.5', 'dark.a.b', 'x'.repeat(65)]) change('extra', { [key]: 'red' });
    valid.push({ ...DEFAULT_TOKENS, extra: { 'dark.--accent': '#fff', 'dark.accent': '#eee' } });
    change('extra', { 'dark.bg': 'red; color: blue' });
    valid.push({ ...DEFAULT_TOKENS, extra: { 'dark.textMuted': '#fff', 'dark.text-muted': '#eee' } });
    change('extra', Object.fromEntries(Array.from({ length: 150 }, (_, i) => ['item' + i, 'x'.repeat(2048)])));
    change('extra', { 'font-body': 'Arial' });
    for (const group of ${JSON.stringify(cases)}) for (const value of group.values) {
      if (group.valid) valid.push({ ...DEFAULT_TOKENS, extra: { probe: value } });
      else change("extra", { probe: value });
    }
    const boundary = {
      name: 'Persistence limit', version: 1,
      fonts: { display: 'x', body: 'x', mono: 'x' }, colors: { light: {}, dark: {} },
      typeScale: {}, space: {}, radius: {}, shadow: {},
      extra: Object.fromEntries(Array.from({ length: 150 }, (_, i) => ['item' + i, ''])),
    };
    const payload = 261671 - Buffer.byteLength(JSON.stringify(boundary));
    for (const key of Object.keys(boundary.extra)) boundary.extra[key] = 'x'.repeat(Math.floor(payload / 150));
    boundary.extra.item0 += 'x'.repeat(payload % 150);
    const cssBoundary = {
      ...boundary, extra: {},
      colors: { dark: {}, light: Object.fromEntries(Array.from({ length: 65 }, (_, i) => ['color' + i, 'x'.repeat(2048)])) },
    };
    const { extra, ...canonicalBoundary } = boundary;
    canonicalBoundary.colors = { light: {}, dark: Object.fromEntries(
      Array.from({ length: 130 }, (_, i) => ['color' + i, 'x']),
    ) };
    let remaining = 262140 - Buffer.byteLength(JSON.stringify(canonicalBoundary, null, 2) + "\\n");
    for (const key of Object.keys(canonicalBoundary.colors.dark)) {
      const size = Math.min(remaining, 2047);
      canonicalBoundary.colors.dark[key] += 'x'.repeat(size);
      remaining -= size;
    }
    valid.push({ ...canonicalBoundary, extra: {} });
    const result = tokens => { try { return { css: compileTokensCss(tokens) }; } catch (error) { return { error: error.message }; } };
    console.log(JSON.stringify([...valid.map(tokens => ({ tokens, valid: true, result: result(tokens) })),
      ...invalid.map(tokens => ({ tokens, valid: false, result: result(tokens) })), { tokens: boundary, result: result(boundary) }, { tokens: cssBoundary, result: result(cssBoundary) }]));
  `], { encoding: "utf8", timeout: 10000, maxBuffer: 2 * 1024 * 1024 });
  assert.equal(run.status, 0, run.stderr);
  const fixtures = JSON.parse(run.stdout);
  const cssBoundary = fixtures.pop();
  const boundary = fixtures.pop();
  for (const [index, fixture] of fixtures.entries()) {
    const label = `compiler parity fixture ${index}`;
    if (fixture.valid) {
      assert.equal(fixture.result.error, undefined, label);
      assert.equal(compileTokensCss(fixture.tokens), fixture.result.css, label);
    } else {
      assert.ok(fixture.result.error, `Studio must reject ${label}`);
      // Error prose differs, but both public compilers must reject every case.
      assert.throws(() => compileTokensCss(fixture.tokens), Error, label);
    }
  }
  const { extra: emptyExtra, ...canonicalBoundary } = fixtures.find(
    fixture => fixture.tokens?.name === "Persistence limit" && fixture.tokens.extra &&
      !Object.keys(fixture.tokens.extra).length,
  ).tokens;
  assert.deepEqual(emptyExtra, {});
  assert.equal(Buffer.byteLength(JSON.stringify(canonicalBoundary, null, 2) + "\n"), 262_140);
  assert.ok(Buffer.byteLength(JSON.stringify({ ...canonicalBoundary, extra: {} }, null, 2) + "\n") > 256 * 1024);
  assert.match(rust, /skip_serializing_if = "BTreeMap::is_empty"\)\]\s+pub extra:/);
  assert.equal(Buffer.byteLength(JSON.stringify(boundary.tokens)), 261_671);
  const persistedBytes = Buffer.byteLength(JSON.stringify(boundary.tokens, null, 2) + "\n");
  assert.equal(persistedBytes, 262_648);
  assert.throws(() => compileTokensCss(boundary.tokens), /too large/i);
  assert.match(rust, /const MAX_SYSTEM: u64 = 256 \* 1024;/);
  assert.match(rust, /let pretty_len = serde_json::to_string_pretty\(tokens\)\s*\.map_err\([^\n]+\)\?\s*\.len\(\)\s*\+ 1;\s+if pretty_len as u64 > MAX_SYSTEM/);
  assert.match(rust, /let json = serde_json::to_string_pretty\(tokens\)[^\n]+ \+ "\\n";\s+if json\.len\(\) as u64 > MAX_SYSTEM/);
  assert.match(rust, /if css\.len\(\) as u64 > MAX_SYSTEM/);
  assert.ok(persistedBytes > 256 * 1024, "Rust's persistence guard must reject the boundary fixture");
  assert.match(boundary.result.error ?? "", /too large/i, "Studio must reject the persistence size boundary");

  // Light tokens render in both :root and the light theme, so CSS can overflow
  // independently of the persisted JSON.
  assert.ok(Buffer.byteLength(JSON.stringify(cssBoundary.tokens, null, 2) + "\n") <= 256 * 1024);
  assert.match(cssBoundary.result.error ?? "", /too large/i, "Studio must reject oversized CSS");
  assert.throws(() => compileTokensCss(cssBoundary.tokens), { name: "Error", message: "Design tokens are too large" });
  assert.match(rust, /tokens\s*\.extra\s*\.keys\(\)\s*\.find\(\|key\| built_in_owns_extra\(tokens, key\)\)/);
  assert.match(rust, /"color-accent", "dark.color-accent"/);
  assert.match(rust, /let payload = 261_671[\s\S]*?262_648/);
  const defaults = rust.match(/impl Default for DesignTokens \{([\s\S]*?)\n#\[derive/)[1];
  const rustDefaults = { name: defaults.match(/name: ("[^"\n]*")\.into\(\)/)[1], version: Number(defaults.match(/version: (\d+)/)[1]) };
  rustDefaults.name = JSON.parse(rustDefaults.name);
  const map = field => {
    const body = defaults.match(new RegExp(field + ': map\\(\\&\\[([\\s\\S]*?)\\]\\)'));
    assert.ok(body, `Rust default category ${field} must be parsed`);
    return Object.fromEntries([...body[1].matchAll(/\("([^"\n]*)", "([^"\n]*)"\)/g)].map(([, k, v]) => [k, v]));
  };
  for (const [field, rustField] of [['fonts', 'fonts'], ['typeScale', 'type_scale'], ['radius', 'radius'], ['shadow', 'shadow']]) rustDefaults[field] = map(rustField);
  rustDefaults.colors = { light: map('light'), dark: map('dark') };
  // Parse the generated Rust spacing range and multiplier, rather than copying TS defaults.
  const space = defaults.match(/space: \((\d+)\.\.=(\d+)\)\s*\.map\(\|i\| \(i\.to_string\(\), format!\("\{\}px", i \* (\d+)\)\)\)/);
  assert.ok(space, 'Rust default spacing generator must be parsed');
  rustDefaults.space = Object.fromEntries(Array.from({ length: Number(space[2]) - Number(space[1]) + 1 }, (_, i) => {
    const step = i + Number(space[1]); return [String(step), `${step * Number(space[3])}px`];
  }));
  assert.match(defaults, /extra: BTreeMap::new\(\)/);
  assert.deepEqual(fixtures[0].tokens, rustDefaults, 'Rust DesignTokens::default() and TS DEFAULT_TOKENS drifted');
  assert.equal(compileTokensCss(rustDefaults), fixtures[0].result.css, 'Rust defaults must compile identically in benchmark');
  const golden = rust.match(/fn round6_canonical_compiler_golden_matches_typescript_and_benchmark\(\)[\s\S]*?let expected = r##"([\s\S]*?)"##/);
  assert.ok(golden, 'Rust compile_tokens golden CSS must be present');
  assert.equal(fixtures[1].result.css, golden[1], 'TS output must match Rust canonical CSS byte-for-byte');
  assert.equal(compileTokensCss(fixtures[1].tokens), golden[1], 'Benchmark output must match Rust canonical CSS byte-for-byte');

  const safeValue = rust.match(/fn safe_css_value\([^]*?\n\}/)[0];
  const blocked = safeValue.match(/!\[([^]*?)\]\s*\.iter\(\)/);
  assert.ok(blocked, 'Rust CSS loader blocklist must be parsed');
  const rustBlocked = [...blocked[1].matchAll(/"([^"\n]*)"/g)].map(([, value]) => value);
  const expectedBlocked = ['url(', '@import', 'expression(', '/*', '*/', 'image-set(', '-webkit-image-set(', 'image(', 'element(', 'src(', 'cross-fade('];
  assert.deepEqual([...rustBlocked].sort(), [...expectedBlocked].sort(), 'Rust CSS loader blocklist drifted');
  // The benchmark has no blocklist of its own: it imports Studio's safeCssValue.
  const source = await readFile(new URL('../src/design-tokens.ts', import.meta.url), 'utf8');
  const blocklist = source.match(/\[([^\[\]]*)\]\.some\(s => value\.toLowerCase\(\)\.includes\(s\)\)/);
  assert.ok(blocklist, 'src/design-tokens.ts: case-insensitive CSS loader blocklist must be parsed');
  const values = [...blocklist[1].matchAll(/['"]([^'"\n]*)['"]/g)].map(([, value]) => value);
  assert.deepEqual(values.sort(), [...rustBlocked].sort(), 'src/design-tokens.ts: CSS loader blocklist differs from Rust');

});

/** Every code point, as inclusive [first, last] runs where `predicate` holds. Surrogates are skipped: a Rust `char`
 *  cannot be one, and the compilers refuse lone surrogates separately. */
const codePointRuns = (predicate) => {
  const runs = [];
  let start = -1;
  for (let cp = 0; cp <= 0x10ffff + 1; cp++) {
    const hit = cp <= 0x10ffff && !(cp >= 0xd800 && cp <= 0xdfff) && predicate(cp);
    if (hit && start < 0) start = cp;
    else if (!hit && start >= 0) { runs.push([start, cp - 1]); start = -1; }
  }
  return runs;
};
const inRuns = (runs, cp) => runs.some(([first, last]) => cp >= first && cp <= last);
const hex = (cp) => "U+" + cp.toString(16).toUpperCase().padStart(4, "0");

/** Native hidden-text rules, read from the scalar `match` arms and the adjacent emoji ranges. */
async function parseRustInvisible() {
  const source = await readFile(new URL("../src-tauri/src/design/mod.rs", import.meta.url), "utf8");
  const body = source.match(/fn disallowed_invisible\(c: char, allow_newlines: bool\) -> bool \{\s*match c \{([^]*?)\n    \}\n\}/);
  assert.ok(body, "Rust disallowed_invisible match must be parsed");
  const char = (literal) => {
    const escapes = { "\\n": 0x0a, "\\r": 0x0d, "\\t": 0x09 };
    if (literal in escapes) return escapes[literal];
    const unicode = literal.match(/^\\u\{([0-9A-Fa-f]{1,6})\}$/);
    assert.ok(unicode, `unexpected Rust char literal '${literal}'`);
    return parseInt(unicode[1], 16);
  };
  const arms = [];
  for (const [, patterns, result] of body[1].matchAll(/((?:\s*\|?\s*(?:'[^']+'(?:\.\.='[^']+')?|_))+)\s*=>\s*([^,]+),/g)) {
    const ranges = [...patterns.matchAll(/'([^']+)'(?:\.\.='([^']+)')?|_/g)].map(([whole, first, last]) =>
      whole === "_" ? [0, 0x10ffff] : [char(first), char(last ?? first)]);
    const verdict = result.trim();
    assert.ok(["true", "false", "!allow_newlines"].includes(verdict), `unexpected Rust arm result ${verdict}`);
    arms.push({ ranges, verdict: (allowNewlines) => verdict === "true" || (verdict === "!allow_newlines" && !allowNewlines) });
  }
  assert.ok(arms.length >= 5, "Rust disallowed_invisible arms must be parsed");
  assert.deepEqual(arms.at(-1).ranges, [[0, 0x10ffff]], "the Rust match must end with a catch-all arm");
  const scalar = (cp, allowNewlines) => arms.find(arm => inRuns(arm.ranges, cp)).verdict(allowNewlines);
  // The emoji and joining-script tables live in the shared data file all three filters read.
  assert.match(source, /const HIDDEN_TEXT_JSON: &str = include_str!\("\.\.\/\.\.\/\.\.\/shared\/design-hidden-text\.json"\);/);
  const shared = JSON.parse(await readFile(new URL("../shared/design-hidden-text.json", import.meta.url), "utf8"));
  const ranges = shared.emojiJoinNeighbors, scripts = shared.joinerScripts;
  assert.match(source, /fn is_emoji_join_neighbor\(c: char\) -> bool \{\s*in_ranges\(&HIDDEN_TEXT\.emoji_join_neighbors, c\)\s*\}/);
  for (const [index, [first, last]] of ranges.entries()) {
    assert.ok(first <= last && (index === 0 || ranges[index - 1][1] + 1 < first), 'shared emoji ranges must be sorted and merged');
  }
  // The contextual exceptions, read as source so a change to one rule fails here until the model below follows it.
  assert.match(source, /fn visible_base\(c: char\) -> bool \{\s*!c\.is_whitespace\(\) && !disallowed_invisible\(c, true\)\s*\}/);
  assert.match(source, /fn joining_letter\(c: char\) -> bool \{\s*in_ranges\(&HIDDEN_TEXT\.joiner_scripts, c\) && visible_base\(c\)\s*\}/);
  assert.match(source, /'\\u\{FE0E\}' \| '\\u\{FE0F\}' => previous\.is_some_and\(visible_base\),/);
  assert.match(source, /let emoji_left = previous\.is_some_and\(is_emoji_join_neighbor\)\s*\|\| \(matches!\(previous, Some\('\\u\{FE0E\}' \| '\\u\{FE0F\}'\)\)\s*&& before\.is_some_and\(is_emoji_join_neighbor\)\);/);
  assert.match(source, /\(c == '\\u\{200D\}' && emoji_left && next\.is_some_and\(is_emoji_join_neighbor\)\)\s*\|\| \(previous\.is_some_and\(joining_letter\) && next\.is_some_and\(joining_letter\)\)/);
  assert.match(source, /'\\u\{00AD\}' => \{\s*allow_newlines && previous\.is_some_and\(visible_base\) && next\.is_some_and\(visible_base\)\s*\}/);
  assert.match(source, /let hidden = disallowed_invisible\(c, allow_newlines\)\s*&& !contextually_allowed\(c, before, previous, chars\.peek\(\)\.copied\(\), allow_newlines\);/);
  assert.match(source, /fn has_disallowed_invisible\(s: &str, allow_newlines: bool\) -> bool \{\s*checked_characters\(s, allow_newlines\)\.any\(\|\(_, disallowed\)\| disallowed\)/);
  const isEmojiNeighbor = (cp) => cp !== undefined && inRuns(ranges, cp);
  const visibleBase = (cp) => cp !== undefined && !/\s/u.test(String.fromCodePoint(cp)) && !scalar(cp, true);
  const joiningLetter = (cp) => visibleBase(cp) && inRuns(scripts, cp);
  const selector = (cp) => cp === 0xfe0e || cp === 0xfe0f;
  const allowed = (scalars, i, allowNewlines) => {
    const [cp, previous, next] = [scalars[i], scalars[i - 1], scalars[i + 1]];
    if (selector(cp)) return visibleBase(previous);
    if (cp === 0x200d || cp === 0x200c) {
      const emojiLeft = isEmojiNeighbor(previous) || (selector(previous) && isEmojiNeighbor(scalars[i - 2]));
      return (cp === 0x200d && emojiLeft && isEmojiNeighbor(next)) || (joiningLetter(previous) && joiningLetter(next));
    }
    return cp === 0xad && allowNewlines && visibleBase(previous) && visibleBase(next);
  };
  const text = (value, allowNewlines) => [...value].map(ch => ch.codePointAt(0)).some((cp, i, scalars) =>
    scalar(cp, allowNewlines) && !allowed(scalars, i, allowNewlines));
  return { scalar, text, ranges, scripts };
}

/** A small valid token set the benchmark compiler accepts. */
const DEFAULT_BENCH_TOKENS = Object.freeze({
  name: "Parity", version: 1,
  fonts: { display: "Georgia, serif", body: "system-ui, sans-serif", mono: "ui-monospace, monospace" },
  colors: { light: { bg: "#ffffff", text: "#111111" }, dark: { bg: "#111111", text: "#ffffff" } },
  typeScale: { base: "16px" }, space: { 1: "4px" }, radius: { md: "12px" }, shadow: { card: "0 2px 12px rgb(0 0 0 / 0.06)" },
});

test("Studio and benchmark token names reject hidden characters and allow emoji joiners", () => {
  const names = {
    valid: ["Studio name", "Studio 👨‍👩‍👧‍👦"],
    invalid: ["\u202E", "\u200B", "\u200D", "\u17B4", "\u2065", "\uFFF0", "\u{E0041}", "\u{E01F0}", "\n", "\t"]
      .map(character => `Studio${character}name`),
  };
  const run = spawnSync(process.execPath, ["--experimental-strip-types", "--input-type=module", "-e", `
    import assert from 'node:assert/strict';
    import * as studio from './src/design-tokens.ts';
    import * as benchmark from './benchmarks/design-bench/audit.mjs';
    const { valid, invalid } = JSON.parse(process.argv[1]);
    const base = studio.compileTokensCss(studio.DEFAULT_TOKENS);
    for (const [label, compiler] of [['Studio', studio], ['benchmark', benchmark]]) {
      for (const name of valid) {
        assert.equal(compiler.compileTokensCss({ ...studio.DEFAULT_TOKENS, name }), base, label);
      }
      for (const name of invalid) {
        const codePoint = name.codePointAt('Studio'.length).toString(16).toUpperCase();
        assert.throws(() => compiler.compileTokensCss({ ...studio.DEFAULT_TOKENS, name }),
          { message: /^Design tokens need a name and positive version\\.?$/ }, label + ' must reject U+' + codePoint);
      }
    }
  `, JSON.stringify(names)], { encoding: "utf8", timeout: 10000 });
  assert.equal(run.status, 0, run.stderr);
});

test("Rust, Studio TypeScript and benchmark hidden-text filters agree on all 1,112,064 Unicode scalars and ZWJ contexts", async () => {
  const rust = await parseRustInvisible();
  const { hasHiddenText: benchHidden, safeCssValue: benchSafe } = await import("../benchmarks/design-bench/audit.mjs");
  const hiddenProbes = [0x00, 0x09, 0x0a, 0x0d, 0x1f, 0x7f, 0x85, 0x9f, 0xad, 0x61c, 0x17b4, 0x17b5, 0x180e, 0x200b, 0x200c, 0x200d, 0x200e, 0x200f,
    0x202a, 0x202e, 0x2060, 0x2065, 0x2066, 0x2069, 0x206f, 0xfe00, 0xfe0f, 0xfeff, 0xfff0, 0xfff8, 0xfff9, 0xfffb,
    0xe0000, 0xe0001, 0xe0041, 0xe007f, 0xe0080, 0xe0100, 0xe01ef, 0xe01f0, 0xe0fff].map(cp => String.fromCodePoint(cp));
  const safeValues = ["#fff", "Inter, system-ui, sans-serif", "0 2px 12px rgb(0 0 0 / 0.06)", "\u{1F469}‍\u{1F4BB}", "中文", "café", "\u{1F33F}",
    "\"\u2714\uFE0F\""];
  // A presentation selector after a visible base is text (see the contexts above); leading, it stays hidden.
  const unsafeValues = hiddenProbes.flatMap(c => /[\uFE0E\uFE0F]/u.test(c) ? [`${c}red`, `" ${c}"`] : [`#fff${c}`, `${c}red`, `"a${c}b"`]);
  const contexts = [
    ["あ\u200Dあ", true], ["\u2040\u200D\u2040", true], ["a\u200Db", true], ["👨\u200Da", true],
    ["👨\u200D\u200D👩", true], ["\u200D👩", true], ["👨\u200D", true], ["❤\u200D\uFE0F🔥", true],
    ["👨‍👩‍👧‍👦", false], ["👩‍💻", false], ["❤\u200D🔥", false], ["🇺\u200D🇸", false], ["🏻\u200D\u20E3", false],
    // Presentation selectors after a visible base; a stray, doubled or leading one stays hidden.
    ["❤\uFE0F\u200D🔥", false], ["\u26A0\uFE0F", false], ["\u2714\uFE0F", false], ["1\uFE0F\u20E3", false], ["\u2603\uFE0E", false],
    ["\uFE0F", true], [" \uFE0F", true], ["\u26A0\uFE0F\uFE0F", true], ["\u200B\uFE0F", true], ["a\uFE0F\u200D👩", true],
    // Joiners between letters of a joining script (Persian ZWNJ, Devanagari half forms); not Latin, CJK or mixed.
    ["\u0645\u06CC\u200C\u062E\u0648\u0627\u0647\u0645", false], ["\u0915\u094D\u200D\u0937", false], ["\u0915\u094D\u200C\u0937", false],
    ["\u0628\u200D\u0628", false], ["a\u200Cb", true], ["\u0628\u200Cb", true], ["\u0628\u200C \u0628", true], ["\u0628\u200C\u061C\u0628", true],
    ["👨\u200C👩", true], ["\u0628\u200E\u0628", true], ["\u0628\u202E\u0628", true],
    // A soft hyphen inside a word of free text only.
    ["co\u00ADoperate", [true, false]], ["\u00AD", true], ["co\u00AD", true], ["a \u00ADb", true],
  ];
  const expectedIn = (expected, allowNewlines) => Array.isArray(expected) ? expected[Number(allowNewlines)] : expected;
  // A hidden neighbor would be masked by the standalone filtering in the context probes below.
  {
    const path = '../src/design-studio-types.ts';
    const source = await readFile(new URL(path, import.meta.url), 'utf8');
    assert.ok(source.includes("import HIDDEN_TEXT_TABLES from '../shared/design-hidden-text.json' with { type: 'json' };"), `${path}: must read the shared hidden-text tables`);
    assert.match(source, /const JOINER_SCRIPTS[^=]*= HIDDEN_TEXT_TABLES\.joinerScripts\b/, `${path}: joining scripts come from the shared file`);
    assert.match(source, /const EMOJI_JOIN_NEIGHBORS[^=]*= HIDDEN_TEXT_TABLES\.emojiJoinNeighbors\b/, `${path}: emoji neighbors come from the shared file`);
  }
  // Import the real Studio modules in Node; do not extract or transpile a copied function.
  const run = spawnSync(process.execPath, ["--experimental-strip-types", "--no-warnings", "--input-type=module", "-e", `
    import { hasHiddenText } from './src/design-studio-types.ts';
    import { DEFAULT_TOKENS, compileTokensCss, safeCssValue } from './src/design-tokens.ts';
    const runs = (predicate) => {
      const out = []; let start = -1;
      for (let cp = 0; cp <= 0x110000; cp++) {
        const hit = cp <= 0x10ffff && !(cp >= 0xd800 && cp <= 0xdfff) && predicate(String.fromCodePoint(cp));
        if (hit && start < 0) start = cp; else if (!hit && start >= 0) { out.push([start, cp - 1]); start = -1; }
      }
      return out;
    };
    const compiles = (value) => { try { compileTokensCss({ ...DEFAULT_TOKENS, extra: { probe: value } }); return true; } catch { return false; } };
    const { values, contexts } = JSON.parse(process.argv[1]);
    console.log(JSON.stringify({
      line: runs(c => hasHiddenText(c)), multiline: runs(c => hasHiddenText(c, true)),
      left: runs(c => !hasHiddenText(c + '\\u200D👩')),
      right: runs(c => !hasHiddenText('👩\\u200D' + c)),
      embedded: hasHiddenText('a\\u200Bb') && hasHiddenText('a\\nb') && !hasHiddenText('a\\nb', true),
      contexts: [false, true].map(mode => contexts.map(value => hasHiddenText(value, mode))),
      values: values.map(value => ({ safe: safeCssValue(value), compiles: compiles(value) })),
    }));
  `, JSON.stringify({ values: [...safeValues, ...unsafeValues], contexts: contexts.map(([value]) => value) })], { encoding: "utf8", timeout: 30000, maxBuffer: 4 * 1024 * 1024 });
  assert.equal(run.status, 0, run.stderr);
  const studio = JSON.parse(run.stdout);
  assert.ok(studio.embedded, "Studio hasHiddenText must find a hidden character inside a longer string");
  // The Rust predicate above uses the same table for either side. Check that standalone filtering cannot mask it.
  for (const [first, last] of rust.ranges) {
    for (let cp = first; cp <= last; cp++) assert.equal(rust.scalar(cp, false), false, `hidden emoji neighbor ${hex(cp)}`);
  }
  for (const [side, context] of [['left', c => `${c}\u200D👩`], ['right', c => `👩\u200D${c}`]]) {
    const benchRuns = codePointRuns(cp => !benchHidden(context(String.fromCodePoint(cp))));
    assert.deepEqual(studio[side], rust.ranges, `Studio ZWJ ${side} neighbors differ from Rust`);
    assert.deepEqual(benchRuns, rust.ranges, `benchmark ZWJ ${side} neighbors differ from Rust`);
  }

  for (const allowNewlines of [false, true]) {
    const mode = allowNewlines ? "allowNewlines = true" : "allowNewlines = false";
    const rustRuns = codePointRuns(cp => rust.scalar(cp, allowNewlines));
    const benchRuns = codePointRuns(cp => benchHidden(String.fromCodePoint(cp), allowNewlines));
    const studioRuns = allowNewlines ? studio.multiline : studio.line;
    assert.deepEqual(studioRuns, rustRuns, `Studio hasHiddenText and Rust disallowed_invisible differ (${mode})`);
    assert.deepEqual(benchRuns, rustRuns, `benchmark hasHiddenText and Rust disallowed_invisible differ (${mode})`);
    const hidden = (cp) => inRuns(rustRuns, cp);

    // C0 and C1 controls: all refused, except tab, line feed and carriage return in multiline text.
    for (let cp = 0; cp <= 0x9f; cp = cp === 0x1f ? 0x7f : cp + 1) {
      const lineControl = cp === 0x09 || cp === 0x0a || cp === 0x0d;
      assert.equal(hidden(cp), !(allowNewlines && lineControl), `${hex(cp)} (${mode})`);
    }
    // Every standalone format or default-ignorable character this engine knows.
    for (let cp = 0; cp <= 0x10ffff; cp++) {
      if (cp >= 0xd800 && cp <= 0xdfff) continue;
      if (/\p{Cf}/u.test(String.fromCodePoint(cp))) assert.equal(hidden(cp), true, `Cf ${hex(cp)} (${mode})`);
      if (/\p{Default_Ignorable_Code_Point}/u.test(String.fromCodePoint(cp)))
        assert.equal(hidden(cp), true, `Default_Ignorable_Code_Point ${hex(cp)} (${mode})`);
    }
    for (const cp of [0xad, 0x61c, 0x17b4, 0x17b5, 0x180e, 0x200b, 0x200c, 0x200e, 0x200f, 0x202a, 0x202b, 0x202c, 0x202d, 0x202e,
      0x2060, 0x2061, 0x2064, 0x2065, 0x2066, 0x2067, 0x2068, 0x2069, 0x206a, 0x206f, 0xfeff, 0xfff0, 0xfff8, 0xfff9, 0xfffa, 0xfffb,
      0xe0080, 0xe01f0, 0xe0fff])
      assert.ok(hidden(cp), `${hex(cp)} must be refused (${mode})`);
    assert.equal(hidden(0x200d), true, `standalone ZWJ must be refused (${mode})`);
    // Blank letters and separators: refused by all three implementations, in single-line and multiline text alike.
    const studioHidden = (cp) => inRuns(studioRuns, cp);
    for (const cp of [0x2028, 0x2029, 0x034f, 0x115f, 0x1160, 0x180b, 0x180c, 0x180d, 0x180f, 0x2800, 0x3164, 0xffa0]) {
      assert.equal(rust.scalar(cp, allowNewlines), true, `Rust must refuse ${hex(cp)} (${mode})`);
      assert.equal(studioHidden(cp), true, `Studio must refuse ${hex(cp)} (${mode})`);
      assert.equal(benchHidden(String.fromCodePoint(cp), allowNewlines), true, `benchmark must refuse ${hex(cp)} (${mode})`);
      assert.equal(benchHidden(`a${String.fromCodePoint(cp)}b`, allowNewlines), true, `benchmark must refuse embedded ${hex(cp)} (${mode})`);
    }
    for (const [index, [value, expectedBoth]] of contexts.entries()) {
      const expected = expectedIn(expectedBoth, allowNewlines);
      assert.equal(rust.text(value, allowNewlines), expected, `Rust ${JSON.stringify(value)} (${mode})`);
      assert.equal(studio.contexts[Number(allowNewlines)][index], expected, `Studio ${JSON.stringify(value)} (${mode})`);
      assert.equal(benchHidden(value, allowNewlines), expected, `benchmark ${JSON.stringify(value)} (${mode})`);
    }
    // Variation selectors, tags and the reserved code points in their supplementary range.
    for (const [first, last] of [[0xfe00, 0xfe0f], [0xe0000, 0xe0fff]])
      for (let cp = first; cp <= last; cp++) assert.ok(hidden(cp), `${hex(cp)} must be refused (${mode})`);
    // Ordinary text passes.
    for (const c of ["a", "Z", "0", " ", "~", "#", " ", "é", "ß", "Ж", "א", "ا", "中",
      "日", "가", "あ", "\u{1F33F}", "\u{1F469}", "\u{1F4BB}", "❤", "︐", "\u{DFFFF}", "\u{E1000}", "�"])
      assert.equal(hidden(c.codePointAt(0)), false, `${hex(c.codePointAt(0))} must pass (${mode})`);
  }
  assert.equal(benchHidden("\u{1F469}‍\u{1F4BB} a\nb\tc\r", true), false);
  assert.equal(benchHidden("a\nb"), true);
  assert.equal(benchHidden("a\u{E0041}b", true), true);

  // Token values: native safe_css_value, Studio safeCssValue and the benchmark refuse every hidden character.
  const system = await readFile(new URL("../src-tauri/src/design/system.rs", import.meta.url), "utf8");
  const nativeSafe = system.match(/pub\(super\) fn safe_css_value\(value: &str\) -> bool \{[^]*?\n\}/);
  assert.ok(nativeSafe, "Rust safe_css_value must be parsed");
  assert.match(nativeSafe[0], /&& !has_disallowed_invisible\(value, false\)/, "Rust token values must use the hidden-text filter");
  assert.match(system, /\|\| has_disallowed_invisible\(&tokens\.name, false\)/, "Rust token set names must use the hidden-text filter");
  assert.match(system, /let valid = !has_disallowed_invisible\(key, false\)/, "Rust token names must use the hidden-text filter");
  const values = [...safeValues, ...unsafeValues];
  for (const [index, value] of values.entries()) {
    const expected = index < safeValues.length;
    const label = JSON.stringify(value);
    assert.equal(studio.values[index].safe, expected, `Studio safeCssValue(${label})`);
    assert.equal(studio.values[index].compiles, expected, `Studio compileTokensCss with value ${label}`);
    assert.equal(benchSafe(value), expected, `benchmark safeCssValue(${label})`);
    const tokens = { ...structuredClone(DEFAULT_BENCH_TOKENS), extra: { probe: value } };
    if (expected) assert.match(compileTokensCss(tokens), /--probe: /, label);
    else assert.throws(() => compileTokensCss(tokens), /Unsafe CSS value/, label);
    for (const path of [["colors", "dark", "bg"], ["fonts", "body"], ["shadow", "card"]]) {
      const changed = structuredClone(DEFAULT_BENCH_TOKENS);
      changed[path[0]][path[1]] = path.length === 3 ? { ...changed[path[0]][path[1]], [path[2]]: value } : value;
      if (!expected) assert.throws(() => compileTokensCss(changed), /Unsafe CSS value/, `${path.join(".")} ${label}`);
    }
  }
});

test("clarification reads accept bounded JSON and refuse linked, oversized or non-regular files", async (t) => {
  const valid = JSON.stringify({ questions: [{ key: 'audience', question: 'Who is this for?' }] });
  for (const attack of ['valid', 'missing', 'symlink', 'dangling-symlink', 'hardlink', 'size', 'fifo']) {
    await t.test(attack, async () => {
      const dir = await mkdtemp(join(tmpdir(), "design-bench-clarification-"));
      try {
        const file = join(dir, 'clarification.json'), outside = join(dir, 'source.json');
        await writeFile(outside, valid);
        if (attack === 'valid') await writeFile(file, valid);
        else if (attack === 'symlink') await symlink(outside, file);
        else if (attack === 'dangling-symlink') await symlink(join(dir, 'missing.json'), file);
        else if (attack === 'hardlink') await link(outside, file);
        else if (attack === 'size') await writeFile(file, valid + ' '.repeat(256 * 1024 + 1));
        else if (attack === 'fifo') {
          if (process.platform === 'win32') return;
          assert.equal(spawnSync('mkfifo', [file]).status, 0);
        }
        if (['valid', 'missing'].includes(attack)) assert.deepEqual(await readClarification(dir, valid), JSON.parse(valid));
        else {
          // A subprocess deadline also proves a FIFO cannot hang the reader.
          const run = spawnSync(process.execPath, ['--input-type=module', '-e', `
            import { readClarification } from './benchmarks/design-bench/providers.mjs';
            try { await readClarification(process.argv[1], process.argv[2]); process.exitCode = 1; }
            catch (error) { console.log(error.message); }
          `, dir, valid], { encoding: 'utf8', timeout: 3000 });
          assert.equal(run.status, 0, `${attack}: ${run.stderr}`);
          assert.match(run.stdout, /link|ELOOP|limit|regular/i);
        }
      } finally { await rm(dir, { recursive: true, force: true }); }
    });
  }
});

test("clarification rejects oversized or invalid question lists", async t => {
  const dir = await mkdtemp(join(tmpdir(), "design-bench-clarification-invalid-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const valid = { key: "audience", question: "Who is this for?" };
  const file = join(dir, "clarification.json");
  const validQuestions = ["audience", "platform", "visual", "workflow"].map(key => ({ ...valid, key }));
  await writeFile(file, JSON.stringify({ questions: validQuestions }));
  assert.deepEqual((await readClarification(dir)).questions, validQuestions);
  for (const questions of [
    [...validQuestions, valid],
    [null],
    [{ ...valid, key: "toString" }],
    [{ ...valid, key: "audience!" }],
    [{ ...valid, key: "aud\u202eience" }],
    [{ ...valid, key: "a".repeat(65) }],
    [{ ...valid, key: { topic: "audience" } }],
    [{ ...valid, question: { text: valid.question } }],
    [{ ...valid, question: "q".repeat(501) }],
  ]) {
    await writeFile(file, JSON.stringify({ questions }));
    await assert.rejects(readClarification(dir), /clarification/i);
  }
});

test("clarification projects only sanitized question fields from files and stdout into prompts", async t => {
  const dir = await mkdtemp(join(tmpdir(), "design-bench-clarification-projection-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const file = join(dir, "clarification.json");
  const hidden = "\u202e\u2066\u{e0061}\u200b\u000b\u007f";
  const input = JSON.stringify({
    questions: [{ key: "audience", question: `Who${hidden} is this for?`,
      extra: { nested: "provider extra" }, answer: { forged: "provider answer" } }],
    answers: [{ answer: "provider answer" }],
  });
  const expected = { questions: [{ key: "audience", question: `Who${hidden} is this for?` }] };
  assert.deepEqual(await readClarification(dir, `\`\`\`json\n${input}\n\`\`\``), expected);
  await writeFile(file, input);
  const clarification = await readClarification(dir);
  assert.deepEqual(clarification, expected);
  const task = tasks.find(t => t.id === "underspecified-brief");
  clarification.answers = [{ ...clarification.questions[0], answer: `For adults${hidden}.` }];
  for (const prompt of [
    generationPrompt(task, "after", clarification),
    buildRefinementPrompt({ task, audit: {}, images: [], clarification }),
  ]) {
    assert.match(prompt, /Who is this for\?/);
    assert.match(prompt, /For adults\./);
    assert.doesNotMatch(prompt, /provider extra|provider answer|\\u000b/i);
    for (const scalar of hidden) assert.ok(!prompt.includes(scalar));
  }
});

test("provider cleanup kills background descendants on normal exit, held pipes and timeout", { timeout: 60000, skip: process.platform === 'win32' }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'design-bench-descendants-'));
  const previous = process.env.PANDACODE_BENCH_CODEX;
  const helpers = [];
  try {
    const helper = join(dir, 'helper.mjs'), cli = join(dir, 'cli.mjs');
    await writeFile(helper, `import { appendFileSync, writeFileSync, readFileSync } from 'node:fs';
process.on('SIGTERM', () => { process.kill(Number(readFileSync('leader.pid')), 0); appendFileSync('signals', 'T'); });
writeFileSync('helper.pid', String(process.pid));
process.send('ready');
setInterval(() => {}, 1000);`);
    await writeFile(cli, `#!/usr/bin/env node
import { spawn } from 'node:child_process';
const { writeFileSync } = await import('node:fs');
const { execFileSync } = await import('node:child_process');
const leader = Number(execFileSync('ps', ['-o', 'pgid=', '-p', String(process.pid)]).toString());
if (leader !== process.ppid) throw new Error('Supervisor must be group leader');
writeFileSync('leader.pid', String(leader));
const mode = process.argv.includes('--version') ? 'version' : (await import('node:fs')).readFileSync('mode', 'utf8');
const helper = spawn(process.execPath, [${JSON.stringify(helper)}], { stdio: ['ignore', mode === 'pipes' ? 'inherit' : 'ignore', mode === 'pipes' ? 'inherit' : 'ignore', 'ipc'] });
helper.on('message', () => { if (mode === 'timeout') setInterval(() => {}, 1000); else { console.log('stub 1'); process.exit(0); } });`);
    await chmod(cli, 0o755);
    process.env.PANDACODE_BENCH_CODEX = cli;
    for (const mode of ['normal', 'pipes', 'timeout', 'version']) {
      await writeFile(join(dir, 'signals'), '');
      await writeFile(join(dir, 'mode'), mode);
      const started = performance.now();
      if (mode === 'version') {
        // Version queries also execute an installed CLI and must clean its group.
        const versionCli = join(dir, 'version-cli.mjs');
        await writeFile(versionCli, `#!/usr/bin/env node
process.chdir(${JSON.stringify(dir)}); await import(${JSON.stringify(pathToFileURL(cli).href)});`);
        await chmod(versionCli, 0o755);
        process.env.PANDACODE_BENCH_CODEX = versionCli;
        assert.equal((await providerVersion('codex')).providerVersion, 'stub 1');
      } else {
        const processLogs = await mkdtemp(join(tmpdir(), 'bench-process-logs-'));
        const invocation = invokeProvider({ provider: 'codex', allowUnsandboxed: true, cwd: dir, logDir: processLogs, phase: mode, prompt: 'local regression', timeoutMs: mode === 'timeout' ? 5000 : 15000 });
        if (mode === 'timeout') await assert.rejects(invocation, /timed out/);
        else await invocation;
        await rm(processLogs, { recursive: true, force: true });
      }
      const pid = Number(await readFile(join(dir, 'helper.pid'), 'utf8'));
      helpers.push(pid);
      assert.equal(await readFile(join(dir, 'signals'), 'utf8'), 'T');
      // Allow the OS to reap the killed orphan without imposing a fixed sleep.
      let alive = true;
      for (let attempt = 0; attempt < 100; attempt++) {
        try { process.kill(pid, 0); } catch (error) { assert.equal(error.code, 'ESRCH'); alive = false; break; }
        await new Promise(resolve => setTimeout(resolve, 10));
      }
      assert.equal(alive, false, `${mode}: helper ${pid} survived provider cleanup`);
      if (mode === 'pipes') assert.ok(performance.now() - started < 15000, "held pipes delayed cleanup until the invocation deadline");
    }
  } finally {
    try { helpers.push(Number(await readFile(join(dir, 'helper.pid'), 'utf8'))); } catch {}
    for (const pid of helpers) { try { process.kill(pid, 'SIGKILL'); } catch {} }
    if (previous === undefined) delete process.env.PANDACODE_BENCH_CODEX;
    else process.env.PANDACODE_BENCH_CODEX = previous;
    await rm(dir, { recursive: true, force: true });
  }
});

test("v2 compiler follows Studio kebab-case and repo alias contract", () => {
  const css = compileTokensCss({ name: "Test", version: 1, fonts: { display: "serif", body: "system-ui", mono: "monospace" }, colors: { light: { textMuted: "#555" }, dark: { textMuted: "#aaa" } }, typeScale: { sectionTitle: "24px", URLValue: "20px", BG: "16px", "space.step": "12px" }, space: { 4: "16px" }, radius: {}, shadow: {}, extra: { "--ds-card": "var(--bg)", bg: "#fff" } });
  assert.match(css, /--color-text-muted: #555/);
  assert.match(css, /--text-section-title: 24px/);
  assert.match(css, /--text-url-value: 20px/);
  assert.match(css, /--text-bg: 16px/);
  assert.match(css, /--text-space-step: 12px/);
  assert.match(css, /^  ----ds-card:/m);
  assert.match(css, /--ds-card: var\(--bg\)/);
  assert.match(css, /--space-4: 16px/);
  const categories = { typeScale: {}, space: {}, radius: {}, shadow: {} };
  assert.throws(() => compileTokensCss({ ...categories, name: "Test", version: 1, fonts: { display: "serif", body: "sans-serif", mono: "monospace" }, colors: { light: { textMuted: "#555", "text-muted": "#444" }, dark: {} } }), /unique CSS identifiers/);
  assert.throws(() => compileTokensCss({ ...categories, name: "Test", version: 1, fonts: { display: "serif", body: "sans-serif", mono: "monospace" }, colors: { light: { bad: "red; }" }, dark: {} } }), /value/i);
  const task = tasks.find(t => t.id === "repo-matched-panel");
  const prompt = generationPrompt(task, "after");
  assert.match(prompt, /<meta name="artboard-width" content="1280">/);
  assert.match(prompt, /extra/);
  assert.match(prompt, /never render literal attribute text/i);
});

test("v2 compiler rejects missing or malformed required token categories", async () => {
  const valid = JSON.parse((await mockFiles(tasks[0], "after", "generate"))["tokens.json"]);
  for (const path of ["typeScale", "space", "radius", "shadow", "fonts", "colors", "colors.light", "colors.dark"]) {
    for (const value of [undefined, null, [], "invalid"]) {
      const tokens = structuredClone(valid);
      const keys = path.split(".");
      const parent = keys.length === 2 ? tokens[keys[0]] : tokens;
      if (value === undefined) delete parent[keys.at(-1)];
      else parent[keys.at(-1)] = value;
      assert.throws(() => compileTokensCss(tokens), /token categories must be objects|fonts/i, `${path}: ${JSON.stringify(value)}`);
    }
  }
  delete valid.extra;
  assert.equal(typeof compileTokensCss(valid), "string", "extra remains optional");
});

test("runner refuses linked tokens.css before compilation can modify an outside file", { timeout: 120000, skip: browserSkip }, async () => {
  const dir = await mkdtemp(join(tmpdir(), "design-bench-linked-css-"));
  try {
    const outside = join(dir, "outside.css");
    const sentinel = "outside file must remain unchanged\n";
    await writeFile(outside, sentinel);
    const fake = join(dir, "fake-cli.mjs");
    const tokens = JSON.parse((await mockFiles(tasks[0], "after", "generate"))["tokens.json"]);
    await writeFile(fake, `#!/usr/bin/env node
import { writeFile, symlink } from 'node:fs/promises';
import { join } from 'node:path';
if(process.argv.includes('--version')){console.log('linked-css-stub 1');process.exit(0);}
for await(const chunk of process.stdin){}
const design=join(process.cwd(),'.pandacode/design');
await writeFile(join(design,'tokens.json'),JSON.stringify(${JSON.stringify(tokens)}));
await symlink(${JSON.stringify(outside)},join(design,'tokens.css'));
`);
    await chmod(fake, 0o755);
    const result = spawnSync(process.execPath, ["benchmarks/design-bench/run.mjs", "--arm", "after", "--provider", "codex", "--allow-unsandboxed-provider", "--tasks", "repo-matched-panel", "--out", join(dir, "result")], { encoding: "utf8", timeout: 100000, env: { ...process.env, PANDACODE_BENCH_CODEX: fake } });
    assert.notEqual(result.status, 0, result.stdout);
    assert.match(result.stderr, /link/i);
    assert.equal(await readFile(outside, "utf8"), sentinel);
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test("workspace compilation checks ancestors and the full design tree before token reads or writes", async (t) => {
  for (const attack of ["css-symlink", "css-dangling-symlink", "css-hardlink", "json-symlink", "json-hardlink", "parent-symlink", "design-symlink", "nested-symlink", "nested-hardlink"]) {
    await t.test(attack, async () => {
      const dir = await mkdtemp(join(tmpdir(), "design-bench-links-"));
      try {
        const workspace = join(dir, "workspace"), design = join(workspace, ".pandacode/design");
        const outside = join(dir, "outside.txt"), sentinel = "untouched\n";
        await mkdir(design, { recursive: true });
        await writeFile(outside, sentinel);
        // Invalid JSON proves link rejection precedes the token read/parse.
        await writeFile(join(design, "tokens.json"), "invalid JSON");
        if (attack === "parent-symlink" || attack === "design-symlink") {
          const target = attack === "parent-symlink" ? join(workspace, ".pandacode") : design;
          const external = join(dir, "external-directory");
          await mkdir(external);
          await rm(target, { recursive: true });
          await symlink(external, target, "dir");
        } else {
          let target = join(design, attack.startsWith("json-") ? "tokens.json" : "tokens.css");
          if (attack.startsWith("nested-")) {
            await mkdir(join(design, "nested"));
            target = join(design, "nested", "artifact.html");
          }
          await rm(target, { force: true });
          if (attack.endsWith("hardlink")) await link(outside, target);
          else await symlink(attack === "css-dangling-symlink" ? join(dir, "missing.css") : outside, target);
        }
        await assert.rejects(compileWorkspaceTokens(workspace), /link/i);
        assert.equal(await readFile(outside, "utf8"), sentinel);
        assert.equal(existsSync(join(dir, "missing.css")), false);
      } finally { await rm(dir, { recursive: true, force: true }); }
    });
  }
});

// Observe descriptor reads without replacing the real filesystem operations.
async function observeDescriptorReads(t, path, staleSize = false) {
  await utimes(path, 1, 1); // Restore this exact mtime after the same-length rewrite.
  const probe = await open(path, "r");
  const prototype = Object.getPrototypeOf(probe);
  await probe.close();
  const reads = { bytes: 0, handles: new Set(), calls: 0 };
  for (const method of ["read", "readFile"]) {
    const original = prototype[method];
    t.mock.method(prototype, method, async function (...args) {
      reads.calls++;
      reads.handles.add(this);
      const result = await original.apply(this, args);
      reads.bytes += method === "read" ? result.bytesRead : Buffer.byteLength(result);
      return result;
    });
  }
  if (staleSize) {
    const original = prototype.stat;
    t.mock.method(prototype, "stat", async function (...args) {
      const stat = await original.apply(this, args);
      stat.size = 0; // Model a file that grows after the descriptor's size check.
      return stat;
    });
  }
  return reads;
}

test("workspace compilation rejects oversized tokens.json before reading or parsing", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "design-bench-token-limit-"));
  try {
    const design = join(dir, ".pandacode/design"), path = join(design, "tokens.json");
    await mkdir(design, { recursive: true });
    await writeFile(path, "invalid JSON");
    await truncate(path, 256 * 1024 + 1);
    const reads = process.platform === "win32" ? await observeDescriptorReads(t, path) : null;
    await assert.rejects(compileWorkspaceTokens(dir), /tokens\.json.*(large|limit)/i);
    if (reads) assert.equal(reads.calls, 0, "size check must precede every descriptor read");
    assert.equal(existsSync(join(design, "tokens.css")), false);
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test("inventory rejects oversized artifacts before reading", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "design-bench-artifact-limit-"));
  try {
    const path = join(dir, "oversized.html");
    await writeFile(path, "");
    await truncate(path, 2 * 1024 * 1024 + 1);
    const reads = process.platform === "win32" ? await observeDescriptorReads(t, path) : null;
    await assert.rejects(benchmarkRunner.inventory(dir), /artifact.*(large|limit)/i);
    if (reads) assert.equal(reads.calls, 0);
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test("inventory rejects aggregate artifacts before reading beyond its total budget", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "design-bench-total-limit-"));
  try {
    for (let i = 0; i < 9; i++) {
      const path = join(dir, `${i}.html`);
      await writeFile(path, "");
      await truncate(path, i === 8 ? 1 : 2 * 1024 * 1024);
    }
    const reads = process.platform === "win32" ? await observeDescriptorReads(t, join(dir, "0.html")) : null;
    await assert.rejects(benchmarkRunner.inventory(dir), /total.*artifact.*limit/i);
    if (reads) {
      assert.ok(reads.bytes <= 16 * 1024 * 1024);
      assert.ok(reads.handles.size < 9, "over-budget file must be rejected before reading");
    }
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test("rootless descriptor reads reject growth after the size check", async (t) => {
  const { readBoundedFile } = await import("../benchmarks/design-bench/fs-safe.mjs");
  const dir = await mkdtemp(join(tmpdir(), "design-bench-growth-"));
  try {
    const limit = 256 * 1024;
    const path = join(dir, "artifact");
    await writeFile(path, "");
    await truncate(path, limit + 2);
    const reads = await observeDescriptorReads(t, path, true);
    await assert.rejects(readBoundedFile(path, limit), /limit/i);
    assert.equal(reads.bytes, limit + 1, "the extra byte detects growth");
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test("descriptor read rejects an in-place modification before decoding bytes", async t => {
  const { readBoundedFile } = await import("../benchmarks/design-bench/fs-safe.mjs");
  const root = await mkdtemp(join(tmpdir(), "bench-changed-read-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const path = join(root, "artifact");
  await writeFile(path, Buffer.from([255]));
  if (process.platform === "win32") {
    const writer = await open(path, "r+");
    try {
      await assert.rejects(readBoundedFile(path, 8, "utf8", root), error =>
        !error.message.includes("not valid UTF-8") && /sharing|another process/i.test(error.message));
    } finally { await writer.close(); }
    return;
  }
  const probe = await open(path, "r");
  const prototype = Object.getPrototypeOf(probe);
  await probe.close();
  const read = prototype.read;
  let changed = false;
  t.mock.method(prototype, "read", async function (...args) {
    const result = await read.apply(this, args);
    if (!changed) {
      changed = true;
      await writeFile(path, "x");
      await utimes(path, 1, 1);
    }
    return result;
  });
  await assert.rejects(readBoundedFile(path, 8, "utf8"), /changed during read/);
});

test("v2 artifact validation rejects directories posing as required files", async t => {
  const root = await mkdtemp(join(tmpdir(), "bench-artifact-type-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const files = await mockFiles(tasks[0], "after", "generate");
  for (const [name, data] of Object.entries(files)) await writeFile(join(root, name), data);
  await writeFile(join(root, "tokens.css"), "");
  await writeFile(join(root, "system.md"), Buffer.alloc(262145, 97));
  await assert.rejects(benchmarkRunner.validateArtifacts(root, tasks[0], "after"), /Invalid or oversized artifact system\.md/);
  await writeFile(join(root, "system.md"), files["system.md"]);
  for (const name of ["foundations.html", "system.md"]) {
    const path = join(root, name);
    await rm(path);
    await mkdir(path);
    await assert.rejects(benchmarkRunner.validateArtifacts(root, tasks[0], "after"), new RegExp("Invalid or oversized artifact " + name));
    await rm(path, { recursive: true });
    await writeFile(path, files[name]);
  }
});

test("runner accepts HTML through the 512 KiB desktop limit", async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-html-limit-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const task = { artboards: ["screen.html"] };
  const path = join(dir, task.artboards[0]);
  await writeFile(path, Buffer.alloc(512 * 1024));
  await benchmarkRunner.validateArtifacts(dir, task, "before");
  await truncate(path, 512 * 1024 + 1);
  await assert.rejects(benchmarkRunner.validateArtifacts(dir, task, "before"), /oversized artifact/);
});

test("workspace compilation atomically replaces tokens.css with exact compiler output", async () => {
  const dir = await mkdtemp(join(tmpdir(), "design-bench-atomic-css-"));
  try {
    const design = join(dir, ".pandacode/design");
    await mkdir(design, { recursive: true });
    const tokens = JSON.parse((await mockFiles(tasks[0], "after", "generate"))["tokens.json"]);
    tokens.extra = {};
    tokens.fonts.caption = "Georgia";
    tokens.colors.experimental = "unused";
    const expectedCss = compileTokensCss(tokens);
    assert.equal(compileTokensCss({ ...tokens, colors: { ...tokens.colors, experimental: "x".repeat(262145) } }), expectedCss);
    assert.match(expectedCss, /--font-caption: Georgia;/);
    await writeFile(join(design, "tokens.json"), JSON.stringify(tokens));
    const css = join(design, "tokens.css");
    await writeFile(css, "previous CSS");
    const previous = await lstat(css);
    await compileWorkspaceTokens(dir);
    const persisted = JSON.parse(await readFile(join(design, "tokens.json"), "utf8"));
    assert.equal(Object.hasOwn(persisted, "extra"), false);
    assert.deepEqual(Object.keys(persisted.colors), ["light", "dark"]);
    assert.equal(persisted.fonts.caption, "Georgia");
    assert.equal(await readFile(css, "utf8"), compileTokensCss(tokens));
    assert.notEqual((await lstat(css)).ino, previous.ino, "replacement must use a fresh inode");
    assert.deepEqual((await readdir(design)).sort(), ["tokens.css", "tokens.json"]);
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test("decodeUtf8 rejects malformed bytes instead of substituting replacement characters", async () => {
  const { decodeUtf8, readBoundedFile } = await import("../benchmarks/design-bench/fs-safe.mjs");
  assert.equal(decodeUtf8(Buffer.from("café ✓", "utf8")), "café ✓");
  assert.throws(() => decodeUtf8(Buffer.from([0x7b, 0xff, 0x7d]), "tokens.json"), /tokens\.json is not valid UTF-8/);
  assert.throws(() => decodeUtf8(Buffer.from([0xe2, 0x82]), "artifact"), /not valid UTF-8/);
  const dir = await mkdtemp(join(tmpdir(), "design-bench-utf8-"));
  try {
    const path = join(dir, "bad.txt");
    await writeFile(path, Buffer.from([0x61, 0xc3, 0x28]));
    await assert.rejects(readBoundedFile(path, 1024, "utf8"), /not valid UTF-8/);
    await assert.rejects(readBoundedFile(path, 1024, "utf8", dir), /not valid UTF-8/);
    assert.deepEqual(await readBoundedFile(path, 1024), Buffer.from([0x61, 0xc3, 0x28]), "raw byte reads are unchanged");
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test("workspace compilation rejects malformed UTF-8 tokens.json without writing tokens.css", async () => {
  const dir = await mkdtemp(join(tmpdir(), "design-bench-utf8-tokens-"));
  try {
    const design = join(dir, ".pandacode/design");
    await mkdir(design, { recursive: true });
    const json = JSON.stringify(JSON.parse((await mockFiles(tasks[0], "after", "generate"))["tokens.json"]));
    // Splice an invalid byte inside the name string, which a lossy decode would accept.
    const bytes = Buffer.from(json, "utf8"), at = bytes.indexOf(Buffer.from('"name":"')) + 8;
    await writeFile(join(design, "tokens.json"), Buffer.concat([bytes.subarray(0, at), Buffer.from([0xff]), bytes.subarray(at)]));
    await assert.rejects(compileWorkspaceTokens(dir), /tokens\.json is not valid UTF-8/);
    await writeFile(join(design, "tokens.json"), Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), bytes]));
    await assert.rejects(compileWorkspaceTokens(dir), /JSON/i);
    assert.equal(existsSync(join(design, "tokens.css")), false);
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test("fixture preflight rejects malformed UTF-8 and hashes the original bytes", async () => {
  const { fixtureHash } = benchmarkRunner;
  const { createHash } = await import("node:crypto");
  const bytes = Buffer.from("\ufeff:root{--bg:#fff}", "utf8");
  assert.equal(fixtureHash(bytes, "repo-tokens.css"), createHash("sha256").update(bytes).digest("hex"));
  assert.throws(() => fixtureHash(Buffer.from([0x3a, 0xff]), "repo-tokens.css"), /Fixture repo-tokens\.css is not valid UTF-8/);
});

test("baseline arm rejects every v2 protocol artifact, including foundations.html", async () => {
  const { validateArtifacts, BASELINE_FORBIDDEN_ARTIFACTS } = benchmarkRunner;
  assert.deepEqual([...BASELINE_FORBIDDEN_ARTIFACTS].sort(), ["foundations.html", "system.md", "tokens.css", "tokens.json"]);
  const task = tasks.find((t) => !t.seed);
  for (const name of BASELINE_FORBIDDEN_ARTIFACTS) assert.match(generationPrompt(task, "before"), new RegExp(name.replace(".", "\\.")));
  const dir = await mkdtemp(join(tmpdir(), "design-bench-baseline-"));
  try {
    const files = await mockFiles(task, "before", "generate");
    for (const [name, data] of Object.entries(files)) await writeFile(join(dir, name), data);
    await validateArtifacts(dir, task, "before");
    for (const name of BASELINE_FORBIDDEN_ARTIFACTS) {
      await writeFile(join(dir, name), "x");
      await assert.rejects(validateArtifacts(dir, task, "before"), new RegExp(`Baseline protocol violation: ${name.replace(".", "\\.")}`));
      await rm(join(dir, name));
    }
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test("canonical width overrides missing or wrong metadata without SVG overlap false positives", { timeout: 120000, skip: browserSkip }, async () => {
  const dir = await mkdtemp(join(tmpdir(), "design-bench-width-"));
  const browser = await launchBrowser();
  try {
    for (const meta of ["", '<meta name="artboard-width" content="1280">', '<meta name="artboard-width" content="390">']) {
      await writeFile(join(dir, "test.html"), `${meta}<style>body{margin:0;color:black;background:white;font:16px/1.5 system-ui}</style><h1>Width parity</h1><svg width="200" height="100"><rect width="180" height="90"/><rect width="150" height="70"/></svg>`);
      const result = await auditDirectory({ dir, out: join(dir, "render"), browser, task: { width: 390, themes: ["light"], artboards: ["test.html"] } });
      const board = result.artboards[0];
      assert.equal(board.width, 390);
      assert.equal(decodePng(await readFile(join(dir, "render/test-light.png"))).width, 780);
      assert.equal(board.layoutIssues.some(i => i.type === "artboard-width-metadata"), !meta.includes('content="390"'));
      assert.equal(board.layoutIssues.some(i => i.type === "sibling-overlap"), false);
    }
  } finally { await browser.close(); await rm(dir, { recursive: true, force: true }); }
});


test("offline report escapes summary strings and confines every screenshot including initial audits", async () => {
  const dir = await mkdtemp(join(tmpdir(), "design-bench-report-"));
  const outside = await mkdtemp(join(tmpdir(), "design-bench-outside-"));
  try {
    const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=", "base64");
    await writeFile(join(dir, "screen.png"), png);
    await writeFile(join(outside, "screen.png"), png);
    const metrics = { tokenAdherence: 0, wcagContrastPassRate: 100, layoutIntegrity: 100, typographyCraft: 100, antiSlopScore: 100, crossScreenConsistency: 100, overallScore: 90 };
    const hostileName = '<img src=x onerror="alert(1)">';
    const board = { name: hostileName, theme: '<script>alert(2)</script>', width: '390;" onmouseover="alert(3)', height: 1, screenshot: "screen.png" };
    const row = (arm) => ({ task: "test", arm, wallClockMs: 1, bytesWritten: 1, totalFileBytes: 1, audit: { metrics, artboards: [board], scoredArtboards: [hostileName] } });
    const summary = (arm) => ({ ...reportProvenance, provider: "mock", model: "![ping](https://evil.example/x.png)\n[link](https://evil.example)", runId: arm, taskDefinitionHash: "same", runs: [row(arm)] });
    const { harnessHashes } = reportProvenance;
    const before = { ...summary("before"), harnessHashes, runtime: { browserVersion: "155" } };
    const after = { ...summary("after"), harnessHashes: Object.fromEntries(Object.entries(harnessHashes).reverse()), runtime: { browserVersion: "155" } };
    const beforePath = join(dir, "before.json"), afterPath = join(dir, "after.json");
    await writeFile(beforePath, JSON.stringify(before));
    await writeFile(afterPath, JSON.stringify(after));
    const report = join(dir, "report");
    await generateReport(beforePath, afterPath, report);
    const markdown = await readFile(join(report, "comparison.md"), "utf8");
    assert.match(markdown, /\\!\\\[ping\\\]\\\(https:\/\/evil\.example\/x\.png\\\) \\\[link/);
    assert.doesNotMatch(markdown, /(?<!\\)\[[^\n]*?(?<!\\)\]\(/);
    for (const [change, error] of [
      [{ providerVersion: "different" }, /Provider versions/],
      [{ protocolHash: "different" }, /Protocol hashes/],
      ...Object.keys(harnessHashes).map(name => [{ harnessHashes: { ...harnessHashes, [name]: "different" } }, /Harness implementations/]),
      [{ harnessHashes: { ...harnessHashes, "fs-safe.mjs": "new" } }, /Harness implementations/],
      [{ runtime: { browserVersion: "156" } }, /Browser versions/],
      [{ browserVersion: "156" }, /Browser versions/],
      [{ runtime: {} }, /Browser version/],
      [{ provider: hostileName }, /Unsafe provider/],
      [{ runId: hostileName }, /Unsafe runId/],
      [{ runs: [{ ...row("after"), task: hostileName }] }, /Unsafe task/],
    ]) {
      await writeFile(afterPath, JSON.stringify({ ...after, ...change }));
      await assert.rejects(generateReport(beforePath, afterPath, report), error);
    }
    await writeFile(afterPath, JSON.stringify(after));
    const html = await readFile(join(report, "gallery.html"), "utf8");
    assert.match(html, /@media \(forced-colors: active\)/);
    assert.match(html, /\.meter-fill \{ background: Highlight; forced-color-adjust: none; \}/);
    assert.match(html, /role="meter"[^>]*aria-label="Shared Craft Score — Variant A"/);
    assert.match(html, /role="meter"[^>]*aria-label="Shared Craft Score — Variant B"/);
    assert.ok(html.includes("&lt;img src=x onerror=&quot;alert(1)&quot;&gt;"));
    assert.ok(html.includes("&lt;script&gt;alert(2)&lt;/script&gt;"));
    assert.doesNotMatch(html, /onmouseover|<img src=x|<script>alert/);
    assert.match(html, /0\.5px viewport \(@2x PNG\).*A 0\.5×1px @2x · B 0\.5×1px @2x/);
    assert.match(await readFile(join(report, "comparison.md"), "utf8"), /Shared Craft Score/);
    for (const artifactRoot of ["/", "../../..", outside, "", null, "subdir"]) {
      before.artifactRoot = artifactRoot;
      await writeFile(beforePath, JSON.stringify(before));
      await assert.rejects(generateReport(beforePath, afterPath, report), /artifact root/i);
    }
    before.artifactRoot = "..";
    await writeFile(beforePath, JSON.stringify(before));
    await assert.rejects(generateReport(beforePath, afterPath, report), /artifact root/i, "parent root requires a standard arm summary layout");
    delete before.artifactRoot;
    await writeFile(beforePath, JSON.stringify(before));
    for (const arm of ["before", "after"]) {
      await mkdir(join(dir, arm));
      await writeFile(join(dir, arm, "summary.json"), JSON.stringify({ ...summary(arm), artifactRoot: ".." }));
    }
    await generateReport(join(dir, "before/summary.json"), join(dir, "after/summary.json"), report);
    await symlink(join(outside, "screen.png"), join(dir, "link.png"));
    for (const path of ["../outside.png", join(outside, "screen.png"), "a/../../outside.png", "link.png", "C:\\external.png"]) {
      before.runs[0].initialAudit = { artboards: [{ screenshot: path }] };
      await writeFile(beforePath, JSON.stringify(before));
      await assert.rejects(generateReport(beforePath, afterPath, report), /screenshot.*path|outside.*artifact/i);
    }
    delete before.runs[0].initialAudit;
    await writeFile(beforePath, JSON.stringify(before));
    const wide = Buffer.from(png); wide.writeUInt32BE(2, 16);
    wide.writeUInt32BE(crc32(wide.subarray(12, 29)), 29);
    await writeFile(join(dir, "wide.png"), wide);
    after.runs[0].audit.artboards = [{ ...board, screenshot: "wide.png" }];
    await writeFile(afterPath, JSON.stringify(after));
    await assert.rejects(generateReport(beforePath, afterPath, report), /Mismatched screenshot pixel widths/);
  } finally { await rm(dir, { recursive: true, force: true }); await rm(outside, { recursive: true, force: true }); }
});


for (const { label, malformed } of [
  { label: "invalid CSS value" },
  { label: "malformed JSON", malformed: "<mark>\u202eRAW_MARKUP</mark>" },
]) test("native token-repair logs one contract correction without extra visual refinement for " + label, { timeout: 240000, skip: browserSkip }, async () => {
  const dir = await mkdtemp(join(tmpdir(), "design-bench-contract-repair-"));
  try {
    const fake = join(dir, "fake-cli.mjs");
    await writeFile(fake, `#!/usr/bin/env node
import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';
if(process.argv.includes('--version')){console.log('contract-stub 1');process.exit(0);}
let prompt='';for await(const chunk of process.stdin)prompt+=chunk;
const design=join(process.cwd(),'.pandacode/design');
const tokensFile=join(design,'tokens.json');
const tokens={name:'Test',version:1,fonts:{display:'serif',body:'system-ui',mono:'monospace'},colors:{light:{bg:'#fff',text:'#111'},dark:{bg:'#111',text:'#fff'}},typeScale:{body:'16px'},space:{},radius:{},shadow:{}};
if(prompt.includes('Studio rejected tokens.json')){
 await writeFile(tokensFile,JSON.stringify(tokens));
 console.log('Corrected token contract');
}else if(prompt.includes('Design Studio self-critique')){
 await writeFile(join(design,'critique.md'),'Reviewed supplied evidence. No changes required.');
}else{
 tokens.extra={darkOverrides:'[data-theme="dark"]{--bg:#111;}'};
 await writeFile(tokensFile,${malformed === undefined ? 'JSON.stringify(tokens)' : JSON.stringify(malformed)});
 await writeFile(join(design,'system.md'),'Use shared colors.');
 const html='<meta name="artboard-width" content="1280"><style>body{margin:0;background:var(--color-bg);color:var(--color-text);font:16px/1.5 system-ui}h1{font-size:32px}</style><h1>Checks</h1><p>All checks completed.</p>';
 for(const name of ['panel.html','foundations.html'])await writeFile(join(design,name),html);
}`);
    await chmod(fake, 0o755);
    const out = join(dir, "result");
    const result = spawnSync(process.execPath, ["benchmarks/design-bench/run.mjs", "--arm", "after", "--provider", "codex", "--allow-unsandboxed-provider", "--model", "local-stub", "--tasks", "repo-matched-panel", "--out", out], { encoding: "utf8", timeout: 210000, env: { ...process.env, PANDACODE_BENCH_CODEX: fake } });
    assert.equal(result.status, 0, result.stderr);
    const summary = JSON.parse(await readFile(join(out, "summary.json"), "utf8"));
    const row = summary.runs[0];
    assert.deepEqual(row.invocations.map(i => i.phase), ["generate", "generate-token-repair", "refine"]);
    assert.equal(row.refinementPasses, 1);
    assert.ok(row.bytesWritten > row.totalFileBytes);
    const repair = await readFile(join(out, "after/repo-matched-panel/protocol/generate-token-repair-prompt.md"), "utf8");
    if (malformed !== undefined) {
      assert.doesNotMatch(repair, /<mark>|RAW_MARKUP|\u202e/);
      assert.match(repair, /^Studio rejected tokens\.json: tokens\.json is not valid JSON\n/);
    }
    const diagnostic = malformed === undefined ? /Unsafe CSS value for token darkOverrides/ : /^tokens\.json is not valid JSON$/;
    assert.match(row.invocations[0].tokenValidationError, diagnostic);
    assert.match(repair, /contract-validation feedback, not the visual refinement/);
    assert.doesNotMatch(await readFile(join(out, "after/repo-matched-panel/workspace/.pandacode/design/tokens.css"), "utf8"), /dark-overrides/);
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test("v2 compiler refuses every non-object optional extra value", async () => {
  const valid = JSON.parse((await mockFiles(tasks[0], "after", "generate"))["tokens.json"]);
  for (const extra of [null, [], false, 0, ""])
    assert.throws(() => compileTokensCss({ ...valid, extra }), { message: "Design tokens and token categories must be objects" }, JSON.stringify(extra));
});

test("token-repair diagnostics omit oversized or unsafe token field identifiers", async () => {
  const { TokenValidationError } = await import("../benchmarks/design-bench/audit.mjs");
  const tokens = JSON.parse((await mockFiles(tasks[0], "after", "generate"))["tokens.json"]);
  for (const field of ["A".repeat(65), "free form"]) {
    assert.throws(() => compileTokensCss({ ...tokens, space: { [field]: "url(asset)" } }),
      { message: "Unsafe CSS value for token" });
  }
  assert.throws(() => compileTokensCss({ ...tokens, space: { md: "url(asset)" } }),
    error => error instanceof TokenValidationError && error.message === "Unsafe CSS value for token md");
  assert.throws(() => compileTokensCss({ ...tokens, space: { "<mark>\u202e": "url(asset)" } }),
    error => error instanceof TokenValidationError && error.message === "Token names must be unique CSS identifiers");
});

test("benchmark compiles, sanitizes and filters hidden text with Studio's own modules, not a copy", async () => {
  const studio = await import("../src/design-tokens.ts");
  const types = await import("../src/design-studio-types.ts");
  const benchmark = await import("../benchmarks/design-bench/audit.mjs");
  for (const name of ["sanitizeUntrustedHtmlString", "buildInertArtboardDocument", "offlineCss", "freezeCssMotion", "previewUrl",
    "previewImageBudget", "artboardViewportStyle", "budgetCssFilters", "budgetFilterParameter", "decodeHtmlEntities", "safeCssValue",
    "FILTER_PRIMITIVES", "FILTER_BLUR_MAX_PX", "MAX_SHADOW_LAYERS"])
    assert.equal(benchmark[name], studio[name], `audit.mjs ${name} must be Studio's export`);
  assert.equal(benchmark.hasHiddenText, types.hasHiddenText);
  const source = await readAuditSources();
  assert.match(source, /from "\.\.\/\.\.\/src\/design-tokens\.ts";/);
  for (const ported of [/function sanitizeUntrustedHtmlString\(/, /function offlineCss\(/, /function previewUrl\(/, /HIDDEN_TEXT_TABLES/, /OFFLINE_POLICY =/])
    assert.doesNotMatch(source, ported, `audit.mjs must not carry its own copy (${ported})`);
  // The repair wrapper only relabels Studio's fixed validation messages; anything else still fails the run.
  assert.equal(benchmark.compileTokensCss(studio.DEFAULT_TOKENS), studio.compileTokensCss(studio.DEFAULT_TOKENS));
  const hostile = Object.defineProperty({ ...studio.DEFAULT_TOKENS }, "name", { enumerable: true, get() { throw new RangeError("harness bug"); } });
  assert.throws(() => benchmark.compileTokensCss(hostile), error => error instanceof RangeError && !(error instanceof benchmark.TokenValidationError));
  assert.throws(() => benchmark.compileTokensCss(undefined), { message: "Design tokens and token categories must be objects" });
  // Prompt hygiene stays stricter than Studio's display rule: no default-ignorable joiner survives, even in emoji.
  assert.equal(benchmark.stripHiddenText("A\u200b\ud83d\udc69\u200d\ud83d\udcbb\ufe0f\u202eb\nc", false), "A\ud83d\udc69\ud83d\udcbbbc");
  assert.equal(benchmark.stripHiddenText("a\u00adb\nc", true), "ab\nc");
  assert.equal(benchmark.serializeTokens({ ...studio.DEFAULT_TOKENS, extra: {} }), JSON.stringify(studio.DEFAULT_TOKENS, null, 2) + "\n");
});

test("standalone audit refuses linked and over-budget design inputs before rendering", async (t) => {
  for (const attack of ["html-symlink", "html-hardlink", "dir-symlink", "fifo", "html-size", "tokens.css-size", "tokens.json-size", "total-size"]) await t.test(attack, async () => {
    const root = await mkdtemp(join(tmpdir(), "design-bench-audit-safe-"));
    const dir = join(root, "design");
    try {
      await mkdir(dir);
      const outside = join(root, "outside.html");
      await writeFile(outside, "<h1>Do not render</h1>");
      if (attack === "dir-symlink") {
        await rm(dir, { recursive: true });
        await symlink(root, dir);
      } else if (attack === "html-symlink") await symlink(outside, join(dir, "test.html"));
      else if (attack === "html-hardlink") await link(outside, join(dir, "test.html"));
      else if (attack === "fifo") {
        assert.equal(spawnSync("mkfifo", [join(dir, "test.html")]).status, 0);
      } else {
        const path = join(dir, attack.startsWith("tokens") ? attack.replace("-size", "") : "test.html");
        await writeFile(path, "");
        await truncate(path, attack === "total-size" ? 512 * 1024 : (attack.startsWith("tokens") ? 256 : 512) * 1024 + 1);
        if (attack === "total-size") await writeFile(join(dir, "tokens.css"), "x");
        if (attack === "total-size") for (let i = 1; i < 32; i++) {
          await writeFile(join(dir, `${i}.html`), "");
          await truncate(join(dir, `${i}.html`), 512 * 1024);
        }
      }
      // A real input failure must precede every browser call (no Chrome required).
      const script = `import { auditDirectory } from './benchmarks/design-bench/audit.mjs'; await auditDirectory({ dir: process.argv[1], out: process.argv[2], browser: {}, task: { artboards: ['test.html'], themes: ['light'] } });`;
      const run = spawnSync(process.execPath, ["--input-type=module", "-e", script, dir, join(root, "out")], { encoding: "utf8", timeout: attack === "total-size" ? 20000 : 3000 });
      assert.equal(run.error, undefined, "unsafe audit inputs must fail without hanging");
      assert.notEqual(run.status, 0);
      assert.match(run.stderr, /link|non-regular|limit|ELOOP/i);
    } finally { await rm(root, { recursive: true, force: true }); }
  });
});

/** audit.mjs and the modules it is split into, concatenated, for source scans. */
const AUDIT_MODULES = ["audit.mjs", "audit-scoring.mjs", "audit-dom.mjs", "audit-browser.mjs", "audit-render.mjs"];
async function readAuditSources() {
  const sources = await Promise.all(AUDIT_MODULES.map(name => readFile(new URL(`../benchmarks/design-bench/${name}`, import.meta.url), "utf8")));
  return sources.join("\n");
}

const reportProvenance = {
  taskDefinitionHash: "task-definitions",
  fixtureHashes: {},
  providerVersion: "mock-1",
  protocolHash: "protocol",
  runtime: { browserVersion: "155" },
  harnessHashes: { "audit.mjs": "audit", "run.mjs": "runner", "providers.mjs": "provider", "pixels.mjs": "pixels" },
};

async function reportFixture(dir) {
  const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=", "base64");
  const metrics = { tokenAdherence: 0, wcagContrastPassRate: 100, layoutIntegrity: 100, typographyCraft: 100, antiSlopScore: 100, crossScreenConsistency: 100, overallScore: 90 };
  for (const arm of ["before", "after"]) {
    await writeFile(join(dir, `${arm}.png`), png);
    const board = { name: "screen.html", theme: "light", metrics: { layoutIntegrity: 100 }, contrastFailures: [], screenshot: `${arm}.png` };
    await writeFile(join(dir, `${arm}.json`), JSON.stringify({ ...reportProvenance, provider: "mock", runId: arm, runs: [{ task: "test", arm, audit: { metrics, artboards: [board], scoredArtboards: [board.name] } }] }));
  }
}

test("comparison intro explains the workflow effort for live runs", async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-comparison-effort-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await reportFixture(dir);
  const paths = [join(dir, "before.json"), join(dir, "after.json")];
  const compare = async () => {
    await generateReport(...paths, dir);
    return readFile(join(dir, "comparison.md"), "utf8");
  };
  const intro = (await compare()).split("\n| Task |")[0];
  assert.match(intro, /structured clarification where applicable and one visual-feedback refinement pass/);
  assert.match(intro, /Deltas and wall-clock times reflect the full Design Studio v2 workflow/);
  for (const path of paths) {
    const summary = JSON.parse(await readFile(path, "utf8"));
    await writeFile(path, JSON.stringify({ ...summary, synthetic: true }));
  }
  assert.doesNotMatch(await compare(), /visual-feedback refinement pass/);
});

test("report rejects missing provenance on both arms", async () => {
  const dir = await mkdtemp(join(tmpdir(), "design-bench-provenance-"));
  try {
    await reportFixture(dir);
    const paths = ["before", "after"].map(arm => join(dir, arm + ".json"));
    const summaries = await Promise.all(paths.map(async path => JSON.parse(await readFile(path, "utf8"))));
    for (const summary of summaries) {
      summary.runs[0].task = "repo-matched-panel";
      summary.fixtureHashes = { "repo-tokens.css": "fixture" };
    }
    for (const [field, error] of [
      ["providerVersion", /Provider version/i],
      ["protocolHash", /Protocol hash/i],
      ["taskDefinitionHash", /Task definition hash/i],
      ["fixtureHashes", /Fixture hashes/i],
      ["repo-tokens.css", /Fixture hashes/i],
      ["runtime", /Browser version/i],
      ["harnessHashes", /Harness.*hash/i],
      ["audit.mjs", /Harness.*hash/i],
    ]) {
      for (const [index, summary] of summaries.entries()) {
        const incomplete = structuredClone(summary);
        if (field === "audit.mjs") delete incomplete.harnessHashes[field];
        else if (field === "repo-tokens.css") delete incomplete.fixtureHashes[field];
        else delete incomplete[field];
        await writeFile(paths[index], JSON.stringify(incomplete));
      }
      await assert.rejects(generateReport(...paths, join(dir, "out")), error);
    }
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test("report rejects oversized decoded PNG dimensions before embedding", async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-png-dimensions-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await reportFixture(dir);
  const path = join(dir, "before.png"), png = await readFile(path);
  const { crc32 } = await import("node:zlib");
  for (const [width, height] of [[65535, 65535], [4097, 10], [10, 12289], [4096, 10000]]) {
    png.writeUInt32BE(width, 16);
    png.writeUInt32BE(height, 20);
    png.writeUInt32BE(crc32(png.subarray(12, 29)), 29);
    await writeFile(path, png);
    await assert.rejects(generateReport(join(dir, "before.json"), join(dir, "after.json"), join(dir, "out")), /decoded pixel budget/);
    assert.equal(existsSync(join(dir, "out/gallery.html")), false);
  }
});

test("standalone report refuses symlinked, hardlinked, non-regular and oversized summaries and PNGs", async (t) => {
  for (const kind of ["json", "png"]) for (const attack of ["symlink", "hardlink", "size", "fifo"]) await t.test(`${kind}-${attack}`, async () => {
    const dir = await mkdtemp(join(tmpdir(), "design-bench-report-safe-"));
    try {
      await reportFixture(dir);
      const path = join(dir, `before.${kind}`);
      if (attack === "size") await truncate(path, 16 * 1024 * 1024 + 1);
      else {
        const target = join(dir, `target.${kind}`);
        await writeFile(target, await readFile(path));
        await rm(path);
        if (attack === "symlink") await symlink(target, path);
        else if (attack === "hardlink") await link(target, path);
        else assert.equal(spawnSync("mkfifo", [path]).status, 0);
      }
      const run = spawnSync(process.execPath, ["benchmarks/design-bench/report.mjs", join(dir, "before.json"), join(dir, "after.json"), join(dir, "out")], { encoding: "utf8", timeout: 10000 });
      assert.equal(run.error, undefined, "unsafe files must fail without hanging");
      assert.notEqual(run.status, 0);
      assert.match(run.stderr, /link|non-regular|limit|ELOOP/i);
    } finally { await rm(dir, { recursive: true, force: true }); }
  });
});

test("gallery separates blind votes from edited votes and restores blind image descriptions on reset", { timeout: 60_000, skip: browserSkip }, async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-mixed-votes-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await reportFixture(dir);
  for (const arm of ["before", "after"]) {
    const path = join(dir, arm + ".json");
    const summary = JSON.parse(await readFile(path, "utf8"));
    summary.runs = ["one", "two", "three"].map(task => ({ ...summary.runs[0], task }));
    await writeFile(path, JSON.stringify(summary));
  }
  await generateReport(join(dir, "before.json"), join(dir, "after.json"), dir);
  const browser = await launchFixtureBrowser();
  t.after(() => browser.close());
  const page = await browser.newPage();
  await page.goto(pathToFileURL(join(dir, "gallery.html")).href);
  const alts = () => page.locator(".compare img").evaluateAll(images => images.map(image => image.alt));
  const blind = await alts();
  assert.equal(blind.length, 6);
  for (const alt of blind) assert.match(alt, /^Variant [AB] — [0-9.]+×[0-9]+ light artboard$/);
  const selects = page.locator(".vote-label select");
  for (const select of await selects.all()) await select.selectOption("Tie");
  await page.locator("#reveal").click();
  for (const alt of await alts()) assert.match(alt, /(?:Before|After) · layout integrity 100 · 0 contrast failures$/);
  const arm = await page.locator(".label-a").first().getAttribute("data-arm");
  await selects.first().selectOption("A");
  const edited = arm === "after" ? "1 After · 0 Before" : "0 After · 1 Before";
  assert.equal(await page.locator("#tally-heading").innerText(), "Mixed Review Tally (Blind & Post-Reveal)");
  assert.equal(await page.locator("#tally-result").innerText(), `Blind votes (2): 0 After · 0 Before · 2 Tie · Post-reveal votes (1): ${edited} · 0 Tie (3 of 3 rated)`);
  await page.locator("#reset-review").click();
  assert.deepEqual(await alts(), blind);
  assert.deepEqual(await selects.evaluateAll(items => items.map(item => item.value)), ["", "", ""]);
  await selects.first().selectOption("Tie");
  await page.locator("#reveal-skip").click();
  assert.equal(await page.locator("#tally-result").innerText(), "Post-reveal votes: 0 After · 0 Before · 1 Tie (1 of 3 rated)");
});

test("gallery supports light and dark schemes with readable controls and token-adherence copy", { timeout: 60000, skip: browserSkip }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'design-bench-gallery-themes-'));
  const browser = await launchFixtureBrowser();
  try {
    await reportFixture(dir);
    // Real, opposite-tone screenshots keep both the divider and handle visible in the stage.
    const source = await browser.newPage({ viewport: { width: 600, height: 1125 }, deviceScaleFactor: 2 });
    try {
      for (const [arm, background] of [['before', '#fff'], ['after', '#111214']]) {
        await source.setContent(`<style>body{margin:0;background:${background}}</style>`);
        await source.screenshot({ path: join(dir, `${arm}.png`) });
      }
    } finally { await source.close(); }
    await generateReport(join(dir, 'before.json'), join(dir, 'after.json'), join(dir, 'out'));
    const backgrounds = [];
    for (const colorScheme of ['light', 'dark']) {
      const page = await browser.newPage({ colorScheme, hasTouch: true, viewport: { width: 1440, height: 900 } });
      const errors = [], external = [];
      page.on('pageerror', error => errors.push(error.message));
      page.on('console', message => { if (message.type() === 'error') errors.push(message.text()); });
      page.on('request', request => { if (/^https?:/.test(request.url())) external.push(request.url()); });
      await page.goto(pathToFileURL(join(dir, 'out/gallery.html')).href);
      await page.locator('.compare img').evaluateAll(imgs => Promise.all(imgs.map(img => img.decode())));
      assert.match(await page.locator('footer').innerText(), /excludes token adherence/);
      const colors = await page.evaluate(() => {
        const style = el => { const s = getComputedStyle(el); return { fg: s.color, bg: s.backgroundColor }; };
        return { scheme: getComputedStyle(document.documentElement).colorScheme, body: style(document.body), muted: style(document.querySelector('header p:not(.eyebrow)')), button: style(document.querySelector('button')), select: style(document.querySelector('select')), panel: style(document.querySelector('header')) };
      });
      assert.equal(colors.scheme, colorScheme);
      backgrounds.push(colors.body.bg);
      for (const [fg, bg] of [[colors.body.fg, colors.body.bg], [colors.muted.fg, colors.panel.bg], [colors.button.fg, colors.button.bg], [colors.select.fg, colors.select.bg]]) assert.ok(computeContrastRatio(fg, bg) >= 4.5, `${colorScheme}: ${fg} on ${bg}`);
      const divider = await page.locator('.cut').first().evaluate(el => {
        const line = getComputedStyle(el), knob = getComputedStyle(el, '::after');
        const rect = el.getBoundingClientRect();
        return { core: line.backgroundColor, width: rect.width, height: rect.height, top: rect.top, halo: line.boxShadow, pointer: line.pointerEvents,
          knob: { bg: knob.backgroundColor, fg: knob.color, width: knob.width, height: knob.height, border: knob.borderColor,
            borderWidth: knob.borderWidth, borderStyle: knob.borderStyle, radius: knob.borderRadius, content: knob.content,
            top: knob.top, left: knob.left, transform: knob.transform, pointer: knob.pointerEvents } };
      });
      assert.equal(divider.core, 'rgb(17, 18, 20)', `${colorScheme}: divider needs a dark core`);
      assert.equal(divider.width, 2);
      assert.equal(divider.halo, 'rgba(255, 255, 255, 0.9) 0px 0px 0px 1px, rgba(0, 0, 0, 0.45) 0px 0px 8px 0px');
      assert.equal(divider.pointer, 'none');
      near(parseFloat(divider.knob.top), Math.min(divider.height / 2, 240), 0.1);
      assert.ok(divider.top + parseFloat(divider.knob.top) + 14 <= 900, 'the tall-image handle is above the fold');
      assert.deepEqual({ ...divider.knob, top: '50%' }, { bg: 'rgb(17, 18, 20)', fg: 'rgb(255, 255, 255)', width: '28px', height: '28px',
        border: 'rgb(255, 255, 255)', borderWidth: '2px', borderStyle: 'solid', radius: '50%', content: '"↔"',
        top: '50%', left: '1px',
        transform: 'matrix(1, 0, 0, 1, -14, -14)', pointer: 'none' });
      assert.ok(computeContrastRatio(divider.core, '#fff') >= 15, `${colorScheme}: dark core visible on light screenshot`);
      assert.ok(computeContrastRatio(compositeAlpha('rgba(255,255,255,0.9)', '#111214'), '#111214') >= 15, `${colorScheme}: light halo visible on dark screenshot`);
      assert.ok(computeContrastRatio(divider.knob.fg, divider.knob.bg) >= 15, `${colorScheme}: crisp handle indicator`);
      await page.locator('input[type=range]').first().focus();
      await page.keyboard.press('ArrowRight');
      assert.equal(await page.locator('.compare').first().evaluate(el => el.style.getPropertyValue('--position')), '51%');
      const stage = page.locator('.compare').first();
      await stage.scrollIntoViewIfNeeded();
      const box = await stage.boundingBox();
      await page.mouse.click(box.x + box.width * .25, box.y + 20);
      assert.equal(await page.locator('input[type=range]').first().inputValue(), '25');
      await page.mouse.move(box.x + box.width * .15, box.y + 20);
      await page.mouse.down();
      await page.mouse.move(box.x + box.width * .85, box.y + 20, { steps: 25 });
      await page.mouse.up();
      near(await stage.evaluate(el => parseFloat(el.style.getPropertyValue('--position'))), 85);
      assert.match(await stage.evaluate(el => getComputedStyle(el).touchAction), /pinch-zoom/);
      assert.ok(await stage.locator('img').evaluateAll(images => images.every(img => !img.draggable)));
      const cdp = await page.context().newCDPSession(page);
      const touch = (type, points) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints:
        points.map(([id, fraction]) => ({ id, x: box.x + box.width * fraction, y: box.y + 20 })) });
      await touch('touchStart', [[1, .2]]);
      await touch('touchMove', [[1, .3]]);
      const scrubbed = await stage.evaluate(el => el.style.getPropertyValue('--position'));
      near(parseFloat(scrubbed), 30);
      await touch('touchStart', [[1, .3], [2, .7]]);
      assert.equal(await stage.getAttribute('data-dragging'), null);
      await touch('touchMove', [[1, .25], [2, .75]]);
      assert.equal(await stage.evaluate(el => el.style.getPropertyValue('--position')), scrubbed);
      await touch('touchEnd', []);
      await cdp.send('Emulation.resetPageScaleFactor');
      await touch('touchStart', [[3, .6]]);
      assert.equal(await stage.getAttribute('data-dragging'), null);
      assert.equal(await stage.evaluate(el => el.style.getPropertyValue('--position')), scrubbed);
      await touch('touchMove', [[3, .7]]);
      assert.equal(await stage.getAttribute('data-dragging'), '');
      assert.notEqual(await stage.evaluate(el => el.style.getPropertyValue('--position')), scrubbed);
      await touch('touchCancel', []);
      assert.equal(await stage.getAttribute('data-dragging'), null);
      await cdp.detach();
      assert.ok(await page.locator('.slider-label').first().evaluate(el => el.getBoundingClientRect().bottom <= el.closest('details').querySelector('.compare').getBoundingClientRect().top));
      assert.equal(await page.locator('#reveal').innerText(), 'Reveal before & after');
      assert.equal(await page.locator('#reveal').isDisabled(), true);
      assert.match(await page.locator('summary').first().innerText(), /600px viewport \(@2x PNG\)/);
      assert.doesNotMatch(await page.locator('summary').first().innerText(), /×/);
      await page.locator('select').selectOption('A');
      assert.equal(await page.locator('#reveal').isEnabled(), true);
      assert.match(await page.locator('#review-status').innerText(), /1 of 1 rated/);
      const arm = await page.locator('.label-a').first().getAttribute('data-arm');
      await page.locator('#reveal').click();
      assert.equal(await page.locator('#reveal').getAttribute('aria-pressed'), null);
      assert.equal(await page.locator('#reveal').innerText(), 'Hide before & after');
      assert.match(await page.locator('#tally-result').innerText(), new RegExp(arm === 'after' ? '1 After · 0 Before' : '0 After · 1 Before'));
      assert.match(await page.locator('summary').first().innerText(), /A 600×1125px @2x · B 600×1125px @2x/);
      assert.equal(await page.locator('.label-a').innerText(), arm === 'after' ? 'A · After' : 'A · Before');
      assert.equal(await page.locator('.label-b').innerText(), arm === 'after' ? 'B · Before' : 'B · After');
      assert.equal(await page.getByRole('meter').count(), 16);
      for (const [index, letter] of ['A', 'B'].entries()) {
        const identity = await page.locator('.metric-row [data-arm]').nth(index).innerText();
        assert.match(identity, new RegExp(`^${letter} · (Before|After)$`));
        assert.equal(await page.getByRole('meter', { name: `Shared Craft Score — ${identity}`, exact: true }).count(), 1);
      }
      assert.equal(await page.getByRole('meter', { name: /Variant/ }).count(), 0);
      assert.equal(await page.locator('meter').count(), 0);
      assert.match(await page.locator('.deltas').innerText(), /pts/);
      await page.locator('#reveal').click();
      assert.equal(await page.locator('#reveal').getAttribute('aria-pressed'), null);
      assert.equal(await page.locator('#reveal').innerText(), 'Reveal before & after');
      await page.locator('select').selectOption('');
      assert.equal(await page.locator('#reveal').isDisabled(), true);
      await page.locator('#reveal-skip').press('Enter');
      assert.equal(await page.evaluate(() => document.activeElement.id), 'reveal');
      assert.equal(await page.locator('#reveal').innerText(), 'Hide before & after');
      assert.match(await page.locator('#tally-result').innerText(), /Revealed without blind votes/);
      assert.equal(await page.locator('#reveal-skip').isVisible(), false);
      await page.keyboard.press('Enter');
      assert.equal(await page.evaluate(() => document.activeElement.id), 'reveal-skip');
      await page.keyboard.press('Enter');
      await page.locator('select').selectOption('Tie');
      assert.match(await page.locator('#tally-result').innerText(), /^Post-reveal votes:/);
      assert.equal(await page.locator('#tally-heading').innerText(), 'Post-Reveal Review Tally');
      const voteLabel = page.locator('.vote-label span');
      assert.equal(await voteLabel.innerText(), 'Your preference (revealed)');
      assert.deepEqual(await page.locator('#reset-review').evaluate(el => {
        const style = getComputedStyle(el), muted = getComputedStyle(document.querySelector('.review-status'));
        return [style.backgroundColor, style.fontSize, style.color === muted.color];
      }), ['rgba(0, 0, 0, 0)', '13px', true]);
      await page.locator('#reset-review').click();
      assert.equal(await voteLabel.innerText(), 'Your preference (post-reveal)');
      assert.match(await page.locator('#review-status').innerText(), /Votes cleared.*already revealed/);
      await page.locator('select').selectOption('A');
      await page.locator('#reveal').click();
      assert.equal(await page.locator('#tally-heading').innerText(), 'Post-Reveal Review Tally');
      assert.match(await page.locator('#tally-result').innerText(), /^Post-reveal votes:/);
      assert.doesNotMatch(await page.locator('#tally-result').innerText(), /Your blind votes/);
      await page.locator('select').selectOption('');
      assert.equal(await page.locator('#tally-heading').innerText(), 'Post-Reveal Review Tally');
      assert.match(await page.locator('#tally-result').innerText(), /^Post-reveal votes: 0 After/);
      await page.locator('#reveal').click();
      assert.equal(await voteLabel.innerText(), 'Your preference (post-reveal)');
      assert.deepEqual(errors, []);
      assert.deepEqual(external, []);
      for (const width of [390, 680]) {
        await page.setViewportSize({ width, height: 844 });
        assert.ok(await page.locator('.vote-label select').evaluate(el =>
          Math.abs(el.getBoundingClientRect().width - el.parentElement.getBoundingClientRect().width) < 1));
      }
      await page.close();
    }
    assert.notEqual(backgrounds[0], backgrounds[1], 'dark scheme must change gallery surfaces');
  } finally { await browser.close(); await rm(dir, { recursive: true, force: true }); }
});

test("gallery distinguishes precise mouse scrubbing from touch gestures", { timeout: 60000, skip: browserSkip }, async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-gallery-gestures-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const browser = await launchFixtureBrowser();
  t.after(() => browser.close());
  await reportFixture(dir);
  const source = await browser.newPage({ viewport: { width: 1280, height: 1280 }, deviceScaleFactor: 2 });
  await source.screenshot({ path: join(dir, "before.png") });
  await source.screenshot({ path: join(dir, "after.png") });
  await source.close();
  await generateReport(join(dir, "before.json"), join(dir, "after.json"), dir);
  const url = pathToFileURL(join(dir, "gallery.html")).href;
  const position = stage => stage.evaluate(el => parseFloat(getComputedStyle(el).getPropertyValue("--position")));

  await t.test("3px mouse moves at 1280px yield fractional steps", async () => {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    try {
      await page.goto(url);
      // Give the 1280px fixture room beyond the gallery's desktop column cap.
      await page.addStyleTag({ content: "main { max-width: none }" });
      const stage = page.locator(".compare");
      const box = await stage.boundingBox();
      assert.equal(box.width, 1280);
      const x = box.x + box.width / 2;
      const y = box.y + 20;
      await page.mouse.move(x, y);
      await page.mouse.down();
      near(await position(stage), 50);
      for (const offset of [3, 6, 9]) {
        await page.mouse.move(x + offset, y);
        near(await position(stage), 50 + offset / box.width * 100);
      }
      await page.mouse.up();
      near(await position(stage), 50 + 9 / box.width * 100);
      const slider = page.getByRole("slider");
      assert.equal(await slider.inputValue(), "51");
      await slider.press("ArrowRight");
      near(await position(stage), 52);
    } finally { await page.close(); }
  });

  for (const gesture of ["vertical swipe", "two-finger pinch", "horizontal swipe"]) {
    await t.test(gesture + " at 390×844", async () => {
      const page = await browser.newPage({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
      try {
        await page.goto(url);
        const stage = page.locator(".compare");
        await stage.scrollIntoViewIfNeeded();
        const box = await stage.boundingBox();
        const y = box.y + box.height / 2;
        const cdp = await page.context().newCDPSession(page);
        const point = (id, fraction, dy = 0) => ({ id, x: box.x + box.width * fraction, y: y + dy });
        const touch = (type, ...touchPoints) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints });
        assert.equal(await position(stage), 50);
        await touch("touchStart", point(1, .3));
        assert.equal(await position(stage), 50, "touch down leaves the divider in place");
        await touch("touchMove", point(1, .31));
        assert.equal(await position(stage), 50, "movement below the intent threshold leaves the divider in place");
        if (gesture === "vertical swipe") {
          await touch("touchMove", point(1, .31, -25));
          await touch("touchMove", point(1, .31, -100));
        } else if (gesture === "two-finger pinch") {
          await touch("touchStart", point(1, .31), point(2, .7));
          assert.equal(await stage.getAttribute("data-dragging"), null);
          await touch("touchMove", point(1, .2), point(2, .8));
        } else {
          for (const fraction of [.452, .602, .798]) {
            await touch("touchMove", point(1, fraction));
            // Chrome can deliver touch moves on the next animation frame.
            await page.waitForFunction(expected => {
              const stage = document.querySelector(".compare");
              return Math.abs(parseFloat(stage.style.getPropertyValue("--position")) - expected) < .1;
            }, fraction * 100, { timeout: 2000 });
          }
        }
        await touch("touchEnd");
        if (gesture === "horizontal swipe") near(await position(stage), 79.8, .1);
        else assert.equal(await position(stage), 50);
        assert.equal(await stage.getAttribute("data-dragging"), null);
      } finally { await page.close(); }
    });
  }
});

test("gallery wipe masks taller B below shorter A and keeps badges above content", { timeout: 60000, skip: browserSkip }, async () => {
  const dir = await mkdtemp(join(tmpdir(), "design-bench-wipe-"));
  const browser = await launchFixtureBrowser();
  try {
    await reportFixture(dir);
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1 });
    // Select run ids so the blind ordering puts the short image in A.
    const { createHash } = await import("node:crypto");
    const before = JSON.parse(await readFile(join(dir, "before.json"), "utf8"));
    while (createHash("sha256").update(before.runId + "aftertest").digest()[0] % 2) before.runId += "a";
    await writeFile(join(dir, "before.json"), JSON.stringify(before));
    for (const [arm, height, color] of [["before", 100, "#00ff00"], ["after", 200, "#ff0000"]]) {
      await page.setViewportSize({ width: 800, height });
      await page.setContent(`<style>html,body{margin:0;width:100%;height:100%;background:${color}}</style>`);
      await page.screenshot({ path: join(dir, `${arm}.png`) });
    }
    await generateReport(join(dir, "before.json"), join(dir, "after.json"), join(dir, "out"));
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(pathToFileURL(join(dir, "out/gallery.html")).href);
    await page.locator(".compare img").evaluateAll(imgs => Promise.all(imgs.map(img => img.decode())));
    const layout = await page.locator("details").first().evaluate(details => {
      const stage = details.querySelector(".compare"), overlay = details.querySelector(".overlay");
      const rect = el => { const r = el.getBoundingClientRect(); return { top: r.top, bottom: r.bottom, height: r.height }; };
      const text = document.createRange(); text.selectNodeContents(details.querySelector(".slider-label span"));
      return { stage: rect(stage), overlay: rect(overlay), image: rect(overlay.querySelector("img")), background: getComputedStyle(overlay).backgroundColor, badges: [...details.querySelectorAll(".image-label")].map(rect), lines: text.getClientRects().length };
    });
    assert.ok(layout.image.height < layout.stage.height, "A is genuinely shorter than B");
    assert.ok(layout.overlay.height >= layout.stage.height - 2, "overlay fills the full stage");
    assert.doesNotMatch(layout.background, /transparent|rgba\([^)]*,\s*0\)/, "overlay padding is opaque");
    assert.equal(layout.badges.length, 2);
    assert.ok(layout.badges.every(b => b.bottom <= layout.stage.top), "badges never overlap artboards");
    assert.equal(layout.lines, 1, "Compare A and B stays on one line at 1440px");
    const pixels = decodePng(await page.locator(".compare").screenshot());
    // Below A, the left half must be opaque padding; right half is red B.
    const rgb = (x, y) => [...pixels.pixels.subarray((y * pixels.width + x) * pixels.channels, (y * pixels.width + x) * pixels.channels + 3)];
    const y = Math.floor(pixels.height * .8);
    assert.notDeepEqual(rgb(Math.floor(pixels.width * .25), y), [255, 0, 0], "zero B bleed beneath short A");
    assert.deepEqual(rgb(Math.floor(pixels.width * .75), y), [255, 0, 0]);
  } finally { await browser.close(); await rm(dir, { recursive: true, force: true }); }
});


test("report caps aggregate decoded pixels across individually valid PNGs", async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-pixel-budget-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await reportFixture(dir);
  const { crc32, deflateSync } = await import("node:zlib");
  function chunk(type, payload) {
    const body = Buffer.concat([Buffer.from(type), payload]);
    const bytes = Buffer.alloc(body.length + 8);
    bytes.writeUInt32BE(payload.length);
    body.copy(bytes, 4);
    bytes.writeUInt32BE(crc32(body), body.length + 4);
    return bytes;
  }
  // 1-bit grayscale needs only 512 bytes and a filter byte per 4096-pixel row.
  const header = Buffer.alloc(13);
  header.writeUInt32BE(4096);
  header.writeUInt32BE(8192, 4);
  header[8] = 1;
  const png = Buffer.concat([Buffer.from("89504e470d0a1a0a", "hex"), chunk("IHDR", header),
    chunk("IDAT", deflateSync(Buffer.alloc(513 * 8192))), chunk("IEND", Buffer.alloc(0))]);
  for (const arm of ["before", "after"]) {
    await writeFile(join(dir, arm + ".png"), png);
    const path = join(dir, arm + ".json");
    const summary = JSON.parse(await readFile(path, "utf8"));
    const audit = summary.runs[0].audit;
    audit.artboards = Array.from({ length: 4 }, (_, i) => ({ ...audit.artboards[0], name: i + ".html" }));
    audit.scoredArtboards = audit.artboards.map(board => board.name);
    await writeFile(path, JSON.stringify(summary));
  }
  await assert.rejects(generateReport(join(dir, "before.json"), join(dir, "after.json"), join(dir, "out")),
    /Aggregate decoded PNG pixel budget exceeded/);
  assert.equal(existsSync(join(dir, "out/gallery.html")), false);
});

test("report enforces its aggregate PNG budget before reading an over-budget image", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "design-bench-report-total-"));
  try {
    await reportFixture(dir);
    let summaryBytes = 0;
    for (const arm of ["before", "after"]) {
      const pathPng = join(dir, `${arm}.png`), original = await readFile(pathPng);
      await writeFile(pathPng, insertPngChunk(original, "paDd", Buffer.alloc(16 * 1024 * 1024 - original.length - 12)));
      const path = join(dir, `${arm}.json`);
      const summary = JSON.parse(await readFile(path, "utf8"));
      const audit = summary.runs[0].audit;
      audit.artboards = [0, 1, 2].map(i => ({ ...audit.artboards[0], name: `${i}.html` }));
      audit.scoredArtboards = audit.artboards.map(b => b.name);
      const json = JSON.stringify(summary);
      summaryBytes += Buffer.byteLength(json);
      await writeFile(path, json);
    }
    const reads = process.platform === "win32" ? await observeDescriptorReads(t, join(dir, "before.png")) : null;
    await assert.rejects(generateReport(join(dir, "before.json"), join(dir, "after.json"), join(dir, "out")), /limit/i);
    if (reads) assert.ok(reads.bytes <= 64 * 1024 * 1024 + summaryBytes, "no image read may exceed the remaining aggregate budget");
    assert.equal(existsSync(join(dir, "out/gallery.html")), false);
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test("report shares one read budget and reference cap across displayed and undisplayed screenshots", async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-undisplayed-budget-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await reportFixture(dir);
  const paths = ["before", "after"].map(arm => join(dir, arm + ".json"));
  const report = () => generateReport(...paths, join(dir, "out"));
  const summaries = await Promise.all(paths.map(async path => JSON.parse(await readFile(path, "utf8"))));
  for (let i = 0; i < 4; i++) {
    const path = join(dir, i + ".png");
    await writeFile(path, "");
    await truncate(path, 16 * 1024 * 1024);
  }
  async function references(index, names) {
    summaries[index].runs[0].additional = names.map(screenshot => ({ screenshot }));
    await writeFile(paths[index], JSON.stringify(summaries[index]));
  }
  await references(0, Array(255).fill("0.png"));
  await references(1, Array(255).fill("1.png"));
  await report(); // 512 total references, but only two large, distinct reads.
  await references(1, Array(256).fill("1.png"));
  await assert.rejects(report(), /reference limit/);
  await references(0, ["0.png", "1.png"]);
  await references(1, ["2.png", "3.png"]);
  await assert.rejects(report(), /limit/i); // No bytes remain for the displayed PNGs.
});

test("safe log writes reject links and provider paths must be disjoint", async () => {
  const { writeSafeFile } = await import("../benchmarks/design-bench/fs-safe.mjs");
  const root = await mkdtemp(join(tmpdir(), "bench-safe-write-"));
  try {
    const target = join(root, "target");
    await writeSafeFile(target, "original");
    assert.equal(await readFile(target, "utf8"), "original");
    for (const kind of ["symlink", "hardlink"]) {
      const dest = join(root, kind);
      await (kind === "symlink" ? symlink(target, dest) : link(target, dest));
      await assert.rejects(writeSafeFile(dest, "changed"), /link|regular/i);
    }
    assert.equal(await readFile(target, "utf8"), "original");
    const nested = join(root, "logs");
    await mkdir(nested);
    for (const logDir of [root, nested])
      await assert.rejects(invokeProvider({ provider: "codex", allowUnsandboxed: true, cwd: root, logDir, phase: "test", prompt: "" }), /disjoint|overlap/i);
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("design entry and audit board counts and deadlines are bounded before Chrome", async () => {
  const root = await mkdtemp(join(tmpdir(), "bench-count-"));
  const dir = join(root, ".pandacode/design");
  try {
    await mkdir(dir, { recursive: true });
    for (let i = 0; i < 101; i++) await writeFile(join(dir, i + ".txt"), "");
    const options = { dir, out: join(root, "out"), task: { themes: ["light"] }, browser: {} };
    const entryLimit = /Design directory exceeds entry limit \(100\)/;
    await assert.rejects(benchmarkRunner.inventory(dir), entryLimit);
    await assert.rejects(benchmarkRunner.validateDesignDirectory(root), entryLimit);
    await assert.rejects(auditDirectory(options), entryLimit);
    await rm(dir, { recursive: true }); await mkdir(dir);
    for (let i = 0; i < 33; i++) await writeFile(join(dir, i + ".html"), "");
    await assert.rejects(auditDirectory(options), /32 artboards/i);
    await rm(dir, { recursive: true }); await mkdir(dir);
    await writeFile(join(dir, "test.html"), "");
    for (const deadlineMs of [0, -1])
      await assert.rejects(auditDirectory({ dir, out: join(root, "out"), task: { themes: ["light"] }, browser: {}, deadlineMs }), /Audit deadline exceeded/);
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("providers without native confinement fail closed before touching files", async () => {
  for (const provider of ["codex", "claude", "antigravity", "kimi", "opencode"])
    await assert.rejects(invokeProvider({ provider }), /explicit live-provider opt-in.*allow-unsandboxed-provider/);
});

test("rooted safe IO refuses symlinked intermediate ancestors", async () => {
  const { readBoundedFile, writeSafeFile } = await import("../benchmarks/design-bench/fs-safe.mjs");
  const root = await mkdtemp(join(tmpdir(), "bench-ancestors-"));
  try {
    await mkdir(join(root, "real"));
    await writeFile(join(root, "real/file"), "original");
    await symlink(join(root, "real"), join(root, "linked"));
    await assert.rejects(readBoundedFile(join(root, "linked/file"), 100, "utf8", root), /Linked/);
    await assert.rejects(writeSafeFile(join(root, "linked/file"), "changed", root), /Linked/);
    assert.equal(await readFile(join(root, "real/file"), "utf8"), "original");
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("POSIX rooted reads refuse unsafe files and roots", { skip: process.platform === "win32", timeout: 10000 }, async () => {
  const { readBoundedFile, writeSafeFile } = await import("../benchmarks/design-bench/fs-safe.mjs");
  const root = await mkdtemp(join(tmpdir(), "bench-read-at-"));
  try {
    await mkdir(join(root, "real/nested"), { recursive: true });
    await writeFile(join(root, "real/nested/file"), "original");
    await writeFile(join(root, "hard-target"), "hardlinked");
    await link(join(root, "hard-target"), join(root, "hard"));
    await symlink(join(root, "real"), join(root, "alias"));
    await symlink(join(root, "real/nested/file"), join(root, "symlink"));
    assert.equal(spawnSync("mkfifo", [join(root, "fifo")]).status, 0);
    for (const name of ["hard", "symlink", "fifo", "alias/nested/file"])
      await assert.rejects(readBoundedFile(join(root, name), 100, "utf8", root), /Linked/);
    const nested = join(root, "alias/nested");
    await assert.rejects(readBoundedFile(join(nested, "file"), 100, "utf8", nested), /Linked/);
    await assert.rejects(writeSafeFile(join(nested, "file"), "changed", nested), /Linked/);
    const target = join(root, "real/nested/file");
    await assert.rejects(readBoundedFile(target, 7, "utf8", root), /byte limit/);
    assert.equal(await readBoundedFile(target, 8, "utf8", root), "original");
    assert.deepEqual(await readBoundedFile(target, 8, undefined, root), Buffer.from("original"));
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("report output refuses linked comparison and gallery destinations", async () => {
  for (const name of ["comparison.md", "gallery.html"]) for (const kind of ["symlink", "hardlink"]) {
    const root = await mkdtemp(join(tmpdir(), "bench-report-output-"));
    try {
      await reportFixture(root);
      const out = join(root, "out"), target = join(root, "target");
      await mkdir(out); await writeFile(target, "original");
      await (kind === "symlink" ? symlink(target, join(out, name)) : link(target, join(out, name)));
      await assert.rejects(generateReport(join(root, "before.json"), join(root, "after.json"), out), /Linked/);
      assert.equal(await readFile(target, "utf8"), "original");
    } finally { await rm(root, { recursive: true, force: true }); }
  }
});

test("Windows path overlap distinguishes siblings, ancestors and drives", async () => {
  const { pathsOverlap } = await import("../benchmarks/design-bench/fs-safe.mjs");
  for (const [left, right, expected] of [
    ["C:/work/a", "C:/work/b", false],
    ["C:/work", "C:/work/logs", true],
    ["C:/work", "C:/work", true],
    ["C:/work", "D:/logs", false],
  ]) {
    assert.equal(pathsOverlap(left, right, win32), expected);
    assert.equal(pathsOverlap(right, left, win32), expected);
  }
});

test("provider settles when an exited child leaves its output pipes open", { timeout: 15000 }, async t => {
  const root = await mkdtemp(join(tmpdir(), "bench-held-pipes-"));
  const cwd = join(root, "workspace"), logDir = join(root, "logs");
  const previousCodex = process.env.PANDACODE_BENCH_CODEX;
  process.env.PANDACODE_BENCH_CODEX = process.execPath;
  const child = Object.assign(new EventEmitter(), {
    stdin: new PassThrough(), stdout: new PassThrough(), stderr: new PassThrough(),
  });
  try {
    await mkdir(cwd);
    await mkdir(logDir);
    const spawned = Promise.withResolvers();
    const run = invokeProvider({
      provider: "codex", allowUnsandboxed: true, cwd, logDir, phase: "held-pipes", prompt: "", timeoutMs: 60_000,
    }, () => {
      t.mock.timers.enable({ apis: ["setTimeout"] });
      spawned.resolve();
      return child;
    });
    await Promise.race([spawned.promise, run]);
    child.stdout.write("partial output");
    child.emit("exit", 0);
    t.mock.timers.tick(1999);
    assert.equal(child.stdout.destroyed, false);
    t.mock.timers.tick(1);
    assert.equal(child.stdout.destroyed, true);
    t.mock.timers.reset();
    const result = await run;
    assert.equal(result.exitCode, 0);
    assert.equal(result.timedOut, false);
    assert.equal(await readFile(join(logDir, "held-pipes-stdout.txt"), "utf8"), "partial output");
    for (const stream of [child.stdin, child.stdout, child.stderr]) assert.equal(stream.destroyed, true);
  } finally {
    if (previousCodex === undefined) delete process.env.PANDACODE_BENCH_CODEX;
    else process.env.PANDACODE_BENCH_CODEX = previousCodex;
    await rm(root, { recursive: true, force: true });
  }
});

test("Windows provider launch keeps arguments out of the Job Object wrapper script", async () => {
  const { buildWindowsJobCommand } = await import("../benchmarks/design-bench/providers.mjs");
  const argv = ["argument with spaces", 'literal "quotes"', "$env:PATH; & cmd.exe", ""];
  const built = buildWindowsJobCommand("provider.exe", argv);
  const script = Buffer.from(built.args.at(-1), "base64").toString("utf16le");
  assert.equal(built.args.at(-2), "-EncodedCommand");
  assert.equal(built.args.at(-3), "-NonInteractive");
  for (const symbol of ["CreateJobObjectW", "JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE", "SetInformationJobObject",
    "CREATE_SUSPENDED", "CreateProcessW", "AssignProcessToJobObject", "ResumeThread",
    "WaitForSingleObject", "TerminateJobObject", "CloseHandle"])
    assert.ok(script.includes(symbol), symbol);
  assert.equal(script.includes(argv[2]), false);
  assert.deepEqual(JSON.parse(Buffer.from(built.env.PANDACODE_BENCH_JOB_INPUT, "base64").toString()),
    ["provider.exe", ...argv]);
});

test("Windows browser job enforces memory and verifies descendant teardown", { timeout: 60000 }, async t => {
  const { buildWindowsBrowserJobCommand, sampleWindowsBrowserJobRssBytes } =
    await import("../benchmarks/design-bench/fs-safe.mjs");
  const { randomUUID } = await import("node:crypto");
  const name = `PandaCodeBrowser-${randomUUID()}`;
  const supervisor = `const { spawn } = require("node:child_process");
    const helper = spawn(process.execPath, ["-e", "setInterval(()=>{},1000)"], {stdio:"ignore"});
    console.log(helper.pid);
    process.stdin.resume();
    process.stdin.on("end", () => process.exit(0));`;
  const launch = buildWindowsBrowserJobCommand(process.execPath, ["-e", supervisor], name);
  const script = launch.env.PANDACODE_BROWSER_JOB_SOURCE;
  assert.ok(launch.args.join(" ").length < 32000);
  for (const symbol of ["PROC_THREAD_ATTRIBUTE_JOB_LIST", "JOB_OBJECT_LIMIT_JOB_MEMORY",
    "JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE", "TerminateJobObject", "QueryInformationJobObject"])
    assert.ok(script.includes(symbol), symbol);
  if (process.platform !== "win32") return;
  const { spawn } = await import("node:child_process");
  const { once } = await import("node:events");
  const { createInterface } = await import("node:readline");
  const child = spawn(launch.command, launch.args, { env: { ...process.env, ...launch.env },
    stdio: ["pipe", "pipe", "pipe"] });
  child.stderr.pipe(process.stderr, { end: false });
  t.after(() => { if (child.exitCode === null) child.kill(); });
  const exited = once(child, "exit");
  const lines = createInterface({ input: child.stdout });
  const [pid] = await Promise.race([once(lines, "line"), exited.then(() => { throw new Error("Job exited before readiness"); })]);
  assert.ok(await sampleWindowsBrowserJobRssBytes(name) > 0);
  child.stdin.end();
  assert.equal((await exited)[0], 0);
  assert.throws(() => process.kill(Number(pid), 0), { code: "ESRCH" });
});

test("Windows safe writes publish and clean up through the open file handle", async () => {
  const { buildWindowsSafeWriteScript } = await import("../benchmarks/design-bench/fs-safe.mjs");
  const script = buildWindowsSafeWriteScript();
  for (const symbol of ["FILE_FLAG_BACKUP_SEMANTICS", "FILE_FLAG_OPEN_REPARSE_POINT",
    "FILE_ATTRIBUTE_REPARSE_POINT", "GetFinalPathNameByHandleW", "GetFileInformationByHandle",
    "nNumberOfLinks", "FileRenameInfo", "FileDispositionInfo"])
    assert.ok(script.includes(symbol), symbol);
  assert.match(script, /SetFileInformationByHandle\(temp, FileRenameInfo/);
  assert.match(script, /SetFileInformationByHandle\(temp, FileDispositionInfo/);
});


test("Windows safe reads pin the complete path and bound bytes from the file handle", async () => {
  const { buildWindowsSafeReadScript } = await import("../benchmarks/design-bench/fs-safe.mjs");
  const script = buildWindowsSafeReadScript();
  assert.match(script, /CreateFileW\(path\[0\][\s\S]*?FILE_FLAG_BACKUP_SEMANTICS \| FILE_FLAG_OPEN_REPARSE_POINT[\s\S]*?CheckFile\(parent, true\)/);
  assert.match(script, /for \(int i = 1; i < path.Length - 1; i\+\+\)[\s\S]*?OpenRelative\(parent, path\[i\][\s\S]*?CheckFile\(parent, true\)/);
  assert.match(script, /RootDirectory = parent.DangerousGetHandle\(\)/);
  assert.match(script, /GetFileInformationByHandle\(handle, out info\)[\s\S]*?info.Attributes & FILE_ATTRIBUTE_REPARSE_POINT[\s\S]*?info.nNumberOfLinks != 1/);
  assert.match(script, /GetFinalPathNameByHandleW\(handle, name[\s\S]*?Path.GetDirectoryName\(FinalPath\(file\)\)[\s\S]*?FinalPath\(parent\)/);
  assert.match(script, /GENERIC_READ,\s*FILE_SHARE_READ, FILE_OPEN/);
  assert.match(script, /ReadFile\(file,[\s\S]*?var after = CheckFile\(file, false\)[\s\S]*?size != \(ulong\)data.Length[\s\S]*?return data.ToArray/);
  assert.match(script, /remaining = maxBytes \+ 1[\s\S]*?ReadFile\(file, buffer, \(int\)Math.Min\(buffer.Length, remaining\)[\s\S]*?remaining == 0/);
});

test("owned browser shutdown closes both ends and kills only when shutdown stalls", async (t) => {
  for (const stalls of [false, true]) await t.test(stalls ? "stalled" : "clean", { timeout: 1000 }, async () => {
    const browser = { close: t.mock.fn(async () => {}) };
    const disconnect = browser.close;
    const child = new EventEmitter();
    const server = {
      process: () => child,
      close: t.mock.fn(async () => { if (!stalls) child.emit("exit"); }),
      kill: t.mock.fn(async () => { child.emit("exit"); }),
    };
    ownBrowserServer(browser, server, 20);
    await Promise.all([browser.close(), browser.close()]);
    assert.equal(disconnect.mock.callCount(), 1);
    assert.equal(server.close.mock.callCount(), 1);
    assert.equal(server.kill.mock.callCount(), Number(stalls));
  });
});

test("render deadline rejects even when context cleanup stalls", { timeout: 5000 }, async () => {
  const stall = () => new Promise(() => {});
  const context = { setDefaultTimeout() {}, route: stall, close: stall };
  await assert.rejects(
    renderBoard({ newContext: async () => context }, "", "", "light", undefined, 390, 10),
    /Render deadline exceeded/,
  );
});

test("browser memory watchdog closes an over-budget process tree", async () => {
  const { spawn } = await import("node:child_process");
  const child = spawn(process.execPath, ["-e", "setInterval(()=>{},1000)"], { stdio: "ignore" });
  let closed = false;
  try {
    assert.equal(MAX_BROWSER_RSS_BYTES, 1024 ** 3);
    await assert.rejects(checkBrowserMemory({ process: () => child, close: async () => { closed = true; } }, 1), /Browser memory limit exceeded/);
    assert.equal(closed, true);
  } finally { child.kill("SIGKILL"); }
});

test("a clean browser close sends no follow-up kills after an RSS breach", async t => {
  const { spawn } = await import("node:child_process");
  const child = spawn(process.execPath, ["-e", "setInterval(()=>{},1000)"], { stdio: "ignore" });
  const exited = new Promise(resolve => child.once("exit", resolve));
  const owned = { pid: child.pid, exitCode: null, signalCode: null };
  const childKill = t.mock.method(child, "kill");
  owned.kill = childKill;
  const numericKill = t.mock.method(process, "kill", () => true);
  try {
    await assert.rejects(checkBrowserMemory({
      process: () => owned,
      close: async () => { owned.exitCode = 0; },
    }, 1), /Browser memory limit exceeded/);
    assert.equal(numericKill.mock.calls.length, 0);
    assert.equal(childKill.mock.calls.length, 0);
  } finally {
    childKill.mock.restore();
    numericKill.mock.restore();
    child.kill("SIGKILL");
    await exited;
  }
});

test("audit refuses a symlinked output directory", async () => {
  const root = await mkdtemp(join(tmpdir(), "bench-audit-linked-dir-"));
  try {
    const dir = join(root, "design"), target = join(root, "target"), out = join(root, "out");
    await mkdir(dir); await mkdir(target); await symlink(target, out);
    await assert.rejects(auditDirectory({ dir, out, browser: {}, task: { themes: ["light"] } }), /Linked/);
    assert.deepEqual(await readdir(target), []);
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("audit refuses linked PNG and JSON destinations", { skip: browserSkip, timeout: 180000 }, async () => {
  const browser = await launchBrowser();
  try {
    for (const name of ["test-light.png", "audit.json"]) for (const kind of ["symlink", "hardlink"]) {
      const root = await mkdtemp(join(tmpdir(), "bench-audit-linked-file-"));
      try {
        const dir = join(root, "design"), out = join(root, "out"), target = join(root, "target");
        await mkdir(dir); await mkdir(out); await writeFile(target, "original");
        await writeFile(join(dir, "test.html"), '<meta name="artboard-width" content="390"><h1>Safe output</h1>');
        await (kind === "symlink" ? symlink(target, join(out, name)) : link(target, join(out, name)));
        await assert.rejects(auditDirectory({ dir, out, browser, task: { width: 390, artboards: ["test.html"], themes: ["light"] } }), /Linked/);
        assert.equal(await readFile(target, "utf8"), "original");
      } finally { await rm(root, { recursive: true, force: true }); }
    }
  } finally { await browser.close(); }
});


test("private supervisor renders over pipes and enforces the group RSS budget", { skip: browserSkip, timeout: 60000 }, async () => {
  const browser = await launchBrowser();
  try {
    const source = await readAuditSources();
    assert.doesNotMatch(source, /launchServer|wsEndpoint|wss?:\/\/|chromium\.connect\(/);
    assert.equal(browser.newContext, undefined);
    assert.ok(browser.version());
    await renderBoard(browser, "<h1>Private pipe</h1>", "", "light", null, 390);
    await assert.rejects(checkBrowserMemory(browser, 1), /Browser memory limit exceeded/);
    assert.equal(browser.isConnected(), false);
  } finally { await browser.close(); }
});

test("provider version drains large stdout and returns a bounded prefix", { skip: process.platform === "win32" }, async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "bench-version-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const cli = join(dir, "version-cli.mjs");
  await writeFile(cli, '#!/usr/bin/env node\nprocess.stdout.write("v".repeat(128 * 1024));', { mode: 0o700 });
  const previous = process.env.PANDACODE_BENCH_CODEX;
  t.after(() => {
    if (previous === undefined) delete process.env.PANDACODE_BENCH_CODEX;
    else process.env.PANDACODE_BENCH_CODEX = previous;
  });
  process.env.PANDACODE_BENCH_CODEX = cli;
  assert.equal((await providerVersion("codex")).providerVersion, "v".repeat(1000));
});

test("render watchdog aborts while content is still loading", { timeout: 15000 }, async () => {
  const { spawn } = await import("node:child_process");
  const { once } = await import("node:events");
  const child = spawn(process.execPath, ["-e", "setInterval(()=>{},1000)"], { stdio: "ignore" });
  const exited = once(child, "exit");
  let rejectContent, closedDuringLoad = false;
  const context = {
    setDefaultTimeout() {},
    async route() {},
    async newPage() {
      return { setContent: () => new Promise((_, reject) => { rejectContent = reject; }) };
    },
    async close() {
      if (rejectContent) {
        closedDuringLoad = true;
        rejectContent(new Error("Context closed during load"));
      }
    },
  };
  const browser = { process: () => child, async newContext() { return context; }, async close() {} };
  try {
    await assert.rejects(renderBoard(browser, "<h1>Loading</h1>", "", "light", null, 390, 8000, undefined, 1), /Browser memory limit exceeded/);
    assert.equal(closedDuringLoad, true);
  } finally {
    child.kill("SIGKILL");
    await exited;
  }
});

test("private harness directories reject symlinks and have owner-only access", { skip: process.platform === "win32" }, async (t) => {
  const { ensurePrivateDir } = await import("../benchmarks/design-bench/fs-safe.mjs");
  const root = await mkdtemp(join(tmpdir(), "bench-private-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const dir = join(root, "private"), linked = join(root, "linked"), target = join(root, "target");
  await ensurePrivateDir(dir);
  assert.equal((await lstat(dir)).mode & 0o777, 0o700);
  await chmod(dir, 0o755);
  await ensurePrivateDir(dir);
  assert.equal((await lstat(dir)).mode & 0o777, 0o700);
  await mkdir(target, { mode: 0o755 });
  await symlink(target, linked);
  await assert.rejects(ensurePrivateDir(linked), /Linked/);
  assert.equal((await lstat(target)).mode & 0o777, 0o755);
});

test("POSIX safe writes stay anchored to the opened parent and preserve unrelated temporary files", { skip: process.platform === "win32" }, async (t) => {
  const { writeSafeFile } = await import("../benchmarks/design-bench/fs-safe.mjs");
  for (const replaceParent of [false, true]) await t.test(replaceParent ? "parent" : "temp", async (t) => {
    const root = await realpath(await mkdtemp(join(tmpdir(), "bench-write-identity-")));
    t.after(() => rm(root, { recursive: true, force: true }));
    const parent = join(root, "parent");
    await mkdir(parent);
    let replacement;
    async function* swapWhileWriting() {
      let temp;
      for (let attempt = 0; !temp && attempt < 200; attempt++) {
        [temp] = await readdir(parent);
        if (!temp) await new Promise(resolve => setTimeout(resolve, 10));
      }
      assert.ok(temp, "writer must open its temporary file before committing");
      assert.match(temp, /^\.stage-/);
      replacement = join(parent, temp);
      assert.equal((await lstat(replacement)).mode & 0o777, 0o700);
      if (replaceParent) {
        await rename(parent, join(root, "original-parent"));
        await mkdir(parent);
      } else await rename(replacement, join(parent, "original-temp"));
      await writeFile(replacement, "replacement");
      yield "safe contents";
    }
    const destination = join(parent, "destination");
    if (replaceParent) {
      await writeSafeFile(destination, swapWhileWriting(), root);
      assert.equal(await readFile(join(root, "original-parent/destination"), "utf8"), "safe contents");
    } else {
      await writeSafeFile(destination, swapWhileWriting(), root);
      assert.equal(await readFile(destination, "utf8"), "safe contents");
    }
    assert.equal(await readFile(replacement, "utf8"), "replacement");
    assert.equal(existsSync(destination), !replaceParent);
  });
});

test("POSIX safe writes atomically replace binary PNG bytes and refuse unsafe entries", { skip: process.platform === "win32" }, async t => {
  const { writeSafeFile } = await import("../benchmarks/design-bench/fs-safe.mjs");
  const root = await realpath(await mkdtemp(join(tmpdir(), "bench-write-at-")));
  t.after(() => rm(root, { recursive: true, force: true }));
  const parent = join(root, "nested", "parent");
  await mkdir(parent, { recursive: true });
  const dest = join(parent, "image.png");
  await writeFile(dest, "old");
  const previous = await lstat(dest);
  const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=", "base64");
  await writeSafeFile(dest, png, root);
  assert.deepEqual(await readFile(dest), png);
  assert.notEqual((await lstat(dest)).ino, previous.ino);
  const symbolic = join(parent, "symlink"), hard = join(parent, "hardlink"), fifo = join(parent, "fifo");
  await symlink(dest, symbolic);
  await link(dest, hard);
  assert.equal(spawnSync("mkfifo", [fifo]).status, 0);
  for (const path of [symbolic, hard, fifo])
    await assert.rejects(writeSafeFile(path, png, root), /Linked or non-regular/);
  await symlink(join(root, "nested"), join(root, "alias"));
  await assert.rejects(writeSafeFile(join(root, "alias", "parent", "other.png"), png, root), /Linked or inaccessible/);
  assert.deepEqual(await readFile(dest), png);
  assert.deepEqual((await readdir(parent)).sort(), ["fifo", "hardlink", "image.png", "symlink"]);
});

test("provider version drains stderr and settles when an exited child holds its pipes open", { timeout: 4000 }, async (t) => {
  const previousCodex = process.env.PANDACODE_BENCH_CODEX;
  t.after(() => {
    if (previousCodex === undefined) delete process.env.PANDACODE_BENCH_CODEX;
    else process.env.PANDACODE_BENCH_CODEX = previousCodex;
  });
  process.env.PANDACODE_BENCH_CODEX = process.execPath;
  const child = Object.assign(new EventEmitter(), {
    stdout: new PassThrough(), stderr: new PassThrough(),
  });
  const version = await providerVersion("codex", () => {
    queueMicrotask(() => {
      assert.equal(child.stderr.readableFlowing, true);
      child.stderr.write(Buffer.alloc(128 * 1024));
      child.stdout.write("stub 1\n");
      child.emit("exit", 0);
    });
    return child;
  });
  assert.equal(version.providerVersion, "stub 1");
  assert.equal(child.stdout.destroyed, true);
  assert.equal(child.stderr.destroyed, true);
});

test("browser RSS samples reject malformed or missing values for the browser and its descendants", () => {
  const browser = { pid: 100, ppid: 1, rss: "120" };
  const descendant = { pid: 101, ppid: 100, rss: "20" };
  for (const rss of ["unknown", undefined, "", null, "-1", "1.2", "9007199254740992"]) {
    assert.throws(() => sampleBrowserRssBytes([{ ...browser, rss }], 100, 1024), /Invalid browser RSS sample/);
    assert.throws(() => sampleBrowserRssBytes([browser, { ...descendant, rss }], 100, 1024), /Invalid browser RSS sample/);
  }
  assert.equal(sampleBrowserRssBytes([browser, descendant, { pid: 102, ppid: 1 }], 100, 1024).rss, 140 * 1024);
});


test("workspace-relative writes refuse links at either design ancestor", { skip: process.platform === "win32" }, async t => {
  const { writeSafeFile } = await import("../benchmarks/design-bench/fs-safe.mjs");
  const root = await mkdtemp(join(tmpdir(), "bench-workspace-links-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const outside = join(root, "outside");
  await mkdir(join(outside, "design"), { recursive: true });
  for (const [linked, source, existing] of [
    [".pandacode", outside, join(outside, "design", "tokens.css")],
    [".pandacode/design", join(outside, "design"), join(outside, "design", "tokens.css")],
  ]) {
    const workspace = await mkdtemp(join(root, "workspace-"));
    await mkdir(dirname(join(workspace, linked)), { recursive: true });
    await symlink(source, join(workspace, linked));
    await writeFile(existing, "outside");
    await assert.rejects(writeSafeFile(join(workspace, ".pandacode", "design", "tokens.css"), "unsafe", workspace), /Linked or inaccessible/);
    assert.equal(await readFile(existing, "utf8"), "outside");
  }
});

test("feedback copies reject linked destinations and preserve outside bytes", async t => {
  const root = await mkdtemp(join(tmpdir(), "bench-feedback-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const workspace = join(root, "workspace"), feedback = join(workspace, "feedback");
  const board = { name: "board", theme: "light", screenshot: "source.png" };
  const target = join(root, "board-light.png");
  await mkdir(workspace);
  await writeFile(target, "original");
  await writeFile(join(root, board.screenshot), Buffer.from([255, 0, 1]));
  await symlink(root, feedback, "junction");
  await assert.rejects(benchmarkRunner.copyFeedbackImage(root, workspace, board));
  assert.equal(await readFile(target, "utf8"), "original");
  await rm(feedback);
  await mkdir(feedback);
  await symlink(target, join(feedback, "board-light.png"));
  await assert.rejects(benchmarkRunner.copyFeedbackImage(root, workspace, board));
  assert.equal(await readFile(target, "utf8"), "original");
});

test("browser group RSS counts reparented helpers and excludes other groups", () => {
  const rows = [
    { pid: 40, ppid: 1, pgid: 40, rss: "16" },
    { pid: 42, ppid: 1, pgid: 40, rss: "128" },
    { pid: 50, ppid: 1, pgid: 50, rss: "256" },
  ];
  assert.equal(sampleGroupRssBytes(rows, 40), 128 * 1024);
});

test("Chrome scores frame text clipping on each uncovered edge", { skip: browserSkip, timeout: 60000 }, async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-frame-edges-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const cases = [
    ["left", "fixed;left:-60px", 88],
    ["top", "fixed;top:-8px", 88],
    ["right", "fixed;right:-60px", 88],
    ["bottom", "fixed;bottom:-8px", 88],
    ["right", "absolute;right:-60px", 75],
    ["bottom", "absolute;top:6000px", 80],
  ];
  const names = cases.map((_, i) => i + ".html");
  for (const [i, [, position]] of cases.entries())
    await writeFile(join(dir, names[i]), `<!doctype html><meta name="artboard-width" content="390">
      <span id="sample" aria-hidden="true" style="position:${position};white-space:nowrap">Visible clipped text</span>`);
  const report = await auditDirectory({ dir, out: join(dir, "out"),
    task: { width: 390, artboards: names, themes: ["light"] } });
  for (const board of report.artboards) {
    const [edge, , score] = cases[names.indexOf(board.name)];
    const issue = board.layoutIssues.find(i => i.type === "frame-text-clip");
    assert.deepEqual(issue?.edges, [edge], board.name);
    assert.ok(board.metrics.layoutIntegrity < 100);
    assert.equal(board.metrics.layoutIntegrity, score, JSON.stringify(board.layoutIssues));
  }
});

test("fixed text cropped 60px at the root loses exactly one layout penalty", { timeout: 120_000, skip: browserSkip }, async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-root-clip-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const artboards = [];
  for (const overflow of ["hidden", "auto", "visible"]) {
    const name = overflow + ".html";
    artboards.push(name);
    await writeFile(join(dir, name), `<!doctype html><meta name="artboard-width" content="390">
      <style>html { overflow: ${overflow} } span { position: fixed; left: -60px }</style>
      <span>Visible clipped text</span>`);
  }
  const report = await auditDirectory({ dir, out: join(dir, "out"), task: { width: 390, artboards, themes: ["light"] } });
  for (const board of report.artboards) {
    assert.equal(board.metrics.layoutIntegrity, 88, board.name);
    assert.deepEqual(board.layoutIssues.map(issue => issue.type), [board.name === "hidden.html" ? "clipped-text" : "frame-text-clip"]);
  }
});

test("standalone audit validates tokens.json even with a stylesheet present", async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-invalid-tokens-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await writeFile(join(dir, "tokens.css"), ":root { --color-bg: red }");
  for (const [source, error] of [["\ufeff{}", SyntaxError], ["{", SyntaxError], ["{}", /token categories must be objects/]]) {
    await writeFile(join(dir, "tokens.json"), source);
    await assert.rejects(auditDirectory({ dir, out: join(dir, "out"), task: {} }), error);
  }
});

test("standalone rendering compiles tokens.json over stale CSS", { timeout: 60_000, skip: browserSkip }, async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-render-tokens-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const tokens = JSON.parse((await mockFiles(tasks[0], "after", "generate"))["tokens.json"]);
  tokens.colors.light.canvas = "#123456";
  await writeFile(join(dir, "tokens.json"), JSON.stringify(tokens));
  await writeFile(join(dir, "tokens.css"), ":root { --color-canvas: red }");
  await writeFile(join(dir, "test.html"), '<meta name="artboard-width" content="390"><style>body{background:var(--color-canvas)}</style><p>Test</p>');
  await auditDirectory({ dir, out: join(dir, "out"), task: { artboards: ["test.html"], themes: ["light"], width: 390 } });
  const image = decodePng(await readFile(join(dir, "out/test-light.png")));
  assert.deepEqual([...image.pixels.subarray(0, 3)], [0x12, 0x34, 0x56]);
});

test("standalone audit captures the selected palette over an authored body theme", { timeout: 120_000, skip: browserSkip }, async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-body-theme-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await writeFile(join(dir, "tokens.css"), `
    [data-theme="light"] { --color-canvas: #f0e0d0 }
    [data-theme="dark"] { --color-canvas: #123456 }
  `);
  await writeFile(join(dir, "test.html"), `<!doctype html><html><head>
    <meta name="artboard-width" content="390">
    <style>body { background: var(--color-canvas) }</style>
    </head><body data-theme="dark"><p>Test</p></body></html>`);

  const out = join(dir, "out");
  await auditDirectory({ dir, out, task: { artboards: ["test.html"], themes: ["light", "dark"], width: 390 } });
  for (const [theme, expected] of [["light", [0xf0, 0xe0, 0xd0]], ["dark", [0x12, 0x34, 0x56]]]) {
    const { pixels } = decodePng(await readFile(join(out, `test-${theme}.png`)));
    assert.deepEqual([...pixels.subarray(0, 3)], expected, `${theme} capture background`);
  }
});

test("Chrome scores text clipped by the body boundary", { timeout: 60_000, skip: browserSkip }, async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-body-clip-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await writeFile(join(dir, "test.html"), `<!doctype html><style>
    html { overflow: hidden } body { height: 100px; overflow: hidden; margin: 0 }
    p { padding-top: 92px; margin: 0 }
  </style><p>Clipped text</p>`);
  const { artboards: [board] } = await auditDirectory({ dir, out: join(dir, "out"),
    task: { width: 390, artboards: ["test.html"], themes: ["light"] } });
  assert.ok(board.layoutIssues.some(issue => issue.selector === "body" && issue.type === "vertical-text-clip"));
  assert.ok(board.metrics.layoutIntegrity < 100);
});

test("standalone audit rejects a 262145-byte system.md", async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-system-limit-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await writeFile(join(dir, "test.html"), "<p>Test</p>");
  await writeFile(join(dir, "system.md"), Buffer.alloc(262145, 97));
  await assert.rejects(auditDirectory({ dir, out: join(dir, "out"),
    task: { width: 390, artboards: ["test.html"], themes: ["light"] } }), /byte limit exceeded/i);
});

test("Chrome keeps fully visible scaled component text at full layout integrity", { timeout: 60_000, skip: browserSkip }, async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-scaled-clip-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await writeFile(join(dir, "test.html"), `<meta name="artboard-width" content="390"><style>
    p { width:120px; height:24px; transform:scale(2); transform-origin:top left;
        overflow:hidden; border:2px solid; font:16px/24px monospace; }
    </style><p>Visible text</p>`);
  const report = await auditDirectory({ dir, out: join(dir, "out"),
    task: { width: 390, artboards: ["test.html"], themes: ["light"] } });
  assert.deepEqual(report.artboards[0].layoutIssues, []);
  assert.equal(report.artboards[0].metrics.layoutIntegrity, 100);
});

test("Chrome penalizes a wrapped paragraph clipped within a component", { skip: browserSkip, timeout: 60000 }, async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-text-clip-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const content = "One two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen.";
  const html = `<!doctype html><meta name="artboard-width" content="1280"><style>
    p { width: 100px; line-height: 20px; margin: 0; }
    #clipped, [aria-hidden], .sr, .ellipsis, textarea { height: 20px; overflow: hidden; }
    .ellipsis { width: 50px; white-space: nowrap; text-overflow: ellipsis; }
    #short { height: 4px; font-size: 32px; }
    #clipped span { display: block; overflow: hidden; }
    .sr { width: 1px; height: 1px; position: absolute; }
  </style><p id="clipped"><span>${content}</span></p>
  <div id="top" style="position:relative;height:40px;overflow:hidden"><strong style="position:absolute;top:-18px">Title</strong></div>
  <p aria-hidden="true" id="banner">${content}</p><p class="sr">${content}</p>
  <p id="offscreen" style="position:absolute;left:-150px">Outside</p>
  <p class="ellipsis">${content}</p><p class="ellipsis" id="short">A long line</p><textarea>${content}</textarea>`;
  await writeFile(join(dir, "test.html"), html);
  const report = await auditDirectory({ dir, out: join(dir, "out"),
    task: { width: 1280, artboards: ["test.html"], themes: ["light"] } });
  const [board] = report.artboards;
  const clips = board.layoutIssues.filter(issue => issue.type === "vertical-text-clip");
  assert.deepEqual(clips.map(issue => issue.selector), ["#clipped", "#top", "#banner", "#short"]);
  assert.ok(clips[0].pixels >= 80);
  assert.deepEqual(board.layoutIssues.filter(i => i.type !== "vertical-text-clip").map(i => [i.type, i.selector]),
    [["frame-text-clip", "#offscreen"]]);
  assert.ok(board.metrics.layoutIntegrity < 100);
});

test("graceful browser close kills a reparented helper that ignores SIGTERM", {
  skip: process.platform === "win32" || browserSkip, timeout: 60000,
}, async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-group-close-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const executable = process.env.PANDACODE_TEST_CHROME;
  const launcher = join(dir, "chrome");
  const chromeBin = resolveChromeExecutable();
  const quotedChrome = `'${chromeBin.replace(/'/g, "'\\''")}'`;
  // The intermediate shell exits immediately. Chrome never owns the sleeper.
  await writeFile(launcher, `#!/bin/sh
/bin/sh -c 'trap "" TERM; sleep 120 </dev/null >/dev/null 2>&1 3>&- 4>&- & echo $! > "$1"' sh "$0.pid"
exec ${quotedChrome} "$@"
`, { mode: 0o700 });
  process.env.PANDACODE_TEST_CHROME = launcher;
  let browser;
  try { browser = await launchBrowser(); }
  finally {
    if (executable === undefined) delete process.env.PANDACODE_TEST_CHROME;
    else process.env.PANDACODE_TEST_CHROME = executable;
  }
  t.after(() => browser.close());
  const helper = Number(await readFile(launcher + ".pid", "utf8"));
  const ps = spawnSync("ps", ["-o", "ppid=,pgid=", "-p", String(helper)], { encoding: "utf8" });
  assert.equal(ps.status, 0);
  const [parent, group] = ps.stdout.trim().split(/\s+/).map(Number);
  if (process.platform === "darwin") assert.equal(parent, 1);
  assert.notEqual(parent, group);
  assert.notEqual(group, helper);
  process.kill(helper, "SIGTERM");
  await new Promise(resolve => setTimeout(resolve, 100));
  assert.doesNotThrow(() => process.kill(helper, 0));
  await browser.close();
  assert.throws(() => process.kill(helper, 0), { code: "ESRCH" });
});

test("audit rejects malformed UTF-8 design files before opening a page", async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-invalid-design-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  for (const name of ["board.html", "tokens.css", "tokens.json", "system.md", "comments.json"]) {
    await writeFile(join(dir, name), Buffer.from([0xff]));
    await assert.rejects(auditDirectory({ dir, out: join(dir, "out"), browser: {},
      task: { themes: ["light"], artboards: ["board.html"] } }), error =>
      error.message.includes(name) && error.message.includes("UTF-8"));
    await rm(join(dir, name));
  }
});

test("Chromium close rejects when the final group check finds a survivor", async () => {
  const child = new EventEmitter();
  const browser = ownBrowserServer({ async close() {} }, {
    process: () => child,
    async close() { child.emit("exit"); },
    async verifyEmpty() { throw new Error("group still populated"); },
  });
  await assert.rejects(browser.close(), /Chromium teardown failed: group still populated/);
});

test("Chromium teardown rejects failed kill and missing exit", async () => {
  for (const fails of [false, true]) {
    const child = new EventEmitter();
    const browser = ownBrowserServer({ async close() {} }, {
      process: () => child, async close() {}, async kill() { if (fails) throw new Error("kill refused"); },
    }, 15);
    await assert.rejects(browser.close(), fails ? /Chromium teardown failed: kill refused/ : /Chromium teardown failed: Browser cleanup timed out/);
  }
});

test("failed version probes invalidate report provenance", async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-version-error-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const cli = join(dir, "version-cli");
  await writeFile(cli, '#!/bin/sh\necho "update required" >&2\nexit 7\n', { mode: 0o700 });
  const previous = process.env.PANDACODE_BENCH_CODEX;
  t.after(() => {
    if (previous === undefined) delete process.env.PANDACODE_BENCH_CODEX;
    else process.env.PANDACODE_BENCH_CODEX = previous;
  });
  process.env.PANDACODE_BENCH_CODEX = cli;
  const probe = await providerVersion("codex");
  assert.deepEqual(probe, { providerVersion: null, providerVersionError: "exit 7: update required" });
  await reportFixture(dir);
  const before = join(dir, "before.json"), summary = JSON.parse(await readFile(before));
  for (const version of [null, "stale 1"]) {
    await writeFile(before, JSON.stringify({ ...summary, ...probe, providerVersion: version }));
    await assert.rejects(generateReport(before, join(dir, "after.json"), dir), /Provider version/);
  }
});


function insertPngChunk(png, type, payload) {
  const chunk = Buffer.alloc(payload.length + 12);
  chunk.writeUInt32BE(payload.length);
  chunk.write(type, 4, "ascii");
  payload.copy(chunk, 8);
  chunk.writeUInt32BE(crc32(chunk.subarray(4, -4)), chunk.length - 4);
  return Buffer.concat([png.subarray(0, 33), chunk, png.subarray(33)]);
}

test("report labels dimension mismatches and rejects animated or truncated PNGs", async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-static-report-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await reportFixture(dir);
  const before = join(dir, "before.json"), after = join(dir, "after.json"), out = join(dir, "out");
  const summary = JSON.parse(await readFile(before));
  summary.runs[0].audit.revision = { commentPassRate: 100, unintendedRegressions: [],
    regressionFree: false, pixelComparisons: [{ changedPixels: null }] };
  await writeFile(before, JSON.stringify(summary));
  await generateReport(before, after, out);
  assert.match(await readFile(join(out, "comparison.md"), "utf8"), /outside-pin pixels unmeasured \\\(dimension mismatch\\\)/);
  const path = join(dir, "before.png"), png = await readFile(path);
  const control = Buffer.alloc(8);
  control.writeUInt32BE(1);
  await writeFile(path, insertPngChunk(png, "acTL", control));
  await assert.rejects(generateReport(before, after, out), /animated PNG/i);
  await writeFile(path, png.subarray(0, -1));
  await assert.rejects(generateReport(before, after, out), /truncated PNG/i);
});

test("compiled repo mock resolves the fixture styles in both Chrome arms", { timeout: 60_000, skip: browserSkip }, async t => {
  const browser = await launchFixtureBrowser();
  t.after(() => browser.close());
  const task = tasks.find(t => t.id === "repo-matched-panel");
  const page = await browser.newPage();
  for (const arm of ["before", "after"]) {
    const files = await mockFiles(task, arm, "generate");
    await page.setContent(files[task.artboards[0]]);
    if (arm === "after") await page.addStyleTag({ content: compileTokensCss(JSON.parse(files["tokens.json"])) });
    for (const [theme, bg, rgb] of [["light", "#ffffff", "rgb(255, 255, 255)"], ["dark", "#151515", "rgb(21, 21, 21)"]]) {
      const styles = await page.evaluate(theme => {
        document.documentElement.dataset.theme = theme;
        const body = getComputedStyle(document.body);
        return [body.getPropertyValue("--bg").trim(), body.backgroundColor, getComputedStyle(document.querySelector("article")).borderRadius];
      }, theme);
      assert.deepEqual(styles, [bg, rgb, "16px"], arm + " " + theme);
    }
  }
});

test("POSIX writer detects destination substitution immediately after rename", { skip: process.platform === "win32" }, async t => {
  const root = await realpath(await mkdtemp(join(tmpdir(), "bench-publish-")));
  t.after(() => rm(root, { recursive: true, force: true }));
  const { POSIX_WRITE_AT_SCRIPT } = await import("../benchmarks/design-bench/fs-safe.mjs");
  const substitute = `
import os
rename = os.rename
def substitute(src, dst, *, src_dir_fd, dst_dir_fd):
    rename(src, dst, src_dir_fd=src_dir_fd, dst_dir_fd=dst_dir_fd)
    os.unlink(dst, dir_fd=dst_dir_fd)
    os.close(os.open(dst, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600, dir_fd=dst_dir_fd))
os.rename = substitute
`;
  const run = spawnSync("python3", ["-I", "-c", substitute + POSIX_WRITE_AT_SCRIPT, root, join(root, "out")],
    { input: Buffer.alloc(4) });
  assert.notEqual(run.status, 0);
  assert.match(run.stderr.toString(), /Published file identity changed/);
  assert.deepEqual(await readdir(root), ["out"]);
});

test("phase snapshots remove deleted files and account for their bytes", async t => {
  const root = await realpath(await mkdtemp(join(tmpdir(), "bench-phase-")));
  t.after(() => rm(root, { recursive: true, force: true }));
  const workspace = join(root, "source"), base = join(root, "phase");
  await mkdir(workspace);
  await mkdir(base);
  const obsolete = join(workspace, "old.txt");
  await writeFile(obsolete, "gone");
  const prior = await benchmarkRunner.snapshotWorkspace(workspace, base, root);
  await rm(obsolete);
  await writeFile(join(workspace, "current.txt"), "new");
  await benchmarkRunner.snapshotWorkspace(workspace, base, root, prior);
  assert.deepEqual(await readdir(join(base, "workspace")), ["current.txt"]);
  assert.equal(benchmarkRunner.changedBytes([{ name: "old.txt", bytes: Buffer.from("gone") }],
    [{ name: "current.txt", bytes: Buffer.from("new") }]), 7);
});

test("canonical tokens discard unknown top-level fields", async t => {
  const workspace = await mkdtemp(join(tmpdir(), "bench-token-fields-"));
  t.after(() => rm(workspace, { recursive: true, force: true }));
  const dir = join(workspace, ".pandacode/design");
  await mkdir(dir, { recursive: true });
  const path = join(dir, "tokens.json");
  const tokens = { name: "Test", version: 1, fonts: { display: "serif", body: "serif", mono: "monospace" },
    colors: { light: {}, dark: {} }, space: {}, radius: {}, shadow: {}, typeScale: {} };
  await writeFile(path, JSON.stringify({ ...tokens, unknown: 1, extra: {} }));
  await compileWorkspaceTokens(workspace);
  assert.deepEqual(JSON.parse(await readFile(path)), tokens);
});

test("Windows optional reads distinguish absent leaves from unsafe inputs and launcher failures", async t => {
  const { windowsReadError, buildWindowsSafeReadScript } = await import("../benchmarks/design-bench/fs-safe.mjs");
  assert.equal(windowsReadError({ code: 44 }, "tokens.json").code, "ENOENT");
  for (const code of [1, 2, 3, "ENOENT"])
    assert.notEqual(windowsReadError({ code }, "tokens.json").code, "ENOENT");
  const script = buildWindowsSafeReadScript();
  assert.match(script, /FileNotFoundException\("PANDACODE_ENOENT"\)/);
  assert.match(script, /PANDACODE_ENOENT'\) \{ exit 44/);
  const root = await mkdtemp(join(tmpdir(), "bench-optional-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const board = "minimal.html";
  await writeFile(join(root, board), "<h1>Baseline</h1>");
  let reachedBrowser = false;
  const browser = {
    newContext() {
      reachedBrowser = true;
      throw new Error("Reached browser");
    },
  };
  await assert.rejects(
    auditDirectory({
      dir: root,
      out: join(root, "out"),
      browser,
      task: { artboards: [board], themes: ["light"], width: 390 },
    }),
    /Reached browser/,
  );
  assert.equal(reachedBrowser, true);
  // A non-regular optional leaf (e.g. a directory posing as tokens.json) must fail before rendering, not be skipped as ENOENT.
  reachedBrowser = false;
  await mkdir(join(root, "tokens.json"));
  await assert.rejects(
    auditDirectory({
      dir: root,
      out: join(root, "out-unsafe"),
      browser,
      task: { artboards: [board], themes: ["light"], width: 390 },
    }),
    (error) => error.code !== "ENOENT" && !/Reached browser/.test(error.message),
  );
  assert.equal(reachedBrowser, false);
});

test("report keeps the original PNG when a summary ancestor moves after pinning", async t => {
  const root = await mkdtemp(join(tmpdir(), "bench-report-pin-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const parent = join(root, "inputs"), armDir = join(parent, "run");
  const redirect = join(root, "redirect"), other = join(root, "other");
  for (const dir of [armDir, join(redirect, "run"), other]) {
    await mkdir(dir, { recursive: true });
    await reportFixture(dir);
  }
  const original = await readFile(join(armDir, "before.png"));
  const redirected = insertPngChunk(original, "tEXt", Buffer.from("marker\0redirected"));
  await writeFile(join(redirect, "run/before.png"), redirected);
  const report = () => generateReport(join(armDir, "before.json"), join(other, "after.json"), join(root, "out"));
  const moved = join(root, "moved");
  await rename(parent, moved);
  await symlink(redirect, parent, "dir");
  await assert.rejects(report(), /Linked|reparse|directory/i);
  await rm(parent);
  await rename(moved, parent);
  if (process.platform === "win32") return; // Open directory handles deny this rename on Windows.
  const parse = JSON.parse;
  let swapped = false;
  t.mock.method(JSON, "parse", function (text, ...args) {
    const value = parse(text, ...args);
    if (!swapped && value?.runId === "before") {
      renameSync(parent, moved);
      symlinkSync(redirect, parent);
      swapped = true;
    }
    return value;
  });
  await report();
  assert.ok(swapped);
  const html = await readFile(join(root, "out/gallery.html"), "utf8");
  assert.ok(html.includes(original.toString("base64")));
  assert.ok(!html.includes(redirected.toString("base64")));
  for (const [, alt] of html.matchAll(/<img [^>]*? alt="([^"]+)"/g)) {
    assert.match(alt, /^Variant [AB] — .*light artboard$/);
    assert.doesNotMatch(alt, /before|after|tokens/i);
  }
});

test("private directories reject an intermediate link before creating or chmodding children", async t => {
  const { ensurePrivateDir } = await import("../benchmarks/design-bench/fs-safe.mjs");
  const dir = await mkdtemp(join(tmpdir(), "bench-private-ancestor-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const target = join(dir, "target"), linkPath = join(dir, "alias");
  await mkdir(target);
  const existing = join(target, "existing");
  await mkdir(existing);
  if (process.platform !== "win32") await chmod(existing, 0o755);
  const mode = (await lstat(existing)).mode;
  const targetMode = (await lstat(target)).mode;
  await symlink(target, linkPath, process.platform === "win32" ? "junction" : "dir");
  for (const preserveExisting of [true, false]) {
    await assert.rejects(ensurePrivateDir(join(linkPath, "existing"), { preserveExisting }));
    await assert.rejects(ensurePrivateDir(join(linkPath, "new", "leaf"), { preserveExisting }));
  }
  assert.deepEqual(await readdir(target), ["existing"]);
  assert.equal((await lstat(existing)).mode, mode);
  assert.equal((await lstat(target)).mode, targetMode);
  await ensurePrivateDir(existing, { preserveExisting: true });
  assert.equal((await lstat(existing)).mode, mode);
});

test("Chrome scores heading descendants, out-of-flow text and visible placeholders", { timeout: 120_000, skip: browserSkip }, async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-text-craft-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const boards = {
    plain: "<h1>Title</h1><p>Body text</p>",
    wrapped: "<h1><span>Title</span></h1><p>Body text</p>",
    fixed: '<section><span style="position:fixed;left:150px">Visible</span></section>',
    absolute: '<section><span style="position:absolute;left:150px">Visible</span></section>',
    fixedFrame: '<section><span style="position:fixed;left:-24px">Outside the frame</span></section>',
    fixedContained: '<section style="transform:translateX(1px)"><span style="position:fixed;left:150px">Clipped</span></section>',
    absoluteContained: '<section style="position:relative"><span style="position:absolute;left:150px">Clipped</span></section>',
    placeholder: '<input placeholder="White on white"><textarea placeholder="Faint text"></textarea><input value="Entered" placeholder="Unused">',
  };
  const names = Object.keys(boards).map(key => key + ".html");
  for (const [key, markup] of Object.entries(boards)) {
    await writeFile(join(dir, key + ".html"), `<!doctype html><meta name="artboard-width" content="800">
      <style>body{font:16px/1.5 sans-serif}section{width:48px;height:40px;overflow:hidden}
      input,textarea{background:white;color:black}input::placeholder{color:white}
      textarea::placeholder{color:black;opacity:.1}</style>${markup}`);
  }
  const report = await auditDirectory({ dir, out: join(dir, "out"), task: { width: 800, artboards: names, themes: ["light"] } });
  const board = key => report.artboards.find(b => b.name === key + ".html");
  for (const key of ["plain", "wrapped"]) assert.equal(board(key).metrics.typographyCraft, 100, key);
  for (const key of ["fixed", "absolute"]) assert.equal(board(key).metrics.layoutIntegrity, 100, key);
  assert.deepEqual(board("fixedFrame").layoutIssues.map(i => i.type), ["frame-text-clip"]);
  for (const key of ["fixedContained", "absoluteContained"])
    assert.ok(board(key).layoutIssues.some(i => i.type === "clipped-text"), key);
  assert.deepEqual(board("placeholder").contrastFailures.map(f => f.text), ["White on white", "Faint text"]);
  assert.equal(board("placeholder").contrastFailures[0].ratio, 1);
});

test("repo fidelity measures component usage independently of pasted fixture aliases", { timeout: 120_000, skip: browserSkip }, async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-repo-usage-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const task = tasks.find(task => task.id === "repo-matched-panel");
  const fixture = await readFile(new URL("../benchmarks/design-bench/fixtures/" + task.fixture, import.meta.url), "utf8");
  const good = "background:var(--ds-card);border-radius:var(--ds-radius-card);font-size:var(--ds-text-body)";
  const bad = "background:#ff00ff;border-radius:35px;font:36px Georgia";
  for (const [name, declarations, count, adherence] of [["good", good, 4, 100], ["bad", bad, 1, 25]]) {
    const board = name + ".html", input = join(dir, name);
    await mkdir(input);
    await writeFile(join(input, board), `<!doctype html><style>${fixture}
      article{--unused:var(--unknown-alias)}</style><article style="color:var(--text);${declarations}">Panel</article>`);
    const report = await auditDirectory({ dir: input, out: join(input, "out"), task: { ...task, artboards: [board] } });
    assert.ok(name === "good" ? report.repoTokenFidelity >= 90 : report.repoTokenFidelity < 50, name);
    const e = report.repoTokenEvidence;
    assert.equal(e.definitionsMatched, e.definitionsChecked);
    assert.ok(e.definitionsChecked > 0);
    assert.equal(e.componentReferences, count);
    assert.equal(e.componentTokenAdherence, adherence);
    assert.deepEqual(e.unknownReferences, []);
  }
});

test("Chrome bounds overlap checks per parent and across the page", { timeout: 60_000, skip: browserSkip }, async t => {
  const browser = await launchFixtureBrowser();
  t.after(() => browser.close());
  const page = await browser.newPage();
  const tiles = n => '<i style="position:absolute;width:20px;height:20px"></i>'.repeat(n);
  const issues = async markup => {
    await page.setContent(markup);
    return (await page.evaluate(collectDom)).issues.filter(i => i.type === "sibling-overlap");
  };
  const siblings = await issues('<div style="height:25px">' + tiles(129) + '</div>');
  assert.equal(siblings.length, 8000);
  assert.ok(siblings.every(i => !i.other.endsWith("nth-of-type(129)")));
  // The two parent boxes use one comparison. Their children exhaust the rest.
  const groups = await issues(('<div style="position:relative;height:25px">' + tiles(100) + '</div>').repeat(2));
  assert.equal(groups.length, 7999);
});

test("report rejects deeply nested and wide summaries with explicit limits", async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-report-tree-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await reportFixture(dir);
  const before = join(dir, "before.json");
  const summary = await readFile(before, "utf8");
  for (const [extra, error] of [["[".repeat(12000) + "0" + "]".repeat(12000), /Report depth limit/],
    [JSON.stringify(Array(100000).fill(0)), /Report node limit/]]) {
    await writeFile(before, summary.replace('"task":', '"extra":' + extra + ',"task":'));
    await assert.rejects(generateReport(before, join(dir, "after.json"), join(dir, "out")), error);
    assert.equal(existsSync(join(dir, "out")), false);
  }
});

test("case-distinct artboards have unique screenshot stems on case-insensitive volumes", () => {
  const hash = name => createHash("sha256").update(name).digest("hex").slice(0, 8);
  const reserved = `home-${hash("Home.html")}`;
  const names = ["About.html", "Home.html", "home.html", `${reserved}.html`].sort();
  const stems = artboardScreenshotStems(names);
  assert.equal(stems.get("About.html"), "About");
  assert.equal(stems.get(`${reserved}.html`), reserved);
  assert.equal(stems.get("Home.html"), `Home-${hash("Home.html")}-2`);
  assert.equal(stems.get("home.html"), `home-${hash("home.html")}`);
  const files = [...stems.values()].map(stem => `${stem.toLowerCase()}-light.png`);
  assert.equal(new Set(files).size, names.length);
});

test("audit publishes separate screenshots for case-distinct artboards", { timeout: 120_000, skip: browserSkip }, async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-case-distinct-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const boards = { "Home.html": "red", "home.html": "blue", "about.html": "green" };
  for (const [name, color] of Object.entries(boards)) {
    try {
      await writeFile(join(dir, name), `<body style="background:${color}">`, { flag: "wx" });
    } catch (error) {
      if (error.code !== "EEXIST") throw error;
      t.skip("Case-distinct input files require a case-sensitive filesystem");
      return;
    }
  }

  const out = join(dir, "out");
  const task = { width: 200, artboards: Object.keys(boards), themes: ["light", "dark"] };
  const report = await auditDirectory({ dir, out, task });
  assert.deepEqual(JSON.parse(await readFile(join(out, "audit.json"), "utf8")).artboards, report.artboards);
  const screenshots = report.artboards.map(board => board.screenshot);
  assert.equal(screenshots.length, 6);
  assert.equal(new Set(screenshots.map(name => name.toLowerCase())).size, screenshots.length);
  assert.deepEqual((await readdir(out)).sort(), [...screenshots, "audit.json"].sort());
  assert.deepEqual(report.artboards.filter(board => board.name === "about.html").map(board => board.screenshot),
    ["about-light.png", "about-dark.png"]);
  const light = report.artboards.filter(board => board.theme === "light" && board.name.toLowerCase() === "home.html");
  const [upper, lower] = await Promise.all(light.map(board => readFile(join(out, board.screenshot))));
  assert.notDeepEqual(upper, lower);
});

test("audit enforces individual and cumulative PNG byte limits before publication", { timeout: 120_000, skip: browserSkip }, async t => {
  const dir = await mkdtemp(join(tmpdir(), "bench-audit-bytes-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const chrome = await launchFixtureBrowser();
  t.after(() => chrome.close());
  const max = 16 * 1024 * 1024;
  const bytes = Buffer.alloc(max + 1);
  let length = bytes.length;
  const browser = { async newContext(options) {
    const context = await chrome.newContext(options);
    const newPage = context.newPage.bind(context);
    context.newPage = async () => {
      const page = await newPage();
      page.screenshot = async () => bytes.subarray(0, length);
      return page;
    };
    return context;
  } };
  const artboards = Array.from({ length: 5 }, (_, i) => i + ".html");
  for (const board of artboards) await writeFile(join(dir, board), "<p>Sample</p>");
  const out = join(dir, "out");
  const audit = () => auditDirectory({ dir, out, browser, maxMemoryBytes: null, task: { artboards, themes: ["light"] } });
  await assert.rejects(audit(), /PNG byte limit exceeded/);
  assert.deepEqual(await readdir(out), []);
  length = max;
  await assert.rejects(audit(), /Aggregate audit screenshot byte limit exceeded/);
  assert.deepEqual((await readdir(out)).sort(), ["0-light.png", "1-light.png", "2-light.png", "3-light.png"]);
});

// Benchmark boards must be rendered as the exact document Studio and pandacode_design_screenshot render.
// Use the static 1×1 raster fixtures from src-tauri/src/design_screenshot/tests.rs.
const RASTER_DATA_URLS = {
  "png": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC",
  "jpeg": "data:image/jpeg;base64,/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/2wBDAQkJCQwLDBgNDRgyIRwhMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjL/wAARCAABAAEDASIAAhEBAxEB/8QAFQABAQAAAAAAAAAAAAAAAAAAAAb/xAAUEAEAAAAAAAAAAAAAAAAAAAAA/8QAFQEBAQAAAAAAAAAAAAAAAAAABgf/xAAUEQEAAAAAAAAAAAAAAAAAAAAA/9oADAMBAAIRAxEAPwCLAGVxf//Z",
  "gif": "data:image/gif;base64,R0lGODdhAQABAIEAAP8AAAAAAAAAAAAAACwAAAAAAQABAAAIBAABBAQAOw==",
  "webp": "data:image/webp;base64,UklGRjwAAABXRUJQVlA4IDAAAADQAQCdASoBAAEAAUAmJaACdLoB+AADsAD+8ut//NgVzXPv9//S4P0uD9Lg/9KQAAA=",
  "bmp": "data:image/bmp;base64,Qk06AAAAAAAAADYAAAAoAAAAAQAAAAEAAAABABgAAAAAAAQAAADEDgAAxA4AAAAAAAAAAAAAAAD/AA==",
  "x-icon": "data:image/x-icon;base64,AAABAAEAAQEAAAAAIABFAAAAFgAAAIlQTkcNChoKAAAADUlIRFIAAAABAAAAAQgCAAAAkHdT3gAAAAxJREFUeJxj+M/AAAADAQEAyf6S7wAAAABJRU5ErkJggg==",
  "avif": "data:image/avif;base64,AAAAIGZ0eXBhdmlmAAAAAGF2aWZtaWYxbWlhZk1BMUIAAADrbWV0YQAAAAAAAAAhaGRscgAAAAAAAAAAcGljdAAAAAAAAAAAAAAAAAAAAAAOcGl0bQAAAAAAAQAAAB5pbG9jAAAAAEQAAAEAAQAAAAEAAAETAAAAKAAAAChpaW5mAAAAAAABAAAAGmluZmUCAAAAAAEAAGF2MDFDb2xvcgAAAABqaXBycAAAAEtpcGNvAAAAFGlzcGUAAAAAAAAAAQAAAAEAAAAQcGl4aQAAAAADCAgIAAAADGF2MUOBAAwAAAAAE2NvbHJuY2x4AAEADQAGgAAAABdpcG1hAAAAAAAAAAEAAQQBAoMEAAAAMG1kYXQSAAoIGAAGiAhoNCAyGhTHh4ZlAgggnkAAAJBLsrmsZEBiFja8FSJv",
};
const PNG_DATA_URL = RASTER_DATA_URLS.png;
const rasterBytes = (mime) => Buffer.from(RASTER_DATA_URLS[mime].split(',')[1], 'base64');
const rasterUrl = (mime, bytes) => `data:image/${mime};base64,${bytes.toString('base64')}`;
const fontUrl = (mime, bytes) => `data:font/${mime};base64,${bytes.toString('base64')}`;

function bmpFixture({ width = 1, height = 1, depth = 24, compression = 0, colors = 0, imageLen = 0, maskLen, dataStart, payload }) {
  const effectiveColors = colors === 0 && depth <= 8 ? 1 << depth : colors;
  const resolvedMaskLen = maskLen ?? (compression === 3 ? 12 : compression === 6 ? 16 : 0);
  const resolvedDataStart = dataStart ?? (40 + resolvedMaskLen + effectiveColors * 4);
  const pixelBytes = payload ?? Buffer.alloc(
    compression === 1 || compression === 2 ? Math.max(imageLen, 0) : Math.ceil((width * depth) / 32) * 4 * height,
  );
  const bytes = Buffer.alloc(14 + resolvedDataStart + pixelBytes.length);
  bytes.write('BM', 0, 'ascii');
  bytes.writeUInt32LE(bytes.length, 2);
  bytes.writeUInt32LE(14 + resolvedDataStart, 10);
  bytes.writeUInt32LE(40, 14);
  bytes.writeInt32LE(width, 18);
  bytes.writeInt32LE(height, 22);
  bytes.writeUInt16LE(1, 26);
  bytes.writeUInt16LE(depth, 28);
  bytes.writeUInt32LE(compression, 30);
  bytes.writeUInt32LE(imageLen, 34);
  bytes.writeUInt32LE(colors, 46);
  pixelBytes.copy(bytes, 14 + resolvedDataStart);
  return bytes;
}

function icoDibFixture({ width = 1, height = 1, depth = 24, compression = 0, colors = 0, includeMask = false }) {
  const effectiveColors = colors === 0 && depth <= 8 ? 1 << depth : colors;
  const maskLen = compression === 3 ? 12 : compression === 6 ? 16 : 0;
  const dataStart = 40 + maskLen + effectiveColors * 4;
  const colorRows = Math.ceil((width * depth) / 32) * 4 * height;
  const andMaskRows = includeMask ? Math.ceil(width / 32) * 4 * height : 0;
  const frame = Buffer.alloc(dataStart + colorRows + andMaskRows);
  frame.writeUInt32LE(40, 0);
  frame.writeInt32LE(width, 4);
  frame.writeInt32LE(height * 2, 8);
  frame.writeUInt16LE(1, 12);
  frame.writeUInt16LE(depth, 14);
  frame.writeUInt32LE(compression, 16);
  frame.writeUInt32LE(colors, 32);
  const ico = Buffer.alloc(22 + frame.length);
  ico.writeUInt32BE(0x00000100, 0);
  ico.writeUInt16LE(1, 4);
  ico[6] = width === 256 ? 0 : width;
  ico[7] = height === 256 ? 0 : height;
  ico.writeUInt32LE(frame.length, 14);
  ico.writeUInt32LE(22, 18);
  frame.copy(ico, 22);
  return ico;
}

const VND_ICO_DATA_URL = RASTER_DATA_URLS['x-icon'].replace('image/x-icon', 'image/vnd.microsoft.icon');
const BMP_RLE8_URL = rasterUrl('bmp', bmpFixture({ width: 2, height: 2, depth: 8, compression: 1, colors: 2, imageLen: 4, payload: Buffer.from([2, 0, 0, 1]) }));
const BMP_RLE4_URL = rasterUrl('bmp', bmpFixture({ width: 2, height: 2, depth: 4, compression: 2, colors: 2, imageLen: 4, payload: Buffer.from([2, 0, 0, 1]) }));
const BMP_ALPHABITFIELDS_URL = rasterUrl('bmp', bmpFixture({ width: 1, height: 1, depth: 32, compression: 6 }));
const ICO_24BIT_NO_MASK_URL = rasterUrl('x-icon', icoDibFixture({ width: 1, height: 1, depth: 24, compression: 0, includeMask: false }));
const ICO_24BIT_VND_NO_MASK_URL = rasterUrl('vnd.microsoft.icon', icoDibFixture({ width: 1, height: 1, depth: 24, compression: 0, includeMask: false }));
const GIF_EMPTY_SUBBLOCK_URL = rasterUrl('gif', Buffer.from([
  0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 1, 0, 1, 0, 0, 0, 0,
  0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 0, 0x3b,
]));
function webpFromChunks(chunks) {
  const body = Buffer.concat([Buffer.from('WEBP'), ...chunks]);
  const header = Buffer.alloc(8);
  header.write('RIFF', 0, 'ascii');
  header.writeUInt32LE(body.length, 4);
  return Buffer.concat([header, body]);
}
const WEBP_VP8_CHUNK = rasterBytes('webp').subarray(12);
const webpVp8xChunk = (flags) => Buffer.from([...Buffer.from('VP8X'), 10, 0, 0, 0, ...flags, 0, 0, 0, 0, 0, 0]);
const WEBP_EXIF_CHUNK = Buffer.from([...Buffer.from('EXIF'), 2, 0, 0, 0, 0, 0]);
const WEBP_ZERO_PARTITION_BYTES = (() => {
  const bytes = Buffer.from(rasterBytes('webp'));
  bytes[20] &= 0x1f;
  bytes[21] = 0;
  bytes[22] = 0;
  return bytes;
})();
const WEBP_ZERO_WIDTH_VP8_CHUNK = (() => {
  const chunk = Buffer.from(WEBP_VP8_CHUNK);
  chunk.writeUInt16LE(0, 14);
  chunk.writeUInt16LE(1, 16);
  return chunk;
})();
const PARITY_RASTER_CASES = [
  ['image/vnd.microsoft.icon PNG ICO', VND_ICO_DATA_URL, 1],
  ['BMP RLE8 (compression 1, depth 8)', BMP_RLE8_URL, 4],
  ['BMP RLE4 (compression 2, depth 4)', BMP_RLE4_URL, 4],
  ['BMP BI_ALPHABITFIELDS (compression 6, depth 32)', BMP_ALPHABITFIELDS_URL, 1],
  ['non-32-bit ICO bitmap without maskRows (x-icon)', ICO_24BIT_NO_MASK_URL, 1],
  ['non-32-bit ICO bitmap without maskRows (vnd.microsoft.icon)', ICO_24BIT_VND_NO_MASK_URL, 1],
  ['BMP RLE8 with zero imageLen rejected', rasterUrl('bmp', bmpFixture({ width: 2, height: 2, depth: 8, compression: 1, colors: 2, imageLen: 0, payload: Buffer.from([0, 1]) })), 0],
  ['BMP RLE8 truncated below imageLen rejected', rasterUrl('bmp', bmpFixture({ width: 2, height: 2, depth: 8, compression: 1, colors: 2, imageLen: 8, payload: Buffer.from([2, 0, 0, 1]) })), 0],
  ['BMP BI_ALPHABITFIELDS missing 16-byte mask rejected', rasterUrl('bmp', bmpFixture({ width: 1, height: 1, depth: 32, compression: 6, maskLen: 12 })), 0],
  ['ICO with RLE8 compression rejected', rasterUrl('x-icon', icoDibFixture({ width: 1, height: 1, depth: 8, compression: 1, colors: 2 })), 0],
  ['valid 1×1 GIF accepted', RASTER_DATA_URLS.gif, 1],
  ['GIF frame with empty first LZW sub-block rejected', GIF_EMPTY_SUBBLOCK_URL, 0],
  ['valid extended WebP with VP8X first accepted', rasterUrl('webp', webpFromChunks([webpVp8xChunk([0x3c, 0, 0, 0]), WEBP_VP8_CHUNK])), 1],
  ['WebP VP8X after EXIF chunk rejected', rasterUrl('webp', webpFromChunks([WEBP_EXIF_CHUNK, webpVp8xChunk([0, 0, 0, 0]), WEBP_VP8_CHUNK])), 0],
  ['WebP VP8X with high reserved bit set rejected', rasterUrl('webp', webpFromChunks([webpVp8xChunk([0x80, 0, 0, 0]), WEBP_VP8_CHUNK])), 0],
  ['WebP VP8X with low reserved bit set rejected', rasterUrl('webp', webpFromChunks([webpVp8xChunk([0x01, 0, 0, 0]), WEBP_VP8_CHUNK])), 0],
  ['WebP VP8X with trailing reserved byte set rejected', rasterUrl('webp', webpFromChunks([webpVp8xChunk([0, 0x01, 0, 0]), WEBP_VP8_CHUNK])), 0],
  ['WebP VP8 with partition === 0 rejected', rasterUrl('webp', WEBP_ZERO_PARTITION_BYTES), 0],
  ['WebP duplicate VP8 chunk after zero-width VP8 chunk rejected', rasterUrl('webp', webpFromChunks([WEBP_ZERO_WIDTH_VP8_CHUNK, WEBP_VP8_CHUNK])), 0],
];

const paddedTableSize = (length) => Math.ceil(length / 4) * 4;
const SFNT_TRUE_TYPE = '\0\x01\0\0';
const FONT_LIMIT = 128 * 1024;

// Structurally valid compressed containers, used to check that the MIME policy rejects them.
function woffFont() {
  const length = 64;
  const payload = deflateSync(Buffer.alloc(length));
  const directoryEnd = 44 + 20;
  const bytes = Buffer.alloc(directoryEnd + paddedTableSize(payload.length));
  bytes.write('wOFF' + SFNT_TRUE_TYPE);
  bytes.writeUInt32BE(bytes.length, 8);
  bytes.writeUInt16BE(1, 12);
  bytes.writeUInt32BE(28 + length, 16);
  bytes.write('TEST', 44);
  bytes.writeUInt32BE(directoryEnd, 48);
  bytes.writeUInt32BE(payload.length, 52);
  bytes.writeUInt32BE(length, 56);
  payload.copy(bytes, directoryEnd);
  return bytes;
}

function woff2Font() {
  const length = 4;
  const payload = brotliCompressSync(Buffer.alloc(length));
  const directory = Buffer.from([0x3f, ...Buffer.from('TEST'), length]);
  const bytes = Buffer.alloc(paddedTableSize(48 + directory.length + payload.length));
  bytes.write('wOF2' + SFNT_TRUE_TYPE);
  bytes.writeUInt32BE(bytes.length, 8);
  bytes.writeUInt16BE(1, 12);
  bytes.writeUInt32BE(28 + paddedTableSize(length), 16);
  bytes.writeUInt32BE(payload.length, 20);
  directory.copy(bytes, 48);
  payload.copy(bytes, 48 + directory.length);
  return bytes;
}

// These minimal SFNTs exercise the directory checks without requiring a renderable typeface.
function sfntFont(signature, lengths = [4]) {
  const directoryEnd = 12 + lengths.length * 16;
  const bytes = Buffer.alloc(directoryEnd + lengths.reduce((sum, length) => sum + paddedTableSize(length), 0));
  bytes.write(signature);
  bytes.writeUInt16BE(lengths.length, 4);
  bytes.writeUInt16BE(lengths.length * 16, 6); // Fixtures use one or two tables.
  bytes.writeUInt16BE(lengths.length - 1, 8);
  let start = directoryEnd;
  for (const [index, length] of lengths.entries()) {
    const entry = 12 + index * 16;
    bytes.write(`TES${index}`, entry);
    bytes.writeUInt32BE(start, entry + 8);
    bytes.writeUInt32BE(length, entry + 12);
    start += paddedTableSize(length);
  }
  return bytes;
}

const FONT_DATA_URLS = [
  fontUrl('ttf', sfntFont(SFNT_TRUE_TYPE)),
  fontUrl('ttf', sfntFont('true')),
  fontUrl('otf', sfntFont('OTTO')),
];

function avifIdatFixture(codedWidth, codedHeight) {
  const box = (tag, ...parts) => {
    const bytes = Buffer.alloc(8 + parts.reduce((sum, part) => sum + part.length, 0));
    bytes.writeUInt32BE(bytes.length);
    bytes.write(tag, 4);
    let offset = 8;
    for (const part of parts) offset += Buffer.from(part).copy(bytes, offset);
    return bytes;
  };
  // A reduced still sequence header with 12 bits per dimension, followed by one frame OBU.
  const sequence = Buffer.alloc(6);
  sequence.writeUIntBE((0b0001100000 * 2 ** 32 + 0xbb * 2 ** 24 + (codedWidth - 1) * 4096 + codedHeight - 1) * 64, 0, 6);
  const coded = Buffer.concat([Buffer.from([0x0a, sequence.length]), sequence, Buffer.from([0x32, 1, 0])]);
  const size = Buffer.alloc(12);
  size.writeUInt32BE(64, 4);
  size.writeUInt32BE(64, 8);
  return Buffer.concat([
    box('ftyp', 'avif\0\0\0\0'),
    box('meta', Buffer.alloc(4),
      box('pitm', Buffer.from([0, 0, 0, 0, 0, 1])),
      box('iinf', Buffer.from([0, 0, 0, 0, 0, 1]), box('infe', '\x02\0\0\0\0\x01\0\0av01\0')),
      box('iloc', Buffer.from([1, 0, 0, 0, 1, 0, 0, 1, 0, 1, 0, 1, 0, 0, 0, 1, coded.length])),
      box('iprp', box('ipco', box('ispe', size), box('av1C', Buffer.from([0x81, 0, 0, 0])))),
      box('idat', coded)),
  ]);
}

const avifCases = [
  ['1×1 static AVIF in mdat', rasterBytes('avif'), 1],
  ['64×64 ispe and 16×16 coded AV1', avifIdatFixture(16, 16), 64 * 64],
  ['64×64 ispe and 128×128 coded AV1', avifIdatFixture(128, 128), 128 * 128],
  ['64×64 ispe and 2048×2048 coded AV1', avifIdatFixture(2048, 2048), 2048 * 2048],
  ['64×64 ispe and 2049×2048 coded AV1', avifIdatFixture(2049, 2048), 0],
];

test("Studio and benchmark bound coded AV1 dimensions independently of ispe", async () => {
  const studio = await import('../src/design-tokens.ts');
  const benchmark = await import('../benchmarks/design-bench/audit.mjs');
  for (const [label, bytes, pixels] of avifCases) {
    const uri = rasterUrl('avif', bytes);
    for (const [name, preview] of [['Studio', studio], ['benchmark', benchmark]]) {
      const budget = preview.previewImageBudget(), before = budget.remainingPixels;
      assert.equal(preview.previewUrl(uri, budget), pixels > 0, `${name}: ${label}`);
      assert.equal(before - budget.remainingPixels, pixels, `${name}: ${label}`);
      assert.equal(preview.sanitizeUntrustedHtmlString(`<img src="${uri}">`).includes(uri), pixels > 0, `${name}: ${label}`);
    }
  }
});

function grayscalePng(width, height) {
  const chunk = (type, data = Buffer.alloc(0)) => {
    const header = Buffer.alloc(4);
    header.writeUInt32BE(data.length);
    const body = Buffer.concat([Buffer.from(type), data]);
    const checksum = Buffer.alloc(4);
    checksum.writeUInt32BE(crc32(body));
    return Buffer.concat([header, body, checksum]);
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width);
  header.writeUInt32BE(height, 4);
  header[8] = 1; // Grayscale at one bit per pixel, with a filter byte on each scanline.
  return Buffer.concat([rasterBytes('png').subarray(0, 8), chunk('IHDR', header),
    chunk('IDAT', deflateSync(Buffer.alloc((Math.ceil(width / 8) + 1) * height))), chunk('IEND')]);
}

test("Studio and benchmark accept static raster and font data and refuse malformed or animated images", () => {
  const png = rasterBytes('png');
  const gif = rasterBytes('gif');
  const avif = rasterBytes('avif');
  const avis = Buffer.from(avif);
  avis.write('avis', 8);
  const apngControl = Buffer.alloc(8);
  apngControl.writeUInt32BE(2);
  const withWebpChunk = (type, payload, first = false) => {
    const webp = rasterBytes('webp');
    const chunk = Buffer.alloc(payload.length + 8);
    chunk.write(type);
    chunk.writeUInt32LE(payload.length, 4);
    payload.copy(chunk, 8);
    const bytes = first ? Buffer.concat([webp.subarray(0, 12), chunk, webp.subarray(12)]) : Buffer.concat([webp, chunk]);
    bytes.writeUInt32LE(bytes.length - 8, 4);
    return bytes;
  };
  const allowed = [
    ...Object.values(RASTER_DATA_URLS),
    RASTER_DATA_URLS.jpeg.replace('jpeg', 'jpg'),
    VND_ICO_DATA_URL,
    BMP_RLE8_URL,
    BMP_RLE4_URL,
    BMP_ALPHABITFIELDS_URL,
    ICO_24BIT_NO_MASK_URL,
    ICO_24BIT_VND_NO_MASK_URL,
    ...FONT_DATA_URLS,
  ];
  const blocked = {
    '10000×10000 PNG': rasterUrl('png', grayscalePng(10_000, 10_000)),
    '4097×1 PNG': rasterUrl('png', grayscalePng(4097, 1)),
    '2049×2048 PNG': rasterUrl('png', grayscalePng(2049, 2048)),
    'APNG acTL': rasterUrl('png', insertPngChunk(png, 'acTL', apngControl)),
    'two-frame GIF': rasterUrl('gif', Buffer.concat([gif.subarray(0, -1), gif.subarray(25)])),
    'WebP ANIM chunk': rasterUrl('webp', withWebpChunk('ANIM', Buffer.alloc(6))),
    'WebP ANMF chunk': rasterUrl('webp', withWebpChunk('ANMF', Buffer.alloc(16))),
    'WebP VP8X animation flag': rasterUrl('webp', withWebpChunk('VP8X', Buffer.from([2, 0, 0, 0, 0, 0, 0, 0, 0, 0]), true)),
    'AVIF avis brand': rasterUrl('avif', avis),
    ...Object.fromEntries(['moov', 'mvex', 'trak'].map(type => [
      `AVIF ${type} box`, rasterUrl('avif', Buffer.concat([avif, Buffer.from(`\0\0\0\x08${type}`)])),
    ])),
    'PNG signature only': rasterUrl('png', png.subarray(0, 8)),
    'PNG truncated at IEND': rasterUrl('png', png.subarray(0, -1)),
    'PNG invalid CRC': rasterUrl('png', Buffer.concat([png.subarray(0, -1), Buffer.from([0])])),
    'arbitrary bytes labeled PNG': rasterUrl('png', Buffer.from('not an image')),
    'JPEG bytes labeled PNG': rasterUrl('png', rasterBytes('jpeg')),
    'invalid base64 length': 'data:image/png;base64,A',
    'incorrect font magic': fontUrl('ttf', sfntFont('OTTO')),
  };
  const run = spawnSync(process.execPath, ["--experimental-strip-types", "--no-warnings", "--input-type=module", "-e", `
    import assert from 'node:assert/strict';
    import * as studio from './src/design-tokens.ts';
    import * as benchmark from './benchmarks/design-bench/audit.mjs';
    let input = ''; for await (const chunk of process.stdin) input += chunk;
    const { allowed, blocked } = JSON.parse(input);
    for (const [name, preview] of [['Studio', studio], ['benchmark', benchmark]]) {
      for (const uri of allowed) {
        assert.equal(preview.previewUrl(uri), true, name + ' rejects ' + uri.split(',')[0]);
        const css = 'p{background:url(' + uri + ')}';
        assert.equal(preview.offlineCss(css), css);
      }
      for (const [label, uri] of Object.entries(blocked)) {
        assert.equal(preview.previewUrl(uri), false, name + ' accepts ' + label);
        const html = '<img src="' + uri + '"><style>p{background:url(' + uri + ')}</style>';
        assert.ok(!preview.sanitizeUntrustedHtmlString(html).includes(uri), name + ' renders ' + label);
      }
    }
  `], { encoding: "utf8", input: JSON.stringify({ allowed, blocked }), cwd: new URL("..", import.meta.url), timeout: 30_000 });
  assert.equal(run.status, 0, run.stderr);
});

const fontFace = (uri) => `@font-face{src:url(${uri})}`;
const ttfAtLimit = fontUrl('ttf', sfntFont(SFNT_TRUE_TYPE, [FONT_LIMIT - 28]));
const otfAtLimit = fontUrl('otf', sfntFont('OTTO', [FONT_LIMIT - 28]));
const smallFont = fontUrl('ttf', sfntFont(SFNT_TRUE_TYPE));
const fontBudgetDocument = {
  style: `<style>/* preserved */${fontFace(ttfAtLimit)}${fontFace(otfAtLimit)}</style>`,
  href: `<a href="${smallFont}">Third</a>`,
};

function fontContainerCases() {
  const ttf = sfntFont(SFNT_TRUE_TYPE), otf = sfntFont('OTTO');
  const ttfTwo = sfntFont(SFNT_TRUE_TYPE, [4, 4]);
  const withU32 = (bytes, offset, value) => {
    const changed = Buffer.from(bytes);
    changed.writeUInt32BE(value, offset);
    return changed;
  };
  const withByte = (bytes, offset, value) => {
    const changed = Buffer.from(bytes);
    changed[offset] = value;
    return changed;
  };
  const paddedTtf = ttf.subarray(0, -3);
  const nonzeroBase64Tail = (uri) => {
    const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
    assert.match(uri, /=+$/);
    return uri.replace(/([A-Za-z0-9+/])(=+)$/, (_tail, base, padding) => alphabet[alphabet.indexOf(base) + 1] + padding);
  };
  const otfBadTail = nonzeroBase64Tail(fontUrl('otf', otf));
  const accepted = [
    ['adjacent TrueType tables', 'ttf', ttfTwo, ttfTwo.length],
    ['minimum TrueType', 'ttf', ttf, ttf.length],
    ['classic TrueType flavor', 'ttf', sfntFont('true'), ttf.length],
    ['minimum OpenType', 'otf', otf, otf.length],
    ['SFNT charge includes table padding', 'ttf', withU32(paddedTtf, 24, 1), 32],
  ];
  const rejected = [
    ['compressed WOFF is disallowed', 'woff', woffFont()],
    ['compressed WOFF2 is disallowed', 'woff2', woff2Font()],
    ['TTF zero tables', 'ttf', withByte(ttf, 5, 0)],
    ['TTF too many tables', 'ttf', withByte(ttf, 5, 65)],
    ['TTF truncated directory', 'ttf', ttf.subarray(0, 27)],
    ['TTF table inside the directory', 'ttf', withU32(ttf, 20, 24)],
    ['TTF table outside the file', 'ttf', withU32(ttf, 24, 0xffffffff)],
    ['TTF overlapping tables', 'ttf', withU32(ttfTwo, 36, 44)],
    ['OTF empty table', 'otf', withU32(otf, 24, 0)],
    ['OTF bigger than the per-font byte budget', 'otf', sfntFont('OTTO', [FONT_LIMIT - 27])],
    ['SFNT padding takes the reconstructed size over budget', 'ttf',
      withU32(sfntFont(SFNT_TRUE_TYPE, [1, FONT_LIMIT - 45]), 36, 45).subarray(0, FONT_LIMIT)],
  ];
  return [
    ...accepted.map(([label, mime, bytes, cost]) => ({ label, uri: fontUrl(mime, bytes), cost })),
    { label: 'TTF at the per-font byte limit', uri: ttfAtLimit, cost: FONT_LIMIT },
    { label: 'OTF at the per-font byte limit', uri: otfAtLimit, cost: FONT_LIMIT },
    ...rejected.map(([label, mime, bytes]) => ({ label, uri: fontUrl(mime, bytes), cost: 0 })),
    { label: 'OTF nonzero base64 trailing bits', uri: otfBadTail, cost: 0 },
    { label: 'unpadded OTF nonzero base64 trailing bits', uri: otfBadTail.replace(/=+$/, ''), cost: 0 },
  ];
}
const fontCases = fontContainerCases();

test("Studio and benchmark validate font containers and share a 256 KiB decoded font budget", async () => {
  const studio = await import('../src/design-tokens.ts');
  const benchmark = await import('../benchmarks/design-bench/audit.mjs');
  for (const [name, preview] of [['Studio', studio], ['benchmark', benchmark]]) {
    const budget = preview.previewImageBudget();
    assert.equal(preview.previewUrl(ttfAtLimit, budget), true, `${name} must allow a 128 KiB TTF`);
    assert.equal(budget.remainingFontBytes, FONT_LIMIT);
    assert.equal(preview.previewUrl(otfAtLimit, budget), true, `${name} must allow a 128 KiB OTF`);
    assert.equal(budget.remainingFontBytes, 0);
    assert.equal(preview.previewUrl(smallFont, budget), false, `${name} must reject even a small third font`);
    assert.equal(preview.previewUrl(PNG_DATA_URL, budget), true, `${name} must keep the image budget independent`);
    assert.equal(preview.previewUrl(ttfAtLimit.replace(/=+$/, '')), true, `${name} must support unpadded base64`);
    for (const { label, uri, cost } of fontCases) {
      const budget = preview.previewImageBudget();
      assert.equal(preview.previewUrl(uri, budget), cost > 0, `${name}: ${label}`);
      assert.equal(2 * FONT_LIMIT - budget.remainingFontBytes, cost, `${name}: ${label}`);
      const html = preview.sanitizeUntrustedHtmlString(`<style>${fontFace(uri)}</style>`);
      assert.equal(html.includes(uri), cost > 0, `${name} CSS: ${label}`);
    }

    const { style, href } = fontBudgetDocument;
    const html = preview.sanitizeUntrustedHtmlString(style + href);
    assert.ok(html.includes(style), `${name} must preserve the style comment without charging twice`);
    assert.doesNotMatch(html, /<a href=/, `${name} must remove the third font`);
    const first = `<style>${fontFace(ttfAtLimit)}</style>`;
    const inline = `<p style="--font-source:url(${otfAtLimit})"></p>`;
    const inlineHtml = preview.sanitizeUntrustedHtmlString(first + inline + href);
    assert.ok(inlineHtml.includes(inline), `${name} must allow a second font at the document limit`);
    assert.doesNotMatch(inlineHtml, /<a href=/, `${name} must remove the third font`);
    const tokens = fontFace(otfAtLimit);
    assert.ok(preview.buildInertArtboardDocument(first, tokens, 'light').includes(`data-pandacode-tokens>${tokens}`));
    assert.match(preview.buildInertArtboardDocument(style, tokens, 'light'), /data-pandacode-tokens>@font-face\{src: none\}/);
  }
});

test("Studio and benchmark enforce native JPEG SOF, scan and size checks", async () => {
  const studio = await import('../src/design-tokens.ts');
  const benchmark = await import('../benchmarks/design-bench/audit.mjs');
  // Minimal marker streams isolate header decisions from the browser's image decoder.
  const frame = (marker, precision, components, width, height) => {
    const sof = Buffer.alloc(10 + 3 * components);
    sof.set([0xff, marker, 0, sof.length - 2, precision]);
    sof.writeUInt16BE(height, 5);
    sof.writeUInt16BE(width, 7);
    sof[9] = components;
    return sof;
  };
  const scan = Buffer.from([0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0]);
  const jpeg = (frameHeader, data = [1]) => Buffer.concat([
    Buffer.from([0xff, 0xd8, 0xff]), frameHeader, scan, Buffer.from([...data, 0xff, 0xd9]),
  ]);
  const baseline = frame(0xc0, 8, 1, 1, 1);
  const wrongLength = Buffer.from(baseline);
  wrongLength[3]++;
  const invalidMarker = Buffer.from(baseline);
  invalidMarker[1] = 0xdc;
  // A 1×1 grayscale progressive JPEG with multiple scans, generated by Pillow.
  const progressive = 'data:image/jpeg;base64,/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/wgALCAABAAEBAREA/8QAFAABAAAAAAAAAAAAAAAAAAAAAP/aAAgBAQAAAAF//8QAFBABAAAAAAAAAAAAAAAAAAAAAP/aAAgBAQABBQJ//8QAFBABAAAAAAAAAAAAAAAAAAAAAP/aAAgBAQAGPwJ//8QAFBABAAAAAAAAAAAAAAAAAAAAAP/aAAgBAQABPyF//9oACAEBAAAAEH//xAAUEAEAAAAAAAAAAAAAAAAAAAAA/9oACAEBAAE/EH//2Q==';
  const allowed = {
    baseline: RASTER_DATA_URLS.jpeg,
    progressive,
    '12-bit extended frame': rasterUrl('jpeg', jpeg(frame(0xc1, 12, 1, 1, 1))),
    '16-bit lossless frame': rasterUrl('jpg', jpeg(frame(0xc3, 16, 1, 1, 1))),
    'arithmetic lossless frame': rasterUrl('jpeg', jpeg(frame(0xcf, 12, 1, 1, 1))),
    '4,096 side and 4 MP boundary': rasterUrl('jpeg', jpeg(frame(0xc0, 8, 4, 4096, 1024))),
    'stuffed scan data': rasterUrl('jpeg', jpeg(baseline, [0xff, 0x00, 0xff, 0xd0])),
  };
  const blocked = {
    'short SOF length': jpeg(baseline).subarray(0, 6),
    'truncated SOF components': jpeg(baseline).subarray(0, 14),
    'bogus SOF length': jpeg(wrongLength),
    'duplicate SOF': jpeg(Buffer.concat([baseline, baseline])),
    'DNL marker': jpeg(invalidMarker),
    'DHT marker supplies no SOF': jpeg(frame(0xc4, 8, 1, 1, 1)),
    'reserved JPG marker supplies no SOF': jpeg(frame(0xc8, 8, 1, 1, 1)),
    'DAC marker supplies no SOF': jpeg(frame(0xcc, 8, 1, 1, 1)),
    'unsupported precision': jpeg(frame(0xc0, 7, 1, 1, 1)),
    'zero frame components': jpeg(frame(0xc0, 8, 0, 1, 1)),
    'five frame components': jpeg(frame(0xc0, 8, 5, 1, 1)),
    'zero dimension': jpeg(frame(0xc0, 8, 1, 1, 0)),
    '4,097 pixel side': jpeg(frame(0xc0, 8, 1, 1, 4097)),
    'over 4 MP': jpeg(frame(0xc0, 8, 1, 2049, 2048)),
    'empty scan': jpeg(baseline, []),
    'scan containing only a restart marker': jpeg(baseline, [0xff, 0xd0]),
    'missing EOI byte': jpeg(baseline).subarray(0, -1),
  };
  for (const [name, preview] of [['Studio', studio], ['benchmark', benchmark]]) {
    for (const [label, uri] of Object.entries(allowed)) {
      assert.equal(preview.previewUrl(uri), true, `${name} rejects ${label}`);
      assert.ok(preview.sanitizeUntrustedHtmlString(`<img src="${uri}">`).includes(uri));
    }
    for (const [label, bytes] of Object.entries(blocked)) {
      const uri = rasterUrl('jpeg', bytes);
      assert.equal(preview.previewUrl(uri), false, `${name} accepts ${label}`);
      assert.doesNotMatch(preview.sanitizeUntrustedHtmlString(`<img src="${uri}">`), /src=/);
    }
  }
});

test("Studio and benchmark share a 16 MP budget across HTML, CSS and injected tokens", () => {
  const uri = rasterUrl('png', grayscalePng(2048, 2048));
  const style = `<style>/* kept */p{background:url(${uri})}</style>`;
  const inline = `<p style="mask:url(${uri})"></p>`;
  const image = `<img src="${uri}">`;
  const tokens = `:root{--example:url(${uri})}`;
  const run = spawnSync(process.execPath, ["--experimental-strip-types", "--no-warnings", "--input-type=module", "-e", `
    import assert from 'node:assert/strict';
    import * as studio from './src/design-tokens.ts';
    import * as benchmark from './benchmarks/design-bench/audit.mjs';
    let input = ''; for await (const chunk of process.stdin) input += chunk;
    const { uri, style, inline, image, tokens } = JSON.parse(input);
    const count = (html, text) => html.split(text).length - 1;
    for (const [name, preview] of [['Studio', studio], ['benchmark', benchmark]]) {
      const html = preview.sanitizeUntrustedHtmlString(style + inline + image.repeat(3));
      assert.equal(count(html, uri), 4, name + ' allows exactly four 4 MP images');
      assert.equal(count(html, image), 2, name + ' charges style blocks and inline CSS');
      assert.ok(html.includes(style), name + ' preserves CSS comments without double-charging');
      const full = preview.buildInertArtboardDocument(style + image.repeat(3), tokens, 'light');
      assert.equal(count(full, uri), 4, name + ' charges injected tokens against the same budget');
      assert.match(full, /--example: none/);
      const fits = preview.buildInertArtboardDocument(style + image.repeat(2), tokens, 'light');
      assert.equal(count(fits, uri), 4, name + ' uses the remaining budget for injected tokens');
      assert.ok(fits.includes(tokens));
    }
  `], { encoding: "utf8", input: JSON.stringify({ uri, style, inline, image, tokens }), cwd: new URL("..", import.meta.url), timeout: 30_000 });
  assert.equal(run.status, 0, run.stderr);
});

const HOSTILE_ARTBOARD = '<!doctype html><html lang="en"><head><meta name="artboard-width" content="1280">'
  + '<meta http-equiv="refresh" content="0;url=https://x.test"><base href="https://x.test/"><link rel="stylesheet" href="https://x.test/a.css">'
  + '<style>body{color:var(--color-text);background:url(https://x.test/a.png)}@import "https://x.test/a.css";'
  + `.a{background:image("x.png")}.b{background:element(#x)}.c{background:url(${PNG_DATA_URL})}`
  + '.d{background:\\75 rl(https://x.test/e.png)}.e{color:var(--color-accent);border-radius:var(--radius-md)}</style></head>'
  + '<body onload="x()"><script>alert(1)</script><iframe src="https://x.test"></iframe><object data="https://x.test/o"></object>'
  + '<embed src="https://x.test/e"><frameset><frame src="https://x.test/f"></frameset>'
  + '<form name="querySelector" action="https://x.test/post"><input name="getAttribute" id="submit" value="v">'
  + '<button formaction="https://x.test/b" name="query&#83;elector">Go</button></form>'
  + '<img name="body" alt="hero" src="https://x.test/a.png" srcset="https://x.test/a.png 2x" xml:base="https://x.test/">'
  + `<img id="getElementById" alt="pixel" src="${PNG_DATA_URL}"><video poster="https://x.test/p.png"></video>`
  + '<a href="#ok" onclick="x()" OnMouseOver="y()" class="link">ok</a><a href="https://x.test">out</a>'
  + '<p style="font-family:&quot;Inter&quot;;background:u&#114;l(https://x.test/s.png)" data-note="kept">Hello <b>world</b></p>'
  + '<svg viewBox="0 0 10 10"><use xlink:href="#icon"/><image href="https://x.test/i.png"/><circle cx="5" cy="5" r="4" fill="var(--color-accent)"/></svg>'
  + '</body></html>';

const declaredViewportBoard = '<!doctype html><meta name="artboard-height" content="760">'
  + '<style>body{margin:0}#hero{height:100vh}#next{height:240px}</style>'
  + '<section id="hero">Hero</section><section id="next">Next section</section>';

test("declared viewport height produces identical Studio and benchmark vh styles", async () => {
  const { artboardHeight, injectDesignSystem } = await import("../src/design-tokens.ts");
  const viewportHeight = artboardHeight(declaredViewportBoard);
  assert.equal(viewportHeight, 760);
  const studio = injectDesignSystem(declaredViewportBoard, "", "light", { viewportHeight });
  const benchmark = buildInertArtboardDocument(declaredViewportBoard, "", "light", { viewportHeight });
  assert.equal(benchmark, studio);
  assert.match(benchmark, /--pandacode-vh:7\.6px!important/);
  assert.match(benchmark, /height:calc\(var\(--pandacode-vh, 1vh\) \* 100\)/);
});

test("benchmark Chromium render anchors vh and respects the declared viewport floor", { timeout: 60_000, skip: browserSkip }, async () => {
  const browser = await launchBrowser();
  try {
    const render = html => renderBoard(browser, html, "", "light", null, 390);
    const declared = await render(declaredViewportBoard);
    assert.equal(declared.snapshots["#next"].y, 760);
    assert.equal(declared.height, 1000);

    const undeclared = await render(declaredViewportBoard.replace('<meta name="artboard-height" content="760">', ""));
    assert.equal(undeclared.snapshots["#next"].y, 858);
    assert.equal(undeclared.height, 1098);

    for (const [content, height] of [["760", 760], ["99999", 6000], ["100000", 200], ["７６０", 200]]) {
      const short = await render(`<!doctype html><meta content="${content}" name="ARTBOARD-HEIGHT"><p>Short board</p>`);
      assert.equal(short.height, height, `artboard-height=${content}`);
    }
  } finally {
    await browser.close();
  }
});

test("benchmark sanitizer strips scripts, embeds, handlers, unsafe URLs, CSS loaders and clobbering names", () => {
  const out = sanitizeUntrustedHtmlString(HOSTILE_ARTBOARD);
  for (const blocked of [/<script/i, /alert\(1\)/, /<iframe/i, /<object/i, /<embed/i, /<frame/i, /<base/i, /<link/i,
    /http-equiv/i, /\son\w+=/i, /xml:base/i, /https?:/i, /x\.test/, /@import/i, /\burl\(https/i, /\bimage\(/i, /\belement\(/i,
    /srcset=/i, /poster=/i, /formaction=/i, /action=/i, /name="querySelector"/, /name="getAttribute"/, /id="submit"/,
    /name="body"/, /id="getElementById"/, /query&#83;elector/])
    assert.doesNotMatch(out, blocked);
  // Valid, self-contained artboard markup and CSS survive.
  for (const kept of ['<meta name="artboard-width" content="1280">', 'body{color:var(--color-text);',
    `.c{background:url(${PNG_DATA_URL})}`, '.e{color:var(--color-accent);border-radius:var(--radius-md)}',
    '<input value="v">', '<img alt="hero">', `<img alt="pixel" src="${PNG_DATA_URL}">`,
    '<a href="#ok" class="link">ok</a>', '<a>out</a>', 'style="font-family:&quot;Inter&quot;;background: none"',
    'data-note="kept">Hello <b>world</b></p>', '<use xlink:href="#icon" />', '<circle cx="5" cy="5" r="4" fill="var(--color-accent)" />'])
    assert.ok(out.includes(kept), `kept: ${kept}\n${out}`);
  assert.equal(offlineCss('.x{background:url("https://x.test")}@import url(a.css);.y{mask:image-set("a.png" 1x)}'),
    '.x{background: none} .y{mask: none("a.png" 1x)}');
  assert.equal(previewUrl('#frag'), true);
  assert.equal(previewUrl(PNG_DATA_URL), true);
  assert.equal(previewUrl('data:image/svg+xml;base64,PHN2Zz4='), false);
  assert.equal(previewUrl('https://x.test/a.png'), false);
  const clean = '<main class="board"><h1 style="color:var(--color-text)">Plan</h1><p>Ready</p></main>';
  assert.equal(sanitizeUntrustedHtmlString(clean), clean);
});

test("benchmark document puts Studio's offline CSP meta first in head, then tokens, then the artboard", () => {
  assert.equal(OFFLINE_CSP_META, `<meta data-pandacode-policy http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; connect-src 'none'; script-src 'none'; object-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'">`);
  const tokensCss = ':root{--color-text:#111}';
  const tokens = `<style data-pandacode-tokens>${tokensCss}\nhtml, body { forced-color-adjust: none; }\n</style>`;
  assert.equal(buildInertArtboardDocument('<p>Hi</p>', tokensCss, 'light'),
    `<!doctype html>\n<html data-theme="light"><head>${OFFLINE_CSP_META}${tokens}</head><p>Hi</p></html>`);
  const full = buildInertArtboardDocument(HOSTILE_ARTBOARD, tokensCss, 'dark');
  assert.ok(full.startsWith(`<!doctype html>\n<html lang="en" data-theme="dark"><head>${OFFLINE_CSP_META}${tokens}<meta name="artboard-width"`), full);
  assert.equal(full.split('http-equiv').length, 2, 'only the policy meta carries http-equiv');
  // An artboard cannot smuggle its own policy, theme or token sheet past the sanitizer.
  const forged = buildInertArtboardDocument('<html data-theme="light"><head><meta data-pandacode-policy http-equiv="Content-Security-Policy" content="default-src *"><style data-pandacode-tokens>a{}</style></head><body>x</body></html>', '', 'dark');
  assert.equal(forged, `<!doctype html>\n<html data-theme="dark"><head>${OFFLINE_CSP_META}<style data-pandacode-tokens>\nhtml, body { forced-color-adjust: none; }\n</style></head><body>x</body></html>`);
});

test("benchmark sanitizer and document match Studio's src/design-tokens.ts byte-for-byte and cover the Rust screenshotter", async () => {
  const corpus = [
    HOSTILE_ARTBOARD,
    '<p>Plain fragment</p>',
    '<html data-theme="dark"><body class="b">x</body></html>',
    '<HTML><HEAD><TITLE>t</TITLE></HEAD><BODY ONLOAD="x()">y</BODY></HTML>',
    '<svg><style>.a{fill:red}</style><foreignObject><style>&#x75;rl(x)</style></foreignObject></svg><style>p{color:&amp;}</style>',
    '<math><mi><svg></math><style>a{b:url(https://x)}</style>',
    '<textarea><script>alert(1)</script></textarea><title></title><xmp><img src=x onerror=y></xmp>',
    '<!-- <script>x</script> --><!doctype html><<<>x<x-a onfoo=1 autofocus data-ok>z</x-a>',
    '<style>.a{background:\\75\\72\\6c(https://x)}.b{width:calc(1px < 2px)}.c{content:"<head>"}</style>',
    `<img src="data:image/svg+xml;base64,PHN2Zz4="><img src=" #ok "><img src="${PNG_DATA_URL.replace('data:image/png;base64,', 'DATA:IMAGE/PNG;BASE64,')}"><a href="#a b">x</a>`,
    '<p style="color:&#x26;#x75;rl(x)">a</p><p style="background:u\\rl(https://x)">b</p><div style=\'font: 12px "A B"\'>c</div>',
    '<form><input name="elements"><input id="length"><img id="querySelector" name="ok"><object id="body"></object></form>',
    '<a href="#ok" ping="https://x">p</a><source srcset="a.png"><link rel=icon href=x><iframe srcdoc="<b>x</b>"></iframe>',
    '<marquee>m</marquee><portal src=x></portal><fencedframe></fencedframe><svg><animate attributeName="href" to="https://x"/><set to="x"/></svg>',
    'nul\0byte<p title="a\0b">c</p>',
    '<style>@keyframes spin{to{transform:rotate(1turn)}}.s{animation:spin 1s}</style>',
    '<style>.a::before{content:"@keyframes {"}@keyframes k{from{content:"}"}}to{content:"\\"}}"}}.keep{color:red}</style>',
    '<form name="createRange"><img name="createRange"><img id="createRange" name="ok"><input name="localName"><input name="namespaceURI"><input name="offsetWidth"><input name="offsetHeight"><input name="clientWidth"><input name="clientHeight"><input name="clientLeft"><input name="clientTop"><input name="scrollWidth"><input name="scrollHeight"></form>',
    '<style>@media (width<600px) { .a { color: red; } } @media (width<=600px) { .b { width: calc(1px <-10px); } } .c { content: "Read url(example) here"; } .d { content: "<!-- --><img src=x>"; }</style>',
    '<svg><rect cursor="url(https://evil.example/c.cur), auto" fill="url(https://evil.example/g.svg#a)" stroke="url(https://evil.example/s.svg#b)" filter="url(https://evil.example/f.svg#c)" clip-path="url(https://evil.example/cp.svg#d)" mask="url(https://evil.example/m.svg#e)" mask-image="url(https://evil.example/mi.png)"/><rect fill="url(#grad)"/></svg>',
    '<svg background="url(#a)"></svg><svg background="url(https://evil.example/x.png)"></svg><svg><rect background="url(#a)"/><rect background="url(https://evil.example/x.png)"/></svg><body background="url(#a)"><table background="https://evil.example/t.png"><td background="url(https://evil.example/d.png)">x</td></table></body>',
    '<style>.a { content: \\2f*x*\\2f; } .b\\2f* { color: red; } .c\\2f*url(https://evil.example/x)*/{color:blue}</style>',
    '<svg><style /><rect width="10" height="10"/></svg><p>after</p>',
    "<svg><style />@import 'http://x/y';</svg>",
    '<svg><title><span>hi</span></title></svg>',
    `<img src="${VND_ICO_DATA_URL}"><img src="${BMP_RLE8_URL}"><img src="${BMP_RLE4_URL}"><img src="${BMP_ALPHABITFIELDS_URL}"><img src="${ICO_24BIT_NO_MASK_URL}">`,
    '<html><body data-theme="dark">x</body></html>',
    '<p>safe</p><div style="background:url(https://evil.example/x)',
    '<style data-pandacode-viewport>:root{--pandacode-vh:9px}</style><p>ok</p>',
    '<image name="hero" id="querySelector">',
    '<form><image name="getBoundingClientRect"><image id="matches"><p>Hello</p></form>',
    '<div data-pandacode-tokens>x</div>',
    '<svg><style>a{content:"<"}</style></svg>',
    '<style>.hero{min-height:100vh;padding-top:12.5dvh;max-height:80svh;height:50lvh}.keep{height:var(--my-vh)}</style><div style="height:50vh">hi</div>',
  ];
  const tokensCss = ':root{--color-text:#111;--font-body:"Inter", sans-serif}\n[data-theme="dark"]{--color-text:#eee}';
  const run = spawnSync(process.execPath, ["--experimental-strip-types", "--no-warnings", "--input-type=module", "-e", `
    import { artboardViewportStyle, sanitizeUntrustedHtmlString, buildInertArtboardDocument, offlineCss } from './src/design-tokens.ts';
    let input = ''; for await (const chunk of process.stdin) input += chunk;
    const { corpus, tokensCss } = JSON.parse(input);
    process.stdout.write(JSON.stringify({
      viewportStyles: [undefined, 0, -10, NaN, 844, 900].map(h => artboardViewportStyle(h)),
      items: corpus.map(html => ({
        sanitized: sanitizeUntrustedHtmlString(html),
        frozen: sanitizeUntrustedHtmlString(html, { freezeMotion: true }),
        light: buildInertArtboardDocument(html, tokensCss, 'light'),
        dark: buildInertArtboardDocument(html, tokensCss, 'dark'),
        viewportDoc: buildInertArtboardDocument(html, tokensCss, 'light', { viewportHeight: 844 }),
        css: offlineCss(html),
        viewportCss: offlineCss(html, { viewportHeight: 844 }),
      })),
    }));
  `], { encoding: "utf8", input: JSON.stringify({ corpus, tokensCss }), cwd: new URL("..", import.meta.url), timeout: 30_000 });
  assert.equal(run.status, 0, run.stderr);
  const studio = JSON.parse(run.stdout);
  assert.deepEqual(
    [undefined, 0, -10, NaN, 844, 900].map(h => artboardViewportStyle(h)),
    studio.viewportStyles,
    "artboardViewportStyle differs from src/design-tokens.ts",
  );
  assert.equal(artboardViewportStyle(844), ":root{--pandacode-vh:8.44px!important}\n");
  corpus.forEach((html, i) => {
    assert.deepEqual({
      sanitized: sanitizeUntrustedHtmlString(html),
      frozen: sanitizeUntrustedHtmlString(html, { freezeMotion: true }),
      light: buildInertArtboardDocument(html, tokensCss, 'light'),
      dark: buildInertArtboardDocument(html, tokensCss, 'dark'),
      viewportDoc: buildInertArtboardDocument(html, tokensCss, 'light', { viewportHeight: 844 }),
      css: offlineCss(html),
      viewportCss: offlineCss(html, { viewportHeight: 844 }),
    }, studio.items[i], `corpus[${i}] differs from src/design-tokens.ts`);
  });

  const studioSource = await readFile(new URL("../src/design-tokens.ts", import.meta.url), "utf8");
  const studioPolicy = studioSource.match(/^const OFFLINE_POLICY = '((?:\\'|[^'])*)';$/m)[1].replaceAll("\\'", "'");
  assert.equal(OFFLINE_CSP_META, studioPolicy, "offline CSP meta drifted from src/design-tokens.ts");
  const sanitizeDir = new URL("../src-tauri/src/design_screenshot/sanitize/", import.meta.url);
  const sanitizeFiles = (await readdir(sanitizeDir)).filter(file => file.endsWith(".rs")).sort().map(file => `sanitize/${file}`);
  const rust = (await Promise.all(["mod.rs", ...sanitizeFiles].map(file =>
    readFile(new URL(`../src-tauri/src/design_screenshot/${file}`, import.meta.url), "utf8")))).join("\n");
  const rustCsp = rust.match(/pub\(crate\) const PREVIEW_CSP: &str = "([^"]*)"/)[1].replace(/\\\n\s*/g, "");
  const directives = policy => policy.split(";").map(part => part.trim().replace(/\s+/g, " ")).filter(Boolean);
  const benchmarkCsp = OFFLINE_CSP_META.match(/content="([^"]*)"/)[1];
  for (const directive of directives(rustCsp))
    assert.ok(directives(benchmarkCsp).includes(directive), `benchmark CSP lacks the screenshotter's ${directive}`);
  const rustUrlAttrs = [...rust.match(/pub\(super\) const URL_ATTRS: &\[&str\] = &\[([^\]]*)\]/)[1].matchAll(/"([^"]+)"/g)].map(([, name]) => name);
  for (const attr of rustUrlAttrs)
    assert.doesNotMatch(sanitizeUntrustedHtmlString(`<p ${attr}="https://x.test/a">a</p>`), /x\.test/, `${attr} must drop external URLs`);
  const rustCssAttrs = [...rust.match(/const CSS_PRESENTATION_ATTRS: &\[&str\] = &\[([^\]]*)\]/)[1].matchAll(/"([^"]+)"/g)].map(([, name]) => name);
  for (const attr of rustCssAttrs)
    assert.doesNotMatch(sanitizeUntrustedHtmlString(`<svg ${attr}="url(https://x.test/a.png), auto"></svg>`), /x\.test|url\(/i, `${attr} must neutralize external URLs`);
  assert.ok(studio.items[7].css.includes('\\3c \\3c \\3c >') && studio.items[7].css.includes('--\\3e '), `corpus[7] must escape <<<> and -->: ${studio.items[7].css}`);
});

test("Studio and benchmark match the Rust screenshot sanitizer's corpus verdicts", async () => {
  // Mirror round26_sanitizer_corpus_verdicts in src-tauri/src/design_screenshot/tests.rs.
  // Compare retained and stripped content, since Rust can leave empty URL attributes.
  const cases = [
    ["script", '<script>alert(1)</script><p>kept</p>', ['<p>kept</p>'], ['<script', 'alert(']],
    ["event handlers", '<body onload="test()"><button onclick="test()">kept</button></body>',
      ['kept</button>'], ['onload=', 'onclick=', 'test()']],
    ["autofocus", '<body autofocus><input AuToFoCuS><textarea autofocus="yes">kept</textarea></body>',
      ['<input', 'kept</textarea>'], ['autofocus', 'AuToFoCuS']],
    ["script URL", '<a href="javascript:alert(1)">kept</a>', ['kept</a>'], ['javascript:', 'alert(']],
    ["srcdoc", '<div srcdoc="document">kept</div>', ['kept</div>'], ['document"']],
    ["embeds", '<iframe srcdoc="document"></iframe><object></object><embed><p>kept</p>',
      ['<p>kept</p>'], ['<iframe', '<object', '<embed', 'srcdoc']],
    ["base", '<base href="https://example.invalid/"><p>kept</p>', ['<p>kept</p>'], ['<base', 'example.invalid']],
    ["refresh", '<meta http-equiv="refresh" content="0;url=https://example.invalid/"><p>kept</p>',
      ['<p>kept</p>'], ['refresh', 'example.invalid']],
    ["HTML stylesheet", '<style>p::before{content:"Q&A"}/* R&D */.card{&#id{color:red}}</style>',
      ['content:"Q&A"', '/* R&D */', '&#id'], []],
    ["SVG stylesheet", '<svg><style>p::before{content:"Q&A"}</style></svg>', ['<svg>'], ['<style', 'Q&A']],
    ["MathML stylesheet", '<math><style>.card{&#id{color:red}}</style></math>', ['<math>'], ['<style', '&#id']],
    ["CSS loaders", '<style>@import "https://example.invalid/style";p{color:red;background:url(https://example.invalid/image);mask:image("asset.png");content:element(#x)}</style>',
      ['color:red'], ['@import', 'url(', 'image(', 'element(']],
    ["raster data", `<img src="${PNG_DATA_URL}">`, [PNG_DATA_URL], []],
    ["HTML data", '<a href="data:text/html,hello">kept</a>', ['kept</a>'], ['data:text/html']],
    ["fragment URL attributes", '<a href="#anchor">kept</a><svg><use xlink:href="#graphic"/></svg><img src="#image">',
      ['href="#anchor"', 'xlink:href="#graphic"'], ['#image']],
    ["DOM clobbering", '<form name="querySelector"><input id="reset" name="submit"><img name="hero" id="body"><input name="query&#83;elector"><div id="body">kept</div></form>',
      ['name="hero"', '<div id="body">'],
      ['name="querySelector"', 'id="reset"', 'name="submit"', '<img name="hero" id="body"', 'query&#83;elector']],
    // Rust's foreign-content scanner also treats SVG title as an integration point.
    ["SVG title integration point", '<svg><title>Label</title></svg><style>p::before{content:"Q&A"}</style>',
      ['<title>Label</title>'], ['<style', 'Q&A']],
  ];
  const rust = await readFile(new URL("../src-tauri/src/design_screenshot/tests.rs", import.meta.url), "utf8");
  const autofocus = rust.match(/"autofocus",\s*r#"([^]*?)"#,\s*&\[([^\]]*)\],\s*&\[([^\]]*)\]/);
  assert.ok(autofocus, "Rust must exercise the autofocus corpus case");
  assert.deepEqual(cases.find(([label]) => label === "autofocus"), [
    "autofocus", autofocus[1], JSON.parse(`[${autofocus[2]}]`), JSON.parse(`[${autofocus[3]}]`),
  ]);
  const run = spawnSync(process.execPath, ["--experimental-strip-types", "--no-warnings", "--input-type=module", "-e", `
    import { sanitizeUntrustedHtmlString } from './src/design-tokens.ts';
    const html = JSON.parse(process.argv[1]);
    process.stdout.write(JSON.stringify(html.map(source => sanitizeUntrustedHtmlString(source))));
  `, JSON.stringify(cases.map(([, html]) => html))], {
    encoding: "utf8", cwd: new URL("..", import.meta.url), timeout: 30_000,
  });
  assert.equal(run.status, 0, run.stderr);
  const studio = JSON.parse(run.stdout);
  for (const [index, [label, html, kept, dropped]] of cases.entries()) {
    for (const [sanitizer, output] of [["Studio", studio[index]], ["benchmark", sanitizeUntrustedHtmlString(html)]]) {
      for (const piece of kept) assert.ok(output.includes(piece), `${sanitizer} ${label}: missing ${piece} in ${output}`);
      for (const piece of dropped) assert.ok(!output.includes(piece), `${sanitizer} ${label}: kept ${piece} in ${output}`);
    }
  }
});

const widthMeta = (width) => `<meta name="artboard-width" content="${width}">`;
const hiddenWidth = widthMeta(800);
const liveWidth = `<!-- ${hiddenWidth} --><script>${hiddenWidth}</script><style>${hiddenWidth}</style><meta content="390" name="artboard-width">`;

const widthCases = [
  ...[
    ['390', 390], [' 390 ', 390], ['\t390\r\n\f', 390], ['+390', 1280], ['-390', 1280], ['390px', 1280],
    ['199', 200], ['200', 200], ['3840', 3840], ['3841', 3840], ['', 1280], ['0', 200], ['3200', 3200],
    ['100000', 1280], ['３９０', 1280], ['\u00a0390\u00a0', 1280], ['\ufeff390', 1280], ['\v390', 1280],
  ].map(([value, width]) => [widthMeta(value), width]),
  ['<main></main>', 1280], ['<meta name="artboard-width">', 1280],
  [widthMeta('') + widthMeta(390), 1280], [liveWidth, 390],
  [`<title>${hiddenWidth}</title>${widthMeta(390)}`, 390],
  [`<textarea>${hiddenWidth}</textarea>${widthMeta(390)}`, 390],
  [`<!-- ${hiddenWidth} -->${widthMeta(390)}`, 390],
  [`<svg viewBox="0 0 24 24"><style /></svg>${widthMeta(390)}`, 390],
  [`<svg><title>${widthMeta(390)}</title></svg>`, 390],
];

test("Studio and benchmark viewport metadata agree on ASCII decimal widths and bounds", () => {
  const run = spawnSync(process.execPath, ["--experimental-strip-types", "--no-warnings", "--input-type=module", "-e", `
    import { artboardWidth } from './src/design-tokens.ts';
    process.stdout.write(JSON.stringify(JSON.parse(process.argv[1]).map(artboardWidth)));
  `, JSON.stringify(widthCases.map(([html]) => html))], { encoding: "utf8", cwd: new URL("..", import.meta.url), timeout: 30_000 });
  assert.equal(run.status, 0, run.stderr);
  const studio = JSON.parse(run.stdout);
  for (const [index, [html, expected]] of widthCases.entries()) {
    assert.equal(studio[index], expected, html);
    assert.equal(artboardWidth(html), expected, html);
  }
});

test("Studio and benchmark reject long malformed widths in under 50 ms", () => {
  const html = widthMeta(" 390" + " ".repeat(100_000) + "x");
  const run = spawnSync(process.execPath, ["--experimental-strip-types", "--no-warnings", "--input-type=module", "-e", `
    import { readFileSync } from 'node:fs';
    import { artboardWidth } from './src/design-tokens.ts';
    const html = readFileSync(0, 'utf8');
    const start = performance.now();
    const width = artboardWidth(html);
    const elapsedMs = performance.now() - start;
    process.stdout.write(JSON.stringify({ width, elapsedMs }));
  `], { encoding: "utf8", input: html, cwd: new URL("..", import.meta.url), timeout: 30_000 });
  assert.ifError(run.error);
  assert.equal(run.status, 0, run.stderr);
  const studio = JSON.parse(run.stdout);
  assert.equal(studio.width, 1280, "Studio width");
  assert.ok(studio.elapsedMs < 50, `Studio took ${studio.elapsedMs.toFixed(2)} ms`);

  const start = performance.now();
  const width = artboardWidth(html);
  const elapsedMs = performance.now() - start;
  assert.equal(width, 1280, "Benchmark width");
  assert.ok(elapsedMs < 50, `Benchmark took ${elapsedMs.toFixed(2)} ms`);
});

test("native Rust matches the shared font, AVIF, viewport and sanitizer fixtures", { timeout: 90_000, skip: cargoSkip }, async t => {
  const mediaRanges = '<style>@media (width < 600px) { .a { color: red; } } @media (width > 900px) { .b { color: blue; } }</style>';
  const compactLt = '<style>@media (width<600px) { .a { color: red; } }</style>';
  const compactLte = '<style>@media (width<=600px) { .a { color: red; } }</style>';
  const quotedCopy = '<style>.a { content: "Read url(example) here"; }</style>';
  const quotedMarkup = '<style>.a { content: "<!-- --><img src=x>"; }</style>';
  const svgAttrs = '<svg><rect cursor="url(https://evil.example/c.cur), auto" fill="url(https://evil.example/g.svg#a)" stroke="url(https://evil.example/s.svg#b)" filter="url(https://evil.example/f.svg#c)" clip-path="url(https://evil.example/cp.svg#d)" mask="url(https://evil.example/m.svg#e)" mask-image="url(https://evil.example/mi.png)"/><rect fill="url(#grad)"/></svg>';
  const prose = '<p>Use url(icon.png) in the CSS rule.</p>';
  const remoteUrl = 'url(https://evil.example/x.png)';
  const cssLoader = /url\s*\(|evil\.example/i;
  const sanitizerCases = [
    ["blocked elements",
      '<script>DROP_SCRIPT</script><iframe>DROP_FRAME</iframe><object></object><embed>'
        + '<meta http-equiv="refresh" content="0"><base><link><portal></portal><svg><animate/><set/></svg><p>Kept</p>',
      '<svg></svg><p>Kept</p>', /<\/?(?:script|iframe|object|embed|base|link|portal|animate|set)\b|http-equiv="refresh"|DROP_(?:SCRIPT|FRAME)/i],
    ["quoted script opener", '<h1 title="<script>">Hello</h1>', '<h1 title="&lt;script>">Hello</h1>'],
    ["numeric entity in class", '<div class="hero&#45;card">ok</div>', '<div class="hero&#45;card">ok</div>'],
    ["empty href", '<a href="">Kept</a>', ['<a', '>Kept</a>'], /\bhref\s*=/i],
    ["valueless href", '<a href>Link</a>', ['<a>Link</a>'], /\bhref\b/i],
    ["quoted comment and doctype", '<div title="<!-- keep -->" data-d="<!DOCTYPE html>">ok</div>',
      '<div title="&lt;!-- keep -->" data-d="&lt;!DOCTYPE html>">ok</div>'],
    ["quoted script tag alongside a real script",
      "<h2 title='<ScRiPt src=x></sCrIpT>'>Still here</h2><script>REMOVE_ME</script><p>After</p>",
      ['<h2', '>Still here</h2>', '<p>After</p>'], /<\/?script>|REMOVE_ME/],
    ["media ranges", mediaRanges, mediaRanges],
    ["compact < media range", compactLt, compactLt],
    ["compact <= media range", compactLte, compactLte],
    ["quoted CSS url() copy", quotedCopy, quotedCopy],
    ["quoted CSS markup openers", quotedMarkup, '.a { content: "\\3c !-- --\\3e \\3c img src=x>"; }', /<!--|-->|<img/i],
    ["SVG presentation attributes", svgAttrs, 'fill="url(#grad)"', /evil\.example|url\(https/i],
    ["visible prose", prose, prose],
    ["stylesheet URL", `<style>p { color: red; background: ${remoteUrl}; }</style>`, '<style>p { color: red;', cssLoader],
    ["inline style URL", `<p style="color: red; background: ${remoteUrl};">kept</p>`, '<p style="color: red;', cssLoader],
    ["foreign self-closing style", '<svg><style /><rect width="10" height="10"/></svg><p>after</p>', ['<rect width="10" height="10"', '</svg><p>after</p>']],
    ["foreign self-closing style before @import text", "<svg><style />@import 'http://x/y';</svg>", "<svg><style></style>@import 'http://x/y';</svg>", /<style[^>]*\/>|<style>[^<]/i],
    ["foreign SVG title", '<svg><title><span>hi</span></title></svg>', '<svg><title><span>hi</span></title></svg>', /&lt;span>/],
    ["SVG background fragment URL preserved", '<svg background="url(#a)"></svg>', '<svg background="url(#a)"></svg>'],
    ["SVG background external URL neutralized", '<svg background="url(https://evil.example/x.png)"></svg>', '<svg background=', cssLoader],
    ["SVG child background CSS attribute path", '<svg><rect background="url(#a)"/><rect background="url(https://evil.example/x.png)"/></svg>', 'background="url(#a)"', /evil\.example|url\(https/i],
    ["HTML body/table/td background strict URL attribute", `<body background="url(#a)"><table background="https://evil.example/t.png"><td background="${PNG_DATA_URL}">kept</td></table></body>`, [`<td background="${PNG_DATA_URL}">kept</td>`], /evil\.example|url\(/i],
    ["CSS escape \\2f* never becomes CSS comment", '<style>.a { content: \\2f*x*\\2f; } .b\\2f* { color: red; }</style>', ['\\00002f *x*\\00002f', '.b\\00002f * { color: red; }'], /\/\*/],
    ["CSS escape \\2f* cannot hide external url()", '<style>.a\\2f*url(https://evil.example/x)*/{color:red}</style>', ['.a\\00002f *', '{color:red}'], /evil\.example|url\(|\/\*/i],
    ["DOM clobber createRange and layout/namespace form members", '<form name="createRange"><img name="createRange"><input name="localName"><input name="namespaceURI"><input name="offsetWidth"><input name="scrollHeight"><input value="ok"></form>', ['<input value="ok">'], /createRange|localName|namespaceURI|offsetWidth|scrollHeight/],
    ["HTML5 image alias document id clobber", '<image name="hero" id="querySelector">', '<image name="hero"', /querySelector/],
    ["HTML5 image alias form clobber", '<form><image name="getBoundingClientRect"><image id="matches"><p>Hello</p></form>', ['<form>', '<p>Hello</p></form>'], /getBoundingClientRect|matches/],
    ["reserved data-pandacode-tokens on non-style element", '<div data-pandacode-tokens>x</div>', ['x'], /data-pandacode-tokens/i],
    ["foreign SVG style containing literal <", '<svg><style>a{content:"<"}</style></svg>', '<svg></svg>', /<style|content:/i],
  ];
  const cssCases = [
    ["compact < range", '@media (width<600px) { .a { color: red; } }', '@media (width<600px) { .a { color: red; } }'],
    ["compact <= range", '@media (width<=600px) { .a { color: red; } }', '@media (width<=600px) { .a { color: red; } }'],
    ["spaced < range", '@media (width < 600px) { .a { color: red; } }', '@media (width < 600px) { .a { color: red; } }'],
    ["negative/decimal < bounds", '@media (width<-10px) { .a { width: calc(1px <.5em); margin: calc(1px <+2px); } }', '@media (width<-10px) { .a { width: calc(1px <.5em); margin: calc(1px <+2px); } }'],
    ["quoted CSS copy with url()", '.a { content: "Read url(example) here"; }', '.a { content: "Read url(example) here"; }'],
    ["quoted HTML opener in CSS string", '.a { content: "</style><img src=x>"; }', '.a { content: "\\3c /style>\\3c img src=x>"; }'],
    ["quoted HTML comment closer in CSS string", '.a { content: "<!-- -->"; }', '.a { content: "\\3c !-- --\\3e "; }'],
    ["fail-closed repeated <", '<<<>', '\\3c \\3c \\3c >'],
    ["CSS escape \\2f* in declaration", '.a { content: \\2f*x*\\2f; }', '.a { content: \\00002f *x*\\00002f ; }'],
    ["CSS escape \\2f* in selector", '.a\\2f* { color: red; }', '.a\\00002f * { color: red; }'],
    ["CSS escape \\2f* cannot mask url() as comment", '.a\\2f*url(https://evil.example/x)*/{color:red}', '.a\\00002f * none*/{color:red}'],
  ];
  const sanitizerInputs = sanitizerCases.map(([, html]) => html);
  const cssInputs = cssCases.map(([, css]) => css);
  const rasterInputs = PARITY_RASTER_CASES.map(([, uri]) => uri);
  const studioRun = spawnSync(process.execPath, ["--experimental-strip-types", "--no-warnings", "--input-type=module", "-e", `
    import { sanitizeUntrustedHtmlString, offlineCss, previewUrl, previewImageBudget } from './src/design-tokens.ts';
    const { sanitizerInputs, cssInputs, rasterInputs } = JSON.parse(process.argv[1]);
    process.stdout.write(JSON.stringify({
      sanitized: sanitizerInputs.map(html => sanitizeUntrustedHtmlString(html)),
      css: cssInputs.map(css => offlineCss(css)),
      rasters: rasterInputs.map(uri => {
        const budget = previewImageBudget(), before = budget.remainingPixels;
        const ok = previewUrl(uri, budget);
        const html = sanitizeUntrustedHtmlString('<img src="' + uri + '">');
        return { ok, cost: before - budget.remainingPixels, kept: html.includes(uri), html };
      }),
    }));
  `, JSON.stringify({ sanitizerInputs, cssInputs, rasterInputs })], { encoding: "utf8", cwd: new URL("..", import.meta.url), timeout: 30_000 });
  assert.ifError(studioRun.error);
  assert.equal(studioRun.status, 0, studioRun.stderr);
  const studio = JSON.parse(studioRun.stdout);

  // The Node-only job does not provision Rust dependencies. Use an offline probe when
  // cached crates are available, without building or linking the Tauri application.
  const directory = await mkdtemp(join(tmpdir(), 'panda-design-parity-'));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const native = new URL('../src-tauri/src/', import.meta.url);
  const screenshot = await readFile(new URL('design_screenshot/mod.rs', native), 'utf8');
  const between = (source, start, end) => {
    const first = source.indexOf(start), last = source.indexOf(end, first + start.length);
    assert.ok(first >= 0 && last > first, `Expected native source from ${start} to ${end}`);
    return source.slice(first, last);
  };
  const rustPath = (file) => JSON.stringify(fileURLToPath(new URL(file, native)));
  await Promise.all([
    // Seed the app lock: a fresh resolve could pick a version CI never fetched (a yanked serde broke --offline).
    copyFile(new URL('../src-tauri/Cargo.lock', import.meta.url), join(directory, 'Cargo.lock')),
    writeFile(join(directory, 'Cargo.toml'), `
[package]
name = "design-parity"
version = "0.0.0"
edition = "2021"
[[bin]]
name = "design-parity"
path = "main.rs"
[dependencies]
base64 = "0.22"
flate2 = "=1.1.10"
regex = "1"
serde_json = "1"
`),
    writeFile(join(directory, 'main.rs'), `
#![allow(dead_code)]
mod screenshot {
    use base64::{engine::general_purpose::{STANDARD, STANDARD_NO_PAD}, Engine};
    use serde_json::{json, Value};
    type Result<T> = std::result::Result<T, String>;
    #[path = ${rustPath('design_screenshot/raster.rs')}]
    mod raster;
    #[path = ${rustPath('design_screenshot/sanitize/mod.rs')}]
    mod sanitize;
    use sanitize::{ForeignScan, tag_space};
    ${between(screenshot, 'pub(crate) const PREVIEW_CSP', 'fn is_valid_prefixed_shell_attr')}

    pub fn evaluate(input: Value) -> Value {
        let widths: Vec<_> = input["widths"].as_array().unwrap().iter()
            .map(|html| artboard_width(html.as_str().unwrap(), None).unwrap()).collect();
        let fonts: Vec<_> = input["fonts"].as_array().unwrap().iter().map(|uri| {
            let uri = uri.as_str().unwrap();
            let safe = sanitize::safe_preview_url(uri, false);
            let html = sanitize::sanitize_artboard_for_viewport(&format!("<style>@font-face{{src:url({uri})}}</style>"), None).unwrap();
            assert_eq!(html.contains(uri), safe);
            if !safe { return 0; }
            let (header, data) = uri.split_once(';').unwrap();
            let (_, payload) = data.split_once(',').unwrap();
            let engine = if payload.ends_with('=') { &STANDARD } else { &STANDARD_NO_PAD };
            let bytes = engine.decode(payload).unwrap();
            raster::decoded_font_bytes(header.strip_prefix("data:").unwrap(), &bytes).unwrap()
        }).collect();
        let avif: Vec<_> = input["avif"].as_array().unwrap().iter().map(|payload| {
            let payload = payload.as_str().unwrap();
            let uri = format!("data:image/avif;base64,{payload}");
            let bytes = STANDARD.decode(payload).unwrap();
            let cost = raster::raster_pixels("image/avif", &bytes).unwrap_or(0);
            assert_eq!(sanitize::safe_preview_url(&uri, false), cost > 0);
            let html = sanitize::sanitize_artboard_for_viewport(&format!("<img src=\\"{uri}\\">"), None).unwrap();
            assert_eq!(html.contains(&uri), cost > 0);
            cost
        }).collect();
        let rasters: Vec<_> = input["rasterInputs"].as_array().unwrap().iter().map(|uri| {
            let uri = uri.as_str().unwrap();
            let safe = sanitize::safe_preview_url(uri, false);
            let html = sanitize::sanitize_artboard_for_viewport(&format!("<img src=\\"{uri}\\">"), None).unwrap();
            assert_eq!(html.contains(uri), safe);
            if !safe { return 0; }
            let (header, data) = uri.split_once(';').unwrap();
            let (_, payload) = data.split_once(',').unwrap();
            let engine = if payload.ends_with('=') { &STANDARD } else { &STANDARD_NO_PAD };
            let bytes = engine.decode(payload).unwrap();
            raster::raster_pixels(header.strip_prefix("data:").unwrap(), &bytes).unwrap()
        }).collect();
        let html = sanitize::sanitize_artboard_for_viewport(input["fontDocument"].as_str().unwrap(), None).unwrap();
        let sanitized: Vec<_> = input["sanitizerInputs"].as_array().unwrap().iter()
            .map(|html| sanitize::sanitize_artboard_for_viewport(html.as_str().unwrap(), None).unwrap()).collect();
        let css: Vec<_> = input["cssInputs"].as_array().unwrap().iter()
            .map(|css| sanitize::sanitize_css(css.as_str().unwrap())).collect();
        let viewport_board = input["viewportBoard"].as_str().unwrap();
        let viewport_height = artboard_height_meta(viewport_board).unwrap_or_else(|| first_screen_height(390));
        let viewport_html = sanitize::sanitize_artboard_for_viewport(viewport_board, Some(viewport_height)).unwrap();
        json!({ "viewportHeight": viewport_height, "viewportHtml": viewport_html, "widths": widths, "fonts": fonts, "avif": avif, "rasters": rasters, "fontDocument": html, "sanitized": sanitized, "css": css })
    }
}
fn main() {
    let input = serde_json::from_reader(std::fs::File::open("fixtures.json").unwrap()).unwrap();
    println!("{}", screenshot::evaluate(input));
}
`),
    writeFile(join(directory, 'fixtures.json'), JSON.stringify({
      widths: widthCases.map(([html]) => html),
      fonts: fontCases.map(({ uri }) => uri),
      avif: avifCases.map(([, bytes]) => bytes.toString('base64')),
      rasterInputs,
      viewportBoard: declaredViewportBoard,
      fontDocument: fontBudgetDocument.style + fontBudgetDocument.href,
      sanitizerInputs,
      cssInputs,
    })),
  ]);
  const run = spawnSync('cargo', ['run', '--quiet', '--offline'], {
    cwd: directory, encoding: 'utf8', timeout: 80_000,
  });
  if (!requireToolchain && (run.error?.code === 'ENOENT' || /no matching package named|attempting to make an HTTP request, but --offline was specified/.test(run.stderr ?? ''))) {
    t.skip('Rust toolchain or cached crates unavailable');
    return;
  }
  assert.ifError(run.error);
  assert.equal(run.status, 0, run.stderr);
  const rust = JSON.parse(run.stdout);
  assert.equal(rust.viewportHeight, 760);
  assert.match(rust.viewportHtml, /height:calc\(100 \* var\(--pandacode-vh\)\)/);
  for (const [index, [html, width]] of widthCases.entries()) assert.equal(rust.widths[index], width, html);
  for (const [index, { label, cost }] of fontCases.entries()) assert.equal(rust.fonts[index], cost, label);
  for (const [index, [label, , pixels]] of avifCases.entries()) assert.equal(rust.avif[index], pixels, label);
  for (const [index, [label, uri, expectedPixels]] of PARITY_RASTER_CASES.entries()) {
    assert.equal(rust.rasters[index], expectedPixels, `Rust ${label}`);
    assert.equal(studio.rasters[index].ok, expectedPixels > 0, `Studio previewUrl ${label}`);
    assert.equal(studio.rasters[index].cost, expectedPixels, `Studio cost ${label}`);
    assert.equal(studio.rasters[index].kept, expectedPixels > 0, `Studio sanitize ${label}`);
    const benchBudget = { remainingPixels: 16_777_216, remainingFontBytes: 256 * 1024 };
    const benchOk = previewUrl(uri, benchBudget);
    const benchCost = 16_777_216 - benchBudget.remainingPixels;
    const benchHtml = sanitizeUntrustedHtmlString(`<img src="${uri}">`);
    assert.equal(benchOk, expectedPixels > 0, `benchmark previewUrl ${label}`);
    assert.equal(benchCost, expectedPixels, `benchmark cost ${label}`);
    assert.equal(benchHtml, studio.rasters[index].html, `Studio vs benchmark byte-for-byte ${label}`);
  }
  assert.ok(rust.fontDocument.includes(fontBudgetDocument.style));
  assert.ok(!rust.fontDocument.includes(smallFont));
  for (const [index, [label, html, kept, blocked]] of sanitizerCases.entries()) {
    const benchmarkOut = sanitizeUntrustedHtmlString(html);
    assert.equal(benchmarkOut, studio.sanitized[index], `Studio vs benchmark byte-for-byte ${label}`);
    const expectedPieces = Array.isArray(kept) ? kept : [kept];
    for (const [implementation, output] of [["Rust", rust.sanitized[index]], ["Studio", studio.sanitized[index]], ["benchmark", benchmarkOut]]) {
      const context = `${implementation} ${label}`;
      for (const piece of expectedPieces) assert.ok(output.includes(piece), `${context} lost ${piece}: ${output}`);
      if (blocked) assert.doesNotMatch(output, blocked, context);
    }
  }
  // A self-closing foreign `<style />` becomes the same empty `<style></style>` in all three, byte for byte (Rust's
  // `close_foreign_empty_styles` is the reference); the @import after it stays inert text outside any style element.
  const foreignStyle = sanitizerCases.findIndex(([label]) => label === "foreign self-closing style before @import text");
  const rustBody = rust.sanitized[foreignStyle].replace(/^<!doctype html><meta http-equiv="Content-Security-Policy" content="[^"]*">/, "");
  for (const [implementation, output] of [["Rust", rustBody], ["Studio", studio.sanitized[foreignStyle]], ["benchmark", sanitizeUntrustedHtmlString(sanitizerCases[foreignStyle][1])]]) {
    assert.equal(output, "<svg><style></style>@import 'http://x/y';</svg>", `${implementation} foreign self-closing style is byte-identical`);
  }
  for (const [index, [label, css, expected]] of cssCases.entries()) {
    for (const [implementation, output] of [["Rust", rust.css[index]], ["Studio", studio.css[index]], ["benchmark", offlineCss(css)]]) {
      assert.equal(output, expected, `${implementation} CSS ${label}`);
    }
  }
});

test("benchmark renders the live artboard viewport metadata and supports 3200 px", { timeout: 60_000, skip: browserSkip }, async () => {
  const browser = await launchFixtureBrowser();
  try {
    for (const [html, expected] of [[liveWidth, 390], [widthMeta(3200), 3200]]) {
      const dom = await renderBoard(browser, `${html}<h1>Viewport width</h1>`, '', 'light', null, undefined, 30_000, undefined, null);
      assert.equal(dom.width, expected);
      assert.equal(dom.metadataWidth, expected);
    }
  } finally { await browser.close(); }
});

test("renderBoard captures the CSP-protected artboard inside a scriptless Studio iframe", { timeout: 60_000, skip: browserSkip }, async () => {
  const chrome = await launchFixtureBrowser();
  const frames = [];
  const browser = { async newContext(options) {
    assert.equal(options.javaScriptEnabled, false);
    const context = await chrome.newContext(options);
    const newPage = context.newPage.bind(context);
    context.newPage = async () => {
      const page = await newPage();
      const setContent = page.setContent.bind(page);
      page.setContent = async (html, opts) => {
        await setContent(html, opts);
        frames.push(await page.evaluate(() => {
          const iframe = document.querySelector("iframe");
          if (!iframe) return null;
          const doc = iframe.contentDocument, view = iframe.contentWindow;
          const frameStyle = getComputedStyle(iframe);
          return {
            srcdoc: iframe.getAttribute("srcdoc"),
            sandbox: iframe.getAttribute("sandbox"),
            referrerPolicy: iframe.referrerPolicy,
            scrolling: iframe.scrolling,
            border: frameStyle.borderWidth,
            width: iframe.clientWidth,
            height: iframe.clientHeight,
            viewportWidth: doc.documentElement.clientWidth,
            inTopLevel: document.querySelector("input") !== null,
            scheme: view.getComputedStyle(doc.documentElement).colorScheme,
            inputScheme: view.getComputedStyle(doc.querySelector("input")).colorScheme,
            inputColor: view.getComputedStyle(doc.querySelector("input")).backgroundColor,
            injectedScheme: doc.querySelector("style[data-pandacode-tokens]").textContent,
          };
        }));
      };
      return page;
    };
    return context;
  } };
  try {
    const tokensCss = ':root{--color-text:#123456}';
    const html = '<meta name="artboard-width" content="390"><style>h1{color:var(--color-text);background:url(https://x.test/a.png)}</style>'
      + '<h1 onclick="x()">Title &amp; check</h1><p>Native text</p><script>document.title="ran"</script>'
      + '<form><input name="getAttribute" id="submit"></form>';
    const dom = await renderBoard(browser, html, tokensCss, "dark", null, 390, 30_000, undefined, null);
    const dark = frames.at(-1);
    assert.ok(dark, "the artboard loaded inside an iframe");
    assert.equal(dark.sandbox, "allow-same-origin");
    assert.equal(dark.referrerPolicy, "no-referrer");
    assert.equal(dark.scrolling, "no");
    assert.equal(dark.border, "0px");
    assert.equal(dark.width, 390);
    assert.equal(dark.viewportWidth, dark.width);
    assert.equal(dark.height, dom.height);
    assert.equal(dark.height, 200);
    assert.equal(dark.inTopLevel, false);
    assert.equal(dark.scheme, "dark");
    assert.match(dark.injectedScheme, /:root\s*\{\s*color-scheme:\s*dark\b/);
    assert.ok(dark.srcdoc.includes(OFFLINE_CSP_META));
    assert.doesNotMatch(dark.srcdoc, /<script|onclick|x\.test|getAttribute|submit/);
    assert.match(dom.text, /Title & check/);
    assert.equal(dom.metadataWidth, 390);
    assert.doesNotMatch(dom.authoredCss, /forced-color-adjust|#123456/, "the token sheet is not counted as authored CSS");
    assert.match(dom.authoredCss, /h1\{color:var\(--color-text\);background: none\}/);
    assert.equal(dom.customProperties["--color-text"], "#123456");
    const nativeText = dom.textSamples.find(sample => sample.text === "Native text");
    assert.ok(computeContrastRatio(nativeText.foreground, nativeText.background) > 15,
      "contrast uses the dark iframe canvas beneath unpainted artboard content");
    await renderBoard(browser, html, tokensCss, "light", null, 390, 30_000, undefined, null);
    const light = frames.at(-1);
    assert.equal(light.scheme, "light");
    assert.notEqual(dark.inputColor, light.inputColor);
    const darkInline = `<html style="color-scheme: dark">${html.replace('<input ', '<input style="color-scheme: dark" ')}`;
    await renderBoard(browser, darkInline, tokensCss, "light", null, 390, 30_000, undefined, null);
    const explicitLight = frames.at(-1);
    assert.equal(explicitLight.scheme, "light");
    assert.equal(explicitLight.inputScheme, "light");
    assert.equal(explicitLight.inputColor, light.inputColor);
  } finally { await chrome.close(); }
});

test("renderBoard chooses a theme from dominant wrapper paint and resolved text tokens", { timeout: 120_000, skip: browserSkip }, async () => {
  const browser = await launchFixtureBrowser();
  try {
    const html = `<style>body{margin:0}main{height:300px;background:#303030}
      section{background:#fff;width:30px;height:30px}</style><main><section>Sample</section></main>`;
    const tokens = `[data-theme="light"]{--ink:#fefefe;--color-text:var(--ink)}
      [data-theme="dark"]{--ink:#040404;--color-text:var(--ink)}`;
    const main = '<main style="min-height:200px;background:#475569">Nested surface</main>';
    const wrap = (depth) => '<div>'.repeat(depth) + main + '</div>'.repeat(depth);
    const defaultTokens = `[data-theme="light"]{--color-text:#111827}[data-theme="dark"]{--color-text:#f9fafb}`;
    const overriddenWhite = `<html style="--color-text:#fff"><style>body{margin:0;height:200px;background:#fff}
      [data-theme="light"]{--color-text:#fff}[data-theme="dark"]{--color-text:#000}</style><main>White</main>`;
    for (const [source, css, requested, expected] of [
      [html, "", undefined, "dark"],
      [`<div id="app">${main}</div>`, "", undefined, "dark"],
      [wrap(5), "", undefined, "dark"],
      [wrap(6), "", undefined, "dark"],
      [wrap(7), "", undefined, "light"],
      [html, tokens, undefined, "light"],
      [overriddenWhite, "", undefined, "light"],
      [overriddenWhite, defaultTokens, undefined, "light"],
      [overriddenWhite, ":root{--color-text:#fff}", undefined, "light"],
      [html.replace("height:300px", "width:79%;height:300px"), "", undefined, "light"],
      [`<template><html data-theme="light"></html></template>${html}`, "", undefined, "dark"],
      [`<html data-theme="light"><body data-theme="dark">${html}`, "", undefined, "light"],
      [`<body data-theme="dark">${html.replace("#303030", "#fff")}`, "", undefined, "dark"],
      [`<html data-theme="dark">${html}`, "", "light", "light"],
    ]) {
      const dom = await renderBoard(browser, source, css, requested, null, 390, 30_000, undefined, null);
      assert.equal(dom.theme, expected, `${source.slice(0, 50)} (${requested ?? "automatic"})`);
    }
  } finally { await browser.close(); }
});

test("renderBoard selects dark for a dominant slate wrapper over opaque white body paint", { timeout: 120_000, skip: browserSkip }, async () => {
  const browser = await launchFixtureBrowser();
  try {
    const source = '<style>body{margin:0;background:#fff}main{height:200px;background:#475569}</style>'
      + '<div id="app"><main><h1 style="margin:0">Slate wrapper</h1></main></div>';
    for (const [html, requested, expected] of [
      [source, undefined, "dark"],
      [source.replace("body{", "html{"), undefined, "dark"],
      [source.replace("height:200px", "width:79%;height:200px"), undefined, "light"],
      [source.replace("margin:0;background", "margin:0;height:120px;background").replace("height:200px", "height:120px")
        + '<footer style="height:320px">White content</footer>', undefined, "light"],
      ['<html data-theme="light">' + source, undefined, "light"],
      [source, "light", "light"],
    ]) {
      const dom = await renderBoard(browser, html, "", requested, null, 390, 30_000, undefined, null);
      assert.equal(dom.theme, expected, html);
    }
  } finally { await browser.close(); }
});

test("Benchmark, Studio and native CDP choose the same dark wrapper theme in Chrome", { timeout: 120_000, skip: browserSkip }, async t => {
  const { build } = await import("esbuild");
  const repo = fileURLToPath(new URL("..", import.meta.url));
  const studio = await build({
    stdin: {
      contents: `export { computedBoardTheme } from "./src/design-board-embed.ts";`,
      resolveDir: repo,
    },
    bundle: true, write: false, format: "iife", globalName: "studioTheme",
    plugins: [{
      name: "studio-theme-only",
      setup(build) {
        // The embed controls import transcript UI and styles through dom.ts.
        build.onResolve({ filter: /^\.\/dom\.ts$/ }, args => args.importer.endsWith("design-board-embed.ts")
          ? { path: args.path, namespace: "embed-controls" } : undefined);
        build.onLoad({ filter: /.*/, namespace: "embed-controls" }, () => ({
          contents: "export function icon() {} export function isImeKey() {}",
        }));
      },
    }],
  });
  const cdp = await readFile(new URL("../src-tauri/src/design_screenshot/cdp.rs", import.meta.url), "utf8");
  const nativeMeasure = cdp.match(/fn resolve_rendered_theme\([^]*?r#"([^]*?)"#/)?.[1];
  assert.ok(nativeMeasure, "native rendered-theme CDP expression must be present");

  const main = '<main style="height:100px;background:#303030">Dark surface</main>';
  const group = children => '<div style="min-height:1px">' + children.repeat(16) + '</div>';
  const cases = [
    ["wrapper budget",
      group('<div style="width:10px;height:1px"></div>').repeat(4)
        // Non-wrappers would exhaust the budget if counted before matching.
        + group('<span></span>').repeat(2) + '<div>'.repeat(6) + main + '</div>'.repeat(6),
      "dark"],
    ["display contents", '<div style="display:contents">' + main + '</div>', "dark"],
    ["stacked sections",
      '<style>body{height:200px;background:#fff}section{height:35%;background:#303030}</style>'
        + '<section>First dark surface</section><section>Second dark surface</section>',
      "dark"],
    ["dark article on white body",
      '<style>body{height:200px;background:#fff}article{height:160px;background:#303030}</style>'
        + '<article>Dark article surface</article>',
      "dark"],
    ["white artboard overriding --color-text",
      '<style>body{height:200px;background:#fff}[data-theme="light"]{--color-text:#fff}[data-theme="dark"]{--color-text:#000}</style>'
        + '<main>White artboard with overridden text tokens</main>',
      "light"],
  ];

  const browser = await launchFixtureBrowser();
  try {
    const page = await browser.newPage({ viewport: { width: 390, height: 1800 } });
    for (const [label, markup, expected] of cases) {
      await t.test(label, async () => {
        const html = '<style>body{margin:0}</style>' + markup;
        await page.setContent('<iframe id="artboard" sandbox="allow-same-origin" style="display:block;width:390px;height:1800px;border:0"></iframe>');
        await page.locator("#artboard").evaluate((frame, source) => new Promise(resolve => {
          frame.addEventListener("load", resolve, { once: true });
          frame.srcdoc = source;
        }), html);
        await page.addScriptTag({ content: studio.outputFiles[0].text });
        const studioTheme = await page.evaluate(() =>
          window.studioTheme.computedBoardTheme(document.getElementById("artboard").contentDocument));
        assert.equal(studioTheme, expected, "Studio's computed theme");

        const nativeBackground = await page.evaluate(nativeMeasure);
        assert.ok(nativeBackground, "native CDP must find painted background");
        // ThemePalette::for_background compares the default dark and light text inks.
        const nativeRgb = nativeBackground.map(channel => channel * 255);
        const nativeTheme = computeContrastRatio(nativeRgb, "#f9fafb") > computeContrastRatio(nativeRgb, "#111827") ? "dark" : "light";
        assert.equal(nativeTheme, expected, "native CDP theme using the default palette");

        const benchmark = await renderBoard(browser, html, "", undefined, null, 390, 30_000, undefined, null);
        assert.equal(benchmark.theme, expected, "Benchmark's rendered theme");
      });
    }
  } finally { await browser.close(); }
});

test("Studio and benchmark neutralize createRange and DOM layout/namespace clobbering attributes", () => {
  const html = '<form name="createRange"><img name="createRange"><img id="createRange" name="hero">'
    + '<input name="localName"><input name="namespaceURI"><input name="offsetWidth"><input name="offsetHeight">'
    + '<input name="clientWidth"><input name="clientHeight"><input name="clientLeft"><input name="clientTop">'
    + '<input name="scrollWidth"><input name="scrollHeight"><input id="localName" value="ok"></form>';
  const run = spawnSync(process.execPath, ["--experimental-strip-types", "--no-warnings", "--input-type=module", "-e", `
    import { sanitizeUntrustedHtmlString } from './src/design-tokens.ts';
    process.stdout.write(sanitizeUntrustedHtmlString(process.argv[1]));
  `, html], { encoding: "utf8", cwd: new URL("..", import.meta.url), timeout: 30_000 });
  assert.ifError(run.error);
  assert.equal(run.status, 0, run.stderr);
  const benchOut = sanitizeUntrustedHtmlString(html);
  assert.equal(benchOut, run.stdout, "Studio and benchmark must match byte-for-byte");
  for (const [label, output] of [["Studio", run.stdout], ["benchmark", benchOut]]) {
    for (const forbidden of [
      'name="createRange"', 'id="createRange"', 'name="localName"', 'id="localName"',
      'name="namespaceURI"', 'name="offsetWidth"', 'name="offsetHeight"',
      'name="clientWidth"', 'name="clientHeight"', 'name="clientLeft"',
      'name="clientTop"', 'name="scrollWidth"', 'name="scrollHeight"',
    ]) {
      assert.equal(output.includes(forbidden), false, `${label} must strip ${forbidden}: ${output}`);
    }
    assert.ok(output.includes('name="hero"'), `${label} keeps non-clobbering img name`);
    assert.ok(output.includes('value="ok"'), `${label} keeps non-clobbering input value`);
  }
});

test("auditDirectory and collectDom succeed on artboards with createRange, image-alias and layout-property form clobbers", { timeout: 60_000, skip: browserSkip }, async () => {
  const dir = await mkdtemp(join(tmpdir(), "design-bench-clobber-"));
  const browser = await launchBrowser();
  try {
    const clobberHtml = `<!doctype html><meta name="artboard-width" content="390"><style>
        body{margin:0;background:#fff;color:#111;font:16px/1.5 system-ui}
        form{overflow:hidden;width:240px}
      </style>
      <form name="createRange"><p>Document range stays callable</p></form>
      <img name="createRange" alt="photo">
      <image name="hero" id="querySelector">
      <form name="body">
        <image name="getBoundingClientRect">
        <image id="matches">
        <p>Hello</p>
      </form>
      <form>
        <input name="localName" value="a">
        <input name="namespaceURI" value="b">
        <input name="offsetWidth" value="c">
        <input name="offsetHeight" value="d">
        <input name="clientWidth" value="e">
        <input name="clientHeight" value="f">
        <input name="clientLeft" value="g">
        <input name="clientTop" value="h">
        <input name="scrollWidth" value="i">
        <input name="scrollHeight" value="j">
        <span>Form metrics stay readable</span>
      </form>`;
    await writeFile(join(dir, "clobber.html"), clobberHtml);
    const result = await auditDirectory({
      dir,
      out: join(dir, "audit"),
      browser,
      task: { themes: ["light"], artboards: ["clobber.html"] },
    });
    assert.equal(result.artboards.length, 1);
    assert.equal(result.artboards[0].width, 390);
    assert.ok(result.artboards[0].nodeCount >= 1);
    assert.ok(Object.keys(result.artboards[0].snapshots).length >= 1);

    // Also exercise automatic theme detection (collectThemeEvidence) and renderLocal on the image-alias clobber markup.
    const autoDom = await renderBoard(browser, clobberHtml, "", undefined, null, 390, 30_000);
    assert.equal(autoDom.theme, "light");
    assert.equal(autoDom.metadataWidth, 390);
    assert.match(autoDom.text, /Hello/);
  } finally {
    await browser.close();
    await rm(dir, { recursive: true, force: true });
  }
});

test("collectDom and collectThemeEvidence survive raw unsanitized DOM clobbering in Chromium", { timeout: 60_000, skip: browserSkip }, async () => {
  const browser = await launchFixtureBrowser();
  try {
    const page = await browser.newPage({ viewport: { width: 390, height: 600 } });
    const rawClobberHtml = `<!doctype html><html><head><meta name="artboard-width" content="390"><style>
      body{margin:0;background:#1e293b;color:#f8fafc;font:16px/1.5 system-ui}
      form{overflow:hidden;width:240px}
    </style></head><body>
      <image name="hero" id="querySelector">
      <image name="querySelectorAll" id="createRange">
      <form name="documentElement"><input name="head"><input name="fonts"></form>
      <form name="body"><input name="styleSheets"><input name="createTreeWalker"></form>
      <form id="clobbered-form">
        <image name="getBoundingClientRect">
        <image id="matches">
        <image name="children">
        <image name="childNodes">
        <image name="tagName">
        <image name="localName">
        <image name="namespaceURI">
        <image name="id">
        <image name="closest">
        <image name="getAttribute">
        <image name="parentElement">
        <image name="textContent">
        <image name="offsetWidth">
        <image name="offsetHeight">
        <image name="clientWidth">
        <image name="clientHeight">
        <image name="clientLeft">
        <image name="clientTop">
        <image name="scrollWidth">
        <image name="scrollHeight">
        <p>Hello</p>
      </form>
      <main style="height:240px;background:#0f172a"><p>Dark wrapper</p></main>
    </body></html>`;
    await page.setContent(rawClobberHtml, { waitUntil: "load" });
    // Confirm the raw markup genuinely clobbers document and form properties in Chromium.
    const clobbered = await page.evaluate(() => {
      const form = Document.prototype.getElementById.call(document, "clobbered-form");
      return {
        docQuerySelectorClobbered: typeof document.querySelector !== "function",
        docBodyClobbered: document.body?.tagName !== "BODY",
        formRectClobbered: typeof form.getBoundingClientRect !== "function",
        formMatchesClobbered: typeof form.matches !== "function",
      };
    });
    assert.deepEqual(clobbered, {
      docQuerySelectorClobbered: true,
      docBodyClobbered: true,
      formRectClobbered: true,
      formMatchesClobbered: true,
    });

    const dom = await page.evaluate(collectDom);
    assert.ok(dom.nodeCount >= 1);
    assert.match(dom.text, /Hello/);
    assert.ok(dom.textSamples.some((sample) => sample.text.includes("Hello")));
    assert.ok(Object.keys(dom.snapshots).length >= 1);

    const evidence = await page.evaluate(collectThemeEvidence, 6000);
    assert.ok(Array.isArray(evidence.background) && evidence.background[3] > 0);
    assert.ok(Array.isArray(evidence.inks) && evidence.inks.length === 2);
  } finally {
    await browser.close();
  }
});

test("process helper options, fixed paths, LC_ALL=C and cwd pinning filter parent secrets", { timeout: 15_000 }, async () => {
  const secrets = {
    OPENAI_API_KEY: "sk-openai-helper-secret",
    ANTHROPIC_API_KEY: "sk-ant-helper-secret",
    GEMINI_API_KEY: "gemini-helper-secret",
    GITHUB_TOKEN: "ghp_helper_secret",
    AWS_SECRET_ACCESS_KEY: "aws-helper-secret",
    NODE_OPTIONS: "--require=/tmp/hook.js",
    ARBITRARY_SECRET: "helper-secret",
  };
  assert.equal(processHelperCommand({ PATH: "/tmp/evil" }, "linux"), "/bin/ps");
  assert.equal(processHelperCommand({ PATH: "/tmp/evil" }, "darwin"), "/bin/ps");
  assert.equal(
    processHelperCommand({ SystemRoot: "D:\\Win" }, "win32"),
    "D:\\Win\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
  );
  assert.equal(
    processHelperCommand({}, "win32"),
    "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
  );

  const posixOpts = processHelperOptions(
    { PATH: "/usr/bin:/bin", HOME: "/home/tester", LC_ALL: "fr_FR.UTF-8", ...secrets },
    "linux",
  );
  assert.equal(posixOpts.cwd, tmpdir());
  assert.equal(posixOpts.env.PATH, "/usr/bin:/bin");
  assert.equal(posixOpts.env.HOME, "/home/tester");
  assert.equal(posixOpts.env.LC_ALL, "C");
  for (const key of Object.keys(secrets)) {
    assert.equal(Object.hasOwn(posixOpts.env, key), false, `POSIX helper options must drop ${key}`);
  }
  const winOpts = processHelperOptions({ Path: "C:\\Windows\\System32", SystemRoot: "C:\\Windows", ...secrets }, "win32");
  assert.equal(winOpts.cwd, tmpdir());
  assert.deepEqual(winOpts.env, { Path: "C:\\Windows\\System32", SystemRoot: "C:\\Windows" });

  if (process.platform === "win32") return;
  const dir = await mkdtemp(join(tmpdir(), "design-bench-ps-env-"));
  try {
    const envFile = join(dir, "ps-env.txt");
    const cwdFile = join(dir, "ps-cwd.txt");
    const hijackMarker = join(dir, "hijacked.txt");
    const fakePs = join(dir, "ps");
    const quotedEnvFile = `'${envFile.replaceAll("'", "'\\''")}'`;
    const quotedCwdFile = `'${cwdFile.replaceAll("'", "'\\''")}'`;
    const quotedMarker = `'${hijackMarker.replaceAll("'", "'\\''")}'`;
    // Synthetic PID above OS PID_MAX (9999999) avoids colliding with snapshot.child.pid.
    await writeFile(
      fakePs,
      `#!/bin/sh\nenv > ${quotedEnvFile}\npwd -P > ${quotedCwdFile}\nprintf '9999999 1 9999999 1024\\n'\n`,
    );
    await chmod(fakePs, 0o755);
    const hijackedPs = join(dir, "hijack-bin", "ps");
    await mkdir(dirname(hijackedPs), { recursive: true });
    await writeFile(hijackedPs, `#!/bin/sh\necho hijacked > ${quotedMarker}\nexit 1\n`);
    await chmod(hijackedPs, 0o755);

    const { NODE_OPTIONS: nodeOptionsSecret, ...childSecrets } = secrets;
    const run = spawnSync(process.execPath, ["--input-type=module", "-e", `
      import assert from 'node:assert/strict';
      import { checkBrowserMemory, posixProcessSnapshot, sampleBrowserRssBytes } from './benchmarks/design-bench/audit.mjs';
      process.env.NODE_OPTIONS = ${JSON.stringify(nodeOptionsSecret)};
      const liveRss = await checkBrowserMemory({ process: () => ({ pid: process.pid }) }, 16 * 1024 * 1024 * 1024);
      assert.ok(liveRss > 0, 'checkBrowserMemory should read real /bin/ps and ignore hijacked PATH ps');
      const rows = await posixProcessSnapshot(${JSON.stringify(fakePs)});
      const rss = sampleBrowserRssBytes(rows, 9999999, 1024).rss;
      assert.equal(rss, 1024 * 1024);
    `], {
      encoding: "utf8",
      timeout: 10_000,
      cwd: new URL("..", import.meta.url),
      env: { ...process.env, LC_ALL: "fr_FR.UTF-8", PATH: `${dirname(hijackedPs)}:${process.env.PATH || ""}`, ...childSecrets },
    });
    assert.ifError(run.error);
    assert.equal(run.status, 0, run.stderr);
    assert.equal(existsSync(hijackMarker), false, "posixProcessSnapshot must invoke fixed /bin/ps, not PATH ps");
    const psEnv = new Map(
      (await readFile(envFile, "utf8"))
        .split(/\r?\n/)
        .filter(Boolean)
        .map(line => {
          const split = line.indexOf("=");
          return [line.slice(0, split), line.slice(split + 1)];
        }),
    );
    assert.equal(psEnv.has("PATH"), true, "ps helper must keep PATH");
    assert.equal(psEnv.get("LC_ALL"), "C", "ps helper must force LC_ALL=C");
    for (const key of Object.keys(secrets)) {
      assert.equal(psEnv.has(key), false, `ps helper must not inherit ${key}`);
    }
    const observedCwd = (await readFile(cwdFile, "utf8")).trim();
    assert.equal(await realpath(observedCwd), await realpath(tmpdir()), "ps helper must pin cwd to tmpdir");
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("POSIX python3 -I fs-safe helpers enforce minimal env allowlist, LC_ALL=C and pinned tmpdir cwd", { timeout: 15_000 }, async () => {
  const {
    ensurePrivateDir,
    finishPosixSnapshot,
    openPinnedRoot,
    posixPythonEnvironment,
    posixPythonOptions,
    readBoundedFile,
    writeSafeFile,
  } = await import("../benchmarks/design-bench/fs-safe.mjs");
  const secrets = {
    OPENAI_API_KEY: "sk-openai-python-secret",
    ANTHROPIC_API_KEY: "sk-ant-python-secret",
    GEMINI_API_KEY: "gemini-python-secret",
    GITHUB_TOKEN: "ghp_python_secret",
    AWS_SECRET_ACCESS_KEY: "aws-python-secret",
    NODE_OPTIONS: "--require=/tmp/hook.js",
    PYTHONPATH: "/tmp/poison-pythonpath",
    PYTHONSTARTUP: "/tmp/poison-startup.py",
    ARBITRARY_SECRET: "python-secret",
  };
  const env = posixPythonEnvironment({
    PATH: "/usr/bin:/bin",
    TMPDIR: "/tmp",
    LC_ALL: "fr_FR.UTF-8",
    HOME: "/home/tester",
    ...secrets,
  });
  assert.deepEqual(env, { LC_ALL: "C", PATH: "/usr/bin:/bin", TMPDIR: "/tmp" });
  const opts = posixPythonOptions({ encoding: "buffer" }, { PATH: "/usr/bin:/bin", ...secrets });
  assert.equal(opts.cwd, tmpdir());
  assert.equal(opts.encoding, "buffer");
  assert.deepEqual(opts.env, { LC_ALL: "C", PATH: "/usr/bin:/bin" });
  for (const key of Object.keys(secrets)) {
    assert.equal(Object.hasOwn(opts.env, key), false, `POSIX python3 helper must strip ${key}`);
  }

  if (process.platform === "win32") return;
  const dir = await mkdtemp(join(tmpdir(), "design-bench-py-env-"));
  try {
    const privateDir = join(dir, "priv");
    const file = join(privateDir, "hello.txt");
    const run = spawnSync(process.execPath, ["--input-type=module", "-e", `
      import assert from 'node:assert/strict';
      import { execFileSync } from 'node:child_process';
      import { existsSync, readFileSync, readlinkSync } from 'node:fs';
      import { lstat, mkdir, realpath } from 'node:fs/promises';
      import { tmpdir } from 'node:os';
      import { join } from 'node:path';
      import {
        ensurePrivateDir,
        finishPosixSnapshot,
        openPinnedRoot,
        readBoundedFile,
        writeSafeFile,
      } from './benchmarks/design-bench/fs-safe.mjs';

      const privateDir = ${JSON.stringify(privateDir)};
      const file = ${JSON.stringify(file)};
      await ensurePrivateDir(privateDir);
      await writeSafeFile(file, 'hello-safe', privateDir);
      assert.equal(await readBoundedFile(file, 64, 'utf8', privateDir), 'hello-safe');

      const pinned = await openPinnedRoot(privateDir);
      try {
        assert.equal((await pinned.read('hello.txt', 64)).toString('utf8'), 'hello-safe');
        const psLines = execFileSync('/bin/ps', ['-axo', 'pid=,ppid=,comm='], { encoding: 'utf8' })
          .trim().split(/\\r?\\n/).map(line => line.trim());
        const childLine = psLines.find(line => {
          const [, ppid, ...rest] = line.split(/\\s+/);
          return Number(ppid) === process.pid && /python/i.test(rest.join(' '));
        });
        assert.ok(childLine, 'Expected active python3 -I child for openPinnedRoot');
        const childPid = Number(childLine.split(/\\s+/)[0]);
        if (process.platform === 'linux') {
          const cmdline = readFileSync('/proc/' + childPid + '/cmdline', 'utf8').split('\\0');
          assert.ok(cmdline.includes('-I'), 'Live python3 child must run in isolated mode (-I)');
          const rawEnv = readFileSync('/proc/' + childPid + '/environ', 'utf8').split('\\0').filter(Boolean);
          const envMap = new Map(rawEnv.map(entry => [entry.slice(0, entry.indexOf('=')), entry.slice(entry.indexOf('=') + 1)]));
          assert.equal(envMap.get('LC_ALL'), 'C');
          for (const key of ${JSON.stringify(Object.keys(secrets))}) {
            assert.equal(envMap.has(key), false, 'Live python3 child must not inherit ' + key);
          }
          assert.equal(await realpath(readlinkSync('/proc/' + childPid + '/cwd')), await realpath(tmpdir()));
        } else if (process.platform === 'darwin') {
          const envDump = execFileSync('/bin/ps', ['eww', '-p', String(childPid), '-o', 'command='], { encoding: 'utf8' });
          assert.ok(envDump.includes(' -I '), 'Live python3 child must run in isolated mode (-I)');
          assert.ok(envDump.includes('LC_ALL=C'), 'Live python3 child must set LC_ALL=C');
          for (const secretValue of ${JSON.stringify(Object.values(secrets))}) {
            assert.equal(envDump.includes(secretValue), false, 'Live python3 child must not inherit secret value');
          }
          if (existsSync('/usr/sbin/lsof')) {
            const lsofOut = execFileSync('/usr/sbin/lsof', ['-a', '-p', String(childPid), '-d', 'cwd', '-Fn'], { encoding: 'utf8' });
            const cwdEntry = lsofOut.split(/\\r?\\n/).find(line => line.startsWith('n'));
            assert.ok(cwdEntry, 'Expected lsof cwd line for live python3 child');
            assert.equal(await realpath(cwdEntry.slice(1)), await realpath(tmpdir()));
          }
        }
      } finally {
        await pinned.close();
      }

      const snapBase = join(privateDir, 'snap');
      const stage = join(snapBase, 'stage-1');
      await mkdir(stage, { recursive: true });
      const info = await lstat(stage, { bigint: true });
      await finishPosixSnapshot(snapBase, stage, info.dev + ':' + info.ino, '', 'commit');
    `], {
      encoding: "utf8",
      timeout: 15_000,
      cwd: new URL("..", import.meta.url),
      env: { ...process.env, LC_ALL: "fr_FR.UTF-8", ...secrets, NODE_OPTIONS: undefined },
    });
    assert.ifError(run.error);
    assert.equal(run.status, 0, run.stderr);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("freezeCssMotion ignores CSS strings, escapes and comments so following rules are never truncated", () => {
  const cases = [
    [
      "string containing @keyframes opener",
      '.a::before { content: "@keyframes {"; } .keep { color: red; }',
      ['content: "@keyframes {"', '.keep { color: red; }'],
      [],
    ],
    [
      "single-quoted string containing @keyframes opener",
      ".a::before { content: '@keyframes {'; } .keep { color: red; }",
      ["content: '@keyframes {'", '.keep { color: red; }'],
      [],
    ],
    [
      "comment containing @keyframes opener",
      '/* @keyframes { */ .keep { color: teal; }',
      ['.keep { color: teal; }'],
      [],
    ],
    [
      "double-quoted closing brace and escaped quote inside @keyframes",
      '@keyframes spin { from { content: "}"; } to { content: "\\"}}"; } } .keep { color: blue; }',
      ['.keep { color: blue; }'],
      [/@keyframes/i, /\bspin\b/],
    ],
    [
      "single-quoted closing brace and comment brace inside @keyframes",
      "@keyframes pulse { from { content: '}'; } /* } */ to { opacity: 1; } } .keep { color: green; }",
      ['.keep { color: green; }'],
      [/@keyframes/i, /\bpulse\b/],
    ],
    [
      "quoted @keyframes name containing brace",
      '@keyframes "a{b" { from { opacity: 0; } } .keep { color: purple; }',
      ['.keep { color: purple; }'],
      [/@keyframes/i],
    ],
    [
      "motion-like text inside content string and semicolon inside animation string",
      '.a::before { content: "run animation: fast"; } .b { animation: "a;b" 1s; color: navy; }',
      ['content: "run animation: fast"', 'color: navy;'],
      [/animation:\s*"a;b"/i],
    ],
  ];
  const inputs = cases.map(([, css]) => css);
  const run = spawnSync(process.execPath, ["--experimental-strip-types", "--no-warnings", "--input-type=module", "-e", `
    import { freezeCssMotion, offlineCss, sanitizeUntrustedHtmlString } from './src/design-tokens.ts';
    const inputs = JSON.parse(process.argv[1]);
    process.stdout.write(JSON.stringify(inputs.map(css => ({
      frozen: freezeCssMotion(css),
      offline: offlineCss(css, { freezeMotion: true }),
      html: sanitizeUntrustedHtmlString('<style>' + css + '</style>', { freezeMotion: true }),
    }))));
  `, JSON.stringify(inputs)], { encoding: "utf8", cwd: new URL("..", import.meta.url), timeout: 30_000 });
  assert.ifError(run.error);
  assert.equal(run.status, 0, run.stderr);
  const studio = JSON.parse(run.stdout);
  for (const [index, [label, css, kept, dropped]] of cases.entries()) {
    const bench = {
      frozen: freezeCssMotion(css),
      offline: offlineCss(css, { freezeMotion: true }),
      html: sanitizeUntrustedHtmlString(`<style>${css}</style>`, { freezeMotion: true }),
    };
    assert.deepEqual(bench, studio[index], `Studio vs benchmark drift for ${label}`);
    for (const [kind, output] of [["freezeCssMotion", bench.frozen], ["offlineCss", bench.offline], ["html", bench.html]]) {
      for (const piece of kept) assert.ok(output.includes(piece), `${label} (${kind}) lost ${piece}: ${output}`);
      for (const pattern of dropped) assert.doesNotMatch(output, pattern, `${label} (${kind}) kept ${pattern}: ${output}`);
    }
  }
});

test("providerEnvironment and browserEnvironment strip dot, relative and empty PATH entries", () => {
  assert.equal(
    filterAbsolutePathEntries(":.:/usr/local/bin::./local/bin:relative/dir:/usr/bin:../bin:/bin:", "linux"),
    "/usr/local/bin:/usr/bin:/bin",
  );
  assert.equal(filterAbsolutePathEntries(".:./rel:rel::", "linux"), "");
  assert.equal(
    filterAbsolutePathEntries('.;C:\\Windows\\System32;;relative;"C:\\Program Files\\Node";', "win32"),
    'C:\\Windows\\System32;"C:\\Program Files\\Node"',
  );

  const provEnv = providerEnvironment("codex", {
    PATH: ".:/usr/bin::./bin:rel:/bin:",
    HOME: "/home/test",
  }, "linux");
  assert.equal(provEnv.PATH, "/usr/bin:/bin");

  const provOnlyRelative = providerEnvironment("codex", {
    PATH: ".:./bin:rel::",
    HOME: "/home/test",
  }, "linux");
  assert.equal(Object.hasOwn(provOnlyRelative, "PATH"), false, "empty sanitized PATH must be omitted so POSIX execvp cannot search CWD");

  const browEnv = browserEnvironment({
    PATH: "::.:/usr/bin:./bin:rel:/bin:",
    HOME: "/home/test",
  }, {}, "linux");
  assert.equal(browEnv.PATH, "/usr/bin:/bin");

  const browOnlyRelative = browserEnvironment({
    PATH: ":.:relative::",
    HOME: "/home/test",
  }, {}, "linux");
  assert.equal(Object.hasOwn(browOnlyRelative, "PATH"), false, "browserEnvironment must omit empty sanitized PATH");

  const browWinEnv = browserEnvironment(
    { Path: ".;C:\\Windows\\System32;;relative;C:\\Tools;" },
    {},
    "win32",
  );
  assert.equal(browWinEnv.Path, "C:\\Windows\\System32;C:\\Tools");
});

test("POSIX provider launcher resolves bare commands only from absolute PATH dirs and never executes workspace binaries", {
  skip: process.platform === "win32",
  timeout: 15_000,
}, async (t) => {
  const root = await mkdtemp(join(tmpdir(), "bench-posix-path-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const workspace = join(root, "workspace");
  const safeBin = join(root, "safe-bin");
  const logDir = join(root, "logs");
  await mkdir(workspace, { recursive: true });
  await mkdir(safeBin, { recursive: true });
  await mkdir(logDir, { recursive: true });

  const plantedMarker = join(root, "planted-ran.txt");
  const planted = join(workspace, "codex");
  await writeFile(planted, `#!/bin/sh\necho PLANTED > ${JSON.stringify(plantedMarker)}\necho planted-version\nexit 0\n`);
  await chmod(planted, 0o755);

  const safeCli = join(safeBin, "codex");
  await writeFile(safeCli, `#!/bin/sh\necho safe-cli-ok\nexit 0\n`);
  await chmod(safeCli, 0o755);

  const origPath = process.env.PATH;
  const origCodex = process.env.PANDACODE_BENCH_CODEX;
  t.after(() => {
    if (origPath === undefined) delete process.env.PATH;
    else process.env.PATH = origPath;
    if (origCodex === undefined) delete process.env.PANDACODE_BENCH_CODEX;
    else process.env.PANDACODE_BENCH_CODEX = origCodex;
  });
  delete process.env.PANDACODE_BENCH_CODEX;

  // 1. PATH starting with `.` or empty `::` ahead of safeBin must resolve safeBin/codex, never workspace/codex.
  for (const hostilePath of [`.:${safeBin}`, `::${safeBin}`, `:${safeBin}:`, `./workspace:${safeBin}`]) {
    process.env.PATH = hostilePath;
    const result = await invokeProvider({
      provider: "codex",
      allowUnsandboxed: true,
      cwd: workspace,
      logDir,
      phase: "safe-resolution",
      prompt: "hello",
      timeoutMs: 10_000,
    });
    assert.equal(result.stdout.trim(), "safe-cli-ok");
    assert.equal(existsSync(plantedMarker), false, `workspace binary must never execute for PATH=${hostilePath}`);
  }

  // 2. When PATH contains only relative/empty segments, invokeProvider and providerVersion fail closed without executing workspace/codex.
  for (const emptyOrRelativePath of [".", ".:", "::", ".:./workspace"]) {
    process.env.PATH = emptyOrRelativePath;
    await assert.rejects(
      invokeProvider({
        provider: "codex",
        allowUnsandboxed: true,
        cwd: workspace,
        logDir,
        phase: "unresolvable",
        prompt: "hello",
        timeoutMs: 10_000,
      }),
      /Provider executable not found: codex/,
    );
    const probe = await providerVersion("codex");
    assert.equal(probe.providerVersion, null);
    assert.match(probe.providerVersionError, /Provider executable not found: codex/);
    assert.equal(existsSync(plantedMarker), false, `workspace binary must never execute for PATH=${emptyOrRelativePath}`);
  }

  // 3. Relative command overrides (e.g. ./codex) are rejected cleanly before entering workspace.
  process.env.PATH = safeBin;
  for (const relativeCmd of ["./codex", "workspace/codex", "../workspace/codex"]) {
    process.env.PANDACODE_BENCH_CODEX = relativeCmd;
    await assert.rejects(
      invokeProvider({
        provider: "codex",
        allowUnsandboxed: true,
        cwd: workspace,
        logDir,
        phase: "relative-override",
        prompt: "hello",
        timeoutMs: 10_000,
      }),
      /bare name or absolute path/i,
    );
    const probe = await providerVersion("codex");
    assert.equal(probe.providerVersion, null);
    assert.match(probe.providerVersionError, /bare name or absolute path/i);
    assert.equal(existsSync(plantedMarker), false, `relative command ${relativeCmd} must never execute workspace binary`);
  }

  // 4. Non-executable regular file in an absolute PATH dir is skipped by resolvePosixProviderExecutable.
  const nonExecDir = join(root, "non-exec-bin");
  await mkdir(nonExecDir, { recursive: true });
  await writeFile(join(nonExecDir, "codex"), "#!/bin/sh\necho non-exec\n");
  await chmod(join(nonExecDir, "codex"), 0o644);
  assert.equal(resolvePosixProviderExecutable("codex", `${nonExecDir}:${safeBin}`), safeCli);
});

test("PANDACODE_TEST_CHROME rejects relative paths and non-executable targets before spawning", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "bench-chrome-override-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const origChrome = process.env.PANDACODE_TEST_CHROME;
  t.after(() => {
    if (origChrome === undefined) delete process.env.PANDACODE_TEST_CHROME;
    else process.env.PANDACODE_TEST_CHROME = origChrome;
  });

  for (const relativePath of ["./chrome", "chrome", "bin/chrome", "../chrome"]) {
    assert.throws(() => validateChromeExecutable(relativePath, "linux"), /PANDACODE_TEST_CHROME must be an absolute path/);
    assert.throws(() => validateChromeExecutable(relativePath, "win32"), /PANDACODE_TEST_CHROME must be an absolute path/);
    process.env.PANDACODE_TEST_CHROME = relativePath;
    await assert.rejects(launchBrowser(), /PANDACODE_TEST_CHROME must be an absolute path/);
  }

  if (process.platform !== "win32") {
    const nonExec = join(dir, "not-executable-chrome");
    await writeFile(nonExec, "#!/bin/sh\nexit 0\n");
    await chmod(nonExec, 0o644);
    process.env.PANDACODE_TEST_CHROME = nonExec;
    await assert.rejects(launchBrowser(), /PANDACODE_TEST_CHROME is not executable/);

    process.env.PANDACODE_TEST_CHROME = dir;
    await assert.rejects(launchBrowser(), /PANDACODE_TEST_CHROME must point to a regular executable file/);

    process.env.PANDACODE_TEST_CHROME = join(dir, "missing-chrome");
    await assert.rejects(launchBrowser(), /PANDACODE_TEST_CHROME must point to a regular executable file/);
  }
});

test("resolveWindowsProviderExecutable rejects relative and drive-relative paths and resolves bare commands from sanitized PATH and PATHEXT", () => {
  const existing = new Set([
    "c:\\tools\\codex.exe",
    "c:\\program files\\codex\\tool.cmd",
    "\\\\server\\share\\bin\\claude.exe",
    "c:\\custom\\codex.cmd",
    "c:\\custom\\codex.exe",
  ]);
  const isFile = (candidate) => existing.has(candidate.toLowerCase());

  // Relative paths with `/` or `\`, drive-relative, root-relative, incomplete UNC, and dot segments are rejected.
  for (const invalid of [
    "./evil",
    "./evil.exe",
    "sub\\codex.exe",
    "..\\bin\\tool.cmd",
    "dir/tool.exe",
    "C:foo.exe",
    "D:sub\\codex.exe",
    "\\Windows\\codex.exe",
    "/Windows/codex.exe",
    "\\\\server",
    ".",
    "..",
  ]) {
    assert.throws(
      () => resolveWindowsProviderExecutable(invalid, "C:\\Tools", ".COM;.EXE;.BAT;.CMD", isFile),
      /bare name or absolute path/i,
      `expected relative/drive-relative path ${invalid} to be rejected`,
    );
  }
  for (const malformed of ["", "codex\0.exe"]) {
    assert.throws(
      () => resolveWindowsProviderExecutable(malformed, "C:\\Tools", ".COM;.EXE;.BAT;.CMD", isFile),
      /Invalid provider executable/i,
    );
  }

  // Explicit drive-rooted and UNC absolute paths resolve directly (honoring PATHEXT if extensionless).
  assert.equal(
    resolveWindowsProviderExecutable("C:\\Tools\\codex.exe", "", undefined, isFile),
    "C:\\Tools\\codex.exe",
  );
  assert.equal(
    resolveWindowsProviderExecutable("C:\\Tools\\codex", "", undefined, isFile).toLowerCase(),
    "c:\\tools\\codex.exe",
  );
  assert.equal(
    resolveWindowsProviderExecutable("\\\\server\\share\\bin\\claude", "", undefined, isFile).toLowerCase(),
    "\\\\server\\share\\bin\\claude.exe",
  );

  // Bare commands resolve strictly from sanitized PATH (dropping `.`, relative, drive-relative, root-relative, empty entries).
  assert.equal(
    filterAbsolutePathEntries('.;C:rel;\\drive-rel;/root-rel;;relative;C:\\Tools;"C:\\Program Files\\Codex";\\\\server\\share\\bin', "win32"),
    'C:\\Tools;"C:\\Program Files\\Codex";\\\\server\\share\\bin',
  );
  const hostilePath = '.;./workspace;sub\\bin;C:rel;\\Windows;;"C:\\Program Files\\Codex";C:\\Tools';
  assert.equal(
    resolveWindowsProviderExecutable("codex", hostilePath, undefined, isFile).toLowerCase(),
    "c:\\tools\\codex.exe",
  );
  assert.equal(
    resolveWindowsProviderExecutable("tool", hostilePath, undefined, isFile).toLowerCase(),
    "c:\\program files\\codex\\tool.cmd",
  );
  // Custom PATHEXT order takes precedence over default `.COM;.EXE;.BAT;.CMD`.
  assert.equal(
    resolveWindowsProviderExecutable("codex", "C:\\Custom", ".CMD;.EXE", isFile),
    "C:\\Custom\\codex.CMD",
  );
  assert.equal(
    resolveWindowsProviderExecutable("codex", "C:\\Custom", ".EXE;.CMD", isFile),
    "C:\\Custom\\codex.EXE",
  );

  // Empty, undefined, or relative-only searchPath fails closed with ENOENT and never falls back to process.env.PATH.
  for (const emptyOrRelative of [undefined, "", ".;.\\workspace;C:rel;\\Windows;::"]) {
    assert.throws(
      () => resolveWindowsProviderExecutable("codex", emptyOrRelative, undefined, () => true),
      (error) => error.code === "ENOENT" && /Provider executable not found: codex/.test(error.message),
    );
  }
});

test("providerEnvironment honors Windows OS runtime allowlist case-insensitively and preserves POSIX hygiene", () => {
  const source = {
    Path: '.;C:rel;\\drive-rel;C:\\Windows\\System32;"C:\\Program Files\\Node";',
    SystemRoot: "C:\\Windows",
    ComSpec: "C:\\Windows\\System32\\cmd.exe",
    USERPROFILE: "C:\\Users\\tester",
    AppData: "C:\\Users\\tester\\AppData\\Roaming",
    LOCALAPPDATA: "C:\\Users\\tester\\AppData\\Local",
    Temp: "C:\\Users\\tester\\AppData\\Local\\Temp",
    tmp: "C:\\Users\\tester\\AppData\\Local\\Temp",
    PathExt: ".COM;.EXE;.BAT;.CMD",
    windir: "C:\\Windows",
    ProgramData: "C:\\ProgramData",
    ProgramFiles: "C:\\Program Files",
    "ProgramFiles(x86)": "C:\\Program Files (x86)",
    CommonProgramFiles: "C:\\Program Files\\Common Files",
    openai_api_key: "sk-win-selected",
    Xdg_Config_Home: "C:\\Users\\tester\\.config",
    ANTHROPIC_API_KEY: "sk-unrelated",
    AWS_SECRET_ACCESS_KEY: "aws-secret",
    GITHUB_TOKEN: "ghp-secret",
    NODE_OPTIONS: "--require=evil.js",
    ARBITRARY_SECRET: "top-secret",
    OMITTED: undefined,
  };

  const winEnv = providerEnvironment("codex", source, "win32");
  assert.deepEqual(winEnv, {
    Path: 'C:\\Windows\\System32;"C:\\Program Files\\Node"',
    SystemRoot: "C:\\Windows",
    ComSpec: "C:\\Windows\\System32\\cmd.exe",
    USERPROFILE: "C:\\Users\\tester",
    AppData: "C:\\Users\\tester\\AppData\\Roaming",
    LOCALAPPDATA: "C:\\Users\\tester\\AppData\\Local",
    Temp: "C:\\Users\\tester\\AppData\\Local\\Temp",
    tmp: "C:\\Users\\tester\\AppData\\Local\\Temp",
    PathExt: ".COM;.EXE;.BAT;.CMD",
    windir: "C:\\Windows",
    ProgramData: "C:\\ProgramData",
    ProgramFiles: "C:\\Program Files",
    "ProgramFiles(x86)": "C:\\Program Files (x86)",
    CommonProgramFiles: "C:\\Program Files\\Common Files",
    openai_api_key: "sk-win-selected",
    Xdg_Config_Home: "C:\\Users\\tester\\.config",
  });

  const winOnlyRelativePath = providerEnvironment("codex", { Path: ".;C:rel;\\drive-rel;", SystemRoot: "C:\\Windows" }, "win32");
  assert.deepEqual(winOnlyRelativePath, { SystemRoot: "C:\\Windows" });

  // POSIX preserves strict case-sensitive allowlisting and omits Windows-only OS runtime vars.
  const posixEnv = providerEnvironment(
    "codex",
    {
      PATH: ".:/usr/bin:/bin",
      HOME: "/home/tester",
      OPENAI_API_KEY: "sk-posix",
      SYSTEMROOT: "C:\\Windows",
      COMSPEC: "C:\\Windows\\System32\\cmd.exe",
      APPDATA: "C:\\Users\\tester\\AppData\\Roaming",
      PROGRAMFILES: "C:\\Program Files",
      openai_api_key: "wrong-case",
    },
    "linux",
  );
  assert.deepEqual(posixEnv, {
    PATH: "/usr/bin:/bin",
    HOME: "/home/tester",
    OPENAI_API_KEY: "sk-posix",
  });
});

test("generated gallery.html CSP uses exact SHA-256 script-src hash and strict lockdown directives", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "design-bench-gallery-csp-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=", "base64");
  await writeFile(join(dir, "screen.png"), png);
  const metrics = { tokenAdherence: 0, wcagContrastPassRate: 100, layoutIntegrity: 100, typographyCraft: 100, antiSlopScore: 100, crossScreenConsistency: 100, overallScore: 90 };
  const board = { name: "home.html", theme: "light", width: 390, height: 1, screenshot: "screen.png" };
  const summary = (arm) => ({
    ...reportProvenance,
    provider: "mock",
    model: "deterministic",
    runId: arm,
    taskDefinitionHash: "same",
    runtime: { browserVersion: "155" },
    runs: [{ task: "test", arm, wallClockMs: 1, bytesWritten: 1, totalFileBytes: 1, audit: { metrics, artboards: [board], scoredArtboards: ["home.html"] } }],
  });
  const beforePath = join(dir, "before.json");
  const afterPath = join(dir, "after.json");
  const reportDir = join(dir, "report");
  await writeFile(beforePath, JSON.stringify(summary("before")));
  await writeFile(afterPath, JSON.stringify(summary("after")));

  await generateReport(beforePath, afterPath, reportDir);
  const gallery = await readFile(join(reportDir, "gallery.html"), "utf8");
  const cspMatch = gallery.match(/<meta\s+http-equiv="Content-Security-Policy"\s+content="([^"]+)">/);
  assert.ok(cspMatch, "gallery.html must include a Content-Security-Policy meta tag");
  const directives = new Set(cspMatch[1].split(";").map((part) => part.trim()).filter(Boolean));
  const scriptMatches = [...gallery.matchAll(/<script>([\s\S]*?)<\/script>/g)];
  assert.equal(scriptMatches.length, 1, "gallery.html must contain exactly one inline <script> block");
  const expectedHash = createHash("sha256").update(scriptMatches[0][1], "utf8").digest("base64");
  assert.equal(directives.has("script-src 'unsafe-inline'"), false, "gallery.html CSP must not allow script-src 'unsafe-inline'");
  assert.ok(
    directives.has(`script-src 'sha256-${expectedHash}'`),
    `gallery.html CSP must include exact script-src 'sha256-${expectedHash}'`,
  );
  for (const required of [
    "default-src 'none'",
    "img-src data:",
    "style-src 'unsafe-inline'",
    "connect-src 'none'",
    "object-src 'none'",
    "frame-src 'none'",
    "base-uri 'none'",
    "form-action 'none'",
  ]) {
    assert.ok(directives.has(required), `gallery.html CSP missing directive: ${required}`);
  }
});

test("validateChromeExecutable rejects Windows drive-relative paths, traversal and non-file targets", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "bench-chrome-win-"));
  t.after(() => rm(dir, { recursive: true, force: true }));

  for (const badWinPath of [
    "\\chrome.exe",
    "\\Program Files\\Google\\Chrome\\chrome.exe",
    "/chrome.exe",
    "C:chrome.exe",
    "D:sub\\chrome.exe",
    "\\\\server",
    "C:\\Program Files\\..\\chrome.exe",
    "C:/Program Files/../chrome.exe",
    "\\\\server\\share\\..\\chrome.exe",
  ]) {
    assert.throws(
      () => validateChromeExecutable(badWinPath, "win32", () => true),
      /PANDACODE_TEST_CHROME must be an absolute path/,
      `expected Windows path ${JSON.stringify(badWinPath)} to be rejected`,
    );
  }

  assert.throws(
    () => validateChromeExecutable("/usr/bin/../bin/chrome", "linux", () => true),
    /PANDACODE_TEST_CHROME must be an absolute path/,
  );

  // Regular-file check must run on win32 as well (rejecting missing paths and directories).
  assert.throws(
    () => validateChromeExecutable("C:\\NonExistent\\Chrome\\chrome.exe", "win32"),
    /PANDACODE_TEST_CHROME must point to a regular executable file/,
  );
  assert.throws(
    () => validateChromeExecutable("C:\\Program Files\\Google\\Chrome", "win32", () => false),
    /PANDACODE_TEST_CHROME must point to a regular executable file/,
  );
  assert.throws(
    () => validateChromeExecutable("\\\\server\\share\\chrome.exe", "win32", () => false),
    /PANDACODE_TEST_CHROME must point to a regular executable file/,
  );

  // Valid strict Windows drive-rooted and UNC paths succeed when they point to a regular file.
  assert.equal(
    validateChromeExecutable("C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe", "win32", () => true),
    "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
  );
  assert.equal(
    validateChromeExecutable("C:/Program Files/Google/Chrome/chrome.exe", "win32", () => true),
    "C:/Program Files/Google/Chrome/chrome.exe",
  );
  assert.equal(
    validateChromeExecutable("\\\\server\\share\\chrome.exe", "win32", () => true),
    "\\\\server\\share\\chrome.exe",
  );
});

test("resolveChromeExecutable uses platform-specific defaults and never falls back to macOS paths on Linux or Windows", () => {
  const linuxProbed = [];
  assert.throws(
    () => resolveChromeExecutable({}, "linux", (candidate) => {
      linuxProbed.push(candidate);
      return false;
    }),
    /No Chrome\/Chromium executable found for platform linux.*PANDACODE_TEST_CHROME/,
  );
  assert.ok(linuxProbed.length > 0);
  assert.equal(
    linuxProbed.some((p) => p.includes("/Applications/Google Chrome.app")),
    false,
    "Linux resolution must never probe the macOS Google Chrome.app bundle",
  );
  assert.equal(
    resolveChromeExecutable({}, "linux", (candidate) => candidate === "/usr/bin/chromium"),
    "/usr/bin/chromium",
  );
  assert.equal(
    resolveChromeExecutable({}, "linux", (candidate) => candidate === "/opt/google/chrome/chrome" || candidate === "/usr/bin/chromium"),
    "/opt/google/chrome/chrome",
  );

  const darwinProbed = [];
  assert.equal(
    resolveChromeExecutable({}, "darwin", (candidate) => {
      darwinProbed.push(candidate);
      return candidate === "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
    }),
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  );
  assert.deepEqual(darwinProbed, ["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"]);
  assert.throws(
    () => resolveChromeExecutable({}, "darwin", () => false),
    /No Chrome\/Chromium executable found for platform darwin.*PANDACODE_TEST_CHROME/,
  );

  const winProbed = [];
  assert.throws(
    () => resolveChromeExecutable({ ProgramFiles: "relative\\bad", LOCALAPPDATA: "C:\\Users\\test\\AppData\\Local" }, "win32", (candidate) => {
      winProbed.push(candidate);
      return false;
    }),
    /No Chrome\/Chromium executable found for platform win32.*PANDACODE_TEST_CHROME/,
  );
  assert.equal(
    winProbed.some((p) => p.includes("/Applications/Google Chrome.app") || p.startsWith("relative")),
    false,
    "Windows resolution must ignore relative ProgramFiles and never probe macOS paths",
  );
  assert.equal(
    resolveChromeExecutable(
      { LOCALAPPDATA: "C:\\Users\\test\\AppData\\Local" },
      "win32",
      (candidate) => candidate === "C:\\Users\\test\\AppData\\Local\\Google\\Chrome\\Application\\chrome.exe",
    ),
    "C:\\Users\\test\\AppData\\Local\\Google\\Chrome\\Application\\chrome.exe",
  );

  assert.throws(
    () => resolveChromeExecutable({ PANDACODE_TEST_CHROME: "./relative-chrome" }, "linux", () => true),
    /PANDACODE_TEST_CHROME must be an absolute path/,
  );
});

test("auditDirectory rejects invalid and reserved .html artboard filenames before auditing", async (t) => {
  for (const valid of ["home.html", "v2.home_screen-1.html", "foundations.html", "con2.html", "com0.html", `${"a".repeat(64)}.html`]) {
    assert.equal(validateArtboardFilename(valid), valid);
  }
  for (const invalid of [
    ".html",
    "..html",
    ".hidden.html",
    "foo..html",
    "a..b.html",
    "CON.html",
    "con.v2.html",
    "PRN.html",
    "aux.screen.html",
    "NUL.html",
    "com1.html",
    "COM9.extra.html",
    "lpt1.html",
    "LPT9.v1.html",
    "bad\x01.html",
    "bad\x1f.html",
    "bad\n.html",
    "dir/home.html",
    "dir\\home.html",
    "space name.html",
    `${"a".repeat(65)}.html`,
    "home.htm",
  ]) {
    assert.throws(
      () => validateArtboardFilename(invalid),
      /Invalid artboard filename/,
      `expected ${JSON.stringify(invalid)} to be rejected`,
    );
  }

  const diskCases = [
    ".html",
    "..html",
    "a..b.html",
    "foo..html",
    ...(process.platform === "win32" ? [] : ["CON.html", "con.v2.html", "bad\x01.html", "bad\x1f.html"]),
  ];
  for (const badName of diskCases) {
    const root = await mkdtemp(join(tmpdir(), "bench-artboard-name-"));
    t.after(() => rm(root, { recursive: true, force: true }));
    const designDir = join(root, "design");
    const outDir = join(root, "out");
    await mkdir(designDir, { recursive: true });
    await writeFile(join(designDir, "home.html"), "<!doctype html><body>Home</body>");
    await writeFile(join(designDir, badName), "<!doctype html><body>Bad</body>");

    await assert.rejects(
      auditDirectory({
        dir: designDir,
        out: outDir,
        browser: {},
        task: { themes: ["light"], artboards: ["home.html"] },
      }),
      /Invalid artboard filename/,
      `auditDirectory must reject ${JSON.stringify(badName)}`,
    );
    assert.equal(existsSync(outDir), false, `auditDirectory must fail before creating outputs for ${JSON.stringify(badName)}`);
  }
});

test("posixPythonEnvironment strips dot, relative and empty PATH entries and omits empty PATH", async () => {
  const { posixPythonEnvironment, posixPythonOptions } = await import("../benchmarks/design-bench/fs-safe.mjs");

  const stripped = posixPythonEnvironment({
    PATH: ":/usr/bin::./bin",
    TMPDIR: "/tmp",
  });
  assert.deepEqual(stripped, { LC_ALL: "C", PATH: "/usr/bin", TMPDIR: "/tmp" });

  const mixed = ":.:/usr/local/bin::./local/bin:relative/dir:/usr/bin:../bin:/bin:";
  assert.equal(
    posixPythonEnvironment({ PATH: mixed }).PATH,
    filterAbsolutePathEntries(mixed, "posix"),
  );
  assert.equal(
    posixPythonEnvironment({ PATH: mixed }).PATH,
    "/usr/local/bin:/usr/bin:/bin",
  );

  for (const emptyOrRelative of ["", ".:rel", ":.:./bin:../bin::", "::"]) {
    const env = posixPythonEnvironment({ PATH: emptyOrRelative, TMPDIR: "/tmp" });
    assert.equal(
      Object.hasOwn(env, "PATH"),
      false,
      `posixPythonEnvironment must omit PATH for ${JSON.stringify(emptyOrRelative)}`,
    );
    assert.deepEqual(env, { LC_ALL: "C", TMPDIR: "/tmp" });
  }

  const opts = posixPythonOptions({}, { PATH: ":/usr/bin::./bin", TMPDIR: "/tmp" });
  assert.equal(opts.cwd, tmpdir());
  assert.deepEqual(opts.env, { LC_ALL: "C", PATH: "/usr/bin", TMPDIR: "/tmp" });

  const omittedOpts = posixPythonOptions({}, { PATH: ".:rel" });
  assert.equal(Object.hasOwn(omittedOpts.env, "PATH"), false);
  assert.deepEqual(omittedOpts.env, { LC_ALL: "C" });
});

test("providerVersion pins child cwd to a fresh private empty temp directory and removes it afterward", async (t) => {
  const previousCodex = process.env.PANDACODE_BENCH_CODEX;
  t.after(() => {
    if (previousCodex === undefined) delete process.env.PANDACODE_BENCH_CODEX;
    else process.env.PANDACODE_BENCH_CODEX = previousCodex;
  });

  // 1. Verify pinned cwd option and cleanup on both normal completion and spawn failure.
  process.env.PANDACODE_BENCH_CODEX = process.execPath;
  const expectedPrefix = join(tmpdir(), "design-bench-ver-");
  let observedCwd;
  const okResult = await providerVersion("codex", (_cmd, _args, options) => {
    observedCwd = options.cwd;
    assert.equal(typeof observedCwd, "string");
    assert.ok(observedCwd.startsWith(expectedPrefix), `expected cwd under ${expectedPrefix}, got ${observedCwd}`);
    assert.notEqual(observedCwd, process.cwd());
    assert.equal(existsSync(observedCwd), true);
    const child = Object.assign(new EventEmitter(), {
      stdout: new PassThrough(),
      stderr: new PassThrough(),
    });
    queueMicrotask(() => {
      child.stdout.end("stub 2.0\n");
      child.stderr.end();
      child.emit("exit", 0, null);
      child.emit("close", 0, null);
    });
    return child;
  });
  assert.deepEqual(okResult, { providerVersion: "stub 2.0", providerVersionError: null });
  assert.equal(existsSync(observedCwd), false, "providerVersion must remove its temporary cwd after completion");

  let failedCwd;
  const errResult = await providerVersion("codex", (_cmd, _args, options) => {
    failedCwd = options.cwd;
    assert.ok(failedCwd.startsWith(expectedPrefix), `expected cwd under ${expectedPrefix}, got ${failedCwd}`);
    assert.notEqual(failedCwd, observedCwd, "each providerVersion call must use a fresh temporary directory");
    assert.equal(existsSync(failedCwd), true);
    throw new Error("spawn-failure");
  });
  assert.deepEqual(errResult, { providerVersion: null, providerVersionError: "spawn-failure" });
  assert.equal(existsSync(failedCwd), false, "providerVersion must remove its temporary cwd even on spawn failure");

  // 2. Verify a real spawned child process observes the isolated empty private temp cwd on POSIX.
  if (process.platform !== "win32") {
    const dir = await mkdtemp(join(tmpdir(), "design-bench-ver-test-"));
    t.after(() => rm(dir, { recursive: true, force: true }));
    const stub = join(dir, "codex-probe.mjs");
    await writeFile(
      stub,
      "#!/usr/bin/env node\nimport { readdirSync, statSync } from 'node:fs';\nconsole.log(JSON.stringify({ cwd: process.cwd(), entries: readdirSync(process.cwd()), mode: statSync(process.cwd()).mode & 0o777 }));\n",
    );
    await chmod(stub, 0o755);
    process.env.PANDACODE_BENCH_CODEX = stub;

    const realResult = await providerVersion("codex");
    assert.equal(realResult.providerVersionError, null);
    const observed = JSON.parse(realResult.providerVersion);
    const canonicalTmp = await realpath(tmpdir());
    assert.ok(
      observed.cwd.startsWith(join(canonicalTmp, "design-bench-ver-")),
      `real child cwd must live under ${canonicalTmp} with design-bench-ver- prefix, got ${observed.cwd}`,
    );
    assert.notEqual(observed.cwd, await realpath(process.cwd()));
    assert.deepEqual(observed.entries, [], "providerVersion temp cwd must be empty");
    assert.equal(observed.mode, 0o700, "providerVersion temp cwd must be private (0700)");
    assert.equal(existsSync(observed.cwd), false, "providerVersion must remove its temporary cwd after child exit");
  }
});

test("Linux /proc memory sampling deduplicates shared Chrome binary mappings while catching private memory DoS", async () => {
  assert.equal(
    parseLinuxSmapsRollupPssBytes("5500-7fff ---p 0 00:00 0 [rollup]\nRss: 245120 kB\nPss: 68432 kB\n"),
    68432 * 1024,
  );
  assert.equal(parseLinuxSmapsRollupPssBytes(""), null);
  assert.deepEqual(
    parseLinuxStatusMemoryBytes("Name:\tchrome\nVmRSS:\t245120 kB\nRssAnon:\t41200 kB\nRssFile:\t195000 kB\nRssShmem:\t8920 kB\n"),
    {
      anon: 41200 * 1024,
      file: 195000 * 1024,
      shmem: 8920 * 1024,
      vmRss: 245120 * 1024,
      hasBreakdown: true,
    },
  );
  assert.deepEqual(parseLinuxStatusMemoryBytes("Name:\tchrome\nState:\tZ (zombie)\n"), {
    anon: 0, file: 0, shmem: 0, vmRss: 0, hasBreakdown: true,
  });
  assert.deepEqual(parseLinuxStatusMemoryBytes("Name:\tchrome\nVmRSS:\t12000 kB\n"), {
    anon: 12000 * 1024, file: 0, shmem: 0, vmRss: 12000 * 1024, hasBreakdown: false,
  });

  // 1. Exact kernel PSS sum when all /proc/<pid>/smaps_rollup files are readable.
  const rows = [
    { pid: 101, rss: "320000" },
    { pid: 102, rss: "240000" },
    { pid: 103, rss: "240000" },
    { pid: 104, rss: "250000" },
    { pid: 105, rss: "340000" },
  ];
  const pssMap = new Map([
    ["/proc/101/smaps_rollup", "Rss: 320000 kB\nPss: 120000 kB\n"],
    ["/proc/102/smaps_rollup", "Rss: 240000 kB\nPss: 40000 kB\n"],
    ["/proc/103/smaps_rollup", "Rss: 240000 kB\nPss: 40000 kB\n"],
    ["/proc/104/smaps_rollup", "Rss: 250000 kB\nPss: 50000 kB\n"],
    ["/proc/105/smaps_rollup", "Rss: 340000 kB\nPss: 140000 kB\n"],
  ]);
  const pssTotal = await sampleLinuxProcessMemoryBytes(rows, 1024, async (p) => pssMap.get(p));
  assert.equal(pssTotal, (120000 + 40000 + 40000 + 50000 + 140000) * 1024);
  assert.ok(pssTotal < MAX_BROWSER_RSS_BYTES);

  // 2. Sandboxed Chromium helpers return EACCES on smaps_rollup (PR_SET_DUMPABLE=0):
  // fall back to world-readable /proc/<pid>/status (sum(RssAnon) + sum(RssShmem) + max(RssFile)).
  const eacces = () => Object.assign(new Error("EACCES"), { code: "EACCES" });
  const enoent = () => Object.assign(new Error("ENOENT"), { code: "ENOENT" });
  const statusMap = new Map([
    ["/proc/101/status", "VmRSS:\t320000 kB\nRssAnon:\t80000 kB\nRssFile:\t220000 kB\nRssShmem:\t20000 kB\n"],
    ["/proc/102/status", "VmRSS:\t240000 kB\nRssAnon:\t20000 kB\nRssFile:\t218000 kB\nRssShmem:\t2000 kB\n"],
    ["/proc/103/status", "VmRSS:\t240000 kB\nRssAnon:\t20000 kB\nRssFile:\t218000 kB\nRssShmem:\t2000 kB\n"],
    ["/proc/104/status", "VmRSS:\t250000 kB\nRssAnon:\t30000 kB\nRssFile:\t215000 kB\nRssShmem:\t5000 kB\n"],
    ["/proc/105/status", "VmRSS:\t340000 kB\nRssAnon:\t100000 kB\nRssFile:\t210000 kB\nRssShmem:\t30000 kB\n"],
  ]);
  const statusTotal = await sampleLinuxProcessMemoryBytes(rows, 1024, async (p) => {
    if (p === "/proc/101/smaps_rollup") return "Rss: 320000 kB\nPss: 120000 kB\n";
    if (p.endsWith("/smaps_rollup")) throw eacces();
    return statusMap.get(p);
  });
  // Naive ps sum would be 1,390,000 kB (> 1 GiB); deduplicated footprint is 529,000 kB (~516 MiB).
  assert.equal(statusTotal, (80000 + 20000 + 20000 + 30000 + 100000 + 20000 + 2000 + 2000 + 5000 + 30000 + 220000) * 1024);
  assert.ok(statusTotal < MAX_BROWSER_RSS_BYTES);

  // 3. Adversarial private memory DoS in renderer still trips MAX_BROWSER_RSS_BYTES.
  const bombMap = new Map(statusMap);
  bombMap.set("/proc/105/status", "VmRSS:\t1200000 kB\nRssAnon:\t950000 kB\nRssFile:\t210000 kB\nRssShmem:\t40000 kB\n");
  const bombTotal = await sampleLinuxProcessMemoryBytes(rows, 1024, async (p) => {
    if (p.endsWith("/smaps_rollup")) throw eacces();
    return bombMap.get(p);
  });
  assert.ok(bombTotal > MAX_BROWSER_RSS_BYTES, `Expected renderer memory bomb (${bombTotal}) to exceed 1 GiB`);

  // 4. Exited helpers (ENOENT) contribute 0; unreadable status (EACCES) fails closed to ps RSS.
  const mixedTotal = await sampleLinuxProcessMemoryBytes(
    [{ pid: 201, rss: "100" }, { pid: 202, rss: "500" }],
    1024,
    async (p) => {
      if (p.startsWith("/proc/201/")) throw enoent();
      throw eacces();
    },
  );
  assert.equal(mixedTotal, 500 * 1024);
});

test("comparePngOutsideRegions tolerates 2 CSS px glyph overhang around pinned regions and flags outside regressions", () => {
  const makePng = (width, height, draw) => {
    const chunk = (type, data) => {
      const len = Buffer.alloc(4);
      len.writeUInt32BE(data.length, 0);
      const t = Buffer.from(type, "ascii");
      const crc = Buffer.alloc(4);
      crc.writeUInt32BE(crc32(Buffer.concat([t, data])) >>> 0, 0);
      return Buffer.concat([len, t, data, crc]);
    };
    const ihdr = Buffer.alloc(13);
    ihdr.writeUInt32BE(width, 0);
    ihdr.writeUInt32BE(height, 4);
    ihdr[8] = 8; // 8-bit
    ihdr[9] = 6; // RGBA
    const stride = width * 4;
    const raw = Buffer.alloc((stride + 1) * height);
    for (let y = 0; y < height; y++) {
      raw[y * (stride + 1)] = 0;
      for (let x = 0; x < width; x++) {
        const [r, g, b, a] = draw(x, y);
        const off = y * (stride + 1) + 1 + x * 4;
        raw[off] = r; raw[off + 1] = g; raw[off + 2] = b; raw[off + 3] = a;
      }
    }
    return Buffer.concat([
      Buffer.from("89504e470d0a1a0a", "hex"),
      chunk("IHDR", ihdr),
      chunk("IDAT", deflateSync(raw)),
      chunk("IEND", Buffer.alloc(0)),
    ]);
  };
  const white = () => [255, 255, 255, 255];
  const before = makePng(60, 40, white);
  // Pinned element at CSS x=10, y=5, w=10, h=5 => device pixels [20..40) x [10..20).
  const region = { x: 10, y: 5, width: 10, height: 5 };
  // Glyph left-sidebearing overhang 2 device pixels (1 CSS px) left of mask boundary (x=18, 19).
  const overhang = makePng(60, 40, (x, y) => (x === 18 || x === 19) && y === 12 ? [36, 36, 35, 255] : [255, 255, 255, 255]);
  assert.equal(comparePngOutsideRegions(before, overhang, [region]).regressionFree, true);
  assert.equal(comparePngOutsideRegions(before, overhang, [region]).changedPixels, 0);
  // Zero margin still detects exact boundary overhang when explicitly requested.
  assert.equal(comparePngOutsideRegions(before, overhang, [region], 2, 0).changedPixels, 2);
  // Real regression far outside the 2 CSS px (4 device px) margin is always caught.
  const regression = makePng(60, 40, (x, y) => x === 5 && y === 30 ? [36, 36, 35, 255] : [255, 255, 255, 255]);
  const regResult = comparePngOutsideRegions(before, regression, [region]);
  assert.equal(regResult.regressionFree, false);
  assert.equal(regResult.changedPixels, 1);
});

test("comment-revision remains regression-free with negative-sidebearing fonts", { timeout: 120_000, skip: browserSkip }, async () => {
  const task = tasks.find((t) => t.id === "comment-revision");
  const browser = await launchBrowser();
  const root = await mkdtemp(join(tmpdir(), "design-bench-rev-font-"));
  try {
    for (const font of ["Georgia", "Arial"]) {
      const seedDir = join(root, `${font}-seed`);
      const afterDir = join(root, `${font}-after`);
      const outDir = join(root, `${font}-out`);
      await mkdir(seedDir);
      await mkdir(afterDir);
      for (const name of [...task.artboards, "comments.json"]) {
        const content = await readFile(new URL(`../benchmarks/design-bench/fixtures/revision/${name}`, import.meta.url), "utf8");
        await writeFile(join(seedDir, name), content.replace("system-ui", font));
      }
      const files = await mockFiles(task, "after", "generate");
      for (const [name, content] of Object.entries(files)) {
        await writeFile(join(afterDir, name), content.replace("system-ui", font));
      }
      const seed = await auditDirectory({ dir: seedDir, out: join(outDir, "seed"), task, browser, relativeTo: outDir });
      const after = await auditDirectory({ dir: afterDir, out: join(outDir, "after"), task, browser, relativeTo: outDir, seed: seed.artboards });
      assert.equal(after.revision.commentPassRate, 100, font);
      assert.equal(after.revision.unintendedRegressions.length, 0, font);
      assert.equal(after.revision.regressionFree, true, `${font}: ${JSON.stringify(after.revision.pixelComparisons)}`);
      assert.ok(after.revision.pixelComparisons.every((p) => p.changedPixels === 0), font);
    }
  } finally {
    await browser.close();
    await rm(root, { recursive: true, force: true });
  }
});
