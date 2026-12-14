use super::*;

pub(super) struct MlxInstall<'a> {
    pub(super) _lease: tokio::sync::MutexGuard<'a, ()>,
    pub(super) destination: PathBuf,
    pub(super) replaced: bool,
}

impl MlxInstall<'_> {
    pub(super) async fn finish(self, progress: &Progress<'_>) {
        let state = progress.state;
        let model_id = &progress.value.model_id;
        let retirement = if self.replaced {
            state.mlx.unload(model_id).await
        } else {
            let path = &self.destination;
            let identity = path.file_name().and_then(|name| name.to_str())
                .ok_or_else(|| "Invalid MLX model path.".to_owned())
                .and_then(|key| read_verified_manifest(&state.dir, key, path))
                .and_then(|(_, digest)| MlxIdentity::new(path, Some(digest)));
            match identity {
                Ok(identity) => state.mlx.retire_replaced_install(model_id, &identity).await,
                Err(error) => Err(error),
            }
        };
        if let Err(error) = retirement {
            eprintln!("Could not retire the previous MLX installation: {error}");
        }
        state.refresh_mlx_inventory().await;
    }
}

pub(super) fn write_staged_manifest(path: &Path, files: &[VerifiedFile]) -> Result<()> {
    let bytes = serde_json::to_vec(files).map_err(|error| error.to_string())?;
    crate::secret_store::write_staged_atomic(path, INSTALLED_MANIFEST, &bytes)
        .map_err(io_error)
}

pub(super) async fn publish_model(
    cache: &StagingDir,
    repo_stage: &StagingDir,
    stage: &StagingDir,
    key: &str,
    files: &[VerifiedFile],
    write_manifest: impl FnOnce(&Path, &[VerifiedFile]) -> Result<()>,
) -> Result<()> {
    let name = format!(".publish-{}", uuid::Uuid::new_v4());
    let publish = repo_stage.child(&name, false)?;
    for file in files {
        // The resume directory may contain arbitrary entries. Only manifest paths move.
        stage.rename(&file.path, &publish, &file.path)?;
        let mut input = publish.file(&file.path, false, false).map_err(io_error)?;
        if input.metadata().await.map_err(io_error)?.len() != file.size {
            return Err(format!(
                "The staged size of {} changed before publishing.",
                file.path
            ));
        }
        if !verify_open_hash(&mut input, &file.sha256).await? {
            return Err(format!(
                "The staged checksum of {} changed before publishing.",
                file.path
            ));
        }
    }
    if !publish.still_at_path()? || !complete_dir(&publish.path) {
        return Err(
            "The staged MLX model folder is incomplete or changed before publishing.".into(),
        );
    }
    if !cache.still_at_path()? {
        return Err("The MLX cache directory changed before publishing.".into());
    }
    // Manifest and weights cross into the installed directory in one rename.
    // If the manifest cannot be written, the previous install is still intact.
    if let Err(error) = write_manifest(&publish.path, files) {
        safe_remove::remove(&repo_stage.path, &[name.into()]).map_err(io_error)?;
        return Err(error);
    }
    let backup = format!(".replaced-{}", uuid::Uuid::new_v4());
    let old_exists = cache.path.join(key).symlink_metadata().is_ok();
    if old_exists {
        cache.rename(key, cache, &backup)?;
    }
    if let Err(error) = repo_stage.rename(&name, cache, key) {
        if old_exists {
            cache.rename(&backup, cache, key).map_err(|restore| {
                format!("{error} Could not restore the previous MLX model: {restore}")
            })?;
        }
        return Err(error);
    }
    if old_exists {
        if let Err(error) = safe_remove::remove(&cache.path, &[backup.into()]) {
            eprintln!("Could not remove the previous MLX installation: {error}");
        }
    }
    Ok(())
}
