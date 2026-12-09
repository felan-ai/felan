use std::{collections::HashSet, future::Future, rc::Rc};

use felan_client::{
    Result,
    ui::{Choice, GenericUiDriver, ui_text},
};
use felan_tui_core::{Component, Lines, lines};
use felan_tui_input::matches_key;
use felan_tui_markdown::{Markdown, MarkdownTheme, Style};
use felan_tui_view::markdown_view::MarkdownView;
use felan_tui_view::theme::ThemeColor;
use felan_tui_widgets::Text;
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use crate::{
    CustomAnswer, CustomDialog, DialogOptions, FormEnvironment, FormHost, NoticeLevel,
    host::invalid,
    preferences::{js_string, trim},
};

pub struct GenericTuiDriver<'a, H>(&'a H);

pub fn create_generic_tui_driver<H: FormHost>(ui: &H) -> GenericTuiDriver<'_, H> {
    GenericTuiDriver(ui)
}

const READ_HINT: &str = "↑/↓ scroll · PgUp/PgDn page · Enter continue · Esc dismiss";

pub(crate) struct ReadText {
    component: MarkdownView,
    hint: Text,
    offset: isize,
    env: FormEnvironment,
    finish: Option<Box<dyn FnOnce(bool)>>,
}

impl ReadText {
    pub fn new(message: &str, env: FormEnvironment, finish: impl FnOnce(bool) + 'static) -> Self {
        let style = |color| -> Style {
            let theme = env.theme.clone();
            Rc::new(move |text| theme.fg(color, text))
        };
        let plain = style(ThemeColor::Text);
        let bold = {
            let theme = env.theme.clone();
            Rc::new(move |text: &str| theme.bold(text))
        };
        let theme = Rc::new(MarkdownTheme {
            heading: plain.clone(),
            link: style(ThemeColor::MdLink),
            link_url: style(ThemeColor::MdLinkUrl),
            code: plain.clone(),
            code_block: plain.clone(),
            code_block_border: plain.clone(),
            quote: plain.clone(),
            quote_border: plain.clone(),
            hr: plain.clone(),
            list_bullet: plain.clone(),
            bold,
            italic: plain.clone(),
            strikethrough: plain.clone(),
            underline: plain,
            ..Default::default()
        });
        let component = MarkdownView::new(Markdown::new(
            ui_text(message),
            1,
            0,
            theme,
            None,
            Default::default(),
        ))
        .with_terminal_images(Some(env.terminal_images.clone()));
        Self {
            component,
            hint: Text::new(READ_HINT, 1, 0, None),
            offset: 0,
            env,
            finish: Some(Box::new(finish)),
        }
    }

    fn height(&self) -> usize {
        self.env.tui.terminal_rows().saturating_sub(6).max(1)
    }
}

impl Component for ReadText {
    fn render(&mut self, width: usize) -> Lines {
        let width = width.max(1);
        let rows = self.component.render(width);
        let height = self.height();
        self.offset = self
            .offset
            .clamp(0, rows.len().saturating_sub(height) as isize);
        let hint = self.hint.render(width);
        lines(
            rows.iter()
                .skip(self.offset as usize)
                .take(height)
                .chain(hint.iter())
                .cloned(),
        )
    }

    fn invalidate(&mut self) {
        self.component.invalidate();
    }

    fn handle_input(&mut self, data: &str) {
        let key = |id| matches_key(data.as_bytes(), id);
        if key("escape") || key("return") {
            if let Some(finish) = self.finish.take() {
                finish(key("return"));
            }
        } else {
            if key("up") {
                self.offset -= 1;
            }
            if key("down") {
                self.offset += 1;
            }
            if key("pageUp") {
                self.offset -= self.height() as isize;
            }
            if key("pageDown") {
                self.offset += self.height() as isize;
            }
            self.env.tui.request_render();
        }
    }
    fn handles_input(&self) -> bool {
        true
    }

    fn captures_viewport_input(&self) -> bool {
        true
    }
}

async fn read_text(ui: &impl FormHost, message: &str, signal: &CancellationToken) -> Result<bool> {
    if signal.is_cancelled() {
        return Ok(false);
    }
    match ui
        .custom(CustomDialog::read(message.into()), signal)
        .await?
    {
        Some(CustomAnswer::Read(answer)) => Ok(answer),
        Some(CustomAnswer::Ask(_)) => Err(invalid("Unexpected form result.")),
        None => Ok(false),
    }
}

