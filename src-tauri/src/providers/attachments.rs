//! Native-only screenshot inputs. Remote pages never supply file paths to this
//! module: the browser capture registry resolves and validates them first.
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::path::PathBuf;
use tokio::io::AsyncReadExt;

const MAX_IMAGES: usize = 4;
const MAX_IMAGE_BYTES: u64 = 5 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 12 * 1024 * 1024;
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const ZCODE_TEXT_ONLY: &str = "This ZCode model does not accept images. Pick an image-capable model such as GLM-5.3-Flash, or describe them and attach documents and folders instead.";
const ZCODE_UNCONFIRMED: &str = "PandaCode could not confirm that this ZCode model accepts images. Refresh ZCode's models in Settings and try again, or send without images.";

/// ZCode models differ in image input (`properties.inputFormat` in its catalog). The composer
/// refuses images for a text-only model, but phone, remote and scheduled sends reach the run
/// without it, so the run checks the same catalog flag before anything is read or sent. Other
/// providers pass unchecked; `executable` is only resolved for a ZCode run with images.
pub(super) async fn check_model_input(
    config: &super::RunConfig,
    executable: impl FnOnce() -> Option<PathBuf>,
) -> Result<(), String> {
    if config.provider != "zcode" || config.images.is_empty() {
        return Ok(());
    }
    let models = match executable() {
        Some(path) => super::zcode::models(&path).await,
        None => Err(String::new()),
    };
    zcode_image_check(models.as_deref(), &config.model)
}

/// The composer's rule: the selected id (empty is `default`) must be a catalog entry that
/// advertises image input. An unknown id, the Default choice and an unreadable catalog refuse.
fn zcode_image_check(models: Result<&[super::ModelInfo], &String>, model: &str) -> Result<(), String> {
    let models = models.map_err(|_| ZCODE_UNCONFIRMED.to_owned())?;
    let id = if model.is_empty() { "default" } else { model };
    if models.iter().any(|entry| entry.id == id && entry.image_input) {
        Ok(())
    } else {
        Err(ZCODE_TEXT_ONLY.into())
    }
}

pub(super) async fn load(provider: &str, paths: &[PathBuf]) -> Result<Vec<Value>, String> {
    if paths.len() > MAX_IMAGES {
        return Err(format!("Attach up to {MAX_IMAGES} screenshots per message"));
    }
    let mut total = 0;
    let mut images = Vec::with_capacity(paths.len());
    for path in paths {
        if !path.is_absolute() {
            return Err("Screenshot path must be absolute".into());
        }
        let file = tokio::fs::File::open(path)
            .await
            .map_err(|_| "A screenshot is no longer available. Capture it again.")?;
        let metadata = file
            .metadata()
            .await
            .map_err(|_| "Could not read a screenshot. Capture it again.")?;
        if !metadata.is_file() || metadata.len() > MAX_IMAGE_BYTES {
            return Err("Each screenshot must be a PNG file smaller than 5 MB".into());
        }
        // Bound the actual read as well as the metadata check, in case the file
        // changes while the turn is starting.
        let mut bytes = Vec::with_capacity(metadata.len().min(MAX_IMAGE_BYTES) as usize);
        file.take(MAX_IMAGE_BYTES + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| "Could not read a screenshot. Capture it again.")?;
        if bytes.len() as u64 > MAX_IMAGE_BYTES {
            return Err("Each screenshot must be smaller than 5 MB".into());
        }
        total += bytes.len();
        if total > MAX_TOTAL_BYTES {
            return Err("Screenshots in one message must total less than 12 MB".into());
        }
        if bytes.len() < 33 || !bytes.starts_with(PNG_SIGNATURE) || &bytes[12..16] != b"IHDR" {
            return Err("A screenshot is not a PNG image. Capture it again.".into());
        }
        // Codex's installed app-server schema: v2/TurnStartParams, LocalImageUserInput.
        // Claude: https://code.claude.com/docs/en/agent-sdk/streaming-vs-single-mode
        // Kimi: https://agentclientprotocol.com/protocol/v1/content#image-content
        images.push(match provider {
            "codex" => json!({"type":"localImage","path":path}),
            "claude" | "glm" | "mimo" | "alibaba" => json!({"type":"image","source":{
                "type":"base64","media_type":"image/png","data":STANDARD.encode(&bytes)
            }}),
            // Cline's ACP prompt keeps only text blocks; its read_files tool opens images.
            "cline" => json!({"type":"text","text":super::cline::image_reference(path)}),
            "kimi" | "opencode" | "kilo" | "goose" | "qwen" | "letta" | "fx" | "antigravity" | "grok" | "pi" | "deepseek" | "commandcode" | "omp" | "github-copilot" | "devin" | "hermes" | "cursor" | "vibe" | "a0lite" => {
                json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(&bytes)})
            }
            // session/send attachments: array of objects. kind/filename/mimeType/dataBase64
            // is the image branch of TSr (web-remote replay); the app-server schema is
            // record<string, unknown>, so this shape is accepted and is what a live
            // image-capable model understands.
            "zcode" => json!({
                "kind": "image",
                "filename": path.file_name().and_then(|name| name.to_str()).unwrap_or("capture.png"),
                "mimeType": "image/png",
                "dataBase64": STANDARD.encode(&bytes),
            }),
            // MSP TurnInputPart (`muse schema generate-ts`): an inline base64 image part.
            "muse" => json!({"type":"image","mediaType":"image/png","base64Data":STANDARD.encode(&bytes)}),
            _ => return Err("This provider does not support screenshot attachments".into()),
        });
    }
    Ok(images)
}

