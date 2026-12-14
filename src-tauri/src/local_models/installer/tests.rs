use super::*;

#[test]
fn mlx_weights_without_an_index_require_the_complete_shard_set() {
    let temp = super::super::tests::Temp::new();
    let write = |name, text| std::fs::write(temp.0.join(name), text).unwrap();
    write("config.json", "{}");
    write("tokenizer.json", "{}");
    write("model-00001-of-00003.safetensors", "weights");
    assert!(!complete_dir(&temp.0));
    write("model-00002-of-00003.safetensors", "weights");
    write("model-00003-of-00003.safetensors", "");
    assert!(!complete_dir(&temp.0));
    write("model-00003-of-00003.safetensors", "weights");
    assert!(complete_dir(&temp.0));
    write("model-00001-of-00002.safetensors", "weights");
    assert!(!complete_dir(&temp.0));
    for entry in std::fs::read_dir(&temp.0).unwrap().flatten() {
        if entry.path().extension().is_some_and(|ext| ext == "safetensors") {
            std::fs::remove_file(entry.path()).unwrap();
        }
    }
    write("model.safetensors", "weights");
    assert!(complete_dir(&temp.0));
}

#[tokio::test]
async fn mlx_publish_commits_before_cancellation_and_still_refreshes_inventory() {
    let temp = super::super::tests::Temp::new();
    let state = LocalModelsState::new(temp.0.clone()).unwrap();
    let model = &catalog::curated().iter().find(|entry| entry.runtime == LocalCatalogRuntime::Mlx).unwrap().model;
    let destination = managed_path(&state.dir, &model.runtime_model_id).unwrap();
    let root = destination.parent().unwrap();
    std::fs::create_dir_all(root).unwrap();
    let cache = StagingDir::open(root).unwrap();
    let downloads = cache.child(".partial", false).unwrap();
    let stage = downloads.child("revision", false).unwrap();
    let files = [("config.json", "{}"), ("model.safetensors", "weights"), ("tokenizer.json", "{}")].map(|(path, data)| {
        std::fs::write(stage.path.join(path), data).unwrap();
        VerifiedFile { path: path.into(), size: data.len() as u64, sha256: format!("{:x}", Sha256::digest(data.as_bytes())) }
    });
    let key = destination.file_name().unwrap().to_str().unwrap();
    let cancelled = Cancellation::default();
    let install = until_cancelled(&state, &cancelled, async {
        let lease = state.mlx.exclusive.lock().await;
        publish_model(&cache, &downloads, &stage, key, &files, write_staged_manifest).await.unwrap();
        cancelled.cancel();
        MlxInstall { _lease: lease, destination: destination.clone(), replaced: true }
    }).await.expect("the committed publish must win");
    let now = Instant::now();
    let progress = Progress { app: None, state: &state, last_emit: now, started: now, base: 0,
        value: LocalModelDownloadProgress {
            model_id: model.id.clone(), runtime: LocalCatalogRuntime::Mlx, host_id: model.host_id.clone(),
            phase: DownloadPhase::Verifying, downloaded_bytes: 0, total_bytes: None,
            percent: None, speed_bytes_per_sec: None, status_text: String::new(), error: None,
        },
    };
    install.finish(&progress).await;
    assert!(cancelled.is_cancelled());
    assert!(state.mlx_inventory.model_path(&model.runtime_model_id).is_some());
}

#[test]
fn mlx_weights_require_an_lfs_sha256_digest() {
    for extension in ["safetensors", "bin", "npz", "gguf"] {
        let tree = json!([
            {"type":"file", "path":"config.json", "size":2},
            {"type":"file", "path":format!("weights.{extension}"), "size":3, "sha256":"0".repeat(64)},
        ]);
        assert!(model_manifest(tree)
            .err()
            .unwrap()
            .contains("requires a valid SHA-256 LFS digest"));
    }
}

