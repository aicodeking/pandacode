//! IPC for Settings → Cloud and the cloud machines in the VM panel.
use serde::Serialize;
use serde_json::Value;
use std::{future::Future, sync::Mutex, time::Duration};
use tokio::{sync::{Semaphore, watch}, time::{timeout_at, Instant}};
use tauri::{ipc::Response, AppHandle, Emitter};

use super::colab::activity::{self, ColabThreadRuntime};
use super::{aws::Aws, aws_screen, cloudflare::Cloudflare, daytona::Daytona, http::block, split, Machine};
use crate::Result;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub provider: &'static str,
    pub connected: bool,
    /// Cloudflare: the sandbox Worker is deployed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandboxes: Option<bool>,
    /// Providers that can run cloud agents: whether their tasks include the
    /// harness's saved environment variables (Settings → Providers). Absent on
    /// deploy-only providers: nothing is ever sent without this being on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inherit_environment: Option<bool>,
    /// Non-secret details shown in Settings, such as an API URL or account.
    pub detail: Option<String>,
    /// boat: the API address PandaCode talks to once connected (the saved one, else boat.dev).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_url: Option<String>,
    /// Providers run by this machine's own CLI (Docker engines, AWS, Google Cloud): whether
    /// that CLI is installed. Absent on token providers, where `connected` is the whole story.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed: Option<bool>,
}

type ProviderOptions = std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>;

fn keyed_connection(providers: &ProviderOptions, provider: &'static str, inherit_environment: Option<bool>) -> Connection {
    let (connected, api_url, detail) = if provider == "boat" {
        super::boat::connection_status()
    } else {
        (super::sandbox::ready(provider), None, providers.get(provider).and_then(|options| options.get("detail").cloned()))
    };
    Connection { provider, connected, sandboxes: None, inherit_environment, detail, api_url, installed: None }
}

/// Providers whose cloud agents can inherit the harness's saved environment. Deploy-only
/// providers (Railway, Netlify) cannot host agents, so the setting does not apply to them.
fn inherits_environment(providers: &std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>, provider: &str) -> Option<bool> {
    (!matches!(provider, "railway" | "netlify")).then(|| providers.get(provider).and_then(|options| options.get("inheritEnvironment").map(String::as_str)) == Some("true"))
}
/// The AWS row's detail: profile and region, plus the CLI install when the AWS CLI is
/// missing, so the gap shows there before a deploy fails on it.
fn aws_detail(profile: Option<&str>, region: Option<&str>) -> Option<String> {
    let base = format!("{} · {}", profile.unwrap_or("default profile"), region?);
    Some(crate::token_saver::find_tool("aws").map_or(format!("{base} · the AWS CLI is missing (`brew install awscli`)"), |_| base))
}

pub fn connections() -> Vec<Connection> {
    let settings = super::settings();
    let installed_tool = |name: &str| crate::token_saver::find_tool(name).is_some();
    vec![
        Connection { provider: "daytona", connected: super::secret("daytona_key").is_some(), sandboxes: None, inherit_environment: inherits_environment(&settings.providers, "daytona"), detail: settings.daytona_organization.or(settings.daytona_api_url), api_url: None, installed: None },
        Connection { provider: "cloudflare", connected: super::secret("cloudflare_token").is_some() && settings.cloudflare_account.is_some(), sandboxes: Some(super::secret("cloudflare_worker_token").is_some() && settings.cloudflare_worker_url.is_some()), inherit_environment: inherits_environment(&settings.providers, "cloudflare"), detail: settings.cloudflare_account.clone(), api_url: None, installed: None },
        Connection { provider: "aws", connected: settings.aws_region.is_some(), sandboxes: None, inherit_environment: inherits_environment(&settings.providers, "aws"), detail: aws_detail(settings.aws_profile.as_deref(), settings.aws_region.as_deref()), api_url: None, installed: Some(installed_tool("aws")) },
        Connection { provider: "vercel", connected: super::secret("vercel_token").is_some(), sandboxes: None, inherit_environment: inherits_environment(&settings.providers, "vercel"), detail: settings.vercel_team, api_url: None, installed: None },
        Connection { provider: "railway", connected: super::secret("railway_token").is_some(), sandboxes: None, inherit_environment: None, detail: settings.railway_workspace, api_url: None, installed: None },
        Connection { provider: "netlify", connected: super::secret("netlify_token").is_some(), sandboxes: None, inherit_environment: None, detail: settings.providers.get("netlify").and_then(|options| options.get("siteId").cloned()), api_url: None, installed: None },
        Connection { provider: "gcloud", connected: settings.gcloud_project.is_some(), sandboxes: None, inherit_environment: inherits_environment(&settings.providers, "gcloud"), detail: settings.gcloud_project.map(|project| match settings.gcloud_region { Some(region) => format!("{project} · {region}"), None => project }), api_url: None, installed: Some(installed_tool("gcloud")) },
        Connection { provider: "docker", connected: settings.providers.contains_key("docker"), sandboxes: None, inherit_environment: inherits_environment(&settings.providers, "docker"), detail: settings.providers.get("docker").and_then(|options| options.get("detail").cloned()), api_url: None, installed: Some(installed_tool(super::docker::saved_binary(settings.providers.get("docker")))) },
        Connection { provider: "colab", connected: super::colab::is_connected(), sandboxes: None, inherit_environment: inherits_environment(&settings.providers, "colab"), detail: settings.providers.get("colab").and_then(|options| options.get("detail").cloned()), api_url: None, installed: None },
    ]
    .into_iter()
    .chain(super::sandbox::KEYED.iter().map(|&provider| keyed_connection(&settings.providers, provider, inherits_environment(&settings.providers, provider))))
    .collect()
}

/// Turn the per-cloud inheritance of the harness's saved environment on or off.
/// Off by default: nothing is sent to the cloud unless this is on for that provider.
#[tauri::command]
pub async fn cloud_set_inherit_environment(provider: String, inherit: bool) -> Result<Vec<Connection>> {
    crate::blocking(move || {
        if !super::PROVIDERS.contains(&provider.as_str()) {
            return Err("Choose an available cloud provider.".into());
        }
        if matches!(provider.as_str(), "railway" | "netlify" | "agentcore") {
            return Err("This provider cannot host cloud agents, so there is no environment to inherit.".into());
        }
        change_settings(|settings| set_option(settings, &provider, "inheritEnvironment", inherit.then(|| "true".into())))?;
        Ok(connections())
    })
    .await
}
#[tauri::command]
pub async fn cloud_connections() -> Result<Vec<Connection>> {
    crate::blocking(|| Ok(connections())).await
}

