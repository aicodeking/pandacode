#!/usr/bin/env node
import {
  readFile,
  mkdir,
  copyFile,
  lstat,
  access,
  mkdtemp,
  realpath,
  rename,
  rm,
} from "node:fs/promises";
import { join, resolve, dirname, relative, isAbsolute } from "node:path";
import { pathToFileURL, fileURLToPath } from "node:url";
import { createHash, randomUUID } from "node:crypto";
import { tmpdir } from "node:os";
import { parseArgs } from "node:util";
import { selectTasks, V1_PROMPT, TOKEN_SCHEMA } from "./tasks.mjs";
import { auditDirectory, closeAfterFailure, launchBrowser, MAX_TOKENS_BYTES, compileTokensCss, serializeTokens, stripHiddenText, TokenValidationError } from "./audit.mjs";
export { MAX_TOKENS_BYTES, compileTokensCss, serializeTokens };
import { mockFiles } from "./mock.mjs";
import {
  invokeProvider,
  requireProviderSandbox,
  providerVersion,
  readClarification,
} from "./providers.mjs";
import { generateReport, taskFixtureNames } from "./report.mjs";
import { decodeUtf8, ensurePrivateDir, finishPosixSnapshot, openPinnedRoot, readBoundedDirEntries, readBoundedFile, validateNoLinksDir, writeSafeFile } from "./fs-safe.mjs";

export const MAX_DESIGN_ENTRIES = 100;
const MAX_CONSTITUTION_BYTES = 256 * 1024;
const MAX_ARTIFACT_BYTES = 2 * 1024 * 1024;
const MAX_TOTAL_ARTIFACT_BYTES = 16 * 1024 * 1024;

const hash = (b) => createHash("sha256").update(b).digest("hex");
async function exists(path) {
  try {
    await access(path);
    return true;
  } catch (e) {
    if (e.code === "ENOENT") return false;
    throw e;
  }
}

export async function inventory(dir) {
  await validateNoLinksDir(dir);
  const files = [];
  let total = 0;
  const entries = await readBoundedDirEntries(dir, MAX_DESIGN_ENTRIES);
  for (const entry of entries) {
    if (entry.isSymbolicLink())
      throw new Error(`Symlinks are not benchmark artifacts: ${entry.name}`);
    if (entry.isFile()) {
      const remaining = MAX_TOTAL_ARTIFACT_BYTES - total;
      const bytes = await readBoundedFile(
        join(dir, entry.name), Math.min(MAX_ARTIFACT_BYTES, remaining), undefined, dir,
      ).catch(error => {
        throw new Error(`${remaining < MAX_ARTIFACT_BYTES ? "Total artifact" : "Artifact"}: ${error.message}`, { cause: error });
      });
      total += bytes.length;
      files.push({
        name: entry.name,
        size: bytes.length,
        sha256: hash(bytes),
        bytes,
      });
    }
  }
  return files.sort((a, b) => a.name.localeCompare(b.name));
}
function observedWrites(before, after) {
  const old = new Map(before.map((f) => [f.name, f]));
  return after
    .filter((f) => old.get(f.name)?.sha256 !== f.sha256)
    .reduce((n, f) => n + f.size, 0);
}
export function changedBytes(before, after) {
  const old = new Map(before.map((f) => [f.name, f.bytes]));
  const changed = after.reduce((sum, f) => {
    const a = old.get(f.name) || Buffer.alloc(0),
      b = f.bytes;
    old.delete(f.name);
    let start = 0,
      end = 0;
    while (start < Math.min(a.length, b.length) && a[start] === b[start])
      start++;
    while (
      end < Math.min(a.length, b.length) - start &&
      a[a.length - 1 - end] === b[b.length - 1 - end]
    )
      end++;
    return sum + Math.max(a.length, b.length) - start - end;
  }, 0);
  return changed + [...old.values()].reduce((sum, bytes) => sum + bytes.length, 0);
}
async function json(path, data, root) {
  await writeSafeFile(path, JSON.stringify(data, null, 2) + "\n", root);
}
async function materialize(workspace, dir, files) {
  for (const [name, content] of Object.entries(files)) {
    if (!/^[\w.-]+$/.test(name)) throw new Error("Unsafe mock artifact name");
    await writeSafeFile(join(dir, name), content, workspace);
  }
}
// Token CSS comes from `compileTokensCss` (audit.mjs), which matches native
// `design/system.rs::token_key` and `compile_tokens` (sorted BTreeMap order).

