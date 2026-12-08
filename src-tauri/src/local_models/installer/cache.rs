use super::*;

pub(in crate::local_models) fn parts(repo: &str) -> Option<(&str, &str)> {
    cache_repo_parts(repo).filter(|(owner, _)| *owner == "mlx-community")
}

pub(super) fn cache_repo_parts(repo: &str) -> Option<(&str, &str)> {
    let (owner, name) = repo.split_once('/')?;
    let safe = |component: &str| component.len() <= 180
        && component.starts_with(|c: char| c.is_ascii_alphanumeric())
        && component.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    (safe(owner) && !owner.contains("--") && safe(name)).then_some((owner, name))
}

pub(in crate::local_models) fn managed_path(dir: &Path, repo: &str) -> Option<PathBuf> {
    let (owner, name) = parts(repo)?;
    Some(dir.join("mlx-models").join(format!("{owner}--{name}")))
}

pub(super) fn staging_parent(dir: &Path, repo: &str) -> Option<PathBuf> {
    let (owner, name) = parts(repo)?;
    Some(
        dir.join("mlx-models")
            .join(".downloads")
            .join(format!("{owner}--{name}")),
    )
}

pub(super) fn has_tokenizer(has: impl Fn(&str) -> bool) -> bool {
    ["tokenizer.json", "tokenizer.model", "spiece.model", "sentencepiece.bpe.model",
        "tokenizer.tiktoken", "tekken.json"]
        .into_iter().any(&has)
        || (has("vocab.json") && has("merges.txt"))
}

pub(super) fn complete_dir(path: &Path) -> bool {
    if !path.join("config.json").is_file() || !has_tokenizer(|file| {
        path.join(file).metadata().is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
    }) {
        return false;
    }
    match std::fs::File::open(path.join("model.safetensors.index.json")) {
        Ok(index) => {
            let value: Value = serde_json::from_reader(index.take(4 * 1024 * 1024)).unwrap_or_default();
            return indexed_shards_present(&value, |file| nonempty_file(&path.join(file)));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
        Err(_) => return false,
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return false;
    };
    let mut shard_set = None;
    let mut shards = std::collections::HashSet::new();
    let mut standalone = false;
    for entry in entries {
        let Ok(entry) = entry else { return false };
        let name = entry.file_name();
        let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(".safetensors")) else {
            continue;
        };
        if let Some((name, total)) = stem.rsplit_once("-of-") {
            let Some((prefix, number)) = name.rsplit_once('-') else { return false };
            if number.len() != 5 || total.len() != 5 { return false; }
            let (Ok(number), Ok(total)) = (number.parse::<u32>(), total.parse::<u32>()) else {
                return false;
            };
            let set = (prefix.to_owned(), total);
            if !(1..=total).contains(&number) || !nonempty_file(&entry.path()) || !shards.insert(number)
                || shard_set.as_ref().is_some_and(|existing| *existing != set)
            {
                return false;
            }
            shard_set = Some(set);
        } else if matches!(stem, "model" | "weights") {
            standalone |= nonempty_file(&entry.path());
        }
    }
    shard_set.map_or(standalone, |(_, total)| shards.len() == total as usize)
}

pub(super) fn indexed_shards_present(index: &Value, mut present: impl FnMut(&str) -> bool) -> bool {
    let Some(weights) = index["weight_map"].as_object() else { return false; };
    let mut shards = std::collections::BTreeSet::new();
    for value in weights.values() {
        let Some(file) = value.as_str().filter(|file| file.ends_with(".safetensors") && safe_filename(file))
        else { return false; };
        shards.insert(file);
    }
    !shards.is_empty() && shards.into_iter().all(&mut present)
}

#[test]
pub(super) fn a_weight_index_checks_each_distinct_shard_once() {
    let map: serde_json::Map<String, Value> = (0..400)
        .map(|tensor| (format!("tensor{tensor}"), json!(format!("weights-{}.safetensors", tensor % 8))))
        .collect();
    let mut checks = 0;
    assert!(indexed_shards_present(&json!({"weight_map":map}), |_| {
        checks += 1;
        true
    }));
    assert_eq!(checks, 8);
}

pub(super) fn nonempty_file(path: &Path) -> bool {
    path.metadata().is_ok_and(|meta| meta.is_file() && meta.len() > 0)
}

pub(in crate::local_models) fn hf_hub_cache() -> Option<PathBuf> {
    std::env::var_os("HF_HUB_CACHE")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HF_HOME").map(PathBuf::from).map(|home| home.join("hub")))
        .or_else(|| dirs::home_dir().map(|home| home.join(".cache/huggingface/hub")))
}

pub(in crate::local_models) fn hf_mlx_snapshot(app_data: &Path, hub: &Path, repo: &str) -> Option<PathBuf> {
    let (owner, name) = cache_repo_parts(repo)?;
    let hub = hub.canonicalize().ok()?;
    let cached = hub.join(format!("models--{owner}--{name}")).canonicalize().ok()?;
    let app_data = app_data.canonicalize().ok()?;
    if !cached.starts_with(&hub) || cached.starts_with(&app_data) {
        return None;
    }
    let snapshots = cached.join("snapshots").canonicalize().ok()?;
    if !snapshots.starts_with(&cached) {
        return None;
    }
    let complete = |path: PathBuf| {
        let path = path.canonicalize().ok()?;
        if !path.starts_with(&snapshots) {
            return None;
        }
        let config = std::fs::File::open(path.join("config.json")).ok()?;
        let config: Value = serde_json::from_reader(config.take(1024 * 1024)).ok()?;
        let mlx_config = config["quantization"]["group_size"].as_u64().is_some_and(|n| n > 0)
            && config["quantization"]["bits"].as_u64().is_some_and(|n| (2..=8).contains(&n));
        (config.is_object() && (owner == "mlx-community" || mlx_config) && complete_dir(&path)).then_some(path)
    };
    let reference = || {
        let mut text = String::new();
        std::fs::File::open(cached.join("refs/main")).ok()?.take(128).read_to_string(&mut text).ok()?;
        Some(text)
    };
    if let Some(path) = reference()
        .filter(|revision| revision_valid(revision.trim()))
        .and_then(|revision| complete(snapshots.join(revision.trim())))
    {
        return Some(path);
    }
    std::fs::read_dir(snapshots.clone())
        .ok()?
        .flatten()
        .take(32)
        .filter(|entry| entry.file_name().to_str().is_some_and(revision_valid))
        .find_map(|entry| complete(entry.path()))
}

pub(in crate::local_models) fn hf_mlx_repositories(hub: &Path) -> impl Iterator<Item = String> {
    std::fs::read_dir(hub).into_iter().flatten().take(2048).flatten().filter_map(|entry| {
        let name = entry.file_name();
        let (owner, name) = name.to_str()?.strip_prefix("models--")?.split_once("--")?;
        let repo = format!("{owner}/{name}");
        cache_repo_parts(&repo)?;
        Some(repo)
    })
}
