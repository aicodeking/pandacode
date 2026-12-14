#!/usr/bin/env node
import { crc32 } from "node:zlib";
import { resolve, dirname, basename, join, isAbsolute } from "node:path";
import { pathToFileURL } from "node:url";
import { createHash } from "node:crypto";
import { WEIGHTS, round, computeSharedCraftScore } from "./audit.mjs";
import { decodeUtf8, ensurePrivateDir, openPinnedRoot, writeSafeFile } from "./fs-safe.mjs";

import { tasks } from "./tasks.mjs";

export function taskFixtureNames(task) {
  if (task.fixture) return [task.fixture];
  if (task.seed) return [...task.artboards, "comments.json"].map(name => `${task.seed}/${name}`);
  return [];
}

const MAX_REPORT_DEPTH = 64;
const MAX_REPORT_NODES = 100_000;
const MAX_REPORT_FILE_BYTES = 16 * 1024 * 1024;
const MAX_TOTAL_PNG_PIXELS = 250_000_000;
const MAX_REPORT_IMAGE_BYTES = 64 * 1024 * 1024;

const escape = (value) =>
  String(value).replace(
    /[&<>"']/g,
    (c) =>
      ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[
        c
      ],
  );
const escapeMarkdown = value => String(value)
  .replace(/[\p{Cc}\p{Cf}\u2028\u2029]/gu, " ")
  .replace(/[\\[\]()!`*_<>|#&]/g, "\\$&");
function validateIdentifier(value, field) {
  if (typeof value !== "string" || !/^[a-z0-9][a-z0-9._-]*(?![\s\S])/i.test(value))
    throw new Error(`Unsafe ${field} identifier`);
}
const labels = {
  sharedCraftScore: "Shared Craft Score",
  tokenAdherence: "Token adherence (Design System)",
  wcagContrastPassRate: "WCAG contrast pass rate",
  layoutIntegrity: "Layout integrity",
  typographyCraft: "Typography craft",
  antiSlopScore: "Anti-slop score",
  crossScreenConsistency: "Cross-screen consistency",
  overallScore: "Overall score",
};
const signed = (n) => `${n > 0 ? "+" : ""}${round(n).toFixed(2)}`;
async function loadSummary(path, arm, roots, budget) {
  const summaryDir = dirname(resolve(path));
  const standard = basename(path) === "summary.json" && basename(summaryDir) === arm;
  const pinned = await openPinnedRoot(standard ? dirname(summaryDir) : summaryDir, standard ? arm : "");
  roots.push(pinned);
  const summary = standard ? arm + "/summary.json" : basename(path);
  const data = JSON.parse(decodeUtf8(await pinned.read(summary, MAX_REPORT_FILE_BYTES), path));
  validateIdentifier(data.provider, "provider");
  validateIdentifier(data.runId, "runId");
  if (data.error) throw new Error(`Incomplete benchmark: ${data.error}`);
  const screenshots = new Set();
  const stack = [{ value: data.runs, depth: 0 }];
  let nodes = 1;
  while (stack.length) {
    const { value, depth } = stack.pop();
    if (!value || typeof value !== "object") continue;
    for (const key in value) {
      if (!Object.hasOwn(value, key)) continue;
      if (depth >= MAX_REPORT_DEPTH) throw new Error("Report depth limit exceeded");
      if (++nodes > MAX_REPORT_NODES) throw new Error("Report node limit exceeded");
      const child = value[key];
      if (key === "screenshot") {
        if (--budget.remainingRefs < 0) throw new Error("Screenshot reference limit exceeded");
        if (typeof child !== "string") throw new Error("Unsafe screenshot path");
        screenshots.add(child);
      } else if (child && typeof child === "object") {
        stack.push({ value: child, depth: depth + 1 });
      }
    }
  }
  const rows = data.runs.filter((r) => r.arm === arm);
  for (const row of rows) validateIdentifier(row.task, "task");
  if (!rows.length) throw new Error(`No ${arm} rows in ${path}`);
  if (new Set(rows.map((r) => r.task)).size !== rows.length)
    throw new Error(`Duplicate ${arm} task rows`);
  const artifactRoot = data.artifactRoot === undefined ? "." : data.artifactRoot;
  if (artifactRoot !== "." && artifactRoot !== "..") throw new Error("Unsafe artifact root");
  if (artifactRoot === ".." && !standard)
    throw new Error("Unsafe artifact root: parent requires a standard arm summary directory");
  const prefix = standard && artifactRoot === "." ? arm + "/" : "";
  async function readScreenshot(path) {
    if (typeof path !== "string" || isAbsolute(path) || /^[a-z]:/i.test(path) || path.includes("\\") ||
        path.split("/").some(part => !part || part === ".." || part === "."))
      throw new Error("Unsafe screenshot path");
    try {
      const bytes = await pinned.read(prefix + path, Math.min(MAX_REPORT_FILE_BYTES, budget.remaining));
      budget.remaining -= bytes.length;
      return bytes;
    }
    catch (cause) { throw new Error(`Screenshot path refused: ${cause.message}`, { cause }); }
  }
  const displayed = new Set(rows.flatMap(row => row.audit.artboards
    .filter(board => row.audit.scoredArtboards.includes(board.name)).map(board => board.screenshot)));
  const images = new Map();
  for (const path of screenshots) {
    if (!displayed.has(path)) await readScreenshot(path);
  }
  for (const row of rows)
    row.audit.metrics.sharedCraftScore = computeSharedCraftScore(row.audit.metrics);
  async function imageData(path) {
    if (!images.has(path)) images.set(path, parseImage(await readScreenshot(path), path));
    const image = images.get(path);
    // Each occurrence adds another inline image to the offline gallery.
    budget.remainingEmbedded -= image.bytes;
    budget.remainingPixels -= image.width * image.height;
    if (budget.remainingEmbedded < 0) throw new Error("Embedded screenshot byte limit exceeded");
    if (budget.remainingPixels < 0) throw new Error("Aggregate decoded PNG pixel budget exceeded");
    return image;
  }
  return { ...data, runs: rows, imageData };
}
function parseImage(file, path) {
  if (file.subarray(0, 8).toString("hex") !== "89504e470d0a1a0a")
    throw new Error(`Not a PNG: ${path}`);
  if (file.length < 24 || file.subarray(12, 16).toString() !== "IHDR") throw new Error("Invalid PNG dimensions");
  const width = file.readUInt32BE(16), height = file.readUInt32BE(20);
  if (!width || !height || width > 4096 || height > 12288 || width * height > 40_000_000)
    throw new Error(`Invalid PNG dimensions or decoded pixel budget: ${width}×${height}`);
  let offset = 8, hasData = false, ended = false;
  while (offset + 12 <= file.length) {
    const size = file.readUInt32BE(offset);
    const type = file.toString("latin1", offset + 4, offset + 8);
    if (!/^[A-Za-z]{4}$/.test(type) || offset + 12 + size > file.length ||
        (type === "IHDR" && (offset !== 8 || size !== 13))) throw new Error("Malformed PNG chunk");
    if (crc32(file.subarray(offset + 4, offset + 8 + size)) !== file.readUInt32BE(offset + 8 + size))
      throw new Error("Invalid PNG chunk checksum");
    if (type === "acTL") throw new Error("Animated PNG refused");
    offset += 12 + size;
    if (type === "IDAT") hasData = true;
    if (type === "IEND") {
      ended = size === 0 && offset === file.length;
      break;
    }
  }
  if (!hasData || !ended) throw new Error("Malformed or truncated PNG");
  return { data: `data:image/png;base64,${file.toString("base64")}`, width, height, bytes: file.length };
}
export async function generateReport(beforePath, afterPath, out) {
  const roots = [];
  try { return await renderReport(beforePath, afterPath, out, roots); }
  finally { await Promise.all(roots.map(root => root.close())); }
}

async function renderReport(beforePath, afterPath, out, roots) {
  const imageBudget = { remaining: MAX_REPORT_IMAGE_BYTES, remainingEmbedded: MAX_REPORT_IMAGE_BYTES, remainingPixels: MAX_TOTAL_PNG_PIXELS, remainingRefs: 512 };
  const before = await loadSummary(beforePath, "before", roots, imageBudget),
    after = await loadSummary(afterPath, "after", roots, imageBudget);
  if (
    before.synthetic !== after.synthetic ||
    before.provider !== after.provider
  )
    throw new Error("Compare the same provider and synthetic/live mode");
  const nonEmpty = value => typeof value === "string" && value.trim().length > 0;
  const requiredHashes = ["audit.mjs", "run.mjs", "providers.mjs", "pixels.mjs"];
  const browserVersion = summary => summary.browserVersion || summary.runtime?.browserVersion;
  for (const summary of [before, after]) {
    if (!nonEmpty(summary.providerVersion) || summary.providerVersionError) throw new Error("Provider version is required");
    if (!nonEmpty(summary.taskDefinitionHash)) throw new Error("Task definition hash is required");
    if (!nonEmpty(summary.protocolHash)) throw new Error("Protocol hash is required");
    if (!nonEmpty(browserVersion(summary))) throw new Error("Browser version is required");
    const hashes = summary.harnessHashes;
    if (!hashes || typeof hashes !== "object" || Array.isArray(hashes) ||
        !requiredHashes.every(name => Object.hasOwn(hashes, name)) ||
        !Object.values(hashes).every(nonEmpty))
      throw new Error("Harness module hashes are required");
  }
  const sortedHashes = hashes => Object.entries(hashes).sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0);
  if (JSON.stringify(sortedHashes(before.harnessHashes)) !== JSON.stringify(sortedHashes(after.harnessHashes)))
    throw new Error("Harness implementations differ");
  if (browserVersion(before) !== browserVersion(after))
    throw new Error("Browser versions differ");
  if (before.providerVersion !== after.providerVersion)
    throw new Error("Provider versions differ");
  if (before.protocolHash !== after.protocolHash)
    throw new Error("Protocol hashes differ");
  if (before.model !== after.model) throw new Error("Compare the same model");
  if (before.taskDefinitionHash !== after.taskDefinitionHash)
    throw new Error("Task definitions differ; rerun matching briefs");
  const ids = before.runs.map((r) => r.task);
  if (
    ids.length !== after.runs.length ||
    ids.some((id) => !after.runs.some((r) => r.task === id))
  )
    throw new Error("Both summaries must contain the same tasks");
  const requiredFixtures = tasks.filter(task => ids.includes(task.id)).flatMap(taskFixtureNames);
  for (const { fixtureHashes } of [before, after]) {
    if (!fixtureHashes || typeof fixtureHashes !== "object" || Array.isArray(fixtureHashes) ||
        !requiredFixtures.every(name => Object.hasOwn(fixtureHashes, name)) ||
        !Object.values(fixtureHashes).every(nonEmpty))
      throw new Error("Fixture hashes are required for the compared tasks");
  }
  if (JSON.stringify(sortedHashes(before.fixtureHashes)) !== JSON.stringify(sortedHashes(after.fixtureHashes)))
    throw new Error("Fixture definitions differ");
  const pairs = ids.map((id) => ({
    id,
    before: before.runs.find((r) => r.task === id),
    after: after.runs.find((r) => r.task === id),
  }));
  const metrics = ["sharedCraftScore", ...Object.keys(WEIGHTS), "overallScore"];
  const averages = Object.fromEntries(
    metrics.map((key) => {
      const b =
          pairs.reduce((n, p) => n + p.before.audit.metrics[key], 0) /
          pairs.length,
        a =
          pairs.reduce((n, p) => n + p.after.audit.metrics[key], 0) /
          pairs.length;
      return [key, { before: round(b), after: round(a), delta: round(a - b) }];
    }),
  );
  const intro = before.synthetic
    ? "**Synthetic mock fixtures: this validates the harness; it does not demonstrate an agent-quality improvement.**"
    : "Live CLI generations. These deterministic craft proxies support visual review; they do not establish a general causal quality improvement from one paired run.\n\nThe After arm used structured clarification where applicable and one visual-feedback refinement pass. Deltas and wall-clock times reflect the full Design Studio v2 workflow, including the extra effort beyond a single generation pass.";
  let markdown = `# Before / After Design Benchmark\n\n${intro}\n\nProvider: ${escapeMarkdown(before.provider)}; model: ${escapeMarkdown(before.model)}. Runs: ${escapeMarkdown(before.runId)} / ${escapeMarkdown(after.runId)}.\n\nHeadline: **Shared Craft Score** excludes token adherence and normalizes the five arm-neutral weights to 100%. Token adherence is a separate Design-System metric; Overall score retains its 10% token component.\n\nScores are 0–100, higher is better; delta = After − Before (score points). Equal task weighting, then equal artboard/theme weighting within each task. Foundations are rendered but excluded from target scores.\n\n| Task | Metric | Before | After | Delta |\n| --- | --- | ---: | ---: | ---: |\n`;
  for (const pair of pairs)
    for (const key of metrics) {
      const b = pair.before.audit.metrics[key],
        a = pair.after.audit.metrics[key];
      markdown += `| ${escapeMarkdown(pair.id)} | ${escapeMarkdown(labels[key])} | ${b.toFixed(2)} | ${a.toFixed(2)} | ${signed(a - b)} |\n`;
    }
  markdown +=
    "\n| Mean across tasks | Before | After | Delta |\n| --- | ---: | ---: | ---: |\n";
  for (const key of metrics) {
    const m = averages[key];
    markdown += `| ${escapeMarkdown(labels[key])} | ${m.before.toFixed(2)} | ${m.after.toFixed(2)} | ${escapeMarkdown(signed(m.delta))} |\n`;
  }
  markdown +=
    "\n## Cost and task-specific outcomes\n\n| Task | Before / after time (s) | Before / after observed write bytes | Before / after final bytes | Other outcomes |\n| --- | ---: | ---: | ---: | --- |\n";
  for (const p of pairs) {
    const notes = [];
    for (const arm of ["before", "after"]) {
      const row = p[arm];
      const repairs = row.invocations?.filter(i => i.phase.endsWith("-token-repair")).length || 0;
      if (repairs) notes.push(`${arm} token validation repairs ${repairs}`);
      if (row.clarification)
        notes.push(
          `${arm} clarification coverage ${row.clarification.coverage}%`,
        );
      if (row.audit.revision) {
        const comparisons = row.audit.revision.pixelComparisons;
        const pixels = comparisons?.some(p => p.changedPixels === null) ? "unmeasured (dimension mismatch)"
          : comparisons?.reduce((total, p) => total + p.changedPixels, 0) ?? "unmeasured";
        notes.push(
          `${arm} comments passed ${row.audit.revision.commentPassRate}%; unintended property changes ${row.audit.revision.unintendedRegressions.length}; outside-pin pixels ${pixels}`,
        );
      }
      if (row.audit.repoTokenFidelity !== undefined)
        notes.push(
          `${arm} repo token fidelity ${row.audit.repoTokenFidelity}%`,
        );
    }
    markdown += `| ${escapeMarkdown(p.id)} | ${(p.before.wallClockMs / 1000).toFixed(2)} / ${(p.after.wallClockMs / 1000).toFixed(2)} | ${escapeMarkdown(p.before.bytesWritten)} / ${escapeMarkdown(p.after.bytesWritten)} | ${escapeMarkdown(p.before.totalFileBytes)} / ${escapeMarkdown(p.after.totalFileBytes)} | ${escapeMarkdown(notes.join("; ") || "—")} |\n`;
  }
  markdown +=
    "\n## Interpretation\n\nComposite weights: " +
    Object.entries(WEIGHTS)
      .map(([k, v]) => `${escapeMarkdown(k === "tokenAdherence" ? "Token adherence" : labels[k])} ${v * 100}%`)
      .join(", ") +
    ".\n\nShared Craft Score = (WCAG × 25 + Layout × 25 + Typography × 15 + Anti-slop × 15 + Consistency × 10) / 90. It is arm-neutral. Token adherence measures the design-system mechanism; Overall score includes its 10% weight and must not headline craft comparisons. Typography and anti-slop are heuristic proxies. Complex backgrounds count conservatively as contrast failures requiring visual review. Revision checks include property diffs and exact screenshot pixel differences outside the old/new pinned element bounds. Observed write bytes are a phase-boundary lower bound, not filesystem write telemetry. Inspect PNGs and record blind human judgments before revealing labels. Repeat live runs with pinned models and counterbalanced arm order before drawing broader conclusions.\n";
  const cards = [];
  for (const pair of pairs) {
    const swap =
      createHash("sha256")
        .update(before.runId + after.runId + pair.id)
        .digest()[0] %
        2 ===
      1;
    const first = swap ? "after" : "before",
      second = swap ? "before" : "after",
      shots = [];
    const boards = pair.before.audit.artboards.filter((b) =>
      pair.before.audit.scoredArtboards.includes(b.name),
    );
    for (const left of boards) {
      const right = pair.after.audit.artboards.find(
        (b) => b.name === left.name && b.theme === left.theme,
      );
      if (!right)
        throw new Error(
          `Missing matching screenshot: ${escape(pair.id)}/${left.name}/${left.theme}`,
        );
      const sources = {
        before: await before.imageData(left.screenshot),
        after: await after.imageData(right.screenshot),
      };
      if (sources.before.width !== sources.after.width)
        throw new Error(`Mismatched screenshot pixel widths: ${escape(pair.id)}/${left.name}/${left.theme}; rerun at canonical task width`);
      const frameWidth = sources.before.width / 2;
      const frameHeight = Math.max(sources.before.height, sources.after.height) / 2;
      function imageAttributes(arm, variant) {
        const board = arm === "before" ? left : right;
        const theme = ["light", "dark"].includes(board.theme) ? board.theme + " " : "";
        const facts = [];
        if (Number.isFinite(board.metrics?.layoutIntegrity)) facts.push("layout integrity " + board.metrics.layoutIntegrity);
        if (Array.isArray(board.contrastFailures)) facts.push(board.contrastFailures.length + " contrast failures");
        const blindAlt = `Variant ${variant} — ${frameWidth}×${Math.round(sources[arm].height / 2)} ${theme}artboard`;
        const revealedAlt = [blindAlt, arm === "before" ? "Before" : "After", ...facts].join(" · ");
        return `alt="${escape(blindAlt)}" data-blind-alt="${escape(blindAlt)}" data-revealed-alt="${escape(revealedAlt)}"`;
      }
      shots.push(
        `<details ${shots.length === 0 ? "open" : ""}><summary>${escape(left.name)} <span>${escape(left.theme)} · ${escape(frameWidth)}px viewport (@2x PNG)<span class="reveal-only"> · A ${escape(frameWidth)}×${escape(Math.round(sources[first].height / 2))}px @2x · B ${escape(frameWidth)}×${escape(Math.round(sources[second].height / 2))}px @2x</span></span></summary><div class="comparison-header" style="width:${escape(frameWidth)}px"><span class="image-label label-a" data-arm="${escape(first)}">A</span><span class="image-label label-b" data-arm="${escape(second)}">B</span></div><label class="slider-label" style="width:${escape(frameWidth)}px"><span>Compare A and B</span><input aria-label="Image comparison position for ${escape(left.name)} ${escape(left.theme)}" type="range" min="0" max="100" step="1" value="50"></label><div class="compare" style="width:${escape(frameWidth)}px;height:${escape(frameHeight)}px;--frame-ratio:${escape(frameWidth)}/${escape(frameHeight)}"><div class="pane base"><img draggable="false" src="${escape(sources[second].data)}" ${imageAttributes(second, "B")}></div><div class="pane overlay"><img draggable="false" src="${escape(sources[first].data)}" ${imageAttributes(first, "A")}></div><div class="cut"></div></div></details>`,
      );
    }
    const bars = metrics
      .map((key) => {
        const rows = [first, second].map((arm, index) => {
          const value = pair[arm].audit.metrics[key];
          return `<div class="metric-row"><span data-arm="${escape(arm)}">${index === 0 ? "A" : "B"}</span><div class="meter-track" role="meter" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${escape(value)}" data-metric-label="${escape(labels[key])}" aria-label="${escape(labels[key])} — Variant ${index === 0 ? "A" : "B"}"><span class="meter-fill" style="width:${escape(value)}%"></span></div><output>${escape(value.toFixed(1))}</output></div>`;
        }).join("");
        return `<div class="metric"><strong>${escape(labels[key])}</strong>${rows}</div>`;
      })
      .join("");
    cards.push(
      `<article class="task"><div class="task-heading"><h2>${escape(pair.id)}</h2><label class="vote-label"><span>Your blind preference</span><select data-task="${escape(pair.id)}" aria-label="Blind preference for ${escape(pair.id)}"><option value="">Choose after inspecting</option><option>A</option><option>B</option><option>Tie</option></select></label></div>${shots.join("")}<div class="metrics reveal-only">${bars}</div><p class="blind-note">Metrics and arm labels stay hidden until reveal. Your preference is kept in this page only.</p></article>`,
    );
  }
  const deltaCards = metrics
    .map((k) => {
      const m = averages[k];
      return `<div class="delta-card"><span>${escape(labels[k])}</span><strong>${escape(signed(m.delta))}<small> pts</small></strong><p>${escape(m.before.toFixed(2))} before → ${escape(m.after.toFixed(2))} after</p></div>`;
    })
    .join("");
  const scriptBody = `
document.querySelectorAll('.compare').forEach(stage => {
  const input = stage.closest('details').querySelector('input[type=range]');
  const touches = new Set();
  let touchGesture = null;
  let pointer = null;
  const scrub = event => {
    const rect = stage.getBoundingClientRect();
    if (!rect.width) return;
    const pct = Math.max(0, Math.min(100, (event.clientX - rect.left) / rect.width * 100));
    stage.style.setProperty('--position', pct.toFixed(4) + '%');
    input.value = String(Math.round(pct));
  };
  const startDrag = event => {
    pointer = event.pointerId;
    stage.setPointerCapture(pointer);
    stage.dataset.dragging = '';
    scrub(event);
  };
  const release = () => {
    if (pointer !== null && stage.hasPointerCapture(pointer)) stage.releasePointerCapture(pointer);
    pointer = null;
    delete stage.dataset.dragging;
  };
  stage.addEventListener('dragstart', event => event.preventDefault());
  stage.addEventListener('pointerdown', event => {
    if (event.pointerType === 'touch') {
      touches.add(event.pointerId);
      if (touches.size > 1) {
        if (touchGesture?.locked === 'scrub') release();
        touchGesture = null;
      } else if (pointer === null) {
        touchGesture = { id: event.pointerId, startX: event.clientX, startY: event.clientY, locked: null };
      }
      return;
    }
    if (event.button !== 0 || pointer !== null || touches.size) return;
    event.preventDefault();
    startDrag(event);
  });
  stage.addEventListener('pointermove', event => {
    if (event.pointerId === pointer) {
      scrub(event);
      return;
    }
    if (touchGesture?.id !== event.pointerId || touchGesture.locked !== null) return;
    const dx = Math.abs(event.clientX - touchGesture.startX);
    const dy = Math.abs(event.clientY - touchGesture.startY);
    if (Math.hypot(dx, dy) < 10) return;
    touchGesture.locked = dx > dy * 1.25 ? 'scrub' : 'scroll';
    if (touchGesture.locked === 'scrub') startDrag(event);
  });
  const stop = event => {
    touches.delete(event.pointerId);
    if (touchGesture?.id === event.pointerId) touchGesture = null;
    if (event.pointerId !== pointer) return;
    if (event.type === 'pointerup') scrub(event);
    release();
  };
  window.addEventListener('pointerup', stop);
  window.addEventListener('pointercancel', stop);
  const ratio=stage.style.getPropertyValue('--frame-ratio').split('/').map(Number);new ResizeObserver(()=>{stage.style.height=(stage.getBoundingClientRect().width*ratio[1]/ratio[0])+'px';}).observe(stage);});const reveal=document.getElementById('reveal');
const revealSkip=document.getElementById('reveal-skip');
const votes=[...document.querySelectorAll('.vote-label select')];
let everRevealed=false, votesMutatedAfterReveal=false;
const updateVotes=()=>{
 const blind={after:0,before:0,Tie:0,total:0}, post={...blind};
 votes.forEach(select=>{
   if(!select.value)return;
   const counts=select.dataset.postReveal==='true'?post:blind;
   const arm=select.value==='Tie'?'Tie':select.closest('.task').querySelector(select.value==='A'?'.label-a':'.label-b').dataset.arm;
   counts[arm]++;
   counts.total++;
 });
 const rated=blind.total+post.total;
 const shown=document.body.classList.contains('revealed');
 votes.forEach(select=>{
   select.previousElementSibling.textContent=shown?'Your preference (revealed)':everRevealed?'Your preference (post-reveal)':'Your blind preference';
   select.setAttribute('aria-label',(shown?'Revealed preference for ':everRevealed?'Post-reveal preference for ':'Blind preference for ')+select.dataset.task);
 });
 const disableReveal=!shown&&rated!==votes.length;
 if(disableReveal&&document.activeElement===reveal)revealSkip.focus();
 reveal.disabled=disableReveal;
 document.getElementById('review-status').textContent=rated+' of '+votes.length+' rated'+(!shown&&rated!==votes.length?' · Rate all '+votes.length+' tasks to reveal':'');
 const heading=document.getElementById('tally-heading'), result=document.getElementById('tally-result');
 const summary=c=>c.after+' After · '+c.before+' Before · '+c.Tie+' Tie';
 const coverage=' ('+rated+' of '+votes.length+' rated)';
 if(blind.total && post.total){
   heading.textContent='Mixed Review Tally (Blind & Post-Reveal)';
   result.textContent='Blind votes ('+blind.total+'): '+summary(blind)+' · Post-reveal votes ('+post.total+'): '+summary(post)+coverage;
 }else if(post.total || (!rated && votesMutatedAfterReveal)){
   heading.textContent='Post-Reveal Review Tally';
   result.textContent='Post-reveal votes: '+summary(post)+coverage;
 }else{
   heading.textContent='Blind Review Tally';
   result.textContent=rated?'Your blind votes: '+summary(blind)+coverage:'Revealed without blind votes — select A, B, or Tie on any task to tally';
 }
};
const toggleReveal=()=>{const shown=document.body.classList.toggle('revealed');everRevealed ||= shown;
 document.querySelectorAll('.compare img').forEach(img=>{img.alt=shown?img.dataset.revealedAlt:img.dataset.blindAlt;});
 reveal.textContent=shown?'Hide before & after':'Reveal before & after';document.querySelectorAll('[data-arm]').forEach(el=>{if(!el.dataset.blind)el.dataset.blind=el.textContent;el.textContent=shown?el.dataset.blind+' · '+(el.dataset.arm==='before'?'Before':'After'):el.dataset.blind;const meter=el.parentElement.querySelector('[role=meter]');if(meter)meter.setAttribute('aria-label',meter.dataset.metricLabel+' — '+(shown?el.textContent:'Variant '+el.dataset.blind));});updateVotes();};
reveal.addEventListener('click',toggleReveal);
revealSkip.addEventListener('click',()=>{toggleReveal();reveal.focus();});
votes.forEach(select=>select.addEventListener('change',()=>{votesMutatedAfterReveal ||= document.body.classList.contains('revealed');select.dataset.postReveal=String(everRevealed);updateVotes();}));updateVotes();
document.getElementById('reset-review').addEventListener('click',()=>{
 votes.forEach(select=>{select.value='';delete select.dataset.postReveal;});
 votesMutatedAfterReveal=false;
 if(document.body.classList.contains('revealed'))toggleReveal();
 else updateVotes();
 document.getElementById('review-status').textContent+=' · Votes cleared. Identities were already revealed in this session, so new votes are tallied as post-reveal.';
 votes[0]?.focus();
});
document.querySelectorAll('input[type=range]').forEach(input=>{input.addEventListener('input',()=>input.closest('details').querySelector('.compare').style.setProperty('--position',input.value+'%'));});
`;
  const scriptHash = createHash("sha256").update(scriptBody, "utf8").digest("base64");
  const html = `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'unsafe-inline'; script-src 'sha256-${scriptHash}'; connect-src 'none'; object-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'"><title>Before vs After Visual Benchmark &amp; Blind A/B Review Gallery</title><style>
:root{color-scheme:light;--accent:var(--ink);--on-accent:#fff;--ink:#242423;--muted:#60605a;--paper:#f4f4ef;--panel:#fff;--line:#ddddd5}
@media (prefers-color-scheme: dark){:root{color-scheme:dark;--on-accent:#191b19;--ink:#eeeeea;--muted:#b2b5ac;--paper:#191b19;--panel:#232623;--line:#444940}}
*{box-sizing:border-box}body{margin:0;background:var(--paper);color:var(--ink);font:16px/1.5 system-ui,sans-serif}header{padding:28px max(24px,calc((100vw - 1240px)/2));background:var(--panel);border-bottom:1px solid var(--line)}.header-row{display:flex;align-items:flex-start;justify-content:space-between;gap:24px}.header-actions{display:flex;flex-direction:column;align-items:stretch}h1{font-family:Georgia,serif;font-size:clamp(32px,4vw,56px);font-weight:400;line-height:1.1;max-width:800px;margin:0 0 8px}h2{font-size:24px;margin:0}header p{max-width:760px;margin:0;color:var(--muted)}button,select{font:inherit;min-height:48px;border:1px solid var(--line);border-radius:8px;padding:10px 16px;background:var(--panel);color:var(--ink)}button{background:var(--accent);color:var(--on-accent);cursor:pointer;white-space:nowrap}button:focus-visible,select:focus-visible,input:focus-visible,summary:focus-visible{outline:3px solid var(--accent);outline-offset:3px}main{max-width:1290px;padding:20px 24px 80px;margin:auto}.notice{border-left:3px solid var(--accent);padding:8px 16px;background:var(--panel);margin:0 0 16px}.deltas{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:12px;margin-bottom:32px}.delta-card{padding:20px;background:var(--panel);border:1px solid var(--line);border-radius:12px}.delta-card>span{font-size:14px;color:var(--muted)}.delta-card strong{display:block;font-size:32px;line-height:1.2;margin:12px 0}.delta-card small{font-size:16px;font-weight:400}.delta-card p{font-size:13px;margin:0;color:var(--muted)}.task{background:var(--panel);border:1px solid var(--line);border-radius:16px;padding:24px;margin-bottom:28px;box-shadow:0 1px 3px rgb(0 0 0 / .03)}.task-heading{display:flex;justify-content:space-between;align-items:center;gap:12px;margin-bottom:12px}.vote-label{font-size:13px;color:var(--muted)}select{display:block;margin-top:4px;min-width:225px}summary{cursor:pointer;min-height:48px;padding:12px 0;font-weight:600}summary > span{font-weight:400;color:var(--muted);margin-left:12px}.compare{cursor:ew-resize;user-select:none;touch-action:pan-y pinch-zoom;height:auto;min-height:30px;aspect-ratio:var(--frame-ratio);max-width:100%;margin-inline:auto;position:relative;overflow:hidden;border:1px solid var(--line);background:var(--stage-bg);--stage-bg:var(--paper);--position:50%}.pane{position:absolute;inset:0;background:var(--stage-bg)}.compare img{display:block;width:100%;height:auto}.overlay{position:absolute;inset:0;clip-path:inset(0 calc(100% - var(--position)) 0 0);pointer-events:none}.cut{position:absolute;top:0;bottom:0;left:var(--position);width:2px;background:#111214;box-shadow:0 0 0 1px rgba(255,255,255,0.9),0 0 8px rgba(0,0,0,0.45);pointer-events:none}.cut::after{box-sizing:border-box;content:"↔";position:absolute;top:min(50%, 240px);left:50%;transform:translate(-50%,-50%);display:grid;place-items:center;width:28px;height:28px;background:#111214;border:2px solid #ffffff;border-radius:50%;color:#ffffff;font:700 18px/1 system-ui,sans-serif;pointer-events:none}.comparison-header{max-width:100%;margin-inline:auto;display:flex;justify-content:space-between;align-items:center;min-height:44px;padding:6px 0}.image-label{display:inline-block;padding:6px 12px;font-size:13px;background:var(--ink);color:var(--panel);border-radius:5px}.slider-label{max-width:100%;margin-inline:auto;display:flex;align-items:center;gap:16px;white-space:nowrap;padding:4px 0;font-size:13px;color:var(--muted)}.slider-label>span{flex:none}input[type=range]{flex:1;min-width:0;width:100%;min-height:44px;accent-color:var(--accent)}.metrics{display:grid;grid-template-columns:repeat(auto-fit,minmax(250px,1fr));gap:20px;border-top:1px solid var(--line);margin-top:20px;padding-top:24px}.metric strong{font-size:13px;display:block;margin-bottom:8px}.metric-row{display:flex;gap:8px;align-items:center;font-size:12px}.metric-row>[data-arm]{min-width:64px}.meter-track{flex:1;height:6px;border-radius:999px;background:var(--line);overflow:hidden}.meter-fill{display:block;height:100%;background:var(--ink)}.metric output{font-variant-numeric:tabular-nums;min-width:30px;text-align:right}.blind-note,footer{font-size:13px;color:var(--muted)}body:not(.revealed) .reveal-only{display:none}.revealed .blind-note{display:none}@media(max-width:360px){.slider-label{flex-direction:column;align-items:stretch;gap:0}}@media(max-width:720px){.vote-label select{width:100%;min-width:0}header{padding:14px 24px}.header-row{flex-direction:column;gap:12px}.task-heading{flex-direction:column;align-items:stretch}.header-actions{width:100%;align-items:stretch}.task{padding:16px}main{padding:12px 12px}.header-row button{width:100%}}
.deltas .delta-card:first-child{border-color:var(--accent)}body.revealed #reveal{background:var(--panel);color:var(--ink);border:2px solid var(--accent)}body.revealed #reveal-skip{display:none}#reveal-skip,#reset-review{border:1px solid var(--line);background:transparent;color:var(--muted);font-size:13px}button:disabled{cursor:default;opacity:.6}.review-status{margin:4px 0;font-size:13px;color:var(--muted)}.tally{padding:20px;border:1px solid var(--line);border-radius:12px;background:var(--panel);margin-bottom:24px}.compare:hover .cut::after,.compare[data-dragging] .cut::after{box-shadow:0 0 0 2px var(--accent)}@media(max-width:960px){.deltas{grid-template-columns:repeat(2,minmax(0,1fr))}}@media(max-width:540px){.deltas{grid-template-columns:1fr}}
@media (forced-colors: active) {
  .meter-track { border: 1px solid CanvasText; background: Canvas; }
  .meter-fill { background: Highlight; forced-color-adjust: none; }
  .cut { background: Highlight; box-shadow: none; forced-color-adjust: none; }
  .cut::after { background: Highlight; color: HighlightText; border-color: ButtonText; forced-color-adjust: none; }
  .image-label { border: 1px solid CanvasText; }
}
</style></head><body><header><div class="header-row"><div><h1>Blind design review</h1><p>Compare each pair and vote before revealing the workflows and scores.</p></div><div class="header-actions"><button id="reveal" type="button" disabled>Reveal before &amp; after</button><p id="review-status" class="review-status" aria-live="polite">0 of ${pairs.length} rated · Rate all ${pairs.length} tasks to reveal</p><button id="reveal-skip" type="button">Reveal without voting</button><button class="reveal-only" id="reset-review" type="button">Reset review</button></div></div></header><main><section class="tally reveal-only" aria-live="polite"><h2 id="tally-heading">Blind Review Tally</h2><p id="tally-result"></p></section><p class="notice">${before.synthetic ? "Synthetic mock fixtures — harness validation only. These are real browser renders of deterministic fixtures, not evidence of agent-quality gains." : "Live paired generations. Read scores alongside blind votes and repeated runs."}</p>${before.synthetic ? "" : '<p class="notice reveal-only">Live score changes reflect the full Design Studio v2 workflow. The After arm received structured clarification where applicable and one visual-feedback refinement pass.</p>'}<section class="deltas reveal-only" aria-label="Mean metric changes">${deltaCards}</section>${cards.join("")}<footer>Offline artifact · No external assets or requests · Provider: ${escape(before.provider)} · Scores: 0–100 · Foundations excluded from target scores · ${escape(pairs.length)} paired tasks.<p>Headline Shared Craft Score excludes token adherence. Overall score includes token adherence (10%). Contrast, layout, typography and anti-slop scores have documented limits; consult README.md and audit.json before interpreting a delta.</p></footer></main><script>${scriptBody}</script></body></html>`;
  await ensurePrivateDir(out, { preserveExisting: true });
  await writeSafeFile(join(out, "comparison.md"), markdown, out);
  await writeSafeFile(join(out, "gallery.html"), html, out);
  return { averages, tasks: pairs.length };
}
if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  const [before, after, out] = process.argv.slice(2);
  if (!before || !after || !out)
    throw new Error(
      "Usage: node report.mjs <before-summary.json> <after-summary.json> <output-dir>",
    );
  await generateReport(resolve(before), resolve(after), resolve(out));
}