#[cfg(test)]
mod tests {
    use super::*;

    // A valid one-pixel PNG; no UI or model inference required.
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";

    struct TempImage(PathBuf);
    impl TempImage {
        fn new(bytes: &[u8]) -> Self {
            let path =
                std::env::temp_dir().join(format!("pandacode-image-{}.png", uuid::Uuid::new_v4()));
            std::fs::write(&path, bytes).unwrap();
            Self(path)
        }
    }
    impl Drop for TempImage {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[tokio::test]
    async fn screenshots_are_real_image_blocks_for_every_harness() {
        let png = STANDARD.decode(PNG).unwrap();
        let file = TempImage::new(&png);
        let paths = vec![file.0.clone()];
        let claude = load("claude", &paths).await.unwrap();
        assert_eq!(claude[0]["type"], "image");
        assert_eq!(claude[0]["source"]["media_type"], "image/png");
        assert_eq!(
            STANDARD
                .decode(claude[0]["source"]["data"].as_str().unwrap())
                .unwrap(),
            png
        );
        let codex = load("codex", &paths).await.unwrap();
        assert_eq!(codex, vec![json!({"type":"localImage","path":file.0})]);
        for provider in ["glm", "mimo", "opencode", "kilo", "antigravity", "grok"] {
            let blocks = load(provider, &paths).await.unwrap();
            assert_eq!(blocks[0]["type"], "image");
            if matches!(provider, "glm" | "mimo" | "alibaba") {
                assert_eq!(blocks[0]["source"]["media_type"], "image/png");
            } else {
                assert_eq!(blocks[0]["mimeType"], "image/png");
            }
        }
        let kimi = load("kimi", &paths).await.unwrap();
        assert_eq!(kimi[0]["type"], "image");
        assert_eq!(kimi[0]["mimeType"], "image/png");
        assert_eq!(
            STANDARD.decode(kimi[0]["data"].as_str().unwrap()).unwrap(),
            png
        );
        let zcode = load("zcode", &paths).await.unwrap();
        assert_eq!(zcode[0]["kind"], "image");
        assert_eq!(zcode[0]["mimeType"], "image/png");
        assert_eq!(zcode[0]["filename"], file.0.file_name().unwrap().to_str().unwrap());
        assert_eq!(
            STANDARD.decode(zcode[0]["dataBase64"].as_str().unwrap()).unwrap(),
            png
        );
    }