/** Largest screenshot copied into a refinement workspace as feedback. */
const MAX_FEEDBACK_IMAGE_BYTES = 20 * 1024 * 1024;

export async function copyFeedbackImage(out, workspace, board) {
  const image = join(workspace, "feedback", `${board.name}-${board.theme}.png`);
  const bytes = await readBoundedFile(join(out, board.screenshot), MAX_FEEDBACK_IMAGE_BYTES, undefined, out);
  await writeSafeFile(image, bytes, workspace);
  return image;
}

/** Check all provider-controlled design paths before reading or compiling any file. */
export async function validateDesignDirectory(workspace) {
  const parent = join(workspace, ".pandacode"), dir = join(parent, "design");
  for (const path of [parent, dir]) await validateNoLinksDir(path);
  let count = 0;
  const walk = async (path) => {
    const entries = await readBoundedDirEntries(path, MAX_DESIGN_ENTRIES);
    count += entries.length;
    if (count > MAX_DESIGN_ENTRIES)
      throw new Error(`Design directory exceeds entry limit (${MAX_DESIGN_ENTRIES})`);
    for (const { name } of entries) {
      const child = join(path, name), stat = await lstat(child);
      if (stat.isSymbolicLink()) throw new Error(`Symlinked design artifact refused: ${name}`);
      // Directory nlink counts include child/parent entries, unlike file hardlinks.
      if (stat.isDirectory()) await walk(child);
      else if (!stat.isFile() || stat.nlink !== 1)
        throw new Error(`Hardlinked or non-regular design artifact refused: ${name}`);
    }
  };
  await walk(dir);
  return dir;
}

function parseTokensJson(bytes) {
  let json;
  try {
    json = decodeUtf8(bytes, "tokens.json");
  } catch {
    throw new TokenValidationError("tokens.json is not valid UTF-8");
  }
  try {
    return JSON.parse(json);
  } catch {
    // JSON.parse diagnostics can quote arbitrary bytes from the provider's output.
    throw new TokenValidationError("tokens.json is not valid JSON");
  }
}

export async function compileWorkspaceTokens(workspace) {
  const dir = await validateDesignDirectory(workspace);
  let bytes;
  try {
    bytes = await readBoundedFile(join(dir, "tokens.json"), MAX_TOKENS_BYTES, undefined, workspace);
  } catch (error) {
    if (error.code === "ENOENT") return;
    throw error;
  }
  const tokens = parseTokensJson(bytes);
  const css = compileTokensCss(tokens);
  await writeSafeFile(join(dir, "tokens.json"), serializeTokens(tokens), workspace);
  await writeSafeFile(join(dir, "tokens.css"), css, workspace);
}

export async function createTaskWorkspace() {
  const repository = await realpath(fileURLToPath(new URL("../../", import.meta.url)));
  const temp = await realpath(tmpdir());
  const rel = relative(repository, temp);
  if (!rel || (!rel.startsWith("..") && !isAbsolute(rel))) throw new Error("Temporary workspaces must be outside the repository");
  // Refuse a TMPDIR located inside any repository, so ancestor instructions cannot leak.
  for (let parent = temp; ; parent = dirname(parent)) {
    if (await exists(join(parent, ".git"))) throw new Error("TMPDIR must be outside git repositories");
    if (parent === dirname(parent)) break;
  }
  return mkdtemp(join(temp, "pandacode-design-bench-"));
}

