use super::*;

/// Hold only a possible suffix of the credential across frames. An endpoint can
/// echo headers in generated text, including when a key is split across frames.
pub(in crate::local_models) struct Redactor<'a> {
    pub(super) secret: Option<&'a str>,
    pub(super) pending: String,
}

impl<'a> Redactor<'a> {
    pub fn new(secret: Option<&'a str>) -> Self {
        Self {
            secret: secret.filter(|key| !key.is_empty()),
            pending: String::new(),
        }
    }

    pub fn feed(&mut self, fragment: &str, flush: bool) -> String {
        let Some(secret) = self.secret else {
            return fragment.into();
        };
        self.pending.push_str(fragment);
        let mut result = String::new();
        while let Some(at) = self.pending.find(secret) {
            result.push_str(&self.pending[..at]);
            result.push_str("[redacted]");
            self.pending.drain(..at + secret.len());
        }
        let carry = if flush {
            0
        } else {
            (1..=self.pending.len().min(secret.len() - 1))
                .rev()
                .find(|&len| {
                    self.pending.is_char_boundary(self.pending.len() - len)
                        && secret
                            .as_bytes()
                            .starts_with(&self.pending.as_bytes()[self.pending.len() - len..])
                })
                .unwrap_or(0)
        };
        let split = self.pending.len() - carry;
        result.push_str(&self.pending[..split]);
        self.pending.drain(..split);
        result
    }
}

pub(in crate::local_models) struct Meter<'a> {
    pub(super) state: &'a LocalModelsState,
    pub telemetry: LocalInferenceTelemetry,
    pub(super) started: Instant,
    pub(super) round_started: Instant,
    pub(super) prefill_started: DeadlineInstant,
    pub(super) prefill_tokens: u64,
    pub(super) first: Option<Instant>,
    pub(super) sampled: Instant,
    pub(super) stream_published: Instant,
    pub(super) stream_telemetry: Arc<StreamTelemetry>,
    pub(super) estimated_bytes: u64,
    pub(super) sampled_tokens: u64,
    pub(super) previous_tokens: u64,
    pub(super) actual: Option<u64>,
    pub(super) prompt_tokens_authoritative: bool,
}

impl<'a> Meter<'a> {
    pub fn new(
        state: &'a LocalModelsState,
        session: &str,
        model: &LocalCatalogModel,
        managed: bool,
        host_epoch: u64,
    ) -> Self {
        let now = Instant::now();
        let telemetry = LocalInferenceTelemetry {
            status: LocalMonitorStatus::Loading,
            session_id: Some(session.into()),
            model_name: Some(model.name.clone()),
            model_key: Some(model.model_key.clone()),
            runtime: Some(model.runtime),
            host_name: Some(model.host_name.clone()),
            host_scope: Some(model.host_scope),
            can_unload: managed || hosts::ollama_can_load(model),
            context_window: (model.context_window > 0).then_some(model.context_window),
            ..Default::default()
        };
        let stream_telemetry = state.start_telemetry(session, telemetry.clone(), host_epoch);
        Self {
            state,
            telemetry,
            started: now,
            round_started: now,
            prefill_started: DeadlineInstant::now(),
            prefill_tokens: 0,
            first: None,
            sampled: now,
            stream_published: now,
            stream_telemetry,
            estimated_bytes: 0,
            sampled_tokens: 0,
            previous_tokens: 0,
            actual: None,
            prompt_tokens_authoritative: false,
        }
    }

    pub(super) fn start_round(&mut self, messages: &[Value], definitions: &[Value]) {
        self.previous_tokens = self.telemetry.generated_tokens;
        self.round_started = Instant::now();
        self.prefill_started = DeadlineInstant::now();
        self.prefill_tokens = 0;
        self.first = None;
        self.sampled = self.round_started;
        self.stream_published = self.round_started;
        self.stream_telemetry.last_token_at_ms.store(0, Ordering::Release);
        self.stream_telemetry.first_token_delay_ms_plus_one.store(0, Ordering::Release);
        self.sampled_tokens = 0;
        self.estimated_bytes = 0;
        self.actual = None;
        self.prompt_tokens_authoritative = false;
        self.telemetry.status = LocalMonitorStatus::Prefilling;
        self.telemetry.tokens_per_sec = 0.0;
        self.telemetry.last_token_at_ms = None;
        self.telemetry.tokens_per_sec_estimated = false;
        self.telemetry.prompt_tokens_per_sec = None;
        self.telemetry.ttft_ms = None;
        self.telemetry.prompt_tokens = (messages.iter().map(|message| message.to_string().len()).sum::<usize>()
            + if definitions.is_empty() { 0 } else { json!(definitions).to_string().len() })
            .div_ceil(4) as u64;
        self.telemetry.context_used_tokens = self.telemetry.prompt_tokens;
        self.telemetry.context_tokens_estimated = true;
        self.publish(true);
    }

    pub(super) fn prefill(&mut self, tokens: u64, deadline: &mut StreamDeadline) {
        if self.telemetry.runtime != Some(LocalRuntime::Mlx)
            || self.first.is_some()
            || tokens <= self.prefill_tokens
        {
            return;
        }
        deadline.progress();
        self.prefill_tokens = tokens;
        self.telemetry.status = LocalMonitorStatus::Prefilling;
        self.telemetry.prompt_tokens = self.telemetry.prompt_tokens.max(tokens);
        self.telemetry.context_used_tokens = self.telemetry.context_used_tokens.max(tokens);
        let elapsed = self.prefill_started.elapsed();
        self.telemetry.prompt_tokens_per_sec =
            (!elapsed.is_zero()).then(|| tokens as f64 / elapsed.as_secs_f64());
        self.publish_stream_sample(self.round_started + elapsed);
    }

