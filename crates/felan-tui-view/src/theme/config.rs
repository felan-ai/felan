use std::{collections::HashMap, rc::Rc};

use felan_tui_core::terminal_colors::TerminalColors;

use super::{
    Appearance, Theme, ThemeOptions, bundled_client_themes, parse_client_theme,
    system_client_theme, theme_name, theme_setting,
};

pub struct ClientThemes {
    options: ThemeOptions,
    catalog: HashMap<String, Rc<Theme>>,
    appearance: Appearance,
    terminal_colors: TerminalColors,
    saved: String,
    override_setting: Option<String>,
    preview: Option<String>,
    warnings: Vec<String>,
}

impl ClientThemes {
    pub fn new(
        saved: String,
        override_setting: Option<String>,
        appearance: Appearance,
        options: ThemeOptions,
    ) -> Result<Self, String> {
        if let Some(value) = &override_setting {
            theme_setting(value)?;
        }
        Ok(Self {
            options,
            catalog: bundled_client_themes(options)?,
            appearance,
            terminal_colors: TerminalColors::default(),
            saved,
            override_setting,
            preview: None,
            warnings: Vec::new(),
        })
    }

    pub fn appearance_hint(color_fg_bg: &str) -> Appearance {
        let last = color_fg_bg.rsplit(';').next().unwrap_or_default();
        if matches!(last, "7" | "9" | "10" | "11" | "12" | "13" | "14" | "15") {
            Appearance::Light
        } else {
            Appearance::Dark
        }
    }

    pub fn value(&self) -> &str {
        &self.saved
    }
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }
    pub fn names(&self) -> Vec<&str> {
        let mut names: Vec<_> = self.catalog.keys().map(String::as_str).collect();
        names.sort_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));
        names
    }

    pub fn theme(&self) -> Rc<Theme> {
        let setting = self
            .preview
            .as_deref()
            .or(self.override_setting.as_deref())
            .unwrap_or(&self.saved);
        let mut names = setting.split('/');
        let first = names.next().unwrap_or_default();
        let second = names.next();
        let selected = match (second, names.next()) {
            (Some(dark), None) if self.appearance == Appearance::Dark => dark,
            _ => first,
        };
        self.catalog
            .get(selected)
            .unwrap_or(&self.catalog["felan-dark"])
            .clone()
    }

    pub fn set_appearance(&mut self, appearance: Appearance) {
        self.appearance = appearance;
        self.refresh_system();
    }

    pub fn set_terminal_colors(&mut self, colors: TerminalColors) {
        self.terminal_colors = colors;
        self.refresh_system();
    }

    fn refresh_system(&mut self) {
        self.catalog.insert(
            "system".into(),
            Rc::new(system_client_theme(
                &self.terminal_colors,
                self.appearance,
                self.options,
            )),
        );
    }

    pub fn validate(&self, value: &str) -> Result<(), String> {
        for name in theme_setting(value)?.split('/') {
            if !self.catalog.contains_key(name) {
                return Err(format!("Client theme '{name}' is unavailable."));
            }
        }
        Ok(())
    }

    pub fn preview(&mut self, value: Option<String>) -> Result<(), String> {
        if let Some(value) = &value {
            self.validate(value)?;
        }
        self.preview = value;
        Ok(())
    }

    pub fn set_saved(&mut self, value: String) -> Result<(), String> {
        self.validate(&value)?;
        self.saved = value;
        Ok(())
    }

    pub fn load_files<'a>(
        &mut self,
        files: impl IntoIterator<Item = (&'a str, Result<Option<&'a str>, String>)>,
    ) -> Result<(), String> {
        let mut files: Vec<_> = files.into_iter().take(257).collect();
        if files.len() > 256 {
            return Err("Client theme directory exceeds 256 entries.".into());
        }
        files.sort_by(|(left, _), (right, _)| left.encode_utf16().cmp(right.encode_utf16()));
        for (file, contents) in files {
            let Some(name) = file.strip_suffix(".json") else {
                continue;
            };
            if name == "system" {
                continue;
            }
            let parsed = theme_name(name).and(contents).and_then(|text| {
                text.map(|text| parse_client_theme(text, Some(name), self.options))
                    .transpose()
            });
            match parsed {
                Ok(Some(theme)) => {
                    self.catalog.insert(name.into(), Rc::new(theme));
                }
                Ok(None) => (),
                Err(_) => self.warnings.push(format!(
                    "Client theme file '{file}' is invalid or unsafe; it was not loaded."
                )),
            }
        }
        if let Err(error) = self.validate(self.override_setting.as_deref().unwrap_or(&self.saved)) {
            self.warnings.push(format!(
                "{error} The saved name is retained; displaying felan-dark until corrected."
            ));
        }
        Ok(())
    }
}
