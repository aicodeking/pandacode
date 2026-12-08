import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { join, relative, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { comparePngOutsideRegions } from "./pixels.mjs";
import { decodeUtf8, ensurePrivateDir, readBoundedDirEntries, readBoundedFile, validateNoLinksDir, writeSafeFile } from "./fs-safe.mjs";
// ---------------------------------------------------------------------------
// Studio's own token compiler, hidden-text rules, artboard sanitizer, viewport metadata and authored-theme reader,
// imported from `src/design-tokens.ts`, `src/design-studio-types.ts` and `src/design-board-theme.ts` (Node 22.18+ strips
// their TypeScript types), so every benchmark board is compiled, rendered and audited exactly as Studio and
// `pandacode_design_screenshot` do. Studio and native Rust are the only implementations;
// tests/design-bench.test.mjs and tests/design-sanitizer-parity.test.mjs hold both to the shared corpus.
// ---------------------------------------------------------------------------
// The harness is split by concern: audit-scoring.mjs (token compiler and scoring math), audit-dom.mjs (in-frame
// collectors), audit-browser.mjs (Chromium and its supervisor) and audit-render.mjs (one board render). This module
// keeps the public API, the directory audit and the CLI.
// ---------------------------------------------------------------------------
import { hasHiddenText } from "../../src/design-studio-types.ts";
import { hasLoneSurrogate, offlineCss } from "../../src/design-tokens.ts";
import {
  analyzeTokenDeclarations,
  clamp,
  compileTokensCss,
  computeConsistency,
  computeContrastRatio,
  computeOverallScore,
  computeSharedCraftScore,
  cssDeclarations,
  detectAntiSlop,
  round,
  analyzeCssTokens,
  WEIGHTS,
} from "./audit-scoring.mjs";
import { closeAfterFailure, launchBrowser, MAX_AUDIT_SCREENSHOT_BYTES, MAX_BROWSER_RSS_BYTES } from "./audit-browser.mjs";
import { renderBoard, runBrowserSupervisor } from "./audit-render.mjs";

export { hasHiddenText };
export {
  artboardViewportStyle,
  artboardWidth,
  budgetCssFilters,
  budgetFilterParameter,
  buildInertArtboardDocument,
  decodeHtmlEntities,
  FILTER_BASE_FREQUENCY_MAX,
  FILTER_BLUR_MAX_PX,
  FILTER_CONVOLVE_ORDER_MAX,
  FILTER_DISPLACEMENT_SCALE_MAX,
  FILTER_MORPHOLOGY_RADIUS_MAX,
  FILTER_NUM_OCTAVES_MAX,
  FILTER_PRIMITIVES,
  FILTER_REGION_MAX_PERCENT,
  FILTER_REGION_MAX_USER_SPACE,
  FILTER_REGION_MIN_PERCENT,
  FILTER_STD_DEVIATION_MAX,
  FILTER_SURFACE_SCALE_MAX,
  freezeCssMotion,
  MAX_FILTER_DECLARATIONS,
  MAX_FILTER_PRIMITIVES,
  MAX_SHADOW_LAYERS,
  offlineCss,
  previewImageBudget,
  previewUrl,
  safeCssValue,
  sanitizeUntrustedHtmlString,
  SHADOW_SPREAD_MAX_PX,
} from "../../src/design-tokens.ts";
export {
  analyzeCssTokens,
  compileTokensCss,
  compositeAlpha,
  computeConsistency,
  computeContrastRatio,
  computeOverallScore,
  computeSharedCraftScore,
  cssDeclarations,
  detectAntiSlop,
  MAX_TOKENS_BYTES,
  round,
  serializeTokens,
  stripHiddenText,
  TokenValidationError,
  WEIGHTS,
} from "./audit-scoring.mjs";
export { collectDom, collectThemeEvidence, OFFLINE_CSP_META } from "./audit-dom.mjs";
export {
  browserEnvironment,
  checkBrowserMemory,
  closeAfterFailure,
  launchBrowser,
  MAX_BROWSER_RSS_BYTES,
  ownBrowserServer,
  parseLinuxSmapsRollupPssBytes,
  parseLinuxStatusMemoryBytes,
  posixProcessSnapshot,
  processHelperCommand,
  processHelperOptions,
  sampleBrowserRssBytes,
  sampleGroupRssBytes,
  sampleLinuxProcessMemoryBytes,
  validateChromeExecutable,
} from "./audit-browser.mjs";
export { renderBoard } from "./audit-render.mjs";

const MAX_COMMENTS_BYTES = 512 * 1024;
const MAX_COMMENTS = 500;
function scoreDom(dom, tokensCss) {
  const token = analyzeCssTokens(dom.authoredCss, !!tokensCss),
    contrastFailures = [];
  for (const sample of dom.textSamples) {
    const required =
      sample.fontSize >= 24 ||
      (sample.fontSize >= 18.66 && sample.fontWeight >= 700)
        ? 3
        : 4.5;
    const ratio = sample.unsupported
      ? null
      : computeContrastRatio(sample.foreground, sample.background);
    if (ratio === null || ratio < required)
      contrastFailures.push({
        ...sample,
        ratio: ratio === null ? null : round(ratio),
        required,
        reason:
          ratio === null
            ? "Complex painted background/opacity requires visual review"
            : "Low contrast",
      });
  }
  const slop = detectAntiSlop(dom);
  const penalties = {
    "horizontal-overflow": 25,
    "artboard-width-metadata": 25,
    "clipped-text": 12,
    "sibling-overlap": 15,
    "small-touch-target": 8,
    "vertical-clip": 20,
    "vertical-text-clip": 12,
  };
  const coveredEdges = new Set();
  if (dom.issues.some(i => i.type === "horizontal-overflow")) coveredEdges.add("right");
  if (dom.issues.some(i => i.type === "vertical-clip")) coveredEdges.add("bottom");
  const layoutPenalty = dom.issues.reduce((sum, issue) => {
    if (issue.type === "frame-text-clip")
      return sum + (issue.edges.some(edge => !coveredEdges.has(edge)) ? 12 : 0);
    return sum + (penalties[issue.type] || 0);
  }, 0);
  return {
    metrics: {
      tokenAdherence: token.tokenAdherence,
      wcagContrastPassRate: dom.textSamples.length
        ? round(100 * (1 - contrastFailures.length / dom.textSamples.length))
        : 0,
      layoutIntegrity: clamp(100 - layoutPenalty),
      typographyCraft:
        Object.values(dom.typographyChecks).filter(Boolean).length * 20,
      antiSlopScore: slop.score,
    },
    contrastFailures,
    hardcodedColors: token.hardcodedColors,
    tokenEvidence: { total: token.total, tokenized: token.tokenized },
    layoutIssues: dom.issues,
    typographyEvidence: dom.typographyEvidence,
    typographyChecks: dom.typographyChecks,
    antiSlopWarnings: slop.warnings,
    warnings: dom.textSamples.length
      ? []
      : ["No visible text: contrast cannot be assessed"],
    signature: dom.signature,
    nodeCount: dom.nodeCount,
    snapshots: dom.snapshots,
    customProperties: dom.customProperties,
  };
}
/** Match the stored pin contract in src-tauri/src/design/comments.rs. */
function validStudioComment(comment) {
  if (!comment || typeof comment !== "object") return false;
  const { id, artboard, selector, bbox, text, status, createdAt, note, replies = [] } = comment;
  const validId = (value) => typeof value === "string" && /^[A-Za-z0-9-]{1,64}$/.test(value);
  const validTimestamp = (value) => Number.isSafeInteger(value) && value >= 0;
  const validText = (value, limit, multiline, required) => typeof value === "string" &&
    (!required || (multiline ? value.trim() : value).length > 0) && Buffer.byteLength(value) <= limit &&
    !hasLoneSurrogate(value) && !hasHiddenText(value, multiline);
  try { validateArtboardFilename(artboard); } catch { return false; }
  return validId(id) && (status === "open" || status === "resolved") && validTimestamp(createdAt) &&
    validText(selector, 1024, false, true) && validText(text, 4000, true, true) &&
    !!bbox && [bbox.x, bbox.y, bbox.width, bbox.height].every(Number.isFinite) &&
    (note == null || validText(note, 4000, true, false)) && Array.isArray(replies) && replies.length <= 100 &&
    replies.every(reply => !!reply && validId(reply.id) && validTimestamp(reply.createdAt) &&
      (reply.author === "user" || reply.author === "agent") && validText(reply.text, 4000, true, true));
}

/** Match Preview and serde: reject non-finite numbers anywhere and decimal/exponent timestamps before rounding. */
function parseCommentsJson(raw) {
  // Consume strings before numbers: serde rejects an overflowing number even in an unknown field.
  const numericTokens = /"(?:[^"\\]|\\[\s\S])*"|(-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?)/g;
  for (const token of raw.matchAll(numericTokens)) {
    if (token[1] !== undefined && !Number.isFinite(Number(token[1]))) {
      throw new SyntaxError("Number is outside the JSON number range.");
    }
  }
  // Consume whole strings so timestamp examples inside a comment are left intact.
  const tokens = /("(?:[^"\\]|\\[\s\S])*")(?:(\s*:\s*)(-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?)(?=\s*[,}]))?/g;
  return JSON.parse(raw.replace(tokens, (token, key, separator, number) => {
    if (number === undefined || (!/[.eE]/.test(number) && number !== "-0") || JSON.parse(key) !== "createdAt") return token;
    return key + separator + "null";
  }));
}

