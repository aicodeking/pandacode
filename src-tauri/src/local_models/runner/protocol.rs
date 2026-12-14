use super::*;

pub(super) const CHAT_ONLY: &str = "Model does not support tool calling — running in chat-only mode";

pub(super) async fn rejected_tools(mut response: reqwest::Response) -> Result<bool> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Could not read the model endpoint error response.")?
    {
        if body.len() + chunk.len() > 16 * 1024 {
            return Ok(false);
        }
        body.extend_from_slice(&chunk);
    }
    let body = String::from_utf8_lossy(&body).to_ascii_lowercase();
    Ok(["tools", "tool_choice", "tool calling", "function calling", "function-calling"]
        .iter().any(|field| body.contains(field))
        && ["does not support", "do not support", "not supported", "unsupported",
            "not implemented", "not allowed", "extra inputs are not permitted"]
            .iter().any(|reason| body.contains(reason)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::local_models) enum Wire {
    Ollama,
    Openai,
}

pub(in crate::local_models) enum Frame {
    Prefill(u64),
    Done,
    Data(Value),
}

pub(in crate::local_models) struct Parser {
    pub(super) wire: Wire,
    pub(super) data: String,
}

impl Parser {
    pub fn new(wire: Wire) -> Self {
        Self {
            wire,
            data: String::new(),
        }
    }

    pub fn line(&mut self, line: &str) -> Result<Option<Frame>> {
        let line = line.trim_end_matches('\r');
        let payload = if self.wire == Wire::Ollama {
            if line.trim().is_empty() {
                return Ok(None);
            }
            line
        } else {
            if let Some(comment) = line.strip_prefix(':') {
                return Ok(mlx_prefill_tokens(comment.trim()).map(Frame::Prefill));
            }
            if let Some(data) = line.strip_prefix("data:") {
                if self.data.len() + data.len() > MAX_TEXT {
                    return Err("The model endpoint sent an oversized SSE event.".into());
                }
                if !self.data.is_empty() {
                    self.data.push('\n');
                }
                self.data.push_str(data.strip_prefix(' ').unwrap_or(data));
                return Ok(None);
            }
            if !line.is_empty() || self.data.is_empty() {
                return Ok(None);
            }
            self.data.as_str()
        };
        let frame = if payload.trim() == "[DONE]" {
            Frame::Done
        } else {
            Frame::Data(
                serde_json::from_str(payload)
                    .map_err(|_| "The model endpoint sent invalid stream JSON.")?,
            )
        };
        self.data.clear();
        Ok(Some(frame))
    }
}

pub(super) fn mlx_prefill_tokens(comment: &str) -> Option<u64> {
    if comment.len() > 256 {
        return None;
    }
    let (processed, total) = if comment.starts_with('{') {
        let value: Value = serde_json::from_str(comment).ok()?;
        let progress = if value["type"] == "prompt_progress" {
            &value
        } else {
            &value["prompt_progress"]
        };
        (progress["processed"].as_u64()?, progress["total"].as_u64()?)
    } else {
        // MLX LM's stream callback emits ": keepalive <processed>/<total>".
        let progress = ["keepalive ", "prompt_progress ", "prompt progress:"]
            .iter().find_map(|&prefix| comment.strip_prefix(prefix))?;
        let (processed, total) = progress.split_once('/')?;
        (processed.trim().parse::<u64>().ok()?, total.trim().parse::<u64>().ok()?)
    };
    (processed > 0 && processed <= total && total <= 1_000_000_000).then_some(processed)
}

#[derive(Default)]
pub(in crate::local_models) struct Output {
    pub(super) text: String,
    pub(super) thinking: String,
    pub calls: BTreeMap<usize, Call>,
    pub(super) wants_tools: bool,
    pub length_limited: bool,
}

impl Output {
    pub(super) fn continuation(self, wire: Wire, calls: Vec<Value>) -> Value {
        let mut message = json!({"role":"assistant","content":self.text,"tool_calls":calls});
        if wire == Wire::Ollama && !self.thinking.is_empty() {
            message["thinking"] = json!(self.thinking);
        }
        message
    }
}

#[derive(Default)]
pub(in crate::local_models) struct Call {
    pub(super) id: String,
    pub name: String,
    pub arguments: String,
    pub(super) rejection: Option<String>,
}

impl Call {
    pub(super) fn finalize(
        &mut self,
        connection: &hosts::Connection,
        requires_approval: impl FnOnce(&str, &Value) -> bool,
    ) -> Result<()> {
        if self.name.is_empty() || self.name.len() > 128 {
            return Err("The model returned an invalid tool name.".into());
        }
        if self.id.is_empty() {
            self.id = format!("call_{}", uuid::Uuid::new_v4().simple());
        }
        if self.arguments.is_empty() {
            self.arguments = "{}".into();
        }
        let parsed = serde_json::from_str::<Value>(&self.arguments);
        let approval_check = if requires_approval(&self.name, parsed.as_ref().unwrap_or(&Value::Null)) {
            match &parsed {
                Ok(args) => check_approval_arguments(&self.name, args, connection),
                Err(_) => connection.check_executable_preview(&self.arguments),
            }
        } else {
            Ok(())
        };
        self.id = connection.redact(&self.id);
        self.name = connection.redact(&self.name);
        if let Err(error) = approval_check {
            self.rejection = Some(error);
            self.arguments = "{}".into();
        } else if let Some(key) = &connection.key {
            if let Ok(mut args) = parsed {
                hosts::redact_json(&mut args, key);
                self.arguments = args.to_string();
            } else {
                self.arguments = connection.redact(&self.arguments);
            }
        }
        Ok(())
    }

    pub(super) fn message(&self, wire: Wire) -> Value {
        match wire {
            Wire::Ollama => json!({"type":"function","function":{"name":self.name,
                "arguments":serde_json::from_str::<Value>(&self.arguments).unwrap_or_else(|_| json!({}))}}),
            Wire::Openai => {
                json!({"id":self.id,"type":"function","function":{"name":self.name,"arguments":self.arguments}})
            }
        }
    }
}

#[derive(Default)]
pub(in crate::local_models) struct Delta {
    pub text: String,
    pub(super) reasoning: String,
    pub(super) tool_bytes: usize,
    pub finished: bool,
}

impl Output {
    pub(super) fn frame(&mut self, wire: Wire, data: &Value, connection: &hosts::Connection) -> Result<Delta> {
        if !data["error"].is_null() {
            let error = data["error"]
                .as_str()
                .or_else(|| data["error"]["message"].as_str())
                .unwrap_or("The model endpoint reported an error.");
            return Err(limit(&connection.redact(error), 500));
        }
        self.parse_frame(wire, data)
    }

    pub fn parse_frame(&mut self, wire: Wire, data: &Value) -> Result<Delta> {
        let (message, finished) = match wire {
            Wire::Ollama => {
                self.length_limited |= data["done_reason"] == "length";
                (&data["message"], data["done"] == true)
            }
            Wire::Openai => {
                let choice = &data["choices"][0];
                self.wants_tools |= choice["finish_reason"] == "tool_calls";
                self.length_limited |= choice["finish_reason"] == "length";
                (&choice["delta"], choice["finish_reason"].is_string())
            }
        };
        let mut delta = Delta {
            text: message["content"].as_str().unwrap_or_default().into(),
            reasoning: message["thinking"]
                .as_str()
                .or_else(|| message["reasoning"].as_str())
                .or_else(|| message["reasoning_content"].as_str())
                .unwrap_or_default()
                .into(),
            finished,
            tool_bytes: 0,
        };
        if let Some(calls) = message["tool_calls"]
            .as_array()
            .filter(|_| !self.length_limited)
        {
            if calls.len() > MAX_CALLS {
                return Err("The model sent too many tool calls in one round.".into());
            }
            for (position, item) in calls.iter().enumerate() {
                let function = &item["function"];
                let index = item["index"]
                    .as_u64()
                    .or_else(|| function["index"].as_u64());
                let index = index
                    .and_then(|id| usize::try_from(id).ok())
                    .unwrap_or_else(|| {
                        if wire == Wire::Ollama {
                            self.calls.len()
                        } else {
                            position
                        }
                    });
                if index >= MAX_CALLS {
                    return Err("The model sent an invalid tool-call index.".into());
                }
                let call = self.calls.entry(index).or_default();
                let id = item["id"].as_str().unwrap_or_default();
                let name = function["name"].as_str().unwrap_or_default();
                let args = &function["arguments"];
                let serialized = args
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| args.is_object().then(|| args.to_string()));
                if call.id.len() + id.len() > 256
                    || call.name.len() + name.len() > 128
                    || serialized
                        .as_ref()
                        .is_some_and(|args| call.arguments.len() + args.len() > MAX_ARGUMENTS)
                {
                    return Err("The model sent an oversized tool call.".into());
                }
                if !id.is_empty() {
                    call.id.push_str(id);
                    delta.tool_bytes += id.len();
                }
                if !name.is_empty() {
                    call.name.push_str(name);
                }
                if let Some(args) = serialized {
                    delta.tool_bytes += args.len();
                    call.arguments.push_str(&args);
                }
                delta.tool_bytes += name.len();
            }
        }
        Ok(delta)
    }
}
