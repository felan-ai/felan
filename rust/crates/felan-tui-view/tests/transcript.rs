use std::{
    rc::Rc,
    sync::{Arc, RwLock},
};

use felan_tui_core::{
    Component,
    colors::TerminalColorMode,
    terminal_image::{TerminalCapabilities, TerminalImagesHandle},
};
use felan_tui_input::{
    KeybindingDefinition, KeybindingValue, KeybindingsManager, SharedKeybindings,
};
use felan_tui_view::{
    client::{
        powerline_presenter::{powerline_view_data, process_status},
        session_title::SessionTitleSync,
    },
    compaction_presentation::{CompactionLayout, TranscriptCompaction},
    completion_text::{inline_text, message_text, summary_lines},
    renderers::{
        context_view::ContextDocument,
        fusion::{FusionView, fusion_source},
        tools::*,
    },
    shell_execution::{ShellExecution, ShellExecutionMessage, shell_execution_message},
    startup_header::{StartupQuiet, startup_header},
    subagents::{
        agent_transcript::AgentTranscript,
        completion_presentation::{SubagentCompletionComponent, completion_notices},
        transcript_components::{
            SkillBlock, ThemeSource, TranscriptAssistant, TranscriptSkillInvocation,
            TranscriptStyle,
        },
        types::MermaidMode,
    },
    theme::{Theme, ThemeOptions, bundled_client_themes, client_markdown_theme},
    thinking_groups::render_thinking_group_markdown,
    tool_inspector::{InspectedTool, ToolInspector, inspect_tools},
    transcript::{PromptEcho, TranscriptNote, TranscriptProjector, transcript_note_text},
};
use felan_tui_widgets::Text;
use serde::Serialize;
use serde_json::{Value, json};

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
fn array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn theme(mode: &str, name: &str) -> Rc<Theme> {
    let mode = if mode == "truecolor" {
        TerminalColorMode::TrueColor
    } else {
        TerminalColorMode::Ansi256
    };
    bundled_client_themes(ThemeOptions {
        mode,
        attributes: true,
    })
    .unwrap()
    .remove(name)
    .unwrap()
}
fn compare(actual: impl Serialize, expected: &Value) -> Result<(), String> {
    let actual = serde_json::to_value(actual).unwrap();
    if felan_json::to_string(&actual) == felan_json::to_string(expected) {
        return Ok(());
    }
    let (a, b) = if let (Some(a), Some(b)) = (actual.as_array(), expected.as_array()) {
        if a.len() != b.len() {
            let strip = |lines: &[Value]| {
                lines
                    .iter()
                    .map(|line| {
                        felan_tui_core::utils::strip_terminal_sequences(text(line))
                            .trim_end()
                            .to_owned()
                    })
                    .collect::<Vec<_>>()
            };
            return Err(format!(
                "{} lines instead of {}\nleft {:?}\nright {:?}",
                a.len(),
                b.len(),
                strip(a),
                strip(b)
            ));
        }
        if let Some((index, (a, b))) = a.iter().zip(b).enumerate().find(|(_, (a, b))| a != b) {
            return Err(format!(
                "line {}: left {}, right {}",
                index + 1,
                felan_json::to_string(a),
                felan_json::to_string(b)
            ));
        }
        (&actual, expected)
    } else {
        (&actual, expected)
    };
    let a: String = felan_json::to_string(a).chars().take(500).collect();
    let b: String = felan_json::to_string(b).chars().take(500).collect();
    Err(format!("left {a}, right {b}"))
}
fn render(component: &mut dyn Component, width: usize, expected: &Value) -> Result<(), String> {
    let rendered = component.render(width);
    compare(
        rendered.iter().map(AsRef::as_ref).collect::<Vec<&str>>(),
        expected,
    )
}
fn test_keys() -> SharedKeybindings {
    let raw = felan_json::parse(include_str!("../cases/keybindings.json")).unwrap();
    let definitions = raw
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, values)| {
            (
                key.clone(),
                KeybindingDefinition {
                    default_keys: KeybindingValue::Many(
                        array(values).iter().map(|v| text(v).into()).collect(),
                    ),
                    description: None,
                },
            )
        })
        .collect();
    Arc::new(RwLock::new(KeybindingsManager::new(
        definitions,
        Default::default(),
    )))
}

