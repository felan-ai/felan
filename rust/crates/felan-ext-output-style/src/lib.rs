//! Output style prompts and concise output savings.

mod instructions;
mod savings;

pub use instructions::load_output_style_instructions;

use async_trait::async_trait;
use felan_extension::{
    Extension, Init, Result,
    config::{CliName, ConfigDefinition, ConfigField, FieldType},
    hooks::{BeforeAgentStart, TurnEnd},
};
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputStyle {
    #[default]
    Concise,
    Explanatory,
    Custom,
}

impl OutputStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Concise => "concise",
            Self::Explanatory => "explanatory",
            Self::Custom => "custom",
        }
    }
}

pub const OUTPUT_STYLES: [OutputStyle; 3] = [
    OutputStyle::Concise,
    OutputStyle::Explanatory,
    OutputStyle::Custom,
];
pub const DEFAULT_OUTPUT_STYLE: OutputStyle = OutputStyle::Concise;

pub fn parse_output_style(value: Option<&Value>) -> Result<OutputStyle> {
    let Some(value) = value else {
        return Ok(DEFAULT_OUTPUT_STYLE);
    };
    OUTPUT_STYLES
        .into_iter()
        .find(|style| value == style.as_str())
        .ok_or_else(|| "outputStyle must be one of: concise, explanatory, custom".into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomOutputStyleSource<'a> {
    Inline(&'a str),
    File(&'a str),
}

pub fn resolve_custom_output_style_source<'a>(
    instructions: Option<&'a Value>,
    instructions_file: Option<&'a Value>,
) -> Result<CustomOutputStyleSource<'a>> {
    fn optional<'a>(value: Option<&'a Value>, field: &str) -> Result<Option<&'a str>> {
        value
            .map(|value| {
                value
                    .as_str()
                    .map(js_trim)
                    .ok_or_else(|| format!("outputStyle.{field} must be a string"))
            })
            .transpose()
            .map(|text| text.filter(|text| !text.is_empty()))
    }

    let inline = optional(instructions, "instructions")?;
    let file = optional(instructions_file, "instructionsFile")?;
    match (inline, file) {
        (Some(_), Some(_)) => Err(
            "outputStyle.instructions and outputStyle.instructionsFile cannot both be set".into(),
        ),
        (Some(text), None) => Ok(CustomOutputStyleSource::Inline(text)),
        (None, Some(path)) => Ok(CustomOutputStyleSource::File(path)),
        (None, None) => Err("outputStyle.instructions or outputStyle.instructionsFile must be a non-empty string when outputStyle is custom".into()),
    }
}

pub fn format_output_style_section(
    style: OutputStyle,
    instructions: Option<&Value>,
) -> Result<String> {
    format_section(style, instructions.and_then(Value::as_str))
}

fn format_section(style: OutputStyle, instructions: Option<&str>) -> Result<String> {
    match style {
        OutputStyle::Concise => Ok(include_str!("concise.md").into()),
        OutputStyle::Explanatory => Ok(include_str!("explanatory.md").into()),
        OutputStyle::Custom => {
            let instructions = instructions.map(js_trim).filter(|text| !text.is_empty()).ok_or(
                "outputStyle.instructions must be a non-empty string when outputStyle is custom",
            )?;
            Ok(format!(
                "## Output Style\n\n<output_style>\n{instructions}\n</output_style>"
            ))
        }
    }
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
}

pub fn output_style_config() -> ConfigDefinition {
    fn field(default: &str, description: &str, cli_name: &str) -> ConfigField {
        let mut field = ConfigField::new(FieldType::String, json!(default), description);
        field.cli_name = CliName::Named(cli_name.into());
        field
    }

    let mut style = field(
        DEFAULT_OUTPUT_STYLE.as_str(),
        "Response detail and explanation style",
        "output-style",
    );
    style.values = Some(OUTPUT_STYLES.map(|style| style.as_str().into()).to_vec());
    let instructions = field(
        "",
        "Custom system-prompt instructions used when output style is custom",
        "output-style-instructions",
    );
    let mut file = field(
        "",
        "Path to custom system-prompt instructions used when output style is custom",
        "output-style-instructions-file",
    );
    file.validate = Some(Arc::new(|value| {
        value
            .as_str()
            .filter(|path| path.contains('\0'))
            .map(|_| "must not contain NUL bytes".into())
    }));
    ConfigDefinition {
        id: "outputStyle".into(),
        title: "Output style".into(),
        fields: [
            ("style".into(), style),
            ("instructions".into(), instructions),
            ("instructionsFile".into(), file),
        ]
        .into_iter()
        .collect(),
    }
}

#[derive(Default)]
enum Selection {
    #[default]
    RuntimeConfig,
    InlineConfig,
    Fixed(OutputStyle, String),
}

#[derive(Default)]
pub struct OutputStyleExtension {
    selection: Selection,
}

impl OutputStyleExtension {
    pub fn with_style(style: OutputStyle, instructions: Option<&str>) -> Result<Self> {
        Ok(Self {
            selection: Selection::Fixed(style, format_section(style, instructions)?),
        })
    }

    pub fn inline_config() -> Self {
        Self {
            selection: Selection::InlineConfig,
        }
    }
}

#[async_trait]
impl Extension for OutputStyleExtension {
    fn name(&self) -> &str {
        "@felan-ai/ext-output-style"
    }

    fn config_definition(&self) -> Option<ConfigDefinition> {
        (!matches!(self.selection, Selection::Fixed(..))).then(output_style_config)
    }

    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let api = &init.api;
        let (style, section) = match &self.selection {
            Selection::Fixed(style, section) => (*style, section.clone()),
            mode => {
                let style =
                    parse_output_style(api.config.get("style").filter(|value| !value.is_null()))?;
                let section = if style == OutputStyle::Custom {
                    let source = resolve_custom_output_style_source(
                        api.config.get("instructions"),
                        api.config.get("instructionsFile"),
                    )?;
                    match source {
                        CustomOutputStyleSource::Inline(text) => format_section(style, Some(text))?,
                        CustomOutputStyleSource::File(_)
                            if matches!(mode, Selection::InlineConfig) =>
                        {
                            return Err("outputStyle.instructionsFile must be resolved by the host; pass the file contents as instructions".into());
                        }
                        CustomOutputStyleSource::File(path) => {
                            let text = load_output_style_instructions(
                                api.runtime.as_ref(),
                                &api.agent_dir,
                                path,
                            )
                            .await?;
                            format_section(style, Some(&text))?
                        }
                    }
                } else {
                    format_section(style, None)?
                };
                (style, section)
            }
        };
        api.registration.on::<BeforeAgentStart>(move |event, _| {
            event.edit_options(|options| {
                options
                    .sections
                    .insert("output_style".into(), section.clone())
            });
            Box::pin(async { Ok(None) })
        })?;
        if style == OutputStyle::Concise {
            let reporter = api.automation.savings.clone();
            api.registration.on::<TurnEnd>(move |event, ctx| {
                if let (Some(reporter), Some(model)) = (&reporter, &ctx.model)
                    && let Some(measurement) = savings::measure(model, &event.message)
                {
                    let reporter = reporter.clone();
                    tokio::spawn(async move {
                        let _ = reporter.report(measurement).await;
                    });
                }
                Box::pin(async { Ok(None) })
            })?;
        }
        Ok(())
    }
}
