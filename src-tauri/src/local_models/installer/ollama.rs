use super::*;

pub(in crate::local_models) async fn ensure_ollama_ready(conn: &hosts::Connection) -> Result<()> {
    hosts::send(
        conn.request(Method::GET, "/api/version")
            .timeout(Duration::from_millis(1500)),
    )
    .await
    .map(|_| ())
    .map_err(|_| OLLAMA_SETUP.into())
}

pub(super) async fn pull_ollama(
    state: &LocalModelsState,
    revision: &HostRevision,
    model: &LocalCatalogModel,
    progress: &mut Progress<'_>,
    dispatched: &mut bool,
    outcome_unconfirmed: &mut bool,
) -> Result<()> {
    let host = &revision.host;
    let conn = hosts::Connection::new(host, revision.key(state)?).await?;
    revision.verify(state)?;
    if conn.scope == EndpointScope::Loopback {
        ensure_ollama_ready(&conn).await?;
    }
    revision.verify(state)?;
    *dispatched = true;
    *outcome_unconfirmed = true;
    let response = hosts::receive(
        conn.request(Method::POST, "/api/pull")
            .json(&json!({"model":model.runtime_model_id,"stream":true})),
    )
    .await?;
    if !response.status().is_success() {
        // A gateway or a timed-out HTTP request may have reached Ollama.
        if response.status().is_client_error() && response.status() != reqwest::StatusCode::REQUEST_TIMEOUT {
            *outcome_unconfirmed = false;
        }
        return hosts::require_success(response).map(|_| ());
    }
    let mut lines = ResponseLines::new(response);
    let mut blobs = HashMap::<String, (u64, u64)>::new();
    while let Some(line) = lines.next().await? {
        if line.trim().is_empty() {
            continue;
        }
        let frame: Value = serde_json::from_str(&line)
            .map_err(|_| "Ollama returned invalid download progress.")?;
        if let Some(error) = frame["error"].as_str() {
            *outcome_unconfirmed = false;
            return Err(limit(&conn.redact(error), 300));
        }
        let status = frame["status"].as_str().unwrap_or_default();
        if status == "success" {
            *outcome_unconfirmed = false;
            return Ok(());
        }
        if let Some(digest) = frame["digest"].as_str().filter(|s| s.len() <= 128) {
            if blobs.len() < 512 || blobs.contains_key(digest) {
                let blob = blobs.entry(digest.into()).or_default();
                blob.0 = frame["total"].as_u64().unwrap_or(blob.0);
                blob.1 = frame["completed"].as_u64().unwrap_or(blob.1).min(blob.0);
            }
            let total = blobs
                .values()
                .fold(0u64, |sum, (bytes, _)| sum.saturating_add(*bytes));
            progress.value.total_bytes = Some(total.max(model.download_bytes));
            progress.value.downloaded_bytes = blobs
                .values()
                .fold(0u64, |sum, (_, bytes)| sum.saturating_add(*bytes));
            progress.publish(
                DownloadPhase::Downloading,
                "Downloading model layers",
                false,
            );
        } else if status.contains("verifying") || status.contains("manifest") && !blobs.is_empty() {
            progress.publish(DownloadPhase::Verifying, "Verifying model layers", true);
        }
    }
    Err("Ollama closed the download before confirming the model was installed.".into())
}
