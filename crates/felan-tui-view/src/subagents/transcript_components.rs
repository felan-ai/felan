use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::LazyLock,
};

use felan_tui_core::{
    Component, ComponentHandle, Container, Lines, MouseButton, MouseEvent, MouseEventType,
    MouseResponse, MouseResult, component_handle, lines,
    terminal_image::{ImageProtocol, TerminalImagesHandle},
    utils::strip_terminal_sequences,
};
use felan_tui_markdown::{
    DefaultTextStyle, Markdown, MarkdownOptions, MarkdownTheme, MarkdownTransform,
    StreamingMarkdown,
};
use felan_tui_widgets::{
    Box, Image, ImageContext, ImageOptions, ImageTheme, MouseRegion, Spacer, Text,
};
use regex::Regex;
use serde_json::Value;

use super::types::MermaidMode;
use crate::{
    markdown_view::MarkdownView,
    text::trim,
    theme::{Theme, ThemeBg, ThemeColor},
    thinking_groups::thinking_transform,
    tool_activity::{
        LocalToolDisplayMode, ToolActivityCall, ToolActivityGroupComponent, ToolActivityState,
        is_renderer_preserved,
    },
    transcript::string,
};

pub type ThemeSource = Rc<dyn Fn() -> Rc<Theme>>;
pub type MermaidTransform = Rc<dyn Fn(&str, usize, &Theme, bool) -> String>;

#[derive(Clone)]
pub struct TranscriptStyle {
    pub theme: ThemeSource,
    pub markdown: Rc<MarkdownTheme>,
    pub padding: usize,
    pub mermaid: MermaidMode,
    pub transform_mermaid: Option<MermaidTransform>,
}

impl TranscriptStyle {
    pub fn assistant_markdown(&self, theme: Rc<Theme>, streaming: bool) -> MarkdownOptions {
        let transform = self
            .transform_mermaid
            .clone()
            .filter(|_| self.mermaid.active(streaming))
            .map(|transform| {
                Rc::new(move |text: &str, width| transform(text, width, &theme, streaming))
                    as MarkdownTransform
            });
        MarkdownOptions {
            transform,
            ..Default::default()
        }
    }

    pub fn thinking(&self, text: &str, hidden: bool) -> ComponentHandle {
        self.thinking_with_terminal_images(text, hidden, None)
    }

    pub(crate) fn thinking_with_terminal_images(
        &self,
        text: &str,
        hidden: bool,
        images: Option<TerminalImagesHandle>,
    ) -> ComponentHandle {
        let theme = (self.theme)();
        if hidden {
            return component_handle(Text::new(
                theme.fg(ThemeColor::ThinkingText, &theme.italic("Thinking...")),
                self.padding,
                0,
                None,
            ));
        }
        let theme = self.theme.clone();
        let default = DefaultTextStyle {
            color: Some(Rc::new(move |text| {
                theme().fg(ThemeColor::ThinkingText, text)
            })),
            italic: true,
            ..Default::default()
        };
        component_handle(
            MarkdownView::new(Markdown::new(
                text,
                self.padding,
                0,
                self.markdown.clone(),
                Some(default),
                MarkdownOptions {
                    transform: Some(thinking_transform()),
                    ..Default::default()
                },
            ))
            .with_terminal_images(images),
        )
    }
}

struct TextPart {
    text: String,
    component: ComponentHandle,
    streaming: Option<Rc<RefCell<MarkdownView<StreamingMarkdown>>>>,
}

struct ThinkingPart {
    text: String,
    hidden: bool,
    component: ComponentHandle,
}

pub struct TranscriptAssistant {
    content: Container,
    message: Rc<Value>,
    style: TranscriptStyle,
    images: Option<TerminalImagesHandle>,
    rendered_theme: Option<Rc<Theme>>,
    default_hidden: bool,
    hidden: HashMap<usize, bool>,
    clicked: Rc<Cell<Option<usize>>>,
    streaming: bool,
    text_parts: Vec<TextPart>,
    thinking_parts: Vec<ThinkingPart>,
}

