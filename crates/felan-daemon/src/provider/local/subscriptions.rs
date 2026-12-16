use super::{Result, ServicePort, fail};
use async_trait::async_trait;
use felan_auth::host::subscription::{ModelRuntime, UsageCache, UsageHttp, UsageResult};
use felan_engine::prompt::trim;
use felan_extension::{Extension, Init, hooks::AfterProviderResponse, services};
use felan_protocol::{
    HostSubscriptions as HostSubscriptionsResult, SubscriptionProvider, SubscriptionUsage,
    SubscriptionUsageError, SubscriptionUsageErrorCode, SubscriptionUsageWindow,
};
use felan_runtime::{AgentRuntime, CancellationToken, FileReadOptions, StorageScope};
use indexmap::IndexMap;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use time::OffsetDateTime;
use tokio::{task::JoinHandle, time::Instant};

const USAGE_FILE: &str = "claude-code-usage.json";
const MAX_STORED_BYTES: usize = 64 * 1024;
const MAX_LABEL_BYTES: usize = 128;
const MAX_WINDOWS: usize = 16;
const PERSIST_INTERVAL: Duration = Duration::from_secs(30);
const CLAUDE_CODE: &str = "claude-code";
const CLAUDE_PLAN: &str = "Claude Plan";
const PLANS: [(SubscriptionProvider, &str, &str); 3] = [
    (SubscriptionProvider::Anthropic, "anthropic", CLAUDE_PLAN),
    (SubscriptionProvider::Codex, "openai-codex", "Codex Plan"),
    (SubscriptionProvider::Xai, "xai", "Grok Plan"),
];

fn now_ms() -> u64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).max(0) as u64
}

pub(super) fn model_usage(result: UsageResult) -> services::SubscriptionUsage {
    use services::{SubscriptionErrorCode as Code, SubscriptionUsage as Usage};
    match result {
        UsageResult::Success(data) => Usage::Data(data),
        UsageResult::Failure {
            code,
            http_status,
            retry_after_ms,
        } => Usage::Error {
            code: match code {
                "NO_CREDENTIALS" => Code::NoCredentials,
                "COMPANION_UNAVAILABLE" => Code::CompanionUnavailable,
                "HTTP_ERROR" => Code::HttpError,
                _ => Code::FetchFailed,
            },
            http_status,
            retry_after_ms,
        },
    }
}

pub(super) struct HostSubscriptions {
    models: Arc<dyn ModelRuntime>,
    http: Arc<dyn UsageHttp>,
    cache: Arc<UsageCache>,
    claude_code: Arc<ClaudeCodeUsage>,
}

impl HostSubscriptions {
    pub(super) fn new(
        models: Arc<dyn ModelRuntime>,
        http: Arc<dyn UsageHttp>,
        cache: Arc<UsageCache>,
        claude_code: Arc<ClaudeCodeUsage>,
    ) -> Self {
        Self {
            models,
            http,
            cache,
            claude_code,
        }
    }

