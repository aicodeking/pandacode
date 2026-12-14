use super::*;

#[derive(Deserialize)]
pub(super) struct RepoFile {
    #[serde(rename = "type")]
    pub(super) kind: String,
    pub(super) path: String,
    pub(super) size: u64,
    pub(super) lfs: Option<Lfs>,
    pub(super) sha256: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Lfs {
    #[serde(default)]
    pub(super) oid: Option<String>,
    pub(super) sha256: Option<String>,
}

impl RepoFile {
    pub(super) fn checksum(&self) -> Option<&str> {
        let lfs = self.lfs.as_ref();
        let hash = if is_weight_file(&self.path) {
            lfs.and_then(|lfs| lfs.oid.as_deref())
        } else {
            lfs.and_then(|lfs| lfs.sha256.as_deref().or(lfs.oid.as_deref()))
                .or(self.sha256.as_deref())
        };
        hash.map(|hash| hash.strip_prefix("sha256:").unwrap_or(hash))
    }

    pub(super) fn validate_checksum(&self) -> Result<()> {
        match self.checksum() {
            Some(hash) if valid_sha256(hash) => Ok(()),
            None if !is_weight_file(&self.path) => Ok(()),
            _ if is_weight_file(&self.path) => Err(format!(
                "MLX weight file {} requires a valid SHA-256 LFS digest.",
                self.path
            )),
            _ => Err("Hugging Face returned an invalid SHA-256 checksum.".into()),
        }
    }
}

pub(super) fn valid_sha256(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn revision_valid(revision: &str) -> bool {
    revision.len() == 40 && revision.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn safe_filename(name: &str) -> bool {
    !name.is_empty()
        && name.len() < 240
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub(super) fn model_file(name: &str) -> bool {
    safe_filename(name)
        && (is_weight_file(name)
            || matches!(
                name,
                "config.json"
                    | "generation_config.json"
                    | "model.safetensors.index.json"
                    | "tokenizer.json"
                    | "tokenizer_config.json"
                    | "tokenizer.model"
                    | "spiece.model"
                    | "sentencepiece.bpe.model"
                    | "tokenizer.tiktoken"
                    | "chat_template.jinja"
                    | "special_tokens_map.json"
                    | "added_tokens.json"
                    | "vocab.json"
                    | "merges.txt"
                    | "tekken.json"
                    | "vocab.txt"
                    | "preprocessor_config.json"
                    | "processor_config.json"
                    | "params.json"
            ))
}

pub(super) fn is_weight_file(name: &str) -> bool {
    [".safetensors", ".bin", ".npz", ".gguf"]
        .iter()
        .any(|extension| name.ends_with(extension))
}

pub(super) fn model_manifest(tree: Value) -> Result<Vec<RepoFile>> {
    let files: Vec<RepoFile> =
        serde_json::from_value(tree).map_err(|_| "Hugging Face returned an invalid file list.")?;
    let mut seen = std::collections::HashSet::new();
    let files: Vec<_> = files
        .into_iter()
        .filter(|file| file.kind == "file" && model_file(&file.path))
        .collect();
    for file in &files {
        if !seen.insert(&file.path) {
            return Err("Hugging Face returned a duplicate model file path.".into());
        }
        file.validate_checksum()?;
    }
    if !seen.contains(&"config.json".to_owned())
        || !files.iter().any(|file| file.path.ends_with(".safetensors"))
        || !has_tokenizer(|name| files.iter().any(|file| file.path == name && file.size > 0))
    {
        return Err("This repository does not contain a complete MLX model.".into());
    }
    Ok(files)
}

pub(super) async fn download_mlx<'a>(dir: &Path, repo: &str, progress: &mut Progress<'a>) -> Result<MlxInstall<'a>> {
    let destination = managed_path(dir, repo).ok_or("Invalid MLX repository.")?;
    let key = destination
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Invalid model cache path.")?;
    // An imported Hub snapshot is a separate path and does not satisfy a
    // verified install. Publish verified weights into the managed directory.
    if verify_existing_install(dir, key, &destination).await {
        let lease = progress.state.mlx.exclusive.lock().await;
        return Ok(MlxInstall { _lease: lease, destination, replaced: false });
    }
    let client = hosts::client_builder()
        .no_proxy()
        .read_timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let url = attempt.url();
            let trusted = url.host_str().is_some_and(|host| {
                host == "huggingface.co"
                    || host.ends_with(".huggingface.co")
                    || host.ends_with(".hf.co")
            });
            if attempt.previous().len() < 5
                && url.scheme() == "https"
                && trusted
                && url.username().is_empty()
                && url.password().is_none()
            {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|_| "Could not configure the Hugging Face connection.")?;
    let metadata = hosts::response_json(
        hosts::send(client.get(format!("https://huggingface.co/api/models/{repo}"))).await?,
    )
    .await?;
    let revision = metadata["sha"]
        .as_str()
        .filter(|sha| revision_valid(sha))
        .ok_or("Hugging Face returned no model revision.")?;
    let tree = hosts::response_json(
        hosts::send(client.get(format!(
            "https://huggingface.co/api/models/{repo}/tree/{revision}"
        )))
        .await?,
    )
    .await?;
    let files = model_manifest(tree)?;
    let total = files
        .iter()
        .try_fold(0u64, |sum, file| sum.checked_add(file.size))
        .ok_or("The model file sizes are invalid.")?;
    let cache = StagingDir::open(dir)?.child("mlx-models", true)?;
    let downloads = cache.child(".downloads", true)?;
    let repo_stage = downloads.child(key, true)?;
    let stage = repo_stage.child(revision, true)?;
    let mut have = 0u64;
    let mut offsets = Vec::with_capacity(files.len());
    for file in &files {
        if let Some(hash) = file.checksum() {
            if let Some(mut existing) = stage.existing(&file.path)? {
                if existing.metadata().await.map_err(io_error)?.len() == file.size
                    && verify_open_hash(&mut existing, hash).await?
                {
                    offsets.push(None);
                    have += file.size;
                    continue;
                }
            }
        }
        stage.unlink(&file.path)?;
        let part = format!("{}.part", file.path);
        let offset = resume_in(&stage, &part, file.size, file.checksum()).await?;
        if offset == 0 {
            stage.unlink(&part)?;
        }
        offsets.push(Some(offset));
        have += offset;
    }
    let mut reservation = Reservation::new(&progress.state.reserved_download_bytes);
    reservation.add(total - have, || hardware::disk_free(&stage.path))?;
    progress.value.total_bytes = Some(total);
    progress.value.downloaded_bytes = have;
    progress.base = have;
    progress.started = Instant::now();
    progress.publish(DownloadPhase::Downloading, "Downloading model files", true);
    let mut downloaded = 0;
    let mut verified = Vec::with_capacity(files.len());
    for (file, offset) in files.iter().zip(offsets) {
        let sha256 = if let Some(offset) = offset {
            let part = format!("{}.part", file.path);
            let url = format!(
                "https://huggingface.co/{repo}/resolve/{revision}/{}",
                file.path
            );
            let sha256 = download_file(
                &client,
                &url,
                &stage,
                file,
                (offset, downloaded),
                &mut reservation,
                progress,
            )
            .await?;
            stage.rename(&part, &stage, &file.path)?;
            sha256
        } else {
            file.checksum()
                .ok_or("The staged model has no expected checksum.")?
                .to_owned()
        };
        verified.push(VerifiedFile {
            path: file.path.clone(),
            size: file.size,
            sha256,
        });
        downloaded += file.size;
    }
    progress.publish(DownloadPhase::Verifying, "Verifying model files", true);
    let lease = progress.state.mlx.exclusive.lock().await;
    publish_model(&cache, &repo_stage, &stage, key, &verified, write_staged_manifest).await?;
    let _ = safe_remove::remove(
        &cache.path,
        &[".downloads".into(), key.into(), revision.into()],
    );
    let _ = downloads.remove_empty(key);
    Ok(MlxInstall { _lease: lease, destination, replaced: true })
}

async fn download_file(
    client: &reqwest::Client,
    url: &str,
    stage: &StagingDir,
    file: &RepoFile,
    (mut offset, previous): (u64, u64),
    reservation: &mut Reservation<'_>,
    progress: &mut Progress<'_>,
) -> Result<String> {
    let name = &format!("{}.part", file.path);
    if offset > 0 && offset == file.size {
        let mut input = stage.file(name, false, false).map_err(io_error)?;
        if let Some(hash) = file.checksum() {
            if input.metadata().await.map_err(io_error)?.len() == file.size
                && verify_open_hash(&mut input, hash).await?
            {
                return Ok(hash.to_owned());
            }
        }
        return Err("The complete staging file changed before installation.".into());
    }
    loop {
        let mut request = client.get(url);
        if offset > 0 {
            request = request.header(header::RANGE, format!("bytes={offset}-"));
        }
        let mut response = hosts::send(request).await?;
        let expected = format!(
            "bytes {offset}-{}/{}",
            file.size.saturating_sub(1),
            file.size
        );
        if response.status() == StatusCode::PARTIAL_CONTENT {
            if offset == 0
                || response
                    .headers()
                    .get(header::CONTENT_RANGE)
                    .and_then(|h| h.to_str().ok())
                    != Some(expected.as_str())
            {
                return Err("The model download returned an invalid byte range.".into());
            }
        } else if offset > 0 {
            stage.unlink(name)?;
            reservation.add(offset, || hardware::disk_free(&stage.path))?;
            offset = 0;
        }
        let resumed = offset > 0;
        let mut output = stage.file(name, true, resumed).map_err(io_error)?;
        if output.metadata().await.map_err(io_error)?.len() != offset {
            return Err("The model staging file changed before download.".into());
        }
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "The Hugging Face transfer was interrupted.")?
        {
            offset = offset.saturating_add(chunk.len() as u64);
            if offset > file.size {
                return Err("The model file exceeded its declared size.".into());
            }
            output.write_all(&chunk).await.map_err(io_error)?;
            output.flush().await.map_err(io_error)?;
            reservation.written(chunk.len() as u64);
            progress.value.downloaded_bytes = previous + offset;
            progress.publish(DownloadPhase::Downloading, "Downloading model files", false);
        }
        output.sync_all().await.map_err(io_error)?;
        if offset != file.size {
            return Err("The model file ended before all bytes were received.".into());
        }
        let hash = open_hash(&mut output).await?;
        if file
            .checksum()
            .is_some_and(|expected| !hash.eq_ignore_ascii_case(expected))
        {
            stage.unlink(name)?;
            if !resumed {
                return Err("A downloaded model file failed its SHA-256 checksum.".into());
            }
            reservation.add(file.size, || hardware::disk_free(&stage.path))?;
            offset = 0;
            continue;
        }
        return Ok(hash);
    }
}
