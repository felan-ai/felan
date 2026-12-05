use crate::{
    provider::usage,
    savings_dashboard::{self, DashboardInput},
};
use async_trait::async_trait;
use felan_extension::{
    Command, CompletionItem, Extension, Init, Result,
    hooks::SessionShutdown,
    services::{
        HistoryScope, PageOptions, Requirements, SESSIONS_HISTORY_SERVICE, SessionErrorCode,
        SessionsHistory, history_limits,
    },
    ui::{ElementHandle, ExtensionUi, PresentOptions, UiActionRequest, UiStatusSeverity},
};
use felan_runtime::{AgentRuntime, CancellationToken};
use indexmap::IndexMap;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use time::OffsetDateTime;

pub(crate) const NAME: &str = "@felan-ai/felan/savings";
const ID: &str = "savings-dashboard";
const USAGE: &str = "Usage: /savings [session|7d|30d|90d|all] [project|details]";
const ACTION_UNAVAILABLE: &str = "Savings action is unavailable.";
const RANGES: [&str; 5] = ["session", "7d", "30d", "90d", "all"];
const TABS: [(&str, &str); 2] = [("project", "projects"), ("details", "extensions")];

pub(crate) struct SavingsExtension {
    root_id: String,
    project_key: String,
}
impl SavingsExtension {
    pub(crate) fn new(root_id: String, cwd: &Path) -> Self {
        Self {
            root_id,
            project_key: hex::encode(Sha256::digest(cwd.to_string_lossy().as_bytes())),
        }
    }
}

#[derive(Default)]
struct Options {
    range: Option<&'static str>,
    tab: Option<&'static str>,
}