fn numbered(choices: &[Choice]) -> Vec<String> {
    choices
        .iter()
        .enumerate()
        .map(|(i, choice)| format!("{}. {}", i + 1, choice.label))
        .collect()
}

impl<H: FormHost> GenericTuiDriver<'_, H> {
    async fn pick(
        &self,
        title: &str,
        choices: &[Choice],
        labels: &[String],
        signal: &CancellationToken,
    ) -> Result<Option<String>> {
        let selected = self
            .0
            .select(title, labels, DialogOptions::default(), signal)
            .await?;
        let Some(selected) = selected.filter(|_| !signal.is_cancelled()) else {
            return Ok(None);
        };
        let index = labels
            .iter()
            .position(|label| *label == selected)
            .ok_or_else(|| invalid("Unknown UI selection."))?;
        Ok(Some(choices[index].id.clone()))
    }
}

impl<H: FormHost> GenericUiDriver for GenericTuiDriver<'_, H> {
    async fn choose(
        &self,
        message: &str,
        choices: &[Choice],
        signal: &CancellationToken,
    ) -> Result<Option<String>> {
        if !read_text(self.0, message, signal).await? {
            return Ok(None);
        }
        self.pick("Choose an action", choices, &numbered(choices), signal)
            .await
    }

    fn decide(
        &self,
        title: &str,
        message: &str,
        choices: &[Choice],
        signal: &CancellationToken,
    ) -> Option<impl Future<Output = Result<Option<String>>> + Send> {
        Some(async move {
            let heading = if message.is_empty() {
                title.into()
            } else {
                format!("{title}\n\n{message}")
            };
            let mut seen = HashSet::new();
            let labels = if choices.iter().all(|choice| seen.insert(&choice.label)) {
                choices.iter().map(|choice| choice.label.clone()).collect()
            } else {
                numbered(choices)
            };
            self.pick(&heading, choices, &labels, signal).await
        })
    }

    async fn display(&self, message: &str, signal: &CancellationToken) -> Result<()> {
        read_text(self.0, message, signal).await?;
        Ok(())
    }

    async fn fields(
        &self,
        message: &str,
        input: &Value,
        signal: &CancellationToken,
    ) -> Result<Option<Value>> {
        let mut values = Map::new();
        let mut nonfinite = false;
        let title = ui_text(message);
        let defaults = &input["defaults"];
        for field in input["fields"].as_array().into_iter().flatten() {
            if signal.is_cancelled() {
                return Ok(None);
            }
            let id = string(&field["id"]);
            let title = format!("{title}\n{}", ui_text(string(&field["label"])));
            let initial = defaults.get(id);
            let ui = self.0;
            if field["required"] != true {
                let choices = ["Enter a value".into(), "Omit this field".into()];
                let Some(presence) = ui
                    .select(&title, &choices, DialogOptions::default(), signal)
                    .await?
                else {
                    return Ok(None);
                };
                if presence == "Omit this field" {
                    continue;
                }
            }
            let kind = string(&field["kind"]);
            let options = field["options"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let result = match kind {
                "enum" | "boolean" => {
                    let options: Vec<_> = if kind == "boolean" {
                        vec![("false", "No"), ("true", "Yes")]
                    } else {
                        options
                            .iter()
                            .map(|o| (string(&o["id"]), string(&o["label"])))
                            .collect()
                    };
                    let initial = initial.map_or_else(|| "undefined".into(), js_string);
                    let labels: Vec<_> = options
                        .iter()
                        .enumerate()
                        .map(|(i, (id, label))| {
                            format!(
                                "{}. {}{}",
                                i + 1,
                                ui_text(label),
                                if *id == initial { " (default)" } else { "" }
                            )
                        })
                        .collect();
                    let Some(result) = ui
                        .select(&title, &labels, DialogOptions::default(), signal)
                        .await?
                    else {
                        return Ok(None);
                    };
                    let index = labels
                        .iter()
                        .position(|label| *label == result)
                        .ok_or_else(|| invalid("Unknown field selection."))?;
                    if kind == "boolean" {
                        Value::Bool(options[index].0 == "true")
                    } else {
                        options[index].0.into()
                    }
                }
                "multi_select" => {
                    let mut selected = Vec::new();
                    for entry in initial.and_then(Value::as_array).into_iter().flatten() {
                        if !selected.contains(&entry) {
                            selected.push(entry);
                        }
                    }
                    let mut labels = Vec::with_capacity(options.len() + 1);
                    let max = field["maxSelections"].as_u64().unwrap_or(0) as usize;
                    while !signal.is_cancelled() {
                        labels.clear();
                        labels.extend(options.iter().enumerate().map(|(index, option)| {
                            format!(
                                "{}. [{}] {}",
                                index + 1,
                                if selected.contains(&&option["id"]) {
                                    'x'
                                } else {
                                    ' '
                                },
                                ui_text(string(&option["label"]))
                            )
                        }));
                        labels.push("Done".into());
                        let Some(result) = ui
                            .select(&title, &labels, DialogOptions::default(), signal)
                            .await?
                        else {
                            return Ok(None);
                        };
                        if result == "Done" {
                            break;
                        }
                        let id = labels
                            .iter()
                            .position(|label| *label == result)
                            .and_then(|index| options.get(index))
                            .map(|opt| &opt["id"])
                            .ok_or_else(|| invalid("Unknown multi-selection."))?;
                        if let Some(index) = selected.iter().position(|&old| old == id) {
                            selected.remove(index);
                        } else if selected.len() < max {
                            selected.push(id);
                        } else {
                            ui.notify(
                                &format!("Select at most {max} options."),
                                NoticeLevel::Warning,
                            );
                        }
                    }
                    Value::Array(selected.into_iter().cloned().collect())
                }
                _ => {
                    let initial = initial.map_or_else(String::new, js_string);
                    let result = if kind == "string" && field["multiline"] == true {
                        ui.editor(&title, &initial, signal).await?
                    } else {
                        let placeholder = (kind == "string")
                            .then(|| field["placeholder"].as_str())
                            .flatten();
                        ui.input(
                            &title,
                            DialogOptions {
                                initial_value: Some(&initial),
                                placeholder,
                                ..Default::default()
                            },
                            signal,
                        )
                        .await?
                    };
                    let Some(result) = result else {
                        return Ok(None);
                    };
                    if kind == "number" {
                        let value = trim(&result);
                        if value.is_empty() {
                            return Err(invalid("A number is required."));
                        }
                        let number = js_number(value);
                        nonfinite |= !number.is_finite();
                        Value::from(number)
                    } else {
                        result.into()
                    }
                }
            };
            values.insert(id.into(), result);
        }
        if signal.is_cancelled() {
            Ok(None)
        } else if nonfinite {
            Err(invalid("Expected finite, acyclic JSON data"))
        } else {
            Ok(Some(Value::Object(values)))
        }
    }
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn js_number(value: &str) -> f64 {
    if matches!(value, "Infinity" | "+Infinity" | "-Infinity") {
        return if value.starts_with('-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
    }
    let bits = match value.as_bytes() {
        [b'0', b'x' | b'X', ..] => 4,
        [b'0', b'o' | b'O', ..] => 3,
        [b'0', b'b' | b'B', ..] => 1,
        _ => {
            return if value
                .bytes()
                .all(|c| matches!(c, b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-'))
            {
                value.parse().unwrap_or(f64::NAN)
            } else {
                f64::NAN
            };
        }
    };
    if value.len() == 2 {
        return f64::NAN;
    }
    let mut significant = 0u64;
    let mut count = 0i32;
    let mut sticky = false;
    for c in value[2..].chars() {
        let Some(digit) = c.to_digit(1 << bits) else {
            return f64::NAN;
        };
        for shift in (0..bits).rev() {
            let one = digit & (1 << shift) != 0;
            if count == 0 && !one {
                continue;
            }
            count = count.saturating_add(1);
            if count <= 54 {
                significant = significant * 2 + u64::from(one);
            } else {
                sticky |= one;
            }
        }
    }
    if count <= 53 {
        return significant as f64;
    }
    let rounded =
        (significant >> 1) + u64::from(significant & 1 == 1 && (sticky || significant & 2 != 0));
    rounded as f64 * 2f64.powi(count - 53)
}