    async fn read(&self, now: impl Fn() -> u64) -> Result<HostSubscriptionsResult> {
        let mut plans = Vec::new();
        for plan in PLANS {
            if self
                .models
                .current_subscription(plan.1)
                .await
                .map_err(|e| fail(e.to_string()))?
            {
                plans.push(plan);
            }
        }
        let mut subscriptions = futures::future::join_all(plans.into_iter().map(
            |(provider, model_provider, label)| {
                let now = &now;
                async move {
                    let cached = self
                        .cache
                        .try_read(self.models.as_ref(), self.http.as_ref(), model_provider, "")
                        .await
                        .map_err(|e| fail(e.to_string()))?;
                    let at = now();
                    let windows = cached.success.as_ref().map_or_else(Vec::new, |(data, _)| {
                        project_windows(usage_windows(provider, data, at).iter(), at)
                    });
                    let error = match cached.result {
                        UsageResult::Success(_) => None,
                        UsageResult::Failure {
                            code, http_status, ..
                        } => Some(SubscriptionUsageError {
                            code: match code {
                                "NO_CREDENTIALS" => SubscriptionUsageErrorCode::NoCredentials,
                                "COMPANION_UNAVAILABLE" => {
                                    SubscriptionUsageErrorCode::CompanionUnavailable
                                }
                                "HTTP_ERROR" => SubscriptionUsageErrorCode::HttpError,
                                _ => SubscriptionUsageErrorCode::FetchFailed,
                            },
                            http_status: http_status
                                .filter(|s| (100..=599).contains(s))
                                .map(u64::from),
                        }),
                    };
                    Ok::<_, super::super::Error>(SubscriptionUsage {
                        provider,
                        model_provider: model_provider.into(),
                        label: label.into(),
                        windows,
                        updated_at: cached.success.map(|(_, at)| at),
                        error,
                    })
                }
            },
        ))
        .await
        .into_iter()
        .collect::<Result<Vec<_>>>()?;
        if let Some(snapshot) = &self.claude_code.state.lock().unwrap().snapshot {
            subscriptions.push(SubscriptionUsage {
                provider: SubscriptionProvider::Anthropic,
                model_provider: CLAUDE_CODE.into(),
                label: CLAUDE_PLAN.into(),
                windows: project_windows(snapshot.windows.iter(), now()),
                updated_at: snapshot.last_success_at,
                error: None,
            });
        }
        Ok(HostSubscriptionsResult { subscriptions })
    }
}

#[async_trait]
impl ServicePort for HostSubscriptions {
    async fn activate_host(&self, runtime: Arc<dyn AgentRuntime>) {
        self.claude_code.restore(runtime).await;
    }
    fn session_extension(&self) -> Option<Arc<dyn Extension>> {
        Some(self.claude_code.extension())
    }
    async fn drain(&self) -> Result<()> {
        self.claude_code.settle().await;
        Ok(())
    }
    async fn subscription_usage(
        &self,
        model: &felan_models::ModelReference,
        signal: &CancellationToken,
    ) -> Option<services::SubscriptionUsage> {
        let usage = self.cache.read(
            self.models.as_ref(),
            self.http.as_ref(),
            &model.provider,
            &model.id,
        );
        tokio::select! { biased; _ = signal.cancelled() => None, usage = usage => Some(model_usage(usage.result)) }
    }
    async fn call(&self, operation: &str, _: Value, signal: CancellationToken) -> Result<Value> {
        if operation != "read" {
            return Err(fail("Operation unavailable or rejected."));
        }
        if signal.is_cancelled() {
            return Err(fail("Operation cancelled."));
        }
        Ok(serde_json::to_value(self.read(now_ms).await?)?)
    }
}

#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct RateWindow {
    label: String,
    used_percent: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    reset_description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reset_at: Option<String>,
}

impl RateWindow {
    fn new(label: impl Into<String>, used_percent: f64) -> Self {
        Self {
            label: label.into(),
            used_percent: used_percent.clamp(0.0, 100.0),
            reset_description: None,
            reset_at: None,
        }
    }

    fn reset(mut self, millis: Option<i64>) -> Self {
        self.reset_at = millis.and_then(iso_date);
        self
    }
}

fn iso_date(millis: i64) -> Option<String> {
    if !(-8_640_000_000_000_000..=8_640_000_000_000_000).contains(&millis) {
        return None;
    }
    // Every 400 Gregorian years have the same calendar. Convert extended ISO years without changing time crate features.
    const ERA_MILLIS: i64 = 146_097 * 86_400_000;
    let date = OffsetDateTime::from_unix_timestamp_nanos(
        i128::from(millis.rem_euclid(ERA_MILLIS)) * 1_000_000,
    )
    .ok()?;
    let year = i64::from(date.year()) + 400 * millis.div_euclid(ERA_MILLIS);
    let year = if (0..=9999).contains(&year) {
        format!("{year:04}")
    } else {
        format!("{year:+07}")
    };
    Some(format!(
        "{year}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        u8::from(date.month()),
        date.day(),
        date.hour(),
        date.minute(),
        date.second(),
        date.millisecond()
    ))
}

