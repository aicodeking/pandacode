use super::parse::{self, CodexState, Record};
use super::pricing::{download, parse_prices, snapshot_json, PriceBook};
use super::*;
use serde_json::json;
use std::io::Write;

fn claude(id: &str, request: &str, timestamp: &str, usage: serde_json::Value) -> String {
    json!({"type":"assistant","requestId":request,"timestamp":timestamp,"message":{"id":id,"model":"claude-opus-5-5","role":"assistant","usage":usage,"content":[{"type":"text","text":"secret reply"}]}}).to_string()
}
// Rollouts serialize `timestamp` and `type` ahead of the payload; json! would sort keys.
fn codex_context(model: &str) -> String {
    format!(r#"{{"timestamp":"2026-09-20T10:00:00.000Z","type":"turn_context","payload":{{"cwd":"/tmp","model":"{model}"}}}}"#)
}
fn codex_tokens(timestamp: &str, total: u64, input: u64, cached: u64, output: u64) -> String {
    let info = json!({"total_token_usage":{"total_tokens":total},"last_token_usage":{"input_tokens":input,"cached_input_tokens":cached,"output_tokens":output,"reasoning_output_tokens":output / 2,"total_tokens":input + output}});
    format!(r#"{{"timestamp":"{timestamp}","type":"event_msg","payload":{{"type":"token_count","info":{info}}}}}"#)
}
fn book() -> PriceBook {
    PriceBook::bundled()
}

#[test]
fn opencode_rows_keep_recorded_cost_and_count_as_a_tracked_source() {
    let local = opencode::Scan {
        records: vec![
            Record { key: None, hour: 500, model: "big-pickle".into(), class: 0, input: 1_000, cache_read: 50_000, cache_write: 7, cache_write_1h: 0, output: 200, logged_cost: Some(0.0) },
            Record { key: None, hour: 500, model: "big-pickle".into(), class: 0, input: 10, cache_read: 0, cache_write: 0, cache_write_1h: 0, output: 5, logged_cost: Some(0.25) },
        ],
        spans: vec![(500, 501)],
    };
    let cache = Cache { version: CACHE_VERSION, files: HashMap::new() };
    let ledger = aggregate(&cache, &book(), 0, 1, Some(local));
    assert!(ledger.sources.contains(&Agent::Opencode), "OpenCode is listed as a source");
    let model = ledger.models.iter().find(|model| model.provider == Agent::Opencode).unwrap();
    assert_eq!(model.name, "big-pickle");
    assert!(model.priced, "OpenCode records its own cost, even when it is zero");
    let row = ledger.rows.iter().find(|row| ledger.models[row.1].provider == Agent::Opencode).unwrap();
    assert_eq!((row.2, row.3, row.4, row.5), (1_010, 50_000, 7, 205));
    assert_eq!(row.6, Some(0.25));
    assert_eq!(row.7, 0.0, "recorded cost carries no cache savings");
    assert!(ledger.sessions.iter().any(|span| span.provider == Agent::Opencode));
}

#[test]
fn opencode_missing_cost_is_never_estimated_from_model_prices() {
    let model = "claude-opus-5-5";
    let ledger = |costs: &[Option<f64>]| {
        let local = opencode::Scan {
            records: costs.iter().map(|&logged_cost| Record {
                key: None, hour: 500, model: model.into(), class: 0, input: 1_000_000,
                cache_read: 0, cache_write: 0, cache_write_1h: 0, output: 0, logged_cost,
            }).collect(),
            spans: vec![(500, 500)],
        };
        aggregate(&Cache::default(), &book(), 0, 1, Some(local))
    };
    assert!(book().find(model).is_some());
    let unknown = ledger(&[None]);
    assert!(!unknown.models[0].priced);
    assert_eq!(unknown.rows[0].6, None);

    let mixed = ledger(&[None, Some(0.0)]);
    assert!(mixed.models[0].priced);
    assert_eq!(mixed.rows.len(), 2);
    assert_eq!(mixed.rows[0].6, Some(0.0));
    assert_eq!(mixed.rows[1].6, None);
    let wire = serde_json::to_value(&mixed).unwrap();
    assert_eq!(wire["rows"][0][6], 0.0);
    assert!(wire["rows"][1][6].is_null());
}

#[test]
fn timestamps_parse_utc_offsets_and_fractions() {
    assert_eq!(parse::unix_seconds("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(parse::unix_seconds("2026-09-26T08:58:01.123Z"), Some(1_790_413_081));
    assert_eq!(parse::unix_seconds("2026-09-26T10:58:01+02:00"), Some(1_790_413_081));
    assert_eq!(parse::unix_seconds("2024-02-29T00:00:00Z"), Some(1_709_164_800));
    assert_eq!(parse::unix_seconds("2026-13-01T00:00:00Z"), None);
    assert_eq!(parse::unix_seconds("yesterday"), None);
}

#[test]
fn claude_replies_keep_counts_split_hour_cache_writes_and_drop_text() {
    let line = claude("msg_1", "req_1", "2026-09-26T08:58:01Z", json!({"input_tokens":12,"cache_creation_input_tokens":1000,"cache_read_input_tokens":50_000,"output_tokens":300,"cache_creation":{"ephemeral_1h_input_tokens":800,"ephemeral_5m_input_tokens":200}}));
    let record = parse::claude_line(&line).unwrap();
    assert_eq!((record.input, record.cache_read, record.cache_write, record.cache_write_1h, record.output), (12, 50_000, 200, 800, 300));
    assert_eq!(record.hour, 1_790_413_081 / 3600);
    assert_eq!(record.class, 0);
    assert!(record.key.is_some());
    assert!(!serde_json::to_string(&record).unwrap().contains("secret"));
    let synthetic = line.replace("claude-opus-5-5", "<synthetic>");
    assert_eq!(parse::claude_line(&synthetic), None);
    let user = json!({"type":"user","timestamp":"2026-09-26T08:58:01Z","message":{"role":"user","content":"\"usage\" \"assistant\""}}).to_string();
    assert_eq!(parse::claude_line(&user), None);
}

#[test]
fn codex_counts_turns_once_and_separates_cached_input() {
    let mut state = CodexState::default();
    assert_eq!(parse::codex_line(&codex_tokens("2026-09-20T09:00:00Z", 10, 8, 0, 2), &mut state).unwrap().model, "unknown");
    assert_eq!(parse::codex_line(&codex_context("gpt-6-astra"), &mut state), None);
    let turn = parse::codex_line(&codex_tokens("2026-09-20T10:05:00Z", 1_110, 1_000, 900, 100), &mut state).unwrap();
    assert_eq!((turn.input, turn.cache_read, turn.output, turn.model.as_str()), (100, 900, 100, "gpt-6-astra"));
    // A repeated event with an unchanged running total is not another turn.
    assert_eq!(parse::codex_line(&codex_tokens("2026-09-20T10:06:00Z", 1_110, 1_000, 900, 100), &mut state), None);
    let empty = r#"{"timestamp":"2026-09-20T10:07:00Z","type":"event_msg","payload":{"type":"token_count","info":null}}"#;
    assert_eq!(parse::codex_line(empty, &mut state), None);
    let large = parse::codex_line(&codex_tokens("2026-09-20T10:08:00Z", 400_000, 300_000, 0, 10), &mut state).unwrap();
    assert_eq!(large.class, 2);
    let mut hourly = Vec::new();
    parse::merge_hourly(&mut hourly, turn.clone());
    parse::merge_hourly(&mut hourly, turn);
    assert_eq!((hourly.len(), hourly[0].input, hourly[0].cache_read), (1, 200, 1_800));
}

#[test]
fn multibyte_text_near_the_prefix_does_not_panic() {
    let line = format!("{{\"timestamp\":\"{}\",\"type\":\"response_item\"}}", "é".repeat(150));
    assert_eq!(parse::codex_line(&line, &mut CodexState::default()), None);
}

#[test]
fn prices_prefer_vendor_listings_and_apply_long_context_and_hour_cache_rates() {
    let prices = parse_prices(&json!({
        "azure/model-x": {"mode":"chat","input_cost_per_token":9.0,"output_cost_per_token":9.0},
        "model-x": {"mode":"chat","input_cost_per_token":1e-6,"output_cost_per_token":5e-6,"cache_read_input_token_cost":1e-7,"cache_creation_input_token_cost":1.25e-6,"cache_creation_input_token_cost_above_1hr":2e-6,
            "input_cost_per_token_above_272k_tokens":2e-6,"output_cost_per_token_above_272k_tokens":7.5e-6,"cache_read_input_token_cost_above_272k_tokens":2e-7},
        "vertex_ai/only-reseller": {"mode":"chat","input_cost_per_token":3e-6,"output_cost_per_token":4e-6},
        "embedder": {"mode":"embedding","input_cost_per_token":1e-6,"output_cost_per_token":0.0}
    }));
    assert!(prices.contains_key("only-reseller"));
    assert!(!prices.contains_key("embedder"));
    let book = PriceBook::from_prices(prices);
    let record = |class, input, cache_read, cache_write, cache_write_1h, output| Record { key: None, hour: 0, model: "model-x-20260101".into(), class, input, cache_read, cache_write, cache_write_1h, output, logged_cost: None };
    let (cost, savings) = book.cost(&record(0, 1_000_000, 1_000_000, 1_000_000, 1_000_000, 1_000_000)).unwrap();
    assert!((cost - (1.0 + 0.1 + 1.25 + 2.0 + 5.0)).abs() < 1e-9, "{cost}");
    assert!((savings - 0.9).abs() < 1e-9);
    // Above 272k, the long-context tier applies; 200k–272k stays at base rates for a 272k tier.
    let (high, _) = book.cost(&record(2, 1_000_000, 1_000_000, 0, 0, 1_000_000)).unwrap();
    assert!((high - (2.0 + 0.2 + 7.5)).abs() < 1e-9, "{high}");
    let (middle, _) = book.cost(&record(1, 1_000_000, 0, 0, 0, 0)).unwrap();
    assert!((middle - 1.0).abs() < 1e-9);
    assert!(book.cost(&Record { model: "unknown".into(), ..record(0, 1, 0, 0, 0, 0) }).is_none());
    assert!(book.find("model-x[1m]").is_some());
}

#[test]
fn bundled_snapshot_prices_current_agent_models() {
    let book = book();
    for model in ["claude-opus-5-5", "claude-sonnet-5", "claude-haiku-4-5-20251001", "gpt-6-astra", "gpt-5.5"] {
        assert!(book.find(model).is_some(), "{model} is missing from the bundled price snapshot");
    }
}

#[test]
fn scanning_dedupes_claude_replies_resumes_appends_and_forgets_deleted_logs() {
    let root = std::env::temp_dir().join(format!("pandacode-ledger-{}", uuid::Uuid::new_v4()));
    let project = root.join("claude").join("projects").join("demo");
    std::fs::create_dir_all(project.join("session").join("subagents")).unwrap();
    let usage = json!({"input_tokens":10,"cache_read_input_tokens":100,"output_tokens":5});
    let reply = claude("msg_1", "req_1", "2026-09-26T08:58:01Z", usage.clone());
    std::fs::write(project.join("a.jsonl"), format!("{reply}\n{reply}\n")).unwrap();
    // A resumed session copies the same reply into a new file, then continues.
    let resumed = claude("msg_4", "req_4", "2026-09-26T10:00:00Z", usage.clone());
    std::fs::write(project.join("b.jsonl"), format!("{reply}\n{resumed}\n")).unwrap();
    std::fs::write(project.join("session").join("subagents").join("agent.jsonl"), format!("{}\n", claude("msg_2", "req_2", "2026-09-26T09:10:00Z", usage))).unwrap();
    let mut cache = Cache { version: CACHE_VERSION, files: HashMap::new() };
    let mut files = Vec::new();
    log_files(&root.join("claude").join("projects"), 0, &|_| true, &mut files);
    assert_eq!(files.len(), 3);
    for (path, metadata) in &files {
        let entry = cache.files.entry(path.to_string_lossy().into_owned()).or_insert_with(|| FileEntry {
            agent: Some(Agent::Claude),
            session: !path.components().any(|part| part.as_os_str() == "subagents"),
            ..FileEntry::default()
        });
        read_file(path, Agent::Claude, entry).unwrap();
        entry.length = metadata.len();
    }
    let ledger = aggregate(&cache, &book(), 0, 1, None);
    let tokens: u64 = ledger.rows.iter().map(|row| row.2 + row.3 + row.4 + row.5).sum();
    assert_eq!(tokens, 345, "each reply counts once across streaming copies and resumed sessions");
    assert_eq!(ledger.sessions.len(), 2, "subagent logs belong to their parent session");
    assert_eq!(ledger.models.len(), 1);
    assert!(ledger.rows.iter().all(|row| row.6.is_some_and(|cost| cost > 0.0)));

    // An appended file continues from its saved offset; a partial last line waits.
    let path = project.join("a.jsonl");
    let key = path.to_string_lossy().into_owned();
    let offset = cache.files[&key].offset;
    let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
    let later = claude("msg_3", "req_3", "2026-09-26T11:00:00Z", json!({"input_tokens":1,"output_tokens":1}));
    write!(file, "{later}\n{{\"partial\":").unwrap();
    drop(file);
    read_file(&path, Agent::Claude, cache.files.get_mut(&key).unwrap()).unwrap();
    let entry = &cache.files[&key];
    assert_eq!(entry.records.len(), 3);
    assert_eq!(entry.offset, offset + later.len() as u64 + 1);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn task_usage_sums_only_linked_session_logs_and_honors_since() {
    let record = |hour: i64, input: u64, output: u64, key: Option<u64>| Record { key, hour, model: "m".into(), class: 0, input, cache_read: 0, cache_write: 0, cache_write_1h: 0, output, logged_cost: None };
    let mut cache = Cache { version: CACHE_VERSION, files: HashMap::new() };
    // The reply with key 7 appears twice: streamed once, then copied by a resume into the same log.
    cache.files.insert(
        "/logs/8f0e7c5a-1111-4222-8333-444455556666".into(),
        FileEntry { agent: Some(Agent::Claude), session: true, records: vec![record(1, 10, 5, Some(7)), record(1, 10, 5, Some(7)), record(5, 100, 50, Some(8))], ..FileEntry::default() },
    );
    cache.files.insert(
        "/logs/rollout-2026-09-26T08-58-01-aaaa1111-b222-4c33-8d44-555566667777".into(),
        FileEntry { agent: Some(Agent::Codex), records: vec![record(2, 7, 3, None)], ..FileEntry::default() },
    );
    cache.files.insert(
        "/logs/unlinked".into(),
        FileEntry { agent: Some(Agent::Claude), records: vec![record(1, 999, 999, None)], ..FileEntry::default() },
    );
    let links = ["8f0e7c5a-1111-4222-8333-444455556666".to_string(), "aaaa1111-b222-4c33-8d44-555566667777".to_string()];
    let usage = task_usage_from_cache(&cache, &links, 0);
    assert_eq!((usage.input, usage.cache_read, usage.output), (117, 0, 58), "streamed copies count once");
    assert_eq!((usage.first_used, usage.last_used), (Some(3_600_000), Some(18_000_000)));
    let since = task_usage_from_cache(&cache, &links, 3);
    assert_eq!((since.input, since.output), (100, 50));
    assert_eq!((since.first_used, since.last_used), (Some(18_000_000), Some(18_000_000)));
}

#[test]
fn model_names_are_shared_between_records_and_survive_a_cache_round_trip() {
    let first = parse::claude_line(&claude("msg_1", "req_1", "2026-09-26T08:58:01Z", json!({"input_tokens":1}))).unwrap();
    let second = parse::claude_line(&claude("msg_2", "req_2", "2026-09-26T08:58:02Z", json!({"input_tokens":1}))).unwrap();
    assert!(std::ptr::eq(first.model.as_str(), second.model.as_str()), "one allocation per model name");
    let text = serde_json::to_string(&first).unwrap();
    assert!(text.contains(r#""model":"claude-opus-5-5""#), "{text}");
    let back: Record = serde_json::from_str(&text).unwrap();
    assert_eq!(back, first);
    assert!(std::ptr::eq(back.model.as_str(), first.model.as_str()));
}

/// Claude and Codex logs for two linked sessions plus an unrelated one.
fn sample_logs(root: &Path) -> (Roots, Vec<String>, PathBuf) {
    let claude_root = root.join("claude").join("projects");
    let codex_root = root.join("codex").join("sessions");
    let project = claude_root.join("demo");
    let day = codex_root.join("2026").join("09").join("20");
    std::fs::create_dir_all(project.join("8f0e7c5a-1111-4222-8333-444455556666").join("subagents")).unwrap();
    std::fs::create_dir_all(&day).unwrap();
    let usage = |input: u64| json!({"input_tokens":input,"cache_read_input_tokens":100,"cache_creation_input_tokens":40,"output_tokens":5});
    let linked = project.join("8f0e7c5a-1111-4222-8333-444455556666.jsonl");
    let reply = claude("msg_1", "req_1", "2026-09-26T08:58:01Z", usage(10));
    std::fs::write(&linked, format!("{reply}\n{reply}\n{}\n", claude("msg_2", "req_2", "2026-09-26T09:30:00Z", usage(20)))).unwrap();
    std::fs::write(project.join("8f0e7c5a-1111-4222-8333-444455556666").join("subagents").join("agent-1.jsonl"), format!("{}\n", claude("msg_3", "req_3", "2026-09-26T09:40:00Z", usage(30)))).unwrap();
    std::fs::write(project.join("other.jsonl"), format!("{reply}\n{}\n", claude("msg_4", "req_4", "2026-09-26T10:00:00Z", usage(40)))).unwrap();
    let rollout = [codex_context("gpt-6-astra"), codex_tokens("2026-09-20T10:05:00Z", 1_110, 1_000, 900, 100), codex_tokens("2026-09-20T10:06:00Z", 1_110, 1_000, 900, 100), codex_tokens("2026-09-20T11:05:00Z", 2_000, 800, 100, 90)];
    std::fs::write(day.join("rollout-2026-09-20T10-00-00-aaaa1111-b222-4c33-8d44-555566667777.jsonl"), rollout.join("\n") + "\n").unwrap();
    std::fs::write(day.join("rollout-2026-09-20T10-00-00-bbbb1111-b222-4c33-8d44-555566667777.jsonl"), rollout.join("\n") + "\n").unwrap();
    let roots = vec![(Agent::Claude, vec![claude_root]), (Agent::Codex, vec![codex_root])];
    let links = vec!["8f0e7c5a-1111-4222-8333-444455556666".to_string(), "aaaa1111-b222-4c33-8d44-555566667777".to_string()];
    (roots, links, linked)
}

#[test]
fn linked_refresh_matches_a_full_scan_through_appends_and_deletes() {
    let root = std::env::temp_dir().join(format!("pandacode-ledger-{}", uuid::Uuid::new_v4()));
    let (roots, links, linked) = sample_logs(&root);
    let empty = || Cache { version: CACHE_VERSION, files: HashMap::new() };
    let (mut full, mut slim) = (empty(), empty());
    let totals = |full: &mut Cache, slim: &mut Cache| {
        refresh_cache(full, &roots, 0);
        refresh_linked(slim, &roots, &links, 0);
        let expected = task_usage_from_cache(full, &links, 0);
        assert_eq!(task_usage_from_cache(slim, &links, 0), expected);
        assert_eq!(task_usage_from_cache(slim, &links, 1_790_413_081 / 3600 + 1), task_usage_from_cache(full, &links, 1_790_413_081 / 3600 + 1));
        expected
    };
    // First sight walks the roots and reads only the linked files.
    let first = totals(&mut full, &mut slim);
    assert_eq!((first.input, first.cache_read, first.output), (10 + 20 + 100 + 700, 200 + 900 + 100, 10 + 100 + 90));
    assert_eq!(slim.files.len(), 2, "unlinked and subagent logs are not read");
    // Later run ends only stat the cached files and read what was appended.
    let mut file = std::fs::OpenOptions::new().append(true).open(&linked).unwrap();
    writeln!(file, "{}", claude("msg_5", "req_5", "2026-09-26T12:00:00Z", json!({"input_tokens":7,"output_tokens":3}))).unwrap();
    drop(file);
    let appended = totals(&mut full, &mut slim);
    assert_eq!((appended.input - first.input, appended.output - first.output), (7, 3));
    // A deleted log stops counting, as in a full scan.
    std::fs::remove_file(&linked).unwrap();
    let deleted = totals(&mut full, &mut slim);
    assert_eq!(deleted.input, 800);
    assert_eq!(slim.files.len(), 1);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn linked_refresh_follows_archived_rollouts_and_extra_logs_of_a_session() {
    let root = std::env::temp_dir().join(format!("pandacode-ledger-{}", uuid::Uuid::new_v4()));
    let (mut roots, links, _) = sample_logs(&root);
    let archive = root.join("codex").join("archived_sessions");
    std::fs::create_dir_all(&archive).unwrap();
    roots[1].1.push(archive.clone());
    let empty = || Cache { version: CACHE_VERSION, files: HashMap::new() };
    let (mut full, mut slim) = (empty(), empty());
    let totals = |full: &mut Cache, slim: &mut Cache| {
        refresh_cache(full, &roots, 0);
        refresh_linked(slim, &roots, &links, 0);
        let expected = task_usage_from_cache(full, &links, 0);
        assert_eq!(task_usage_from_cache(slim, &links, 0), expected);
        expected
    };
    let first = totals(&mut full, &mut slim);
    // Codex moves a finished rollout into archived_sessions; it still counts, once.
    let name = "rollout-2026-09-20T10-00-00-aaaa1111-b222-4c33-8d44-555566667777.jsonl";
    std::fs::rename(root.join("codex").join("sessions").join("2026").join("09").join("20").join(name), archive.join(name)).unwrap();
    assert_eq!(totals(&mut full, &mut slim), first);
    assert!(slim.files.keys().any(|key| key.contains("archived_sessions")));
    assert_eq!(slim.files.len(), 2, "the old rollout path is forgotten");
    // The same session logged under a second project adds its new replies.
    let other = root.join("claude").join("projects").join("elsewhere");
    std::fs::create_dir_all(&other).unwrap();
    let reply = claude("msg_9", "req_9", "2026-09-27T08:00:00Z", json!({"input_tokens":4,"output_tokens":6}));
    std::fs::write(other.join("8f0e7c5a-1111-4222-8333-444455556666.jsonl"), format!("{reply}\n")).unwrap();
    let second = totals(&mut full, &mut slim);
    assert_eq!((second.input - first.input, second.output - first.output), (4, 6));
    assert_eq!(slim.files.len(), 3);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_saved_cache_reloads_to_the_same_ledger_and_task_totals() {
    let root = std::env::temp_dir().join(format!("pandacode-ledger-{}", uuid::Uuid::new_v4()));
    let (roots, links, _) = sample_logs(&root);
    let mut cache = Cache { version: CACHE_VERSION, files: HashMap::new() };
    assert!(refresh_cache(&mut cache, &roots, 0));
    assert!(!refresh_cache(&mut cache, &roots, 0), "an unchanged scan leaves nothing to save");
    let path = root.join("app").join("usage-ledger-cache.json");
    assert!(save_cache(&path, &cache));
    assert!(!path.with_extension("tmp").exists());
    let loaded = load_cache(&path);
    let ledger = |cache: &Cache| serde_json::to_value(aggregate(cache, &book(), 0, 1, None)).unwrap();
    assert_eq!(ledger(&loaded), ledger(&cache));
    assert_eq!(task_usage_from_cache(&loaded, &links, 0), task_usage_from_cache(&cache, &links, 0));
    assert_eq!(load_cache(&root.join("missing.json")).files.len(), 0);
    std::fs::remove_dir_all(&root).unwrap();
}

/// `cargo test --lib live_local_logs -- --ignored --nocapture` prints totals only.
#[test]
#[ignore]
fn live_local_logs() {
    let since = crate::storage::now() - HISTORY_DAYS * 86_400_000;
    let mut cache = Cache { version: CACHE_VERSION, files: HashMap::new() };
    let started = std::time::Instant::now();
    refresh_cache(&mut cache, &agent_roots(), since);
    let first = started.elapsed();
    let started = std::time::Instant::now();
    refresh_cache(&mut cache, &agent_roots(), since);
    let again = started.elapsed();
    let ledger = aggregate(&cache, &PriceBook::bundled(), since.div_euclid(3_600_000), 0, None);
    for agent in [Agent::Claude, Agent::Codex, Agent::Pi] {
        let rows = ledger.rows.iter().filter(|row| ledger.models[row.1].provider == agent);
        let (tokens, cost) = rows.fold((0u64, 0f64), |(tokens, cost), row| (tokens + row.2 + row.3 + row.4 + row.5, cost + row.6.unwrap_or_default()));
        let sessions = ledger.sessions.iter().filter(|session| session.provider == agent).count();
        println!("{agent:?}: {sessions} sessions, {tokens} tokens, ${cost:.2}");
    }
    let unpriced: Vec<_> = ledger.models.iter().filter(|model| !model.priced).map(|model| model.name.as_str()).collect();
    let cache_bytes = serde_json::to_vec(&cache).unwrap().len();
    let ledger_bytes = serde_json::to_vec(&ledger).unwrap().len();
    println!("first scan {first:?}, rescan {again:?}, rows {}, cache {cache_bytes} B, payload {ledger_bytes} B, unpriced {unpriced:?}", ledger.rows.len());
}

fn pi_assistant(id: &str, model: &str) -> String {
    json!({"type":"message","id":id,"parentId":"prev1234","timestamp":"2026-10-02T09:15:02.000Z","message":{"role":"assistant","api":"openai-completions","provider":"acme","model":model,"content":[{"type":"text","text":"secret reply"}],"usage":{"input":290,"output":271,"cacheRead":12544,"cacheWrite":64,"cacheWrite1h":16,"reasoning":188,"totalTokens":13105,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}}}}).to_string()
}

#[test]
fn pi_entries_count_each_billed_call_once_and_keep_no_content() {
    let record = parse::pi_line(&pi_assistant("a1b2c3d4", "Acme:Example-Model")).unwrap();
    assert_eq!((record.input, record.cache_read, record.cache_write, record.cache_write_1h, record.output), (290, 12544, 48, 16, 271), "reasoning and 1h cache writes are not added again");
    assert_eq!(record.model.as_str(), "acme:example-model");
    assert_eq!(record.hour, parse::unix_seconds("2026-10-02T09:15:02Z").unwrap() / 3600);
    assert_eq!(record.class, 0);
    assert!(record.key.is_some());
    assert!(!serde_json::to_string(&record).unwrap().contains("secret"));
    // A forked session keeps the entry id, so the key is stable for de-duplication.
    assert_eq!(parse::pi_line(&pi_assistant("a1b2c3d4", "Acme:Example-Model")).unwrap().key, record.key);
    assert_ne!(parse::pi_line(&pi_assistant("other123", "Acme:Example-Model")).unwrap().key, record.key);

    let warm = json!({"type":"usage","id":"f6g7h8i9","timestamp":"2026-10-02T09:18:00Z","kind":"cache_warm","provider":"acme","model":"example-model","usage":{"input":0,"output":0,"cacheRead":50000,"cacheWrite":0,"totalTokens":50000}}).to_string();
    let warm = parse::pi_line(&warm).unwrap();
    assert_eq!((warm.input, warm.cache_read, warm.model.as_str()), (0, 50000, "example-model"));

    let compaction = json!({"type":"compaction","id":"c0ffee00","timestamp":"2026-10-02T09:20:00Z","summary":"secret summary","firstKeptEntryId":"a1b2c3d4","tokensBefore":50000,"usage":{"input":100,"output":20,"cacheRead":200,"cacheWrite":0,"totalTokens":320}}).to_string();
    let summary = parse::pi_line(&compaction).unwrap();
    assert_eq!((summary.input, summary.cache_read, summary.output, summary.model.as_str()), (100, 200, 20, "unknown"), "summary entries have no model but still count");
    assert!(!serde_json::to_string(&summary).unwrap().contains("secret"));
    let branch = json!({"type":"branch_summary","id":"deadbeef","timestamp":"2026-10-02T09:21:00Z","fromId":"a1b2c3d4","summary":"s","usage":{"input":3,"output":2,"cacheRead":0,"cacheWrite":0,"totalTokens":5}}).to_string();
    assert_eq!(parse::pi_line(&branch).unwrap().input, 3);

    // Nested tool-result usage is not a model call; counting it would double a turn.
    let tool = json!({"type":"message","id":"tool0001","timestamp":"2026-10-02T09:16:00Z","message":{"role":"toolResult","toolName":"bash","content":[],"isError":false,"usage":{"input":9,"output":9,"cacheRead":0,"cacheWrite":0,"totalTokens":18}}}).to_string();
    assert_eq!(parse::pi_line(&tool), None);
    let header = json!({"type":"session","version":3,"id":"uuid","timestamp":"2026-10-02T09:00:00Z","cwd":"/p"}).to_string();
    assert_eq!(parse::pi_line(&header), None);
    let zero = json!({"type":"usage","id":"zero","timestamp":"2026-10-02T09:22:00Z","model":"m","usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"totalTokens":0}}).to_string();
    assert_eq!(parse::pi_line(&zero), None);
}

#[test]
fn pi_partial_usage_does_not_panic_or_invent_missing_tokens() {
    let line = json!({"type":"usage","id":"partial","timestamp":"2026-10-02T09:22:00Z","model":"example-model","usage":{"input":7}}).to_string();
    let record = parse::pi_line(&line).unwrap();
    assert_eq!((record.input, record.cache_read, record.cache_write, record.output), (7, 0, 0, 0));
    for usage in [json!({}), json!(null), json!([])] {
        let line = json!({"type":"usage","id":"empty","timestamp":"2026-10-02T09:22:00Z","usage":usage}).to_string();
        assert_eq!(parse::pi_line(&line), None);
    }
}

#[test]
fn pi_hour_cache_writes_keep_token_totals_and_use_their_own_price() {
    let prices = parse_prices(&json!({"model-x":{"mode":"chat","input_cost_per_token":1e-6,"output_cost_per_token":5e-6,"cache_creation_input_token_cost":1e-6,"cache_creation_input_token_cost_above_1hr":2e-6}}));
    let book = PriceBook::from_prices(prices);
    for hour_writes in [0, 16, 64, 96] {
        let line = json!({"type":"usage","id":"cache","timestamp":"2026-10-02T09:22:00Z","model":"model-x","usage":{"cacheWrite":64,"cacheWrite1h":hour_writes}}).to_string();
        let record = parse::pi_line(&line).unwrap();
        let expected_hour = hour_writes.min(64) as u64;
        assert_eq!((record.tokens(), record.cache_write, record.cache_write_1h), (64, 64 - expected_hour, expected_hour));
        let (cost, _) = book.cost(&record).unwrap();
        assert!((cost - (64 + expected_hour) as f64 * 1e-6).abs() < 1e-12);
    }
}

#[test]
fn pi_roots_expand_home_and_prefer_the_session_override() {
    let home = std::env::temp_dir().join("pi-home");
    for (sessions, agent, expected) in [
        (None, None, home.join(".pi/agent/sessions")),
        (None, Some("~/.pi-work"), home.join(".pi-work/sessions")),
        (Some("~/logs"), Some("~/.pi-work"), home.join("logs")),
        (Some("logs"), Some("~/.pi-work"), home.join(".pi-work/sessions")),
        (Some("~"), None, home.clone()),
    ] {
        let root = pi_root(Some(&home), |name| match name {
            "PI_CODING_AGENT_SESSION_DIR" => sessions.map(Into::into),
            "PI_CODING_AGENT_DIR" => agent.map(Into::into),
            _ => None,
        });
        assert_eq!(root, Some(expected));
    }
}

#[test]
fn pi_sessions_are_discovered_deduped_and_linked_to_tasks() {
    let root = std::env::temp_dir().join(format!("pandacode-ledger-pi-{}", uuid::Uuid::new_v4()));
    let sessions = root.join("agent").join("sessions").join("--home-user-proj--");
    std::fs::create_dir_all(&sessions).unwrap();
    let warm = json!({"type":"usage","id":"warm1","timestamp":"2026-10-02T09:18:00Z","provider":"acme","model":"example-model","usage":{"input":0,"output":0,"cacheRead":50000,"cacheWrite":0,"totalTokens":50000}}).to_string();
    let compaction = json!({"type":"compaction","id":"comp1","timestamp":"2026-10-02T09:20:00Z","summary":"s","usage":{"input":100,"output":20,"cacheRead":200,"cacheWrite":0,"totalTokens":320}}).to_string();
    let linked = sessions.join("2026-10-02T09-15-02_aaaa1111.jsonl");
    // A forked session copies the same assistant entry under a new session id.
    std::fs::write(&linked, format!("{}\n{}\n{}\n{}\n", pi_assistant("a1b2c3d4", "acme:example-model"), pi_assistant("a1b2c3d4", "acme:example-model"), warm, compaction)).unwrap();
    let forked = pi_assistant("a1b2c3d4", "acme:example-model");
    let reused_id = forked.replace("2026-10-02T09:15:02.000Z", "2026-10-02T09:15:02.001Z");
    std::fs::write(sessions.join("2026-10-02T10-00-00_bbbb2222.jsonl"), format!("{forked}\n{reused_id}\n{}\n", pi_assistant("other0001", "acme:example-model"))).unwrap();

    let roots: Roots = vec![(Agent::Pi, vec![root.join("agent").join("sessions")])];
    let links = vec!["aaaa1111".to_string()];
    let empty = || Cache { version: CACHE_VERSION, files: HashMap::new() };
    let (mut full, mut slim) = (empty(), empty());
    assert!(refresh_cache(&mut full, &roots, 0));
    assert!(refresh_linked(&mut slim, &roots, &links, 0));
    let per_assistant: u64 = 290 + 12544 + 64 + 271;
    let ledger = aggregate(&full, &book(), 0, 1, None);
    let tokens: u64 = ledger.rows.iter().map(|row| row.2 + row.3 + row.4 + row.5).sum();
    assert_eq!(tokens, per_assistant * 3 + 50000 + 100 + 200 + 20, "fork copies count once; independent same-ID calls still count");
    assert_eq!(ledger.sessions.len(), 2, "each Pi session file counts as a session");
    assert_eq!(task_usage_from_cache(&full, &links, 0), task_usage_from_cache(&slim, &links, 0));
    let task = task_usage_from_cache(&full, &links, 0);
    assert_eq!((task.input, task.cache_read, task.cache_write, task.output), (390, 12544 + 50000 + 200, 64, 291));
    assert_eq!(slim.files.len(), 1, "unlinked Pi sessions are not read");

    // The timestamp ends at the first underscore, and a custom ID can contain others.
    assert!(file_belongs_to("aaaa1111", Agent::Pi, &linked));
    assert!(!file_belongs_to("1111", Agent::Pi, &linked));
    let custom = sessions.join("2026-10-02T10-00-00_other_project.jsonl");
    assert!(file_belongs_to("other_project", Agent::Pi, &custom));
    assert!(!file_belongs_to("project", Agent::Pi, &custom));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn price_lookup_strips_relay_prefixes() {
    let prices = parse_prices(&json!({
        "example-model": {"mode":"chat","input_cost_per_token":1e-6,"output_cost_per_token":5e-6}
    }));
    let book = PriceBook::from_prices(prices);
    assert!(book.find("example-model").is_some());
    assert!(book.find("acme/example-model").is_some());
    assert!(book.find("acme:example-model").is_some());
    assert!(book.find("relay:acme:example-model-20260101").is_some());
    assert!(book.find("nope").is_none());
}

#[test]
#[ignore]
fn regenerate_price_snapshot() {
    let document: serde_json::Value = match std::env::var("PRICE_LIST_FILE") {
        Ok(path) => serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap(),
        Err(_) => tokio::runtime::Runtime::new().unwrap().block_on(download()).unwrap(),
    };
    let prices = parse_prices(&document);
    let snapshot = snapshot_json(&prices);
    println!("{} models", prices.len());
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/usage_ledger/prices.json");
    if std::env::var("UPDATE_PRICE_SNAPSHOT").as_deref() == Ok("1") {
        std::fs::write(&path, &snapshot).unwrap();
    }
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(committed == snapshot, "src/usage_ledger/prices.json is out of date with pricing.rs; regenerate it with UPDATE_PRICE_SNAPSHOT=1 cargo test --lib regenerate_price_snapshot -- --ignored");
}
