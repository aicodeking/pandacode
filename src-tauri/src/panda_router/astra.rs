//! GPT-6.3 Astra preference, applied after the hard filters and the v4 policy (`order` and `ladder` hold
//! only eligible candidates: not paused, excluded, failed or filtered out).
//!
//! - Visual work (3D, UI/UX, visual design; `TaskContext::design_work` or the task text) always opens on
//!   eligible Astra, else eligible Opus (the current Opus first), in every mode, over tiers, Cheap's minimum
//!   and the Devin medium preference. After Astra fails, Opus is the fallback; once an Opus failed, no other
//!   Opus version is forced and the normal escalation rules stand.
//! - Ordinary fresh work moves an Opus pick or Opus opener to eligible Astra, unless the user ranked Astra
//!   below that Opus, or Cheap's minimum P would stop holding. Non-Opus picks and openers are untouched.

use super::cards::Card;
use super::matcher::Decision;
use super::{Mode, Tier};

pub(super) const ASTRA_CARD: &str = "codex-gpt-6.3-astra";
pub(super) const CURRENT_OPUS_CARD: &str = "claude-opus-5.5";

fn is_opus(card: &Card) -> bool {
    card.id.starts_with("claude-opus-")
}

/// Applies the preference to `d` over the pool's `cards` and tier `abilities` (None: unranked); returns
/// whether the visual preference holds (a visual task with an eligible Astra or Opus).
pub(super) fn apply(d: &mut Decision, cards: &[&Card], abilities: &[Option<f64>], visual: bool, failed: &[usize], mode: Mode, min_p: f64) -> bool {
    let find = |id: &str| d.order.iter().copied().find(|&i| cards[i].id == id);
    let astra = find(ASTRA_CARD);
    if visual {
        // Never step from a failed Opus down to another Opus version.
        let opus_failed = failed.iter().any(|&i| is_opus(cards[i]));
        let opus = find(CURRENT_OPUS_CARD).or_else(|| d.order.iter().copied().find(|&i| is_opus(cards[i]))).filter(|_| !opus_failed);
        let Some(i) = astra.or(opus) else { return false };
        if d.chosen != Some(i) {
            d.decided_by = format!("{}:{}", d.decided_by, if Some(i) == astra { "visual_astra" } else { "visual_opus" });
        }
        d.chosen = Some(i);
        to_front(&mut d.order, i);
        to_front(&mut d.ladder, i);
        // Opus stays the next rung after Astra.
        if let (Some(_), Some(o)) = (astra, opus) {
            d.ladder.retain(|&j| j != o);
            d.ladder.insert(1, o);
        }
        return true;
    }
    let Some(a) = astra.filter(|_| failed.is_empty()) else { return false };
    // An unranked Opus counts as S (the tier list's own anchor for Opus 5.5).
    let p_lo = |i: usize| d.scored[i].p_lo;
    let swaps = |o: usize| {
        is_opus(cards[o])
            && abilities[a].is_none_or(|ta| ta >= abilities[o].unwrap_or(Tier::S.ability()))
            && (mode != Mode::Cheapest || p_lo(a) >= min_p || p_lo(o) < min_p)
    };
    let pick_swaps = d.chosen.is_some_and(swaps);
    // The rung a fresh assignment opens on: Cheap opens on the first rung clearing its minimum.
    let opener = if mode == Mode::Cheapest { d.ladder.iter().copied().find(|&i| p_lo(i) >= min_p) } else { d.ladder.first().copied() };
    let opener_swaps = opener.is_some_and(swaps);
    if pick_swaps {
        d.decided_by = format!("{}:astra_preferred", d.decided_by);
        d.chosen = Some(a);
        to_front(&mut d.order, a);
    }
    // Astra opens; the Opus it replaced stays a later rung.
    if opener_swaps {
        to_front(&mut d.ladder, a);
    }
    false
}

