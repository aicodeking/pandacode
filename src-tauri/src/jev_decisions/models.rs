//! Decision models a user can pick in Jev settings. TypeSafe's and the local Laya list are
//! built in; OpenRouter's public catalog is fetched only when the dropdown opens for it.
use serde::{Deserialize, Serialize};
use std::time::Duration;

const OPENROUTER_MODELS: &str = "https://openrouter.ai/api/v1/models?output_modalities=decisions";
const MAX_CATALOG: usize = 8 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DecisionModel {
    pub id: String,
    pub name: String,
}

pub(crate) fn typesafe() -> Vec<DecisionModel> {
    vec![DecisionModel { id: super::api::MODEL.into(), name: super::api::MODEL.into() }]
}

// The local model list is fixed; a Laya server serves one System-1 model.
pub(crate) fn laya() -> Vec<DecisionModel> {
    vec![DecisionModel { id: super::api::LAYA_MODEL.into(), name: super::api::LAYA_MODEL.into() }]
}

#[derive(Deserialize)]
struct Catalog {
    data: Vec<Entry>,
}
#[derive(Deserialize)]
struct Architecture {
    #[serde(default)]
    input_modalities: Option<Vec<String>>,
    #[serde(default)]
    output_modalities: Option<Vec<String>>,
}
#[derive(Deserialize)]
struct Entry {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    architecture: Option<Architecture>,
    #[serde(default)]
    endpoints: Option<Vec<String>>,
}

fn supports_decision_endpoint(endpoints: &[String]) -> bool {
    endpoints.iter().any(|endpoint| {
        matches!(
            endpoint.as_str(),
            "/api/alpha/decisions" | "/api/v1/decisions"
        )
    })
}

// Keeps text-input decision models served by a decisions endpoint.
// A minimal catalog that never reports output modalities is kept whole.
fn parse(bytes: &[u8]) -> Result<Vec<DecisionModel>, String> {
    let catalog: Catalog = serde_json::from_slice(bytes)
        .map_err(|_| "OpenRouter returned an unreadable model list.".to_string())?;
    let reports_modality = catalog.data.iter().any(|entry| {
        entry
            .architecture
            .as_ref()
            .and_then(|arch| arch.output_modalities.as_ref())
            .is_some()
    });
    let mut models: Vec<_> = catalog
        .data
        .into_iter()
        .filter(|entry| {
            let arch = entry.architecture.as_ref();
            let outputs_decisions = !reports_modality
                || arch
                    .and_then(|a| a.output_modalities.as_deref())
                    .is_some_and(|list| list.iter().any(|modality| modality == "decisions"));
            let accepts_text = arch
                .and_then(|a| a.input_modalities.as_deref())
                .is_none_or(|list| list.iter().any(|modality| modality == "text"));
            let serves_decisions =
                entry.endpoints.as_deref().is_none_or(supports_decision_endpoint);
            !entry.id.is_empty()
                && entry.id.len() <= 200
                && !entry.id.chars().any(char::is_control)
                && outputs_decisions
                && accepts_text
                && serves_decisions
        })
        .map(|entry| DecisionModel {
            name: entry.name.filter(|n| !n.is_empty() && n.len() <= 200).unwrap_or_else(|| entry.id.clone()),
            id: entry.id,
        })
        .collect();
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models.dedup_by(|a, b| a.id == b.id);
    Ok(models)
}

