#[path = "support/comparison.rs"]
mod comparison;

use comparison::Comparison;

use felan_json::parse;
use felan_tui_core::{utils::*, word_navigation::*};
use serde_json::{Value, json};

fn integer(value: &Value) -> usize {
    value.as_u64().unwrap() as usize
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn custom(mut input: &str) -> Vec<WordSegment<'_>> {
    let mut result = Vec::new();
    while let Some(c) = input.chars().next() {
        let whitespace = is_whitespace_char(&input[..c.len_utf8()]);
        let end = if let Some(after) = input.strip_prefix("[paste:")
            && let Some(i) = after.find(']')
            && i > 0
        {
            8 + i
        } else if whitespace {
            input
                .char_indices()
                .find(|&(i, c)| !is_whitespace_char(&input[i..i + c.len_utf8()]))
                .map_or(input.len(), |(i, _)| i)
        } else {
            c.len_utf8()
        };
        let (segment, rest) = input.split_at(end);
        result.push(WordSegment {
            segment,
            is_word_like: !is_whitespace_char(segment),
        });
        input = rest;
    }
    result
}

fn run_text(a: &Value) -> Value {
    let t = string(&a[0]);
    let width = integer(&a[1]);
    let pos = integer(&a[2]);
    let strict = a[3].as_bool().unwrap();
    let ellipsis = string(&a[4]);
    let pad = a[5].as_bool().unwrap();
    let before = integer(&a[6]);
    let cursor = integer(&a[7]);
    let ansi_pos = a[8].as_u64().map(|pos| pos as usize);
    let atomic = |s: &str| s.starts_with('[');
    let options = if a[9].as_bool().unwrap() {
        WordNavigationOptions {
            segment: Some(&custom),
            is_atomic_segment: Some(&atomic),
        }
    } else {
        WordNavigationOptions::default()
    };
    let segments = extract_segments(t, before, pos, width, strict);
    let sliced = slice_with_width(t, pos, width, strict);
    let mut utf16 = 0;
    let graphemes: Vec<Value> = get_grapheme_segmenter(t)
        .map(|s| {
            let value = json!([utf16, s]);
            utf16 += s.encode_utf16().count();
            value
        })
        .collect();
    flatten_lines(&[t]);
    json!({
        "visibleWidth": visible_width(t),
        "stripTerminalSequences": strip_terminal_sequences(t),
        "replaceControlCharacters": replace_control_characters(t),
        "getGraphemeCellRange": get_grapheme_cell_range(t, pos).map(|r| json!({"start": r.start, "end": r.end})),
        "getOsc8LinkAtColumn": get_osc8_link_at_column(t, pos),
        "normalizeTerminalOutput": normalize_terminal_output(t),
        "extractAnsiCode": ansi_pos.and_then(|pos| extract_ansi_code(t, pos)).map(|a| json!({"code": a.code, "length": a.length})),
        "getActiveBackgroundAnsi": get_active_background_ansi(t),
        "flattenLines": Value::Null,
        "wrapTextWithAnsi": wrap_text_with_ansi(t, width),
        "isWhitespaceChar": is_whitespace_char(t),
        "isPunctuationChar": is_punctuation_char(t),
        "applyBackgroundToLine": apply_background_to_line(t, width, |s| format!("\x1b[48;2;1;2;3m{s}\x1b[49m")),
        "truncateToWidth": truncate_to_width(t, width, ellipsis, pad),
        "sliceByColumn": slice_by_column(t, pos, width, strict),
        "sliceWithWidth": {"text": sliced.text, "width": sliced.width},
        "extractSegments": {"before": segments.before, "beforeWidth": segments.before_width, "after": segments.after, "afterWidth": segments.after_width},
        "cjkBreakRegex": cjk_break(t),
        "cjkPunctuationRegex": cjk_punctuation(t),
        "autocompleteSeparatorRegex": autocomplete_separator(t),
        "autocompleteBoundaryRegex": autocomplete_boundary(t),
        "getGraphemeSegmenter": graphemes,
        "findWordBackward": find_word_backward(t, cursor, options),
        "findWordForward": find_word_forward(t, cursor, options),
    })
}

#[test]
fn replay_text() {
    let mut comparison = Comparison::new("text", include_str!("../cases/text.differences.jsonl"));
    let (mut text_cases, mut word_cases, mut matched, mut skipped) = (0, 0, 0, Vec::new());
    for row in include_str!("../cases/text.jsonl").lines() {
        let case = parse(row).unwrap();
        let id = &case[0];
        let args = &case[1];
        let expected = &case[2];
        if args.is_object() {
            assert_eq!(args["skip"], "lone surrogate");
            skipped.push(id.clone());
            continue;
        }
        let actual = if id.is_string() {
            word_cases += 1;
            let mut utf16 = 0;
            let segments: Vec<Value> = get_word_segmenter(string(args))
                .map(|segment| {
                    let result = json!([utf16, segment.segment, segment.is_word_like]);
                    utf16 += segment.segment.encode_utf16().count();
                    result
                })
                .collect();
            json!(segments)
        } else {
            text_cases += 1;
            run_text(args)
        };
        let id = id.as_str().map_or_else(|| id.to_string(), str::to_string);
        if let Some(fields) = actual.as_object() {
            assert_eq!(
                fields.keys().collect::<Vec<_>>(),
                expected.as_object().unwrap().keys().collect::<Vec<_>>()
            );
            let mut exact = true;
            for (key, value) in fields {
                exact &= comparison.check(&id, key, value, &expected[key]);
            }
            matched += usize::from(exact);
        } else {
            matched += usize::from(comparison.check(&id, "getWordSegmenter", &actual, expected));
        }
    }
    println!(
        "{matched} matched, {text_cases} text cases, {word_cases} word segmentation cases, skipped lone surrogates: {skipped:?}"
    );
    comparison.finish();
}

#[test]
fn exhaustive_scalar_widths() {
    let mut count = 0;
    for row in include_str!("../cases/width-ranges.jsonl").lines() {
        let range = parse(row).unwrap();
        let expected = integer(&range[2]);
        for cp in integer(&range[0])..=integer(&range[1]) {
            let c = char::from_u32(cp as u32).unwrap();
            let mut buf = [0; 4];
            assert_eq!(
                visible_width(c.encode_utf8(&mut buf)),
                expected,
                "U+{cp:04X}"
            );
            count += 1;
        }
    }
    assert_eq!(count, 0x110000 - 0x800);
    println!("{count} scalar widths matched");
}

#[test]
fn rgi_emoji_widths() {
    let mut count = 0;
    for row in include_str!("../cases/emoji.jsonl").lines() {
        let record = parse(row).unwrap();
        let emoji = string(&record[0]);
        assert_eq!(visible_width(emoji), integer(&record[1]), "{emoji:?}");
        count += 1;
    }
    assert!(count > 2500);
    println!("{count} RGI emoji widths matched");
}
