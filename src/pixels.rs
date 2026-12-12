// YIQ distance and local contrast test follow pixelmatch 5 (ISC, Mapbox).
use image::{Rgba, RgbaImage};

fn sample(image: &RgbaImage, x: u32, y: u32) -> Rgba<u8> {
    image
        .get_pixel_checked(x, y)
        .copied()
        .unwrap_or(Rgba([0; 4]))
}

fn rgb(pixel: Rgba<u8>) -> [f64; 3] {
    let [r, g, b, a] = pixel.0;
    let blend = |c: u8| 255.0 + (c as f64 - 255.0) * (a as f64 / 255.0);
    [blend(r), blend(g), blend(b)]
}

fn luminance([r, g, b]: [f64; 3]) -> f64 {
    0.29889531 * r + 0.58662247 * g + 0.11448223 * b
}

fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    let [r, g, blue] = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let y = luminance(a) - luminance(b);
    let i = 0.59597799 * r - 0.27417610 * g - 0.32180189 * blue;
    let q = 0.21147017 * r - 0.52261711 * g + 0.31114694 * blue;
    0.5053 * y * y + 0.299 * i * i + 0.1957 * q * q
}

#[derive(Clone, Copy)]
struct Point {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

impl Point {
    fn pixel(self, img: &RgbaImage) -> Rgba<u8> {
        sample(img, self.x, self.y)
    }
    fn edge(self) -> bool {
        self.x == 0 || self.y == 0 || self.x + 1 == self.width || self.y + 1 == self.height
    }
    fn neighbors(self) -> impl Iterator<Item = Self> {
        (self.x.saturating_sub(1)..=(self.x + 1).min(self.width - 1)).flat_map(move |x| {
            (self.y.saturating_sub(1)..=(self.y + 1).min(self.height - 1))
                .filter(move |&y| x != self.x || y != self.y)
                .map(move |y| Self { x, y, ..self })
        })
    }
    fn solid(self, img: &RgbaImage) -> bool {
        let needed = if self.edge() { 2 } else { 3 };
        let center = self.pixel(img);
        self.neighbors()
            .filter(|p| p.pixel(img) == center)
            .take(needed)
            .count()
            == needed
    }

    // An intermediate shade on the edge of a solid area in both images.
    fn antialiased(self, img: &RgbaImage, other: &RgbaImage) -> bool {
        let mut equal = usize::from(self.edge());
        let light = luminance(rgb(self.pixel(img)));
        let mut low = (0.0, self);
        let mut high = (0.0, self);
        for p in self.neighbors() {
            let delta = light - luminance(rgb(p.pixel(img)));
            if delta == 0.0 {
                equal += 1;
                if equal > 2 {
                    return false;
                }
            } else if delta < low.0 {
                low = (delta, p)
            } else if delta > high.0 {
                high = (delta, p)
            }
        }
        low.0 < 0.0
            && high.0 > 0.0
            && [low.1, high.1]
                .iter()
                .any(|p| p.solid(img) && p.solid(other))
    }
}

pub fn compare(
    actual: &RgbaImage,
    expected: &RgbaImage,
    threshold: f64,
    ignore_aa: bool,
) -> anyhow::Result<(u64, RgbaImage)> {
    let width = actual.width().max(expected.width());
    let height = actual.height().max(expected.height());
    // Very narrow and very wide inputs can yield an enormous combined canvas.
    anyhow::ensure!(
        u64::from(width) * u64::from(height) <= 128 * 1024 * 1024,
        "Diff canvas too large ({width}x{height})"
    );
    let limit = 35215.0 * threshold * threshold;
    let mut changed = 0;
    let output = RgbaImage::from_fn(width, height, |x, y| {
        let p = Point {
            x,
            y,
            width,
            height,
        };
        let a = p.pixel(actual);
        let b = p.pixel(expected);
        if a != b && distance(rgb(a), rgb(b)) > limit {
            if ignore_aa && (p.antialiased(actual, expected) || p.antialiased(expected, actual)) {
                return Rgba([255, 255, 0, 255]);
            }
            changed += 1;
            return Rgba([255, 0, 0, 255]);
        }
        let gray = (255.0 + 0.1 * (luminance(rgb(a)) - 255.0)) as u8;
        Rgba([gray, gray, gray, 255])
    });
    Ok((changed, output))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alpha_and_padding() {
        let a = RgbaImage::from_pixel(1, 2, Rgba([0, 0, 0, 0]));
        let mut b = RgbaImage::from_pixel(2, 1, Rgba([255; 4]));
        assert_eq!(compare(&a, &b, 0.0, false).unwrap().0, 0);
        b.put_pixel(1, 0, Rgba([0, 0, 0, 255]));
        let (count, diff) = compare(&a, &b, 0.0, false).unwrap();
        assert_eq!(count, 1);
        assert_eq!(diff.dimensions(), (2, 2));
        assert_eq!(diff.get_pixel(1, 0).0, [255, 0, 0, 255]);
    }
    #[test]
    fn antialias_on_straight_edge() {
        let mut a = RgbaImage::from_fn(5, 5, |x, _| {
            if x < 2 {
                Rgba([0, 0, 0, 255])
            } else {
                Rgba([255; 4])
            }
        });
        let b = a.clone();
        a.put_pixel(2, 2, Rgba([150, 150, 150, 255]));
        assert_eq!(compare(&a, &b, 0.0, false).unwrap().0, 1);
        assert_eq!(compare(&a, &b, 0.0, true).unwrap().0, 0);
        assert_eq!(compare(&a, &b, 0.5, false).unwrap().0, 0);
    }
}