export async function snapshotWorkspace(workspace, base, out, priorIdentity) {
  // Windows pins every ancestor without delete sharing through publication.
  const lease = process.platform === "win32" ? await openPinnedRoot(base) : null;
  let stage, identity;
  const id = stat => stat.dev + ":" + stat.ino;
  const destination = join(base, "workspace");
  const previous = join(base, ".previous-" + randomUUID());
  try {
    stage = await mkdtemp(join(base, ".snapshot-"));
    identity = id(await lstat(stage, { bigint: true }));
    for (const sub of ["", "fixtures", "protocol", ".pandacode/design"]) {
      const source = join(workspace, sub);
      if (!(await exists(source))) continue;
      if (!(await lstat(source)).isDirectory() || (await realpath(source)) !== source)
        throw new Error("Workspace artifact directory escaped through a link");
      const target = join(stage, sub);
      await ensurePrivateDir(target);
      for (const file of await inventory(source)) await writeSafeFile(join(target, file.name), file.bytes, out);
    }
    if (lease) {
      if (priorIdentity) {
        if (id(await lstat(destination, { bigint: true })) !== priorIdentity) throw new Error("Previous snapshot changed");
        await rename(destination, previous);
      } else if (await exists(destination)) throw new Error("Snapshot destination already exists");
      try { await rename(stage, destination); }
      catch (error) {
        if (priorIdentity) await rename(previous, destination);
        throw error;
      }
      if (priorIdentity) await rm(previous, { recursive: true });
    } else await finishPosixSnapshot(base, stage, identity, priorIdentity, "publish");
    stage = null;
    return identity;
  } finally {
    try {
      if (stage && identity && await exists(stage)) {
        if (lease) {
          if (id(await lstat(stage, { bigint: true })) === identity) await rm(stage, { recursive: true });
        } else await finishPosixSnapshot(base, stage, identity, priorIdentity, "discard");
      }
    } finally { await lease?.close(); }
  }
}

const commonPrompt = (task) =>
  `Task: ${task.id}\n${task.brief}\n\nRequired files: ${task.artboards.join(", ")}. Artboard width: ${task.width}px. Required themes: ${task.themes.join(", ")}; use data-theme on html and prefers-color-scheme where useful. Write artifacts in .pandacode/design/. Remote assets and scripts are unavailable. Put ALL artboard styles inline in <style>; the harness injects tokens.css, but no other local or remote stylesheet links will load. Do not install dependencies, spawn other agents, access the network or edit outside this workspace. Existing fixtures are under fixtures/. Read any seeded .pandacode/design/comments.json before editing. Do not change this brief. Do not use external skills or a separate browser/audit tool. Keep HTML/CSS concise; aim for at most 24 KiB per target artboard, reusing classes rather than repeating styles or decorative SVG geometry. End after producing the requested files.`;
export function generationPrompt(task, arm, clarification) {
  const protocol =
    arm === "before"
      ? `${V1_PROMPT}\n\nDo not create tokens.json, tokens.css, system.md or foundations.html. There is no design-system or audit-feedback protocol in this baseline. Use inline stylesheets in self-contained HTML.`
      : `Design Studio v2 protocol:\nCreate/extract a coherent tokens.json using this exact shape: ${JSON.stringify(TOKEN_SCHEMA)}. The harness compiles tokens.json into tokens.css after each phase using Studio's exact kebab-case compiler: textMuted becomes --color-text-muted, sectionTitle becomes --text-section-title; use --color-*, --font-*, --text-*, --space-*, --radius-*, --shadow-* variables. Edit tokens.json rather than hand-writing tokens.css. extra is a FLAT map of original custom-property names to SINGLE CSS VALUES, never CSS rules, selectors or blocks. Values cannot contain semicolons, braces, angle brackets, backslashes, control characters, URL loaders or comments. Never put darkOverrides or a whole stylesheet in tokens.json; theme overrides belong in the artboard inline style. ALWAYS include <meta name="artboard-width" content="${task.width}"> in every artboard, matching the requested viewport. When matching a repo, preserve ALL existing CSS custom properties (--ds-*, --bg, --text, etc.) in tokens.json extra (unprefixed original names) and artboard CSS rather than replacing or renaming them. Keep theme-specific overrides from the fixture in artboard CSS. Theme selectors are CSS only; never render literal attribute text like DATA-THEME="LIGHT" into visible UI. Write system.md as a short Design Constitution governing hierarchy, spacing, palette, accessibility, icon usage and craft. Create foundations.html showing the actual system, then the required target artboards, consuming the shared tokens. Artboard scripts are disabled. For revision tasks use surgical text/style patches and preserve unpinned elements. Resolve applied comments by changing their status in comments.json. You will receive one rendered audit/screenshot feedback pass.\n${clarification ? `User preference answers (deterministic simulated user):\n${JSON.stringify(cleanPromptData(clarification.answers), null, 2)}` : ""}`;
  return `${protocol}\n\n${commonPrompt(task)}`;
}
// Scrub strings before serialization, so JSON cannot escape controls into the prompt.
function cleanPromptData(value, allowNewlines = false) {
  if (typeof value === "string") return stripHiddenText(value, allowNewlines);
  if (Array.isArray(value)) return value.map(item => cleanPromptData(item, allowNewlines));
  if (value && typeof value === "object") return Object.fromEntries(
    Object.entries(value).map(([key, item]) => [stripHiddenText(key), cleanPromptData(item, allowNewlines)]),
  );
  return value;
}