impl TranscriptAssistant {
    pub fn new(message: Rc<Value>, hidden: bool, streaming: bool, style: TranscriptStyle) -> Self {
        Self {
            content: Container::default(),
            message,
            style,
            images: None,
            rendered_theme: None,
            default_hidden: hidden,
            hidden: HashMap::new(),
            clicked: Rc::new(Cell::new(None)),
            streaming,
            text_parts: Vec::new(),
            thinking_parts: Vec::new(),
        }
    }

    pub fn with_terminal_images(mut self, images: Option<TerminalImagesHandle>) -> Self {
        self.images = images;
        self
    }

    pub fn update_content(&mut self, message: Rc<Value>, streaming: bool) {
        if Rc::ptr_eq(&self.message, &message) && self.streaming == streaming {
            return;
        }
        self.message = message;
        self.streaming = streaming;
        let theme = (self.style.theme)();
        self.rebuild(theme);
    }

    pub fn set_hide_thinking(&mut self, hidden: bool) {
        self.default_hidden = hidden;
        self.hidden.clear();
        self.rebuild((self.style.theme)());
    }

    fn rebuild(&mut self, theme: Rc<Theme>) {
        let same_theme = self
            .rendered_theme
            .as_ref()
            .is_some_and(|previous| Rc::ptr_eq(previous, &theme));
        let mut old_text = std::mem::take(&mut self.text_parts).into_iter();
        let mut old_thinking = std::mem::take(&mut self.thinking_parts).into_iter();
        self.content.clear();
        let parts = self.message["content"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let visible = |part: &Value| match part["type"].as_str() {
            Some("text") => !trim(string(&part["text"])).is_empty(),
            Some("thinking") => !trim(string(&part["thinking"])).is_empty(),
            _ => false,
        };
        let last = parts.iter().rposition(visible);
        if last.is_some() {
            self.content.add_child(component_handle(Spacer::new(1)));
        }
        let mut index = 0;
        while let Some(part) = parts.get(index) {
            if part["type"] == "text" && visible(part) {
                let text = trim(string(&part["text"]));
                let previous = old_text.next().filter(|previous| {
                    same_theme && previous.streaming.is_some() == self.streaming
                });
                let entry = if let Some(mut previous) = previous
                    .filter(|previous| previous.text == text || previous.streaming.is_some())
                {
                    if previous.text != text {
                        text.clone_into(&mut previous.text);
                        previous
                            .streaming
                            .as_ref()
                            .expect("streaming text part")
                            .borrow_mut()
                            .set_text(text);
                    }
                    previous
                } else {
                    let options = self.style.assistant_markdown(theme.clone(), self.streaming);
                    let (component, streaming): (ComponentHandle, _) = if self.streaming {
                        let streaming = component_handle(
                            MarkdownView::streaming(StreamingMarkdown::new(
                                text,
                                self.style.padding,
                                self.style.markdown.clone(),
                                options,
                            ))
                            .with_terminal_images(self.images.clone()),
                        );
                        (streaming.clone(), Some(streaming))
                    } else {
                        (
                            component_handle(
                                MarkdownView::new(Markdown::new(
                                    text,
                                    self.style.padding,
                                    0,
                                    self.style.markdown.clone(),
                                    None,
                                    options,
                                ))
                                .with_terminal_images(self.images.clone()),
                            ),
                            None,
                        )
                    };
                    TextPart {
                        text: text.into(),
                        component,
                        streaming,
                    }
                };
                self.content.add_child(entry.component.clone());
                self.text_parts.push(entry);
            } else if part["type"] == "thinking" {
                let start = index;
                while parts
                    .get(index + 1)
                    .is_some_and(|part| part["type"] == "thinking")
                {
                    index += 1;
                }
                let text = parts[start..=index]
                    .iter()
                    .map(|part| string(&part["thinking"]))
                    .filter(|text| !trim(text).is_empty())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                if !text.is_empty() {
                    let run = self.thinking_parts.len();
                    let hidden = self
                        .hidden
                        .get(&run)
                        .copied()
                        .unwrap_or(self.default_hidden);
                    let previous = old_thinking.next().filter(|previous| {
                        same_theme && previous.text == text && previous.hidden == hidden
                    });
                    let entry = previous.unwrap_or_else(|| {
                        let clicked = self.clicked.clone();
                        let component = component_handle(MouseRegion::new(
                            self.style.thinking_with_terminal_images(
                                &text,
                                hidden,
                                self.images.clone(),
                            ),
                            std::boxed::Box::new(move |event| {
                                if event.kind != MouseEventType::Click
                                    || event.button != MouseButton::Left
                                {
                                    return None;
                                }
                                clicked.set(Some(run));
                                Some(MouseResult {
                                    handled: true,
                                    ..Default::default()
                                })
                            }),
                        ));
                        ThinkingPart {
                            text,
                            hidden,
                            component,
                        }
                    });
                    self.content.add_child(entry.component.clone());
                    self.thinking_parts.push(entry);
                    if last.is_some_and(|last| last > index) {
                        self.content.add_child(component_handle(Spacer::new(1)));
                    }
                }
            }
            index += 1;
        }
        let has_tools = parts.iter().any(|part| part["type"] == "toolCall");
        let error = match self.message["stopReason"].as_str() {
            Some("length") => Some("Response was truncated before completion.".into()),
            Some("aborted") if !has_tools => Some("Interrupted".into()),
            Some("error") if !has_tools => Some(format!(
                "Error: {}",
                self.message["errorMessage"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                    .unwrap_or("Unknown error")
            )),
            _ => None,
        };
        if let Some(error) = error {
            self.content.add_child(component_handle(Spacer::new(1)));
            self.content.add_child(component_handle(Text::new(
                theme.fg(ThemeColor::Error, &strip_terminal_sequences(&error)),
                self.style.padding,
                0,
                None,
            )));
        }
        self.rendered_theme = Some(theme);
    }
}

impl Component for TranscriptAssistant {
    fn render(&mut self, width: usize) -> Lines {
        let theme = (self.style.theme)();
        if self
            .rendered_theme
            .as_ref()
            .is_none_or(|current| !Rc::ptr_eq(current, &theme))
        {
            self.rebuild(theme);
        }
        self.content.render(width)
    }
    fn invalidate(&mut self) {
        self.rendered_theme = None;
        self.content.invalidate();
    }
    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        let response = self.content.handle_mouse(event);
        if let Some(run) = self.clicked.take() {
            let hidden = self
                .hidden
                .get(&run)
                .copied()
                .unwrap_or(self.default_hidden);
            self.hidden.insert(run, !hidden);
            self.rebuild((self.style.theme)());
        }
        response
    }
}

pub struct SkillBlock<'a> {
    pub name: &'a str,
    pub content: &'a str,
    pub user_message: &'a str,
}