/// Check the credentials with a real request before saving them.
#[tauri::command]
pub async fn cloud_connect(app: AppHandle, provider: String, key: String, options: Value) -> Result<Vec<Connection>> {
    crate::blocking(move || {
        let text = |name: &str| options[name].as_str().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
        match provider.as_str() {
            "daytona" => {
                let api = text("apiUrl");
                if api.as_deref().is_some_and(|url| !url.starts_with("https://")) {
                    return Err("The Daytona API URL must start with https://.".into());
                }
                let daytona = Daytona::new(api.clone(), key.trim().to_string(), text("organization"));
                block(daytona.list())?;
                super::set_secret("daytona_key", key.trim())?;
                change_settings(|settings| {
                    settings.daytona_api_url = api;
                    settings.daytona_organization = text("organization");
                })?;
            }
            "cloudflare" => {
                let account = text("account").ok_or("Enter your Cloudflare account ID.")?;
                if !account.bytes().all(|b| b.is_ascii_hexdigit()) || account.len() != 32 {
                    return Err("A Cloudflare account ID is 32 hexadecimal characters (Workers & Pages → Account details).".into());
                }
                block(super::cloudflare::verify_token(key.trim(), &account))?;
                let _mutation = CLOUDFLARE_LIST.mutation();
                super::set_secret("cloudflare_token", key.trim())?;
                change_settings(|settings| settings.cloudflare_account = Some(account))?;
            }
            "vercel" => {
                let team = text("team");
                let (project_id, team_id) = vercel_ids(text("projectId"), text("teamId"))?;
                block(verify_vercel(key.trim(), team_id.as_deref().or(team.as_deref())))?;
                super::set_secret("vercel_token", key.trim())?;
                change_settings(|settings| {
                    settings.vercel_team = team;
                    set_option(settings, "vercel", "projectId", project_id);
                    set_option(settings, "vercel", "teamId", team_id);
                })?;
            }
            "railway" => {
                let workspace = text("workspace");
                block(verify_railway(RAILWAY_API, key.trim(), workspace.as_deref()))?;
                super::set_secret("railway_token", key.trim())?;
                change_settings(|settings| settings.railway_workspace = workspace)?;
            }
            "netlify" => {
                let site = netlify_site_id(text("siteId"))?;
                block(verify_netlify(NETLIFY_API, key.trim(), site.as_deref()))?;
                super::set_secret("netlify_token", key.trim())?;
                change_settings(|settings| set_option(settings, "netlify", "siteId", site))?;
            }
            // Google Cloud uses gcloud's own login; PandaCode stores only the project and region.
            "gcloud" => {
                let project = text("project").ok_or("Enter your Google Cloud project ID.")?;
                if project.len() > 100 || project.starts_with('-') || !project.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-.:".contains(&b)) {
                    return Err("That does not look like a Google Cloud project ID (for example my-app-123456).".into());
                }
                let region = text("region");
                if region.as_deref().is_some_and(|r| r.len() > 32 || !r.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')) {
                    return Err("That does not look like a Google Cloud region (for example us-central1).".into());
                }
                let zone = text("zone");
                if zone.as_deref().is_some_and(|z| z.len() > 40 || !z.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') || z.rsplit_once('-').is_none_or(|(_, letter)| letter.len() != 1)) {
                    return Err("That does not look like a Google Cloud zone (for example us-central1-a).".into());
                }
                super::deploy::gcloud_verify(&project, region.as_deref())?;
                change_settings(|settings| {
                    settings.gcloud_project = Some(project);
                    settings.gcloud_region = region;
                    set_option(settings, "gcloud", "zone", zone);
                })?;
            }
            // AWS uses the CLI's own login; PandaCode stores only the profile and region.
            "aws" => {
                let region = text("region").ok_or("Choose an AWS region, such as us-east-1.")?;
                if !region.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') || region.len() > 32 {
                    return Err("That does not look like an AWS region (for example us-east-1).".into());
                }
                let profile = text("profile");
                if profile.as_deref().is_some_and(|p| p.len() > 128 || p.starts_with('-') || p.chars().any(char::is_whitespace)) {
                    return Err("That does not look like an AWS CLI profile name.".into());
                }
                Aws { profile: profile.clone(), region: region.clone() }.identity()?;
                let _mutation = AWS_LIST.mutation();
                change_settings(|settings| {
                    settings.aws_profile = profile;
                    settings.aws_region = Some(region);
                })?;
            }
            // Docker uses the local (or configured remote) engine; PandaCode stores no credentials.
            "docker" => super::docker::connect(&options)?,
            // Colab signs in with Google (`cloud_colab_sign_in_start`); this saves its options
            // or connects with gcloud's application default credentials (`authMode: "adc"`).
            "colab" => super::colab::connect(&options)?,
            other if super::sandbox::KEYED.contains(&other) => super::sandbox::connect(other, key.trim(), &options)?,
            _ => return Err("Unknown cloud provider.".into()),
        }
        let _ = app.emit("vm-changed", serde_json::json!({}));
        Ok(connections())
    })
    .await
}

fn change_settings(change: impl FnOnce(&mut super::Settings)) -> Result<()> {
    super::update_settings(|settings| {
        change(settings);
        Ok(())
    })
}

/// One provider's quick test result for Settings → Agents → Cloud sandboxes.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudTest {
    pub ok: bool,
    pub message: String,
    pub duration_ms: u64,
}

/// The Settings quick test for one cloud provider: one real, cheap request with the saved
/// credentials. It never echoes the key and never changes what is saved.
#[tauri::command]
pub async fn cloud_provider_test(provider: String) -> Result<CloudTest> {
    crate::blocking(move || {
        if !super::PROVIDERS.contains(&provider.as_str()) && provider != "netlify" {
            return Err("Unknown cloud provider.".into());
        }
        let started = std::time::Instant::now();
        let outcome = check_provider(&provider);
        Ok(CloudTest { ok: outcome.is_ok(), message: match outcome { Ok(message) => message, Err(message) => message }, duration_ms: started.elapsed().as_millis() as u64 })
    }).await
}

fn check_provider(provider: &str) -> Result<String> {
    let settings = super::settings();
    Ok(match provider {
        "aws" => format!("Signed in as {}.", Aws::connected()?.identity()?),
        "gcloud" => {
            let project = settings.gcloud_project.ok_or("Connect Google Cloud first — no project is saved.")?;
            super::deploy::gcloud_verify(&project, settings.gcloud_region.as_deref())?;
            format!("gcloud can open project {project}.")
        }
        "docker" => super::docker::test()?,
        "vercel" => {
            let token = super::secret("vercel_token").ok_or("No Vercel token saved. Connect first.")?;
            let team = settings.providers.get("vercel").and_then(|o| o.get("teamId").cloned()).or(settings.vercel_team);
            block(verify_vercel(&token, team.as_deref()))?;
            "Vercel token verified.".into()
        }
        "railway" => {
            let token = super::secret("railway_token").ok_or("No Railway token saved. Connect first.")?;
            block(verify_railway(RAILWAY_API, &token, settings.railway_workspace.as_deref()))?;
            "Railway token verified.".into()
        }
        "netlify" => {
            let token = super::secret("netlify_token").ok_or("No Netlify token saved. Connect first.")?;
            let site = settings.providers.get("netlify").and_then(|options| options.get("siteId").cloned());
            block(verify_netlify(NETLIFY_API, &token, site.as_deref()))?;
            "Netlify token verified.".into()
        }
        other => {
            let sandbox = super::sandbox::connected(other)?;
            let machines = sandbox.list()?;
            let name = super::sandbox::AGENT_PROVIDERS.iter().find(|(id, _)| *id == other).map(|(_, name)| *name).unwrap_or(other);
            format!("{name} answered · {} machines.", machines.len())
        }
    })
}

/// Set or clear one saved option of a provider (`settings.providers[provider][name]`).
fn set_option(settings: &mut super::Settings, provider: &str, name: &str, value: Option<String>) {
    let options = settings.providers.entry(provider.into()).or_default();
    match value { Some(value) => { options.insert(name.into(), value); } None => { options.remove(name); } }
    if options.is_empty() { settings.providers.remove(provider); }
}

