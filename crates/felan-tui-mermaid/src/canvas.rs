use std::rc::Rc;

use crate::{Art, Role, Span, width::measured};

pub(crate) const U: u8 = 1;
pub(crate) const D: u8 = 2;
pub(crate) const L: u8 = 4;
pub(crate) const R: u8 = 8;
pub(crate) const STY_DOT: u8 = 1;
pub(crate) const STY_THICK: u8 = 2;
pub(crate) const STY_SOLID: u8 = 4;

#[derive(Clone, PartialEq, Eq)]
enum Glyph {
    Char(char),
    Cluster(Box<str>),
    Continuation,
}

#[derive(Clone)]
struct Cell {
    glyph: Glyph,
    role: Role,
    tag: Option<Rc<str>>,
    href: Option<Rc<str>>,
    mask: u8,
    style: u8,
    occupied: bool,
}

pub(crate) struct Canvas {
    pub(crate) w: usize,
    pub(crate) h: usize,
    cells: Vec<Cell>,
    pub(crate) cur_style: u8,
    pub(crate) cur_tag: Option<Rc<str>>,
    pub(crate) cur_href: Option<Rc<str>>,
}

impl Canvas {
    pub(crate) fn new(w: usize, h: usize) -> Self {
        let empty = Cell {
            glyph: Glyph::Char(' '),
            role: Role::None,
            tag: None,
            href: None,
            mask: 0,
            style: 0,
            occupied: false,
        };
        Self {
            w,
            h,
            cells: vec![empty; w * h],
            cur_style: STY_SOLID,
            cur_tag: None,
            cur_href: None,
        }
    }

    fn index(&self, x: usize, y: usize) -> Option<usize> {
        (x < self.w && y < self.h).then(|| y * self.w + x)
    }

    fn put(&mut self, x: usize, y: usize, glyph: Glyph, role: Role) {
        if let Some(i) = self.index(x, y) {
            let cell = &mut self.cells[i];
            cell.glyph = glyph;
            cell.role = role;
            if self.cur_tag.is_some() {
                cell.tag.clone_from(&self.cur_tag);
            }
            if self.cur_href.is_some() {
                cell.href.clone_from(&self.cur_href);
            }
        }
    }

    pub(crate) fn set(&mut self, x: usize, y: usize, c: char, role: Role) {
        self.put(x, y, Glyph::Char(if c == '\t' { ' ' } else { c }), role);
    }

    pub(crate) fn blocked(&self, x: usize, y: usize, bits: u8) -> bool {
        let Some(i) = self.index(x, y) else {
            return true;
        };
        let cell = &self.cells[i];
        cell.occupied || cell.glyph != Glyph::Char(' ') || cell.mask & bits != 0
    }

    pub(crate) fn fill_occupied(&mut self, x: usize, y: usize, w: usize, h: usize) {
        for yy in y..(y + h).min(self.h) {
            for xx in x..(x + w).min(self.w) {
                let cell = &mut self.cells[yy * self.w + xx];
                cell.occupied = true;
                if self.cur_tag.is_some() {
                    cell.tag.clone_from(&self.cur_tag);
                }
                if self.cur_href.is_some() {
                    cell.href.clone_from(&self.cur_href);
                }
            }
        }
    }

    pub(crate) fn text(&mut self, s: &str, x: usize, y: usize, role: Role) {
        self.draw_text(s, x, y, role, false);
    }

    pub(crate) fn text_over_edges(&mut self, s: &str, x: usize, y: usize, role: Role) {
        self.draw_text(s, x, y, role, true);
    }

    fn draw_text(&mut self, s: &str, mut x: usize, y: usize, role: Role, clear: bool) {
        for (cluster, cw) in measured(s) {
            if cw == 0 {
                continue;
            }
            if clear {
                for dx in 0..cw {
                    if let Some(i) = self.index(x + dx, y) {
                        self.cells[i].mask = 0;
                    }
                }
            }
            let mut chars = cluster.chars();
            if let Some(c) = chars.next() {
                if chars.as_str().is_empty() {
                    self.set(x, y, c, role);
                } else {
                    self.put(x, y, Glyph::Cluster(cluster.into()), role);
                }
            }
            for dx in 1..cw {
                self.put(x + dx, y, Glyph::Continuation, role);
            }
            x += cw;
        }
    }