    #[tokio::test]
    async fn missing_invalid_and_oversized_images_fail_instead_of_becoming_text() {
        assert!(load("claude", &[PathBuf::from("relative.png")])
            .await
            .unwrap_err()
            .contains("absolute"));
        let missing = std::env::temp_dir().join(format!("missing-{}.png", uuid::Uuid::new_v4()));
        assert!(load("claude", &[missing])
            .await
            .unwrap_err()
            .contains("no longer available"));
        let invalid = TempImage::new(b"This is text, not a PNG image");
        assert!(load("codex", std::slice::from_ref(&invalid.0))
            .await
            .unwrap_err()
            .contains("not a PNG"));
        let large = TempImage::new(&[]);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&large.0)
            .unwrap()
            .set_len(MAX_IMAGE_BYTES + 1)
            .unwrap();
        assert!(load("kimi", std::slice::from_ref(&large.0))
            .await
            .unwrap_err()
            .contains("5 MB"));
    }

    fn zcode_model(id: &str, image_input: bool) -> crate::providers::ModelInfo {
        crate::providers::ModelInfo { id: id.into(), name: id.into(), image_input, ..Default::default() }
    }

    /// #317: the backend enforces ZCode's per-model image input, whatever sent the turn.
    #[tokio::test]
    async fn zcode_images_need_an_image_capable_model() {
        let models = vec![
            zcode_model("default", false),
            zcode_model("GLM-5.3-Flash", true),
            zcode_model("GLM-5.3", false),
        ];
        assert_eq!(zcode_image_check(Ok(models.as_slice()), "GLM-5.3-Flash"), Ok(()));
        for refused in ["GLM-5.3", "default", "", "custom/unknown", "glm-5.3-flash"] {
            assert_eq!(zcode_image_check(Ok(models.as_slice()), refused).unwrap_err(), ZCODE_TEXT_ONLY, "{refused:?}");
        }
        let failed = String::from("discovery failed");
        assert_eq!(zcode_image_check(Err(&failed), "GLM-5.3-Flash").unwrap_err(), ZCODE_UNCONFIRMED);

        let png = STANDARD.decode(PNG).unwrap();
        let file = TempImage::new(&png);
        let mut config = super::super::tests::config("zcode");
        config.model = "GLM-5.3-Flash".into();
        config.images = vec![file.0.clone()];
        // No executable: the catalog cannot be read, so images are refused.
        assert_eq!(check_model_input(&config, || None).await.unwrap_err(), ZCODE_UNCONFIRMED);
        // Without images, or on another provider, nothing is looked up.
        let unreachable = || -> Option<PathBuf> { panic!("no catalog lookup expected") };
        config.images.clear();
        assert_eq!(check_model_input(&config, unreachable).await, Ok(()));
        config.images = vec![file.0.clone()];
        for provider in ["claude", "codex", "kimi", "antigravity", "muse"] {
            config.provider = provider.into();
            assert_eq!(check_model_input(&config, unreachable).await, Ok(()), "{provider}");
        }
    }

    #[tokio::test]
    async fn image_count_and_total_bytes_are_bounded() {
        assert!(load("claude", &vec![PathBuf::new(); MAX_IMAGES + 1])
            .await
            .unwrap_err()
            .contains("up to 4"));
        let mut bytes = STANDARD.decode(PNG).unwrap();
        bytes.resize(4 * 1024 * 1024 + 1, 0);
        let file = TempImage::new(&bytes);
        assert!(load("codex", &vec![file.0.clone(); 3])
            .await
            .unwrap_err()
            .contains("12 MB"));
        assert!(load("codex", &[]).await.unwrap().is_empty());
    }
}