fn replay_value(
    kind: &str,
    input: &Value,
    expected: &Value,
    keys: SharedKeybindings,
) -> Result<(), String> {
    match kind {
        "notes" => {
            let notes: Vec<TranscriptNote> = serde_json::from_value(input["notes"].clone()).unwrap();
            compare(notes.iter().map(|note| transcript_note_text(&note.text, note.level)).collect::<Vec<_>>(), expected)
        }
        "shell-parse" => compare(shell_execution_message(&input["element"]).map(|message| json!({
            "role":"bashExecution", "command":message.command, "output":message.output, "excludeFromContext":message.exclude_from_context,
            "cancelled":message.cancelled, "truncated":message.truncated, "timestamp":0,
        })), expected),
        "text" => {
            let value = text(&input["value"]);
            compare(json!({ "inline": inline_text(value), "summary": summary_lines(value), "message": message_text(&json!([
                {"type":"text","text":value},{"type":"image"},{"type":"text","text":"next"}
            ])), "thinking": render_thinking_group_markdown(value) }), expected)
        }
        "inspect-project" => compare(inspect_tools(array(&input["history"]), Some(&input["snapshot"])), expected),
        "titles" => {
            let mut sync = SessionTitleSync::new(text(&input["fallback"]));
            compare(array(&input["titleInputs"]).iter().filter_map(|input| sync.update((!input.is_null()).then_some(input)).map(str::to_owned)).collect::<Vec<_>>(), expected)
        }
        "projection" => {
            let snapshot = &input["snapshot"];
            let notes: Vec<TranscriptNote> = serde_json::from_value(input["notes"].clone()).unwrap();
            let echoes: Vec<PromptEcho> = serde_json::from_value(input["promptEchoes"].clone()).unwrap();
            let settings = serde_json::from_value(input["settings"].clone()).unwrap();
            let mut projector = TranscriptProjector::default();
            let actual = projector.project(snapshot, array(&snapshot["history"]["entries"]), settings, &notes, &echoes);
            compare(actual, expected)
        }
        "powerline" => {
            let data = powerline_view_data(array(&input["presentation"]))?.map(|segments| json!({"segments": segments}));
            let processes = process_status(array(&input["processes"]));
            compare(json!({"data": data, "processes": processes}), expected)
        }
        "fusion-view" | "fusion-document" => {
            let element = fusion_source(&input["element"], kind == "fusion-view")?;
            let mut component = FusionView::new(element, theme(text(&input["mode"]), text(&input["theme"])), Rc::new(|| 24), None);
            for (width, expected) in [40, 80, 120].into_iter().zip(array(expected)) { render(&mut component, width, expected)?; }
            Ok(())
        }
        "memory-view" => {
            use felan_tui_view::renderers::memory::MemoryHistory;
            let mut component = MemoryHistory::new(Rc::new(input["element"].clone()), theme(text(&input["mode"]), text(&input["theme"])), Rc::new(|| 24), None, 0)?;
            for (width, expected) in [40, 80, 120].into_iter().zip(array(expected)) { render(&mut component, width, expected)?; }
            Ok(())
        }
        "context" => {
            let mut component = ContextDocument::new(&input["context"], theme(text(&input["mode"]), text(&input["theme"])), Rc::new(|| 24), Rc::new(|| {}), |_| {}, 0)?;
            for (width, expected) in [40, 80, 120].into_iter().zip(array(expected)) { render(&mut component, width, expected)?; }
            drop(keys);
            Ok(())
        }
        other => panic!("unknown case {other}"),
    }
}