fn to_front(list: &mut Vec<usize>, i: usize) {
    list.retain(|&j| j != i);
    list.insert(0, i);
}

/// 3D technologies: any one, together with a visual action, marks the task (a bare version bump does not).
const THREE_D: [&str; 10] = ["three.js", "threejs", "react-three-fiber", "react three fiber", "webgl", "webgpu", "glsl", "wgsl", "babylon.js", "blender"];
const THREE_D_ACTIONS: [&str; 19] = [
    "render", "scene", "viewer", "model", "animat", "design", "build", "creat", "make", "implement", "visualiz", "draw",
    "camera", "light", "material", "mesh", "texture", "configurator", "shader",
];
/// Word sequences that mark visual work on their own.
const PHRASES: [&[&str]; 18] = [
    &["ui", "ux"], &["ux", "ui"], &["figma"], &["mockup"], &["mockups"], &["mock", "up"], &["wireframe"], &["wireframes"],
    &["landing", "page"], &["look", "and", "feel"], &["color", "palette"], &["colour", "palette"], &["typography"],
    &["design", "system"], &["design", "work"], &["polish", "the", "ui"], &["ui", "polish"], &["visual", "polish"],
];
/// Objects that make "design ..." visual (within five words after it, or right before it).
const DESIGN_OBJECTS: [&str; 34] = [
    "ui", "ux", "gui", "page", "pages", "screen", "screens", "layout", "layouts", "logo", "logos", "icon", "icons",
    "website", "site", "homepage", "landing", "dashboard", "component", "components", "theme", "visual", "visuals",
    "mockups", "web", "graphic", "interaction", "game", "brand", "branding", "poster", "posters", "banner", "banners",
];
const DESIGN_OBJECT_PHRASES: [&[&str]; 2] = [&["settings", "panel"], &["checkout", "flow"]];
/// Objects that make it engineering: API, database or architecture design.
const ENGINEERING_OBJECTS: [&str; 18] = [
    "api", "apis", "database", "db", "schema", "schemas", "endpoint", "endpoints", "backend", "architecture", "system",
    "protocol", "doc", "docs", "document", "data", "sql", "graphql",
];
/// Words skipped between "design" and an app ("design a mobile app").
const APP_LEAD: [&str; 10] = ["a", "an", "the", "our", "my", "this", "new", "mobile", "ios", "android"];

fn is_design_word(w: &str) -> bool {
    matches!(w, "design" | "designs" | "designing" | "redesign" | "redesigns" | "redesigning")
}

/// Whether a task is 3D or visual design work.
pub(super) fn is_visual(text: &str, design_work: bool) -> bool {
    if design_work {
        return true;
    }
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !(c.is_alphanumeric() || c == '.')).map(|w| w.trim_matches('.')).filter(|w| !w.is_empty()).collect();
    if words.contains(&"3d") {
        return true;
    }
    if THREE_D.iter().any(|t| lower.contains(t)) && THREE_D_ACTIONS.iter().any(|a| lower.contains(a)) {
        return true;
    }
    if PHRASES.iter().any(|p| words.windows(p.len()).any(|w| w == *p)) {
        return true;
    }
    // A bare design request ("Design", "Redesign it"): only design words and pronouns.
    if words.iter().any(|w| is_design_word(w)) && words.iter().all(|w| is_design_word(w) || matches!(*w, "it" | "this" | "that" | "please")) {
        return true;
    }
    words.iter().enumerate().filter(|(_, w)| is_design_word(w)).any(|(k, _)| {
        let before = &words[..k];
        if before.last().is_some_and(|w| DESIGN_OBJECTS.contains(w)) || DESIGN_OBJECT_PHRASES.iter().any(|phrase| before.ends_with(phrase)) {
            return true;
        }
        let after = &words[k + 1..];
        let app = after.iter().find(|w| !APP_LEAD.contains(w)).is_some_and(|w| matches!(*w, "app" | "apps"));
        let nearby = &after[..after.len().min(5)];
        app || nearby.iter().enumerate().find_map(|(i, w)| {
            if ENGINEERING_OBJECTS.contains(w) {
                Some(false)
            } else {
                (DESIGN_OBJECTS.contains(w) || DESIGN_OBJECT_PHRASES.iter().any(|phrase| nearby[i..].starts_with(phrase))).then_some(true)
            }
        }) == Some(true)
    })
}

