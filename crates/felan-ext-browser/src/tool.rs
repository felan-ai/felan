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
        let args = args["args"]
            .as_array()
            .filter(|v| !v.is_empty())
            .ok_or("browser run operation requires args")?
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or("browser args must be strings")
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if args.iter().map(|s| s.encode_utf16().count()).sum::<usize>() > 16384 {
            return Err("browser args exceed the 16 KiB limit".into());
        }
        if args.iter().any(|a| a.contains('\0')) {
            return Err("browser args cannot contain NUL bytes".into());
        }
        let id = &ctx.session_id;
        let root = cli::scope(rt, id);
        let inv = self
            .cache
            .get(signal, async || {
                if self.attachments.current(&root)?.is_some() {
                    policy::normalize_attached(&args)?;
                } else {
                    policy::validate(&args)?;
                }
                install_update(update, json!({"operation":"run"}));
                Ok(())
            })
            .await?;
        let attachment = self.attachments.current(&root)?;
        let args = if attachment.is_some() {
            policy::normalize_attached(&args)?
        } else {
            args
        };
        let closes = args
            .first()
            .is_some_and(|s| matches!(s.as_str(), "close" | "quit" | "exit"));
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
        let run = cli::run(
            rt,
            &inv,
            &args,
            scope,
            Options {
                attached: attachment.is_some(),
                endpoint,
                signal: Some(&command_signal),
                timeout_ms: timeout,
                ..Default::default()
            },
        );
        tokio::pin!(run);
        let cli = if let Some(a) = &attachment {
            tokio::select! {biased; _=a.signal.cancelled()=>{command_signal.cancel();run.await},v=&mut run=>v}
        } else {
            run.await
        };
        let checked = cli.and_then(|v| {
            check_signal(&command_signal)?;
            if v.killed || v.output_truncated || v.code != 0 {
                Err(command_error(&v, endpoint))
            } else {
                Ok(v)
            }
        });
        if let Some(a) = &attachment
            && !signal.is_cancelled()
            && a.disconnected()
        {
            self.attachments.invalidate(a).await;
            return Err("Existing-browser authorization is inactive or its target changed. No browser result was returned.".into());
        }
        let cli = checked.inspect_err(|_| {
            if !closes && let Some(l) = live {
                l.mark_stale(id);
            }
        })?;
        if let Some(l) = live
            && !closes
            && l.needs_port(id, &cli.stdout)
        {
            let guard = self.port_reads.read().await;
            let read = async {
                self.cache.guard().await?;
                if *guard || l.closed() {
                    return Ok(None);
                }
                let status = cli::read_stream_status(rt, &inv, scope, Some(signal)).await?;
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
        }
        let mut details = json!({"operation":"run","source":inv.source,"version":inv.version,"code":cli.code,"killed":cli.killed,"outputTruncated":cli.output_truncated});
        let mut text = boundary::output(None, &cli.stdout, &cli.stderr);
        let mut image_content = None;
        if let Some(path) = cli.generated_screenshot_path {
            if let Some(a) = &attachment {
                self.attachments.assert_active(a)?;
            }
            let supports = ctx
                .model
                .as_ref()
                .is_some_and(|m| m.input.iter().any(|v| v == "image"));
            let (d, content) = image::read(rt, &path, supports).await;
            if let Some(a) = &attachment {
                self.attachments.assert_active(a)?;
            }
            if content.is_none() {
                text.push_str("\n\nScreenshot was not attached: ");
                text.push_str(d["reason"].as_str().unwrap_or("unsupported image output"));
            }
            details["screenshot"] = d;
            image_content = content;
        }
        let mut r = result(text, details);
        if let Some(image) = image_content {
            r["content"]
                .as_array_mut()
                .expect("tool content array")
                .push(image);
        }
        Ok(r)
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
    let text = if !cli.stderr.is_empty() {
        cli.stderr.clone()
    } else if !cli.stdout.is_empty() {
        cli.stdout.clone()
    } else {
        format!("agent-browser exited with code {}", cli.code)
    };
    boundary::failure(&endpoint.map_or_else(
        || text.clone(),
        |e| text.replace(e, "[redacted browser endpoint]"),
    ))
}

pub(super) fn install_update(update: &ToolUpdate<'_>, details: Value) {
    update(result(
        "Installing browser control (first use)…".into(),
        details,
    ));
}