/// Vercel project (`prj_…`) and team (`team_…`) IDs. The team slug stays in `vercel_team`.
fn vercel_ids(project: Option<String>, team_id: Option<String>) -> Result<(Option<String>, Option<String>)> {
    let id = |value: &str, prefix: &str| value.len() <= 64 && value.strip_prefix(prefix).is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric()));
    if project.as_deref().is_some_and(|p| !id(p, "prj_")) {
        return Err("A Vercel project ID looks like prj_… (Project → Settings → General).".into());
    }
    if team_id.as_deref().is_some_and(|t| !id(t, "team_")) {
        return Err("A Vercel team ID looks like team_… (Team → Settings → General).".into());
    }
    Ok((project, team_id))
}
async fn verify_vercel(token: &str, team: Option<&str>) -> Result<()> {
    let client = super::http::client(Duration::from_secs(30))?;
    let url = match team { Some(team) => format!("https://api.vercel.com/v2/teams/{team}"), None => "https://api.vercel.com/v2/user".into() };
    super::http::send("Vercel", client.get(url).bearer_auth(token)).await.map(|_| ())
}

const RAILWAY_API: &str = "https://backboard.railway.com/graphql/v2";
const NETLIFY_API: &str = "https://api.netlify.com/api/v1";

fn netlify_site_id(site: Option<String>) -> Result<Option<String>> {
    site.map(|id| uuid::Uuid::parse_str(&id).map(|id| id.to_string())
        .map_err(|_| "A Netlify project ID is a UUID (Project configuration / General / Project details).".into())).transpose()
}

