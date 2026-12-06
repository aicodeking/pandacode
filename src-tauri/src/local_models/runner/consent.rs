use super::*;

impl Turn<'_> {
    pub(super) async fn approve_history_endpoint(
        &self,
        revision: &HostRevision,
        history: &[Value],
        key: Option<&str>,
        approvals: &mut mpsc::Receiver<(String, bool)>,
    ) -> Result<Option<String>> {
        let host = &revision.host;
        let url = hosts::normalized_endpoint(&host.url)?;
        let endpoint = crate::local_models::endpoint_fingerprint(&url);
        let previous = self.state.history_endpoint(&self.config.session_id, &host.id)?;
        if previous.as_deref() == Some(endpoint.as_str()) {
            return Ok(None);
        }
        let retargeted = previous.is_some() || host.endpoint_url_updated_at_ms.is_some_and(|updated| {
            history.iter().any(|row| row["createdAt"].as_i64().is_none_or(|created| created <= updated))
        });
        if !history.is_empty() && retargeted {
            let name = hosts::redact_error(&host.name, key);
            let url = hosts::redact_error(&url, key);
            let prompt = format!("Host '{name}' endpoint changed to {url}. Allow sending this thread's conversation history to the new server?");
            if !self.can_ask() || !self.request_approval(
                &prompt,
                json!({"toolName":"Local model history transfer","action":prompt}),
                approvals,
                Duration::from_secs(300),
            ).await {
                return Err("Explicit approval is required to send conversation history to the changed model endpoint.".into());
            }
        }
        revision.verify(self.state)?;
        Ok(Some(endpoint))
    }

    pub(super) async fn mlx_round_lease(&self) -> tokio::sync::MutexGuard<'_, ()> {
        if let Ok(lease) = self.state.mlx.exclusive.try_lock() {
            return lease;
        }
        self.emit("status", "Waiting for MLX…", None);
        self.state.mlx.exclusive.lock().await
    }

    pub(super) async fn verify_mlx_snapshot(
        &self,
        model: &str,
        repo: &str,
        path: &Path,
        approvals: &mut mpsc::Receiver<(String, bool)>,
    ) -> Result<installer::MlxIdentity> {
        let identity = installer::verify_mlx_installation(&self.state.dir, repo, path).await?;
        if identity.manifest.is_some() {
            return Ok(identity);
        }
        let prompt = format!("MLX model '{model}' is an unverified Hugging Face cache snapshot without local SHA-256 verification. Load anyway?");
        if !self.can_ask()
            || !self
                .request_approval(
                    &prompt,
                    json!({"toolName":"mlx_load","action":prompt}),
                    approvals,
                    Duration::from_secs(300),
                )
                .await
        {
            return Err(format!(
                "Explicit approval is required to load unverified MLX model '{model}'."
            ));
        }
        Ok(identity)
    }

    pub(super) async fn ollama_preflight(
        &self,
        revision: &HostRevision,
        model: &str,
        connection: &hosts::Connection,
        approvals: &mut mpsc::Receiver<(String, bool)>,
    ) -> Result<()> {
        revision.verify(self.state)?;
        let show = self.admitted(hosts::ollama_show(connection, model)).await.ok();
        let found = self.state.discovered_model(&revision.host, model);
        self.ollama_consent(
            revision,
            model,
            &ollama_dispatch_locality(model, show.as_ref(), found.as_ref()),
            connection,
            approvals,
        ).await?;
        if let Some(show) = show {
            let epoch = self.state.probe_epoch(&revision.host)
                .filter(|epoch| epoch.0 == revision.epoch).ok_or(HOST_CHANGED)?;
            self.remember_discovery(&revision.host, epoch, model,
                move |current| hosts::apply_ollama_show(current, &show)).await?;
        }
        Ok(())
    }

    pub(super) async fn remember_discovery(
        &self, host: &hosts::Host, epoch: (u64, u64), model: &str,
        observe: impl FnOnce(&mut hosts::Discovered) + Send + 'static,
    ) -> Result<hosts::Discovered> {
        let (state, host, model) = (self.state.clone(), host.clone(), model.to_owned());
        crate::blocking(move || state.merge_discovered(&host, epoch, &model, observe)).await
    }

    pub(super) async fn ollama_serving_context(
        &self,
        revision: &HostRevision,
        connection: &hosts::Connection,
        model_id: &str,
        scope: EndpointScope,
        show: Option<&Value>,
        explicit_cloud: bool,
    ) -> Option<u64> {
        let reported = show.and_then(hosts::ollama_num_ctx);
        if scope == EndpointScope::Loopback || explicit_cloud {
            return reported;
        }
        let epoch = self.state
            .probe_epoch(&revision.host)
            .filter(|epoch| epoch.0 == revision.epoch)?;
        let loaded = self.admitted(async {
            Ok(hosts::refresh_ollama_ps(self.state, &revision.host, epoch, connection).await)
        }).await.ok().flatten();
        if scope != EndpointScope::Lan {
            return reported;
        }
        show.and_then(hosts::ollama_reported_context)
            .or_else(|| {
                loaded?
                    .into_iter()
                    .find(|model| model.model_id == model_id)?
                    .context_window
            })
            .or(reported)
    }

    pub(super) async fn ollama_consent(
        &self,
        revision: &HostRevision,
        model: &str,
        locality: &hosts::OllamaLocality,
        connection: &hosts::Connection,
        approvals: &mut mpsc::Receiver<(String, bool)>,
    ) -> Result<()> {
        let local = matches!(locality, hosts::OllamaLocality::Local);
        if !self.can_ask() {
            require_unattended_ollama(&revision.host, locality)?;
            return revision.verify(self.state);
        }
        let (prompt, action, refusal) = match locality {
            hosts::OllamaLocality::Local => {
                if self.state.ollama_inference_consented(&revision.host.id, revision.epoch) {
                    return revision.verify(self.state);
                }
                let refusal = "Ollama cannot enforce local-only dispatch server-side without prior user consent";
                let host = connection.redact(&revision.host.name);
                let prompt = format!(
                    "Ollama verified this model as local on {host} now, but cannot enforce local-only dispatch server-side. Mutable model tags could be routed externally. Allow dispatch on this host until its settings change?"
                );
                (prompt.clone(), prompt, refusal)
            },
            hosts::OllamaLocality::Cloud(host) => {
                let remote = host.as_deref().unwrap_or("remote endpoint");
                (
                    format!("Model forwards prompts to Ollama Cloud ({remote}). Allow sending this conversation?"),
                    remote.to_owned(),
                    "Sending this conversation to Ollama Cloud",
                )
            }
            hosts::OllamaLocality::Unknown => {
                let model = connection.redact(model);
                let prompt = format!("Could not verify whether Ollama model '{model}' runs locally or forwards to Ollama Cloud. Send conversation anyway?");
                (
                    prompt.clone(),
                    prompt,
                    "Sending this conversation to an unverified Ollama model",
                )
            }
        };
        let approved = self
            .request_approval(
                &prompt,
                json!({"toolName":if local {"Ollama dispatch"} else {"Ollama Cloud"},"action":action}),
                approvals,
                Duration::from_secs(300),
            )
            .await;
        revision.verify(self.state)?;
        if !approved {
            return Err(if local {
                "Ollama dispatch consent was declined or timed out.".into()
            } else {
                format!("{refusal} was declined or timed out.")
            });
        }
        if local {
            self.admitted(async { self.state.grant_ollama_inference_consent(revision) }).await?;
        }
        Ok(())
    }

    pub(super) fn can_ask(&self) -> bool {
        !providers::is_worker_run(&self.config.session_id) && !crate::headless::active()
    }

    pub(super) async fn request_approval(
        &self,
        text: &str,
        mut payload: Value,
        approvals: &mut mpsc::Receiver<(String, bool)>,
        timeout: Duration,
    ) -> bool {
        let id = uuid::Uuid::new_v4().to_string();
        crate::local_models::unicode::escape_preview_payload(&mut payload);
        let text = crate::local_models::unicode::escape_hidden_unicode(text);
        let mut event = self.event("approval", &text, Some(payload));
        event.request_id = Some(id.clone());
        (self.sink)(event);
        let mut pending = PendingApproval {
            turn: self,
            id: Some(id.clone()),
        };
        let result = tokio::time::timeout(timeout, async {
            while let Some((answer, allow)) = approvals.recv().await {
                if id == answer {
                    return Some(allow);
                }
            }
            None
        })
        .await
        .ok()
        .flatten();
        if result.is_some() {
            pending.id = None;
        }
        result.unwrap_or(false)
    }
}

