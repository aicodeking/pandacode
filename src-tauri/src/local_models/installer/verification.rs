use super::*;

pub(super) const VERIFIED_MANIFESTS: &str = "mlx-verified-manifests";

pub(super) const INSTALLED_MANIFEST: &str = ".pandacode-verified-manifest.json";

pub(super) fn manifest_name(key: &str) -> String {
    format!("{key}.json")
}

#[cfg(test)]
pub(super) fn write_verified_manifest(app_data: &Path, key: &str, files: &[VerifiedFile]) -> Result<()> {
    let manifests = StagingDir::open(app_data)?.child(VERIFIED_MANIFESTS, true)?;
    let name = manifest_name(key);
    let bytes = serde_json::to_vec(files).map_err(|error| error.to_string())?;
    crate::secret_store::write_atomic(&manifests.path, &manifests.path.join(&name), &name, &bytes)
        .map_err(io_error)
}

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct VerifiedFile {
    pub(super) path: String,
    pub(super) size: u64,
    pub(super) sha256: String,
}

pub(super) fn read_verified_manifest(
    app_data: &Path,
    key: &str,
    path: &Path,
) -> Result<(Vec<VerifiedFile>, [u8; 32])> {
    fn regular_size(path: &Path) -> Option<u64> {
        let metadata = path.symlink_metadata().ok()?;
        if !metadata.is_file() {
            return None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.nlink() != 1 {
                return None;
            }
        }
        Some(metadata.len())
    }
    let invalid = || {
        "The managed MLX model has no valid verification manifest. Reinstall the model.".to_owned()
    };
    let in_model = match path.join(INSTALLED_MANIFEST).symlink_metadata() {
        Ok(_) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => return Err(invalid()),
    };
    let (dir, name) = if in_model {
        (StagingDir::open(path), INSTALLED_MANIFEST.to_owned())
    } else {
        // Existing installs recorded verification in the private app data store.
        (StagingDir::open(&app_data.join(VERIFIED_MANIFESTS)), manifest_name(key))
    };
    let dir = dir.map_err(|_| invalid())?;
    const MAX_MANIFEST: u64 = 4 * 1024 * 1024;
    if !path.symlink_metadata().is_ok_and(|meta| meta.is_dir())
        || regular_size(&dir.path.join(&name)).is_none_or(|size| size > MAX_MANIFEST)
    {
        return Err(invalid());
    }
    let input = dir.std_file(&name, false, false).map_err(|_| invalid())?;
    let mut bytes = Vec::new();
    input
        .take(MAX_MANIFEST + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() as u64 > MAX_MANIFEST {
        return Err(invalid());
    }
    let hash = Sha256::digest(&bytes).into();
    let files: Vec<VerifiedFile> = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let mut expected = std::collections::HashSet::new();
    for file in &files {
        if !model_file(&file.path)
            || !valid_sha256(&file.sha256)
            || !expected.insert(std::ffi::OsStr::new(&file.path))
            || regular_size(&path.join(&file.path)) != Some(file.size)
        {
            return Err(invalid());
        }
    }
    if !complete_dir(path) {
        return Err(invalid());
    }
    for entry in std::fs::read_dir(path).map_err(|_| invalid())? {
        let entry = entry.map_err(|_| invalid())?;
        if in_model && entry.file_name() == INSTALLED_MANIFEST {
            continue;
        }
        if !expected.remove(entry.file_name().as_os_str()) {
            return Err(invalid());
        }
    }
    if !expected.is_empty() {
        return Err(invalid());
    }
    Ok((files, hash))
}

pub(super) fn verified_manifest(app_data: &Path, key: &str, path: &Path) -> Result<Vec<VerifiedFile>> {
    read_verified_manifest(app_data, key, path).map(|(files, _)| files)
}

#[cfg(unix)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct VerifiedStat {
    pub(super) size: u64,
    pub(super) modified: std::time::SystemTime,
    pub(super) device: u64,
    pub(super) inode: u64,
    pub(super) ctime: (i64, i64),
}

#[cfg(unix)]
impl VerifiedStat {
    pub(super) fn read(meta: std::fs::Metadata) -> std::io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            size: meta.len(),
            modified: meta.modified()?,
            device: meta.dev(),
            inode: meta.ino(),
            ctime: (meta.ctime(), meta.ctime_nsec()),
        })
    }
}

#[cfg(unix)]
pub(super) type VerifiedModel = ([u8; 32], std::collections::BTreeMap<String, VerifiedStat>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::local_models) struct MlxIdentity {
    pub path: PathBuf,
    pub manifest: Option<[u8; 32]>,
    #[cfg(unix)]
    pub(super) directory: (u64, u64),
}

