// Token compilation and the pure scoring math (contrast, token adherence, anti-slop, consistency, composites).
// The compiler and hidden-text rules are Studio's own (`src/design-tokens.ts`, `src/design-studio-types.ts`).
import { stripHiddenText as studioStripHiddenText } from "../../src/design-studio-types.ts";
import { canonicalizeDesignTokens, compileTokensCss as studioCompileTokensCss } from "../../src/design-tokens.ts";

export const MAX_TOKENS_BYTES = 256 * 1024;

/** Prompt hygiene for provider-facing text: Studio's hidden-text strip plus every default-ignorable code point, so
 *  joiners and selectors inside emoji sequences go too (stricter than Studio's display rule, on purpose). */
const DEFAULT_IGNORABLE = /\p{Default_Ignorable_Code_Point}/gu;
export function stripHiddenText(value, allowNewlines = false) {
  return studioStripHiddenText(value.replace(DEFAULT_IGNORABLE, ""), allowNewlines);
}

/** tokens.json as Studio persists it (native field order; an empty `extra` is omitted). */
export function serializeTokens(tokens) {
  return JSON.stringify(canonicalizeDesignTokens(tokens), null, 2) + "\n";
}

/** Diagnostics for token repair may contain only fixed text and bounded ASCII field identifiers. */
export class TokenValidationError extends Error {}

/** Studio's fixed validation messages; anything else Studio throws is a harness bug, not repair feedback. */
const STUDIO_TOKEN_ERRORS = new Set([
  "Design tokens and token categories must be objects.",
  "Design tokens need a name and positive version.",
  "Fonts must define display, body and mono.",
  "A token category holds at most 256 entries.",
  "Token names must be unique CSS identifiers.",
  "Design tokens are too large.",
]);
const UNSAFE_VALUE_PREFIX = "Unsafe CSS value for token ";

function repairDiagnostic(message) {
  if (STUDIO_TOKEN_ERRORS.has(message)) return message.slice(0, -1);
  if (!message.startsWith(UNSAFE_VALUE_PREFIX) || !message.endsWith(".")) return undefined;
  // The field is the author's raw key: keep it only when it is a short plain identifier.
  const field = message.slice(UNSAFE_VALUE_PREFIX.length, -1);
  return UNSAFE_VALUE_PREFIX.trimEnd() + (/^[A-Za-z0-9_.-]{1,64}$/.test(field) ? ` ${field}` : "");
}

/** Studio's `compileTokensCss`, with its validation failures as bounded `TokenValidationError`s. */
export function compileTokensCss(tokens) {
  try {
    return studioCompileTokensCss(tokens);
  } catch (error) {
    const diagnostic = error instanceof Error ? repairDiagnostic(error.message) : undefined;
    if (diagnostic === undefined) throw error;
    throw new TokenValidationError(diagnostic, { cause: error });
  }
}

