// Copyright (c) 2021 Björn Ottosson. Ported via pi-tui under the MIT license.

use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RgbColor {
    pub r: f64,
    pub g: f64,
    pub b: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OkhslChannels {
    pub h: f64,
    pub s: f64,
    pub l: f64,
}

const LINEAR_SRGB_TO_LMS: [[f64; 3]; 3] = [
    [0.4122214694707629, 0.5363325372617349, 0.0514459932675022],
    [0.2119034958178251, 0.6806995506452344, 0.1073969535369405],
    [0.0883024591900564, 0.2817188391361215, 0.6299787016738222],
];
const LMS_TO_LAB: [[f64; 3]; 3] = [
    [0.210454268309314, 0.793617774702305, -0.0040720430116193],
    [1.9779985324311684, -2.42859224204858, 0.450593709617411],
    [0.0259040424655478, 0.7827717124575296, -0.8086757549230774],
];
const LAB_TO_LMS: [[f64; 3]; 3] = [
    [1.0, 0.3963377773761749, 0.2158037573099136],
    [1.0, -0.1055613458156586, -0.0638541728258133],
    [1.0, -0.0894841775298119, -1.2914855480194092],
];
const LMS_TO_LINEAR_SRGB: [[f64; 3]; 3] = [
    [
        4.076741636075958,
        -3.307_711_539_258_063,
        0.2309699031821043,
    ],
    [
        -1.2684379732850315,
        2.609_757_349_287_688,
        -0.341319376002657,
    ],
    [-0.0041960761386756, -0.7034186179359362, 1.7076146940746117],
];
const SATURATION_FIT: [([f64; 2], [f64; 5]); 3] = [
    (
        [-1.8817031, -0.80936501],
        [1.19086277, 1.76576728, 0.59662641, 0.75515197, 0.56771245],
    ),
    (
        [1.8144408, -1.19445267],
        [0.73956515, -0.45954404, 0.08285427, 0.12541073, -0.14503204],
    ),
    (
        [0.13110758, 1.81333971],
        [1.35733652, -0.00915799, -1.1513021, -0.50559606, 0.00692167],
    ),
];
const K1: f64 = 0.206;
const K2: f64 = 0.03;
const K3: f64 = (1.0 + K1) / (1.0 + K2);

fn dot([x, y, z]: [f64; 3], [a, b, c]: [f64; 3]) -> f64 {
    x * a + y * b + z * c
}
fn multiply(m: [[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    m.map(|row| dot(row, v))
}
fn square(x: f64) -> f64 {
    x * x
}
fn cube(x: f64) -> f64 {
    libm::pow(x, 3.0)
}

pub(crate) fn normalized_hue(hue: f64) -> f64 {
    ((hue % 360.0) + 360.0) % 360.0
}

pub fn oklab_to_okhsl_lightness(x: f64) -> f64 {
    0.5 * (K3 * x - K1 + (square(K3 * x - K1) + 4.0 * K2 * K3 * x).sqrt())
}

fn okhsl_to_oklab_lightness(x: f64) -> f64 {
    (x * x + K1 * x) / (K3 * (x + K2))
}
fn linear_to_srgb(x: f64) -> f64 {
    if x > 0.0031308 {
        1.055 * libm::pow(x, 1.0 / 2.4) - 0.055
    } else {
        12.92 * x
    }
}
fn srgb_to_linear(x: f64) -> f64 {
    if x <= 0.04045 {
        x / 12.92
    } else {
        libm::pow((x + 0.055) / 1.055, 2.4)
    }
}

pub fn oklab_to_linear_srgb(lab: [f64; 3]) -> [f64; 3] {
    multiply(LMS_TO_LINEAR_SRGB, multiply(LAB_TO_LMS, lab).map(cube))
}

pub fn rgb_to_oklab(RgbColor { r, g, b }: RgbColor) -> [f64; 3] {
    let rgb = [r / 255.0, g / 255.0, b / 255.0].map(srgb_to_linear);
    multiply(LMS_TO_LAB, multiply(LINEAR_SRGB_TO_LMS, rgb).map(v8_cbrt))
}

pub fn linear_srgb_to_rgb(linear: [f64; 3]) -> RgbColor {
    let [r, g, b] = linear.map(|x| (linear_to_srgb(x).clamp(0.0, 1.0) * 255.0).round());
    RgbColor { r, g, b }
}

fn lms_slopes(a: f64, b: f64) -> [f64; 3] {
    LAB_TO_LMS.map(|[_, x, y]| x * a + y * b)
}

fn halley_components(lms: [f64; 3], slopes: [f64; 3]) -> ([f64; 3], [f64; 3], [f64; 3]) {
    let cubes = lms.map(cube);
    let first = std::array::from_fn(|i| 3.0 * slopes[i] * square(lms[i]));
    let second = std::array::from_fn(|i| 6.0 * square(slopes[i]) * lms[i]);
    (cubes, first, second)
}

fn max_saturation(a: f64, b: f64) -> f64 {
    let channel = SATURATION_FIT
        .iter()
        .position(|&([x, y], _)| x * a + y * b > 1.0)
        .unwrap_or(2);
    let [k0, k1, k2, k3, k4] = SATURATION_FIT[channel].1;
    let weights = LMS_TO_LINEAR_SRGB[channel];
    let sat = k0 + k1 * a + k2 * b + k3 * a * a + k4 * a * b;
    let slopes = lms_slopes(a, b);
    let (cubes, first, second) = halley_components(slopes.map(|k| 1.0 + sat * k), slopes);
    let f = dot(weights, cubes);
    let f1 = dot(weights, first);
    let f2 = dot(weights, second);
    sat - f * f1 / (f1 * f1 - 0.5 * f * f2)
}

fn cusp(a: f64, b: f64) -> [f64; 2] {
    let saturation = max_saturation(a, b);
    let [r, g, b] = oklab_to_linear_srgb([1.0, saturation * a, saturation * b]);
    let l = v8_cbrt(1.0 / r.max(g).max(b));
    [l, l * saturation]
}

fn max_chroma(a: f64, b: f64, l: f64, [cusp_l, cusp_c]: [f64; 2]) -> f64 {
    if l <= cusp_l {
        return cusp_c * l / cusp_l;
    }
    let t = cusp_c * (l - 1.0) / (cusp_l - 1.0);
    let slopes = lms_slopes(a, b);
    let (cubes, first, second) = halley_components(slopes.map(|k| l + t * k), slopes);
    let steps = LMS_TO_LINEAR_SRGB.map(|row| {
        let f = dot(row, cubes) - 1.0;
        let f1 = dot(row, first);
        let f2 = dot(row, second);
        let u = f1 / (f1 * f1 - 0.5 * f * f2);
        if u >= 0.0 { -f * u } else { f64::MAX }
    });
    t + steps.into_iter().fold(f64::MAX, f64::min)
}

fn chroma_stops(l: f64, a: f64, b: f64) -> [f64; 3] {
    let peak = cusp(a, b);
    let max = max_chroma(a, b, l, peak);
    let k = max / (l * (peak[1] / peak[0])).min((1.0 - l) * (peak[1] / (1.0 - peak[0])));
    let mid_s = 0.11516993
        + 1.0
            / (7.4477897
                + 4.1590124 * b
                + a * (-2.19557347
                    + 1.75198401 * b
                    + a * (-2.13704948 - 10.02301043 * b
                        + a * (-4.24894561 + 5.38770819 * b + 4.69891013 * a))));
    let mid_t = 0.11239642
        + 1.0
            / (1.6132032 - 0.68124379 * b
                + a * (0.40370612
                    + 0.90148123 * b
                    + a * (-0.27087943
                        + 0.6122399 * b
                        + a * (0.00299215 - 0.45399568 * b - 0.14661872 * a))));
    let mid = 0.9
        * k
        * (1.0 / (1.0 / libm::pow(l * mid_s, 4.0) + 1.0 / libm::pow((1.0 - l) * mid_t, 4.0)))
            .sqrt()
            .sqrt();
    let c0 = (1.0 / (1.0 / square(l * 0.4) + 1.0 / square((1.0 - l) * 0.8))).sqrt();
    [c0, mid, max]
}

pub fn okhsl_to_rgb(hue: f64, saturation: f64, lightness: f64) -> RgbColor {
    let l = okhsl_to_oklab_lightness(lightness);
    let lab = if l > 0.0 && l < 1.0 && saturation > 0.0 {
        let angle = 2.0 * PI * normalized_hue(hue) / 360.0;
        let a = libm::cos(angle);
        let b = libm::sin(angle);
        let [c0, mid, max] = chroma_stops(l, a, b);
        let chroma = if saturation < 0.8 {
            let t = 1.25 * saturation;
            let k1 = 0.8 * c0;
            t * k1 / (1.0 - (1.0 - k1 / mid) * t)
        } else {
            let t = 5.0 * (saturation - 0.8);
            let k1 = 0.2 * square(mid) * square(1.25) / c0;
            mid + t * k1 / (1.0 - (1.0 - k1 / (max - mid)) * t)
        };
        [l, chroma * a, chroma * b]
    } else {
        [l, 0.0, 0.0]
    };
    linear_srgb_to_rgb(oklab_to_linear_srgb(lab))
}

pub fn rgb_to_okhsl(rgb: RgbColor) -> OkhslChannels {
    let [l, a, b] = rgb_to_oklab(rgb);
    let chroma = v8_hypot(a, b);
    let lightness = oklab_to_okhsl_lightness(l);
    if chroma < 1e-9 || lightness <= 0.0 || lightness >= 1.0 {
        return OkhslChannels {
            h: 0.0,
            s: 0.0,
            l: lightness,
        };
    }
    let hue = (libm::atan2(b, a) * 180.0 / PI + 360.0) % 360.0;
    let [c0, mid, max] = chroma_stops(l, a / chroma, b / chroma);
    let saturation = if chroma < mid {
        let k1 = 0.8 * c0;
        0.8 * (chroma / (k1 + (1.0 - k1 / mid) * chroma))
    } else {
        let k1 = 0.2 * square(mid) * square(1.25) / c0;
        let offset = chroma - mid;
        0.8 + 0.2 * (offset / (k1 + (1.0 - k1 / (max - mid)) * offset))
    };
    OkhslChannels {
        h: hue,
        s: saturation.clamp(0.0, 1.0),
        l: lightness,
    }
}

// V8 scales both channels before summing their squares. The order changes the last bits.
pub(crate) fn v8_hypot(a: f64, b: f64) -> f64 {
    let max = a.abs().max(b.abs());
    if max == 0.0 {
        return 0.0;
    }
    max * (square(a.abs() / max) + square(b.abs() / max)).sqrt()
}

// V8's final Newton step does not always return the correctly rounded cube root from libm.
fn v8_cbrt(x: f64) -> f64 {
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    let xh = (x.to_bits() >> 32) as u32;
    let sign = xh & 0x80000000;
    let high = xh & 0x7fffffff;
    let estimate = if high < 0x00100000 {
        let scaled = ((x * 18_014_398_509_481_984.0).to_bits() >> 32) as u32;
        (scaled & 0x7fffffff) / 3 + 696_219_795
    } else {
        high / 3 + 715_094_163
    };
    let t = f64::from_bits(u64::from(sign | estimate) << 32);
    let r = (t * t) * (t / x);
    let t = t
        * ((f64::from_bits(0x3ffe03e60f61e692)
            + r * (f64::from_bits(0xbffe28e092f02420) + r * f64::from_bits(0x3ff9f1604a49d6c2)))
            + ((r * r) * r)
                * (f64::from_bits(0xbfe844cbbee751d9) + r * f64::from_bits(0x3fc2b000d4e4edd7)));
    let t = f64::from_bits((t.to_bits() + 0x80000000) & 0xffffffffc0000000);
    let r = x / (t * t);
    let r = (r - t) / ((t + t) + r);
    t + t * r
}