export function buildRefinementPrompt({ task, audit, images, clarification }) {
  task = cleanPromptData(task, true);
  audit = cleanPromptData(audit);
  images = cleanPromptData(images);
  const answers = cleanPromptData(clarification?.answers ?? []);
  return `Design Studio self-critique: inspect the rendered PNGs below and this exact structured audit report. Respect system.md and the user's answers. Edit tokens.json for token fixes: the harness recompiles tokens.css after this phase, so hand-written tokens.css edits will be replaced. ALWAYS preserve <meta name=\"artboard-width\" content=\"${task.width}\"> matching the requested viewport. Use the Studio kebab-case CSS names (textMuted becomes --color-text-muted). Fix contrast, overflow, touch targets, hardcoded styles and craft issues in ONE refinement pass. This is a bounded review: choose at most three high-impact fixes from the supplied audit, prioritize shared token contrast and width/overflow, and use at most eight file-tool calls. Do not exhaustively restyle every failing node or rebuild the system. Aim to finish within 120 seconds. Inspect the supplied PNGs once; if image inspection is unavailable, explicitly say so in critique.md and use the structured DOM evidence. Keep critique.md under 120 words and finish after saving the fixes. Use surgical patches, preserving successful details; do not rewrite every screen. Maintain the tokens/constitution/foundations artifacts. Record your visual self-critique in .pandacode/design/critique.md. For seeded comment revisions preserve unpinned elements and resolve comments only after applying their exact request.\nPNG paths:\n${images.join("\n")}\n\nUSER PREFERENCE ANSWERS:\n${JSON.stringify(answers, null, 2)}\n\nAUDIT REPORT:\n${JSON.stringify(audit, null, 2)}\n\n${commonPrompt(task)}`;
}
/** Baseline (v1) runs must not contain any Design Studio v2 protocol artifact. */
export const BASELINE_FORBIDDEN_ARTIFACTS = Object.freeze(["tokens.json", "tokens.css", "system.md", "foundations.html"]);

