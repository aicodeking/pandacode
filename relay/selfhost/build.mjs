// Bundles the self-hosted relay (and `ws`) into one Node 22 ESM file: selfhost/dist/pandaos-relay.mjs.
import { build } from "esbuild";
import { chmodSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
// The relay package root. esbuild names bundled modules (their `// path` comments) relative to absWorkingDir,
// which defaults to the process cwd: pinning it makes the bundle, and its sha256, the same from any directory.
const relayDir = dirname(here);
const outfile = join(here, "dist", "pandaos-relay.mjs");

await build({
  absWorkingDir: relayDir,
  entryPoints: [join(here, "main.ts")],
  outfile,
  bundle: true,
  platform: "node",
  format: "esm",
  target: "node22",
  // ws loads these optional native helpers in a try/catch; without them it uses its JS fallback.
  external: ["bufferutil", "utf-8-validate"],
  // ws is CommonJS and require()s Node built-ins; give the ESM bundle a real require.
  banner: { js: "#!/usr/bin/env node\nimport { createRequire as __pandaosCreateRequire } from \"node:module\";\nconst require = __pandaosCreateRequire(import.meta.url);" },
  legalComments: "eof",
  logLevel: "warning",
});
chmodSync(outfile, 0o755);
console.log(`built ${outfile}`);