pub fn parse_skill_block(text: &str) -> Option<SkillBlock<'_>> {
    static SKILL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?s)^<skill name="([^"]+)" location="[^"]+">\n(.*?)\n</skill>(?:\n\n(.+))?$"#)
            .expect("valid skill message pattern")
    });
    let captures = SKILL.captures(text)?;
    Some(SkillBlock {
        name: captures.get(1)?.as_str(),
        content: captures.get(2)?.as_str(),
        user_message: captures.get(3).map_or("", |m| trim(m.as_str())),
    })
}

pub struct TranscriptSkillInvocation {
    name: String,
    content: String,
    style: TranscriptStyle,
    hint: Rc<dyn Fn() -> String>,
    expanded: bool,
    rendered: Option<(Rc<Theme>, Box)>,
    images: Option<TerminalImagesHandle>,
}

impl TranscriptSkillInvocation {
    pub fn new(
        skill: &SkillBlock<'_>,
        style: TranscriptStyle,
        hint: Rc<dyn Fn() -> String>,
    ) -> Self {
        Self {
            name: skill.name.into(),
            content: skill.content.into(),
            style,
            hint,
            expanded: false,
            rendered: None,
            images: None,
        }
    }
    pub fn with_terminal_images(mut self, images: Option<TerminalImagesHandle>) -> Self {
        self.images = images;
        self
    }

    pub fn set_expanded(&mut self, expanded: bool) {
        if expanded != self.expanded {
            self.expanded = expanded;
            self.invalidate();
        }
    }
}