/// Check the selected project, or the account when no project was selected.
async fn verify_netlify(api: &str, token: &str, site: Option<&str>) -> Result<()> {
    let client = super::http::client(Duration::from_secs(30))?;
    let path = site.map_or_else(|| "user".to_string(), |id| format!("sites/{id}"));
    let reply = super::http::send("Netlify", client.get(format!("{api}/{path}")).bearer_auth(token)).await?;
    if reply["id"].as_str().is_none_or(str::is_empty) {
        return Err("Netlify did not return an account or project ID.".into());
    }
    Ok(())
}
/// An account token can read `me`; a workspace token only its own workspace.
async fn verify_railway(api: &str, token: &str, workspace: Option<&str>) -> Result<()> {
    let client = super::http::client(Duration::from_secs(30))?;
    let body = match workspace {
        Some(id) => serde_json::json!({"query": "query($id: String!) { workspace(workspaceId: $id) { id } }", "variables": {"id": id}}),
        None => serde_json::json!({"query": "{ me { id } }"}),
    };
    let reply = super::http::send("Railway", client.post(api).bearer_auth(token).json(&body)).await?;
    if reply["data"]["me"]["id"].is_string() || reply["data"]["workspace"]["id"].is_string() {
        return Ok(());
    }
    // GraphQL reports a bad token or an unknown workspace with HTTP 200 and an errors list.
    Err(match (workspace, reply["errors"][0]["message"].as_str()) {
        (Some(_), Some(message)) if !message.to_ascii_lowercase().contains("not authorized") => format!("Railway: {}", message.chars().take(200).collect::<String>()),
        (None, _) => "Railway refused the token. Use an account token, or a workspace token with its workspace ID.".into(),
        _ => "Railway refused the token for that workspace. Check the token and the workspace ID.".into(),
    })
}
/// Deploy PandaCode's sandbox Worker to the connected Cloudflare account (needs Docker).
#[tauri::command]
pub async fn cloud_setup_sandboxes(app: AppHandle) -> Result<Vec<Connection>> {
    crate::blocking(move || {
        let token = super::secret("cloudflare_token").ok_or("Connect Cloudflare first.")?;
        let account = super::settings().cloudflare_account.ok_or("Connect Cloudflare first.")?;
        let progress = |label: &str| { let _ = app.emit("cloud-setup", serde_json::json!({"provider": "cloudflare", "label": label})); };
        let (url, secret) = super::cloudflare::deploy(&token, &account, &progress)?;
        progress("Checking the Worker…");
        let worker = Cloudflare::new(url.clone(), secret.clone());
        // A fresh workers.dev route can take a few seconds to answer.
        let mut ready = Err(String::new());
        for _ in 0..10 {
            ready = block(worker.health());
            if ready.is_ok() { break; }
            std::thread::sleep(Duration::from_secs(3));
        }
        ready.map_err(|e| format!("The Worker deployed but did not answer yet ({e}). Try again in a minute."))?;
        let mutation = CLOUDFLARE_LIST.mutation();
        super::set_secret("cloudflare_worker_token", &secret)?;
        change_settings(|settings| settings.cloudflare_worker_url = Some(url))?;
        drop(mutation);
        let _ = app.emit("vm-changed", serde_json::json!({}));
        Ok(connections())
    })
    .await
}
#[tauri::command]
pub async fn cloud_disconnect(app: AppHandle, provider: String) -> Result<Vec<Connection>> {
    crate::blocking(move || {
        match provider.as_str() {
            "daytona" => {
                super::remove_secret("daytona_key");
                change_settings(|settings| {
                    settings.daytona_api_url = None;
                    settings.daytona_organization = None;
                })?;
            }
            // The Worker stays in the account; Settings says how to remove it.
            "cloudflare" => {
                let _mutation = CLOUDFLARE_LIST.mutation();
                super::remove_secret("cloudflare_worker_token");
                super::remove_secret("cloudflare_token");
                change_settings(|settings| {
                    settings.cloudflare_worker_url = None;
                    settings.cloudflare_account = None;
                    settings.cloudflare_sandboxes.clear();
                })?;
            }
            "vercel" => {
                super::remove_secret("vercel_token");
                change_settings(|settings| {
                    settings.vercel_team = None;
                    settings.providers.remove("vercel");
                })?;
            }
            "railway" => {
                super::remove_secret("railway_token");
                change_settings(|settings| settings.railway_workspace = None)?;
            }
            "netlify" => {
                super::remove_secret("netlify_token");
                change_settings(|settings| {
                    settings.providers.remove("netlify");
                })?;
            }
            "gcloud" => {
                change_settings(|settings| {
                    settings.gcloud_project = None;
                    settings.gcloud_region = None;
                    settings.providers.remove("gcloud");
                })?;
            }
            "docker" => super::docker::disconnect()?,
            "colab" => super::colab::disconnect()?,
            "aws" => {
                let _mutation = AWS_LIST.mutation();
                aws_screen::close(None);
                change_settings(|settings| {
                    settings.aws_profile = None;
                    settings.aws_region = None;
                })?;
            }
            other if super::sandbox::KEYED.contains(&other) => super::sandbox::disconnect(other)?,
            _ => return Err("Unknown cloud provider.".into()),
        }
        let _ = app.emit("vm-changed", serde_json::json!({}));
        Ok(connections())
    })
    .await
}
/// The images new InstaBox machines can start from, for Settings → Cloud.
#[tauri::command]
pub async fn cloud_instabox_images() -> Result<super::instabox::Images> {
    crate::blocking(super::instabox::images).await
}
/// Choose the image (`template:<id>` or `snapshot:<id>` from `cloud_instabox_images`).
#[tauri::command]
pub async fn cloud_instabox_set_image(image: String) -> Result<super::instabox::Images> {
    crate::blocking(move || super::instabox::set_image(&image)).await
}
/// The regions and sizes new DigitalOcean droplets can use, for Settings → Cloud.
#[tauri::command]
pub async fn cloud_digitalocean_catalog() -> Result<Value> {
    crate::blocking(|| block(super::digitalocean::catalog())).await
}
/// Save the region and size new DigitalOcean droplets use, from Settings → Cloud.
#[tauri::command]
pub async fn cloud_digitalocean_set_options(region: Option<String>, size: Option<String>) -> Result<Vec<Connection>> {
    crate::blocking(move || {
        super::digitalocean::set_options(region, size)?;
        Ok(connections())
    })
    .await
}
/// Start the one-click Google sign-in for Colab; progress arrives as `colab-sign-in` events,
/// each carrying the returned attempt `id`.
#[tauri::command]
pub async fn cloud_colab_sign_in_start(app: AppHandle, oauth_config_path: Option<String>, auth_mode: Option<String>) -> Result<super::colab::SignInStarted> {
    let options = super::colab::SignInOptions { oauth_config_path: oauth_config_path.map(|p| p.trim().to_string()).filter(|p| !p.is_empty()), auth_mode };
    super::colab::sign_in_start(app, options)
}
/// The sign-in in progress (its `id`, `state`, sign-in `url` and `message`), or null.
#[tauri::command]
pub async fn cloud_colab_sign_in_status() -> Result<Option<super::colab::SignInStatus>> {
    Ok(super::colab::sign_in_status())
}
#[tauri::command]
pub async fn cloud_colab_sign_in_cancel() -> Result<()> {
    super::colab::sign_in_cancel();
    Ok(())
}
/// Colab's options and installed tools; local only, so it answers at once.
#[tauri::command]
pub async fn cloud_colab_config() -> Result<super::colab::ColabConfig> {
    crate::blocking(|| Ok(super::colab::config())).await
}
/// The account's compute-unit balance and hourly rate (asks Colab; may take a moment).
#[tauri::command]
pub async fn cloud_colab_usage() -> Result<super::colab::ColabUsage> {
    crate::blocking(super::colab::usage_summary).await
}
/// Save Colab options: `accelerator`, `highMem`, `nativeTools`, `colabMcp`, each optional and top level.
#[tauri::command]
pub async fn cloud_colab_set_config(
    app: AppHandle,
    accelerator: Option<String>,
    high_mem: Option<bool>,
    native_tools: Option<bool>,
    colab_mcp: Option<bool>,
) -> Result<super::colab::ColabConfig> {
    let options = colab_config_patch(accelerator, high_mem, native_tools, colab_mcp);
    crate::blocking(move || {
        let config = super::colab::update_config(&options)?;
        let _ = app.emit("vm-changed", serde_json::json!({}));
        Ok(config)
    })
    .await
}
/// The `update_config` patch holding only the options the caller gave.
fn colab_config_patch(accelerator: Option<String>, high_mem: Option<bool>, native_tools: Option<bool>, colab_mcp: Option<bool>) -> Value {
    let mut map = serde_json::Map::new();
    if let Some(value) = accelerator {
        map.insert("accelerator".into(), Value::String(value));
    }
    for (key, value) in [("highMem", high_mem), ("nativeTools", native_tools), ("colabMcp", colab_mcp)] {
        if let Some(value) = value {
            map.insert(key.into(), Value::Bool(value));
        }
    }
    Value::Object(map)
}
/// Actions on a thread's Colab runtime from its status indicator.
const RUNTIME_ACTIONS: [&str; 4] = ["open_browser", "restart_kernel", "stop", "dismiss"];
/// A thread ID from the webview: short, printable.
fn thread_id(session_id: &str) -> Result<String> {
    let id = session_id.trim();
    if id.is_empty() || id.len() > 200 || id.chars().any(char::is_control) {
        return Err("Unknown conversation.".into());
    }
    Ok(id.to_string())
}
const NOT_SHOWN: &str = "That Colab runtime is not shown in this thread.";
/// The checked (session, endpoint, action) of a runtime action. `dismiss` also takes a
/// pending entry's ID (`colab:pending-<n>`); the others need a real endpoint.
fn runtime_request(session_id: &str, endpoint: &str, action: &str) -> Result<(String, String, String)> {
    let session_id = thread_id(session_id)?;
    if !RUNTIME_ACTIONS.contains(&action) {
        return Err("Unknown Colab runtime action.".into());
    }
    let key = endpoint.trim();
    let endpoint = if action == "dismiss" {
        let plain = key.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'));
        if key.is_empty() || key.len() > 220 || !plain {
            return Err("Unknown Colab runtime.".into());
        }
        key.to_string()
    } else {
        let bare = key.strip_prefix("colab:").unwrap_or(key);
        if !super::valid_native(bare) || key.starts_with("colab:pending-") {
            return Err("Unknown Colab runtime.".into());
        }
        bare.to_string()
    };
    Ok((session_id, endpoint, action.to_string()))
}
/// The thread's live Colab runtimes. Local and instant unless `refresh` is true, which asks
/// Colab which runtimes still exist and updates hardware (and sends `colab-runtime`).
#[tauri::command]
pub async fn cloud_colab_thread_runtimes(app: AppHandle, session_id: String, refresh: Option<bool>) -> Result<Vec<ColabThreadRuntime>> {
    let session_id = thread_id(&session_id)?;
    crate::blocking(move || {
        if refresh != Some(true) {
            return Ok(activity::list_for_session(&app, &session_id));
        }
        if !super::colab::is_connected() {
            return Ok(activity::emit(&app, &session_id));
        }
        let colab = super::colab::Colab::connected()?;
        // Asked for before the list: a runtime created while it was on its way is kept.
        let fetched_at = activity::now_ms();
        let live = colab.records()?;
        Ok(activity::reconcile_live(&app, &session_id, &live, fetched_at))
    })
    .await
}
/// `open_browser`, `restart_kernel`, `stop` or `dismiss` on one of the thread's runtimes;
/// answers with the thread's updated list.
#[tauri::command]
pub async fn cloud_colab_runtime_action(app: AppHandle, session_id: String, endpoint: String, action: String) -> Result<Vec<ColabThreadRuntime>> {
    let (session_id, endpoint, action) = runtime_request(&session_id, &endpoint, &action)?;
    if action != "dismiss" && action != "open_browser" {
        // Only a runtime this thread shows: an arbitrary endpoint must not become an entry.
        let (app, session_id, endpoint) = (app.clone(), session_id.clone(), endpoint.clone());
        if !crate::blocking(move || Ok(activity::shows(&app, &session_id, &endpoint))).await? {
            return Err(NOT_SHOWN.into());
        }
    }
    crate::blocking(move || match action.as_str() {
        "open_browser" => {
            // Resolve the live runtime at click time: the widget may still show a runtime
            // that expired or was replaced while the local sessions file moved on.
            let list = activity::list_for_session(&app, &session_id);
            if !list.iter().any(|r| r.endpoint == endpoint) {
                return Err(NOT_SHOWN.into());
            }
            let Some(target) = activity::live_open_endpoint(&list, &endpoint) else {
                activity::emit(&app, &session_id);
                return Err("That Colab runtime is no longer live. Create a new runtime first.".into());
            };
            super::http::block(crate::open_external_url(super::colab::browser_url(&target)))?;
            Ok(activity::list_for_session(&app, &session_id))
        }
        "dismiss" => activity::dismiss(&app, &session_id, &endpoint),
        "restart_kernel" => {
            let colab = super::colab::Colab::connected()?;
            // A failed restart is reported to the caller; the runtime reads `error` only
            // when Colab says it is gone, so a live (billing) runtime is never dismissable.
            let restarting = activity::begin_busy(&app, &session_id, &endpoint, "restarting", "Restarting kernel…");
            let restarted = colab.restart_kernel(&endpoint);
            restarting.finish(&restarted);
            restarted?;
            Ok(activity::list_for_session(&app, &session_id))
        }
        _ => stop_runtime(&app, &session_id, &endpoint),
    })
    .await
}
/// Releases a thread's runtime. A Colab Cloud Agent's own runtime is stopped only between
/// runs, and its task then reads as stopped.
fn stop_runtime(app: &AppHandle, session_id: &str, endpoint: &str) -> Result<Vec<ColabThreadRuntime>> {
    crate::cloud_agents::tasks::ensure_colab_runtime_free(app, endpoint)?;
    let colab = super::colab::Colab::connected()?;
    let stopping = activity::begin_busy(app, session_id, endpoint, "stopping", "Releasing runtime…");
    if let Err(error) = super::sandbox::Sandbox::power(&colab, endpoint, "stop") {
        stopping.finish::<()>(&Err(error.clone()));
        return Err(error);
    }
    // Releasing also marks this (and any other) idle Colab task on the runtime stopped.
    // `released` already sent `colab-runtime` to every thread that showed it.
    stopping.released();
    let _ = app.emit("vm-changed", serde_json::json!({}));
    Ok(activity::list_for_session(app, session_id))
}
/// Install Google's Colab CLI with uv (`uv tool install google-colab-cli==<pinned>`).
#[tauri::command]
pub async fn cloud_colab_install_cli() -> Result<super::colab::ColabConfig> {
    crate::blocking(super::colab::install_cli).await
}
/// Install uv itself with Homebrew (`brew install uv`), for colab-mcp, when `uvx` is missing.
#[tauri::command]
pub async fn cloud_colab_uv_install() -> Result<super::colab::UvInstall> {
    crate::blocking(super::colab::uv_install).await
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Machines {
    pub machines: Vec<Machine>,
    /// Providers that could not be listed, with why.
    pub errors: Vec<String>,
}

pub(crate) const LIST_TIMEOUT: Duration = Duration::from_secs(20);
const LIST_PROVIDERS: &[&str] = &[
    "daytona", "cloudflare", "aws", "agentcore", "gcloud", "docker", "digitalocean", "vultr",
    "hetzner", "runpod", "e2b", "modal", "vercel", "codesandbox", "runloop", "blaxel", "tensorlake",
    "freestyle", "boat", "instabox", "colab",
];
static LIST_SLOTS: [ListSlot; LIST_PROVIDERS.len()] = [const { ListSlot::new() }; LIST_PROVIDERS.len()];

/// One concurrent blocking list per source, even when a caller stops waiting. The provider's
/// own request or process timeouts still govern work that has already started.
pub(crate) struct ListSlot(tokio::sync::Semaphore);

impl ListSlot {
    pub(crate) const fn new() -> Self {
        Self(tokio::sync::Semaphore::const_new(1))
    }

    pub(crate) async fn run<T: Send + 'static>(
        &'static self,
        source: &'static str,
        limit: Duration,
        work: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        use tokio::time::{timeout_at, Instant};

        let deadline = Instant::now() + limit;
        let timed_out = move || format!("{source}: timed out listing machines.");
        let Ok(Ok(permit)) = timeout_at(deadline, self.0.acquire()).await else {
            return Err(timed_out());
        };
        let mut task = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            if Instant::now() >= deadline {
                return Err(timed_out());
            }
            work()
        });
        match timeout_at(deadline, &mut task).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(format!("{source}: could not list machines.")),
            Err(_) => {
                task.abort(); // Cancel work still queued on the blocking pool.
                Err(timed_out())
            }
        }
    }
}