export async function validateArtifacts(dir, task, arm) {
  const required = arm === "before" ? task.artboards : [...task.artboards, ...BASELINE_FORBIDDEN_ARTIFACTS];
  for (const name of required) {
    const st = await lstat(join(dir, name));
    const limit = name.endsWith(".html") ? 512 * 1024 : name === "system.md" ? MAX_CONSTITUTION_BYTES : MAX_TOKENS_BYTES;
    if (!st.isFile() || st.nlink !== 1 || st.size > limit)
      throw new Error(`Invalid or oversized artifact ${name}`);
  }
  if (arm === "before") {
    for (const name of BASELINE_FORBIDDEN_ARTIFACTS)
      if (await exists(join(dir, name)))
        throw new Error(`Baseline protocol violation: ${name}`);
  } else {
    const tokens = parseTokensJson(await readBoundedFile(join(dir, "tokens.json"), MAX_TOKENS_BYTES, undefined, dir));
    for (const key of Object.keys(TOKEN_SCHEMA).filter((k) => k !== "extra"))
      if (tokens[key] === undefined)
        throw new Error(`Missing token field: ${key}`);
  }
}
/** Hash original fixture bytes after proving they decode as strict UTF-8, before any provider launch. */
export function fixtureHash(bytes, name) {
  decodeUtf8(bytes, `Fixture ${name}`);
  return hash(bytes);
}
export async function runBenchmark(options) {
  const {
    arm = "both",
    provider = "mock",
    taskIds,
    out: requestedOut,
    model,
    timeoutMs = 300_000,
    allowUnsandboxed = process.env.PANDACODE_BENCH_ALLOW_UNSANDBOXED === "1",
  } = options;
  if (
    !["before", "after", "both"].includes(arm) ||
    !["codex", "claude", "kimi", "antigravity", "opencode", "mock"].includes(
      provider,
    )
  )
    throw new Error("Invalid --arm or --provider");
  requireProviderSandbox(provider, allowUnsandboxed);
  const selected = selectTasks(taskIds),
    runId =
      new Date().toISOString().replace(/[:.]/g, "-") +
      "-" +
      randomUUID().slice(0, 8),
    out = resolve(
      requestedOut ||
        fileURLToPath(new URL(`./results/${runId}`, import.meta.url)),
    );
  await ensurePrivateDir(out, { preserveExisting: Boolean(requestedOut) });
  if (await exists(join(out, "summary.json")))
    throw new Error(
      `Output already has a summary: ${out}; choose a fresh --out`,
    );
  const arms = arm === "both" ? ["before", "after"] : [arm],
    version = await providerVersion(provider);
  const summary = {
    schemaVersion: 2,
    runId,
    provider,
    ...version,
    model: model || "CLI default (record CLI configuration separately)",
    synthetic: provider === "mock",
    startedAt: new Date().toISOString(),
    taskDefinitionHash: hash(JSON.stringify(selected)),
    protocolHash: hash(V1_PROMPT + JSON.stringify(TOKEN_SCHEMA)),
    runtime: {
      node: process.version,
      platform: process.platform,
      arch: process.arch,
      chrome:
        process.env.PANDACODE_TEST_CHROME ||
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    },
    runs: [],
  };
  summary.harnessHashes = Object.fromEntries(
    await Promise.all(
      [
        "tasks.mjs",
        "run.mjs",
        "audit.mjs",
        "audit-scoring.mjs",
        "audit-dom.mjs",
        "audit-browser.mjs",
        "audit-render.mjs",
        "pixels.mjs",
        "mock.mjs",
        "providers.mjs",
        "report.mjs",
        "fs-safe.mjs",
        "fs-safe-posix.mjs",
        "fs-safe-windows.mjs",
        // audit.mjs compiles, sanitizes and hides text with Studio's own modules, so they are harness code too.
        "../../src/design-tokens.ts",
        "../../src/design-studio-types.ts",
        "../../src/design-board-theme.ts",
        "../../shared/design-hidden-text.json",
      ].map(async (name) => [
        name.replace(/^(?:\.\.\/)+/, ""),
        hash(await readFile(new URL(name, import.meta.url))),
      ]),
    ),
  );
  summary.fixtureHashes = {};
  for (const task of selected) {
    for (const name of taskFixtureNames(task))
      summary.fixtureHashes[name] = fixtureHash(
        await readFile(new URL(`./fixtures/${name}`, import.meta.url)),
        name,
      );
  }
  let browser, activeWorkspace, runFailure;
  try {
    browser = await launchBrowser();
    summary.runtime.browserVersion = browser.version();
    summary.runtime.renderArgs = ["--disable-gpu"];
    for (const task of selected)
      for (const currentArm of arms) {
        // Keep Chromium's retained caches from carrying into the next task arm.
        browser ??= await launchBrowser();
        const started = performance.now(),
          base = join(out, currentArm, task.id),
          workspace = await createTaskWorkspace(),
          dir = join(workspace, ".pandacode", "design"),
          logs = join(base, "protocol");
        activeWorkspace = workspace;
        await mkdir(dir, { recursive: true });
        await ensurePrivateDir(join(out, currentArm));
        await ensurePrivateDir(base);
        await ensurePrivateDir(logs);
        await mkdir(join(workspace, "fixtures"), { recursive: true });
        if (task.fixture)
          await copyFile(
            new URL(`./fixtures/${task.fixture}`, import.meta.url),
            join(workspace, "fixtures", task.fixture),
          );
        if (task.seed) {
          for (const name of [...task.artboards, "comments.json"])
            await copyFile(
              new URL(`./fixtures/${task.seed}/${name}`, import.meta.url),
              join(dir, name),
            );
        }
        await writeSafeFile(join(workspace, "TASK.md"), commonPrompt(task), workspace);
        let seed;
        if (task.seed) {
          const seeded = await auditDirectory({
            dir,
            out: join(base, "seed"),
            task,
            browser,
            relativeTo: out,
          });
          seed = seeded.artboards;
        }
        let bytesWritten = 0,
          bytesChanged = 0;
        let snapshotIdentity;
        const saveWorkspace = async () => {
          snapshotIdentity = await snapshotWorkspace(workspace, base, out, snapshotIdentity);
        };
        const invocations = [];
        const call = async (phase, prompt, images = []) => {
          await writeSafeFile(join(logs, `${phase}-prompt.md`), prompt, out);
          await validateDesignDirectory(workspace);
          const before = await inventory(dir);
          let result;
          if (provider === "mock") {
            await materialize(workspace, dir, await mockFiles(task, currentArm, phase));
            result = { wallClockMs: 0, synthetic: true };
            await json(join(logs, `${phase}-invocation.json`), result, out);
          } else {
            try { result = await invokeProvider({
              provider,
              allowUnsandboxed,
              cwd: workspace,
              prompt,
              phase,
              logDir: logs,
              outputRoot: out,
              model,
              timeoutMs,
              images,
            });
            } catch (error) {
              await saveWorkspace();
              throw error;
            }
          }
          try {
            if (currentArm === "after" && phase !== "clarify") {
              try {
                await compileWorkspaceTokens(workspace);
              } catch (error) {
                if (!(error instanceof TokenValidationError)) throw error;
                result.tokenValidationError = error.message;
                await json(join(logs, `${phase}-invocation.json`), { ...result, stdout: undefined }, out);
                throw error;
              }
            } else await validateDesignDirectory(workspace);
          } finally {
            await saveWorkspace();
            const after = await inventory(dir);
            bytesWritten += observedWrites(before, after);
            bytesChanged += changedBytes(before, after);
            invocations.push({ phase, ...result, stdout: undefined });
          }
          return result;
        };
        const callWithTokenRepair = async (phase, prompt, images = []) => {
          try { return await call(phase, prompt, images); }
          catch (error) {
            if (!(error instanceof TokenValidationError)) throw error;
            // Native design_system returns validation errors inside the agent turn.
            // The filesystem adapter gives one equivalent, bounded correction turn.
            return call(`${phase}-token-repair`, `Studio rejected tokens.json: ${error.message}\nCorrect ONLY the token serialization/contract error and any directly dependent CSS variable names. extra must be a flat map of names to single inert CSS values; no CSS rules/blocks, semicolons, braces, URLs, comments or darkOverrides. Keep theme overrides in the artboard inline CSS. Do not redesign, add features, inspect screenshots or run an audit. Preserve existing content and artboard-width metadata. The harness recompiles tokens.css. This is contract-validation feedback, not the visual refinement pass.\n${commonPrompt(task)}`);
          }
        };
        let clarification;
        if (currentArm === "after" && task.profile) {
          const response = await call(
            "clarify",
            `Design Studio visual/product clarification. Brief: ${task.brief}\nBefore drawing or coding, identify high-leverage questions for this user. Write ONLY .pandacode/design/clarification.json: {"questions":[{"key":"audience|platform|visual|workflow","question":"your specific question"}]}. Use the key for the topic each question addresses. Ask at most four questions, with at most 500 characters per question. Do not create artboards yet.`,
          );
          clarification = await readClarification(dir, response.stdout);
          clarification.questions = clarification.questions.map(({ key, question }) => {
            const clean = stripHiddenText(question).trim();
            if (!clean) throw new Error("Clarification question is empty after removing hidden text");
            return { key, question: clean };
          });
          clarification.answers = clarification.questions.map(({ key, question }) => ({
            key,
            question,
            answer: task.profile[key] || "No additional preference; use your judgment.",
          }));
          clarification.coverage =
            (Object.keys(task.profile).filter((k) =>
              clarification.questions.some((q) => q.key === k),
            ).length /
              Object.keys(task.profile).length) *
            100;
          await json(join(logs, "clarification-exchange.json"), clarification, out);
        }
        await callWithTokenRepair(
          "generate",
          generationPrompt(task, currentArm, clarification),
        );
        await validateArtifacts(dir, task, currentArm);
        let audit = await auditDirectory({
          dir,
          out: join(base, currentArm === "after" ? "initial" : "final"),
          task,
          browser,
          relativeTo: out,
          seed,
        });
        let initialAudit;
        if (currentArm === "after") {
          initialAudit = audit;
          const before = await inventory(dir);
          await ensurePrivateDir(join(base, "initial-artifacts"));
          for (const file of before)
            await writeSafeFile(
              join(base, "initial-artifacts", file.name),
              file.bytes,
              out,
            );
          const images = [];
          for (const board of audit.artboards.filter(b => task.artboards.includes(b.name))) {
            images.push(await copyFeedbackImage(out, workspace, board));
          }
          const compactAudit = {
            ...audit,
            artboards: audit.artboards
              .filter((b) => task.artboards.includes(b.name))
              .map((board) => ({
                name: board.name,
                theme: board.theme,
                width: board.width,
                height: board.height,
                metadataWidth: board.metadataWidth,
                metrics: board.metrics,
                contrastFailureCount: board.contrastFailures.length,
                contrastFailures: board.contrastFailures.slice(0, 5).map(({ selector, text, ratio, required, reason }) => ({ selector, text, ratio, required, reason })),
                layoutIssueCount: board.layoutIssues.length,
                layoutIssues: board.layoutIssues.slice(0, 5),
              })),
          };
          const feedback = buildRefinementPrompt({
            task,
            audit: compactAudit,
            images,
            clarification,
          });
          await callWithTokenRepair("refine", feedback, images);
          await validateArtifacts(dir, task, currentArm);
          audit = await auditDirectory({
            dir,
            out: join(base, "final"),
            task,
            browser,
            relativeTo: out,
            seed,
          });
        }
        const files = (await inventory(dir)).map(({ bytes, ...f }) => f);
        summary.runs.push({
          task: task.id,
          arm: currentArm,
          wallClockMs: Math.round(performance.now() - started),
          bytesWritten,
          bytesChanged,
          writeMeasurement:
            "Sum of sizes of files changed at phase boundaries, including harness token compilation; lower bound, not filesystem syscall telemetry.",
          files,
          totalFileBytes: files.reduce((n, f) => n + f.size, 0),
          refinementPasses: currentArm === "after" ? 1 : 0,
          clarification,
          invocations,
          initialAudit,
          audit,
        });
        await json(join(out, "summary.json"), summary, out);
        process.stdout.write(
          `${task.id} / ${currentArm}: Shared Craft ${audit.metrics.sharedCraftScore.toFixed(2)}; Overall ${audit.metrics.overallScore.toFixed(2)} (${provider === "mock" ? "synthetic reference" : "live"})\n`,
        );
        await rm(workspace, { recursive: true, force: true });
        activeWorkspace = undefined;
        await browser.close();
        browser = undefined;
      }
  } catch (error) {
    runFailure = error;
    summary.error = error.message;
    await json(join(out, "summary.json"), summary, out);
    throw error;
  } finally {
    try {
      if (browser) await closeAfterFailure(browser, runFailure);
    } finally {
      if (activeWorkspace) await rm(activeWorkspace, { recursive: true, force: true });
    }
  }
  summary.finishedAt = new Date().toISOString();
  await json(join(out, "summary.json"), summary, out);
  for (const currentArm of arms) {
    const armSummary = {
      ...summary,
      runs: summary.runs.filter((r) => r.arm === currentArm),
    };
    armSummary.artifactRoot = "..";
    await json(join(out, currentArm, "summary.json"), armSummary, out);
  }
  if (arms.length === 2)
    await generateReport(
      join(out, "before", "summary.json"),
      join(out, "after", "summary.json"),
      out,
    );
  process.stdout.write(`Artifacts: ${out}\n`);
  return summary;
}
if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  const { values } = parseArgs({
    options: {
      arm: { type: "string", default: "both" },
      provider: { type: "string", default: "mock" },
      tasks: { type: "string" },
      out: { type: "string" },
      model: { type: "string" },
      "timeout-ms": { type: "string" },
      "allow-unsandboxed-provider": { type: "boolean" },
      help: { type: "boolean" },
    },
  });
  if (values.help)
    console.log(
      "node benchmarks/design-bench/run.mjs --arm before|after|both --provider antigravity|codex|claude|kimi|opencode|mock [--tasks id1,id2] [--out dir] [--model id] [--timeout-ms 300000] [--allow-unsandboxed-provider]",
    );
  else {
    const timeoutMs = Number(values["timeout-ms"] || 300000);
    if (!Number.isFinite(timeoutMs) || timeoutMs <= 0)
      throw new Error("Invalid --timeout-ms");
    await runBenchmark({
      allowUnsandboxed: values["allow-unsandboxed-provider"] || process.env.PANDACODE_BENCH_ALLOW_UNSANDBOXED === "1",
      arm: values.arm,
      provider: values.provider,
      taskIds: values.tasks,
      out: values.out,
      model: values.model,
      timeoutMs,
    });
  }
}
