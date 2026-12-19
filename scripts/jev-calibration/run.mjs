#!/usr/bin/env node
// CLI for the offline Jev calibration scaffold.
//
//   node scripts/jev-calibration/run.mjs --results <results.json> [--split heldout|tuning] [--workflow review|rules|context|route] [--corpus <fixtures dir>]
//
// Validates the results file against the versioned fixture corpus, computes
// the documented metrics, and prints one JSON report. Local files only: the
// script never touches the network, never starts inference, and never calls
// the product. See docs/jev-calibration.md for the metric definitions and the
// boundary that this output is not an accuracy claim.

import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { computeReport, loadCorpus, SPLITS, WORKFLOWS } from "./metrics.mjs";

function usage() {
  console.error(`Usage:
  node scripts/jev-calibration/run.mjs --results <results.json> [options]

Options:
  --results <path>    Results file to evaluate (required, local JSON).
  --split <name>      tuning | heldout (default: heldout; gates use heldout only).
  --workflow <name>   review | rules | context | route (default: all).
  --corpus <dir>      Fixture directory (default: <script>/fixtures).
  --out <path>        Write the JSON report to a file instead of stdout.`);
}

function parseArgs(argv) {
  const args = { split: "heldout", workflow: null };
  for (let index = 0; index < argv.length; index += 2) {
    const flag = argv[index];
    const value = argv[index + 1];
    switch (flag) {
      case "--results": args.results = value; break;
      case "--split": args.split = value; break;
      case "--workflow": args.workflow = value; break;
      case "--corpus": args.corpus = value; break;
      case "--out": args.out = value; break;
      default: return { error: `Unknown argument ${JSON.stringify(flag ?? "")}` };
    }
  }
  if (!args.results) return { error: "--results <path> is required" };
  if (!SPLITS.includes(args.split)) return { error: `--split must be one of ${SPLITS.join(", ")}` };
  if (args.workflow !== null && !WORKFLOWS.includes(args.workflow)) return { error: `--workflow must be one of ${WORKFLOWS.join(", ")}` };
  return { args };
}

const parsed = parseArgs(process.argv.slice(2));
if (parsed.error) {
  usage();
  console.error(`\nError: ${parsed.error}`);
  process.exit(2);
}
const { args } = parsed;

const corpusDir = args.corpus ? resolve(args.corpus) : join(dirname(fileURLToPath(import.meta.url)), "fixtures");
let corpus;
try {
  corpus = loadCorpus(corpusDir);
} catch (error) {
  console.error(String(error.message ?? error));
  process.exit(2);
}

let raw;
try {
  raw = readFileSync(resolve(args.results), "utf8");
} catch (error) {
  console.error(`Cannot read results file ${args.results}: ${error.message}`);
  process.exit(2);
}
let results;
try {
  results = JSON.parse(raw);
} catch (error) {
  console.error(`Results file is not valid JSON: ${error.message}`);
  process.exit(2);
}

try {
  const report = computeReport(corpus, results, { split: args.split, workflow: args.workflow });
  const output = {
    ...report,
    resultsProvenance: {
      // Basename only: never record personal paths in the report.
      resultsFile: basename(args.results),
      resultsSha256: createHash("sha256").update(raw).digest("hex"),
    },
  };
  const text = JSON.stringify(output, null, 2);
  if (args.out) {
    const { writeFileSync } = await import("node:fs");
    writeFileSync(resolve(args.out), `${text}\n`);
    console.log(`Wrote ${args.out}`);
  } else {
    console.log(text);
  }
} catch (error) {
  console.error(String(error.message ?? error));
  process.exit(1);
}
