use std::{ops::Range, sync::LazyLock};

pub(super) enum Rule {
    Linear(regex::Regex),
    Backtracking(fancy_regex::Regex),
}

pub(super) enum Match<'a> {
    Linear(regex::Captures<'a>),
    Backtracking(fancy_regex::Captures<'a, str>),
}

impl<'a> Match<'a> {
    pub(super) fn group(&self, n: usize) -> Option<&'a str> {
        match self {
            Self::Linear(c) => c.get(n).map(|m| m.as_str()),
            Self::Backtracking(c) => c.get(n).map(|m| m.as_str()),
        }
    }

    pub(super) fn at(&self, n: usize) -> &'a str {
        self.group(n).unwrap_or_default()
    }

    pub(super) fn range(&self, n: usize) -> Option<Range<usize>> {
        match self {
            Self::Linear(c) => c.get(n).map(|m| m.range()),
            Self::Backtracking(c) => c.get(n).map(|m| m.range()),
        }
    }
}

impl Rule {
    pub(super) fn new(pattern: &str) -> Self {
        if let Ok(re) = regex::Regex::new(pattern) {
            Self::Linear(re)
        } else {
            Self::Backtracking(fancy_regex::Regex::new(pattern).unwrap_or_else(|error| {
                panic!("Invalid built-in Markdown rule {pattern}: {error}");
            }))
        }
    }

    pub(super) fn captures<'a>(&self, text: &'a str) -> Option<Match<'a>> {
        self.captures_at(text, 0)
    }

    fn captures_at<'a>(&self, text: &'a str, offset: usize) -> Option<Match<'a>> {
        match self {
            Self::Linear(re) => re.captures_at(text, offset).map(Match::Linear),
            Self::Backtracking(re) => re
                .captures_from_pos(text, offset)
                .ok()
                .flatten()
                .map(Match::Backtracking),
        }
    }

    pub(super) fn matches(&self, text: &str) -> bool {
        match self {
            Self::Linear(re) => re.is_match(text),
            Self::Backtracking(re) => re.is_match(text).unwrap_or(false),
        }
    }

    pub(super) fn all<'a>(&self, text: &'a str) -> impl Iterator<Item = Match<'a>> {
        let mut next = 0;
        std::iter::from_fn(move || {
            let m = self.captures_at(text, next)?;
            let r = m.range(0)?;
            if r.is_empty() {
                next = r.end + text[r.end..].chars().next()?.len_utf8();
            } else {
                next = r.end;
            }
            Some(m)
        })
    }

    pub(super) fn replace<'a>(
        &self,
        text: &'a str,
        mut replacement: impl FnMut(&Match<'a>, &mut String),
    ) -> std::borrow::Cow<'a, str> {
        let mut iter = self.all(text).peekable();
        if iter.peek().is_none() {
            return text.into();
        }
        let mut result = String::with_capacity(text.len());
        let mut offset = 0;
        for m in iter {
            let range = m.range(0).expect("Match has a whole range");
            result.push_str(&text[offset..range.start]);
            replacement(&m, &mut result);
            offset = range.end;
        }
        result.push_str(&text[offset..]);
        result.into()
    }
}

macro_rules! rules {
    ($($name:ident = $pattern:literal,)*) => {
        $(pub(super) static $name: LazyLock<Rule> = LazyLock::new(|| Rule::new($pattern));)*

        #[cfg(test)]
        #[test]
        fn grammar_compiles() {
            $(LazyLock::force(&$name);)*
        }
    };
}

include!("rules_data.rs");
