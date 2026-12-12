use std::{hint::black_box, time::Instant};

use felan_tui_core::utils::visible_width;

#[test]
#[ignore = "run in release mode to measure terminal line widths"]
fn formatted_line_width() {
    const LINES: usize = 8192;
    const PASSES: usize = 8;
    const SAMPLES: usize = 7;
    let lines = [
        ("ascii", "|", "#".repeat(16), "engine status: ready"),
        ("box", "│", "█".repeat(16), "engine status: ready"),
        ("mixed", "│", "█".repeat(16), "Ωπ Ж\u{0483} 界✈️👩‍💻 ready"),
    ]
    .map(|(name, edge, fill, text)| {
        let rows: Vec<_> = (0..LINES)
            .map(|i| {
                format!(
                    "\x1b[34m{edge}\x1b[0m {text}\t\x1b[38;5;47m{fill}\x1b[0m \
                     \x1b]8;;https://example.test/row/{i}\x1b\\row {i:04}\x1b]8;;\x1b\\ \x1b[34m{edge}\x1b[0m"
                )
            })
            .collect();
        (name, rows)
    });
    let mut samples = [[0.0; SAMPLES]; 3];
    for (sample, _) in (0..SAMPLES).enumerate() {
        for (i, (_, rows)) in lines.iter().enumerate() {
            let start = Instant::now();
            for _ in 0..PASSES {
                for row in rows {
                    black_box(visible_width(black_box(row)));
                }
            }
            samples[i][sample] = start.elapsed().as_secs_f64() * 1.0e9 / (LINES * PASSES) as f64;
        }
    }
    for ((name, _), mut samples) in lines.iter().zip(samples) {
        samples.sort_by(f64::total_cmp);
        println!(
            "{name}: {:.1} ns/line, samples {samples:.1?}",
            samples[SAMPLES / 2]
        );
    }
}
