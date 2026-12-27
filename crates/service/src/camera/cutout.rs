//! Makes everything but the person transparent.

use super::person::{between, Model, HEIGHT, WIDTH};

/// The mask gets its fine edges at this size: twice that of the model.
const MID_W: usize = WIDTH * 2;
const MID_H: usize = HEIGHT * 2;
/// How far around a pixel to look for how brightness and mask belong together, and how much contrast counts as an edge
const RADIUS: usize = 6;
const FLAT: f32 = 0.0006;

pub struct Cutout {
    model: Model,
    /// The last masks, which calm the new one down
    mask: Vec<f32>,
}

impl Cutout {
    pub fn new() -> Cutout {
        Cutout { model: Model::new(), mask: Vec::new() }
    }

    /// `picture` is RGBA. Only the alpha changes.
    pub fn apply(&mut self, picture: &mut [u8], w: usize, h: usize) {
        shrink(picture, w, h, self.model.input());
        let new = self.model.run();
        if self.mask.is_empty() {
            self.mask = new.to_vec();
        }
        for (m, n) in self.mask.iter_mut().zip(new) {
            // Small changes are mostly noise, large ones movement.
            let by = ((n - *m).abs() * 1.5).clamp(0.35, 1.0);
            *m += (n - *m) * by;
        }
        let mut mask = self.mask.clone();
        without_islands(&mut mask);
        let light = brightness(picture, w, h);
        let mask = enlarge(&mask, WIDTH, HEIGHT, MID_W, MID_H);
        let (slope, offset) = guide(&light, &mask);
        // Row by row at full size: what the brightness of a pixel says about it
        let (rows, columns) = (places(MID_H, h), places(MID_W, w));
        let (mut s, mut o, mut m) = (vec![0f32; MID_W], vec![0f32; MID_W], vec![0f32; MID_W]);
        for (row, (y0, y1, fy)) in picture.chunks_exact_mut(w * 4).zip(&rows) {
            for (to, from) in [(&mut s, &slope), (&mut o, &offset), (&mut m, &mask)] {
                let (a, b) = (&from[y0 * MID_W..][..MID_W], &from[y1 * MID_W..][..MID_W]);
                to.iter_mut().zip(a.iter().zip(b)).for_each(|(t, (a, b))| *t = a + (b - a) * fy);
            }
            for (p, (x0, x1, fx)) in row.as_chunks_mut::<4>().0.iter_mut().zip(&columns) {
                // Most of it is far from any edge.
                let (a, b) = (m[*x0], m[*x1]);
                if a < 0.01 && b < 0.01 {
                    p[3] = 0;
                    continue;
                }
                if a > 0.96 && b > 0.96 {
                    p[3] = 255;
                    continue;
                }
                let mix = |v: &[f32]| v[*x0] + (v[*x1] - v[*x0]) * fx;
                let rough = mix(&m);
                let fine = mix(&s) * luma(p) + mix(&o);
                // Far from the edge the model knows better.
                let (least, most) = (((rough - 0.85) * 10.0).clamp(0.0, 1.0), (rough * 10.0).clamp(0.0, 1.0));
                p[3] = (((fine - 0.3) / 0.45).clamp(least, most) * 255.0 + 0.5) as u8;
            }
        }
    }
}

/// Removes what is small next to the person, such as a thing in the background that looks a little like one. A raised hand is
/// larger than that.
fn without_islands(mask: &mut [f32]) {
    let mut island = vec![0usize; mask.len()];
    // Of number 0 there is nothing.
    let mut sizes = vec![0usize];
    let mut open = Vec::new();
    for start in 0..mask.len() {
        if island[start] != 0 || mask[start] < 0.05 {
            continue;
        }
        let number = sizes.len();
        sizes.push(0);
        open.push(start);
        island[start] = number;
        while let Some(i) = open.pop() {
            sizes[number] += 1;
            let x = i % WIDTH;
            let around = [(x > 0).then(|| i - 1), (x + 1 < WIDTH).then_some(i + 1), i.checked_sub(WIDTH), Some(i + WIDTH).filter(|i| *i < mask.len())];
            for n in around.into_iter().flatten().filter(|n| mask[*n] >= 0.05) {
                if island[n] == 0 {
                    island[n] = number;
                    open.push(n);
                }
            }
        }
    }
    let least = sizes.iter().max().map_or(0, |s| s / 30);
    mask.iter_mut().zip(island).for_each(|(m, i)| {
        if sizes[i] < least {
            *m = 0.0
        }
    });
}