    pub fn observe(&mut self, bytes: usize, now: Instant) {
        self.estimated_bytes += bytes as u64;
        let last_token = crate::local_models::now_ms();
        self.telemetry.last_token_at_ms = Some(last_token);
        self.telemetry.tokens_per_sec_estimated = true;
        let first = self.first.is_none();
        if first {
            self.first = Some(now);
            self.sampled = now;
            let delay = now.duration_since(self.round_started).as_millis() as u64;
            self.stream_telemetry.first_token_delay_ms_plus_one.store(delay.saturating_add(1), Ordering::Release);
            self.telemetry.ttft_ms = Some(delay);
            self.telemetry.status = LocalMonitorStatus::Generating;
        }
        let tokens = self.estimated_bytes.div_ceil(4);
        self.telemetry.generated_tokens = self.previous_tokens.saturating_add(tokens);
        self.stream_telemetry.generated_tokens.store(self.telemetry.generated_tokens, Ordering::Relaxed);
        self.stream_telemetry.last_token_at_ms.store(last_token, Ordering::Release);
        self.telemetry.context_used_tokens = self.telemetry.prompt_tokens.saturating_add(self.actual.unwrap_or(tokens));
        let duration = now.duration_since(self.sampled);
        let sample_due = duration >= RATE_INTERVAL;
        if sample_due {
            self.rate(tokens.saturating_sub(self.sampled_tokens) as f64 / duration.as_secs_f64());
            self.sampled_tokens = tokens;
            self.sampled = now;
        }
        self.publish_stream_sample(now);
    }

    pub(super) fn publish_stream_sample(&mut self, now: Instant) {
        if now.saturating_duration_since(self.stream_published) < RATE_INTERVAL {
            return;
        }
        self.stream_published = now;
        let prefs = self.state.monitor.preferences();
        if prefs.enabled || prefs.pinned {
            self.publish(false);
        }
    }

    pub(super) fn rate(&mut self, rate: f64) {
        if !rate.is_finite() || rate < 0.0 {
            return;
        }
        self.telemetry.tokens_per_sec = rate;
        self.telemetry.peak_tokens_per_sec = self.telemetry.peak_tokens_per_sec.max(rate);
        let history = &mut self.telemetry.tps_history;
        if history.len() == 32 {
            history.remove(0);
        }
        history.push(rate);
    }

    pub(super) fn usage(&mut self, wire: Wire, data: &Value) {
        let (prompt, generated) = match wire {
            Wire::Ollama => (
                data["prompt_eval_count"].as_u64(),
                data["eval_count"].as_u64(),
            ),
            Wire::Openai => (
                data["usage"]["prompt_tokens"].as_u64(),
                data["usage"]["completion_tokens"].as_u64(),
            ),
        };
        if let Some(count) = prompt.filter(|&n| n <= 1_000_000_000) {
            self.telemetry.prompt_tokens = count;
            self.prompt_tokens_authoritative = true;
        }
        let generated = generated.filter(|&n| n <= 1_000_000_000);
        if let Some(count) = generated {
            self.actual = Some(count);
        }
        self.telemetry.context_tokens_estimated = !self.prompt_tokens_authoritative || self.actual.is_none();
        self.telemetry.context_used_tokens = self.telemetry.prompt_tokens
            .saturating_add(self.actual.unwrap_or_else(|| self.estimated_bytes.div_ceil(4)));
        if let Some(rate) = token_rate(prompt, data["prompt_eval_duration"].as_u64()) {
            self.telemetry.prompt_tokens_per_sec = Some(rate);
        }
        let exact = token_rate(generated, data["eval_duration"].as_u64());
        let rate = exact.or_else(|| {
            let elapsed = self.first?.elapsed().as_secs_f64();
            (elapsed > 0.0).then_some(generated? as f64 / elapsed)
        });
        if let Some(rate) = rate {
            self.rate(rate);
            self.telemetry.tokens_per_sec_estimated = exact.is_none();
        }
    }

    pub(super) fn finish_round(&mut self) {
        let tokens = self
            .actual
            .unwrap_or_else(|| self.estimated_bytes.div_ceil(4));
        self.telemetry.generated_tokens = self.previous_tokens.saturating_add(tokens);
        self.stream_telemetry.generated_tokens.store(self.telemetry.generated_tokens, Ordering::Relaxed);
        self.telemetry.context_used_tokens = self.telemetry.prompt_tokens.saturating_add(tokens);
        self.publish(true);
    }

    pub(super) fn publish(&mut self, wake: bool) {
        self.telemetry.elapsed_ms = self.started.elapsed().as_millis() as u64;
        self.telemetry.updated_at_ms = crate::storage::now();
        if let Some(session) = self.telemetry.session_id.as_deref() {
            self.state
                .publish_telemetry(session, self.telemetry.clone());
        }
        if wake {
            self.state.monitor.wake.notify_one();
        }
    }
}

pub(in crate::local_models) fn token_rate(tokens: Option<u64>, nanos: Option<u64>) -> Option<f64> {
    let duration = nanos.filter(|&n| n > 0)?;
    Some(tokens? as f64 * 1e9 / duration as f64)
}