export const WEIGHTS = Object.freeze({
  tokenAdherence: 0.1,
  wcagContrastPassRate: 0.25,
  layoutIntegrity: 0.25,
  typographyCraft: 0.15,
  antiSlopScore: 0.15,
  crossScreenConsistency: 0.1,
});
export const round = (n) => Math.round(n * 100) / 100;
export const clamp = (n) => Math.max(0, Math.min(100, n));
function rgba(value) {
  if (Array.isArray(value) && value.length >= 3 && value.every(Number.isFinite))
    return [...value.slice(0, 3), value[3] ?? 1];
  if (typeof value !== "string") throw new Error("Invalid color");
  const hex = /^#([\da-f]{3,4}|[\da-f]{6}|[\da-f]{8})$/i.exec(value);
  if (hex) {
    let h = hex[1];
    if (h.length < 5) h = [...h].map((c) => c + c).join("");
    return [
      parseInt(h.slice(0, 2), 16),
      parseInt(h.slice(2, 4), 16),
      parseInt(h.slice(4, 6), 16),
      h.length === 8 ? parseInt(h.slice(6), 16) / 255 : 1,
    ];
  }
  const rgb = /^rgba?\(([^)]+)\)$/i.exec(value);
  if (rgb) {
    const parts = rgb[1].trim().split(/[\s,/]+/);
    if (parts.length < 3 || parts.some((p) => !Number.isFinite(parseFloat(p))))
      throw new Error("Invalid color");
    return parts
      .map(
        (p, i) =>
          parseFloat(p) * (p.endsWith("%") ? (i === 3 ? 0.01 : 2.55) : 1),
      )
      .concat(parts.length === 3 ? [1] : []);
  }
  throw new Error(`Unsupported color: ${value}`);
}
/** Straight-alpha source-over; channels stay fractional (0..255), alpha 0..1. */
export function compositeAlpha(foreground, background) {
  const fg = rgba(foreground),
    bg = rgba(background),
    alpha = fg[3] + bg[3] * (1 - fg[3]);
  if (!alpha) return [0, 0, 0, 0];
  return [0, 1, 2]
    .map((i) => (fg[i] * fg[3] + bg[i] * bg[3] * (1 - fg[3])) / alpha)
    .concat(alpha);
}
/** WCAG 2.1 sRGB transfer function; no rounded intermediate luminance. */
export function computeContrastRatio(a, b) {
  const luminance = (value) =>
    rgba(value)
      .slice(0, 3)
      .map((c) => {
        const s = c / 255;
        return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
      })
      .reduce((sum, c, i) => sum + c * [0.2126, 0.7152, 0.0722][i], 0);
  const x = luminance(a),
    y = luminance(b);
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}
/** Split CSS at grammar boundaries, keeping quoted strings and function contents intact. */
export function cssDeclarations(css) {
  css = css.replace(/\/\*[\s\S]*?\*\//g, "");
  let buffer = "",
    quote = "",
    depth = 0;
  const result = [];
  const flush = () => {
    const m = /^\s*([\w-]+)\s*:\s*([\s\S]+)$/.exec(buffer);
    if (m && !m[1].startsWith("--"))
      result.push({ property: m[1].toLowerCase(), value: m[2].trim() });
    buffer = "";
  };
  for (let i = 0; i < css.length; i++) {
    const c = css[i];
    if (quote) {
      buffer += c;
      if (c === "\\") {
        buffer += css[++i] ?? "";
      } else if (c === quote) quote = "";
      continue;
    }
    if (c === '"' || c === "'") {
      quote = c;
      buffer += c;
      continue;
    }
    if (c === "(" || c === "[") depth++;
    if (c === ")" || c === "]") depth--;
    if (!depth && (c === "{" || c === "}" || c === ";")) {
      if (c === "{") buffer = "";
      else flush();
    } else buffer += c;
  }
  flush();
  return result;
}
const eligible = (p) =>
  /^(?:color|background(?:-color|-image)?|(?:border|outline)(?:-(?:top|left|right|bottom))?(?:-color)?|border(?:-(?:top-left|top-right|bottom-left|bottom-right))?-radius|font(?:-size|-family)?|(?:margin|padding)(?:-(?:block|inline)(?:-start|-end)?|-(?:top|right|bottom|left))?|(?:row-|column-)?gap|(?:inset)(?:-(?:block|inline)(?:-start|-end)?)?)$/.test(
    p,
  );
export function analyzeCssTokens(css, hasTokens = true) {
  return analyzeTokenDeclarations(cssDeclarations(css), hasTokens);
}
const hasRealTokenVar = (value) =>
  Array.from(value.matchAll(/var\(\s*(--[\w-]+)/gi), (m) => m[1].toLowerCase())
    .some((name) => name !== "--pandacode-vh");
export function analyzeTokenDeclarations(components, hasTokens) {
  const declarations = components.filter((d) => eligible(d.property));
  const tokenized = declarations.filter((d) => hasRealTokenVar(d.value)).length;
  const hardcodedColors = declarations
    .filter(
      (d) =>
        /color|background|border|outline/.test(d.property) &&
        !d.property.includes("radius") &&
        !hasRealTokenVar(d.value) &&
        !/^(?:none|inherit|initial|unset|revert|transparent|currentcolor|0)$/i.test(
          d.value,
        ),
    )
    .map((d) => `${d.property}: ${d.value}`);
  return {
    total: declarations.length,
    tokenized,
    tokenAdherence:
      hasTokens && declarations.length
        ? round((100 * tokenized) / declarations.length)
        : 0,
    hardcodedColors: [...new Set(hardcodedColors)],
    declarations,
  };
}
export function detectAntiSlop({
  text = "",
  gradients = [],
  shadows = [],
} = {}) {
  const warnings = [];
  let penalty = 0;
  const add = (warning, n) => {
    warnings.push(warning);
    penalty += n;
  };
  if (/lorem\s+ipsum/i.test(text)) add("Lorem ipsum placeholder text", 25);
  if (/acme\s+corp/i.test(text)) add("Acme Corp placeholder brand", 15);
  if (/\p{Extended_Pictographic}/u.test(text))
    add("Emoji used in UI text or icons (review context)", 15);
  const named = {
    purple: "#800080",
    magenta: "#ff00ff",
    pink: "#ffc0cb",
    cyan: "#00ffff",
    violet: "#ee82ee",
    blue: "#0000ff",
    red: "#ff0000",
    lime: "#00ff00",
  };
  const multi = gradients.filter((g) => {
    const stops =
      g.match(
        /rgba?\([^)]+\)|#[\da-f]{3,8}|\b(?:purple|magenta|pink|cyan|violet|blue|red|lime)\b/gi,
      ) || [];
    const vivid = stops
      .map((c) => rgba(named[c.toLowerCase()] || c).slice(0, 3))
      .filter((c) => Math.max(...c) - Math.min(...c) > 80);
    return (
      stops.length >= 3 &&
      vivid.length >= 2 &&
      vivid.some((a) =>
        vivid.some(
          (b) => Math.max(...a.map((c, i) => Math.abs(c - b[i]))) > 80,
        ),
      )
    );
  });
  if (multi.length)
    add(
      "Vivid multi-stop gradient (review palette for neon/rainbow cliché)",
      25,
    );
  const glows = shadows
    .flatMap((s) =>
      s.replace(/(?:rgba?|hsla?|color|oklch)\([^)]+\)/g, "").split(","),
    )
    .filter((s) => {
      const lengths = s.match(/-?(?:\d*\.)?\d+px|\b0\b/g) || [];
      return parseFloat(lengths[2]) >= 30;
    });
  if (glows.length >= 3)
    add(`Excessive blurred shadows/glows: ${glows.length} shadow layers`, 25);
  return { score: clamp(100 - penalty), warnings };
}
export function computeOverallScore(metrics) {
  let total = 0;
  for (const [key, weight] of Object.entries(WEIGHTS)) {
    const value = metrics[key];
    if (!Number.isFinite(value) || value < 0 || value > 100)
      throw new Error(`Invalid metric ${key}`);
    total += value * weight;
  }
  return round(total);
}
/** Arm-neutral craft weights are the composite's five non-token weights / 0.9. */
export function computeSharedCraftScore(metrics) {
  let total = 0, weightSum = 0;
  for (const [key, weight] of Object.entries(WEIGHTS)) {
    if (key === "tokenAdherence") continue;
    const value = metrics[key];
    if (!Number.isFinite(value) || value < 0 || value > 100)
      throw new Error(`Invalid metric ${key}`);
    total += value * weight;
    weightSum += weight;
  }
  return round(total / weightSum);
}
const jaccard = (a, b) => {
  const union = new Set([...a, ...b]);
  return union.size
    ? [...new Set(a)].filter((x) => new Set(b).has(x)).length / union.size
    : 1;
};
export function computeConsistency(signatures) {
  if (signatures.length < 2) return 100;
  const scores = [];
  for (let i = 0; i < signatures.length; i++)
    for (let j = i + 1; j < signatures.length; j++)
      scores.push(
        (["palette", "radii", "fonts"].reduce(
          (sum, key) => sum + jaccard(signatures[i][key], signatures[j][key]),
          0,
        ) /
          3) *
          100,
      );
  return round(scores.reduce((a, b) => a + b, 0) / scores.length);
}