impl Component for TranscriptSkillInvocation {
    fn render(&mut self, width: usize) -> Lines {
        let theme = (self.style.theme)();
        if self
            .rendered
            .as_ref()
            .is_none_or(|(current, _)| !Rc::ptr_eq(current, &theme))
        {
            let mut display = message_box(&self.style, ThemeBg::CustomMessageBg);
            let label = theme.fg(ThemeColor::CustomMessageLabel, &theme.bold("[skill]"));
            if self.expanded {
                display.add_child(component_handle(Text::new(label, 0, 0, None)));
                let theme_source = self.style.theme.clone();
                let default = DefaultTextStyle {
                    color: Some(Rc::new(move |value| {
                        theme_source().fg(ThemeColor::CustomMessageText, value)
                    })),
                    ..Default::default()
                };
                display.add_child(component_handle(
                    MarkdownView::new(Markdown::new(
                        format!("**{}**\n\n{}", self.name, self.content),
                        0,
                        0,
                        self.style.markdown.clone(),
                        Some(default),
                        Default::default(),
                    ))
                    .with_terminal_images(self.images.clone()),
                ));
            } else {
                let hint = format!(" ({} to expand)", (self.hint)());
                display.add_child(component_handle(Text::new(
                    format!(
                        "{label} {}{}",
                        theme.fg(ThemeColor::CustomMessageText, &self.name),
                        theme.fg(ThemeColor::Dim, &hint)
                    ),
                    0,
                    0,
                    None,
                )));
            }
            self.rendered = Some((theme, display));
        }
        self.rendered
            .as_mut()
            .expect("skill block content")
            .1
            .render(width)
    }
    fn invalidate(&mut self) {
        self.rendered = None;
    }
    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        if event.kind != MouseEventType::Click
            || event.button != MouseButton::Left
            || event.y <= 0
            || event.y as usize + 1 >= event.height
            || event.x < self.style.padding as isize
            || event.x as usize >= event.width.saturating_sub(self.style.padding)
        {
            return None;
        }
        self.set_expanded(!self.expanded);
        Some(MouseResponse::Direct(MouseResult {
            handled: true,
            ..Default::default()
        }))
    }
}

fn message_box(style: &TranscriptStyle, color: ThemeBg) -> Box {
    let theme = style.theme.clone();
    Box::new(
        style.padding,
        1,
        Some(Rc::new(move |text| theme().bg(color, text))),
    )
}

pub struct ToolRenderContext<'a> {
    pub cwd: &'a str,
    pub expanded: bool,
    pub execution_started: bool,
    pub args_complete: bool,
    pub output_pad: usize,
    pub show_images: bool,
}