// These providers can succeed after the caller's listing deadline. Retain only late
// successes briefly so a refresh can retrieve them without rerunning the slow request.
const LATE_LIST_TTL: Duration = Duration::from_secs(5);
const LATE_LIST_CONCURRENCY: usize = 2;
static AWS_LIST: LateListSlot = LateListSlot::new();
static CLOUDFLARE_LIST: LateListSlot = LateListSlot::new();

struct LateListSlot {
    state: Mutex<LateListState>,
    permits: Semaphore,
}

struct LateListState {
    generation: u64,
    mutations: usize,
    job: Option<LateListJob>,
}

type LateListResult = watch::Receiver<Option<(Instant, Result<Vec<Machine>>)>>;

struct LateListJob {
    deadline: Instant,
    result: LateListResult,
}

struct ListMutation<'a>(&'a LateListSlot);

impl Drop for ListMutation<'_> {
    fn drop(&mut self) {
        let Self(slot) = self;
        slot.state.lock().unwrap().mutations -= 1;
    }
}

impl LateListSlot {
    const fn new() -> Self {
        Self {
            state: Mutex::new(LateListState { generation: 0, mutations: 0, job: None }),
            permits: Semaphore::const_new(LATE_LIST_CONCURRENCY),
        }
    }

    fn mutation(&self) -> ListMutation<'_> {
        let mut state = self.state.lock().unwrap();
        state.generation += 1;
        state.mutations += 1;
        // Detach the obsolete result while its blocking job still holds a permit.
        state.job = None;
        ListMutation(self)
    }

    async fn run(
        &'static self,
        source: &'static str,
        limit: Duration,
        work: impl FnOnce() -> Result<Vec<Machine>> + Send + 'static,
    ) -> Result<Vec<Machine>> {
        let deadline = Instant::now() + limit;
        let timed_out = || format!("{source}: timed out listing machines.");
        let changed = || format!("{source}: machines or connection changed. Refresh to list machines again.");
        let (generation, mut result) = {
            let mut state = self.state.lock().unwrap();
            if state.mutations != 0 {
                return Err(changed());
            }
            let pending = if let Some(job) = &state.job {
                // Check closure before reading the snapshot so we cannot miss a final publish.
                let open = job.result.has_changed().is_ok();
                let snapshot = job.result.borrow();
                if let Some((finished, Ok(machines))) = &*snapshot {
                    if *finished >= job.deadline && finished.elapsed() < LATE_LIST_TTL {
                        return Ok(machines.clone());
                    }
                }
                // A closed channel also covers a panicked or cancelled blocking job.
                (open && snapshot.is_none()).then(|| job.result.clone())
            } else {
                None
            };
            let result = match pending {
                Some(result) => result,
                None => self.start(&mut state, source, deadline, work)?,
            };
            (state.generation, result)
        };
        let response = match timeout_at(deadline, result.wait_for(Option::is_some)).await {
            Ok(Ok(snapshot)) => snapshot.as_ref().unwrap().1.clone(),
            Ok(Err(_)) => Err(format!("{source}: could not list machines.")),
            Err(_) => Err(timed_out()),
        };
        if self.state.lock().unwrap().generation != generation {
            return Err(changed());
        }
        response
    }

    fn start(
        &'static self,
        state: &mut LateListState,
        source: &str,
        deadline: Instant,
        work: impl FnOnce() -> Result<Vec<Machine>> + Send + 'static,
    ) -> Result<LateListResult> {
        let permit = self.permits.try_acquire().map_err(|_| {
            format!("{source}: previous listings are still running. Refresh to try again.")
        })?;
        let (send, result) = watch::channel(None);
        let generation = state.generation;
        state.job = Some(LateListJob { deadline, result: result.clone() });
        tokio::task::spawn_blocking(move || {
            if Instant::now() < deadline && self.state.lock().unwrap().generation == generation {
                let result = work();
                let finished = Instant::now();
                let state = self.state.lock().unwrap();
                drop(permit);
                if state.generation == generation {
                    send.send_replace(Some((finished, result)));
                }
            }
        });
        Ok(result)
    }
}