fn date_ms(value: &str) -> Option<i64> {
    if value.starts_with(['+', '-'])
        && value.is_char_boundary(7)
        && value.as_bytes().get(7) == Some(&b'-')
    {
        let year = value[..7].parse::<i64>().ok()?;
        let regular = format!("{:04}{}", 2000 + year.rem_euclid(400), &value[7..]);
        return crate::projection::timestamp(&regular)
            .map(|ms| ms + (year.div_euclid(400) - 5) * 146_097 * 86_400_000)
            .filter(|ms| (-8_640_000_000_000_000..=8_640_000_000_000_000).contains(ms));
    }
    crate::projection::timestamp(value)
}

fn label(value: &Value) -> Option<&str> {
    value.as_str().map(trim).filter(|s| !s.is_empty())
}

fn percent(value: &Value) -> f64 {
    value.as_f64().filter(|n| n.is_finite()).unwrap_or_default()
}

fn project_windows<'a>(
    windows: impl Iterator<Item = &'a RateWindow>,
    now: u64,
) -> Vec<SubscriptionUsageWindow> {
    windows
        .filter_map(|w| {
            let reset = w.reset_at.as_deref().and_then(date_ms);
            if reset.is_some_and(|at| at <= now as i64) {
                return None;
            }
            let text: String = w
                .label
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            let text = trim(&text);
            let label = trim(&text[..text.floor_char_boundary(MAX_LABEL_BYTES.min(text.len()))]);
            (!label.is_empty()).then(|| SubscriptionUsageWindow {
                label: label.into(),
                used_percent: w.used_percent,
                reset_at: w.reset_at.clone(),
            })
        })
        .take(MAX_WINDOWS)
        .collect()
}

fn codex_windows(out: &mut Vec<RateWindow>, rate: &Value, prefix: Option<&str>, now: u64) {
    for (key, fallback) in [("primary_window", 10_800.0), ("secondary_window", 86_400.0)] {
        let window = &rate[key];
        if !window.is_object() {
            continue;
        }
        let seconds = window["limit_window_seconds"]
            .as_f64()
            .filter(|s| *s > 0.0)
            .unwrap_or(fallback);
        let hours = (seconds / 3600.0).round() as u64;
        let name = match hours {
            144.. => "Week".into(),
            24.. => "Day".into(),
            _ => format!("{hours}h"),
        };
        let name = if let Some(prefix) = prefix {
            format!("{prefix} {name}")
        } else {
            name
        };
        let reset = window["reset_at"]
            .as_f64()
            .filter(|s| *s > 0.0 && *s <= 8_640_000_000_000.0)
            .map(|s| (s * 1000.0) as i64)
            .or_else(|| {
                window["reset_after_seconds"]
                    .as_f64()
                    .filter(|s| *s > 0.0 && *s <= 8_000_000_000_000.0)
                    .map(|s| (now as f64 + s * 1000.0) as i64)
            });
        out.push(RateWindow::new(name, percent(&window["used_percent"])).reset(reset));
    }
}

