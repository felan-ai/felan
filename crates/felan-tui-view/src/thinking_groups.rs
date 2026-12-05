use std::{borrow::Cow, rc::Rc, sync::LazyLock};

use felan_tui_markdown::MarkdownTransform;
use icu_segmenter::SentenceSegmenter;
use regex::Regex;

use crate::text::trim;

pub fn render_thinking_group_markdown(markdown: &str) -> Cow<'_, str> {
    static FENCE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"`{3,}").expect("valid Markdown fence pattern"));
    let segmenter = SentenceSegmenter::new(Default::default());
    let mut result = String::new();
    for line in markdown.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let mut start = 0;
        for end in segmenter.segment_str(line) {
            let sentence = trim(&line[start..end]);
            start = end;
            if sentence.is_empty() {
                continue;
            }
            if result.is_empty() {
                result.push_str("**Thinking**  ");
            }
            result.push_str("\n  · ");
            result.push_str(
                &FENCE.replace_all(sentence, |m: &regex::Captures<'_>| m[0].replace('`', "\\`")),
            );
            result.push_str("  ");
        }
    }
    if result.is_empty() {
        Cow::Borrowed(markdown)
    } else {
        Cow::Owned(result)
    }
}

pub fn thinking_transform() -> MarkdownTransform {
    Rc::new(|text, _| render_thinking_group_markdown(text).into_owned())
}