pub type ToolRenderer =
    Rc<dyn Fn(&ToolActivityCall, &Theme, &ToolRenderContext<'_>) -> Option<ComponentHandle>>;
#[derive(Clone, Default)]
pub struct AgentToolPresentation {
    pub render_call: Option<ToolRenderer>,
    pub render_result: Option<ToolRenderer>,
    pub own_shell: bool,
}

struct ToolDraw {
    call_revision: u64,
    image_protocol: Option<ImageProtocol>,
    theme: Rc<Theme>,
    body: ComponentHandle,
}

pub struct TranscriptTool {
    id: String,
    state: Rc<RefCell<ToolActivityState>>,
    style: TranscriptStyle,
    definition: AgentToolPresentation,
    hint: Rc<dyn Fn() -> String>,
    expanded: bool,
    started: bool,
    args_complete: bool,
    image_width_cells: usize,
    images: Option<Rc<ImageContext>>,
    grouped: Option<ToolActivityGroupComponent>,
    individual: Option<ToolDraw>,
    grouped_images: Option<(u64, ImageProtocol, Container)>,
    lines: Option<(usize, Lines, Lines, Lines)>,
}

impl TranscriptTool {
    pub fn new(
        id: String,
        state: Rc<RefCell<ToolActivityState>>,
        style: TranscriptStyle,
        definition: AgentToolPresentation,
        hint: Rc<dyn Fn() -> String>,
    ) -> Self {
        Self {
            id,
            state,
            style,
            definition,
            hint,
            expanded: false,
            started: false,
            args_complete: true,
            image_width_cells: 0,
            images: None,
            grouped: None,
            individual: None,
            grouped_images: None,
            lines: None,
        }
    }
    pub fn set_expanded(&mut self, expanded: bool) {
        if self.expanded != expanded {
            self.expanded = expanded;
            if let Some(group) = &mut self.grouped {
                group.set_expanded(expanded);
            }
            self.individual = None;
        }
    }
    pub fn set_execution_started(&mut self, started: bool) {
        if started != self.started {
            self.started = started;
            self.individual = None;
        }
    }
    pub fn set_args_complete(&mut self, complete: bool) {
        if complete != self.args_complete {
            self.args_complete = complete;
            self.individual = None;
        }
    }
    pub fn set_images(&mut self, context: Option<Rc<ImageContext>>, cells: usize) {
        self.images = context;
        self.image_width_cells = cells;
        self.individual = None;
        self.grouped_images = None;
    }

    fn build_individual(
        &self,
        call: &ToolActivityCall,
        theme: &Rc<Theme>,
        cwd: &str,
        render_images: bool,
    ) -> ComponentHandle {
        let context = ToolRenderContext {
            cwd,
            expanded: self.expanded,
            execution_started: self.started,
            args_complete: self.args_complete,
            output_pad: self.style.padding,
            show_images: self.images.is_some(),
        };
        let header = self
            .definition
            .render_call
            .as_ref()
            .and_then(|render| render(call, theme, &context))
            .unwrap_or_else(|| {
                let mut title = theme.fg(ThemeColor::ToolTitle, &theme.bold(&call.name));
                if let Some(args) = &call.args
                    && args.as_object().is_none_or(|object| !object.is_empty())
                {
                    title.push('\n');
                    title.push_str(&strip_terminal_sequences(&felan_json::to_string_pretty(
                        args,
                    )));
                }
                component_handle(Text::new(title, 0, 0, None))
            });
        let mut children = vec![header];
        if let Some(result) = &call.result {
            let component = self
                .definition
                .render_result
                .as_ref()
                .and_then(|render| render(call, theme, &context))
                .or_else(|| {
                    let mut output = Vec::new();
                    for part in &result.content {
                        match part["type"].as_str() {
                            Some("text") => output.push(string(&part["text"]).into()),
                            Some("image") if !render_images => output.push(format!(
                                "[Image: {}]",
                                part["mimeType"].as_str().unwrap_or("unknown")
                            )),
                            _ => (),
                        }
                    }
                    let output = output.join("\n");
                    if output.is_empty() {
                        return None;
                    }
                    let output = strip_terminal_sequences(&output);
                    let count = output.split('\n').count();
                    let shown = if self.expanded { count } else { 10.min(count) };
                    let preview = output
                        .split('\n')
                        .take(shown)
                        .collect::<Vec<_>>()
                        .join("\n");
                    let mut text = theme.fg(ThemeColor::ToolOutput, &preview);
                    if shown < count {
                        text.push_str(&theme.fg(
                            ThemeColor::Muted,
                            &format!(
                                "\n... ({} more lines, {} to expand)",
                                count - shown,
                                (self.hint)()
                            ),
                        ));
                    }
                    Some(component_handle(Text::new(text, 0, 0, None)))
                });
            children.extend(component);
        }
        let mut display = Container::default();
        if self.definition.own_shell {
            let mut body = Container::default();
            body.children = children;
            display.add_child(component_handle(PrefixLine { body, cache: None }));
        } else {
            let color = if call.result.is_none() || call.is_partial {
                ThemeBg::ToolPendingBg
            } else if call.is_error {
                ThemeBg::ToolErrorBg
            } else {
                ThemeBg::ToolSuccessBg
            };
            let mut body = message_box(&self.style, color);
            body.children = children;
            display.add_child(component_handle(Spacer::new(1)));
            display.add_child(component_handle(body));
        }
        if render_images {
            display.children.extend(self.image_children(call));
        }
        component_handle(display)
    }
    fn image_children(&self, call: &ToolActivityCall) -> Vec<ComponentHandle> {
        let mut children = Vec::new();
        if let (Some(images), Some(result)) = (&self.images, &call.result) {
            for part in result.content.iter().filter(|part| part["type"] == "image") {
                let data = string(&part["data"]);
                let mime = string(&part["mimeType"]);
                if data.is_empty() || mime.is_empty() {
                    continue;
                }
                let theme = self.style.theme.clone();
                let image = Image::new(
                    images.clone(),
                    data,
                    mime,
                    ImageTheme {
                        fallback_color: Rc::new(move |text| {
                            theme().fg(ThemeColor::ToolOutput, text)
                        }),
                    },
                    ImageOptions {
                        max_width_cells: Some(self.image_width_cells as f64),
                        ..Default::default()
                    },
                    None,
                );
                children.push(component_handle(Spacer::new(1)) as ComponentHandle);
                children.push(component_handle(image));
            }
        }
        children
    }
}

impl Component for TranscriptTool {
    fn render(&mut self, width: usize) -> Lines {
        let theme = (self.style.theme)();
        let state = self.state.borrow();
        let Some(call) = state.call(&self.id) else {
            return Lines::default();
        };
        let image_protocol = self
            .images
            .as_ref()
            .and_then(|images| images.terminal_images.borrow().capabilities()?.images);
        if state.mode() == LocalToolDisplayMode::Grouped && !is_renderer_preserved(&call.name) {
            let anchor = state
                .placement(&self.id)
                .is_some_and(|placement| placement.anchor);
            let image_lines =
                if let Some(protocol) = image_protocol {
                    if self.grouped_images.as_ref().is_none_or(|(rev, cached, _)| {
                        *rev != call.revision() || *cached != protocol
                    }) {
                        let mut content = Container::default();
                        content.children = self.image_children(call);
                        self.grouped_images = Some((call.revision(), protocol, content));
                    }
                    self.grouped_images
                        .as_mut()
                        .expect("grouped image component")
                        .2
                        .render(width)
                } else {
                    Lines::default()
                };
            if !anchor {
                return image_lines;
            }
            drop(state);
            let group = self.grouped.get_or_insert_with(|| {
                ToolActivityGroupComponent::new(
                    self.state.clone(),
                    self.id.clone(),
                    theme.clone(),
                    self.expanded,
                    self.style.padding,
                )
            });
            group.set_theme(theme);
            let rendered = group.render(width);
            if let Some((cached_width, cache, images, lines)) = &self.lines
                && *cached_width == width
                && Rc::ptr_eq(cache, &rendered)
                && (Rc::ptr_eq(images, &image_lines) || images.is_empty() && image_lines.is_empty())
            {
                return lines.clone();
            }
            let result = if rendered.is_empty() {
                image_lines.clone()
            } else {
                lines(
                    std::iter::once(Rc::from(""))
                        .chain(rendered.iter().cloned())
                        .chain(image_lines.iter().cloned()),
                )
            };
            self.lines = Some((width, rendered, image_lines, result.clone()));
            return result;
        }
        if self.individual.as_ref().is_none_or(|draw| {
            draw.call_revision != call.revision()
                || draw.image_protocol != image_protocol
                || !Rc::ptr_eq(&draw.theme, &theme)
        }) {
            self.individual = Some(ToolDraw {
                call_revision: call.revision(),
                body: self.build_individual(call, &theme, state.cwd(), image_protocol.is_some()),
                image_protocol,
                theme,
            });
        }
        drop(state);
        self.individual
            .as_ref()
            .expect("individual tool display")
            .body
            .borrow_mut()
            .render(width)
    }
    fn invalidate(&mut self) {
        self.individual = None;
        if let Some((_, _, images)) = &mut self.grouped_images {
            images.invalidate();
        }
        if let Some(group) = &mut self.grouped {
            group.invalidate();
        }
    }
    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        if event.kind != MouseEventType::Click
            || event.button != MouseButton::Left
            || event.y == 0
            || !self
                .state
                .borrow()
                .call(&self.id)
                .is_some_and(|call| call.result.is_some())
        {
            return None;
        }
        self.set_expanded(!self.expanded);
        Some(MouseResponse::Direct(MouseResult {
            handled: true,
            ..Default::default()
        }))
    }
}

struct PrefixLine {
    body: Container,
    cache: Option<(Lines, Lines)>,
}
impl Component for PrefixLine {
    fn render(&mut self, width: usize) -> Lines {
        let body = self.body.render(width);
        if body.is_empty() {
            return body;
        }
        if let Some((previous, output)) = &self.cache
            && Rc::ptr_eq(&body, previous)
        {
            return output.clone();
        }
        let output = lines(std::iter::once(Rc::from("")).chain(body.iter().cloned()));
        self.cache = Some((body, output.clone()));
        output
    }
    fn invalidate(&mut self) {
        self.body.invalidate();
        self.cache = None;
    }
}