fn usage_windows(provider: SubscriptionProvider, data: &Value, now: u64) -> Vec<RateWindow> {
    let mut windows = Vec::new();
    match provider {
        SubscriptionProvider::Codex | SubscriptionProvider::Openai => {
            codex_windows(&mut windows, &data["rate_limit"], None, now);
            if provider == SubscriptionProvider::Codex
                && let Some(entries) = data["additional_rate_limits"].as_array()
            {
                for entry in entries {
                    let prefix = label(&entry["limit_name"])
                        .or_else(|| label(&entry["metered_feature"]))
                        .unwrap_or("Additional");
                    codex_windows(&mut windows, &entry["rate_limit"], Some(prefix), now);
                }
            }
        }
        SubscriptionProvider::Anthropic => {
            for (key, name) in [("five_hour", "5h"), ("seven_day", "Week")] {
                let slot = &data[key];
                if let Some(used) = slot["utilization"].as_f64() {
                    windows.push(
                        RateWindow::new(name, used)
                            .reset(label(&slot["resets_at"]).and_then(date_ms)),
                    );
                }
            }
            let extra = &data["extra_usage"];
            if extra["is_enabled"] == true {
                let mut name = if percent(&data["five_hour"]["utilization"]) >= 99.0 {
                    "Extra [active]"
                } else {
                    "Extra [on]"
                }
                .to_owned();
                if let Some(used) = extra["used_credits"].as_f64() {
                    name.push_str(&format!(" ${:.2}", used / 100.0));
                    if let Some(limit) =
                        extra["monthly_limit"].as_f64().filter(|limit| *limit > 0.0)
                    {
                        name.push_str(&format!("/${:.2}", limit / 100.0));
                    }
                }
                windows.push(RateWindow::new(name, percent(&extra["utilization"])));
            }
        }
        SubscriptionProvider::Xai => {
            let config = &data["config"];
            let end = label(&config["currentPeriod"]["end"])
                .or_else(|| label(&config["billingPeriodEnd"]));
            windows.push(
                RateWindow::new("Week", percent(&config["creditUsagePercent"]))
                    .reset(end.and_then(date_ms)),
            );
        }
    }
    windows
}

#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeSnapshot {
    provider: &'static str,
    display_name: &'static str,
    windows: Vec<RateWindow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    extra_usage_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    five_hour_usage: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_success_at: Option<u64>,
}

fn reset_description(at: i64, now: u64) -> String {
    let remaining = at - now as i64;
    if remaining < 0 {
        return "now".into();
    }
    let minutes = remaining / 60_000;
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m}m"),
        (h @ 1..=23, 0) => format!("{h}h"),
        (h @ 1..=23, m) => format!("{h}h{m}m"),
        (h, _) if h % 24 == 0 => format!("{}d", h / 24),
        (h, _) => format!("{}d{}h", h / 24, h % 24),
    }
}

impl ClaudeSnapshot {
    fn from_headers(headers: &IndexMap<String, String>, now: u64) -> Option<Self> {
        const PREFIX: &str = "anthropic-ratelimit-unified-";
        let headers: IndexMap<_, _> = headers
            .iter()
            .filter_map(|(key, value)| {
                Some((
                    key.to_ascii_lowercase().strip_prefix(PREFIX)?.to_owned(),
                    value.as_str(),
                ))
            })
            .collect();
        let number = |name: &str| {
            trim(headers.get(name)?)
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
        };
        let mut windows = Vec::new();
        let mut five_hour = 0.0;
        for (key, name) in [("5h", "5h"), ("7d", "Week")] {
            let Some(utilization) = number(&format!("{key}-utilization")) else {
                continue;
            };
            let utilization = ((utilization * 100.0).clamp(0.0, 100.0) * 100.0).round() / 100.0;
            if key == "5h" {
                five_hour = utilization;
            }
            let reset = number(&format!("{key}-reset"))
                .filter(|n| *n > 0.0)
                .map(|n| (n * 1000.0) as i64);
            let mut window = RateWindow::new(name, utilization).reset(reset);
            if window.reset_at.is_some()
                && let Some(reset) = reset
            {
                window.reset_description = Some(reset_description(reset, now));
            }
            windows.push(window);
        }
        let extra = matches!(
            headers.get("overage-status"),
            Some(&"allowed" | &"allowed_warning")
        );
        if extra {
            let active = headers.get("status") == Some(&"rejected");
            let mut window = RateWindow::new(
                if active {
                    "Extra [active]"
                } else {
                    "Extra [on]"
                },
                0.0,
            );
            window.reset_description = active.then(|| "__ACTIVE__".into());
            windows.push(window);
        }
        (!windows.is_empty()).then_some(Self {
            provider: "anthropic",
            display_name: CLAUDE_PLAN,
            windows,
            extra_usage_enabled: Some(extra),
            five_hour_usage: Some(five_hour),
            last_success_at: Some(now),
        })
    }