export function compareRevision(seed, final, comments, storedComments = []) {
  const records = typeof storedComments === "string" ? parseCommentsJson(storedComments) : storedComments;
  const pins = new Map();
  if (Array.isArray(records)) {
    for (const pin of records) {
      if (validStudioComment(pin) && !pins.has(pin.id)) pins.set(pin.id, pin);
      if (pins.size === MAX_COMMENTS) break;
    }
  }
  const outcomes = comments.map((c) => {
    const board = final.find(
        (b) => b.name === c.artboard && b.theme === "light",
      ),
      element = board?.snapshots[c.selector],
      pin = pins.get(c.id),
      resolved = pin?.status === "resolved" && pin.artboard === c.artboard && pin.selector === c.selector;
    return {
      id: c.id,
      selector: c.selector,
      passed:
        !!element &&
        resolved &&
        Object.entries(c.expect).every(([k, v]) =>
          k === "height" ? Math.abs(element[k] - v) < 0.5 : element[k] === v,
        ),
      resolved,
    };
  });
  const unintendedRegressions = [];
  for (const before of seed) {
    const after = final.find(
      (b) => b.name === before.name && b.theme === before.theme,
    );
    for (const [selector, expected] of Object.entries(before.snapshots)) {
      const actual = after?.snapshots[selector],
        allowed = comments
          .filter((c) => c.artboard === before.name && c.selector === selector)
          .flatMap((c) => Object.keys(c.expect));
      if (!actual) {
        unintendedRegressions.push({
          artboard: before.name,
          selector,
          property: "removed",
        });
        continue;
      }
      for (const key of Object.keys(expected))
        if (!allowed.includes(key) && expected[key] !== actual[key])
          unintendedRegressions.push({
            artboard: before.name,
            selector,
            property: key,
            before: expected[key],
            after: actual[key],
          });
    }
    for (const selector of Object.keys(after?.snapshots || {}))
      if (!before.snapshots[selector])
        unintendedRegressions.push({
          artboard: before.name,
          selector,
          property: "added",
        });
  }
  return {
    commentPassRate: round(
      (100 * outcomes.filter((c) => c.passed).length) / (outcomes.length || 1),
    ),
    outcomes,
    unintendedRegressions,
    regressionFree: unintendedRegressions.length === 0,
  };
}
export const MAX_AUDIT_BOARDS = 32;
export const DEFAULT_AUDIT_DEADLINE_MS = 180_000;

