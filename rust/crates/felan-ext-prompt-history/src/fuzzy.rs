pub(crate) fn js_whitespace(c: char) -> bool {
    matches!(c, '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub(crate) struct FuzzyQuery(Vec<Token>);

impl FuzzyQuery {
    pub(crate) fn new(query: &str) -> Self {
        Self(
            query
                .split(|c| c == '/' || js_whitespace(c))
                .filter(|s| !s.is_empty())
                .map(Token::new)
                .collect(),
        )
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn score(&self, text: &str) -> Option<f64> {
        let text: Vec<_> = text.to_lowercase().encode_utf16().collect();
        self.0.iter().try_fold(0.0, |sum, token| {
            token
                .primary
                .score(&text)
                .or_else(|| {
                    token
                        .swapped
                        .as_ref()?
                        .score(&text)
                        .map(|score| score + 5.0)
                })
                .map(|score| sum + score)
        })
    }
}

struct Token {
    primary: Pattern,
    swapped: Option<Pattern>,
}

impl Token {
    fn new(token: &str) -> Self {
        let lower = token.to_lowercase();
        let swapped = lower
            .bytes()
            .position(|b| b.is_ascii_digit() != lower.as_bytes()[0].is_ascii_digit())
            .and_then(|i| {
                let (a, b) = lower.split_at(i);
                let letters = |s: &str| s.bytes().all(|b| b.is_ascii_lowercase());
                let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
                ((letters(a) && digits(b)) || (digits(a) && letters(b)))
                    .then(|| Pattern::new(&format!("{b}{a}")))
            });
        Self {
            primary: Pattern::new(&lower),
            swapped,
        }
    }
}

struct Pattern {
    units: Vec<u16>,
    prefix: Vec<usize>,
}

impl Pattern {
    fn new(pattern: &str) -> Self {
        let units: Vec<_> = pattern.encode_utf16().collect();
        let mut prefix = vec![0; units.len()];
        for i in 1..units.len() {
            let mut j = prefix[i - 1];
            while j > 0 && units[j] != units[i] {
                j = prefix[j - 1];
            }
            prefix[i] = j + usize::from(units[j] == units[i]);
        }
        Self { units, prefix }
    }

    fn score(&self, text: &[u16]) -> Option<f64> {
        let mut positions = Vec::with_capacity(self.units.len());
        let mut matches = text.iter().enumerate();
        for unit in &self.units {
            positions.push(matches.find(|(_, c)| c == &unit)?.0);
        }
        let mut score = score_positions(text, positions.iter().copied());
        let mut matched = 0;
        let mut first = None;
        for i in positions[0]..text.len() {
            while matched > 0 && self.units[matched] != text[i] {
                matched = self.prefix[matched - 1];
            }
            if self.units[matched] == text[i] {
                matched += 1;
            }
            if matched == self.units.len() {
                let start = i + 1 - matched;
                score = score.min(score_positions(text, start..=i));
                if is_boundary(text, start) {
                    break;
                }
                first.get_or_insert(start);
                matched = self.prefix[matched - 1];
            }
            // Later exact matches can only improve on the first by gaining a boundary at their start.
            if first.is_some_and(|start| i.saturating_sub(self.units.len() - 1) > start + 100) {
                break;
            }
        }
        if self.units == text {
            score -= 100.0;
        }
        Some(score)
    }
}

fn is_boundary(text: &[u16], i: usize) -> bool {
    i == 0
        || char::from_u32(u32::from(text[i - 1]))
            .is_some_and(|c| js_whitespace(c) || matches!(c, '-' | '_' | '.' | '/' | ':'))
}

fn score_positions(text: &[u16], positions: impl Iterator<Item = usize>) -> f64 {
    let mut score = 0.0;
    let mut last = -1;
    let mut consecutive = 0;
    for i in positions {
        let gap = i as isize - last - 1;
        if gap == 0 {
            consecutive += 1;
            score -= f64::from(consecutive * 5);
        } else {
            consecutive = 0;
            if last >= 0 {
                score += (gap * 2) as f64;
            }
        }
        if is_boundary(text, i) {
            score -= 10.0;
        }
        score += i as f64 * 0.1;
        last = i as isize;
    }
    score
}
