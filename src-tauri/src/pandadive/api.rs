//! Bambooed's PandaDive endpoints: `POST /v1/pandadive/step` and `GET /v1/pandadive/quota`,
//! with the saved Bambooed key (`bambooed::key`, never logged or sent to the webview).
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

const STEP_PATH: &str = "/v1/pandadive/step";
const QUOTA_PATH: &str = "/v1/pandadive/quota";
pub(crate) const QUOTA_TIMEOUT: Duration = Duration::from_secs(15);
/// The allowance code Bambooed sends with 429 when the month's steps and credit are spent.
const LIMIT_CODE: &str = "pandadive_limit_reached";

/// The Super Fast side of the quota.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct FastQuota {
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub metered: bool,
    #[serde(default)]
    pub monthly_limit: u64,
    #[serde(default)]
    pub monthly_used: u64,
    #[serde(default)]
    pub monthly_remaining: u64,
    #[serde(default)]
    pub max_steps_per_task: u64,
    #[serde(default)]
    pub price_per_step_usd: f64,
    #[serde(default)]
    pub gpu_cap_reached: bool,
}

/// `GET /v1/pandadive/quota` and each step's `quota`, camelCase for Settings.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct Quota {
    #[serde(default)]
    pub plan: String,
    #[serde(default)]
    pub metered: bool,
    #[serde(default)]
    pub monthly_limit: u64,
    #[serde(default)]
    pub monthly_used: u64,
    #[serde(default)]
    pub monthly_remaining: u64,
    #[serde(default)]
    pub price_per_step_usd: f64,
    #[serde(default)]
    pub credits_usd: f64,
    #[serde(default)]
    pub gpu_cap_reached: bool,
    #[serde(default)]
    pub fast: FastQuota,
}

impl Quota {
    pub(crate) fn read(value: &Value) -> Option<Self> {
        let mut quota: Self = serde_json::from_value(value.clone()).ok()?;
        quota.plan = crate::bambooed::clean(&quota.plan, 40);
        Some(quota)
    }

    /// "312 of 1800 PandaDive steps used this month" (Super Fast's own count when `fast`).
    pub(crate) fn summary(&self, fast: bool) -> String {
        let (used, limit, metered, price) = if fast {
            (self.fast.monthly_used, self.fast.monthly_limit, self.fast.metered, self.fast.price_per_step_usd)
        } else {
            (self.monthly_used, self.monthly_limit, self.metered, self.price_per_step_usd)
        };
        let name = if fast { "Super Fast" } else { "PandaDive" };
        let mut text = format!("{used} of {limit} {name} steps used this month");
        if metered {
            text += &format!("; allowance used, steps now cost ${price:.3} from credit (${:.2} left)", self.credits_usd);
        }
        text
    }
}

/// Why a step failed: the month's allowance (and credit) is spent, or anything else.
#[derive(Debug, PartialEq)]
pub(crate) enum StepError {
    Limit(String),
    Retry(String),
    /// Refused for a reason calling again won't fix (key, plan or request): the run ends.
    Fatal(String),
    Other(String),
}

impl StepError {
    pub(crate) fn message(&self) -> &str {
        match self {
            Self::Limit(m) | Self::Retry(m) | Self::Fatal(m) | Self::Other(m) => m,
        }
    }
}

/// A failed reply as a [`StepError`]: 429 with `pandadive_limit_reached` is the allowance;
/// other 429s and 503s are worth one more try after a short wait.
pub(crate) fn step_error(status: u16, body: Option<&Value>) -> StepError {
    let message = crate::bambooed::error_message(status, body);
    let code = body.and_then(|b| b["error"]["code"].as_str());
    match (status, code) {
        (429, Some(LIMIT_CODE)) => StepError::Limit(format!("PandaDive allowance used up: {message}")),
        (429 | 503, _) => StepError::Retry(if status == 503 { "Bambooed PandaDive is busy or not available right now. Try again shortly.".into() } else { message }),
        (400..500, _) => StepError::Fatal(message),
        _ => StepError::Other(message),
    }
}

/// One step. `body` is the request; the reply is the parsed JSON.
pub(crate) async fn step(base: &str, key: &str, body: &Value, timeout: Duration) -> Result<Value, StepError> {
    let (status, parsed) = crate::bambooed::exchange(base, key, STEP_PATH, Some(body), timeout).await.map_err(StepError::Other)?;
    if (200..300).contains(&status) {
        return parsed.filter(Value::is_object).ok_or_else(|| StepError::Other("Bambooed returned an unreadable PandaDive step.".into()));
    }
    Err(step_error(status, parsed.as_ref()))
}

pub(crate) async fn quota(base: &str, key: &str) -> Result<Quota, String> {
    let (status, parsed) = crate::bambooed::exchange(base, key, QUOTA_PATH, None, QUOTA_TIMEOUT).await?;
    if !(200..300).contains(&status) {
        return Err(crate::bambooed::error_message(status, parsed.as_ref()));
    }
    parsed.as_ref().and_then(Quota::read).ok_or_else(|| "Bambooed returned an unreadable PandaDive quota.".into())
}