fn replay_component(
    kind: &str,
    input: &Value,
    config: &Value,
    keys: SharedKeybindings,
    count: &mut usize,
    known: &mut usize,
    missing_ask_user: bool,
) -> Vec<String> {
    let theme = theme(text(&config["mode"]), text(&config["theme"]));
    let theme_source: ThemeSource = {
        let theme = theme.clone();
        Rc::new(move || theme.clone())
    };
    let markdown = Rc::new(client_markdown_theme({
        let source = theme_source.clone();
        move || source()
    }));
    let style = TranscriptStyle {
        theme: theme_source.clone(),
        markdown: markdown.clone(),
        padding: 1,
        mermaid: MermaidMode::Off,
        transform_mermaid: None,
    };
    let mut failures = Vec::new();
    let mut replay = |component: &mut dyn Component, step: &Value| {
        for (width, expected) in [40, 80, 120].into_iter().zip(array(&step["widths"])) {
            *count += 1;
            let result = if missing_ask_user {
                let lines = component.render(width);
                let actual = lines.iter().map(AsRef::as_ref).collect::<Vec<&str>>();
                let expected = array(expected).iter().map(text).collect::<Vec<_>>();
                let block = |lines: &[&str]| -> Option<std::ops::Range<usize>> {
                    let start = lines.iter().position(|line| {
                        felan_tui_core::utils::strip_terminal_sequences(line)
                            .trim_start()
                            .starts_with("ask_user")
                    })?;
                    let end = start
                        + lines[start..].iter().position(|line| {
                            felan_tui_core::utils::strip_terminal_sequences(line)
                                .trim()
                                .is_empty()
                        })?;
                    Some(start..end)
                };
                match (block(&actual), block(&expected)) {
                    (Some(a), Some(b))
                        if actual[a.clone()] != expected[b.clone()]
                            && actual[..a.start] == expected[..b.start]
                            && actual[a.end..] == expected[b.end..] =>
                    {
                        *known += 1;
                        Ok(())
                    }
                    _ => Err("Expected only the ask-user renderer to differ.".into()),
                }
            } else {
                render(component, width, expected)
            };
            if let Err(error) = result {
                failures.push(format!(
                    "mode {}, theme {}, width {width}, step {}: {error}",
                    config["mode"],
                    config["theme"],
                    abbreviated(&step["input"])
                ));
            }
        }
    };
    let steps = array(&config["steps"]);
    match kind {
        "assistant" => {
            let streaming = input["streaming"] == true;
            let mut component = TranscriptAssistant::new(
                Rc::new(input["message"].clone()),
                false,
                streaming,
                style,
            );
            for step in steps {
                if let Some(hidden) = step["input"]["hidden"].as_bool() {
                    component.set_hide_thinking(hidden);
                }
                if let Some(message) = step["input"].get("message") {
                    component.update_content(Rc::new(message.clone()), streaming);
                }
                replay(&mut component, step);
            }
        }
        "skill" => {
            let skill = &input["skill"];
            let block = SkillBlock {
                name: text(&skill["name"]),
                content: text(&skill["content"]),
                user_message: "",
            };
            let hint = text(&input["hint"]).to_owned();
            let mut component =
                TranscriptSkillInvocation::new(&block, style, Rc::new(move || hint.clone()));
            for step in steps {
                component.set_expanded(step["input"]["expanded"] == true);
                replay(&mut component, step);
            }
        }
        "compaction" => {
            let layout = if input["layout"] == "inline" {
                CompactionLayout::Inline
            } else {
                CompactionLayout::Boxed
            };
            let method = serde_json::from_value(input["method"].clone()).unwrap();
            let mut component = TranscriptCompaction::new(
                Rc::new(input["message"].clone()),
                Some(method),
                layout,
                theme_source,
                markdown,
                Rc::new(|| "ctrl+o".into()),
                1,
            );
            for step in steps {
                component.set_expanded(step["input"]["expanded"] == true);
                replay(&mut component, step);
            }
        }
        "shell" => {
            let message: ShellExecutionMessage =
                serde_json::from_value(input["message"].clone()).unwrap();
            let mut component =
                ShellExecution::new(message, input["running"] == true, 1, theme_source, keys);
            for step in steps {
                component.set_expanded(step["input"]["expanded"] == true);
                replay(&mut component, step);
            }
        }
        "completion" => {
            let notices = completion_notices(&input["details"]);
            let mut component = SubagentCompletionComponent::new(
                &notices,
                text(&input["fallback"]),
                false,
                1,
                theme,
            );
            for step in steps {
                component.set_expanded(step["input"]["expanded"] == true);
                replay(&mut component, step);
            }
        }
        "inspector" => {
            let tools: Vec<InspectedTool> = serde_json::from_value(input["tools"].clone()).unwrap();
            let tools: Rc<[_]> = tools.into();
            let mut component =
                ToolInspector::new(move || tools.clone(), move || theme.clone(), || {}, || {});
            for step in steps {
                let key = text(&step["input"]["key"]);
                if !key.is_empty() {
                    component.handle_input(key);
                }
                replay(&mut component, step);
            }
        }
        "startup" => {
            let quiet = match &input["quiet"] {
                Value::Bool(true) => StartupQuiet::All,
                Value::String(_) => StartupQuiet::Header,
                _ => StartupQuiet::Off,
            };
            let header = startup_header(
                &theme,
                &keys.read().unwrap(),
                text(&input["version"]),
                input["expanded"] == true,
                quiet,
            );
            let mut component = Text::new(header, 1, 0, None);
            for step in steps {
                replay(&mut component, step);
            }
        }
        "tool" => {
            let name = text(&input["tool"]);
            let args = &input["args"];
            let title = match name {
                "apply_patch" => render_codex_patch(
                    &theme,
                    input["context"]["isError"] == true,
                    input["context"]["isPartial"] == true,
                ),
                "bash" => render_background_bash_call(&theme, args),
                task if task.starts_with("Task") => render_task_call(&theme, task, args).unwrap(),
                _ => render_codebase_memory_call(CodebaseMode::Curated, &theme, name, args),
            };
            let mut component = Text::new(title, 0, 0, None);
            for step in steps {
                replay(&mut component, step);
            }
        }
        "transcript" => {
            let projection = Rc::new(serde_json::from_value(input["projection"].clone()).unwrap());
            let mut component = AgentTranscript::new(
                style,
                keys,
                cfg!(target_os = "macos"),
                Rc::new(|| {}),
                Rc::new(terminal_tool_presentation),
            );
            component.show_projection(projection, 1766784000000.);
            for step in steps {
                component.set_tools_expanded(step["input"]["expanded"] == true);
                replay(&mut component, step);
            }
        }
        other => panic!("unknown render case {other}"),
    }
    failures
}

