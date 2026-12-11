// The hidden-text Unicode tables (emoji ZWJ neighbours and joining scripts) live in one data file that the native
// filter and the Studio read, and the benchmark imports the Studio's check; this proves each of them points there.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));
const SHARED = resolve(root, "shared/design-hidden-text.json");

/** The file a relative specifier in `source` (a repo-relative path) resolves to. */
const target = (source, specifier) => resolve(dirname(resolve(root, source)), specifier);

test("native and Studio read the one shared hidden-text file, and the benchmark imports the Studio check", async () => {
  const readers = [
    ["src-tauri/src/design/mod.rs", /include_str!\("([^"]*design-hidden-text\.json)"\)/],
    ["src/design-studio-types.ts", /from '([^']*design-hidden-text\.json)' with \{ type: 'json' \}/],
  ];
  for (const [file, pattern] of readers) {
    const match = (await readFile(resolve(root, file), "utf8")).match(pattern);
    assert.ok(match, `${file} must read shared/design-hidden-text.json`);
    assert.equal(target(file, match[1]), SHARED, `${file} reads ${match[1]}`);
  }
  const bench = "benchmarks/design-bench/audit.mjs";
  const imported = (await readFile(resolve(root, bench), "utf8"))
    .match(/import \{[^}]*\bhasHiddenText\b[^}]*\} from "([^"]*design-studio-types\.ts)"/);
  assert.ok(imported, `${bench} must import hasHiddenText from src/design-studio-types.ts`);
  assert.equal(target(bench, imported[1]), resolve(root, "src/design-studio-types.ts"), `${bench} imports ${imported[1]}`);
});

test("shared hidden-text tables are sorted, disjoint inclusive code point ranges (emoji merged)", async () => {
  const tables = JSON.parse(await readFile(SHARED, "utf8"));
  assert.equal(tables.unicodeVersion, "17.0");
  assert.equal(tables.emojiJoinNeighbors.length, 156);
  assert.equal(tables.joinerScripts.length, 13);
  for (const name of ["emojiJoinNeighbors", "joinerScripts"]) {
    tables[name].forEach(([first, last], index, ranges) => {
      assert.ok(Number.isInteger(first) && Number.isInteger(last) && first <= last && last <= 0x10ffff, `${name}[${index}]`);
      // Emoji ranges are merged; joining-script blocks may abut (Arabic then Devanagari).
      const gap = name === "emojiJoinNeighbors" ? 1 : 0;
      if (index) assert.ok(ranges[index - 1][1] + gap < first, `${name}[${index}] must follow the previous range`);
    });
  }
});

test("Studio and benchmark expose the shared tables through their hidden-text checks", async () => {
  const { hasHiddenText } = await import("../src/design-studio-types.ts");
  const { hasHiddenText: benchHidden } = await import("../benchmarks/design-bench/audit.mjs");
  for (const check of [hasHiddenText, benchHidden]) {
    assert.equal(check("\u2764\uFE0F\u200D\u{1F525}", false), false, "emoji ZWJ sequence passes");
    assert.equal(check("a\u200Db", false), true, "Latin ZWJ is hidden");
    assert.equal(check("\u0645\u06CC\u200C\u062E", false), false, "Persian ZWNJ passes");
  }
});
