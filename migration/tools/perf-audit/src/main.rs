mod sqlite;

use felan_perf_audit::{
    MESSAGE_SIZES, check_recording, history_frame, message_frame, messages, text, typed_message,
};
use std::{error::Error, hint::black_box, sync::Arc, time::Instant};

const RUNS: usize = 7;

fn measure<T>(operation: &str, iterations: u32, mut run: impl FnMut() -> T) {
    let batch = |run: &mut dyn FnMut() -> T| {
        let start = Instant::now();
        for _ in 0..iterations {
            black_box(run());
        }
        start.elapsed().as_secs_f64() * 1e6 / f64::from(iterations)
    };
    batch(&mut run);
    report(operation, std::array::from_fn(|_| batch(&mut run)));
}

fn report(operation: &str, mut samples: [f64; RUNS]) {
    samples.sort_by(f64::total_cmp);
    println!(
        "{operation:31} {:>10.3} us/op [{:.3}, {:.3}]",
        samples[RUNS / 2],
        samples[0],
        samples[RUNS - 1],
    );
}

fn main() -> Result<(), Box<dyn Error>> {
    let (count, node) = check_recording()?;
    println!("{count}/{count} frame cases match Node {node}.");
    println!("Medians of seven batches. Brackets give the minimum and maximum batch.");
    for tokens in MESSAGE_SIZES {
        let input = text(tokens);
        let frame = message_frame(tokens);
        let message = Arc::new(typed_message(&frame)?);
        let iterations = match tokens {
            50 => 20_000,
            2_000 => 8_000,
            _ => 1_000,
        };
        println!("\n{tokens} approximate tokens, {} text bytes", input.len());
        measure("assistant deep clone", iterations, || {
            black_box(&*message).clone()
        });
        measure("frozen assistant Arc clone", iterations, || {
            Arc::clone(black_box(&message))
        });
        measure("Felan JSON Value", iterations, || {
            felan_json::to_string(black_box(&frame))
        });
        measure("serde_json Value", iterations, || {
            serde_json::to_string(black_box(&frame))
        });
        measure("Felan JSON typed message", iterations, || {
            felan_json::serialize(black_box(&*message))
        });
        measure("serde_json typed message", iterations, || {
            serde_json::to_string(black_box(&*message))
        });
        measure("Felan v1 frame", iterations, || {
            felan_protocol::encode_frame(black_box(&frame))
        });
        measure("UTF-16 round trip + offset", iterations, || {
            let units: Vec<_> = black_box(&input).encode_utf16().collect();
            String::from_utf16(&units).map(|s| s.chars().count())
        });
        measure("UTF-8 point count only", iterations, || {
            black_box(&input).chars().count()
        });
    }
    let history = Arc::new(messages(500));
    let frame = history_frame(&history);
    println!("\n500 turns, {} messages (unpaged payload)", history.len());
    measure("history deep clone", 80, || black_box(&*history).clone());
    measure("frozen history Arc clone", 20_000, || {
        Arc::clone(black_box(&history))
    });
    measure("Felan JSON Value", 80, || {
        felan_json::to_string(black_box(&frame))
    });
    measure("serde_json Value", 80, || {
        serde_json::to_string(black_box(&frame))
    });
    measure("Felan v1 frame", 80, || {
        felan_protocol::encode_frame(black_box(&frame))
    });
    sqlite::measure(&felan_json::to_string(&message_frame(50)))
}
