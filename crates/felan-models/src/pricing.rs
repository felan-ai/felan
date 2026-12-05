use crate::{ModelCost, Usage};

pub fn price_usage(u: &mut Usage, r: &ModelCost, minimum_tier: Option<f64>) {
    let size = u.input + u.cache_read + u.cache_write;
    let (i, o, read, write) = r
        .tiers
        .iter()
        .flatten()
        .filter(|t| {
            size > t.input_tokens_above
                && minimum_tier.is_none_or(|minimum| t.input_tokens_above > minimum)
        })
        .reduce(|best, t| {
            if t.input_tokens_above > best.input_tokens_above {
                t
            } else {
                best
            }
        })
        .map(|t| (t.input, t.output, t.cache_read, t.cache_write))
        .unwrap_or((r.input, r.output, r.cache_read, r.cache_write));
    let c = &mut u.cost;
    c.input = i / 1e6 * u.input;
    let images = if r.image_output.is_some() {
        u.output.min(u.image_output.unwrap_or(u.output))
    } else {
        0.
    };
    c.output = (o * (u.output - images) + r.image_output.unwrap_or(0.) * images) / 1e6;
    c.cache_read = read / 1e6 * u.cache_read;
    let long = u.cache_write1h.unwrap_or(0.);
    c.cache_write = (write * (u.cache_write - long) + i * 2. * long) / 1e6;
    c.total = c.input + c.output + c.cache_read + c.cache_write;
    c.total_from_provider = Some(false);
}
