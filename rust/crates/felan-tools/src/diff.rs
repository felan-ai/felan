use crate::edit::{Replacement, line_starts};
use serde_json::{Value, json};
use std::{collections::HashMap, fmt::Write as _, ops::Range, rc::Rc};

struct Window {
    old: Range<usize>,
    new: Range<usize>,
    old_line: usize,
    new_line: usize,
}
fn windows(base: &str, edits: &[Replacement], starts: &[usize]) -> Vec<Window> {
    let mut windows: Vec<Window> = Vec::new();
    let (mut offset, mut lines) = (0isize, 0isize);
    for r in edits {
        let iline = starts.partition_point(|&i| i <= r.range.start) - 1;
        let lo = iline.saturating_sub(32);
        let start = starts[lo];
        let last =
            starts.partition_point(|&i| i <= r.range.end.saturating_sub(1).max(r.range.start)) - 1;
        let end = starts.get(last + 33).copied().unwrap_or(base.len());
        let new_start = start.wrapping_add_signed(offset);
        offset += r.new.len() as isize - r.range.len() as isize;
        let new_end = end.wrapping_add_signed(offset);
        if let Some(w) = windows.last_mut()
            && w.old.end >= start
        {
            w.old.end = w.old.end.max(end);
            w.new.end = w.old.end.wrapping_add_signed(offset);
        } else {
            windows.push(Window {
                old: start..end,
                new: new_start..new_end,
                old_line: lo + 1,
                new_line: lo.wrapping_add_signed(lines) + 1,
            });
        }
        lines += r.new.bytes().filter(|&b| b == b'\n').count() as isize
            - base[r.range.clone()]
                .bytes()
                .filter(|&b| b == b'\n')
                .count() as isize;
    }
    windows
}
struct Step {
    old: usize,
    last: Option<Rc<Run>>,
}
struct Run {
    previous: Option<Rc<Run>>,
    op: char,
    count: usize,
}
impl Run {
    fn append(previous: Option<Rc<Self>>, op: char, count: usize) -> Option<Rc<Self>> {
        if count == 0 {
            return previous;
        }
        let (previous, count) = match previous {
            Some(p) if p.op == op => (p.previous.clone(), p.count + count),
            p => (p, count),
        };
        Some(Rc::new(Self {
            previous,
            op,
            count,
        }))
    }
}
impl Drop for Run {
    fn drop(&mut self) {
        // A diff can have more runs than fit on the thread stack.
        while let Some(mut run) = self.previous.take().and_then(Rc::into_inner) {
            self.previous = run.previous.take();
        }
    }
}
fn script(a: &[&str], b: &[&str]) -> Vec<char> {
    let same = |x: usize, y: usize| {
        a[x..]
            .iter()
            .zip(&b[y..])
            .take_while(|(l, r)| l == r)
            .count()
    };
    let prefix = same(0, 0);
    if prefix == a.len() || prefix == b.len() {
        let mut ops = vec![' '; prefix];
        ops.extend(std::iter::repeat_n('-', a.len() - prefix));
        ops.extend(std::iter::repeat_n('+', b.len() - prefix));
        return ops;
    }
    let mut paths = HashMap::from([(
        0isize,
        Step {
            old: prefix,
            last: None,
        },
    )]);
    let mut lo = isize::MIN;
    let mut hi = isize::MAX;
    for d in 1..=(a.len() + b.len()) as isize {
        let mut next = HashMap::new();
        for k in (lo.max(-d)..=hi.min(d)).step_by(2) {
            let remove = paths.get(&(k - 1)).filter(|p| p.old < a.len());
            let add = paths
                .get(&(k + 1))
                .filter(|p| (p.old as isize - k) > 0 && (p.old as isize - k) <= b.len() as isize);
            let (p, ch) = match (remove, add) {
                (None, None) => continue,
                (Some(p), None) => (p, '-'),
                (None, Some(p)) => (p, '+'),
                (Some(r), Some(i)) => {
                    if r.old < i.old {
                        (i, '+')
                    } else {
                        (r, '-')
                    }
                }
            };
            let x = p.old + usize::from(ch == '-');
            let y = (x as isize - k) as usize;
            let n = same(x, y);
            let last = Run::append(Run::append(p.last.clone(), ch, 1), ' ', n);
            let x = x + n;
            let y = y + n;
            if x == a.len() && y == b.len() {
                let mut ops = Vec::new();
                let mut run = last.as_deref();
                while let Some(r) = run {
                    ops.extend(std::iter::repeat_n(r.op, r.count));
                    run = r.previous.as_deref();
                }
                ops.extend(std::iter::repeat_n(' ', prefix));
                ops.reverse();
                return ops;
            }
            if x == a.len() {
                hi = hi.min(k - 1);
            }
            if y == b.len() {
                lo = lo.max(k + 1);
            }
            next.insert(k, Step { old: x, last });
        }
        paths = next;
    }
    unreachable!("finite line diff")
}
struct Line<'a> {
    kind: char,
    text: &'a str,
    old: usize,
    new: usize,
}
fn render(
    w: &Window,
    base: &str,
    new: &str,
    width: usize,
    display: &mut Vec<String>,
    patch: &mut String,
    first: &mut Option<usize>,
) {
    let a: Vec<_> = base[w.old.clone()].split_inclusive('\n').collect();
    let b: Vec<_> = new[w.new.clone()].split_inclusive('\n').collect();
    let mut x = 0;
    let mut y = 0;
    let lines: Vec<_> = script(&a, &b)
        .into_iter()
        .map(|kind| {
            let row = Line {
                kind,
                text: if kind == '+' { b[y] } else { a[x] },
                old: x + w.old_line,
                new: y + w.new_line,
            };
            x += usize::from(kind != '+');
            y += usize::from(kind != '-');
            row
        })
        .collect();
    let mut hunks: Vec<Range<usize>> = Vec::new();
    for (i, row) in lines.iter().enumerate() {
        if row.kind != ' ' {
            first.get_or_insert(row.new);
            let r = i.saturating_sub(4)..(i + 5).min(lines.len());
            if let Some(h) = hunks.last_mut()
                && h.end >= r.start
            {
                h.end = r.end;
            } else {
                hunks.push(r);
            }
        }
    }
    let skip = format!(" {:width$} ...", " ");
    let mut last = 0;
    for h in hunks {
        if h.start > last && display.last() != Some(&skip) {
            display.push(skip.clone());
        }
        last = h.end;
        let slice = &lines[h];
        let n = slice.iter().filter(|r| r.kind != '+').count();
        let m = slice.iter().filter(|r| r.kind != '-').count();
        let old = slice[0].old - usize::from(n == 0);
        let new = slice[0].new - usize::from(m == 0);
        writeln!(patch, "@@ -{old},{n} +{new},{m} @@").unwrap();
        for r in slice {
            let s = r.text.strip_suffix('\n').unwrap_or(r.text);
            let num = if r.kind == '+' { r.new } else { r.old };
            display.push(format!("{}{num:width$} {s}", r.kind));
            writeln!(patch, "{}{s}", r.kind).unwrap();
            if !r.text.ends_with('\n') {
                patch.push_str("\\ No newline at end of file\n");
            }
        }
    }
    if last != 0 && last < lines.len() {
        display.push(skip);
    }
}
pub(crate) fn generate(path: &str, base: &str, new: &str, edits: &[Replacement]) -> Value {
    let starts = line_starts(base);
    let width = starts
        .len()
        .max(new.bytes().filter(|&b| b == b'\n').count() + 1)
        .to_string()
        .len();
    let mut display = Vec::new();
    let mut patch = format!("--- {path}\n+++ {path}\n");
    let mut first = None;
    for w in windows(base, edits, &starts) {
        render(&w, base, new, width, &mut display, &mut patch, &mut first);
    }
    json!({"diff":display.join("\n"),"patch":patch,"firstChangedLine":first})
}