    fn from_stored(contents: &[u8]) -> Option<Self> {
        if contents.len() > MAX_STORED_BYTES {
            return None;
        }
        let text = String::from_utf8_lossy(contents);
        let value = felan_json::parse(text.trim_start_matches('\u{feff}')).ok()?;
        if value["version"].as_f64() != Some(1.0) {
            return None;
        }
        let snapshot = &value["providers"]["anthropic"]["snapshot"];
        let windows: Vec<_> = snapshot["windows"]
            .as_array()?
            .iter()
            .filter_map(|value| {
                let mut w =
                    RateWindow::new(label(&value["label"])?, value["usedPercent"].as_f64()?)
                        .reset(label(&value["resetAt"]).and_then(date_ms));
                w.reset_description = label(&value["resetDescription"]).map(str::to_owned);
                Some(w)
            })
            .collect();
        (!windows.is_empty()).then_some(Self {
            provider: "anthropic",
            display_name: CLAUDE_PLAN,
            windows,
            extra_usage_enabled: snapshot["extraUsageEnabled"].as_bool(),
            five_hour_usage: snapshot["fiveHourUsage"].as_f64(),
            last_success_at: snapshot["lastSuccessAt"]
                .as_f64()
                .filter(|n| (0.0..=9_007_199_254_740_991.0).contains(n) && n.fract() == 0.0)
                .map(|n| n as u64),
        })
    }

    fn same_windows(&self, other: &Self) -> bool {
        self.windows.len() == other.windows.len()
            && self.windows.iter().zip(&other.windows).all(|(a, b)| {
                a.label == b.label && a.used_percent == b.used_percent && a.reset_at == b.reset_at
            })
    }
}

#[derive(Default)]
struct RecorderState {
    runtime: Option<Arc<dyn AgentRuntime>>,
    snapshot: Option<ClaudeSnapshot>,
    persisted: Option<ClaudeSnapshot>,
    observed: bool,
    last_write: Option<Instant>,
    pending: Option<CancellationToken>,
    writing: Option<JoinHandle<()>>,
}

#[derive(Default)]
pub(super) struct ClaudeCodeUsage {
    state: Mutex<RecorderState>,
}

impl ClaudeCodeUsage {
    pub(super) async fn restore(self: &Arc<Self>, runtime: Arc<dyn AgentRuntime>) {
        let persisted = runtime
            .storage(StorageScope::Agent)
            .read_file(
                Path::new(USAGE_FILE),
                &FileReadOptions {
                    max_bytes: Some(MAX_STORED_BYTES),
                },
            )
            .await
            .ok()
            .and_then(|contents| ClaudeSnapshot::from_stored(&contents));
        let mut state = self.state.lock().unwrap();
        state.runtime = Some(runtime);
        if state.observed {
            self.schedule(&mut state);
        } else {
            state.snapshot.clone_from(&persisted);
            state.persisted = persisted;
        }
    }

    pub(super) fn observe(self: &Arc<Self>, headers: &IndexMap<String, String>) {
        self.observe_at(headers, now_ms());
    }

    fn observe_at(self: &Arc<Self>, headers: &IndexMap<String, String>, now: u64) {
        let Some(snapshot) = ClaudeSnapshot::from_headers(headers, now) else {
            return;
        };
        let mut state = self.state.lock().unwrap();
        state.observed = true;
        state.snapshot = Some(snapshot);
        self.schedule(&mut state);
    }

