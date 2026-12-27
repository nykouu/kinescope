//! Finds the person in a picture, with a small neural network: MediaPipe Selfie Segmentation by Google (landscape), under the
//! Apache License 2.0. It is so simple that running it takes less than any library for it.

pub const WIDTH: usize = 256;
pub const HEIGHT: usize = 144;

/// Channels, each with its rows
#[derive(Clone, Default)]
struct Values {
    channels: usize,
    h: usize,
    w: usize,
    data: Vec<f32>,
}

impl Values {
    fn shape(&mut self, channels: usize, h: usize, w: usize) {
        (self.channels, self.h, self.w) = (channels, h, w);
        self.data.clear();
        self.data.resize(channels * h * w, 0.0);
    }

    fn channel(&self, i: usize) -> &[f32] {
        let long = self.h * self.w;
        &self.data[i * long..][..long]
    }
}

enum Layer {
    Conv {
        from: usize,
        size: usize,
        stride: usize,
        before: usize,
        weights: Vec<f32>,
        bias: Vec<f32>,
    },
    /// The same, but every channel for itself
    Each {
        from: usize,
        size: usize,
        stride: usize,
        before: usize,
        weights: Vec<f32>,
        bias: Vec<f32>,
    },
    /// To twice the size, and one channel
    Grow {
        from: usize,
        weights: Vec<f32>,
        bias: f32,
    },
    Relu(usize),
    HardSwish(usize),
    Sigmoid(usize),
    Mean(usize),
    Add(usize, usize),
    Mul(usize, usize),
    Resize {
        from: usize,
        h: usize,
        w: usize,
    },
}

pub struct Model {
    layers: Vec<Layer>,
    /// The picture, and then what each layer made of it
    values: Vec<Values>,
}

impl Model {
    pub fn new() -> Model {
        let file: &[u8] = include_bytes!("../../model/person.model");
        let end = file.windows(2).position(|w| w == b"\n\n").expect("the list of layers has an end");
        let text = std::str::from_utf8(&file[..end]).expect("text");
        let mut numbers = file[end + 2..].as_chunks::<2>().0.iter().map(|b| half(u16::from_le_bytes(*b)));
        let mut take = |n: usize| numbers.by_ref().take(n).collect::<Vec<_>>();
        let mut channels = vec![3];
        let layers: Vec<Layer> = text
            .lines()
            .map(|line| {
                let (name, rest) = line.split_once(' ').expect("a layer has an input");
                let n: Vec<usize> = rest.split(' ').map(|n| n.parse().expect("a number")).collect();
                let from = n[0];
                let had = channels[from];
                channels.push(if matches!(name, "conv" | "each") { n[1] } else { had });
                match name {
                    "conv" => Layer::Conv { from, size: n[2], stride: n[3], before: n[4], weights: take(n[1] * had * n[2] * n[2]), bias: take(n[1]) },
                    "each" => Layer::Each { from, size: n[2], stride: n[3], before: n[4], weights: take(n[1] * n[2] * n[2]), bias: take(n[1]) },
                    "grow" => Layer::Grow { from, weights: take(had * 4), bias: take(1)[0] },
                    "relu" => Layer::Relu(from),
                    "hardswish" => Layer::HardSwish(from),
                    "sigmoid" => Layer::Sigmoid(from),
                    "mean" => Layer::Mean(from),
                    "add" => Layer::Add(from, n[1]),
                    "mul" => Layer::Mul(from, n[1]),
                    "resize" => Layer::Resize { from, h: n[1], w: n[2] },
                    other => unreachable!("no layer is called {other}"),
                }
            })
            .collect();
        let mut values = vec![Values::default(); layers.len() + 1];
        values[0].shape(3, HEIGHT, WIDTH);
        Model { layers, values }
    }

    /// Where to put the picture: all of the red, from 0 to 1, then green and blue.
    pub fn input(&mut self) -> &mut [f32] {
        &mut self.values[0].data
    }

