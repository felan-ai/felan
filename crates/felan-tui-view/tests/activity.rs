use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
};

use felan_tui_core::{Component, colors::TerminalColorMode};
use felan_tui_view::{
    theme::{ThemeOptions, bundled_client_themes},
    tool_activity::*,
};
use serde::Serialize;
use serde_json::{Value, json};

fn assert_bytes(actual: impl Serialize, expected: &Value, name: &str) {
    let actual = felan_json::to_string(&serde_json::to_value(actual).unwrap());
    let expected = felan_json::to_string(expected);
    assert_eq!(actual, expected, "{name}");
}

fn mode(value: &Value) -> LocalToolDisplayMode {
    serde_json::from_value(value.clone()).unwrap()
}

#[test]
fn activity_modes_match() {
    let mut total = 0;
    for line in include_str!("../cases/activity-mode.jsonl").lines() {
        let row = felan_json::parse(line).unwrap();
        let mode = get_local_tool_display_mode(&row["settings"]);
        if let Some(error) = row["error"].as_str() {
            assert_eq!(mode.unwrap_err(), error);
        } else {
            assert_bytes(mode.unwrap(), &row["result"], "mode");
        }
        total += 1;
    }
    eprintln!("{total}/{total} activity mode cases matched.");
}

#[test]
fn activity_recordings_match() {
    let renders: Vec<_> = include_str!("../cases/activity-render.jsonl")
        .lines()
        .map(|line| felan_json::parse(line).unwrap())
        .collect();
    let mut by_step: HashMap<_, Vec<_>> = HashMap::new();
    for row in &renders {
        by_step
            .entry((
                row["fixture"].as_str().unwrap(),
                row["step"].as_u64().unwrap() as usize,
            ))
            .or_default()
            .push(row);
    }
    let mut checked_states = 0;
    let mut checked_renders = 0;
    let themes: HashMap<_, _> = [TerminalColorMode::Ansi256, TerminalColorMode::TrueColor]
        .into_iter()
        .map(|mode| {
            (
                if mode == TerminalColorMode::TrueColor {
                    "truecolor"
                } else {
                    "256color"
                },
                bundled_client_themes(ThemeOptions {
                    mode,
                    attributes: true,
                })
                .unwrap(),
            )
        })
        .collect();
    for line in include_str!("../cases/activity-state.jsonl").lines() {
        let row = felan_json::parse(line).unwrap();
        let state = Rc::new(RefCell::new(ToolActivityState::new(
            mode(&row["mode"]),
            row["hint"] == true,
        )));
        let name = row["name"].as_str().unwrap();
        for (index, action) in row["steps"].as_array().unwrap().iter().enumerate() {
            let pending = action["live"]["pending"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|value| value.as_str().unwrap().to_owned())
                .collect::<HashSet<_>>();
            let live = || SnapshotLive {
                streaming: action["live"].get("streaming"),
                trailing_messages: action["live"]["trailing"]
                    .as_array()
                    .map_or(&[], Vec::as_slice),
                pending_tool_calls: &pending,
            };
            let id = action["id"].as_str().unwrap_or_default();
            let now = action["now"].as_f64().unwrap_or_default();
            let message = || action["messages"].as_array().unwrap();
            {
                let mut state = state.borrow_mut();
                match action["kind"].as_str().unwrap() {
                    "unchanged" => (),
                    "rebuild" => state.rebuild_branch(
                        action["branch"].as_array().unwrap(),
                        action["context"].as_array().unwrap(),
                        row["cwd"].as_str().unwrap(),
                        live(),
                        now,
                    ),
                    "event" => state.apply_event(&action["event"], now),
                    "renderer" => state.observe_renderer_call(
                        id,
                        action["name"].as_str().unwrap(),
                        action.get("args"),
                        now,
                    ),
                    "mode" => state.set_mode(mode(&action["mode"])),
                    "snapshot" => state.show_snapshot(
                        message(),
                        row["cwd"].as_str().unwrap(),
                        action.get("live").map(|_| live()),
                        now,
                    ),
                    "extend" => assert_eq!(
                        state.extend_snapshot(message(), live(), now),
                        action["extended"] == true
                    ),
                    "tool" => {
                        let projection = match action["state"].as_str().unwrap_or_default() {
                            "running" => ProjectedToolState::Running,
                            "completed" => ProjectedToolState::Completed,
                            "failed" => ProjectedToolState::Failed,
                            "interrupted" => ProjectedToolState::Interrupted,
                            other => panic!("unknown projection {other}"),
                        };
                        state.project_tool(
                            id,
                            projection,
                            action["output"].as_str().unwrap().into(),
                        );
                    }
                    other => panic!("unknown action {other}"),
                }
                let calls = state.calls();
                let placements = calls
                    .iter()
                    .map(|call| (&call.id, state.placement(&call.id)))
                    .collect::<Vec<_>>();
                let expected = &row["fixtures"][action["fixtureIndex"].as_u64().unwrap() as usize];
                assert_bytes(
                    json!({"calls": calls, "groups": state.groups(), "placements": placements}),
                    expected,
                    &format!("{name} step {index}"),
                );
                checked_states += 1;
            }
            for render in by_step.get(&(name, index)).into_iter().flatten() {
                let group_id = render["group"].as_str().unwrap();
                let label = render["name"].as_str().unwrap();
                {
                    let state = state.borrow();
                    let group = state.group(group_id).unwrap();
                    let calls: Vec<_> = group
                        .call_ids
                        .iter()
                        .map(|id| state.call(id).unwrap())
                        .collect();
                    assert_bytes(
                        calls
                            .iter()
                            .map(|call| tool_call_label(call))
                            .collect::<Vec<_>>(),
                        &render["labels"],
                        label,
                    );
                    assert_bytes(tool_group_summary(&calls), &render["summary"], label);
                }
                for config in render["table"].as_array().unwrap() {
                    let theme =
                        &themes[config["mode"].as_str().unwrap()][config["name"].as_str().unwrap()];
                    let mut component = ToolActivityGroupComponent::new(
                        state.clone(),
                        group_id.into(),
                        theme.clone(),
                        false,
                        1,
                    );
                    for (i, states) in config["states"].as_array().unwrap().iter().enumerate() {
                        component.set_expanded(i == 1);
                        for (width, expected) in
                            [40, 80, 120].into_iter().zip(states.as_array().unwrap())
                        {
                            let lines = component.render(width);
                            assert_bytes(
                                lines.iter().map(AsRef::as_ref).collect::<Vec<&str>>(),
                                expected,
                                &format!(
                                    "{label}, mode {}, theme {}, expanded {}, width {width}",
                                    config["mode"],
                                    config["name"],
                                    i == 1
                                ),
                            );
                            assert!(Rc::ptr_eq(&lines, &component.render(width)));
                            checked_renders += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(checked_renders, renders.len() * 24);
    eprintln!(
        "{checked_states}/{checked_states} activity state steps matched. {checked_renders}/{checked_renders} activity renders matched."
    );
}
