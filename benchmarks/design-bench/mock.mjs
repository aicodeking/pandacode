/** Deterministic plumbing fixture, never evidence of model quality. Both arms
 * use the same layout and color values; only token delivery differs. */
import { readFile } from "node:fs/promises";
import { decodeUtf8 } from "./fs-safe.mjs";
export const mockTokens = {
  name: "Benchmark reference",
  version: 1,
  fonts: {
    display: "Georgia, serif",
    body: "system-ui, sans-serif",
    mono: "ui-monospace, monospace",
  },
  colors: {
    light: {
      bg: "#ffffff",
      surface: "#f5f5f3",
      ink: "#242423",
      muted: "#5a5a55",
      border: "#dededb",
    },
    dark: {
      bg: "#151515",
      surface: "#222222",
      ink: "#e2e2e2",
      muted: "#b5b5b5",
      border: "#464646",
    },
  },
  typeScale: { body: "16px", heading: "32px", subhead: "24px" },
  space: { small: "8px", medium: "16px", large: "24px", section: "40px" },
  radius: { card: "16px", control: "8px" },
  shadow: { card: "0 1px 2px rgb(0 0 0 / .04)" },
};
export function compileTokens(tokens) {
  const entries = (obj, prefix) =>
    Object.entries(obj)
      .map(([k, v]) => `--${prefix}${k}:${v};`)
      .join("");
  const common =
    entries(tokens.fonts, "font-") +
    entries(tokens.typeScale, "text-") +
    entries(tokens.space, "space-") +
    entries(tokens.radius, "radius-") +
    entries(tokens.shadow, "shadow-") +
    entries(Object.fromEntries(Object.entries(tokens.extra || {}).filter(([key]) => !key.startsWith("dark."))), "");
  const darkExtra = Object.fromEntries(Object.entries(tokens.extra || {}).filter(([key]) => key.startsWith("dark.")).map(([key, value]) => [key.slice(5), value]));
  return `:root{${common}${entries(tokens.colors.light, "color-")}}\n[data-theme="light"]{${entries(tokens.colors.light, "color-")}}\n[data-theme="dark"]{${entries(tokens.colors.dark, "color-")}${entries(darkExtra, "")}}`;
}
const chart = `<svg viewBox="0 0 800 180" role="img" aria-label="Latency over 24 hours, rising from 80 to 120 milliseconds" style="width:100%;height:180px"><path d="M0 150 L80 130 L160 140 L240 95 L320 110 L400 75 L480 90 L560 40 L640 70 L720 50 L800 30" fill="none" stroke="currentColor" stroke-width="3"/></svg>`;
const contents = {
  "saas-dashboard": () =>
    `<div class="shell"><aside><strong>Tracefield</strong><nav><p>Overview</p><p>Services</p><p>Incidents</p><p>Deployments</p></nav></aside><main><header><div><p>Production / Overview</p><h1>Every signal, in context.</h1></div><button>Last 24 hours</button></header><section class="kpis"><article><p>Requests</p><h2>2.4M</h2></article><article><p>Error rate</p><h2>0.08%</h2></article><article><p>p95 latency</p><h2>120 ms</h2></article><article><p>Uptime</p><h2>99.99%</h2></article></section><article><h2>Latency over time</h2>${chart}</article><article><h2>Payment latency is elevated</h2><p>p95 increased 38% after deployment 8f42b.</p><button>Investigate payments</button></article><table><caption>Service health</caption><thead><tr><th>Service</th><th>Requests</th><th>p95</th><th>Status</th></tr></thead><tbody>${["Payments", "API gateway", "Accounts", "Search", "Notifications"].map((s, i) => `<tr><td>${s}</td><td>${420 - i * 50}k</td><td>${120 - i * 10} ms</td><td>${i ? "Healthy" : "Investigating"}</td></tr>`).join("")}</tbody></table></main></div>`,
  "mobile-fintech": (name) =>
    `<main><p>Rivet / ${name === "overview.html" ? "Home" : "Send money"}</p><h1>${name === "overview.html" ? "A clear view of your money." : "Review your transfer."}</h1>${name === "overview.html" ? "<article><p>Available balance</p><h2>$4,820.50</h2><button>Send money</button></article><h2>Recent activity</h2><article><p>North Market · Groceries</p><strong>−$42.80</strong></article><article><p>Monthly salary</p><strong>+$3,600.00</strong></article>" : '<article><p>Recipient</p><h2>Maya Chen</h2><label for="amount">Amount in USD</label><input id="amount" value="250.00"><p>Transfer fee: $0.50</p><p>Total from your balance: $250.50</p></article><button>Confirm $250 transfer</button><p>Arrives today. Review details before confirming.</p>'}<footer>Home · Activity · Account</footer></main>`,
  "editorial-landing": () =>
    `<main class="editorial"><header><strong>BRANCHLINE</strong><nav>Documentation / Pricing</nav></header><p>DATABASE CHANGES, IN PLAIN SIGHT</p><h1 class="display">The migration is small.<br>The consequences deserve a closer look.</h1><p>Review database migrations with the query plan, lock impact, and rollback beside the diff.</p><button>Review a sample migration</button><article><p>Migration 0142 / Add lookup index</p><pre><code>CREATE INDEX CONCURRENTLY\n  accounts_email_idx\n  ON accounts (email);</code></pre><p>No table lock. Estimated runtime: 42 seconds on the staging snapshot.</p></article><section><h2>Review what production will feel.</h2><p>Compare query plans and see lock durations before approving a schema change.</p><h2>Start with one repository.</h2><p>$29 per month for a team of five. Public repositories are free.</p><button>Connect a repository</button></section></main>`,
  "underspecified-brief": () =>
    `<main><p>A little room for yourself</p><h1>Your quiet morning.</h1><p>Three small intentions. Choose what feels possible.</p>${["Drink a glass of water", "Step outside for five minutes", "Read a few pages"].map((t) => `<article><h2>${t}</h2><button>Mark complete</button> <button>Skip today</button></article>`).join("")}<h2>A week, gently observed.</h2><p>You made room for yourself on four days. What helped?</p><button>Reflect on the week</button></main>`,
  "repo-matched-panel": () =>
    `<main><p>PandaCode / Checks</p><h1>Ready for a closer look.</h1><p>Two checks passed. One needs attention.</p>${["Typecheck · Passed", "Unit tests · Passed", "Browser tests · Failed"].map((t) => `<article><h2>${t}</h2><p>${t.startsWith("Browser") ? "Transfer confirmation exceeds the mobile viewport." : "Completed successfully."}</p></article>`).join("")}<button>Rerun browser checks</button></main>`,
};
export async function mockFiles(task, arm, phase) {
  if (phase === "clarify")
    return {
      "clarification.json": JSON.stringify(
        {
          questions: [
            {
              key: "audience",
              question:
                "Who is this for, and what should feel different about their day?",
            },
            { key: "platform", question: "Where and how will it be used?" },
            {
              key: "visual",
              question: "What visual mood and references feel calm to you?",
            },
            {
              key: "workflow",
              question:
                "What is the primary daily action, and should streaks appear?",
            },
          ],
        },
        null,
        2,
      ),
    };
  if (phase === "refine") return {}; // Stable reference already meets the fixture's intent.
  const after = arm === "after",
    files = {};
  if (after) {
    files["tokens.json"] = JSON.stringify(mockTokens, null, 2);
    files["tokens.css"] = compileTokens(mockTokens);
    files["system.md"] =
      "# Constitution\nUse semantic tokens. Maintain readable contrast and a clear type hierarchy. Favor calm neutral surfaces, purposeful spacing and 48px touch targets. No decorative gradients or placeholder copy. Preserve unpinned elements during revision.\n";
    files["foundations.html"] =
      `<!doctype html><meta name="artboard-width" content="${task.width}"><title>Foundations</title><style>body{font:16px/1.5 var(--font-body);background:var(--color-bg);color:var(--color-ink);padding:24px}h1{font-size:32px}</style><h1>Foundations</h1><p>Body type, neutral surfaces, consistent spacing.</p>`;
  }
  if (task.seed) {
    for (const name of task.artboards) {
      let html = decodeUtf8(
        await readFile(new URL(`./fixtures/revision/${name}`, import.meta.url)),
        "fixture",
      );
      html = html
        .replace("Today, gently", "Your quiet morning")
        .replace("height:32px", "height:48px")
        .replace("color:#bbbbbb", "color:#404040")
        .replace(">Continue<", ">Back to today<");
      files[name] = html;
    }
    files["comments.json"] = JSON.stringify(
      task.comments.map(({ expect, ...c }) => ({
        ...c,
        status: "resolved",
        note: "Applied the pinned change.",
      })),
      null,
      2,
    );
    return files;
  }
  const value = (key, literal) => (after ? `var(--${key})` : literal);
  let css = `*{box-sizing:border-box}body{margin:0;font-family:${value("font-body", "system-ui, sans-serif")};font-size:${value("text-body", "16px")};line-height:1.5;color:${value("color-ink", "#242423")};background:${value("color-bg", "#ffffff")}}main{padding:${value("space-large", "24px")};max-width:1100px;margin:0 auto}h1{font-size:${value("text-heading", "32px")};line-height:1.15;margin:0 0 ${value("space-medium", "16px")}}h2{font-size:${value("text-subhead", "24px")};line-height:1.25;margin:0 0 ${value("space-small", "8px")}}p{margin:0 0 ${value("space-medium", "16px")}}article{background:${value("color-surface", "#f5f5f3")};border:1px solid ${value("color-border", "#dededb")};border-radius:${value("radius-card", "16px")};padding:${value("space-large", "24px")};margin-bottom:${value("space-large", "24px")}}button,input{font:inherit;min-height:48px;padding:${value("space-small", "8px")} ${value("space-medium", "16px")};border-radius:${value("radius-control", "8px")};border:1px solid ${value("color-border", "#dededb")};background:${value("color-ink", "#242423")};color:${value("color-bg", "#ffffff")};max-width:100%}input{width:100%}button{margin-bottom:${value("space-small", "8px")}}header{display:flex;justify-content:space-between;gap:${value("space-large", "24px")};align-items:center;margin-bottom:${value("space-section", "40px")}}footer{margin-top:${value("space-large", "24px")};padding:16px 0}.shell{display:grid;grid-template-columns:220px 1fr}.shell main{width:100%}aside{padding:24px;border-right:1px solid ${value("color-border", "#dededb")}}nav{margin-top:24px}.kpis{display:grid;grid-template-columns:repeat(4,1fr);gap:16px}table{width:100%;text-align:left;border-collapse:collapse}th,td{padding:16px;border-bottom:1px solid ${value("color-border", "#dededb")}}caption{text-align:left;font-size:24px;margin:16px 0}pre{white-space:pre-wrap;font-family:${value("font-mono", "ui-monospace, monospace")}}.editorial{padding:48px;max-width:1200px}.display{font-family:${value("font-display", "Georgia, serif")};font-size:60px;max-width:1000px;margin:48px 0}.editorial article{margin-top:40px}`;
  if (!after && !task.fixture)
    css +=
      '[data-theme="dark"]{color-scheme:dark} [data-theme="dark"] body{background:#151515;color:#e2e2e2}[data-theme="dark"] article{background:#222222;border-color:#464646}[data-theme="dark"] button,[data-theme="dark"] input{background:#e2e2e2;color:#151515}';
  if (task.fixture) {
    const fixture = decodeUtf8(
        await readFile(new URL(`./fixtures/${task.fixture}`, import.meta.url)),
        "fixture",
      );
    if (after) {
      const extra = {};
      // The frozen fixture has one light declaration block followed by one dark block.
      for (const [, selector, block] of fixture.replace(/\/\*[\s\S]*?\*\//g, "").matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
        const prefix = selector.includes('"dark"') ? "dark." : "";
        for (const [, name, value] of block.matchAll(/--([\w-]+):([^;]+);/g)) extra[prefix + name] = value.trim();
      }
      const tokens = { ...mockTokens, extra };
      files["tokens.json"] = JSON.stringify(tokens, null, 2);
      files["tokens.css"] = compileTokens(tokens);
      css += ":root{font-size:14px}";
    }
    else css = fixture + "\n" + css;
    css +=
      "body{background:var(--bg);color:var(--text);font-size:var(--ds-text-body)}h1{color:var(--ds-title-ink)}article{background:var(--ds-card);border-color:var(--ds-border);border-radius:var(--ds-radius-card)}h2{font-size:var(--ds-text-title)}button{background:var(--text);color:var(--bg);border-radius:var(--ds-radius-control)}";
    // Keep all measured references tied to the existing repository variables.
    css = css
      .replace(/var\(--color-ink\)/g, "var(--text)")
      .replace(/var\(--color-bg\)/g, "var(--bg)")
      .replace(/var\(--color-surface\)/g, "var(--ds-card)")
      .replace(/var\(--color-border\)/g, "var(--ds-border)")
      .replace(/var\(--radius-card\)/g, "var(--ds-radius-card)")
      .replace(/var\(--radius-control\)/g, "var(--ds-radius-control)");
    css = css
      .replace(/var\(--font-body\)/g, "system-ui, sans-serif")
      .replace(/var\(--font-display\)/g, "Georgia, serif")
      .replace(/var\(--font-mono\)/g, "ui-monospace, monospace")
      .replace(/var\(--text-body\)/g, "var(--ds-text-body)")
      .replace(/var\(--text-heading\)/g, "32px")
      .replace(/var\(--text-subhead\)/g, "var(--ds-text-title)")
      .replace(/var\(--space-small\)/g, "8px")
      .replace(/var\(--space-medium\)/g, "16px")
      .replace(/var\(--space-large\)/g, "24px")
      .replace(/var\(--space-section\)/g, "40px");
  }
  for (const name of task.artboards)
    files[name] =
      `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="artboard-width" content="${task.width}"><title>${task.id}</title><style>${css}</style></head><body>${contents[task.id](name)}</body></html>`;
  return files;
}
