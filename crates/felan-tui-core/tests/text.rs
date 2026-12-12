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

fn slice_value(slice: TextSlice) -> Value {
    json!({"text": slice.text, "width": slice.width})
}

fn segments_value(segments: Segments) -> Value {
    json!({"before": segments.before, "beforeWidth": segments.before_width, "after": segments.after, "afterWidth": segments.after_width})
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
        "sliceWithWidth": slice_value(slice_with_width(t, pos, width, strict)),
        "extractSegments": segments_value(extract_segments(t, before, pos, width, strict)),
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
fn replay_terminal_layout() {
    let mut comparison = Comparison::new("layout", "");
    let (mut lines, mut columns) = (0, 0);
    for row in include_str!("../cases/layout.jsonl").lines() {
        let row = parse(row).unwrap();
        let (id, input) = (string(&row[0]), string(&row[1]));
        comparison.check(id, "width", &json!(visible_width(input)), &row[2]);
        for wrap in row[3].as_array().unwrap() {
            let width = integer(&wrap[0]);
            comparison.check(
                id,
                &format!("wrap at {width}"),
                &json!(wrap_text_with_ansi(input, width)),
                &wrap[1],
            );
        }
        for cut in row[4].as_array().unwrap() {
            let column = integer(&cut[0]);
            let strict = cut[1].as_bool().unwrap();
            let actual = json!({
                "cell": get_grapheme_cell_range(input, column),
                "link": get_osc8_link_at_column(input, column),
                "slice": slice_value(slice_with_width(input, column, 2, strict)),
                "segments": segments_value(extract_segments(input, column, column + 1, 3, strict)),
                "truncate": truncate_to_width(input, column, "\x1b[2m…\x1b[0m", strict),
            });
            for (key, value) in actual.as_object().unwrap() {
                comparison.check(id, &format!("{key} at {column}"), value, &cut[2][key]);
            }
            columns += 1;
        }
        lines += 1;
    }
    println!("{lines} layout cases, {columns} columns checked");
    comparison.finish();
}

#[test]
fn replay_grapheme_ranges() {
    let mut comparison = Comparison::new("grapheme-ranges", "");
    let mut checked = 0;
    for row in include_str!("../cases/grapheme-ranges.jsonl").lines() {
        let row = parse(row).unwrap();
        let (prefix, suffix) = (string(&row[0]), string(&row[1]));
        let expected = json!([row[4], row[5]]);
        for cp in integer(&row[2])..=integer(&row[3]) {
            let c = char::from_u32(cp as u32).unwrap();
            let input = format!("{prefix}{c}{suffix}");
            let result = json!([visible_width(&input), get_grapheme_cell_range(&input, 2)]);
            comparison.check(
                &format!("U+{cp:04X} in {input:?}"),
                "width and cell",
                &result,
                &expected,
            );
            checked += 1;
        }
    }
    println!("{checked} grapheme range probes checked");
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
