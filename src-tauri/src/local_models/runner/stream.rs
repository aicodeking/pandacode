use super::*;

pub(super) const RATE_INTERVAL: Duration = Duration::from_millis(250);

pub(in crate::local_models) const NO_PROGRESS: Duration = Duration::from_secs(90);

pub(in crate::local_models) const TURN_LIMIT: Duration = Duration::from_secs(15 * 60);

const FIRST_BYTE_TIMEOUT: &str = "The model endpoint did not start responding in time.";

fn first_byte_budget(prompt_chars: usize) -> Duration {
    Duration::from_secs(180 + (prompt_chars / 200).min(TURN_LIMIT.as_secs() as usize) as u64)
        .min(TURN_LIMIT)
}

pub(super) const NO_PROGRESS_MESSAGE: &str = "The model endpoint stopped generating tokens.";

pub(super) const TURN_TIMEOUT_MESSAGE: &str = "The local inference turn exceeded its 15-minute limit.";

pub(in crate::local_models) struct StreamDeadline {
    first_byte: DeadlineInstant,
    no_progress: Option<DeadlineInstant>,
    pub(super) turn: DeadlineInstant,
}

impl StreamDeadline {
    pub fn new(turn: DeadlineInstant, prompt_chars: usize) -> Self {
        Self {
            first_byte: DeadlineInstant::now() + first_byte_budget(prompt_chars),
            no_progress: None,
            turn,
        }
    }

    pub fn progress(&mut self) {
        self.no_progress = Some(DeadlineInstant::now() + NO_PROGRESS);
    }

    pub fn check(&self) -> Result<()> {
        let now = DeadlineInstant::now();
        if now >= self.turn {
            Err(TURN_TIMEOUT_MESSAGE.into())
        } else if now >= self.no_progress.unwrap_or(self.first_byte) {
            Err(self.timeout_message().into())
        } else {
            Ok(())
        }
    }

    fn timeout_message(&self) -> &'static str {
        if self.no_progress.is_some() { NO_PROGRESS_MESSAGE } else { FIRST_BYTE_TIMEOUT }
    }

    pub(super) async fn wait<T>(&self, work: impl std::future::Future<Output = Result<T>>) -> Result<T> {
        self.check()?;
        let result = tokio::time::timeout_at(self.no_progress.unwrap_or(self.first_byte).min(self.turn), work).await;
        self.check()?;
        result.map_err(|_| self.timeout_message().to_owned())?
    }
}

impl Turn<'_> {
    pub(super) async fn stream(
        &self,
        wire: Wire,
        response: reqwest::Response,
        connection: &hosts::Connection,
        residency_host: Option<&HostRevision>,
        meter: &mut Meter<'_>,
        deadline: &mut StreamDeadline,
    ) -> Result<Output> {
        let mut lines = ResponseLines::new(response);
        if deadline.wait(lines.read_chunk()).await? {
            deadline.progress();
        }
        let mut parser = Parser::new(wire);
        let mut output = Output::default();
        let mut content = Redactor::new(connection.key.as_deref());
        let mut thinking = Redactor::new(connection.key.as_deref());
        let mut terminal = false;
        let mut generated_bytes: usize = 0;
        while let Some(line) = deadline.wait(lines.next()).await? {
            let Some(frame) = parser.line(&line)? else {
                continue;
            };
            match frame {
                Frame::Prefill(tokens) => {
                    let _admission = self.admission.map(HostRequest::admit).transpose()?;
                    meter.prefill(tokens, deadline);
                }
                Frame::Done => {
                    terminal = true;
                    break;
                }
                Frame::Data(data) => {
                    let _admission = self.admission.map(HostRequest::admit).transpose()?;
                    let delta = output.frame(wire, &data, connection)?;
                    let bytes = delta.text.len() + delta.reasoning.len() + delta.tool_bytes;
                    generated_bytes += bytes;
                    if generated_bytes > MAX_TEXT {
                        return Err("The local model exceeded the response length limit.".into());
                    }
                    if bytes > 0 {
                        deadline.progress();
                        let first = meter.telemetry.ttft_ms.is_none();
                        meter.observe(bytes, Instant::now());
                        if let Some(host) = residency_host.filter(|_| first) {
                            refresh_residency(self.state.clone(), host.clone());
                        }
                    }
                    let text = content.feed(&delta.text, false);
                    let thought = thinking.feed(&delta.reasoning, false);
                    output.thinking.push_str(&thought);
                    self.send_delta(&mut output.text, &text, &thought)?;
                    meter.usage(wire, &data);
                    if delta.finished {
                        terminal = true;
                        if wire == Wire::Ollama {
                            break;
                        }
                    }
                }
            }
        }
        if !terminal {
            return Err(
                "The model endpoint closed the stream before the response finished.".into(),
            );
        }
        let _admission = self.admission.map(HostRequest::admit).transpose()?;
        let text = content.feed("", true);
        let thought = thinking.feed("", true);
        output.thinking.push_str(&thought);
        self.send_delta(&mut output.text, &text, &thought)?;
        if !output.length_limited {
            for call in output.calls.values_mut() {
                call.finalize(connection, |name, args| self.requires_tool_approval(name, args))?;
            }
        }
        meter.finish_round();
        Ok(output)
    }

    pub(super) fn send_delta(&self, output: &mut String, text: &str, thinking: &str) -> Result<()> {
        if output.len() + text.len() > MAX_TEXT {
            return Err("The local model exceeded the response length limit.".into());
        }
        if !text.is_empty() {
            output.push_str(text);
            self.emit("text", text, None);
        }
        if !thinking.is_empty() {
            self.emit("thinking", thinking, None);
        }
        Ok(())
    }
}

#[tokio::test(start_paused = true)]
async fn first_byte_budget_grows_with_prompt_and_streaming_uses_idle_limit() {
    let turn = DeadlineInstant::now() + TURN_LIMIT;
    assert_eq!(first_byte_budget(usize::MAX), TURN_LIMIT);
    let short = StreamDeadline::new(turn, 0);
    let mut large = StreamDeadline::new(turn, 40_000);
    tokio::time::advance(first_byte_budget(0)).await;
    let pending = || std::future::pending::<Result<()>>();
    assert_eq!(short.wait(pending()).await.unwrap_err(), FIRST_BYTE_TIMEOUT);
    assert!(large.check().is_ok());
    large.progress();
    assert_eq!(large.wait(pending()).await.unwrap_err(), NO_PROGRESS_MESSAGE);
    let cut_short = StreamDeadline::new(DeadlineInstant::now() + Duration::from_secs(1), usize::MAX);
    assert_eq!(cut_short.wait(pending()).await.unwrap_err(), TURN_TIMEOUT_MESSAGE);
}