pub(in crate::local_models) fn ollama_dispatch_locality(
    model: &str,
    show: Option<&Value>,
    known: Option<&hosts::Discovered>,
) -> hosts::OllamaLocality {
    let locality = show.map_or(hosts::OllamaLocality::Unknown, hosts::ollama_locality);
    if let hosts::OllamaLocality::Cloud(_) = locality {
        return locality;
    }
    if hosts::is_explicit_ollama_cloud_model(model) {
        return hosts::OllamaLocality::Cloud(known.and_then(|found| found.remote_host.clone()));
    }
    if locality == hosts::OllamaLocality::Local && known.is_some_and(|found| found.remote) {
        hosts::OllamaLocality::Unknown
    } else {
        locality
    }
}

pub(in crate::local_models) fn require_unattended_ollama(host: &hosts::Host, locality: &hosts::OllamaLocality) -> Result<()> {
    match locality {
        hosts::OllamaLocality::Cloud(_) => Err("Sending this conversation to Ollama Cloud requires user approval on the desktop.".into()),
        hosts::OllamaLocality::Unknown => Err("Sending this conversation to an unverified Ollama model requires user approval on the desktop.".into()),
        hosts::OllamaLocality::Local if host.allow_unattended_ollama => Ok(()),
        hosts::OllamaLocality::Local => Err("Ollama cannot enforce local-only dispatch server-side without prior user consent. Enable unattended Ollama for this host in Local Models settings.".into()),
    }
}

pub(super) struct PendingApproval<'a> {
    pub(super) turn: &'a Turn<'a>,
    pub(super) id: Option<String>,
}

impl Drop for PendingApproval<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            let mut event = self.turn.event("approval_cancelled", "", None);
            event.request_id = Some(id);
            (self.turn.sink)(event);
        }
    }
}