fn space(c: char) -> bool {
    matches!(c, '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}
fn parse(args: &str) -> Option<Options> {
    let mut options = Options::default();
    for word in args.split(space).filter(|word| !word.is_empty()) {
        if let Some(range) = RANGES.into_iter().find(|r| r.eq_ignore_ascii_case(word))
            && options.range.is_none()
        {
            options.range = Some(range);
        } else if let Some((_, tab)) = TABS
            .into_iter()
            .find(|(alias, _)| alias.eq_ignore_ascii_case(word))
            && options.tab.is_none()
        {
            options.tab = Some(tab);
        } else {
            return None;
        }
    }
    Some(options)
}

fn completions(prefix: &str) -> Option<Vec<CompletionItem>> {
    let prefix = prefix.trim_start_matches(space).to_lowercase();
    let mut words = prefix.split(space).filter(|word| !word.is_empty());
    let first = words.next().unwrap_or("");
    let tail = words
        .next()
        .or_else(|| prefix.ends_with(space).then_some(""));
    if words.next().is_some()
        || tail.is_some_and(|tail| !tail.is_empty() && prefix.ends_with(space))
    {
        return None;
    }
    let (lead, current) = tail.map_or(("", first), |tail| (first, tail));
    let options = parse(lead)?;
    Some(
        RANGES
            .into_iter()
            .filter(|_| options.range.is_none())
            .chain(
                TABS.map(|(alias, _)| alias)
                    .into_iter()
                    .filter(|_| options.tab.is_none()),
            )
            .filter(|item| item.starts_with(current))
            .map(|item| CompletionItem {
                value: if lead.is_empty() {
                    item.into()
                } else {
                    format!("{lead} {item}")
                },
                label: item.into(),
                description: None,
            })
            .collect(),
    )
}

struct Shown {
    handle: Arc<dyn ElementHandle>,
    generation: u64,
}
struct Savings {
    runtime: Arc<dyn AgentRuntime>,
    ui: Arc<dyn ExtensionUi>,
    sessions: Option<Arc<dyn SessionsHistory>>,
    root_id: String,
    project_key: String,
    lifetime: CancellationToken,
    revision: AtomicU64,
    shown: Mutex<Option<Shown>>,
}

#[async_trait]
impl Extension for SavingsExtension {
    fn name(&self) -> &str {
        NAME
    }

    fn service_requirements(&self) -> Requirements {
        Requirements {
            optional: vec![SESSIONS_HISTORY_SERVICE.key().clone()],
            ..Default::default()
        }
    }

    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let api = &init.api;
        let lifetime = CancellationToken::new();
        let signal = lifetime.clone();
        api.registration.on::<SessionShutdown>(move |_, _| {
            signal.cancel();
            Box::pin(async { Ok(None) })
        })?;
        let state = Arc::new(Savings {
            runtime: api.runtime.clone(),
            ui: api.ui.clone(),
            sessions: api.services.get(&SESSIONS_HISTORY_SERVICE)?,
            root_id: self.root_id.clone(),
            project_key: self.project_key.clone(),
            lifetime,
            revision: 0.into(),
            shown: Mutex::default(),
        });
        api.registration.register_command_with_completions("savings", Command {
            description: Some("Show estimated API-equivalent savings by session, extension, project and period".into()),
            handler: Arc::new(move |args, context| {
                let state = state.clone();
                Box::pin(async move {
                    let Some(options) = parse(args) else {
                        if let Some(ui) = &context.ui {
                            ui.present(felan_extension::ui::PresentationChange::Notify(UiStatusSeverity::Warning, USAGE))?;
                        }
                        return Ok(());
                    };
                    state.show(options).await
                })
            }),
        }, Some(Arc::new(|prefix| Box::pin(async { Ok(completions(prefix)) }))))
    }
}

impl Savings {
    async fn document(&self, options: Options) -> Result<(Value, usage::Report)> {
        let report = usage::report(&*self.runtime, self.lifetime.clone(), |_| true)
            .await
            .map_err(|e| e.message)?;
        let labels = self.labels().await?;
        let dashboard = savings_dashboard::build(DashboardInput {
            buckets: &report.buckets,
            diagnostics: &report.diagnostics,
            now: OffsetDateTime::now_utc(),
            current_session_id: &self.root_id,
            current_project_key: &self.project_key,
            cwd: &self.runtime.cwd().to_string_lossy(),
            sessions: &labels,
            range: options.range,
            tab: options.tab,
        })?;
        let revision = self.revision.fetch_add(1, Ordering::Relaxed) + 1;
        let mut document = json!({
            "id":ID,"kind":"document","revision":revision,"title":"Estimated savings",
            "fallback":format!("Estimated savings: {}",dashboard.summary), "markdown":dashboard.markdown,
        });
        if let Some(data) = dashboard.data {
            document["data"] = data;
            document["hint"] = json!({"id":"felan.savings-dashboard","version":"1"});
        }
        document["actions"] = json!([
            {"id":"refresh","label":"Refresh","target":"element","outcome":"submit"},
            {"id":"close","label":"Close","target":"element","outcome":"cancel"},
        ]);
        Ok((document, report))
    }

    async fn labels(&self) -> Result<Vec<(String, String, String)>> {
        let mut labels = Vec::new();
        let Some(sessions) = &self.sessions else {
            return Ok(labels);
        };
        for _ in 0..3 {
            labels.clear();
            let mut seen = HashSet::new();
            let mut cursor = None;
            loop {
                match sessions
                    .list(
                        HistoryScope::Visible,
                        PageOptions {
                            limit: Some(history_limits::PAGE_ENTRIES as u32),
                            cursor,
                            signal: Some(self.lifetime.clone()),
                        },
                    )
                    .await
                {
                    Ok(page) => {
                        labels.extend(
                            page.items
                                .into_iter()
                                .map(|item| (item.session.id, item.title, item.cwd)),
                        );
                        cursor = page.next_cursor.filter(|key| seen.insert(key.clone()));
                        if cursor.is_none() {
                            return Ok(labels);
                        }
                    }
                    Err(_) if self.lifetime.is_cancelled() => {
                        return Err("Operation cancelled.".into());
                    }
                    Err(error) if matches!(error.code, SessionErrorCode::Stale) => break,
                    Err(_) => return Ok(labels),
                }
            }
        }
        Ok(labels)
    }

    async fn show(self: &Arc<Self>, options: Options) -> Result<()> {
        let previous = self.shown.lock().unwrap().take();
        if let Some(previous) = previous {
            previous.handle.close().await?;
        }
        let (document, report) = self.document(options).await?;
        let generation = document["revision"]
            .as_u64()
            .ok_or("Invalid savings document revision.")?;
        let state = Arc::downgrade(self);
        let result = self
            .ui
            .present_wire(
                document,
                PresentOptions {
                    signal: Some(self.lifetime.clone()),
                    on_action: Some(Arc::new(move |action, _| {
                        let state = state.clone();
                        Box::pin(async move {
                            let state = state.upgrade().ok_or(ACTION_UNAVAILABLE)?;
                            state.action(generation, action).await
                        })
                    })),
                },
            )
            .await;
        match result {
            Ok(handle) => *self.shown.lock().unwrap() = Some(Shown { handle, generation }),
            Err(error) if error == "Extension UI is unavailable in this host." => {
                self.ui
                    .notify(UiStatusSeverity::Info, &fallback(&report))
                    .await?;
            }
            Err(error) => return Err(error),
        }
        Ok(())
    }

    async fn action(&self, generation: u64, action: UiActionRequest) -> Result<()> {
        if action.element_id != ID || action.item_id.is_some() || !action.values.is_empty() {
            return Err(ACTION_UNAVAILABLE.into());
        }
        let handle = {
            let mut shown = self.shown.lock().unwrap();
            let current = shown
                .as_ref()
                .filter(|s| s.generation == generation)
                .ok_or(ACTION_UNAVAILABLE)?;
            let handle = current.handle.clone();
            if action.action_id == "close" {
                *shown = None;
            }
            handle
        };
        match action.action_id.as_str() {
            "close" => handle.close().await,
            "refresh" => {
                let (document, _) = self.document(Options::default()).await?;
                if self
                    .shown
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|s| s.generation == generation)
                {
                    handle.update_wire(document).await?;
                }
                Ok(())
            }
            _ => Err(ACTION_UNAVAILABLE.into()),
        }
    }
}