impl MlxIdentity {
    pub(in crate::local_models) fn new(path: &Path, manifest: Option<[u8; 32]>) -> Result<Self> {
        let path = path.canonicalize().map_err(io_error)?;
        #[cfg(unix)]
        let directory = {
            use std::os::unix::fs::MetadataExt;
            let meta = path.metadata().map_err(io_error)?;
            (meta.dev(), meta.ino())
        };
        Ok(Self { path, manifest, #[cfg(unix)] directory })
    }
}

pub(in crate::local_models) async fn verify_mlx_installation(dir: &Path, repo: &str, path: &Path) -> Result<MlxIdentity> {
    let managed = managed_path(dir, repo).as_deref() == Some(path);
    let path = path.to_owned();
    let dir = dir.to_owned();
    crate::blocking(move || {
        let manifest = if managed {
            let key = path.file_name().and_then(|name| name.to_str()).ok_or("Invalid MLX model path.")?;
            Some(verify_installed_digests(&dir, key, &path)?)
        } else {
            None
        };
        MlxIdentity::new(&path, manifest)
    }).await
}

#[cfg(test)]
pub(in crate::local_models) async fn verify_mlx_load(dir: &Path, repo: &str, path: &Path) -> Result<bool> {
    if managed_path(dir, repo).as_deref() != Some(path) {
        return Ok(false);
    }
    verify_mlx_installation(dir, repo, path).await.map(|identity| identity.manifest.is_some())
}

pub(super) fn verify_installed_digests(app_data: &Path, key: &str, path: &Path) -> Result<[u8; 32]> {
    #[cfg(unix)]
    static VERIFIED: std::sync::LazyLock<
        std::sync::Mutex<std::collections::BTreeMap<PathBuf, VerifiedModel>>,
    > = std::sync::LazyLock::new(Default::default);

    let changed = || {
        "A managed MLX model file changed or failed SHA-256 verification. Reinstall the model."
            .to_owned()
    };
    let (files, manifest_hash) = read_verified_manifest(app_data, key, path)?;
    let dir = StagingDir::open(path)?;
    #[cfg(unix)]
    let cached = crate::local_models::lock(&VERIFIED)
        .get(path)
        .filter(|(hash, _)| *hash == manifest_hash)
        .cloned();
    #[cfg(unix)]
    let mut verified = std::collections::BTreeMap::new();

    for file in files {
        let mut input = dir.std_file(&file.path, false, false).map_err(io_error)?;
        let metadata = input.metadata().map_err(io_error)?;
        if !metadata.is_file() || metadata.len() != file.size {
            return Err(changed());
        }
        #[cfg(unix)]
        let before = VerifiedStat::read(metadata).map_err(io_error)?;
        #[cfg(unix)]
        let hit = cached.as_ref().and_then(|(_, stats)| stats.get(&file.path)) == Some(&before);
        #[cfg(not(unix))]
        let hit = false;
        if !hit {
            let mut digest = Sha256::new();
            let size = std::io::copy(&mut input, &mut digest).map_err(io_error)?;
            if size != file.size
                || !format!("{:x}", digest.finalize()).eq_ignore_ascii_case(&file.sha256)
            {
                return Err(changed());
            }
        }
        #[cfg(unix)]
        {
            if VerifiedStat::read(input.metadata().map_err(io_error)?).map_err(io_error)? != before
            {
                return Err(changed());
            }
            verified.insert(file.path, before);
        }
    }
    if !dir.still_at_path()? {
        return Err(changed());
    }
    #[cfg(unix)]
    {
        for (name, version) in &verified {
            let meta = path.join(name).symlink_metadata().map_err(io_error)?;
            if !meta.is_file() || VerifiedStat::read(meta).map_err(io_error)? != *version {
                return Err(changed());
            }
        }
        let mut cache = crate::local_models::lock(&VERIFIED);
        if cache.len() >= 64 && !cache.contains_key(path) {
            cache.pop_first();
        }
        cache.insert(path.to_owned(), (manifest_hash, verified));
    }
    Ok(manifest_hash)
}

pub(super) async fn verify_existing_install(app_data: &Path, key: &str, path: &Path) -> bool {
    let Ok(files) = verified_manifest(app_data, key, path) else {
        return false;
    };
    let Ok(dir) = StagingDir::open(path) else {
        return false;
    };
    for file in files {
        let Ok(mut input) = dir.file(&file.path, false, false) else {
            return false;
        };
        if !verify_open_hash(&mut input, &file.sha256)
            .await
            .unwrap_or(false)
        {
            return false;
        }
    }
    dir.still_at_path().unwrap_or(false)
}

pub(in crate::local_models) fn verified_mlx_path(dir: &Path, repo: &str) -> Option<PathBuf> {
    let path = managed_path(dir, repo)?;
    if !path.symlink_metadata().is_ok_and(|metadata| metadata.is_dir()) {
        return None;
    }
    let key = path.file_name()?.to_str()?;
    verified_manifest(dir, key, &path).ok()?;
    Some(path)
}

pub(in crate::local_models) fn mlx_path(dir: &Path, repo: &str) -> Option<PathBuf> {
    verified_mlx_path(dir, repo).or_else(|| {
        hf_mlx_snapshot(dir, &hf_hub_cache()?, repo)
    })
}
