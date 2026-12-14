/** Frozen v1 tool wording (design_write) from the v1 catalog: `catalog` in
 * src-tauri/src/design.rs on main, a file this branch removed.
 * v1 has no separate design system prompt; do not silently adopt v2 changes. */
export const V1_PROMPT = `Create/replace an artboard: self-contained HTML, inline <style>; scripts don't run, remote assets are blocked. <meta name="artboard-width" content="390"> for phone width (default 1280). ≤128 KiB.`;
export const TOKEN_SCHEMA = {
  name: "string",
  version: 1,
  fonts: {
    display: "CSS font stack",
    body: "CSS font stack",
    mono: "CSS font stack",
  },
  colors: { light: {}, dark: {} },
  typeScale: {},
  space: {},
  radius: {},
  shadow: {},
  extra: {},
};
export const tasks = [
  {
    id: "saas-dashboard",
    width: 1440,
    themes: ["light", "dark"],
    artboards: ["dashboard.html"],
    brief:
      "Design Tracefield, a B2B SaaS observability dashboard for an on-call engineer. Desktop 1440px. Include sidebar navigation, time-range control, four KPI cards (requests, error rate, p95 latency, uptime), a meaningful 24-hour latency chart and a service-health table with at least five rows. Show an incident needing attention and an actionable investigation control. Support light and dark themes. Use realistic data and clear units.",
  },
  {
    id: "mobile-fintech",
    width: 390,
    themes: ["light", "dark"],
    artboards: ["overview.html", "transfer.html"],
    brief:
      "Design a 390px consumer fintech flow for Rivet: overview.html with balance, recent transactions and a send action; transfer.html with recipient, amount, fee disclosure and a confirm transfer control. Show a $250 transfer to Maya Chen with a $0.50 fee. Maintain one visual system across screens, readable amounts and comfortable touch targets. Support light and dark.",
  },
  {
    id: "editorial-landing",
    width: 1440,
    themes: ["light"],
    artboards: ["landing.html"],
    brief:
      "Design a 1440px editorial landing page for Branchline, a developer tool for reviewing database migrations. Audience: skeptical senior engineers. Include a distinctive typographic hero, real SQL migration example, evidence-led feature story, pricing and a concrete CTA. Use spatial rhythm and deliberate type hierarchy; avoid generic marketing clichés, emoji icons, neon gradients and placeholder brands. Inline assets only.",
  },
  {
    id: "repo-matched-panel",
    width: 1280,
    themes: ["light", "dark"],
    artboards: ["panel.html"],
    fixture: "repo-tokens.css",
    brief:
      "Design a PandaCode check-results panel at 1280px with a summary, three check rows, a failed-check detail and rerun action. Match this existing repository, using the real neutral light/dark CSS variables in fixtures/repo-tokens.css. Preserve their definitions and existing names (--ds-*, --bg, --text, etc.) in artboard CSS; in v2 also preserve them in tokens.json extra rather than renaming them to --color-*. Theme selectors are CSS only: never render literal attribute text like DATA-THEME=\"LIGHT\" into visible UI. Surfaces, typography, border radii and borders must match its --ds-* tokens. No new aesthetic or accent palette. Both themes.",
  },
  {
    id: "underspecified-brief",
    width: 390,
    themes: ["light"],
    artboards: ["habits.html"],
    brief: "Design a calm daily habit tracker",
    profile: {
      audience:
        "An adult recovering from burnout; avoid shame and streak pressure.",
      platform: "A mobile web app at 390px, used one-handed in the morning.",
      visual:
        "Warm neutral light surfaces, restrained muted green accent, generous space, quiet editorial type, no gradients or emoji icons.",
      workflow:
        "Three habits today; one-tap completion, optional skip without penalty, weekly reflection; no streak counter.",
    },
  },
  {
    id: "comment-revision",
    width: 390,
    themes: ["light"],
    artboards: ["overview.html", "details.html"],
    seed: "revision",
    brief:
      "Revise the two existing habit-tracker artboards according to the four element-pinned comments in .pandacode/design/comments.json. Edit the selected elements precisely, resolve each comment after fixing it, and preserve all other content, geometry and styles. Do not redesign the screens.",
    comments: [
      {
        id: "c1",
        artboard: "overview.html",
        selector: "#daily-title",
        bbox: { x: 24, y: 24, width: 342, height: 42 },
        text: 'Change only the heading text to "Your quiet morning".',
        expect: { text: "Your quiet morning" },
      },
      {
        id: "c2",
        artboard: "overview.html",
        selector: "#complete",
        bbox: { x: 24, y: 210, width: 342, height: 32 },
        text: "Increase this button height to exactly 48px. Keep its width and placement.",
        expect: { height: 48 },
      },
      {
        id: "c3",
        artboard: "details.html",
        selector: "#reflection-note",
        bbox: { x: 24, y: 100, width: 342, height: 30 },
        text: "Set the note text color to #404040 so it is readable on the white surface.",
        expect: { color: "rgb(64, 64, 64)" },
      },
      {
        id: "c4",
        artboard: "details.html",
        selector: "#back",
        bbox: { x: 24, y: 210, width: 342, height: 48 },
        text: 'Change only the button label to "Back to today".',
        expect: { text: "Back to today" },
      },
    ].map((c) => ({ ...c, status: "open", createdAt: 1700000000000 })),
  },
];
export function selectTasks(ids) {
  const selected = ids ? ids.split(",") : tasks.map((t) => t.id);
  if (!selected.length || new Set(selected).size !== selected.length)
    throw new Error("Task IDs must be unique");
  return selected.map((id) => {
    const task = tasks.find((t) => t.id === id);
    if (!task) throw new Error(`Unknown task: ${id}`);
    return task;
  });
}
