#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WheelScrollLines {
    Auto,
    Fixed(f64),
}

pub struct WheelScrollAccelerator {
    lines: WheelScrollLines,
    accelerate: bool,
    last_time: f64,
    last_direction: isize,
    average_gap: Option<f64>,
    carry: f64,
}

impl WheelScrollAccelerator {
    pub fn new(lines: WheelScrollLines, accelerate: bool) -> Self {
        Self {
            lines,
            accelerate,
            last_time: f64::NEG_INFINITY,
            last_direction: 0,
            average_gap: None,
            carry: 0.0,
        }
    }

    pub fn set_lines(&mut self, lines: WheelScrollLines) {
        *self = Self::new(lines, self.accelerate);
    }

    pub fn next(&mut self, direction: isize, now_ms: f64) -> isize {
        if let WheelScrollLines::Fixed(lines) = self.lines {
            return if lines.is_finite() {
                lines.floor().max(1.0) as isize
            } else {
                1
            };
        }
        if !self.accelerate {
            return 1;
        }
        let gap = now_ms - self.last_time;
        let same_gesture = direction == self.last_direction && gap <= 200.0;
        self.last_time = now_ms;
        self.last_direction = direction;
        if !same_gesture {
            self.average_gap = None;
            self.carry = 0.0;
            return 1;
        }
        if gap < 5.0 {
            return 1;
        }
        let average = self.average_gap.map_or(gap, |old| (old + gap) / 2.0);
        self.average_gap = Some(average);
        let lines = (100.0 / average).clamp(1.0, 6.0) + self.carry;
        self.carry = lines.fract();
        lines.floor() as isize
    }
}
