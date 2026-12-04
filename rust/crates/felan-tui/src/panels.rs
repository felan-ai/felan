use std::{io, rc::Rc};

use felan_client::{Error, ui::present_ui_element};
use felan_protocol::Operation;
use felan_tui_core::{component_handle, erase_component};
use felan_tui_dialogs::dialogs::{CustomOptions, DialogOptions};
use felan_tui_forms::create_generic_tui_driver;
use felan_tui_panels::{
    ActionSink,
    insights::{InsightsOutcome, InsightsPanel},
    processes::ProcessesPanel,
    savings::SavingsPanel,
    tasks::TasksPanel,
};
use felan_tui_screen::{OverlayOptions, SizeValue};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    commands::CommandContext,
    controller::{Result, rows},
    interactions::present_element,
};

pub(crate) async fn present(
    context: &CommandContext,
    source: &Value,
    signal: &CancellationToken,
    session: &str,
) -> Result<()> {
    let local = &context.screen.dialogs;
    let controller = &context.screen.controller;
    let hint = source["hint"]["id"].as_str().unwrap_or_default();
    let theme = (local.theme)();
    let action = match hint {
        "felan.tasks" | "felan.processes" => {
            let overlay = hint == "felan.tasks"
                && context.preferences.borrow().values()["presentation"]["tasks"]["displayMode"]
                    == "overlay";
            let selected = local
                .run(signal, |dialogs, tui, done| {
                    let overlay_options = overlay.then(|| {
                        Box::new(|| OverlayOptions {
                            width: Some(SizeValue::Percent(92.0)),
                            max_height: Some(SizeValue::Percent(85.0)),
                            ..Default::default()
                        }) as Box<_>
                    });
                    let source = source.clone();
                    dialogs.try_custom(
                        tui,
                        false,
                        None,
                        CustomOptions {
                            overlay,
                            overlay_options,
                            ..Default::default()
                        },
                        done,
                        |finish| {
                            let action_source = source.clone();
                            let action: ActionSink = Rc::new(move |id, item| {
                                if id.is_none_or(|id| {
                                    rows(&action_source["actions"]).iter().any(|action| {
                                        action["id"] == id
                                            && (action["target"] != "item"
                                                || rows(&action_source["items"])
                                                    .iter()
                                                    .any(|row| row["id"].as_str() == item))
                                    })
                                }) {
                                    finish(Some((id.map(str::to_owned), item.map(str::to_owned))));
                                }
                            });
                            if hint == "felan.tasks" {
                                TasksPanel::from_element(
                                    &source,
                                    theme,
                                    overlay,
                                    Default::default(),
                                    action,
                                )
                                .map(|p| erase_component(&component_handle(p)))
                                .map_err(io::Error::other)
                            } else {
                                ProcessesPanel::from_element(
                                    &source,
                                    theme,
                                    Default::default(),
                                    action,
                                )
                                .map(|p| erase_component(&component_handle(p)))
                                .map_err(io::Error::other)
                            }
                        },
                    )
                })
                .await?;
            let Some((id, item)) = selected else {
                return Ok(());
            };
            if let Some(id) = id.as_deref()
                && !rows(&source["actions"])
                    .iter()
                    .find(|row| row["id"] == id)
                    .is_some_and(|row| !rows(&row["input"]["fields"]).is_empty())
            {
                felan_tui_view::renderers::panel_actions::checked_action(
                    source,
                    id,
                    item.as_deref(),
                    json!({}),
                )
                .map_err(|error| Error::new("invalid_request", error))?
            } else {
                present_ui_element(
                    source,
                    &create_generic_tui_driver(&context.form_host),
                    signal,
                    true,
                    id.as_deref().map(|id| (id, item.as_deref())),
                )
                .await?
            }
        }
        "felan.savings-dashboard" => {
            local
                .run(signal, |dialogs, tui, done| {
                    let host = tui.host();
                    dialogs.try_custom(tui, false, None, CustomOptions::default(), done, |finish| {
                        SavingsPanel::new(source, None, theme, host, finish)
                            .map(|p| erase_component(&component_handle(p)))
                            .map_err(io::Error::other)
                    })
                })
                .await?
        }
        "felan.insights-report" => {
            let selected = local
                .run(signal, |dialogs, tui, done| {
                    let host = tui.host();
                    dialogs.try_custom(tui, false, None, CustomOptions::default(), done, |finish| {
                        InsightsPanel::new(
                            source,
                            Default::default(),
                            theme,
                            host,
                            Rc::new(move |event| finish(Some(event))),
                        )
                        .map(|p| erase_component(&component_handle(p)))
                        .map_err(io::Error::other)
                    })
                })
                .await?;
            match selected {
                Some(InsightsOutcome::Action(action)) => Some(action),
                Some(InsightsOutcome::Search) => {
                    let input = local
                        .input("Search sessions", "", DialogOptions::default(), signal)
                        .await?;
                    if let Some(query) = input {
                        felan_tui_view::renderers::panel_actions::checked_action(
                            source,
                            "search",
                            None,
                            json!({"query":query}),
                        )
                        .map_err(|error| Error::new("invalid_request", error))?
                    } else {
                        None
                    }
                }
                Some(InsightsOutcome::Dismiss) | None => None,
            }
        }
        _ => return present_element(controller, &context.form_host, source, signal, session).await,
    };
    if let Some(action) = action
        && !signal.is_cancelled()
        && controller.session_id().as_deref() == Some(session)
    {
        controller
            .perform(Operation::UiAction, action, Some(session.into()))
            .await?;
    }
    Ok(())
}