#[cfg(test)]
mod tests {
    use super::super::matcher::Scored;
    use super::super::{resolve_card, PoolModel, Preferences, Route, Router, TaskContext, Tiers};
    use super::*;

    const ASTRA: (&str, &str) = ("codex", "gpt-6.3-astra");
    const OPUS: (&str, &str) = ("claude", "opus");
    const OPUS_5: (&str, &str) = ("claude", "claude-opus-5");
    const SONNET: (&str, &str) = ("claude", "sonnet");
    const HAIKU: (&str, &str) = ("claude", "haiku");
    const DEVIN: (&str, &str) = ("devin", "swe-2-1-medium");
    const VIEWER: &str = "Design and render a 3D product viewer in Three.js with orbit controls and studio lighting.";
    const HARD: &str = "Design and implement a lock-free work-stealing queue in Rust with epoch-based reclamation, prove the memory ordering, migrate every scheduler call site and add loom tests.";

    fn m((provider, model): (&str, &str)) -> PoolModel {
        PoolModel { provider: provider.into(), model: model.into(), name: model.into() }
    }

    fn route(text: &str, design_work: bool, pool: &[(&str, &str)], mode: Mode, min_p: f64, failed: &[(&str, &str)], tiers: &Tiers) -> Route {
        let pool: Vec<PoolModel> = pool.iter().copied().map(m).collect();
        let failed: Vec<PoolModel> = failed.iter().copied().map(m).collect();
        let ctx = TaskContext { requires_tools: true, files_in_scope: Some(3), design_work, ..TaskContext::default() };
        Router::heuristic().route(text, &ctx, &pool, &Preferences { mode, min_p }, &failed, tiers).unwrap()
    }

    fn opener(r: &Route, mode: Mode) -> &str {
        let o = if mode == Mode::Quality { r.pick.as_ref() } else { r.ladder.first().or(r.pick.as_ref()) };
        o.map_or("none", |o| o.card_id.as_str())
    }

    /// Pick, ranking head and ladder opener agree and nothing is listed twice.
    fn consistent(r: &Route, card: &str) {
        assert_eq!(r.pick.as_ref().unwrap().card_id, card, "{}", r.decided_by);
        assert_eq!(r.ranking[0].card_id, card);
        assert_eq!(r.ladder[0].card_id, card);
        for list in [&r.ranking, &r.ladder] {
            let mut ids: Vec<&str> = list.iter().map(|x| x.card_id.as_str()).collect();
            ids.sort();
            let n = ids.len();
            ids.dedup();
            assert_eq!(ids.len(), n, "duplicate in {list:?}");
        }
    }

    const MODES: [(Mode, f64); 4] = [(Mode::Balanced, 0.5), (Mode::Cheapest, 0.5), (Mode::Cheapest, 0.99), (Mode::Quality, 0.5)];

    #[test]
    fn astra_and_opus_resolve_to_their_cards() {
        assert_eq!(resolve_card(ASTRA.0, ASTRA.1, ""), Some(ASTRA_CARD));
        assert_eq!(resolve_card(OPUS.0, OPUS.1, ""), Some(CURRENT_OPUS_CARD));
        assert_eq!(resolve_card(OPUS_5.0, OPUS_5.1, ""), Some("claude-opus-5"));
    }