    fn schedule(self: &Arc<Self>, state: &mut RecorderState) {
        if state.runtime.is_none()
            || state.pending.is_some()
            || state.snapshot.as_ref().is_none_or(|snapshot| {
                state
                    .persisted
                    .as_ref()
                    .is_some_and(|prev| snapshot.same_windows(prev))
            })
        {
            return;
        }
        let wake = state
            .last_write
            .map_or_else(Instant::now, |last| last + PERSIST_INTERVAL);
        if wake <= Instant::now() {
            state.write();
            return;
        }
        let cancel = CancellationToken::new();
        state.pending = Some(cancel.clone());
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::select! {
                _ = cancel.cancelled() => {},
                _ = tokio::time::sleep_until(wake) => {
                    if let Some(recorder) = weak.upgrade() {
                        let mut state = recorder.state.lock().unwrap();
                        if !cancel.is_cancelled() {
                            state.pending = None;
                            state.write();
                        }
                    }
                }
            }
        });
    }

    pub(super) async fn settle(&self) {
        let writing = {
            let mut state = self.state.lock().unwrap();
            if let Some(pending) = state.pending.take() {
                pending.cancel();
            }
            state.write();
            state.writing.take()
        };
        if let Some(writing) = writing {
            let _ = writing.await;
        }
    }

    pub(super) fn extension(self: &Arc<Self>) -> Arc<dyn Extension> {
        Arc::new(ClaudeCodeUsageExtension(self.clone()))
    }
}

impl RecorderState {
    fn write(&mut self) {
        if self.persisted == self.snapshot {
            return;
        }
        let (Some(runtime), Some(snapshot)) = (self.runtime.clone(), self.snapshot.clone()) else {
            return;
        };
        self.persisted = Some(snapshot.clone());
        self.last_write = Some(Instant::now());
        let previous = self.writing.take();
        self.writing = Some(tokio::spawn(async move {
            if let Some(previous) = previous {
                let _ = previous.await;
            }
            let contents = felan_json::to_string(
                &json!({"version":1,"providers":{"anthropic":{"rateLimitedCount":0,"snapshot":snapshot}}}),
            );
            let _ = runtime
                .storage(StorageScope::Agent)
                .write_file(Path::new(USAGE_FILE), contents.as_bytes())
                .await;
        }));
    }
}

struct ClaudeCodeUsageExtension(Arc<ClaudeCodeUsage>);

#[async_trait]
impl Extension for ClaudeCodeUsageExtension {
    fn name(&self) -> &str {
        "@felan-ai/felan/claude-code-usage"
    }

