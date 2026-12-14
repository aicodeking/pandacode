use super::*;

pub(in crate::local_models) fn client_builder() -> reqwest::ClientBuilder {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    Client::builder()
        .connect_timeout(PROBE_TIMEOUT)
        .user_agent("PandaCode")
}

pub(in crate::local_models) struct Connection {
    pub(super) client: Client,
    pub(super) url: Url,
    pub(super) runtime: LocalRuntime,
    pub scope: EndpointScope,
    pub(super) warning: Option<String>,
    pub key: Option<String>,
}

impl Connection {
    pub async fn new(host: &Host, key: Option<String>) -> Result<Self> {
        Self::connect(host, key, false).await
    }

    pub(super) async fn connect(host: &Host, key: Option<String>, classify_new_host: bool) -> Result<Self> {
        let mut endpoint = host.endpoint()?;
        // Pin the addresses checked here into reqwest. Redirects and proxies could bypass this check.
        let mut builder = client_builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .read_timeout(crate::local_models::runner::TURN_LIMIT);
        if endpoint.url.domain().is_some() {
            let addresses = lookup_addrs(&endpoint).await?;
            let addresses = pin_addresses(&mut endpoint, addresses, classify_new_host)?;
            builder = builder.resolve_to_addrs(endpoint.url.domain().expect("hostname was checked"), &addresses);
        }
        require_secure_auth(endpoint.scope, &endpoint.url, key.is_some())?;
        let client = builder
            .build()
            .map_err(|_| "Could not configure the endpoint connection.")?;
        Ok(Self {
            client,
            url: endpoint.url,
            runtime: host.runtime,
            scope: endpoint.scope,
            warning: endpoint.warning,
            key,
        })
    }

    pub fn request(&self, method: reqwest::Method, path: &str) -> RequestBuilder {
        let mut url = self.url.clone();
        let base = url.path().trim_end_matches('/');
        let suffix = if self.runtime != LocalRuntime::Ollama && base.ends_with("/v1") {
            path.strip_prefix("/v1").unwrap_or(path)
        } else {
            path
        };
        url.set_path(&format!("{base}{suffix}"));
        self.at_url(method, url)
    }

    pub fn root_request(&self, method: reqwest::Method, path: &str) -> RequestBuilder {
        let mut url = self.url.clone();
        url.set_path(path);
        self.at_url(method, url)
    }

    pub(super) fn at_url(&self, method: reqwest::Method, url: Url) -> RequestBuilder {
        let secure = require_secure_auth(self.scope, &url, self.key.is_some()).is_ok();
        let request = self.client.request(method, url);
        if let Some(key) = self.key.as_ref().filter(|_| secure) {
            request.bearer_auth(key)
        } else {
            request
        }
    }

    pub fn redact(&self, value: &str) -> String {
        redact_error(value, self.key.as_deref())
    }

    pub fn check_executable_preview(&self, value: &str) -> Result<()> {
        crate::local_models::unicode::reject_hidden_unicode(value)?;
        self.check_preview_redaction(value)
    }

    pub fn check_preview_redaction(&self, value: &str) -> Result<()> {
        if self.redact(value) != value {
            return Err("Refusing approval: script/command contains secret-like text that would be redacted from the approval preview".into());
        }
        Ok(())
    }

    pub(super) async fn json(&self, path: &str) -> Result<Value> {
        self.request_json(
            self.request(reqwest::Method::GET, path)
                .timeout(PROBE_TIMEOUT),
        )
        .await
    }

    pub(super) async fn request_json(&self, request: RequestBuilder) -> Result<Value> {
        let response = send(request).await?;
        let mut value = response_json(response).await?;
        if let Some(key) = &self.key {
            redact_json(&mut value, key);
        }
        Ok(value)
    }
}

pub(in crate::local_models) fn credential_ranges(value: &str, truncated: bool) -> Vec<(usize, usize)> {
    use std::sync::OnceLock;
    static PATTERNS: OnceLock<regex::Regex> = OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| {
        regex::Regex::new(concat!(
            r#"(?i)[a-z][a-z0-9+.-]*://([^/?#\s<>"']+)@"#,
            r#"|\bbearer[\t ]+([^\s,;"'<>]+)"#,
            r#"|\b(?:api[-_ ]?key|access[-_ ]?token)[\t "'\\]*[:=][\t "'\\]*([^\s,;&"'<>]+)"#,
            r#"|(\bsk-[a-z0-9_-]+)"#,
        ))
        .expect("valid credential pattern")
    });
    let mut ranges: Vec<_> = patterns
        .captures_iter(value)
        .filter_map(|captures| captures.iter().skip(1).flatten().next())
        .map(|secret| (secret.start(), secret.end()))
        .collect();
    if truncated {
        // A capped read can stop before the @ that identifies URL userinfo.
        if let Some((prefix, authority)) = value.rsplit_once("://") {
            if !authority
                .chars()
                .any(|ch| ch.is_whitespace() || "/?#<>\"'".contains(ch))
            {
                ranges.push((prefix.len() + 3, value.len()));
            }
        }
    }
    ranges
}

pub(in crate::local_models) fn redact_error(value: &str, key: Option<&str>) -> String {
    crate::local_models::tools::redacted_prefix(value, value.len(), key, false)
}

pub(in crate::local_models) fn redact_json(value: &mut Value, secret: &str) {
    match value {
        Value::String(text) => *text = text.replace(secret, "[redacted]"),
        Value::Array(values) => values
            .iter_mut()
            .for_each(|value| redact_json(value, secret)),
        Value::Object(values) => values
            .values_mut()
            .for_each(|value| redact_json(value, secret)),
        _ => {}
    }
}

pub(in crate::local_models) async fn send(request: RequestBuilder) -> Result<Response> {
    require_success(receive(request).await?)
}

pub(in crate::local_models) async fn receive(request: RequestBuilder) -> Result<Response> {
    request
        .send()
        .await
        .map_err(|error| {
            if error.is_timeout() {
                "The model endpoint timed out."
            } else {
                "Could not connect to the model endpoint."
            }
        })
        .map_err(str::to_owned)
}

pub(in crate::local_models) fn require_success(response: Response) -> Result<Response> {
    if !response.status().is_success() {
        return Err(format!(
            "The model endpoint returned HTTP {}.",
            response.status().as_u16()
        ));
    }
    Ok(response)
}

pub(in crate::local_models) async fn response_json(mut response: Response) -> Result<Value> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Could not read the model endpoint response.")?
    {
        if body.len() + chunk.len() > MAX_JSON {
            return Err("The model endpoint returned too much metadata.".into());
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| "The model endpoint returned invalid JSON.".into())
}