const RESERVED_WINDOWS_DEVICE_NAME = /^(?:CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])$/;

/** Validate a discovered artboard filename against Studio's `artboard_name` rules. */
export function validateArtboardFilename(name) {
  if (typeof name !== "string" || !name.endsWith(".html"))
    throw new Error(`Invalid artboard filename: ${JSON.stringify(name)}`);
  const stem = name.slice(0, -5);
  const valid =
    stem.length >= 1 &&
    stem.length <= 64 &&
    !stem.startsWith(".") &&
    !stem.endsWith(".") &&
    !stem.includes("..") &&
    /^[A-Za-z0-9._-]+$/.test(stem);
  if (!valid)
    throw new Error(
      `Invalid artboard filename ${JSON.stringify(name)}: artboard names use ASCII letters, digits, '.', '_' and '-' (1–64 chars), no leading/trailing '.' or '..', ending in .html.`,
    );
  const base = stem.split(".")[0].toUpperCase();
  if (RESERVED_WINDOWS_DEVICE_NAME.test(base))
    throw new Error(
      `Invalid artboard filename ${JSON.stringify(name)}: reserved Windows device names (CON, PRN, AUX, NUL, COM1-COM9, LPT1-LPT9) are not allowed.`,
    );
  return name;
}

/** Assign screenshot stems for the audit's sorted, validated artboard names. */
export function artboardScreenshotStems(names) {
  const stems = new Map(names.map(name => [name, name.slice(0, -5)]));
  const counts = new Map();
  for (const stem of stems.values()) {
    const folded = stem.toLowerCase();
    counts.set(folded, (counts.get(folded) ?? 0) + 1);
  }
  // Reserve the original stems in case one already contains the generated suffix.
  const used = new Set(counts.keys());
  for (const [name, stem] of stems) {
    if (counts.get(stem.toLowerCase()) === 1) continue;
    const hash = createHash("sha256").update(name).digest("hex").slice(0, 8);
    const base = `${stem}-${hash}`;
    let candidate = base;
    for (let suffix = 2; used.has(candidate.toLowerCase()); suffix++) {
      candidate = `${base}-${suffix}`;
    }
    used.add(candidate.toLowerCase());
    stems.set(name, candidate);
  }
  return stems;
}