    pub(crate) fn add_bits(&mut self, x: usize, y: usize, bits: u8) {
        self.add_role_bits(x, y, bits, Role::Edge);
    }

    pub(crate) fn add_role_bits(&mut self, x: usize, y: usize, bits: u8, role: Role) {
        if let Some(i) = self.index(x, y) {
            let cell = &mut self.cells[i];
            if cell.occupied {
                return;
            }
            cell.mask |= bits;
            cell.style |= self.cur_style;
            if cell.role != Role::Border {
                cell.role = role;
            }
            if self.cur_tag.is_some() {
                cell.tag.clone_from(&self.cur_tag);
            }
            if self.cur_href.is_some() {
                cell.href.clone_from(&self.cur_href);
            }
        }
    }

    pub(crate) fn junction(&mut self, x: usize, y: usize, bits: u8) {
        if let Some(i) = self.index(x, y) {
            let cell = &mut self.cells[i];
            cell.mask |= bits;
            if cell.role != Role::Border {
                cell.role = Role::Edge;
            }
        }
    }

    pub(crate) fn seg_v(&mut self, x: usize, y0: usize, y1: usize) {
        let (a, b) = (y0.min(y1), y0.max(y1));
        for y in a..=b {
            self.add_bits(
                x,
                y,
                (if y > a { U } else { 0 }) | (if y < b { D } else { 0 }),
            );
        }
    }

    pub(crate) fn seg_h(&mut self, y: usize, x0: usize, x1: usize) {
        let (a, b) = (x0.min(x1), x0.max(x1));
        for x in a..=b {
            self.add_bits(
                x,
                y,
                (if x > a { L } else { 0 }) | (if x < b { R } else { 0 }),
            );
        }
    }

    pub(crate) fn blit(&mut self, sub: &Self, ox: usize, oy: usize) {
        for sy in 0..sub.h.min(self.h.saturating_sub(oy)) {
            for sx in 0..sub.w.min(self.w.saturating_sub(ox)) {
                let to = (oy + sy) * self.w + ox + sx;
                let mask = self.cells[to].mask;
                self.cells[to].clone_from(&sub.cells[sy * sub.w + sx]);
                self.cells[to].mask = mask;
                self.cells[to].occupied = true;
            }
        }
    }

    pub(crate) fn double_lifeline(&mut self, x: usize, y: usize) {
        if let Some(i) = self.index(x, y)
            && self.cells[i].mask != 0
        {
            self.cells[i].glyph = Glyph::Char('║');
        }
    }

    pub(crate) fn finalize_mask(&mut self) {
        for cell in &mut self.cells {
            if cell.mask == 0 {
                continue;
            }
            if let Glyph::Char(c) = cell.glyph {
                let next = match c {
                    ' ' => styled_char(mask_char(cell.mask), cell.style),
                    '═' if cell.mask & U != 0 && cell.mask & D != 0 => '╪',
                    '═' if cell.mask & D != 0 => '╤',
                    '═' if cell.mask & U != 0 => '╧',
                    '║' if cell.mask & L != 0 && cell.mask & R != 0 => '╫',
                    '║' if cell.mask & R != 0 => '╟',
                    '║' if cell.mask & L != 0 => '╢',
                    _ => c,
                };
                cell.glyph = Glyph::Char(next);
            }
        }
    }

    pub(crate) fn flip_vertical(&mut self) {
        for y in 0..self.h / 2 {
            for x in 0..self.w {
                self.cells
                    .swap(y * self.w + x, (self.h - y - 1) * self.w + x);
            }
        }
        for cell in &mut self.cells {
            flip_glyph(cell, "╔╚╗╝╤╧┌└┐┘┏┗┓┛╭╰╮╯┬┴┳┻▼▲▽△");
        }
    }