    async fn register(&self, init: &mut Init<'_>) -> felan_extension::Result<()> {
        let recorder = self.0.clone();
        init.api
            .registration
            .on::<AfterProviderResponse>(move |event, context| {
                if context
                    .model
                    .as_ref()
                    .is_some_and(|m| m.provider == CLAUDE_CODE)
                {
                    recorder.observe(&event.headers);
                }
                Box::pin(async { Ok(None) })
            })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use felan_auth::host::subscription::{Auth, UsageRequest, UsageResponse};
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    const NOW: u64 = 1_795_860_000_000;
    const CODEX: &str = r#"{"rate_limit":{"primary_window":{"used_percent":20,"limit_window_seconds":18000,"reset_at":1795863600},"secondary_window":{"used_percent":55.5,"limit_window_seconds":604800,"reset_at":1795950000}},"additional_rate_limits":[{"limit_name":" GPT-5 ","rate_limit":{"primary_window":{"used_percent":23}}}]}"#;
    const STORED: &str = r#"{"version":1,"providers":{"anthropic":{"rateLimitedCount":0,"snapshot":{"provider":"anthropic","displayName":"Claude Plan","windows":[{"label":"5h","usedPercent":42,"resetDescription":"1h","resetAt":"2026-11-28T11:00:00.000Z"},{"label":"Week","usedPercent":10,"resetDescription":"1d1h","resetAt":"2026-11-29T11:00:00.000Z"},{"label":"Extra [active]","usedPercent":0,"resetDescription":"__ACTIVE__"}],"extraUsageEnabled":true,"fiveHourUsage":42,"lastSuccessAt":1795860000000}}}}"#;
    const HOST_RESULT: &str = r#"{"subscriptions":[{"provider":"anthropic","modelProvider":"anthropic","label":"Claude Plan","windows":[],"error":{"code":"HTTP_ERROR","httpStatus":429}},{"provider":"codex","modelProvider":"openai-codex","label":"Codex Plan","windows":[{"label":"5h","usedPercent":20,"resetAt":"2026-11-28T11:00:00.000Z"},{"label":"Week","usedPercent":55.5,"resetAt":"2026-11-29T11:00:00.000Z"},{"label":"GPT-5 3h","usedPercent":23}],"updatedAt":1795860000000},{"provider":"anthropic","modelProvider":"claude-code","label":"Claude Plan","windows":[{"label":"5h","usedPercent":42,"resetAt":"2026-11-28T11:00:00.000Z"},{"label":"Week","usedPercent":10,"resetAt":"2026-11-29T11:00:00.000Z"},{"label":"Extra [active]","usedPercent":0}],"updatedAt":1795860000000}]}"#;

    struct Models;
    #[async_trait]
    impl ModelRuntime for Models {
        fn is_using_subscription(&self, provider: &str) -> bool {
            matches!(provider, "anthropic" | "openai-codex")
        }
        fn model_base_url(&self, _: &str, _: &str) -> Option<String> {
            None
        }
        async fn auth(&self, _: &str, _: Option<&str>) -> felan_auth::Result<Option<Auth>> {
            Ok(Some(Auth {
                source: "OAuth".into(),
                api_key: Some("fixture-token".into()),
                headers: Default::default(),
                base_url: None,
            }))
        }
    }

    struct FailedSubscription;
    #[async_trait]
    impl ModelRuntime for FailedSubscription {
        fn is_using_subscription(&self, _: &str) -> bool {
            false
        }
        async fn current_subscription(&self, _: &str) -> felan_auth::Result<bool> {
            Err(felan_auth::Error::msg("synthetic subscription failure"))
        }
        fn model_base_url(&self, _: &str, _: &str) -> Option<String> {
            None
        }
        async fn auth(&self, _: &str, _: Option<&str>) -> felan_auth::Result<Option<Auth>> {
            panic!("A failed subscription check must not resolve authentication");
        }
    }

    #[tokio::test]
    async fn host_subscriptions_propagates_check_failure() {
        let host = HostSubscriptions::new(
            Arc::new(FailedSubscription),
            Arc::new(MockHttp(Arc::new(AtomicU64::new(NOW)))),
            Arc::new(UsageCache::default()),
            Arc::new(ClaudeCodeUsage::default()),
        );
        let error = host
            .call("read", Value::Null, CancellationToken::new())
            .await
            .unwrap_err();
        assert_eq!(
            error.message,
            FailedSubscription
                .current_subscription("anthropic")
                .await
                .unwrap_err()
                .to_string()
        );
    }

    struct MockHttp(Arc<AtomicU64>);
    #[async_trait]
    impl UsageHttp for MockHttp {
        async fn get(&self, request: UsageRequest) -> felan_auth::Result<UsageResponse> {
            let (status, body) = if request.url.starts_with("https://api.anthropic.com/") {
                (429, "")
            } else {
                assert!(request.url.starts_with("https://chatgpt.com/"));
                if self.0.load(Relaxed) == NOW {
                    (200, CODEX)
                } else {
                    (503, "")
                }
            };
            Ok(UsageResponse {
                status,
                retry_after: None,
                body: body.as_bytes().into(),
            })
        }
    }

    fn headers(utilization: &str) -> IndexMap<String, String> {
        [
            ("ANTHROPIC-RATELIMIT-UNIFIED-5H-UTILIZATION", utilization),
            ("anthropic-ratelimit-unified-5h-reset", "1795863600"),
            ("anthropic-ratelimit-unified-7d-utilization", "0.10"),
            ("anthropic-ratelimit-unified-7d-reset", "1795950000"),
            (
                "anthropic-ratelimit-unified-overage-status",
                "allowed_warning",
            ),
            ("anthropic-ratelimit-unified-status", "rejected"),
        ]
        .into_iter()
        .map(|(key, value)| (key.into(), value.into()))
        .collect()
    }

    #[tokio::test]
    async fn projects_signed_in_plans_and_keeps_stale_windows_until_reset() {
        let clock = Arc::new(AtomicU64::new(NOW));
        let now = {
            let clock = clock.clone();
            move || clock.load(Relaxed)
        };
        let recorder = Arc::new(ClaudeCodeUsage::default());
        recorder.observe_at(&headers("0.42"), NOW);
        let host = HostSubscriptions::new(
            Arc::new(Models),
            Arc::new(MockHttp(clock.clone())),
            Arc::new(UsageCache::new(Arc::new(now.clone()))),
            recorder,
        );
        assert_eq!(
            felan_json::to_string(&serde_json::to_value(host.read(&now).await.unwrap()).unwrap()),
            HOST_RESULT
        );
        clock.store(NOW + 3_600_001, Relaxed);
        let result = host.read(&now).await.unwrap();
        let codex = &result.subscriptions[1];
        assert_eq!(codex.updated_at, Some(NOW));
        assert_eq!(codex.error.as_ref().and_then(|e| e.http_status), Some(503));
        assert!(codex.windows.iter().all(|w| w.label != "5h"));
        assert_eq!(codex.windows.len(), 2);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn restores_and_flushes_the_original_persistence_format() {
        use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let runtime = Arc::new(
            HostAgentRuntime::new(
                dir.path(),
                HostAgentRuntimeOptions::new(dir.path(), dir.path()),
            )
            .unwrap(),
        );
        let recorder = Arc::new(ClaudeCodeUsage::default());
        recorder.restore(runtime.clone()).await;
        recorder.observe_at(&headers("0.42"), NOW);
        recorder.settle().await;
        let path = dir.path().join(USAGE_FILE);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), STORED);

        let recorder = Arc::new(ClaudeCodeUsage::default());
        recorder.restore(runtime.clone()).await;
        recorder.observe_at(&headers("0.42"), NOW + 1000);
        {
            let state = recorder.state.lock().unwrap();
            assert!(state.writing.is_none());
            assert_eq!(state.persisted.as_ref().unwrap().last_success_at, Some(NOW));
        }
        recorder.observe_at(&headers("0.5"), NOW + 2000);
        recorder.observe_at(&headers("0.6"), NOW + 3000);
        assert!(recorder.state.lock().unwrap().pending.is_some());
        recorder.settle().await;
        let resumed = Arc::new(ClaudeCodeUsage::default());
        resumed.restore(runtime).await;
        let state = resumed.state.lock().unwrap();
        let snapshot = state.snapshot.as_ref().unwrap();
        assert_eq!(snapshot.last_success_at, Some(NOW + 3000));
        assert_eq!(snapshot.windows[0].used_percent, 60.0);
    }

    #[test]
    fn caps_and_cleans_labels_without_cutting_utf8() {
        let prefix = format!("\u{1b}{}", "界".repeat(200));
        let data = json!({"additional_rate_limits": vec![json!({"limit_name": prefix,"rate_limit":{"primary_window":{}}}); 17]});
        let windows = usage_windows(SubscriptionProvider::Codex, &data, NOW);
        let projected = project_windows(windows.iter(), NOW);
        assert_eq!(projected.len(), MAX_WINDOWS);
        assert!(
            projected
                .iter()
                .all(|w| w.label.len() <= MAX_LABEL_BYTES && !w.label.contains('\u{1b}'))
        );
    }
}
