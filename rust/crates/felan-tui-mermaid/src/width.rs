use felan_tui_core::utils::get_grapheme_segmenter;

use crate::width_data::NON_UNIT_WIDTHS;

fn code_point_width(c: char) -> usize {
    if c.is_ascii() {
        return 1;
    }
    let c = u32::from(c);
    NON_UNIT_WIDTHS
        .get(NON_UNIT_WIDTHS.partition_point(|&(_, end, _)| end < c))
        .filter(|&&(start, _, _)| start <= c)
        .map_or(1, |&(_, _, width)| width)
}

fn cluster_width(cluster: &str) -> usize {
    let mut width = 0;
    let mut regional = 0;
    for c in cluster.chars() {
        if c == '\u{fe0f}' {
            return 2;
        }
        if matches!(c, '\u{1f1e6}'..='\u{1f1ff}') {
            regional += 1;
            if regional >= 2 {
                return 2;
            }
        }
        width = width.max(code_point_width(c));
    }
    width
}

pub(crate) fn measured(s: &str) -> impl Iterator<Item = (&str, usize)> {
    get_grapheme_segmenter(s).map(|cluster| (cluster, cluster_width(cluster)))
}

pub fn string_width(s: &str) -> usize {
    if s.is_ascii() && !s.contains("\r\n") {
        s.len()
    } else {
        measured(s).map(|(_, width)| width).sum()
    }
}
