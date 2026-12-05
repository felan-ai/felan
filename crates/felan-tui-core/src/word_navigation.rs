use std::borrow::Cow;

use icu_segmenter::WordSegmenter;

use crate::{
    unicode_data::WORD_LIKE,
    utils::{has, is_whitespace_char, punctuation},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WordSegment<'a> {
    pub segment: &'a str,
    pub is_word_like: bool,
}

pub fn get_word_segmenter(text: &str) -> impl Iterator<Item = WordSegment<'_>> {
    let mut breaks = WordSegmenter::new_dictionary(Default::default()).segment_str(text);
    let mut start = breaks.next().unwrap_or(0);
    std::iter::from_fn(move || {
        let end = breaks.next()?;
        let segment = &text[start..end];
        start = end;
        Some(WordSegment {
            segment,
            is_word_like: segment.chars().any(|c| has(WORD_LIKE, c)),
        })
    })
}

pub type WordSegmenterFn<'a> = dyn for<'text> Fn(&'text str) -> Vec<WordSegment<'text>> + 'a;

#[derive(Clone, Copy, Default)]
pub struct WordNavigationOptions<'a> {
    pub segment: Option<&'a WordSegmenterFn<'a>>,
    pub is_atomic_segment: Option<&'a dyn Fn(&str) -> bool>,
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn split_at_units(text: &str, units: usize, before: bool) -> Cow<'_, str> {
    let mut pos = 0;
    for (byte, ch) in text.char_indices() {
        if pos == units {
            return Cow::Borrowed(if before { &text[..byte] } else { &text[byte..] });
        }
        pos += ch.len_utf16();
        if pos > units {
            return Cow::Owned(if before {
                format!("{}\u{fffd}", &text[..byte])
            } else {
                format!("\u{fffd}{}", &text[byte + ch.len_utf8()..])
            });
        }
    }
    Cow::Borrowed(if before { text } else { "" })
}

pub fn find_word_backward(
    text: &str,
    mut cursor: usize,
    options: WordNavigationOptions<'_>,
) -> usize {
    if cursor == 0 {
        return 0;
    }
    let input = split_at_units(text, cursor, true);
    let mut segments = if let Some(segment) = options.segment {
        segment(&input)
    } else {
        get_word_segmenter(&input).collect()
    };
    let atomic = |seg: &str| options.is_atomic_segment.is_some_and(|test| test(seg));
    while segments
        .last()
        .is_some_and(|seg| !atomic(seg.segment) && is_whitespace_char(seg.segment))
    {
        if let Some(seg) = segments.pop() {
            cursor -= utf16_len(seg.segment);
        }
    }
    let Some(last) = segments.last() else {
        return cursor;
    };
    if atomic(last.segment) {
        cursor -= utf16_len(last.segment);
    } else if last.is_word_like {
        let suffix = last
            .segment
            .rsplit_once(punctuation)
            .map_or(last.segment, |(_, suffix)| suffix);
        cursor -= utf16_len(suffix);
    } else {
        for seg in segments.iter().rev().take_while(|seg| {
            !atomic(seg.segment) && !seg.is_word_like && !is_whitespace_char(seg.segment)
        }) {
            cursor -= utf16_len(seg.segment);
        }
    }
    cursor
}

pub fn find_word_forward(text: &str, cursor: usize, options: WordNavigationOptions<'_>) -> usize {
    let len = utf16_len(text);
    if cursor >= len {
        return len;
    }
    let input = split_at_units(text, cursor, false);
    if let Some(segment) = options.segment {
        word_forward(
            segment(&input).into_iter(),
            cursor,
            options.is_atomic_segment,
        )
    } else {
        word_forward(
            get_word_segmenter(&input),
            cursor,
            options.is_atomic_segment,
        )
    }
}

fn word_forward<'a>(
    mut segments: impl Iterator<Item = WordSegment<'a>>,
    mut cursor: usize,
    test: Option<&dyn Fn(&str) -> bool>,
) -> usize {
    let atomic = |seg: &str| test.is_some_and(|test| test(seg));
    for seg in segments.by_ref() {
        if atomic(seg.segment) {
            return cursor + utf16_len(seg.segment);
        }
        if is_whitespace_char(seg.segment) {
            cursor += utf16_len(seg.segment);
            continue;
        }
        if seg.is_word_like {
            let prefix = seg
                .segment
                .split_once(punctuation)
                .map_or(seg.segment, |(prefix, _)| prefix);
            return cursor + utf16_len(prefix);
        }
        cursor += utf16_len(seg.segment);
        break;
    }
    for seg in segments.take_while(|seg| {
        !atomic(seg.segment) && !seg.is_word_like && !is_whitespace_char(seg.segment)
    }) {
        cursor += utf16_len(seg.segment);
    }
    cursor
}
