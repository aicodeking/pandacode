use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum LocalRuntime {
    Mlx,
    Ollama,
    Openai,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum LocalCatalogRuntime {
    Mlx,
    Ollama,
}

impl From<LocalCatalogRuntime> for LocalRuntime {
    fn from(runtime: LocalCatalogRuntime) -> Self {
        match runtime {
            LocalCatalogRuntime::Mlx => Self::Mlx,
            LocalCatalogRuntime::Ollama => Self::Ollama,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum EndpointScope {
    #[default]
    Loopback,
    Lan,
    External,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CompatibilityTier {
    Unknown,
    Great,
    Good,
    Tight,
    Incompatible,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum MemoryPressure {
    #[default]
    Normal,
    Warn,
    Critical,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum LocalMonitorStatus {
    #[default]
    Idle,
    Loading,
    Prefilling,
    Generating,
    #[serde(rename = "tool_use")]
    ToolUse,
    Error,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemHardware {
    pub os: String,
    pub arch: String,
    pub cpu_name: String,
    pub is_apple_silicon: bool,
    pub total_ram_bytes: u64,
    pub available_ram_bytes: u64,
    pub used_ram_bytes: u64,
    pub memory_pressure: MemoryPressure,
    pub gpu_name: Option<String>,
    pub gpu_vram_bytes: Option<u64>,
    pub gpu_vram_used_bytes: Option<u64>,
    pub unified_memory: bool,
    pub mlx_supported: bool,
    pub mlx_unsupported_reason: Option<String>,
    pub bandwidth_gbs: Option<f64>,
    pub disk_free_bytes: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalRuntimeStatus {
    pub runtime: LocalCatalogRuntime,
    pub available: bool,
    pub running: bool,
    pub version: Option<String>,
    pub endpoint: String,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalHostInfo {
    pub id: String,
    #[serde(default)]
    pub host_revision: u64,
    pub name: String,
    pub runtime: LocalRuntime,
    pub url: String,
    pub enabled: bool,
    pub builtin: bool,
    pub scope: EndpointScope,
    pub has_api_key: bool,
    pub reachable: bool,
    pub latency_ms: Option<u64>,
    pub last_checked_at_ms: Option<u64>,
    pub version: Option<String>,
    pub installed_model_count: usize,
    pub loaded_model_count: usize,
    #[serde(default)]
    pub residency_stale: bool,
    #[serde(default = "default_true")]
    pub residency_supported: bool,
    #[serde(default)]
    pub ollama_dispatch_consented: bool,
    #[serde(default)]
    pub allow_unattended_ollama: bool,
    #[serde(default)]
    pub hardware_ram_gb: Option<f64>,
    #[serde(default)]
    pub hardware_bandwidth_gbs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware_vram_gb: Option<u32>,
    pub last_error: Option<String>,
    pub warning: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalHostInput {
    pub id: Option<String>,
    pub name: String,
    pub runtime: LocalRuntime,
    pub url: String,
    pub enabled: bool,
    #[serde(skip_serializing)]
    pub api_key: Option<String>,
    pub clear_api_key: Option<bool>,
    #[serde(default)]
    pub allow_unattended_ollama: bool,
    #[serde(default)]
    pub hardware_ram_gb: Option<f64>,
    #[serde(default)]
    pub hardware_bandwidth_gbs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware_vram_gb: Option<u32>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalHostTestResult {
    pub ok: bool,
    pub scope: EndpointScope,
    pub latency_ms: Option<u64>,
    pub version: Option<String>,
    pub installed_models: Vec<String>,
    pub loaded_models: Vec<String>,
    pub error: Option<String>,
    pub warning: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCompatibility {
    pub tier: CompatibilityTier,
    pub label: String,
    pub reason: String,
    pub required_memory_bytes: u64,
    pub estimated_tok_per_sec: Option<f64>,
    pub fits_in_gpu: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalCatalogModel {
    pub id: String,
    pub model_key: String,
    pub name: String,
    pub family: String,
    pub runtime: LocalRuntime,
    pub runtime_model_id: String,
    pub host_id: String,
    pub host_name: String,
    pub host_scope: EndpointScope,
    pub description: String,
    pub params_billions: f64,
    pub active_params_billions: Option<f64>,
    pub quantization: String,
    pub download_bytes: u64,
    pub ram_required_bytes: u64,
    pub context_window: u64,
    pub supports_tools: Option<bool>,
    pub popularity_rank: u32,
    pub trending_score: f64,
    pub downloads_count: Option<u64>,
    pub tags: Vec<String>,
    pub license: String,
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_state: Option<String>,
    pub loaded: bool,
    pub loaded_memory_bytes: Option<u64>,
    pub custom_installed: bool,
    pub compatibility: ModelCompatibility,
    pub local_compatibility: ModelCompatibility,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DownloadPhase {
    Queued,
    Resolving,
    Downloading,
    Verifying,
    Completed,
    Cancelled,
    Error,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalModelDownloadProgress {
    pub model_id: String,
    pub runtime: LocalCatalogRuntime,
    pub host_id: String,
    pub phase: DownloadPhase,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: Option<f64>,
    pub speed_bytes_per_sec: Option<f64>,
    pub status_text: String,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalLoadedModel {
    pub model_id: String,
    pub name: String,
    pub runtime: LocalRuntime,
    pub host_id: String,
    pub host_name: String,
    pub memory_bytes: u64,
    pub vram_bytes: Option<u64>,
    pub context_window: Option<u64>,
    pub expires_at_ms: Option<i64>,
    #[serde(default)]
    pub can_unload: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalInferenceTelemetry {
    pub status: LocalMonitorStatus,
    pub session_id: Option<String>,
    pub model_name: Option<String>,
    pub model_key: Option<String>,
    pub runtime: Option<LocalRuntime>,
    pub host_name: Option<String>,
    pub host_scope: Option<EndpointScope>,
    pub tokens_per_sec: f64,
    #[serde(default)]
    pub tokens_per_sec_estimated: bool,
    #[serde(default)]
    pub stalled: bool,
    #[serde(default)]
    pub last_token_at_ms: Option<u64>,
    pub peak_tokens_per_sec: f64,
    pub prompt_tokens_per_sec: Option<f64>,
    pub ttft_ms: Option<u64>,
    pub generated_tokens: u64,
    pub prompt_tokens: u64,
    pub context_used_tokens: u64,
    #[serde(default)]
    pub context_tokens_estimated: bool,
    pub context_window: Option<u64>,
    pub elapsed_ms: u64,
    pub tps_history: Vec<f64>,
    pub updated_at_ms: i64,
    #[serde(skip)]
    pub(super) can_unload: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct LocalMonitorPreferences {
    #[serde(default)]
    pub revision: u64,
    pub enabled: bool,
    pub pinned: bool,
    pub expanded: bool,
    pub keep_on_screen: bool,
}

impl Default for LocalMonitorPreferences {
    fn default() -> Self {
        Self {
            revision: 0,
            enabled: false,
            pinned: false,
            expanded: false,
            keep_on_screen: true,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalMonitorPreferencesPatch {
    pub enabled: Option<bool>,
    pub pinned: Option<bool>,
    pub expanded: Option<bool>,
    pub keep_on_screen: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalMonitorSnapshot {
    pub hardware: SystemHardware,
    pub telemetry: LocalInferenceTelemetry,
    pub loaded_models: Vec<LocalLoadedModel>,
    pub hosts: Vec<LocalHostInfo>,
    pub preferences: LocalMonitorPreferences,
    #[serde(default)]
    pub preferences_revision: u64,
    pub updated_at_ms: i64,
    #[serde(default)]
    pub last_checked_at_ms: Option<u64>,
    pub refresh_incomplete: bool,
    pub refresh_note: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalModelsOverview {
    pub hardware: SystemHardware,
    pub runtimes: Vec<LocalRuntimeStatus>,
    pub hosts: Vec<LocalHostInfo>,
    pub models: Vec<LocalCatalogModel>,
    pub downloads: Vec<LocalModelDownloadProgress>,
    pub default_model_key: Option<String>,
    pub monitor_preferences: LocalMonitorPreferences,
    pub catalog_refreshed_at_ms: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalCatalogRefreshResult {
    pub refreshed_at_ms: i64,
    pub updated_count: usize,
    pub source_notes: Vec<String>,
}
