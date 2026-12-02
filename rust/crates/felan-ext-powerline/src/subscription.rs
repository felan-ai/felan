use felan_extension::Result;
use felan_extension::services::{ModelsService, SubscriptionErrorCode, SubscriptionUsage};
use felan_models::{Model, ModelReference};
use felan_runtime::CancellationToken;
use serde_json::{Value, json};
use std::{collections::HashMap, time::Duration};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

fn provider(model: &Model) -> Option<&'static str> {
    let p = model.provider.to_lowercase();
    let id = model.id.to_lowercase();
    if p == "claude-code" {
        Some("anthropic")
    } else if p == "openai" {
        Some("openai")
    } else if p.contains("codex") || id.contains("codex") {
        Some("codex")
    } else if p.contains("anthropic") || id.contains("claude") {
        Some("anthropic")
    } else if p.contains("xai") {
        Some("xai")
    } else {
        None
    }
}
fn reset(mut w: Value, t: Option<i64>, now: i64) -> Value {
    if let Some(t) = t
        && let Ok(d) = OffsetDateTime::from_unix_timestamp_nanos(t as i128 * 1_000_000)
    {
        let mins = (t - now).max(0) / 60_000;
        let hours = mins / 60;
        let desc = if t < now {
            "now".into()
        } else if mins < 60 {
            format!("{mins}m")
        } else if hours < 24 {
            if mins % 60 == 0 {
                format!("{hours}h")
            } else {
                format!("{hours}h{}m", mins % 60)
            }
        } else if hours % 24 == 0 {
            format!("{}d", hours / 24)
        } else {
            format!("{}d{}h", hours / 24, hours % 24)
        };
        w["resetDescription"] = json!(desc);
        w["resetAt"] = json!(format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
            d.year(),
            u8::from(d.month()),
            d.day(),
            d.hour(),
            d.minute(),
            d.second(),
            d.millisecond()
        ));
    }
    w
}
fn date(v: &Value) -> Option<i64> {
    let s = v.as_str()?;
    OffsetDateTime::parse(s, &Rfc3339)
        .ok()
        .map(|d| (d.unix_timestamp_nanos() / 1_000_000) as i64)
}
fn pct(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.).clamp(0., 100.)
}
fn window(label: &str, v: f64) -> Value {
    json!({"label":label,"usedPercent":v})
}
fn windows(p: &str, v: &Value, now: i64) -> Vec<Value> {
    let mut out = vec![];
    if matches!(p, "codex" | "openai") {
        let limit = &v["rate_limit"];
        for (key, fallback) in [("primary_window", 10_800.), ("secondary_window", 86_400.)] {
            let w = &limit[key];
            if !w.is_object() {
                continue;
            }
            let hours = (w["limit_window_seconds"]
                .as_f64()
                .filter(|n| *n > 0.)
                .unwrap_or(fallback)
                / 3600.)
                .round() as u64;
            let label = if hours >= 144 {
                "Week".into()
            } else if hours >= 24 {
                "Day".into()
            } else {
                format!("{hours}h")
            };
            let t = w["reset_at"]
                .as_f64()
                .filter(|n| *n > 0. && *n <= 8_640_000_000_000.)
                .map(|n| (n * 1000.) as i64)
                .or_else(|| {
                    w["reset_after_seconds"]
                        .as_f64()
                        .filter(|n| *n > 0. && *n <= 8_000_000_000_000.)
                        .map(|n| now + (n * 1000.) as i64)
                });
            out.push(reset(window(&label, pct(&w["used_percent"])), t, now));
        }
    } else if p == "anthropic" {
        for (key, label) in [("five_hour", "5h"), ("seven_day", "Week")] {
            if v[key]["utilization"].is_number() {
                out.push(reset(
                    window(label, pct(&v[key]["utilization"])),
                    date(&v[key]["resets_at"]),
                    now,
                ));
            }
        }
        let extra = &v["extra_usage"];
        if extra["is_enabled"] == true {
            let active = pct(&v["five_hour"]["utilization"]) >= 99.;
            let mut label = if active {
                "Extra [active]"
            } else {
                "Extra [on]"
            }
            .to_owned();
            if let Some(c) = extra["used_credits"].as_f64() {
                label += &format!(" ${:.2}", c / 100.);
                if let Some(l) = extra["monthly_limit"].as_f64().filter(|n| *n > 0.) {
                    label += &format!("/${:.2}", l / 100.);
                }
            }
            let mut w = window(&label, pct(&extra["utilization"]));
            if active {
                w["resetDescription"] = json!("__ACTIVE__")
            }
            out.push(w);
        }
    } else {
        let c = &v["config"];
        out.push(reset(
            window("Week", pct(&c["creditUsagePercent"])),
            date(&c["currentPeriod"]["end"]).or_else(|| date(&c["billingPeriodEnd"])),
            now,
        ));
    }
    out
}
fn header_windows(h: &Value, now: i64) -> Option<Vec<Value>> {
    let prefix = "anthropic-ratelimit-unified-";
    let h: HashMap<_, _> = h
        .as_object()?
        .iter()
        .map(|(k, v)| (k.to_lowercase(), v.as_str().unwrap_or("")))
        .filter_map(|(k, v)| Some((k.strip_prefix(prefix)?.to_owned(), v)))
        .collect();
    if h.is_empty() {
        return None;
    }
    let n = |s: &str| {
        h.get(s)?
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
    };
    let mut out = vec![];
    for (name, label) in [("5h", "5h"), ("7d", "Week")] {
        if let Some(used) = n(&format!("{name}-utilization")) {
            let t = n(&format!("{name}-reset"))
                .filter(|n| *n > 0.)
                .map(|n| (n * 1000.) as i64);
            out.push(reset(
                window(label, ((used * 100.).clamp(0., 100.) * 100.).round() / 100.),
                t,
                now,
            ));
        }
    }
    if matches!(
        h.get("overage-status"),
        Some(&"allowed" | &"allowed_warning")
    ) {
        if h.get("status") == Some(&"rejected") {
            out.push(
                json!({"label":"Extra [active]","usedPercent":0,"resetDescription":"__ACTIVE__"}),
            );
        } else {
            out.push(window("Extra [on]", 0.))
        }
    }
    Some(out)
}
#[derive(Default)]
struct Record {
    windows: Vec<Value>,
    error: Option<Value>,
    last: Option<i64>,
    blocked_until: i64,
    failures: u32,
    missing_credentials: bool,
}
struct Pending {
    id: u64,
    provider: &'static str,
    model_id: String,
    cancel: CancellationToken,
}
#[derive(Default)]
pub(crate) struct Subscription {
    records: HashMap<&'static str, Record>,
    headers: Vec<Value>,
    pending: Option<Pending>,
    generation: u64,
    unsupported: bool,
    pub(crate) values: Option<Value>,
}
pub(crate) struct Fetch {
    pub id: u64,
    pub provider: &'static str,
    model: ModelReference,
    token: CancellationToken,
}
impl Fetch {
    pub async fn run(&self, service: &dyn ModelsService) -> Result<Option<SubscriptionUsage>> {
        let req = service.subscription_usage(&self.model, Some(&self.token));
        tokio::pin!(req);
        tokio::select! { result=&mut req=>result, _=tokio::time::sleep(Duration::from_secs(5))=>{self.token.cancel();req.await} }
    }
}
impl Subscription {
    pub(crate) fn headers(&mut self, headers: &Value, max: usize) {
        if let Some(w) = header_windows(headers, crate::now()) {
            self.headers = w;
            self.show_headers(max);
        }
    }
    fn show_headers(&mut self, max: usize) {
        self.values = Some(
            json!({"loading":false,"windows":self.headers.iter().take(max).collect::<Vec<_>>(),"provider":"anthropic"}),
        );
    }
    fn stop_request(&mut self) {
        if let Some(p) = self.pending.take() {
            p.cancel.cancel()
        }
    }
    pub(crate) fn prepare(
        &mut self,
        model: Option<&Model>,
        service: bool,
        signal: &CancellationToken,
        force: bool,
        max: usize,
        now: i64,
    ) -> Option<Fetch> {
        let selected = model.and_then(|m| Some((m, provider(m)?)));
        let Some((m, p)) = selected else {
            self.stop_request();
            self.values =
                (service && !self.unsupported).then(|| json!({"loading":false,"windows":[]}));
            return None;
        };
        if m.provider.eq_ignore_ascii_case("claude-code") {
            self.stop_request();
            self.show_headers(max);
            return None;
        }
        if !service || self.unsupported {
            self.stop_request();
            self.values = None;
            return None;
        }
        if let Some(active) = &self.pending
            && active.provider == p
            && !force
            && (p != "openai" || active.model_id == m.id)
        {
            return None;
        }
        self.stop_request();
        let rec = self.records.entry(p).or_default();
        if now < rec.blocked_until || !force && rec.last.is_some_and(|last| now - last < 30_000) {
            self.show(p, max, false, now);
            return None;
        }
        rec.last = Some(now);
        if p == "openai" && force {
            rec.windows.clear();
            rec.error = None;
        }
        self.generation += 1;
        let token = signal.child_token();
        let id = self.generation;
        self.pending = Some(Pending {
            id,
            provider: p,
            model_id: m.id.clone(),
            cancel: token.clone(),
        });
        self.show(p, max, true, now);
        Some(Fetch {
            id,
            provider: p,
            model: ModelReference {
                provider: m.provider.clone(),
                id: m.id.clone(),
            },
            token,
        })
    }
    fn show(&mut self, p: &str, max: usize, loading: bool, now: i64) {
        let rec = &self.records[p];
        let windows = if rec.missing_credentials {
            &[][..]
        } else {
            &rec.windows[..]
        };
        let mut values = json!({"loading":loading,"windows":windows.iter().filter(|w|p=="openai" || date(&w["resetAt"]).is_none_or(|t|t>now)).take(max).collect::<Vec<_>>(),"provider":p});
        if rec.missing_credentials {
            values["error"] = json!({"code":"NO_CREDENTIALS"});
        } else if let Some(e) = &rec.error {
            values["error"] = e.clone()
        }
        self.values = Some(values);
    }
    pub(crate) fn commit(
        &mut self,
        p: &'static str,
        id: u64,
        res: Result<Option<SubscriptionUsage>>,
        max: usize,
        now: i64,
    ) -> bool {
        if self.pending.as_ref().is_none_or(|s| s.id != id) {
            return false;
        }
        self.pending = None;
        let rec = self.records.entry(p).or_default();
        match res {
            Ok(Some(SubscriptionUsage::Data(v))) => {
                rec.missing_credentials = false;
                rec.windows = windows(p, &v, now);
                rec.error = None;
                rec.failures = 0;
                rec.blocked_until = 0;
            }
            Ok(None) => {
                self.unsupported = true;
                self.values = None;
                return false;
            }
            other => {
                let (code, status, delay) = match other {
                    Ok(Some(SubscriptionUsage::Error {
                        code,
                        http_status,
                        retry_after_ms,
                    })) => (
                        match code {
                            SubscriptionErrorCode::NoCredentials => "NO_CREDENTIALS",
                            SubscriptionErrorCode::CompanionUnavailable => "COMPANION_UNAVAILABLE",
                            SubscriptionErrorCode::FetchFailed => "FETCH_FAILED",
                            SubscriptionErrorCode::HttpError => "HTTP_ERROR",
                        },
                        http_status,
                        retry_after_ms,
                    ),
                    _ => ("FETCH_FAILED", None, None),
                };
                rec.missing_credentials = code == "NO_CREDENTIALS";
                if p == "openai" {
                    rec.windows.clear();
                }
                let mut e = json!({"code":code});
                if code == "HTTP_ERROR"
                    && let Some(s) = status
                {
                    e["httpStatus"] = json!(s)
                }
                rec.error = Some(e);
                if status == Some(429) {
                    let backoff = (60_000u64 << rec.failures.min(5))
                        .max(delay.unwrap_or(0))
                        .min(1_800_000);
                    rec.failures += 1;
                    rec.blocked_until = now + backoff as i64;
                }
            }
        }
        self.show(p, max, true, now);
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replays_provider_windows_and_headers() {
        let data = felan_json::parse(include_str!("../tests/recorded.json")).unwrap();
        let now = 1786010400000;
        for row in data["usage"].as_array().unwrap() {
            assert_eq!(
                felan_json::to_string(&json!(windows(row[0].as_str().unwrap(), &row[1], now))),
                felan_json::to_string(&row[2])
            );
        }
        for row in data["headers"].as_array().unwrap() {
            assert_eq!(
                felan_json::to_string(&json!(header_windows(&row[0], now))),
                felan_json::to_string(&row[1])
            );
        }
    }
}

#[cfg(test)]
mod controller_tests {
    use super::*;
    fn model(provider: &str, id: &str) -> Model {
        serde_json::from_value(json!({"provider":provider,"id":id,"name":"fixture","api":"fixture","baseUrl":"","reasoning":false,"input":["text"],"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0},"contextWindow":8192,"maxTokens":4096})).unwrap()
    }
    #[test]
    fn replays_refreshes_errors_backoff_and_model_switches() {
        let rows = felan_json::parse(include_str!("../tests/recorded.json")).unwrap();
        let token = CancellationToken::new();
        let mut sub = Subscription::default();
        for row in rows["controller"].as_array().unwrap() {
            let m = model(
                row["provider"].as_str().unwrap(),
                row["id"].as_str().unwrap(),
            );
            let now = row["now"].as_i64().unwrap();
            let max = row["max"].as_u64().unwrap_or(3) as usize;
            let mut calls = vec![];
            if let Some(job) = sub.prepare(
                Some(&m),
                true,
                &token,
                row["force"].as_bool().unwrap(),
                max,
                now,
            ) {
                calls.push(json!([job.model.provider, job.model.id]));
                let r = &row["result"];
                let response = if r["ok"] == true {
                    SubscriptionUsage::Data(r["data"].clone())
                } else {
                    let e = &r["error"];
                    SubscriptionUsage::Error {
                        code: match e["code"].as_str().unwrap() {
                            "NO_CREDENTIALS" => SubscriptionErrorCode::NoCredentials,
                            "HTTP_ERROR" => SubscriptionErrorCode::HttpError,
                            _ => SubscriptionErrorCode::FetchFailed,
                        },
                        http_status: e["httpStatus"].as_u64().map(|n| n as u16),
                        retry_after_ms: e["retryAfterMs"].as_u64(),
                    }
                };
                assert!(sub.commit(job.provider, job.id, Ok(Some(response)), max, now));
                sub.values.as_mut().unwrap()["loading"] = json!(false);
            }
            if let Some(headers) = row.get("headers") {
                sub.headers(headers, max);
            }
            assert_eq!(json!(calls), row["calls"]);
            assert_eq!(
                felan_json::to_string(sub.values.as_ref().unwrap()),
                felan_json::to_string(&row["values"]),
                "{}",
                row
            );
        }
    }
    #[test]
    fn cancels_superseded_requests_and_rejects_late_responses() {
        let token = CancellationToken::new();
        let mut sub = Subscription::default();
        let m = model("openai", "gpt");
        let first = sub
            .prepare(Some(&m), true, &token, false, 3, 100000)
            .unwrap();
        assert!(
            sub.prepare(Some(&m), true, &token, false, 3, 100001)
                .is_none()
        );
        let second = sub
            .prepare(
                Some(&model("openai", "gpt-latest")),
                true,
                &token,
                true,
                3,
                100002,
            )
            .unwrap();
        assert!(first.token.is_cancelled());
        assert!(!sub.commit(first.provider, first.id, Ok(None), 3, 100002));
        sub.prepare(
            Some(&model("claude-code", "opus")),
            true,
            &token,
            false,
            3,
            100003,
        );
        assert!(second.token.is_cancelled());
        assert!(!sub.commit(second.provider, second.id, Ok(None), 3, 100003));
        assert_eq!(sub.values.unwrap()["provider"], "anthropic");
    }
}