    #[test]
    fn visual_detection() {
        for t in [
            VIEWER,
            "Build a WebGL particle scene with custom GLSL shaders",
            "Create a react-three-fiber configurator for sneakers",
            "Create a scene in Blender",
            "Redesign the onboarding screens and polish the UI/UX",
            "Design a landing page for the new pricing tiers",
            "Build a responsive pricing page in React with Tailwind. Match the attached Figma mockup.",
            "Design the dashboard layout with a calmer color palette",
            "Design a poster",
            "banner design",
            "redesign the settings panel",
            "Design a new checkout flow",
            "checkout flow design",
            "3D",
            "3d work",
            "Make a 3D game",
            "3D animation of the logo",
            "fix the 3D lighting",
            "Design",
            "design work",
            "Redesign it",
            "Design a mobile app for habit tracking",
            "redesign the app",
            "Build a design system with tokens",
            "logo design",
            "GUI design for the installer",
            "polish the UI",
        ] {
            assert!(is_visual(t, false), "{t}");
        }
        for t in [
            "Design the REST API for the billing service",
            "Write a design doc and roadmap with milestones for moving our architecture to event sourcing.",
            "Design a database schema for invoices and payments",
            "Design and implement a distributed consensus protocol with Byzantine fault tolerance",
            "Fix the crash when clicking Save in the settings UI",
            "make it better somehow, whatever looks nice",
            "Bump three.js to 0.171 in package.json",
            "Bump Blender to 5.0",
            "Design a data flow",
            "Fix a bug in the checkout flow",
            "Design a solar panel",
            "API design review",
            "system design interview prep",
            "Design and implement the app's offline sync engine",
            "Fix",
            "API design",
            "Database design",
            "Design doc",
            "design the schema",
            "Fix the typo in README.md: 'recieve' should be 'receive'.",
            HARD,
        ] {
            assert!(!is_visual(t, false), "{t}");
        }
        assert!(is_visual("Fix the bug", true), "Design Mode work is visual");
        assert!(crate::panda_router::is_visual_work(VIEWER));
    }

    #[test]
    fn visual_work_always_opens_on_eligible_astra() {
        let pool = [HAIKU, SONNET, OPUS, DEVIN, ASTRA, OPUS_5];
        let ranked: Tiers = [(CURRENT_OPUS_CARD.to_string(), Tier::S), ("claude-haiku-5.5".to_string(), Tier::S), (ASTRA_CARD.to_string(), Tier::D)].into();
        for tiers in [Tiers::new(), ranked] {
            for (mode, min_p) in MODES {
                for (text, design) in [(VIEWER, false), ("Refine the hero section spacing", true)] {
                    let r = route(text, design, &pool, mode, min_p, &[], &tiers);
                    assert!(r.visual_preference, "{mode:?} {text}");
                    consistent(&r, ASTRA_CARD);
                    assert_eq!(opener(&r, mode), ASTRA_CARD);
                    assert_eq!(r.ladder[1].card_id, CURRENT_OPUS_CARD, "Opus is the next rung");
                }
            }
        }
    }

    #[test]
    fn visual_work_falls_back_to_current_opus_then_normal_escalation() {
        let pool = [HAIKU, SONNET, OPUS_5, OPUS, DEVIN, ASTRA];
        for (mode, min_p) in MODES {
            // Astra failed or absent: the current Opus, ahead of the older one.
            let failed = route(VIEWER, false, &pool, mode, min_p, &[ASTRA], &Tiers::new());
            assert!(failed.visual_preference);
            consistent(&failed, CURRENT_OPUS_CARD);
            assert!(failed.ranking.iter().chain(&failed.ladder).all(|x| x.card_id != ASTRA_CARD));
            let absent = route(VIEWER, false, &pool[..5], mode, min_p, &[], &Tiers::new());
            consistent(&absent, CURRENT_OPUS_CARD);
            // Only the older Opus left on a fresh route.
            let older = route(VIEWER, false, &[HAIKU, SONNET, OPUS_5], mode, min_p, &[], &Tiers::new());
            assert!(older.visual_preference);
            consistent(&older, "claude-opus-5");
            // Both failed: no forced step down to another Opus; failed models stay out.
            let both = route(VIEWER, false, &pool, mode, min_p, &[ASTRA, OPUS], &Tiers::new());
            assert!(!both.visual_preference, "{}", both.decided_by);
            let pick = both.pick.as_ref().unwrap();
            assert!(pick.card_id != ASTRA_CARD && pick.card_id != CURRENT_OPUS_CARD);
            // Neither exists: the normal route.
            let none = route(VIEWER, false, &[HAIKU, SONNET], mode, min_p, &[], &Tiers::new());
            assert!(!none.visual_preference && !none.decided_by.contains("visual"));
        }
    }