fn list_provider(provider: &str) -> Result<Vec<Machine>> {
    if provider == "boat" {
        // boat reads its saved, account-bound connection; an unconnected boat lists nothing.
        return super::boat::list_connected();
    }
    if provider == "aws" {
        // Include Windows desktops as well as the Linux machines available to cloud agents.
        return Aws::connected().map_or_else(|_| Ok(Vec::new()), |aws| aws.list());
    }
    if provider == "agentcore" {
        // AgentCore may not be offered in every region or account; suppress ordinary refusals.
        return Ok(Aws::connected().and_then(|aws| aws.interpreter_list()).unwrap_or_default());
    }
    // Google Cloud is also a deploy-only connection; require a cloud-agent zone to list VMs.
    if provider == "gcloud" && !super::settings().providers.get("gcloud").is_some_and(|o| o.contains_key("zone")) {
        return Ok(Vec::new());
    }
    match super::sandbox::connected(provider) {
        Ok(sandbox) => sandbox.list(),
        Err(_) => Ok(Vec::new()),
    }
}

async fn collect_machines(lists: impl IntoIterator<Item = impl Future<Output = Result<Vec<Machine>>>>) -> Machines {
    let mut result = Machines { machines: Vec::new(), errors: Vec::new() };
    for list in futures_util::future::join_all(lists).await {
        match list {
            Ok(list) => result.machines.extend(list),
            Err(error) => result.errors.push(error),
        }
    }
    result
}

/// List connected providers in parallel, keeping the display order independent of reply timing.
pub async fn machines() -> Machines {
    let lists = LIST_PROVIDERS.iter().zip(&LIST_SLOTS).map(|(&provider, slot)| async move {
        let work = move || list_provider(provider);
        match provider {
            "aws" => AWS_LIST.run(provider, LIST_TIMEOUT, work).await,
            "cloudflare" => CLOUDFLARE_LIST.run(provider, LIST_TIMEOUT, work).await,
            _ => slot.run(provider, LIST_TIMEOUT, work).await,
        }
    });
    collect_machines(lists).await
}