    /// How much of a person each pixel is, from 0 to 1
    pub fn run(&mut self) -> &[f32] {
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: this computer can do it, as was just checked.
            unsafe { self.run_fast() };
            return &self.values.last().expect("a result").data;
        }
        self.run_all();
        &self.values.last().expect("a result").data
    }

    /// The same code, for processors with larger registers
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,fma")]
    unsafe fn run_fast(&mut self) {
        self.run_all();
    }

    #[inline(always)]
    fn run_all(&mut self) {
        for (i, layer) in self.layers.iter().enumerate() {
            let (done, rest) = self.values.split_at_mut(i + 1);
            let to = &mut rest[0];
            match layer {
                Layer::Conv { from, size: 1, weights, bias, .. } => points(&done[*from], weights, bias, to),
                Layer::Conv { from, size, stride, before, weights, bias } => {
                    let from = &done[*from];
                    to.shape(bias.len(), from.h.div_ceil(*stride), from.w.div_ceil(*stride));
                    let long = to.h * to.w;
                    for (out, (to_channel, b)) in to.data.chunks_exact_mut(long).zip(bias).enumerate() {
                        to_channel.fill(*b);
                        for c in 0..from.channels {
                            let weights = &weights[(out * from.channels + c) * size * size..][..size * size];
                            window(from.channel(c), (from.h, from.w), weights, (*size, *stride, *before), to_channel, to.w);
                        }
                    }
                }
                Layer::Each { from, size, stride, before, weights, bias } => {
                    let from = &done[*from];
                    to.shape(bias.len(), from.h.div_ceil(*stride), from.w.div_ceil(*stride));
                    let (long, wide) = (to.h * to.w, to.w);
                    for (c, (to_channel, b)) in to.data.chunks_exact_mut(long).zip(bias).enumerate() {
                        to_channel.fill(*b);
                        window(from.channel(c), (from.h, from.w), &weights[c * size * size..][..size * size], (*size, *stride, *before), to_channel, wide);
                    }
                }
                Layer::Grow { from, weights, bias } => {
                    let from = &done[*from];
                    to.shape(1, from.h * 2, from.w * 2);
                    to.data.fill(*bias);
                    for (c, k) in weights.as_chunks::<4>().0.iter().enumerate() {
                        for (y, row) in from.channel(c).chunks_exact(from.w).enumerate() {
                            for (x, v) in row.iter().enumerate() {
                                for (i, k) in k.iter().enumerate() {
                                    to.data[(y * 2 + i / 2) * from.w * 2 + x * 2 + i % 2] += v * k;
                                }
                            }
                        }
                    }
                }
                Layer::Relu(from) => each(&done[*from], to, |v| v.max(0.0)),
                Layer::HardSwish(from) => each(&done[*from], to, |v| v * (v / 6.0 + 0.5).clamp(0.0, 1.0)),
                Layer::Sigmoid(from) => each(&done[*from], to, |v| 1.0 / (1.0 + (-v).exp())),
                Layer::Mean(from) => {
                    let from = &done[*from];
                    to.shape(from.channels, 1, 1);
                    for (c, t) in to.data.iter_mut().enumerate() {
                        *t = from.channel(c).iter().sum::<f32>() / (from.h * from.w) as f32;
                    }
                }
                Layer::Add(a, b) => {
                    let (a, b) = (&done[*a], &done[*b]);
                    to.shape(a.channels, a.h, a.w);
                    to.data.iter_mut().zip(a.data.iter().zip(&b.data)).for_each(|(t, (a, b))| *t = a + b);
                }
                Layer::Mul(a, b) => {
                    // By one number for the whole channel
                    let (a, b) = (&done[*a], &done[*b]);
                    to.shape(a.channels, a.h, a.w);
                    for (c, t) in to.data.chunks_exact_mut(a.h * a.w).enumerate() {
                        let by = b.data[c];
                        t.iter_mut().zip(a.channel(c)).for_each(|(t, a)| *t = a * by);
                    }
                }
                Layer::Resize { from, h, w } => resize(&done[*from], (*h, *w), to),
            }
        }
    }
}

#[inline(always)]
fn each(from: &Values, to: &mut Values, f: impl Fn(f32) -> f32) {
    to.shape(from.channels, from.h, from.w);
    to.data.iter_mut().zip(&from.data).for_each(|(t, v)| *t = f(*v));
}

/// Every pixel for itself, from all channels. Most of the work, so four channels at a time, and only as many pixels as the
/// processor can keep close.
#[inline(always)]
fn points(from: &Values, weights: &[f32], bias: &[f32], to: &mut Values) {
    const TILE: usize = 512;
    to.shape(bias.len(), from.h, from.w);
    let long = from.h * from.w;
    for start in (0..long).step_by(TILE) {
        let end = (start + TILE).min(long);
        for (out, (t, b)) in to.data.chunks_exact_mut(long).zip(bias).enumerate() {
            let t = &mut t[start..end];
            t.fill(*b);
            let weights = &weights[out * from.channels..][..from.channels];
            for (i, k) in weights.chunks(4).enumerate() {
                let channel = |c: usize| &from.channel(i * 4 + c)[start..end];
                if let [k0, k1, k2, k3] = *k {
                    let (a, b, c, d) = (channel(0), channel(1), channel(2), channel(3));
                    for (((t, a), b), (c, d)) in t.iter_mut().zip(a).zip(b).zip(c.iter().zip(d)) {
                        *t += a * k0 + b * k1 + c * k2 + d * k3;
                    }
                } else {
                    for (c, k) in k.iter().enumerate() {
                        t.iter_mut().zip(channel(c)).for_each(|(t, v)| *t += v * k);
                    }
                }
            }
        }
    }
}