async fn managed_model_with_tampered_weights() -> (
    super::super::tests::Temp,
    std::sync::Arc<LocalModelsState>,
    LocalCatalogModel,
) {
    use super::super::tests::Temp;

    let dir = Temp::new();
    let state = std::sync::Arc::new(LocalModelsState::new(dir.0.join("app-data")).unwrap());
    let repo = catalog::curated().iter().find(|entry| entry.runtime == LocalCatalogRuntime::Mlx)
        .unwrap().model.runtime_model_id.as_str();
    let path = managed_path(&state.dir, repo).unwrap();
    std::fs::create_dir_all(&path).unwrap();
    let files =
        [("config.json", "{}"), ("weights.safetensors", "weights"), ("tokenizer.json", "{}")].map(|(name, bytes)| {
            std::fs::write(path.join(name), bytes).unwrap();
            VerifiedFile {
                path: name.into(),
                size: bytes.len() as u64,
                sha256: format!("{:x}", Sha256::digest(bytes.as_bytes())),
            }
        });
    let key = path.file_name().unwrap().to_str().unwrap();
    write_verified_manifest(&state.dir, key, &files).unwrap();
    state.refresh_mlx_inventory().await;
    let host = state.host(hosts::MLX).unwrap();
    state
        .remember_discovered(
            &host,
            state.probe_epoch(&host).unwrap(),
            hosts::Discovered::new(repo.into()),
        )
        .unwrap();
    let model = state
        .model(&catalog::model_key(hosts::MLX, repo), None)
        .unwrap();
    assert!(verify_mlx_load(&state.dir, repo, &path).await.unwrap());
    assert!(verify_mlx_load(&state.dir, repo, &path).await.unwrap());
    std::fs::write(path.join("weights.safetensors"), "Weights").unwrap();
    (dir, state, model)
}

#[tokio::test]
async fn mlx_load_model_refuses_an_import_without_local_verification() {
    let dir = super::super::tests::Temp::new();
    let state = LocalModelsState::new(dir.0.join("app-data")).unwrap();
    let path = dir.0.join("hf/snapshots/fixture");
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("config.json"), "{}").unwrap();
    std::fs::write(path.join("model.safetensors"), "weights").unwrap();
    std::fs::write(path.join("tokenizer.json"), "{}").unwrap();
    let forged =
        [("config.json", "{}"), ("model.safetensors", "weights"), ("tokenizer.json", "{}")].map(|(path, bytes)| {
            VerifiedFile {
                path: path.into(),
                size: bytes.len() as u64,
                sha256: format!("{:x}", Sha256::digest(bytes)),
            }
        });
    std::fs::write(
        path.join(".pandacode-verified-manifest.json"),
        serde_json::to_vec(&forged).unwrap(),
    )
    .unwrap();
    let model = catalog::curated()
        .iter()
        .find(|entry| entry.runtime == LocalCatalogRuntime::Mlx)
        .unwrap()
        .model
        .clone();
    let host = state.host(hosts::MLX).unwrap();
    let revision = HostRevision::new(host, &lock(&state.config));
    let error = load_verified_mlx(&state, &model, &path, &revision)
        .await
        .unwrap_err();
    assert!(error.contains("Imported MLX cache is unverified — reinstall/verify"));
    assert!(!state.mlx.running());
}

#[tokio::test]
async fn mlx_load_model_rejects_a_same_size_weight_change_after_verification() {
    let (_dir, state, model) = managed_model_with_tampered_weights().await;
    let (_, revision) = super::super::selected_model(&state, &model.id, None, None).unwrap();
    let error = set_loaded(&state, &model, &revision, true, false, None)
        .await
        .unwrap_err();
    assert!(error.contains("SHA-256 verification"), "{error}");
    assert!(!state.mlx.running());
}

#[tokio::test]
async fn mlx_runner_rejects_a_same_size_weight_change_after_verification() {
    use super::super::{runner, tests::run_config};
    use crate::providers::Sink;
    use std::sync::Arc;

    let (dir, state, model) = managed_model_with_tampered_weights().await;
    let (_hold, input) = tokio::sync::mpsc::unbounded_channel();
    let sink: Sink = Arc::new(|event| assert_ne!(event.kind, "turn_start"));
    let error = runner::run(
        run_config(&dir, model.id),
        sink,
        input,
        vec![],
        state.clone(),
        None,
    )
    .await
    .unwrap_err();
    assert!(error.contains("SHA-256 verification"), "{error}");
    assert!(!state.mlx.running());
}

#[tokio::test]
async fn mlx_publish_only_moves_verified_manifest_files_from_resume_stage() {
    let dir = super::super::tests::Temp::new();
    let cache = StagingDir::open(&dir.0).unwrap();
    let partial = cache.child("partial", false).unwrap();
    let stage = partial.child("revision", false).unwrap();
    let manifest =
        [("config.json", "{}"), ("model.safetensors", "weights"), ("tokenizer.json", "{}")].map(|(path, bytes)| {
            VerifiedFile {
                path: path.into(),
                size: bytes.len() as u64,
                sha256: format!("{:x}", Sha256::digest(bytes.as_bytes())),
            }
        });
    for (name, bytes) in [
        ("config.json", "{}"),
        ("model.safetensors", "weights"),
        ("tokenizer.json", "{}"),
        ("unverified.safetensors", "stray"),
        ("model.safetensors.index.json", "stray"),
    ] {
        std::fs::write(stage.path.join(name), bytes).unwrap();
    }
    publish_model(&cache, &partial, &stage, "installed", &manifest, write_staged_manifest)
        .await
        .unwrap();
    let installed = cache.path.join("installed");
    assert!(complete_dir(&installed));
    assert_eq!(std::fs::read_dir(&installed).unwrap().count(), 4);
    assert!(installed.join(INSTALLED_MANIFEST).is_file());
    assert_eq!(
        verified_manifest(&dir.0, "installed", &installed)
            .unwrap()
            .len(),
        3
    );
    assert!(verify_existing_install(&dir.0, "installed", &installed).await);
    assert!(!installed.join("unverified.safetensors").exists());
    assert!(!installed.join("model.safetensors.index.json").exists());
}