#[tauri::command]
pub async fn cloud_machines() -> Result<Machines> {
    Ok(machines().await)
}
pub fn create(provider: &str, name: &str) -> Result<Machine> {
    match provider {
        "daytona" => block(Daytona::connected()?.create(name)),
        "cloudflare" => {
            let _mutation = CLOUDFLARE_LIST.mutation();
            let machine = block(Cloudflare::connected()?.create(name))?;
            change_settings(|settings| {
                if !settings.cloudflare_sandboxes.iter().any(|n| n == name) {
                    settings.cloudflare_sandboxes.push(name.to_string());
                }
            })?;
            Ok(machine)
        }
        "aws-linux" | "aws-windows" => {
            let _mutation = AWS_LIST.mutation();
            let (machine, password) = Aws::connected()?.create(&provider[4..], name)?;
            let instance = machine.id.trim_start_matches("aws:").to_string();
            super::set_secret(&aws_screen::password_key(&instance), &password)?;
            Ok(machine)
        }
        "agentcore" => Aws::connected()?.interpreter_start(name),
        other => super::sandbox::connected(other)?.create(name),
    }
}
/// An AWS desktop's OS, from its tags.
fn aws_os(aws: &Aws, instance: &str) -> Result<String> {
    let found = aws.call(&["ec2", "describe-instances", "--instance-ids", instance], Duration::from_secs(60))?;
    let item = &found["Reservations"][0]["Instances"][0];
    if item.is_null() { return Err("AWS has no such instance.".into()); }
    Ok(Aws::machine(item).os)
}
pub fn power(id: &str, action: &str) -> Result<()> {
    match split(id) {
        Some(("daytona", native)) => block(Daytona::connected()?.power(native, action)),
        Some(("cloudflare", native)) => {
            let _mutation = CLOUDFLARE_LIST.mutation();
            block(Cloudflare::connected()?.power(native, action))?;
            if action == "delete" {
                change_settings(|settings| settings.cloudflare_sandboxes.retain(|n| n != native))?;
            }
            Ok(())
        }
        Some(("aws", native)) => {
            let _mutation = AWS_LIST.mutation();
            if action != "start" { aws_screen::close(Some(native)); }
            Aws::connected()?.power(native, action)?;
            if action == "delete" { super::remove_secret(&aws_screen::password_key(native)); }
            Ok(())
        }
        Some(("agentcore", native)) if matches!(action, "stop" | "delete") => Aws::connected()?.interpreter_stop(native),
        Some(("agentcore", _)) => Err("AgentCore sessions cannot be restarted; create a new one.".into()),
        Some((provider, native)) => super::sandbox::connected(provider)?.power(native, action),
        _ => Err("Unknown cloud machine.".into()),
    }
}
pub fn exec(id: &str, command: &str, timeout: Duration) -> Result<(Option<i32>, String)> {
    match split(id) {
        Some(("daytona", native)) => block(Daytona::connected()?.exec(native, command, timeout)),
        Some(("cloudflare", native)) => block(Cloudflare::connected()?.exec(native, command, timeout)),
        Some(("aws", native)) => { let aws = Aws::connected()?; let windows = aws_os(&aws, native)? == "windows"; aws.exec(native, windows, command, timeout) }
        Some(("agentcore", native)) => { let aws = Aws::connected()?; let credentials = aws.credentials()?; block(aws.interpreter_exec(native, command, &credentials, None)) }
        Some((provider, native)) => super::sandbox::connected(provider)?
            .exec(native, command, timeout)
            .map_err(|error| error.strip_prefix(super::colab::MACHINE_GONE).unwrap_or(&error).to_string()),
        _ => Err("Unknown cloud machine.".into()),
    }
}
pub fn screenshot(id: &str) -> Result<crate::vm::screen::Shot> {
    match split(id) {
        Some(("daytona", native)) => block(Daytona::connected()?.screenshot(native)),
        Some(("aws", native)) => { let aws = Aws::connected()?; let os = aws_os(&aws, native)?; aws_screen::screenshot(&aws, native, &os) }
        _ => Err("This machine has no screen.".into()),
    }
}
pub fn act(id: &str, action: &crate::vm::screen::Action) -> Result<String> {
    match split(id) {
        Some(("daytona", native)) => block(Daytona::connected()?.act(native, action)),
        Some(("aws", native)) => { let aws = Aws::connected()?; let os = aws_os(&aws, native)?; aws_screen::act(&aws, native, &os, action) }
        _ => Err("This machine has no screen.".into()),
    }
}
#[tauri::command]
pub async fn cloud_create(app: AppHandle, provider: String, name: String) -> Result<Machine> {
    crate::blocking(move || {
        let machine = create(&provider, &name)?;
        let _ = app.emit("vm-changed", serde_json::json!({}));
        Ok(machine)
    })
    .await
}
#[tauri::command]
pub async fn cloud_power(app: AppHandle, id: String, action: String) -> Result<()> {
    crate::blocking(move || {
        let released = colab_release(&id, &action);
        if let Some(native) = released {
            crate::cloud_agents::tasks::ensure_colab_runtime_free(&app, native)?;
        }
        power(&id, &action)?;
        // A Colab runtime stopped from the VM panel or Settings leaves every thread's indicator.
        if let Some(native) = released {
            activity::released(&app, native);
        }
        let _ = app.emit("vm-changed", serde_json::json!({}));
        Ok(())
    })
    .await
}
/// The endpoint a power action releases, when it stops or deletes a Colab runtime.
fn colab_release<'a>(id: &'a str, action: &str) -> Option<&'a str> {
    split(id).filter(|(provider, _)| *provider == super::colab::PROVIDER && matches!(action, "stop" | "delete")).map(|(_, native)| native)
}
#[tauri::command]
pub async fn cloud_frame(id: String) -> Result<Response> {
    crate::blocking(move || Ok(Response::new(screenshot(&id)?.jpeg))).await
}
#[tauri::command]
pub async fn cloud_input(id: String, input: Value) -> Result<String> {
    let action = crate::vm::tools::action(&input)?;
    crate::blocking(move || act(&id, &action)).await
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::http::mock;

    #[tokio::test]
    async fn machine_list_returns_healthy_providers_in_order_when_one_stalls() {
        static SLOW: ListSlot = ListSlot::new();
        static FIRST: ListSlot = ListSlot::new();
        static FAILING: ListSlot = ListSlot::new();
        static LAST: ListSlot = ListSlot::new();
        type Work = Box<dyn FnOnce() -> Result<Vec<Machine>> + Send>;
        let (release_slow, hold_slow) = std::sync::mpsc::channel();
        let (last_finished, wait_for_last) = std::sync::mpsc::channel();
        let machine = |provider: &str| Machine {
            id: format!("{provider}:machine"),
            name: "machine".into(),
            provider: provider.into(),
            state: "running".into(),
            detail: String::new(),
            os: "linux".into(),
            desktop: false,
        };
        // Generous under a loaded test runner: only the slow provider, held far longer, times out.
        let limit = Duration::from_secs(2);
        let jobs: [(&str, &ListSlot, Work); 4] = [
            ("slow", &SLOW, Box::new(move || {
                let _ = hold_slow.recv_timeout(Duration::from_secs(20));
                Ok(vec![machine("slow")])
            })),
            ("first", &FIRST, Box::new(move || {
                wait_for_last.recv_timeout(Duration::from_secs(10)).unwrap();
                Ok(vec![machine("first")])
            })),
            ("failing", &FAILING, Box::new(|| Err("failed provider".into()))),
            ("last", &LAST, Box::new(move || {
                last_finished.send(()).unwrap();
                Ok(vec![machine("last")])
            })),
        ];
        let result = collect_machines(jobs.into_iter().map(|(source, slot, work)| slot.run(source, limit, work))).await;
        assert_eq!(result.machines.iter().map(|m| m.provider.as_str()).collect::<Vec<_>>(), ["first", "last"]);
        assert_eq!(result.errors, ["slow: timed out listing machines.", "failed provider"]);
        let retry = SLOW.run("slow", limit, || -> Result<()> { panic!("the slow provider is still running") }).await;
        assert_eq!(retry.unwrap_err(), "slow: timed out listing machines.");
        assert!(release_slow.send(()).is_ok(), "listing returned before the slow provider finished");
    }

    #[tokio::test(start_paused = true)]
    async fn machine_list_refreshes_share_a_late_success() {
        static SLOT: LateListSlot = LateListSlot::new();
        let (started, wait_started) = tokio::sync::oneshot::channel();
        let (release, wait_release) = std::sync::mpsc::channel();
        let initial = tokio::spawn(SLOT.run("aws", Duration::from_millis(100), move || {
            started.send(()).unwrap();
            wait_release.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(vec![test_machine("aws:old")])
        }));
        wait_started.await.unwrap();
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_eq!(
            initial.await.unwrap().unwrap_err(),
            "aws: timed out listing machines."
        );

        let unexpected = || panic!("concurrent refresh started a duplicate list");
        let mut first = Box::pin(SLOT.run("aws", Duration::from_secs(2), unexpected));
        let mut second = Box::pin(SLOT.run("aws", Duration::from_secs(2), unexpected));
        assert!(futures_util::poll!(&mut first).is_pending());
        assert!(futures_util::poll!(&mut second).is_pending());
        release.send(()).unwrap();
        let (first, second) = tokio::join!(first, second);
        assert_eq!(first.unwrap()[0].id, "aws:old");
        assert_eq!(second.unwrap()[0].id, "aws:old");
        assert_eq!(SLOT.run("aws", Duration::from_secs(2), unexpected).await.unwrap()[0].id, "aws:old");

        drop(SLOT.mutation());
        assert_eq!(
            SLOT.run("aws", Duration::from_secs(2), || Ok(vec![test_machine("aws:new")])).await.unwrap()[0].id,
            "aws:new",
        );
    }

    #[tokio::test]
    async fn machine_list_discards_a_job_that_overlaps_a_mutation() {
        static SLOT: LateListSlot = LateListSlot::new();
        let (started, wait_started) = tokio::sync::oneshot::channel();
        let (release, wait_release) = std::sync::mpsc::channel();
        let initial = tokio::spawn(SLOT.run("cloudflare", Duration::from_secs(2), move || {
            started.send(()).unwrap();
            wait_release.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(vec![test_machine("cloudflare:old")])
        }));
        wait_started.await.unwrap();
        let mutation = SLOT.mutation();
        assert!(SLOT.run("cloudflare", Duration::from_secs(2), || panic!("listing during mutation")).await.is_err());
        drop(mutation);
        assert_eq!(
            SLOT.run("cloudflare", Duration::from_secs(2), || Ok(vec![test_machine("cloudflare:new")])).await.unwrap()[0].id,
            "cloudflare:new",
        );
        release.send(()).unwrap();
        assert!(initial.await.unwrap().is_err());
    }

    #[tokio::test]
    async fn machine_list_caps_pending_jobs_across_rapid_mutations() {
        static SLOT: LateListSlot = LateListSlot::new();
        let mut jobs = Vec::new();
        for _ in 0..2 {
            let (started, wait_started) = tokio::sync::oneshot::channel();
            let (release, wait_release) = std::sync::mpsc::channel();
            let job = tokio::spawn(SLOT.run("aws", Duration::from_secs(2), move || {
                started.send(()).unwrap();
                wait_release.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(vec![test_machine("aws:obsolete")])
            }));
            tokio::time::timeout(Duration::from_secs(2), wait_started).await.unwrap().unwrap();
            jobs.push((release, job));
            drop(SLOT.mutation());
        }

        for _ in 0..4 {
            drop(SLOT.mutation());
            let error = SLOT.run("aws", Duration::from_secs(2), || Ok(Vec::new())).await.unwrap_err();
            assert_eq!(error, "aws: previous listings are still running. Refresh to try again.");
        }

        let (release, job) = jobs.pop().unwrap();
        release.send(()).unwrap();
        assert!(job.await.unwrap().is_err());
        let machines = SLOT.run("aws", Duration::from_secs(2), || Ok(vec![test_machine("aws:latest")])).await.unwrap();
        assert_eq!(machines[0].id, "aws:latest");
        let (release, job) = jobs.pop().unwrap();
        release.send(()).unwrap();
        assert!(job.await.unwrap().is_err());
    }

    fn test_machine(id: &str) -> Machine {
        Machine {
            id: id.into(),
            name: "machine".into(),
            provider: id.split_once(':').unwrap().0.into(),
            state: "running".into(),
            detail: String::new(),
            os: "linux".into(),
            desktop: false,
        }
    }

    #[test]
    fn colab_runtime_actions_are_checked() {
        assert_eq!(runtime_request(" s1 ", "colab:abc-1", "stop").unwrap(), ("s1".into(), "abc-1".into(), "stop".into()));
        assert_eq!(runtime_request("s1", "abc-1", "restart_kernel").unwrap().1, "abc-1");
        assert_eq!(runtime_request("s1", "colab:pending-3", "dismiss").unwrap().1, "colab:pending-3");
        assert!(runtime_request("s1", "abc", "delete").unwrap_err().contains("action"));
        assert!(runtime_request("s1", "../etc", "stop").is_err());
        assert!(runtime_request("s1", "colab:pending-3", "open_browser").is_err(), "only dismiss takes a pending ID");
        assert!(runtime_request("s1", "a b", "dismiss").is_err());
        assert!(runtime_request("", "abc", "stop").is_err());
        assert!(runtime_request(&"x".repeat(201), "abc", "stop").is_err());
    }
    #[test]
    fn only_stopping_or_deleting_a_colab_runtime_releases_it() {
        assert_eq!(colab_release("colab:ep-1", "stop"), Some("ep-1"));
        assert_eq!(colab_release("colab:ep-1", "delete"), Some("ep-1"));
        assert_eq!(colab_release("colab:ep-1", "start"), None);
        assert_eq!(colab_release("e2b:box", "stop"), None);
        assert_eq!(colab_release("nonsense", "stop"), None);
    }
    #[test]
    fn colab_config_patch_holds_only_the_given_options() {
        assert_eq!(colab_config_patch(None, None, None, None), serde_json::json!({}));
        assert_eq!(
            colab_config_patch(Some("T4".into()), Some(true), None, Some(false)),
            serde_json::json!({"accelerator": "T4", "highMem": true, "colabMcp": false})
        );
        assert_eq!(colab_config_patch(None, None, Some(true), None), serde_json::json!({"nativeTools": true}));
    }
    #[test]
    fn validates_vercel_ids_and_never_stores_the_slug_as_an_id() {
        let ok = |p: Option<&str>, t: Option<&str>| vercel_ids(p.map(Into::into), t.map(Into::into));
        assert_eq!(ok(Some("prj_Ab12"), Some("team_x9")).unwrap(), (Some("prj_Ab12".into()), Some("team_x9".into())));
        assert_eq!(ok(None, None).unwrap(), (None, None));
        assert!(ok(Some("project"), None).is_err() && ok(Some("prj_"), None).is_err());
        assert!(ok(None, Some("acme")).is_err());
    }
    #[test]
    fn set_option_adds_replaces_and_clears() {
        let mut settings = super::super::Settings::default();
        set_option(&mut settings, "gcloud", "zone", Some("us-east1-b".into()));
        assert_eq!(settings.providers["gcloud"]["zone"], "us-east1-b");
        set_option(&mut settings, "gcloud", "zone", None);
        assert!(!settings.providers.contains_key("gcloud"));
    }

    #[tokio::test]
    async fn cloud_provider_test_refuses_unknown_providers() {
        assert!(cloud_provider_test("not-a-cloud".into()).await.is_err());
        let result = cloud_provider_test("agentcore".into()).await.unwrap();
        assert!(!result.ok);
        assert!(result.message.contains("can't run cloud agents"), "{}", result.message);
    }

    #[test]
    fn validates_netlify_project_ids() {
        let id = "12345678-1234-4234-8234-123456789abc";
        assert_eq!(netlify_site_id(Some(id.into())).unwrap(), Some(id.into()));
        assert_eq!(netlify_site_id(Some(id.replace('-', ""))).unwrap(), Some(id.into()));
        assert_eq!(netlify_site_id(None).unwrap(), None);
        for bad in ["project-name", "../other", "--auth=override", "", "not/a/uuid"] {
            assert!(netlify_site_id(Some(bad.into())).is_err());
        }
    }
    #[tokio::test]
    async fn verifies_netlify_account_and_selected_project() {
        let (base, seen) = mock::serve(|request, _| match (request.authorization.as_deref(), request.path.as_str()) {
            (Some("Bearer account"), "/api/v1/user") => (200, r#"{"id":"user-1","email":"private@example.test"}"#),
            (Some("Bearer project"), "/api/v1/sites/12345678-1234-4234-8234-123456789abc") => (200, r#"{"id":"12345678-1234-4234-8234-123456789abc"}"#),
            (Some("Bearer malformed"), _) => (200, r#"{}"#),
            _ => (401, r#"{"message":"Unauthorized"}"#),
        });
        let api = format!("{base}/api/v1");
        verify_netlify(&api, "account", None).await.unwrap();
        verify_netlify(&api, "project", Some("12345678-1234-4234-8234-123456789abc")).await.unwrap();
        assert!(verify_netlify(&api, "bad", None).await.is_err());
        assert!(verify_netlify(&api, "malformed", None).await.unwrap_err().contains("did not return"));
        assert!(seen.lock().unwrap().iter().all(|request| request.method == "GET"));
    }
    #[tokio::test]
    async fn verifies_railway_account_and_workspace_tokens() {
        let (base, seen) = mock::serve(|request, _| match request.authorization.as_deref() {
            Some("Bearer account") if request.body.contains("me {") => (200, r#"{"data":{"me":{"id":"u1"}}}"#),
            Some("Bearer workspace") if request.body.contains(r#""id":"ws-1""#) => (200, r#"{"data":{"workspace":{"id":"ws-1"}}}"#),
            Some("Bearer workspace") => (200, r#"{"data":{"workspace":null},"errors":[{"message":"Workspace not found"}]}"#),
            _ => (200, r#"{"data":null,"errors":[{"message":"Not Authorized"}]}"#),
        });
        let api = format!("{base}/graphql/v2");
        verify_railway(&api, "account", None).await.unwrap();
        verify_railway(&api, "workspace", Some("ws-1")).await.unwrap();
        assert!(verify_railway(&api, "workspace", None).await.unwrap_err().contains("workspace token with its workspace ID"));
        assert_eq!(verify_railway(&api, "workspace", Some("ws-2")).await.unwrap_err(), "Railway: Workspace not found");
        assert!(verify_railway(&api, "bad", Some("ws-1")).await.unwrap_err().contains("refused the token"));
        let seen = seen.lock().unwrap();
        assert!(seen.iter().all(|r| r.method == "POST" && r.path == "/graphql/v2"));
    }
}