/// Adds what the weights make of the pixels around each one. Outside of the picture there is nothing.
#[inline(always)]
fn window(from: &[f32], (h, w): (usize, usize), weights: &[f32], (size, stride, before): (usize, usize, usize), to: &mut [f32], wide: usize) {
    for (y, t) in to.chunks_exact_mut(wide).enumerate() {
        for (ky, weights) in weights.chunks_exact(size).enumerate() {
            let Some(row) = (y * stride + ky).checked_sub(before).filter(|y| *y < h).map(|y| &from[y * w..][..w]) else { continue };
            for (kx, k) in weights.iter().enumerate() {
                // The first one that is inside, and from where it gets its pixel
                let first = before.saturating_sub(kx).div_ceil(stride);
                let start = first * stride + kx - before;
                if start < w && first < wide {
                    if stride == 1 {
                        t[first..].iter_mut().zip(&row[start..]).for_each(|(t, v)| *t += v * k);
                    } else {
                        t[first..].iter_mut().zip(row[start..].iter().step_by(stride)).for_each(|(t, v)| *t += v * k);
                    }
                }
            }
        }
    }
}

#[inline(always)]
fn resize(from: &Values, (h, w): (usize, usize), to: &mut Values) {
    let places = |old: usize, new: usize| -> Vec<(usize, usize, f32)> { (0..new).map(|i| between(i, old, new)).collect() };
    let (rows, columns) = (places(from.h, h), places(from.w, w));
    to.shape(from.channels, h, w);
    for (c, t) in to.data.chunks_exact_mut(h * w).enumerate() {
        let from_channel = from.channel(c);
        for (t, (y0, y1, fy)) in t.chunks_exact_mut(w).zip(&rows) {
            let (upper, lower) = (&from_channel[y0 * from.w..][..from.w], &from_channel[y1 * from.w..][..from.w]);
            for (t, (x0, x1, fx)) in t.iter_mut().zip(&columns) {
                let mix = |row: &[f32]| row[*x0] + (row[*x1] - row[*x0]) * fx;
                let (a, b) = (mix(upper), mix(lower));
                *t = a + (b - a) * fy;
            }
        }
    }
}

/// Which two old pixels a new one lies between, and how close to the second one
pub fn between(i: usize, old: usize, new: usize) -> (usize, usize, f32) {
    let at = ((i as f32 + 0.5) * old as f32 / new as f32 - 0.5).clamp(0.0, (old - 1) as f32);
    (at as usize, (at as usize + 1).min(old - 1), at.fract())
}

fn half(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let (exponent, rest) = (i32::from(bits >> 10 & 31), f32::from(bits & 0x3ff) / 1024.0);
    sign * if exponent == 0 { rest * 2f32.powi(-14) } else { (1.0 + rest) * 2f32.powi(exponent - 15) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves() {
        assert_eq!([0x3c00, 0xc000, 0x3555, 0x0001].map(half), [1.0, -2.0, 0.333_251_95, 5.960_464_5e-8]);
    }

    #[test]
    fn runs() {
        let mut m = Model::new();
        let used: usize = m.layers.len();
        assert_eq!(used, 136);
        m.input().fill(0.5);
        let grey = m.run();
        assert_eq!(grey.len(), WIDTH * HEIGHT);
        assert!(grey.iter().all(|v| (0.0..=1.0).contains(v)));
        assert!(grey.iter().sum::<f32>() / (grey.len() as f32) < 0.2, "nobody is there");
    }

    /// With a picture as raw RGB of this size, and the result of ONNX Runtime for it as 32 bit floats
    #[test]
    fn same_as_onnx_runtime() {
        let (Some(picture), Some(wanted)) = (std::env::var_os("PERSON_PICTURE"), std::env::var_os("PERSON_RESULT")) else { return };
        let picture = std::fs::read(picture).unwrap();
        let wanted: Vec<f32> = std::fs::read(wanted).unwrap().as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let mut m = Model::new();
        for (i, p) in picture.as_chunks::<3>().0.iter().enumerate() {
            (0..3).for_each(|c| m.input()[c * WIDTH * HEIGHT + i] = f32::from(p[c]) / 255.0);
        }
        let start = std::time::Instant::now();
        (0..19).for_each(|_| assert!(!m.run().is_empty()));
        let mut most = 0f32;
        m.run().iter().zip(&wanted).for_each(|(a, b)| most = most.max((a - b).abs()));
        eprintln!("{:?} each, off by {most} at most", start.elapsed() / 20);
        assert!(most < 0.02);
    }
}