fn luma(p: &[u8]) -> f32 {
    (f32::from(p[0]) * 0.299 + f32::from(p[1]) * 0.587 + f32::from(p[2]) * 0.114) / 255.0
}

fn places(old: usize, new: usize) -> Vec<(usize, usize, f32)> {
    (0..new).map(|i| between(i, old, new)).collect()
}

/// Which old pixels make up a new one, at least one. Of large blocks only some, which is enough.
fn block(i: usize, old: usize, new: usize) -> impl Iterator<Item = usize> + Clone {
    let (from, to) = (i * old / new, ((i + 1) * old / new).max(i * old / new + 1));
    (from..to).step_by(((to - from) / 3).max(1))
}

/// The picture as the model wants it: small, and one color after the other
fn shrink(picture: &[u8], w: usize, h: usize, to: &mut [f32]) {
    let (red, rest) = to.split_at_mut(WIDTH * HEIGHT);
    let (green, blue) = rest.split_at_mut(WIDTH * HEIGHT);
    let columns: Vec<Vec<usize>> = (0..WIDTH).map(|x| block(x, w, WIDTH).map(|x| x * 4).collect()).collect();
    for y in 0..HEIGHT {
        for (x, columns) in columns.iter().enumerate() {
            let (mut sum, mut n) = ([0u32; 3], 0);
            for row in block(y, h, HEIGHT) {
                let row = &picture[row * w * 4..][..w * 4];
                for c in columns {
                    (0..3).for_each(|i| sum[i] += u32::from(row[c + i]));
                    n += 1;
                }
            }
            let by = 1.0 / (n as f32 * 255.0);
            let i = y * WIDTH + x;
            (red[i], green[i], blue[i]) = (sum[0] as f32 * by, sum[1] as f32 * by, sum[2] as f32 * by);
        }
    }
}

fn brightness(picture: &[u8], w: usize, h: usize) -> Vec<f32> {
    let columns: Vec<Vec<usize>> = (0..MID_W).map(|x| block(x, w, MID_W).map(|x| x * 4).collect()).collect();
    let mut to = Vec::with_capacity(MID_W * MID_H);
    for y in 0..MID_H {
        for columns in &columns {
            let (mut sum, mut n) = (0.0, 0.0);
            for row in block(y, h, MID_H) {
                let row = &picture[row * w * 4..][..w * 4];
                for c in columns {
                    sum += luma(&row[*c..][..3]);
                    n += 1.0;
                }
            }
            to.push(sum / n);
        }
    }
    to
}

fn enlarge(from: &[f32], w: usize, h: usize, new_w: usize, new_h: usize) -> Vec<f32> {
    let (rows, columns) = (places(h, new_h), places(w, new_w));
    let mut to = Vec::with_capacity(new_w * new_h);
    for (y0, y1, fy) in rows {
        let (a, b) = (&from[y0 * w..][..w], &from[y1 * w..][..w]);
        to.extend(columns.iter().map(|(x0, x1, fx)| {
            let (a, b) = (a[*x0] + (a[*x1] - a[*x0]) * fx, b[*x0] + (b[*x1] - b[*x0]) * fx);
            a + (b - a) * fy
        }));
    }
    to
}

/// A guided filter (He, Sun and Tang): around every pixel the mask as slope × brightness + offset, so that its edge runs where the
/// picture has one.
fn guide(light: &[f32], mask: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let times = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| a * b).collect::<Vec<_>>();
    let (l, m) = (mean(light), mean(mask));
    let (ll, lm) = (mean(&times(light, light)), mean(&times(light, mask)));
    let slope: Vec<f32> = (0..l.len()).map(|i| (lm[i] - l[i] * m[i]) / (ll[i] - l[i] * l[i] + FLAT)).collect();
    let offset: Vec<f32> = (0..l.len()).map(|i| m[i] - slope[i] * l[i]).collect();
    (mean(&slope), mean(&offset))
}