#[tokio::test]
async fn mlx_failed_manifest_staging_preserves_verified_install_and_never_publishes_weights() {
    let dir = super::super::tests::Temp::new();
    let repo = "mlx-community/rollback-test";
    let destination = managed_path(&dir.0, repo).unwrap();
    let key = destination.file_name().unwrap().to_str().unwrap();
    let root = destination.parent().unwrap();
    std::fs::create_dir_all(root).unwrap();
    let cache = StagingDir::open(root).unwrap();
    let downloads = cache.child(".partial", false).unwrap();
    let files = |weights: &str| {
        [("config.json", "{}"), ("model.safetensors", weights), ("tokenizer.json", "{}")].map(|(name, content)| {
            VerifiedFile {
                path: name.into(),
                size: content.len() as u64,
                sha256: format!("{:x}", Sha256::digest(content.as_bytes())),
            }
        })
    };
    for existing in [false, true] {
        if existing {
            std::fs::create_dir(&destination).unwrap();
            std::fs::write(destination.join("config.json"), "{}").unwrap();
            std::fs::write(destination.join("model.safetensors"), "old").unwrap();
            std::fs::write(destination.join("tokenizer.json"), "{}").unwrap();
            write_staged_manifest(&destination, &files("old")).unwrap();
        }
        let stage = downloads.child("stage", true).unwrap();
        std::fs::write(stage.path.join("config.json"), "{}").unwrap();
        std::fs::write(stage.path.join("model.safetensors"), "new").unwrap();
        std::fs::write(stage.path.join("tokenizer.json"), "{}").unwrap();
        let error = publish_model(&cache, &downloads, &stage, key, &files("new"), |path, files| {
            write_staged_manifest(path, files)?;
            Err("simulated manifest write failure".into())
        }).await.unwrap_err();
        assert_eq!(error, "simulated manifest write failure");
        assert_eq!(verified_mlx_path(&dir.0, repo).is_some(), existing);
        if existing {
            assert_eq!(std::fs::read(destination.join("model.safetensors")).unwrap(), b"old");
            assert!(verify_mlx_load(&dir.0, repo, &destination).await.unwrap());
        } else {
            assert!(!destination.exists());
        }
        assert!(!std::fs::read_dir(&downloads.path).unwrap().flatten()
            .any(|entry| entry.file_name().to_string_lossy().starts_with(".publish-")));
    }
}

#[tokio::test]
async fn verified_mlx_install_replaces_imported_inventory_without_modifying_hub_cache() {
    let temp = super::super::tests::Temp::new();
    let state = LocalModelsState::new(temp.0.join("app-data")).unwrap();
    let repo = &catalog::curated().iter()
        .find(|entry| entry.runtime == LocalCatalogRuntime::Mlx).unwrap().model.runtime_model_id;
    let hub = temp.0.join("hub");
    let snapshot = hub.join(format!("models--{}/snapshots/{}", repo.replace('/', "--"), "a".repeat(40)));
    std::fs::create_dir_all(&snapshot).unwrap();
    std::fs::write(snapshot.join("config.json"), "{}").unwrap();
    std::fs::write(snapshot.join("model.safetensors"), "imported weights").unwrap();
    std::fs::write(snapshot.join("vocab.json"), "{}").unwrap();
    assert!(hf_mlx_snapshot(&state.dir, &hub, repo).is_none());
    std::fs::write(snapshot.join("merges.txt"), "#version: 0.2").unwrap();
    assert!(state.mlx_inventory.refresh_from(&state.dir, Some(&hub)));
    let model = || super::super::selected_model(&state, &catalog::model_key(hosts::MLX, repo), None, None).unwrap().0;
    assert_eq!(model().verification_state.as_deref(), Some("unverified_cache"));
    assert!(model().installed);

    let destination = managed_path(&state.dir, repo).unwrap();
    let key = destination.file_name().unwrap().to_str().unwrap();
    assert!(!verify_existing_install(&state.dir, key, &destination).await);
    let root = destination.parent().unwrap();
    std::fs::create_dir_all(root).unwrap();
    let cache = StagingDir::open(root).unwrap();
    let partial = cache.child(".partial", false).unwrap();
    let stage = partial.child("revision", false).unwrap();
    let files = [("config.json", "{}"), ("model.safetensors", "verified weights"), ("tokenizer.json", "{}")].map(|(path, bytes)| {
        std::fs::write(stage.path.join(path), bytes).unwrap();
        VerifiedFile {
            path: path.into(), size: bytes.len() as u64,
            sha256: format!("{:x}", Sha256::digest(bytes.as_bytes())),
        }
    });
    publish_model(&cache, &partial, &stage, key, &files, write_staged_manifest).await.unwrap();
    assert!(state.mlx_inventory.refresh_from(&state.dir, Some(&hub)));
    assert_eq!(model().verification_state.as_deref(), Some("verified"));
    assert!(verify_mlx_load(&state.dir, repo, &destination).await.unwrap());
    assert_eq!(std::fs::read_to_string(snapshot.join("model.safetensors")).unwrap(), "imported weights");
}