async fn fetch(url: &str) -> Result<Vec<DecisionModel>, String> {
    let mut response = super::api::client()?
        .get(url)
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|_| "Could not reach OpenRouter. Try Refresh.".to_string())?;
    if !response.status().is_success() {
        return Err("OpenRouter could not list models. Try Refresh.".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "OpenRouter's model list was interrupted. Try Refresh.".to_string())?
    {
        if bytes.len() + chunk.len() > MAX_CATALOG {
            return Err("OpenRouter's model list was too large.".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    parse(&bytes)
}

pub(crate) async fn list(provider: &str) -> Result<Vec<DecisionModel>, String> {
    match provider {
        "typesafe" => Ok(typesafe()),
        "openrouter" => fetch(OPENROUTER_MODELS).await,
        "laya" => Ok(laya()),
        _ => Err("Choose TypeSafe, OpenRouter, or Local Laya.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};

    const CATALOG: &str = r#"{"data":[
        {"id":"openai/gpt-4o-mini","name":"GPT-4o mini","architecture":{"input_modalities":["text"],"output_modalities":["text"]},"supported_parameters":["response_format"]},
        {"id":"cloudflare/clairic","name":"Cloudflare: Clairic","architecture":{"input_modalities":["text","image"],"output_modalities":["decisions"]},"endpoints":["/api/alpha/extractions"],"supported_parameters":[]},
        {"id":"vision/only","name":"Vision Only","architecture":{"input_modalities":["image"],"output_modalities":["decisions"]},"endpoints":["/api/alpha/decisions"],"supported_parameters":[]},
        {"id":"typesafe/jev-1.14","name":"TypeSafe: Jev 1.14","architecture":{"input_modalities":["text","image"],"output_modalities":["decisions"]},"endpoints":["/api/alpha/decisions"],"supported_parameters":[]},
        {"id":"~typesafe/jev-latest","architecture":{"input_modalities":["text","image"],"output_modalities":["decisions"]},"endpoints":["/api/alpha/decisions"],"supported_parameters":[]},
        {"id":"antdigital/lingdt-decision-fast-1.0:free","name":"LingDT Fast (free)","architecture":{"input_modalities":["text"],"output_modalities":["decisions"]},"endpoints":["/api/alpha/decisions","/api/alpha/extractions"],"supported_parameters":[]}]}"#;

    #[test]
    fn only_openrouters_decisions_endpoints_count() {
        let served = |endpoint: &str| supports_decision_endpoint(&[endpoint.to_owned()]);
        assert!(served("/api/v1/decisions"));
        assert!(served("/api/alpha/decisions"));
        // OpenRouter has no System One route: a model listing only it cannot answer Jev.
        assert!(!served("/api/v1/systemone"));
        assert!(!served("/api/alpha/extractions"));
    }

    #[test]
    fn keeps_decision_models_sorted() {
        let models = parse(CATALOG.as_bytes()).unwrap();
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            [
                "antdigital/lingdt-decision-fast-1.0:free",
                "typesafe/jev-1.14",
                "~typesafe/jev-latest",
            ]
        );
        assert_eq!(models[0].name, "LingDT Fast (free)");
        assert_eq!(models[2].name, "~typesafe/jev-latest");
        // Without modality metadata a minimal catalog is kept whole.
        assert_eq!(parse(br#"{"data":[{"id":"x/y"}]}"#).unwrap().len(), 1);
        assert!(parse(b"nope").is_err());
        assert_eq!(typesafe()[0].id, "jev-1.13.0");
        assert_eq!(laya()[0].id, "laya-system-one");
        assert!(OPENROUTER_MODELS.ends_with("?output_modalities=decisions"));
    }

    #[tokio::test]
    async fn fetches_the_catalog_from_a_mock_server_without_credentials() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/api/v1/models?output_modalities=decisions",
            listener.local_addr().unwrap()
        );
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = [0_u8; 4096];
            let n = stream.read(&mut buffer).await.unwrap();
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{CATALOG}", CATALOG.len());
            stream.write_all(head.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&buffer[..n]).to_ascii_lowercase()
        });
        assert_eq!(fetch(&url).await.unwrap().len(), 3);
        let request = server.await.unwrap();
        assert!(request.starts_with("get /api/v1/models?output_modalities=decisions "));
        assert!(!request.contains("authorization"));
        assert!(list("other").await.is_err());
    }
}
