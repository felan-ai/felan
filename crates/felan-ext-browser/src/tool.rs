use super::{
    InvocationCache,
    attachment::{Attachments, success_data},
    boundary,
    cli::{self, CliResult, Options, Scope},
    image,
    live_view::{BrowserLiveViewService, Reporter},
    policy,
};
use felan_agent::{AgentToolResult, ToolUpdate};
use felan_extension::{ExtensionContext, Result};
use felan_runtime::CancellationToken;
use futures::future::join_all;
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::sync::RwLock;
use url::Url;

pub(super) struct State {
    cache: Arc<InvocationCache>,
    attachments: Attachments,
    live: Option<Reporter>,
    isolated: Mutex<IndexMap<String, Scope>>,
    port_reads: RwLock<bool>,
}
impl State {
    pub fn new(
        cache: Arc<InvocationCache>,
        policy: &str,
        live: Option<Arc<dyn BrowserLiveViewService>>,
    ) -> Self {
        Self {
            attachments: Attachments::new(
                cache.runtime.clone(),
                cache.host.clone(),
                policy.into(),
                cache.clone(),
            ),
            live: live.map(|s| Reporter::new(s, cache.runtime.clone())),
            cache,
            isolated: Default::default(),
            port_reads: Default::default(),
        }
    }
    pub async fn authorize(
        &self,
        args: Value,
        ctx: &ExtensionContext,
        signal: &CancellationToken,
        update: &ToolUpdate<'_>,
    ) -> Result<AgentToolResult> {
        let root = cli::scope(self.cache.runtime.as_ref(), &ctx.session_id);
        let op = args["operation"].as_str().unwrap_or("authorize");
        let outcome = match op {
            "status" => self.attachments.status(&root).await,
            "revoke" => self.attachments.revoke(&root).await,
            _ => {
                let reason=args["reason"].as_str().filter(|r|!r.trim_matches(super::js_whitespace).is_empty()).ok_or("browser_authorize authorize operation requires a concise non-empty reason.")?;
                let origin = args["origin"]
                    .as_str()
                    .and_then(|s| Url::parse(s).ok())
                    .filter(|u| {
                        matches!(u.scheme(), "http" | "https")
                            && u.username().is_empty()
                            && u.password().is_none()
                            && u.fragment().is_none_or(str::is_empty)
                    })
                    .ok_or("browser_authorize requires an http or https origin.")?
                    .origin()
                    .ascii_serialization();
                self.attachments
                    .authorize(&root, &origin, ctx, signal, reason, update)
                    .await
            }
        };
        let mut details = json!({"operation":op,"state":outcome.state});
        let mut payload = details.clone();
        if let Some(msg) = outcome.message.filter(|s| !s.is_empty()) {
            payload["message"] = json!(msg)
        }
        if outcome.reused {
            payload["reused"] = json!(true);
            details["reused"] = json!(true)
        }
        Ok(result(felan_json::to_string(&payload), details))
    }
    pub async fn browser(
        &self,
        args: Value,
        ctx: &ExtensionContext,
        signal: &CancellationToken,
        update: &ToolUpdate<'_>,
    ) -> Result<AgentToolResult> {
        check_signal(signal)?;
        let rt = self.cache.runtime.as_ref();
        let timeout = args["timeoutMs"].as_u64();
        if args["operation"] == "skill" {
            let name = args["skill"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("browser skill operation requires skill")?;
            let full = args["full"].as_bool() == Some(true);
            let inv = self
                .cache
                .get(signal, async || {
                    install_update(update, json!({"operation":"skill"}));
                    Ok(())
                })
                .await?;
            let cli = cli::skill(rt, &inv, name, full, Some(signal), timeout).await?;
            check_signal(signal)?;
            if cli.killed || cli.code != 0 {
                return Err(command_error(&cli, None));
            }
            return Ok(result(
                boundary::output(Some(name), &cli.stdout, &cli.stderr),
                json!({"operation":"skill","source":inv.source,"version":inv.version,"skill":name,"full":full,"code":cli.code,"killed":cli.killed,"outputTruncated":cli.output_truncated}),
            ));
        }
        let batch = args["operation"] == "batch";
        let bail = batch && args["bail"].as_bool() == Some(true);
        let commands = validate_commands(&args, batch)?;
        let id = &ctx.session_id;
        let root = cli::scope(rt, id);
        let attachment = self.attachments.current(&root)?;
        let commands = commands.into_iter().map(|args| {
            let args = if attachment.is_some() { policy::normalize_attached(&args)? } else { args };
            let command = policy::validate_mode(&args, attachment.is_some())?;
            if batch && matches!(command, "close" | "quit" | "exit") {
                return Err("Run close, quit, or exit alone with browser operation \"run\", not inside a batch.".into());
            }
            if command == "screenshot" { policy::screenshot(&args)?; }
            Ok(args)
        }).collect::<Result<Vec<_>>>()?;
        let operation = if batch { "batch" } else { "run" };
        let inv = self
            .cache
            .get(signal, async || {
                install_update(update, json!({"operation":operation}));
                Ok(())
            })
            .await?;
        if let Some(a) = &attachment {
            self.attachments.assert_active(a)?;
        }
        let closes = matches!(commands[0][0].as_str(), "close" | "quit" | "exit");
        if attachment.is_some() && closes {
            let revoked = self.attachments.revoke(&root).await;
            let mut r = result(
                revoked
                    .message
                    .unwrap_or_else(|| "Existing-browser authorization revoked.".into()),
                json!({"operation":"run","state":revoked.state}),
            );
            if revoked.state == "unavailable" {
                r.insert("isError".into(), json!(true));
            }
            return Ok(r);
        }
        let live = self.live.as_ref().filter(|_| attachment.is_none());
        let scope = if let Some(a) = &attachment {
            &a.scope
        } else {
            self.isolated
                .lock()
                .unwrap()
                .insert(format!("{}/{}", root.namespace, root.session), root.clone());
            &root
        };
        if closes && let Some(live) = live {
            live.withdraw(id).await;
        }
        let endpoint = attachment
            .as_ref()
            .and_then(|a| a.endpoint.get().map(String::as_str));
        let command_signal = signal.child_token();
        let run_command = async |command_args: &[String]| -> Result<CliResult> {
            let run = async {
                check_signal(&command_signal)?;
                if let Some(a) = &attachment {
                    self.attachments.assert_active(a)?;
                }
                self.cache.guard().await?;
                cli::run(
                    rt,
                    &inv,
                    command_args,
                    scope,
                    Options {
                        attached: attachment.is_some(),
                        endpoint,
                        signal: Some(&command_signal),
                        timeout_ms: timeout,
                        ..Default::default()
                    },
                )
                .await
            };
            tokio::pin!(run);
            let value = if let Some(a) = &attachment {
                tokio::select! { biased; _=a.signal.cancelled()=>{command_signal.cancel();run.await},v=&mut run=>v }
            } else {
                run.await
            };
            let checked = value.and_then(|v| {
                check_signal(&command_signal)?;
                if v.killed || v.output_truncated || v.code != 0 {
                    let message = command_message(&v, endpoint);
                    Err(if batch {
                        message
                    } else {
                        boundary::failure(&message)
                    })
                } else {
                    Ok(v)
                }
            });
            if checked.is_err()
                && !closes
                && let Some(l) = live
            {
                l.mark_stale(id);
            }
            if let Some(a) = &attachment
                && !signal.is_cancelled()
                && a.disconnected()
            {
                self.attachments.invalidate(a).await;
                return Err("Existing-browser authorization is inactive or its target changed. No browser result was returned.".into());
            }
            checked
        };
        let supports = ctx
            .model
            .as_ref()
            .is_some_and(|m| m.input.iter().any(|v| v == "image"));
        let mut steps = Vec::new();
        let mut images = Vec::new();
        let mut notes = Vec::new();
        let mut stopped = false;
        let mut needs_port = false;
        let mut skipped_screenshots = 0;
        let mut run_result = None;
        let mut screenshot_details = None;
        for (index, command_args) in commands.iter().enumerate() {
            if stopped {
                steps.push(json!({"index":index,"args":command_args,"ok":false,"skipped":true,"error":"Skipped after a failed step because bail is true."}));
                continue;
            }
            match run_command(command_args).await {
                Ok(cli) => {
                    needs_port = needs_port || live.is_some_and(|l| l.needs_port(id, &cli.stdout));
                    if !batch && !closes && needs_port {
                        self.report_port(id, scope, &inv, signal).await?;
                        needs_port = false;
                    }
                    if batch {
                        steps.push(json!({"index":index,"args":command_args,"ok":true,"stdout":cli.stdout,"stderr":cli.stderr}));
                    }
                    if let Some(path) = &cli.generated_screenshot_path {
                        if batch && images.len() >= 6 {
                            skipped_screenshots += 1;
                        } else {
                            if let Some(a) = &attachment {
                                self.attachments.assert_active(a)?;
                            }
                            let (d, content) = image::read(rt, path, supports).await;
                            if let Some(a) = &attachment {
                                self.attachments.assert_active(a)?;
                            }
                            if let Some(content) = content {
                                images.push(content);
                            } else if batch {
                                notes.push(format!(
                                    "Step {index}: screenshot was not attached: {}",
                                    d["reason"].as_str().unwrap_or("unsupported image output")
                                ));
                            }
                            screenshot_details = Some(d);
                        }
                    }
                    run_result = Some(cli);
                }
                Err(error) => {
                    if !batch
                        || command_signal.is_cancelled()
                        || attachment.as_ref().is_some_and(|a| a.disconnected())
                    {
                        return Err(error);
                    }
                    if let Some(a) = &attachment {
                        self.attachments.assert_active(a)?;
                    }
                    needs_port = live.is_some();
                    let error = redact(&error, endpoint);
                    steps.push(json!({"index":index,"args":command_args,"ok":false,"error":error}));
                    stopped = bail;
                }
            }
        }
        if !closes && needs_port {
            self.report_port(id, scope, &inv, signal).await?;
        }
        if batch {
            check_signal(&command_signal)?;
            if let Some(a) = &attachment {
                self.attachments.assert_active(a)?;
            }
            if skipped_screenshots > 0 {
                notes.insert(0, format!("{skipped_screenshots} screenshots were not attached because batches attach at most 6 images."));
            }
            let succeeded = steps.iter().filter(|s| s["ok"] == true).count();
            let skipped = steps.iter().filter(|s| s["skipped"] == true).count();
            let mut r = result(
                boundary::batch(
                    &steps,
                    (!notes.is_empty()).then(|| notes.join("\n")).as_deref(),
                ),
                json!({"operation":"batch","source":inv.source,"version":inv.version,"succeeded":succeeded,"failed":steps.len()-succeeded-skipped,"skipped":skipped}),
            );
            r["content"]
                .as_array_mut()
                .expect("tool content array")
                .extend(images);
            if succeeded == 0 || stopped {
                r.insert("isError".into(), json!(true));
            }
            return Ok(r);
        }
        let cli = run_result.ok_or("browser run operation requires args")?;
        let mut details = json!({"operation":"run","source":inv.source,"version":inv.version,"code":cli.code,"killed":cli.killed,"outputTruncated":cli.output_truncated});
        let mut text = boundary::output(None, &cli.stdout, &cli.stderr);
        if let Some(d) = screenshot_details {
            if images.is_empty() {
                text.push_str("\n\nScreenshot was not attached: ");
                text.push_str(d["reason"].as_str().unwrap_or("unsupported image output"));
            }
            details["screenshot"] = d;
        }
        let mut r = result(text, details);
        r["content"]
            .as_array_mut()
            .expect("tool content array")
            .extend(images);
        Ok(r)
    }
    async fn report_port(
        &self,
        id: &str,
        scope: &Scope,
        inv: &super::installer::Invocation,
        signal: &CancellationToken,
    ) -> Result<()> {
        let Some(l) = &self.live else {
            return Ok(());
        };
        let rt = self.cache.runtime.as_ref();
        let guard = self.port_reads.read().await;
        let read = async {
            self.cache.guard().await?;
            if *guard || l.closed() {
                return Ok(None);
            }
            let status = cli::read_stream_status(rt, inv, scope, Some(signal)).await?;
            Ok::<_, String>(
                success_data(&status)?["port"]
                    .as_f64()
                    .filter(|p| (1.0..=65535.0).contains(p) && p.fract() == 0.0)
                    .map(|p| p as u16),
            )
        }
        .await;
        drop(guard);
        let port = read.unwrap_or_else(|e| {
            if !signal.is_cancelled() {
                rt.logger().warn(
                    [("error".into(), json!(e))].into_iter().collect(),
                    Some("Browser stream port is unavailable"),
                );
            }
            None
        });
        if let Some(p) = port
            && !signal.is_cancelled()
        {
            l.report(id, p).await;
        } else {
            l.mark_stale(id);
            check_signal(signal)?;
        }
        Ok(())
    }
    pub async fn shutdown(&self) -> Result<()> {
        let withdraw = async {
            if let Some(l) = &self.live {
                l.close().await;
            }
        };
        let cleanup = async {
            *self.port_reads.write().await = true;
            let attached = self.attachments.close().await;
            let scopes = std::mem::take(&mut *self.isolated.lock().unwrap());
            let results = join_all(scopes.into_values().map(|scope| async move {
                self.cache.guard().await?;
                if let Some(inv) = self.cache.invocation.get() {
                    success_data(
                        &cli::run(
                            self.cache.runtime.as_ref(),
                            inv,
                            &["close".into()],
                            &scope,
                            Options {
                                timeout_ms: Some(15000),
                                skip_screenshot: true,
                                ..Default::default()
                            },
                        )
                        .await?,
                    )?;
                }
                Ok::<_, String>(())
            }))
            .await;
            attached && results.iter().all(Result::is_ok)
        };
        let (_, clean) = tokio::join!(withdraw, cleanup);
        if clean {
            Ok(())
        } else {
            Err("Browser shutdown cleanup could not be confirmed.".into())
        }
    }
}
fn check_signal(s: &CancellationToken) -> Result<()> {
    if s.is_cancelled() {
        Err("browser tool aborted".into())
    } else {
        Ok(())
    }
}
fn result(text: String, details: Value) -> AgentToolResult {
    [
        ("content".into(), json!([{"type":"text","text":text}])),
        ("details".into(), details),
    ]
    .into_iter()
    .collect()
}
fn command_error(cli: &CliResult, endpoint: Option<&str>) -> String {
    boundary::failure(&command_message(cli, endpoint))
}
fn command_message(cli: &CliResult, endpoint: Option<&str>) -> String {
    let text = if !cli.stderr.is_empty() {
        cli.stderr.clone()
    } else if !cli.stdout.is_empty() {
        cli.stdout.clone()
    } else {
        format!("agent-browser exited with code {}", cli.code)
    };
    redact(&text, endpoint)
}
fn redact(text: &str, endpoint: Option<&str>) -> String {
    endpoint.map_or_else(
        || text.to_owned(),
        |e| text.replace(e, "[redacted browser endpoint]"),
    )
}
fn validate_commands(args: &Value, batch: bool) -> Result<Vec<Vec<String>>> {
    let values = if batch {
        args["commands"]
            .as_array()
            .filter(|v| !v.is_empty() && v.len() <= 50)
            .ok_or("browser batch operation requires 1 to 50 commands")?
            .iter()
            .collect::<Vec<_>>()
    } else {
        if args["args"].as_array().is_none_or(Vec::is_empty) {
            return Err("browser run operation requires args".into());
        }
        vec![&args["args"]]
    };
    values
        .into_iter()
        .map(|value| {
            let args = value
                .as_array()
                .filter(|v| !v.is_empty() && v.len() <= 128)
                .ok_or("browser commands require 1 to 128 args")?;
            let args = args
                .iter()
                .map(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| "browser args must be strings".into())
                })
                .collect::<Result<Vec<_>>>()?;
            if args.iter().map(|s| s.encode_utf16().count()).sum::<usize>() > 24576 {
                return Err("browser args exceed the 24 KiB limit".into());
            }
            if args.iter().any(|s| s.contains('\0')) {
                return Err("browser args cannot contain NUL bytes".into());
            }
            Ok(args)
        })
        .collect()
}

pub(super) fn install_update(update: &ToolUpdate<'_>, details: Value) {
    update(result(
        "Installing browser control (first use)…".into(),
        details,
    ));
}