fn abbreviated(input: &Value) -> String {
    felan_json::to_string(input).chars().take(100).collect()
}

#[test]
fn transcript_recordings_match() {
    let keys = test_keys();
    let mut renders = 0;
    let mut cases = 0;
    let mut known = 0;
    let mut known_cases = 0;
    let mut failed_cases = 0;
    let mut failures = Vec::new();
    for (i, line) in include_str!("../cases/transcript.jsonl")
        .lines()
        .enumerate()
    {
        let row = felan_json::parse(line).unwrap();
        let name = text(&row["name"]);
        let kind = text(&row["kind"]);
        let mut errors = Vec::new();
        let missing_ask_user = kind == "transcript" && name == "reference-k4/execution-steer/final";
        known_cases += usize::from(missing_ask_user);
        if let Some(expected) = row.get("expected") {
            if let Err(error) = replay_value(kind, &row["input"], expected, keys.clone()) {
                errors.push(error);
            }
        } else {
            for config in array(&row["table"]) {
                errors.extend(replay_component(
                    kind,
                    &row["input"],
                    config,
                    keys.clone(),
                    &mut renders,
                    &mut known,
                    missing_ask_user,
                ));
            }
        }
        cases += 1;
        if !errors.is_empty() {
            failed_cases += 1;
            failures.push(format!(
                "{} {name}: {} differences\n{}",
                i + 1,
                errors.len(),
                errors.join("\n")
            ));
        }
    }
    assert_eq!(known, 24);
    eprintln!(
        "{}/{} transcript cases matched. {}/{} table renders matched. {known} differ only in the ask-user renderer.",
        cases - failed_cases - known_cases,
        cases,
        renders - known,
        renders
    );
    if std::env::var_os("FELAN_TUI_VIEW_DIFFS").is_some() {
        eprintln!("{}", failures.join("\n"));
    }
    assert!(
        failures.is_empty(),
        "{}",
        failures
            .iter()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn markdown_link_recordings_match() {
    let mut cases = 0;
    let mut frames = 0;
    for line in include_str!("../cases/hyperlinks.jsonl").lines() {
        let case = felan_json::parse(line).unwrap();
        let images = TerminalImagesHandle::default();
        let theme = theme("256color", "felan-dark");
        let mut assistant;
        let mut fusion;
        if case["element"].is_object() {
            let rows = case["rows"].as_u64().unwrap() as usize;
            fusion = Some(
                FusionView::new(
                    fusion_source(&case["element"], false).unwrap(),
                    theme,
                    Rc::new(move || rows),
                    None,
                )
                .with_terminal_images(images.clone()),
            );
            assistant = None;
        } else {
            let style = TranscriptStyle {
                theme: Rc::new({
                    let theme = theme.clone();
                    move || theme.clone()
                }),
                markdown: Rc::new(client_markdown_theme(move || theme.clone())),
                padding: 1,
                mermaid: MermaidMode::Off,
                transform_mermaid: None,
            };
            assistant = Some(
                TranscriptAssistant::new(
                    Rc::new(case["message"].clone()),
                    false,
                    case["streaming"] == true,
                    style,
                )
                .with_terminal_images(Some(images.clone())),
            );
            fusion = None;
        }
        for (index, step) in array(&case["steps"]).iter().enumerate() {
            if index != 0 {
                images.borrow_mut().set_capabilities(TerminalCapabilities {
                    hyperlinks: step["hyperlinks"] == true,
                    ..Default::default()
                });
            }
            let component: &mut dyn Component = if let Some(assistant) = &mut assistant {
                if let Some(message) = step.get("update") {
                    assistant.update_content(Rc::new(message.clone()), true);
                }
                assistant
            } else {
                fusion.as_mut().unwrap()
            };
            for (width, frame) in array(&case["widths"]).iter().zip(array(&step["frames"])) {
                let width = width.as_u64().unwrap() as usize;
                render(component, width, frame).unwrap_or_else(|error| {
                    panic!("{} step {index}, width {width}: {error}", case["name"])
                });
                frames += 1;
            }
        }
        cases += 1;
    }
    assert_eq!(cases, 3);
    eprintln!("{cases} Markdown link cases matched in {frames} frames.");
}