export async function auditDirectory({
  dir,
  out,
  task,
  browser,
  relativeTo = out,
  maxBoards = MAX_AUDIT_BOARDS,
  deadlineMs = DEFAULT_AUDIT_DEADLINE_MS,
  seed,
  maxMemoryBytes = MAX_BROWSER_RSS_BYTES,
}) {
  const deadline = Date.now() + deadlineMs;
  const remaining = () => {
    const ms = deadline - Date.now();
    if (ms <= 0) throw new Error("Audit deadline exceeded");
    return ms;
  };
  remaining();
  await validateNoLinksDir(dir);
  const names = (await readBoundedDirEntries(dir)).map(entry => entry.name).filter(name => name.endsWith(".html")).sort();
  if (names.length > maxBoards) throw new Error(`Audit exceeds ${maxBoards} artboards`);
  for (const name of names) validateArtboardFilename(name);
  const screenshotStems = artboardScreenshotStems(names);
  const inputs = new Map();
  let totalBytes = 0;
  // Validate and cache every design input before launching a browser or rendering.
  const optional = new Set(["tokens.css", "tokens.json", "system.md", ...(seed ? [] : ["comments.json"])]);
  for (const name of [...names, "tokens.css", "tokens.json", "system.md", "comments.json"]) {
    try {
      const fileLimit = name.endsWith(".html") ? 512 * 1024 : name === "comments.json" ? MAX_COMMENTS_BYTES : 256 * 1024;
      const bytes = await readBoundedFile(join(dir, name), Math.min(fileLimit, 16 * 1024 * 1024 - totalBytes), undefined, dir);
      totalBytes += bytes.length;
      inputs.set(name, decodeUtf8(bytes, name));
    } catch (error) {
      if (error.code === "ENOENT" && optional.has(name)) continue;
      throw error;
    }
  }
  const tokensCss = inputs.has("tokens.json")
    ? compileTokensCss(JSON.parse(inputs.get("tokens.json")))
    : inputs.get("tokens.css") || "";
  await ensurePrivateDir(out, { preserveExisting: true });
  let auditFailure;
  const ownedBrowser = !browser;
  remaining();
  if (!browser) browser = await launchBrowser();
  try {
    const artboards = [];
    const componentStyles = [];
    let remainingScreenshotBytes = MAX_AUDIT_SCREENSHOT_BYTES;
    for (const name of names) {
      const html = inputs.get(name);
      for (const theme of task.themes) {
        const path = join(out, `${screenshotStems.get(name)}-${theme}.png`);
        const dom = await renderBoard(browser, html, tokensCss, theme, path, task.width, remaining(), out, maxMemoryBytes, remainingScreenshotBytes).catch(error => {
          if (Date.now() >= deadline) throw new Error("Audit deadline exceeded", { cause: error });
          throw error;
        });
        remaining();
        remainingScreenshotBytes -= dom.screenshotBytes;
        if (task.fixture && task.artboards.includes(name) && theme === task.themes[0])
          componentStyles.push(dom.authoredCss);
        if (task.width && dom.metadataWidth !== task.width)
          dom.issues.push({
            type: "artboard-width-metadata",
            selector: "html",
            expected: task.width,
            actual: dom.metadataWidth,
            warning: dom.metadataWidth === null ? "Missing artboard-width metadata" : "Mismatched artboard-width metadata",
          });
        artboards.push({
          name,
          theme,
          width: dom.width,
          metadataWidth: dom.metadataWidth,
          height: dom.height,
          screenshot: relative(relativeTo, path).split("\\").join("/"),
          ...scoreDom(dom, tokensCss),
        });
      }
    }
    const target = artboards.filter((b) => task.artboards.includes(b.name));
    const missingArtboards = task.artboards.filter(
      (n) => !target.some((b) => b.name === n),
    );
    if (missingArtboards.length)
      throw new Error(
        `Missing target artboards: ${missingArtboards.join(", ")}`,
      );
    const consistency = task.themes.map((theme) =>
      computeConsistency(
        target.filter((b) => b.theme === theme).map((b) => b.signature),
      ),
    );
    const metrics = Object.fromEntries(
      Object.keys(WEIGHTS)
        .filter((k) => k !== "crossScreenConsistency")
        .map((k) => [
          k,
          round(
            target.reduce((sum, b) => sum + b.metrics[k], 0) / target.length,
          ),
        ]),
    );
    metrics.crossScreenConsistency = round(
      consistency.reduce((a, b) => a + b, 0) / consistency.length,
    );
    metrics.sharedCraftScore = computeSharedCraftScore(metrics);
    metrics.overallScore = computeOverallScore(metrics);
    const report = {
      version: 1,
      weights: WEIGHTS,
      metrics,
      artboards,
      scoredArtboards: task.artboards,
      missingArtboards,
    };
    if (seed) {
      report.revision = compareRevision(
        seed,
        artboards,
        task.comments,
        inputs.get("comments.json"),
      );
      report.revision.pixelComparisons = [];
      for (const before of seed) {
        const after = artboards.find(
          (b) => b.name === before.name && b.theme === before.theme,
        );
        const regions = task.comments
          .filter((c) => c.artboard === before.name)
          .flatMap((c) => [
            before.snapshots[c.selector],
            after?.snapshots[c.selector],
          ])
          .filter(Boolean);
        const result = after
          ? comparePngOutsideRegions(
              await readBoundedFile(resolve(relativeTo, before.screenshot), 16 * 1024 * 1024, undefined, relativeTo),
              await readBoundedFile(resolve(relativeTo, after.screenshot), 16 * 1024 * 1024, undefined, relativeTo),
              regions,
            )
          : { regressionFree: false, reason: "Missing artboard" };
        report.revision.pixelComparisons.push({
          artboard: before.name,
          theme: before.theme,
          ...result,
        });
      }
      report.revision.regressionFree &&= report.revision.pixelComparisons.every(
        (p) => p.regressionFree,
      );
    }
    if (task.fixture) {
      const fixture = decodeUtf8(await readFile(new URL(`./fixtures/${task.fixture}`, import.meta.url)));
      const allowed = new Set(
        [...fixture.matchAll(/(--[\w-]+)\s*:/g)].map((m) => m[1]),
      );
      // The frozen fixture also includes a root font size. Score component declarations only. Authored CSS
      // is read back after the Studio sanitizer (comments dropped), so remove the fixture in that form too.
      const components = cssDeclarations(componentStyles.join("\n")
        .replaceAll(fixture.trim(), "").replaceAll(offlineCss(fixture).trim(), ""));
      const uses = components
        .flatMap(({ value }) =>
          Array.from(value.matchAll(/var\(\s*(--[\w-]+)/gi), match => match[1]))
        .filter((name) => name.toLowerCase() !== "--pandacode-vh");
      const componentAdherence = analyzeTokenDeclarations(components, true).tokenAdherence;
      let matches = 0,
        total = 0;
      for (const theme of task.themes) {
        const expected = await renderBoard(
          browser,
          "<!doctype html><body>Reference</body>",
          fixture,
          theme,
          undefined,
          undefined,
          remaining(),
        ).catch(error => {
          if (Date.now() >= deadline) throw new Error("Audit deadline exceeded", { cause: error });
          throw error;
        });
        remaining();
        for (const board of target.filter((b) => b.theme === theme))
          for (const key of allowed) {
            total++;
            if (board.customProperties[key] === expected.customProperties[key])
              matches++;
          }
      }
      const defRatio = total ? matches / total : 0;
      const refRatio = uses.length ? uses.filter(k => allowed.has(k)).length / uses.length : 0;
      report.repoTokenFidelity = round(100 * defRatio * refRatio * (componentAdherence / 100));
      report.repoTokenEvidence = {
        definitionsMatched: matches,
        definitionsChecked: total,
        references: uses.length,
        componentReferences: uses.length,
        componentTokenAdherence: componentAdherence,
        unknownReferences: [...new Set(uses.filter((k) => !allowed.has(k)))],
      };
    }
    await writeSafeFile(join(out, "audit.json"), JSON.stringify(report, null, 2) + "\n", out);
    return report;
  } catch (error) {
    auditFailure = error;
    throw error;
  } finally {
    if (ownedBrowser) await closeAfterFailure(browser, auditFailure);
  }
}
if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  if (process.argv[2] === "--browser-supervisor") {
    try { await runBrowserSupervisor(process.argv[3]); process.exit(0); }
    catch (error) { console.error(error); process.exit(1); }
  }
  const [dir, out, taskId = "saas-dashboard"] = process.argv.slice(2);
  const { selectTasks } = await import("./tasks.mjs");
  if (!dir || !out)
    throw new Error(
      "Usage: node audit.mjs <design-dir> <screenshots-dir> [task-id]",
    );
  await auditDirectory({
    dir: resolve(dir),
    out: resolve(out),
    task: selectTasks(taskId)[0],
  });
}