/// `Number.prototype.toFixed(2)` of a non-negative amount. An exact tie rounds up, where Rust's formatter rounds to even.
fn fixed2(value: f64) -> String {
    if !value.is_finite() || value >= 1e21 {
        return felan_json::number_to_string(value);
    }
    let bits = value.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let mantissa = (bits & ((1 << 52) - 1)) | if exponent > 0 { 1 << 52 } else { 0 };
    let exact = u128::from(mantissa) * 100;
    let shift = 1075 - exponent.max(1);
    let cents = if shift >= 128 {
        0
    } else if shift > 0 {
        (exact + (1 << (shift - 1))) >> shift
    } else {
        exact << -shift
    };
    format!("{}.{:02}", cents / 100, cents % 100)
}
fn usd(value: f64) -> String {
    format!(
        "{}${}",
        if value < 0. { "-" } else { "" },
        fixed2(value.abs())
    )
}
fn table(buckets: &[Value]) -> Vec<String> {
    const ORDER: [&str; 4] = [
        "output-optimization",
        "model-routing",
        "context-management",
        "other",
    ];
    let cost = |side: &Value| side["costUsd"].as_f64().unwrap_or(0.);
    let mut grouped: IndexMap<(&str, &str), (u64, f64)> = IndexMap::new();
    for b in buckets {
        let key = (
            b["category"].as_str().unwrap_or_default(),
            b["producerId"].as_str().unwrap_or_default(),
        );
        let row = grouped.entry(key).or_default();
        row.0 += b["calls"].as_u64().unwrap_or(0);
        row.1 += cost(&b["baseline"]) - cost(&b["actual"]);
    }
    let mut groups: Vec<_> = grouped.into_iter().collect();
    let collator = icu_collator::Collator::try_new(Default::default(), Default::default()).ok();
    let rank = |category: &str| ORDER.iter().position(|c| *c == category);
    groups.sort_by(|((ca, pa), _), ((cb, pb), _)| {
        rank(ca).cmp(&rank(cb)).then_with(|| match &collator {
            Some(collator) => collator.compare(pa, pb),
            None => pa.cmp(pb),
        })
    });
    let label = |category: &str| {
        let mut words = category.split('-');
        let first = words.next().unwrap_or_default();
        let mut text = first
            .chars()
            .next()
            .map(|c| {
                c.to_uppercase()
                    .chain(first.chars().skip(1))
                    .collect::<String>()
            })
            .unwrap_or_default();
        for word in words {
            text.push(' ');
            text.push_str(word);
        }
        text
    };
    let mut rows = vec![["Category", "Extension", "Decisions", "Savings"].map(String::from)];
    rows.extend(
        groups
            .into_iter()
            .map(|((category, producer), (calls, saved))| {
                [
                    label(category),
                    producer.to_owned(),
                    calls.to_string(),
                    usd(saved),
                ]
            }),
    );
    let widths: [usize; 4] = std::array::from_fn(|i| {
        rows.iter()
            .map(|row| row[i].chars().count())
            .max()
            .unwrap_or(0)
    });
    let render = |row: &[String; 4]| {
        let cells: Vec<_> = row
            .iter()
            .enumerate()
            .map(|(i, cell)| {
                if i < 2 {
                    format!("{cell:<width$}", width = widths[i])
                } else {
                    format!("{cell:>width$}", width = widths[i])
                }
            })
            .collect();
        cells.join("  ").trim_end().to_owned()
    };
    let mut lines = vec![
        render(&rows[0]),
        widths.map(|width| "-".repeat(width)).join("  "),
    ];
    lines.extend(rows[1..].iter().map(render));
    lines
}

fn fallback(report: &usage::Report) -> String {
    let (baseline, actual, unpriced) = report.totals();
    let calls: u64 = report
        .buckets
        .iter()
        .filter_map(|b| b["calls"].as_u64())
        .sum();
    let mut lines = vec![
        "Felan Code estimated savings — all".into(),
        format!(
            "Estimated API-equivalent cost avoided: {}",
            usd(baseline - actual)
        ),
        format!("Measured optimization decisions: {calls}"),
    ];
    if unpriced {
        lines.push(
            "Some measurements have unavailable pricing and are excluded from the USD total."
                .into(),
        );
    }
    if !report.buckets.is_empty() {
        lines.push(String::new());
        lines.extend(table(&report.buckets));
    }
    lines.extend(
        report
            .diagnostics
            .iter()
            .map(|error| format!("Warning: {error}")),
    );
    lines.join("\n")
}
