use std::{hint::black_box, rc::Rc, time::Instant};

use felan_tui_core::Component;
use felan_tui_markdown::{Markdown, MarkdownOptions, MarkdownTheme, StreamingMarkdown};

const BLOCKS: usize = 400;
const RENDERS: usize = 500;
const WIDTH: usize = 80;

fn measure(label: &str, mut source: String, mut update: impl FnMut(&str)) {
    update(&source);
    let start = Instant::now();
    for _ in 0..RENDERS {
        source.push('x');
        update(&source);
    }
    let elapsed = start.elapsed().as_secs_f64();
    println!("{label}: {elapsed:.3} s for {RENDERS} updates");
}

fn main() {
    let mut source = (1..BLOCKS)
        .map(|n| format!("Block {n}: **bold** and *italic*, with `[code]` and [link](/docs).\n\n"))
        .collect::<String>();
    source.push_str("Tail: ");
    let theme = Rc::new(MarkdownTheme::default());
    let options = MarkdownOptions::default();
    let mut direct = Markdown::new("", 0, 0, theme.clone(), None, options.clone());
    measure("Direct", source.clone(), |source| {
        direct.set_text(source);
        black_box(direct.render(WIDTH));
    });
    let mut stream = StreamingMarkdown::new("", 0, theme.clone(), options.clone());
    measure("Streaming", source.clone(), |source| {
        stream.set_text(source);
        black_box(stream.render(WIDTH));
    });
    let first_separator = source
        .find("\n\n")
        .expect("The fixture starts with a paragraph");
    source.replace_range(..first_separator, "$$x^2$$");
    let mut whole = StreamingMarkdown::new("", 0, theme, options);
    measure("Streaming with display math", source, |source| {
        whole.set_text(source);
        black_box(whole.render(WIDTH));
    });
}