    pub(crate) fn flip_horizontal(&mut self) {
        for row in self.cells.chunks_mut(self.w.max(1)) {
            row.reverse();
            for cell in row.iter_mut() {
                flip_glyph(cell, "╔╗╚╝╟╢┌┐└┘┏┓┗┛╭╮╰╯├┤┣┫▶◄▷◁");
            }
            for run in row.chunk_by_mut(|a, b| a.role == b.role) {
                if matches!(run[0].role, Role::Text | Role::EdgeLabel) {
                    for i in 0..run.len() / 2 {
                        let (front, back) = run.split_at_mut(run.len() - 1 - i);
                        std::mem::swap(&mut front[i].glyph, &mut back[0].glyph);
                    }
                }
            }
        }
    }

    pub(crate) fn into_art(self) -> Art {
        let mut art = Art::default();
        for row in self.cells.chunks(self.w.max(1)) {
            let last = row
                .iter()
                .rposition(|cell| cell.glyph != Glyph::Char(' '))
                .map_or(0, |i| i + 1);
            art.width = art.width.max(last);
            let mut plain = String::new();
            let mut spans: Vec<Span> = Vec::new();
            let mut previous: Option<&Cell> = None;
            for cell in &row[..last] {
                if cell.glyph == Glyph::Continuation {
                    continue;
                }
                if previous
                    .is_none_or(|c| c.role != cell.role || c.tag != cell.tag || c.href != cell.href)
                {
                    spans.push(Span {
                        text: String::new(),
                        role: cell.role,
                        classes: cell
                            .tag
                            .as_ref()
                            .map(|tag| tag.split(' ').map(str::to_owned).collect()),
                        href: cell.href.as_deref().map(str::to_owned),
                    });
                }
                previous = Some(cell);
                if let Some(span) = spans.last_mut() {
                    match &cell.glyph {
                        Glyph::Char(c) => {
                            plain.push(*c);
                            span.text.push(*c);
                        }
                        Glyph::Cluster(s) => {
                            plain.push_str(s);
                            span.text.push_str(s);
                        }
                        Glyph::Continuation => (),
                    }
                }
            }
            plain.truncate(plain.trim_end_matches(' ').len());
            if !art.plain.is_empty() || !plain.is_empty() {
                art.plain.push(plain);
                art.styled.push(spans);
            }
        }
        while art.plain.last().is_some_and(String::is_empty) {
            art.plain.pop();
            art.styled.pop();
        }
        art
    }
}

fn flip_glyph(cell: &mut Cell, pairs: &str) {
    if matches!(cell.role, Role::Text | Role::EdgeLabel | Role::Title) {
        return;
    }
    if let Glyph::Char(c) = cell.glyph
        && let Some(i) = pairs.chars().position(|ch| ch == c)
        && let Some(flipped) = pairs.chars().nth(i ^ 1)
    {
        cell.glyph = Glyph::Char(flipped);
    }
}

pub(crate) fn mask_char(mask: u8) -> char {
    [
        ' ', '│', '│', '│', '─', '┘', '┐', '┤', '─', '└', '┌', '├', '─', '┴', '┬', '┼',
    ][usize::from(mask & 15)]
}

fn styled_char(c: char, style: u8) -> char {
    match (style, c) {
        (STY_DOT, '─') => '╌',
        (STY_DOT, '│') => '╎',
        (STY_THICK, '─') => '━',
        (STY_THICK, '│') => '┃',
        (STY_THICK, '┌') => '┏',
        (STY_THICK, '┐') => '┓',
        (STY_THICK, '└') => '┗',
        (STY_THICK, '┘') => '┛',
        (STY_THICK, '├') => '┣',
        (STY_THICK, '┤') => '┫',
        (STY_THICK, '┬') => '┳',
        (STY_THICK, '┴') => '┻',
        (STY_THICK, '┼') => '╋',
        _ => c,
    }
}