#[tokio::test]
async fn managed_mlx_requires_tokenizer_artifacts_even_with_a_valid_manifest() {
    let temp = super::super::tests::Temp::new();
    let repo = "mlx-community/no-tokenizer";
    let path = managed_path(&temp.0, repo).unwrap();
    std::fs::create_dir_all(&path).unwrap();
    let files = [("config.json", "{}"), ("model.safetensors", "weights"), ("tokenizer_config.json", "{}")]
        .map(|(name, bytes)| {
            std::fs::write(path.join(name), bytes).unwrap();
            VerifiedFile {
                path: name.into(), size: bytes.len() as u64,
                sha256: format!("{:x}", Sha256::digest(bytes.as_bytes())),
            }
        });
    let key = path.file_name().unwrap().to_str().unwrap();
    write_verified_manifest(&temp.0, key, &files).unwrap();
    assert!(!verify_existing_install(&temp.0, key, &path).await);
    assert!(verified_mlx_path(&temp.0, repo).is_none());
    assert!(verify_mlx_load(&temp.0, repo, &path).await.is_err());
}

#[tokio::test]
async fn unmanifested_and_tampered_mlx_directories_cannot_bypass_install_verification() {
    let dir = super::super::tests::Temp::new();
    let repo = "mlx-community/fixture";
    let path = managed_path(&dir.0, repo).unwrap();
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("config.json"), "{}").unwrap();
    std::fs::write(path.join("weights.safetensors"), "weights").unwrap();
    std::fs::write(path.join("tokenizer.json"), "{}").unwrap();
    let key = path.file_name().unwrap().to_str().unwrap();
    assert!(complete_dir(&path));
    assert!(verified_mlx_path(&dir.0, repo).is_none());
    assert!(!verify_existing_install(&dir.0, key, &path).await);
    assert!(verify_mlx_load(&dir.0, repo, &path)
        .await
        .unwrap_err()
        .contains("Reinstall"));
    assert!(!verify_mlx_load(&dir.0, repo, &dir.0.join("imported"))
        .await
        .unwrap());

    let files =
        [("config.json", "{}"), ("weights.safetensors", "weights"), ("tokenizer.json", "{}")].map(|(path, bytes)| {
            VerifiedFile {
                path: path.into(),
                size: bytes.len() as u64,
                sha256: format!("{:x}", Sha256::digest(bytes.as_bytes())),
            }
        });
    write_verified_manifest(&dir.0, key, &files).unwrap();
    assert!(verify_mlx_load(&dir.0, repo, &path).await.unwrap());
    assert!(verify_existing_install(&dir.0, key, &path).await);
    std::fs::write(path.join("weights.safetensors"), "changed").unwrap();
    assert!(!verify_existing_install(&dir.0, key, &path).await);
    std::fs::write(path.join("weights.safetensors"), "different size").unwrap();
    assert!(verify_mlx_load(&dir.0, repo, &path).await.is_err());

    let cache = StagingDir::open(path.parent().unwrap()).unwrap();
    let partial = cache.child(".partial", false).unwrap();
    let stage = partial.child("revision", false).unwrap();
    std::fs::write(stage.path.join("config.json"), "{}").unwrap();
    std::fs::write(stage.path.join("weights.safetensors"), "weights").unwrap();
    std::fs::write(stage.path.join("tokenizer.json"), "{}").unwrap();
    publish_model(
        &cache,
        &partial,
        &stage,
        path.file_name().unwrap().to_str().unwrap(),
        &files,
        write_staged_manifest,
    )
    .await
    .unwrap();
    assert!(verify_existing_install(&dir.0, key, &path).await);
}