    #[test]
    fn ordinary_hard_work_moves_a_ranked_opus_pick_to_unranked_astra() {
        let tiers: Tiers = [(CURRENT_OPUS_CARD.to_string(), Tier::S)].into();
        let base = route(HARD, false, &[SONNET, OPUS], Mode::Quality, 0.5, &[], &tiers);
        assert_eq!(base.pick.as_ref().unwrap().card_id, CURRENT_OPUS_CARD, "{}", base.decided_by);
        let r = route(HARD, false, &[SONNET, OPUS, ASTRA], Mode::Quality, 0.5, &[], &tiers);
        assert!(!r.visual_preference);
        assert_eq!(r.pick.as_ref().unwrap().card_id, ASTRA_CARD, "{}", r.decided_by);
        assert_eq!(r.ranking[0].card_id, ASTRA_CARD);
        // A deliberate lower Astra rank keeps Opus.
        let low: Tiers = [(CURRENT_OPUS_CARD.to_string(), Tier::S), (ASTRA_CARD.to_string(), Tier::B)].into();
        let kept = route(HARD, false, &[SONNET, OPUS, ASTRA], Mode::Quality, 0.5, &[], &low);
        assert_eq!(kept.pick.as_ref().unwrap().card_id, CURRENT_OPUS_CARD, "{}", kept.decided_by);
        assert!(!kept.decided_by.contains("astra_preferred"));
    }

    fn decision(chosen: usize, order: Vec<usize>, ladder: Vec<usize>, p_lo: &[f64]) -> Decision {
        let scored = p_lo.iter().map(|&p| Scored { p, p_lo: p, cost: 0.01, latency: 1.0, expected_cost: 0.02, tier_p: None }).collect();
        Decision { scored, chosen: Some(chosen), decided_by: "policy:x".into(), order, ladder, difficulty: [0.1; 10] }
    }

    /// Pool: 0 Opus 5.5, 1 Astra, 2 Sonnet, 3 Devin; lower bounds `P`.
    const P: [f64; 4] = [0.8, 0.7, 0.4, 0.6];

    fn run(d: &mut Decision, tiers: [Option<Tier>; 4], failed: &[usize], mode: Mode, min_p: f64) -> bool {
        let catalog = super::super::cards::catalog().unwrap();
        let cards: Vec<&Card> = [CURRENT_OPUS_CARD, ASTRA_CARD, "claude-sonnet-5.5", "devin-swe-2.1"]
            .iter()
            .map(|id| catalog.cards.iter().find(|c| c.id == *id).unwrap())
            .collect();
        let abilities: Vec<Option<f64>> = tiers.iter().map(|t| t.map(Tier::ability)).collect();
        apply(d, &cards, &abilities, false, failed, mode, min_p)
    }

