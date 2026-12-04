use std::{cell::RefCell, collections::VecDeque, rc::Rc};

use felan_tui_core::{
    Component, Lines, lines,
    terminal_image::{
        ImageDimensions, ImageProtocol, ImageRenderOptions, TerminalCapabilities,
        TerminalEnvironment, TerminalImagesHandle, allocate_image_id, get_image_dimensions,
        get_png_dimensions, image_fallback,
    },
    utils::truncate_to_width,
};

use crate::Style;

pub type ImageTranscoder = Rc<dyn Fn(&str, &str) -> Option<Rc<str>>>;

type Capabilities = dyn Fn() -> TerminalCapabilities;

#[derive(Default)]
struct Transcoding {
    transcoder: Option<ImageTranscoder>,
    entries: VecDeque<(Rc<str>, Option<Rc<str>>)>,
}

pub struct ImageContext {
    pub terminal_images: TerminalImagesHandle,
    capabilities: Rc<Capabilities>,
    home: Option<String>,
    transcoding: RefCell<Transcoding>,
}

impl ImageContext {
    pub fn new(
        terminal_images: TerminalImagesHandle,
        environment: impl TerminalEnvironment + 'static,
        home: Option<String>,
    ) -> Self {
        let images = terminal_images.clone();
        Self {
            terminal_images,
            capabilities: Rc::new(move || images.borrow_mut().get_capabilities(&environment)),
            home,
            transcoding: RefCell::default(),
        }
    }

    pub fn set_image_transcoder(&self, transcoder: Option<ImageTranscoder>) {
        *self.transcoding.borrow_mut() = Transcoding {
            transcoder,
            entries: VecDeque::new(),
        };
    }

    fn to_png(&self, data: &Rc<str>, mime: &str) -> Option<Rc<str>> {
        let transcoder = {
            let mut state = self.transcoding.borrow_mut();
            if let Some(index) = state
                .entries
                .iter()
                .position(|(key, _)| Rc::ptr_eq(key, data) || key == data)
                && let Some(entry) = state.entries.remove(index)
            {
                let result = entry.1.clone();
                state.entries.push_back(entry);
                return result;
            }
            state.transcoder.clone()?
        };
        let png = transcoder(data, mime);
        let mut state = self.transcoding.borrow_mut();
        state.entries.push_back((data.clone(), png.clone()));
        if state.entries.len() > 32 {
            state.entries.pop_front();
        }
        png
    }
}

#[derive(Clone)]
pub struct ImageTheme {
    pub fallback_color: Style,
}

impl Default for ImageTheme {
    fn default() -> Self {
        Self {
            fallback_color: Rc::new(str::to_owned),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ImageOptions {
    pub max_width_cells: Option<f64>,
    pub max_height_cells: Option<f64>,
    pub filename: Option<String>,
    pub image_id: Option<u32>,
}

pub struct Image {
    context: Rc<ImageContext>,
    base64_data: Rc<str>,
    mime_type: String,
    dimensions: ImageDimensions,
    theme: ImageTheme,
    options: ImageOptions,
    image_id: Option<u32>,
    png_data: Option<(Rc<str>, ImageDimensions)>,
    cached: Option<(usize, Lines)>,
}

impl Image {
    pub fn new(
        context: Rc<ImageContext>,
        base64_data: impl Into<Rc<str>>,
        mime_type: impl Into<String>,
        theme: ImageTheme,
        options: ImageOptions,
        dimensions: Option<ImageDimensions>,
    ) -> Self {
        let base64_data = base64_data.into();
        let mime_type = mime_type.into();
        let dimensions = dimensions
            .or_else(|| get_image_dimensions(&base64_data, &mime_type))
            .unwrap_or(ImageDimensions {
                width_px: 800,
                height_px: 600,
            });
        Self {
            context,
            base64_data,
            mime_type,
            dimensions,
            theme,
            image_id: options.image_id,
            options,
            png_data: None,
            cached: None,
        }
    }

    pub fn get_image_id(&self) -> Option<u32> {
        self.image_id
    }

    fn render_image(&mut self, width: usize, caps: TerminalCapabilities) -> Option<Lines> {
        let protocol = caps.images?;
        let max_width = (width as f64 - 2.0)
            .min(self.options.max_width_cells.unwrap_or(60.0))
            .max(1.0);
        let cell = self.context.terminal_images.borrow().get_cell_dimensions();
        let max_height = self.options.max_height_cells.unwrap_or_else(|| {
            (max_width * f64::from(cell.width_px) / f64::from(cell.height_px))
                .ceil()
                .max(1.0)
        });
        let (data, dimensions) = if protocol == ImageProtocol::Kitty
            && self.mime_type != "image/png"
        {
            if self.png_data.is_none() {
                self.png_data =
                    self.context
                        .to_png(&self.base64_data, &self.mime_type)
                        .map(|data| {
                            let dimensions = get_png_dimensions(&data).unwrap_or(self.dimensions);
                            (data, dimensions)
                        });
            }
            let (data, dimensions) = self.png_data.as_ref()?;
            (data, *dimensions)
        } else {
            (&self.base64_data, self.dimensions)
        };
        if data.is_empty() {
            return None;
        }
        if protocol == ImageProtocol::Kitty && self.image_id.is_none() {
            self.image_id = Some(allocate_image_id());
        }
        let result = self.context.terminal_images.borrow_mut().render_image(
            data,
            dimensions,
            ImageRenderOptions {
                max_width_cells: Some(max_width),
                max_height_cells: Some(max_height),
                image_id: self.image_id,
                move_cursor: Some(false),
                preserve_aspect_ratio: None,
            },
            caps,
        )?;
        if let Some(id) = result.image_id.filter(|&id| id != 0) {
            self.image_id = Some(id);
        }
        let blank: Rc<str> = "".into();
        let padding = result.rows.saturating_sub(1);
        Some(match protocol {
            ImageProtocol::Kitty => lines(
                std::iter::once(Rc::<str>::from(result.sequence))
                    .chain(std::iter::repeat_n(blank, padding)),
            ),
            ImageProtocol::ITerm2 => {
                let sequence = if padding == 0 {
                    result.sequence
                } else {
                    format!("\x1b[{padding}A{}", result.sequence)
                };
                lines(std::iter::repeat_n(blank, padding).chain(std::iter::once(sequence.into())))
            }
        })
    }
}

impl Component for Image {
    fn invalidate(&mut self) {
        self.cached = None;
    }

    fn render(&mut self, width: usize) -> Lines {
        if let Some((cached_width, cached)) = &self.cached
            && *cached_width == width
        {
            return cached.clone();
        }
        let caps = (self.context.capabilities)();
        let rendered = self.render_image(width, caps).unwrap_or_else(|| {
            let fallback = image_fallback(
                &self.mime_type,
                Some(self.dimensions),
                self.options.filename.as_deref(),
                self.context.home.as_deref(),
                caps,
            );
            lines([truncate_to_width(
                &(self.theme.fallback_color)(&fallback),
                width,
                "...",
                false,
            )])
        });
        self.cached = Some((width, rendered.clone()));
        rendered
    }
}
