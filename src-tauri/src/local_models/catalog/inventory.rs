use super::*;

#[derive(Clone, PartialEq, Eq)]
pub(in crate::local_models) struct MlxInstallation {
    pub(super) path: std::path::PathBuf,
    pub(super) verified: bool,
}

impl MlxInstallation {
    pub(super) fn verification_state(&self) -> String {
        if self.verified { "verified" } else { "unverified_cache" }.into()
    }
}

pub(super) type MlxModels = std::collections::HashMap<String, MlxInstallation>;

#[test]
pub(super) fn unbundled_hf_mlx_snapshots_are_custom_installs_and_count_toward_host_inventory() {
    let temp = crate::local_models::tests::Temp::new();
    let state = LocalModelsState::new(temp.0.join("app")).unwrap();
    let hub = temp.0.join("hub");
    let repo = "mlx-community/Unbundled-Coder-4bit";
    let snapshot = hub.join(format!("models--{}/snapshots/{}", repo.replace('/', "--"), "a".repeat(40)));
    std::fs::create_dir_all(&snapshot).unwrap();
    std::fs::write(snapshot.join("config.json"), r#"{"quantization":{"bits":4}}"#).unwrap();
    std::fs::write(snapshot.join("model.safetensors"), "a fixture shard").unwrap();
    assert!(!state.mlx_inventory.refresh_from(&state.dir, Some(&hub)));
    std::fs::write(snapshot.join("tokenizer.json"), "{}").unwrap();
    assert!(state.mlx_inventory.refresh_from(&state.dir, Some(&hub)));
    let models = models(&state, &SystemHardware::default());
    let imported = models.iter().find(|model| model.runtime_model_id == repo).unwrap();
    assert!(imported.installed && imported.custom_installed);
    assert_eq!(imported.verification_state.as_deref(), Some("unverified_cache"));
    let host = state.host(hosts::MLX).unwrap();
    assert_eq!(hosts::host_info(&state, &host).installed_model_count, 1);
    let third_party = hub.join(format!("models--CodingLab--Model/snapshots/{}", "b".repeat(40)));
    std::fs::create_dir_all(&third_party).unwrap();
    for name in ["config.json", "model.safetensors", "tokenizer.json"] {
        std::fs::copy(snapshot.join(name), third_party.join(name)).unwrap();
    }
    assert!(!state.mlx_inventory.refresh_from(&state.dir, Some(&hub)));
    std::fs::write(third_party.join("config.json"), r#"{"quantization":{"bits":4,"group_size":64}}"#).unwrap();
    assert!(state.mlx_inventory.refresh_from(&state.dir, Some(&hub)));
    assert_eq!(hosts::host_info(&state, &host).installed_model_count, 2);
}

#[derive(Default)]
pub(in crate::local_models) struct MlxInventory {
    pub(super) models: crate::local_models::published_snapshot::Published<MlxModels>,
    pub(super) refresh: std::sync::Mutex<()>,
}

impl MlxInventory {
    pub(in crate::local_models) fn refresh(&self, dir: &std::path::Path, overlay: &Overlay) -> bool {
        self.refresh_with_overlay(dir, installer::hf_hub_cache().as_deref(), overlay)
    }

    #[cfg(test)]
    pub(in crate::local_models) fn refresh_from(&self, dir: &std::path::Path, hub: Option<&std::path::Path>) -> bool {
        self.refresh_with_overlay(dir, hub, &Overlay::default())
    }

    pub(super) fn refresh_with_overlay(
        &self, dir: &std::path::Path, hub: Option<&std::path::Path>, overlay: &Overlay,
    ) -> bool {
        let _refresh = crate::local_models::lock(&self.refresh);
        let builtins = curated().iter().filter(|entry| entry.runtime == LocalCatalogRuntime::Mlx)
            .map(|entry| entry.model.runtime_model_id.clone());
        let dynamic = overlay.stats.keys().filter(|id| overlay.offers_model(id)).cloned();
        let cached = hub.into_iter().flat_map(installer::hf_mlx_repositories);
        let ids: std::collections::BTreeSet<_> = builtins.chain(dynamic).chain(cached).collect();
        let models = ids.into_iter().filter_map(|id| {
            let installation = if let Some(path) = installer::verified_mlx_path(dir, &id) {
                MlxInstallation { path, verified: true }
            } else {
                let path = installer::hf_mlx_snapshot(dir, hub?, &id)?;
                MlxInstallation { path, verified: false }
            };
            Some((id, installation))
        }).collect::<MlxModels>();
        if *self.models.load() == models {
            return false;
        }
        self.models.replace(models);
        true
    }

    pub(in crate::local_models) fn model_path(&self, id: &str) -> Option<std::path::PathBuf> {
        self.models.load().get(id).map(|model| model.path.clone())
    }

    pub(in crate::local_models) fn count(&self) -> usize {
        self.models.load().len()
    }
}

#[tokio::test]
pub(super) async fn mlx_catalog_reads_cached_verified_inventory_until_an_explicit_refresh() {
    let dir = crate::local_models::tests::Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    let id = &curated().iter().find(|entry| entry.runtime == LocalCatalogRuntime::Mlx)
        .unwrap().model.runtime_model_id;
    let path = installer::managed_path(&dir.0, id).unwrap();
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("config.json"), "{}").unwrap();
    std::fs::write(path.join("model.safetensors"), "weights").unwrap();
    std::fs::write(path.join("tokenizer.json"), "{}").unwrap();
    let installed = || models(&state, &SystemHardware::default()).iter()
        .find(|model| model.runtime_model_id == *id).unwrap().installed;
    assert!(!installed());
    state.refresh_mlx_inventory().await;
    assert!(!installed());

    use sha2::{Digest, Sha256};
    let manifest = [("config.json", "{}"), ("model.safetensors", "weights"), ("tokenizer.json", "{}")].map(|(name, text)| {
        serde_json::json!({"path":name,"size":text.len(),"sha256":format!("{:x}", Sha256::digest(text))})
    });
    let manifest_path = path.join(".pandacode-verified-manifest.json");
    std::fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(!installed());
    state.refresh_mlx_inventory().await;
    assert!(installed());
    std::fs::write(path.join("model.safetensors"), "Weights").unwrap();
    let cold = LocalModelsState::new(dir.0.clone()).unwrap();
    cold.refresh_mlx_inventory().await;
    assert!(models(&cold, &SystemHardware::default()).iter()
        .find(|model| model.runtime_model_id == *id).unwrap().installed);
    assert!(installer::verify_mlx_load(&dir.0, id, &path).await.unwrap_err().contains("SHA-256"));
    std::fs::write(path.join("model.safetensors"), "different size").unwrap();
    assert!(installed());
    state.refresh_mlx_inventory().await;
    assert!(!installed());
}