    #[test]
    fn ordinary_swap_rules() {
        // Opus pick and opener -> Astra; Opus stays the next rung.
        let mut d = decision(0, vec![0, 2, 1], vec![0, 2], &P);
        assert!(!run(&mut d, [Some(Tier::S), None, None, None], &[], Mode::Balanced, 0.5));
        assert_eq!((d.chosen, &d.order, &d.ladder), (Some(1), &vec![1, 0, 2], &vec![1, 0, 2]));
        assert_eq!(d.decided_by, "policy:x:astra_preferred");
        // Non-Opus pick and opener (Devin medium, Sonnet) untouched.
        for (c, l) in [(3, vec![3, 0]), (2, vec![2, 1])] {
            let mut d = decision(c, vec![c, 0, 1], l.clone(), &P);
            run(&mut d, [None; 4], &[], Mode::Balanced, 0.5);
            assert_eq!((d.chosen, &d.ladder, d.decided_by.as_str()), (Some(c), &l, "policy:x"));
        }
        // Non-Opus pick, Opus opener: only the opener moves.
        let mut d = decision(2, vec![2, 0, 1], vec![0, 2], &P);
        run(&mut d, [None; 4], &[], Mode::Balanced, 0.5);
        assert_eq!((d.chosen, &d.ladder), (Some(2), &vec![1, 0, 2]));
        // Lower Astra tier (also vs an unranked Opus, which counts as S) keeps Opus; equal or higher swaps.
        for (ta, to, swaps) in [(Tier::A, Some(Tier::S), false), (Tier::B, None, false), (Tier::A, Some(Tier::A), true), (Tier::S, Some(Tier::B), true)] {
            let mut d = decision(0, vec![0, 1], vec![0, 1], &P);
            run(&mut d, [to, Some(ta), None, None], &[], Mode::Quality, 0.5);
            assert_eq!(d.chosen == Some(1), swaps, "{ta:?} vs {to:?}");
        }
        // Cheap keeps its minimum when the Opus pick met it and Astra does not; relaxed picks still swap.
        let mut d = decision(0, vec![0, 1], vec![0, 1], &P);
        run(&mut d, [None; 4], &[], Mode::Cheapest, 0.75);
        assert_eq!((d.chosen, &d.ladder), (Some(0), &vec![0, 1]));
        let mut d = decision(0, vec![0, 1], vec![0, 1], &P);
        run(&mut d, [None; 4], &[], Mode::Cheapest, 0.9);
        assert_eq!(d.chosen, Some(1));
        // Escalations and an ineligible Astra (absent from `order`) keep the policy.
        let mut d = decision(0, vec![0, 2], vec![0, 2], &P);
        run(&mut d, [None; 4], &[3], Mode::Balanced, 0.5);
        assert_eq!(d.chosen, Some(0));
        let mut d = decision(0, vec![0, 2], vec![0, 2], &P);
        run(&mut d, [None; 4], &[], Mode::Balanced, 0.5);
        assert_eq!((d.chosen, &d.ladder), (Some(0), &vec![0, 2]));
    }

    #[test]
    fn cheap_moves_an_opus_opener_on_a_later_qualifying_rung() {
        // Sonnet (P 0.4) leads the ladder but misses Cheap's 0.5, so Opus is the rung Cheap opens on.
        let mut d = decision(2, vec![2, 0, 1], vec![2, 0], &P);
        run(&mut d, [Some(Tier::S), None, None, None], &[], Mode::Cheapest, 0.5);
        assert_eq!((d.chosen, &d.ladder), (Some(2), &vec![1, 2, 0]));
        let first_qualifying = d.ladder.iter().copied().find(|&i| P[i] >= 0.5);
        assert_eq!(first_qualifying, Some(1), "Cheap now opens on Astra");
        // Astra below the minimum: Opus keeps the qualifying rung.
        let mut d = decision(2, vec![2, 0, 1], vec![2, 0], &P);
        run(&mut d, [None; 4], &[], Mode::Cheapest, 0.75);
        assert_eq!(d.ladder, vec![2, 0]);
        // Balanced opens on the first rung (Sonnet): untouched.
        let mut d = decision(2, vec![2, 0, 1], vec![2, 0], &P);
        run(&mut d, [None; 4], &[], Mode::Balanced, 0.5);
        assert_eq!(d.ladder, vec![2, 0]);
    }
}