/// The mean of all pixels up to the radius away. At the sides, of those that are there.
fn mean(from: &[f32]) -> Vec<f32> {
    let mut rows = vec![0f32; from.len()];
    for (to, from) in rows.as_chunks_mut::<MID_W>().0.iter_mut().zip(from.as_chunks::<MID_W>().0) {
        let mut sum: f32 = from[..RADIUS].iter().sum();
        for x in 0..MID_W {
            if x + RADIUS < MID_W {
                sum += from[x + RADIUS];
            }
            if x > RADIUS {
                sum -= from[x - RADIUS - 1];
            }
            to[x] = sum / ((x + RADIUS).min(MID_W - 1) + 1 - x.saturating_sub(RADIUS)) as f32;
        }
    }
    let mut to = vec![0f32; from.len()];
    let mut sum = vec![0f32; MID_W];
    let add = |sum: &mut [f32], y: usize, by: f32| sum.iter_mut().zip(&rows[y * MID_W..][..MID_W]).for_each(|(s, v)| *s += v * by);
    (0..RADIUS).for_each(|y| add(&mut sum, y, 1.0));
    for y in 0..MID_H {
        if y + RADIUS < MID_H {
            add(&mut sum, y + RADIUS, 1.0);
        }
        if y > RADIUS {
            add(&mut sum, y - RADIUS - 1, -1.0);
        }
        let by = 1.0 / ((y + RADIUS).min(MID_H - 1) + 1 - y.saturating_sub(RADIUS)) as f32;
        to[y * MID_W..][..MID_W].iter_mut().zip(&sum).for_each(|(t, s)| *t = s * by);
    }
    to
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn means() {
        let ones = mean(&vec![1.0; MID_W * MID_H]);
        assert!(ones.iter().all(|v| (v - 1.0).abs() < 1e-3));
        let mut one = vec![0.0; MID_W * MID_H];
        one[100 * MID_W + 100] = 169.0;
        let m = mean(&one);
        assert!((m[100 * MID_W + 106] - 1.0).abs() < 1e-3 && m[100 * MID_W + 107].abs() < 1e-3 && (m[94 * MID_W + 94] - 1.0).abs() < 1e-3);
    }

    #[test]
    fn islands() {
        let mut mask = vec![0.0; WIDTH * HEIGHT];
        let mut fill = |x: usize, y: usize, w: usize, h: usize| (y..y + h).for_each(|y| mask[y * WIDTH + x..][..w].fill(0.9));
        fill(100, 40, 80, 104);
        fill(200, 20, 20, 25);
        fill(20, 10, 12, 12);
        without_islands(&mut mask);
        let at = |x: usize, y: usize| mask[y * WIDTH + x] > 0.0;
        assert_eq!([at(150, 100), at(210, 30), at(25, 15), at(0, 143)], [true, true, false, false]);
        let mut empty = vec![0.0; WIDTH * HEIGHT];
        without_islands(&mut empty);
    }

    /// Any size works, and an empty picture has nobody in it.
    #[test]
    fn nobody() {
        for (w, h) in [(640, 480), (160, 120), (1280, 720)] {
            let mut picture = vec![128; w * h * 4];
            Cutout::new().apply(&mut picture, w, h);
            let seen = picture.as_chunks::<4>().0.iter().filter(|p| p[3] > 128).count();
            assert!(seen < w * h / 5, "{seen} of {}", w * h);
            assert!(picture.as_chunks::<4>().0.iter().all(|p| p[..3] == [128; 3]));
        }
    }

    /// With a picture as raw RGBA, 1280 × 720
    #[test]
    fn somebody() {
        let (Some(from), Some(to)) = (std::env::var_os("CUTOUT_FROM"), std::env::var_os("CUTOUT_TO")) else { return };
        let picture = std::fs::read(from).unwrap();
        let mut c = Cutout::new();
        let mut done = picture.clone();
        c.apply(&mut done, 1280, 720);
        let start = std::time::Instant::now();
        for _ in 0..20 {
            done.copy_from_slice(&picture);
            c.apply(&mut done, 1280, 720);
        }
        eprintln!("{:?} each", start.elapsed() / 20);
        std::fs::write(to, done).unwrap();
    }
}
