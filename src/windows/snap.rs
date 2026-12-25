//! Картинка гостя и её рассыпание в пыль, как от щелчка Таноса. Чистая математика без WinAPI.

/// Квадрат точек `0xAARRGGBB` с умноженной на прозрачность яркостью — так их ждёт Windows.
pub struct Sprite {
    pub size: usize,
    pixels: Vec<u32>,
}

struct Grain {
    /// Когда крупинка отрывается, сколько живёт (в долях анимации) и куда летит.
    start: f32,
    life: f32,
    direction: (f32, f32),
}

pub struct Snap {
    sprite: Sprite,
    /// Поля вокруг картинки, чтобы пыль не обрезалась.
    margin: usize,
    grain: usize,
    grains: Vec<Grain>,
}

impl Sprite {
    /// Файл гостя: квадрат RGBA по байту на канал, без заголовка.
    pub fn parse(bytes: &[u8], size: usize) -> Option<Self> {
        let source = (bytes.len() / 4).isqrt();
        if source < 2 || source * source * 4 != bytes.len() || size == 0 {
            return None;
        }
        // Яркость умножаем на прозрачность до сглаживания, иначе по краям вылезет чужой цвет.
        let channel = |x: usize, y: usize, c: usize| {
            let i = (y * source + x) * 4;
            let alpha = bytes[i + 3] as f32;
            if c == 3 { alpha } else { bytes[i + c] as f32 * alpha / 255.0 }
        };
        let axis = |i: usize| {
            let p = ((i as f32 + 0.5) * source as f32 / size as f32 - 0.5).clamp(0.0, (source - 1) as f32);
            let low = (p as usize).min(source - 2);
            (low, p - low as f32)
        };
        let mut pixels = Vec::with_capacity(size * size);
        for (y, fy) in (0..size).map(axis) {
            for (x, fx) in (0..size).map(axis) {
                let mix = |c| {
                    let top = channel(x, y, c) * (1.0 - fx) + channel(x + 1, y, c) * fx;
                    let bottom = channel(x, y + 1, c) * (1.0 - fx) + channel(x + 1, y + 1, c) * fx;
                    (top * (1.0 - fy) + bottom * fy).round() as u32
                };
                pixels.push(mix(3) << 24 | mix(0) << 16 | mix(1) << 8 | mix(2));
            }
        }
        Some(Self { size, pixels })
    }
}

impl Snap {
    pub fn new(sprite: Sprite, mut random: impl FnMut() -> u64) -> Self {
        let mut unit = || (random() >> 40) as f32 / (1u64 << 24) as f32;
        let grain = (sprite.size / 180).max(1);
        let cells = sprite.size.div_ceil(grain);
        // Плавный шум делает границу распада рваной, а не прямой линией.
        const SPOTS: usize = 14;
        let spots: Vec<f32> = (0..(SPOTS + 2) * (SPOTS + 2)).map(|_| unit()).collect();
        let noise = |x: f32, y: f32| {
            let (x, y) = (x * SPOTS as f32, y * SPOTS as f32);
            let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
            let (fx, fy) = (smooth(x.fract()), smooth(y.fract()));
            let at = |dx, dy| spots[(y as usize + dy) * (SPOTS + 2) + x as usize + dx];
            (at(0, 0) * (1.0 - fx) + at(1, 0) * fx) * (1.0 - fy) + (at(0, 1) * (1.0 - fx) + at(1, 1) * fx) * fy
        };
        let mut grains = Vec::with_capacity(cells * cells);
        for row in 0..cells {
            for column in 0..cells {
                let (x, y) = (column as f32 / cells as f32, row as f32 / cells as f32);
                // Волна идёт справа налево и чуть сверху вниз; пыль летит вправо и вверх.
                let start = 0.42 * (1.0 - x) + 0.13 * y + 0.1 * unit() + 0.1 * noise(x, y);
                let angle = -0.7 + 1.1 * (unit() + unit() - 1.0);
                let speed = sprite.size as f32 * (0.12 + 0.35 * unit());
                grains.push(Grain {
                    start: start.max(0.001),
                    life: 0.15 + 0.1 * unit(),
                    direction: (angle.cos() * speed, angle.sin() * speed),
                });
            }
        }
        Self { margin: sprite.size / 2, sprite, grain, grains }
    }

    /// Сторона холста вместе с полями.
    pub fn canvas(&self) -> usize {
        self.sprite.size + 2 * self.margin
    }

    pub fn margin(&self) -> usize {
        self.margin
    }

    pub fn size(&self) -> usize {
        self.sprite.size
    }

    /// Рисует кадр: 0 — целая картинка, 1 — не осталось ничего.
    pub fn draw(&self, progress: f32, canvas: &mut [u32]) {
        canvas.fill(0);
        let (size, side) = (self.sprite.size, self.canvas());
        let cells = size.div_ceil(self.grain);
        // Сначала неподвижное, потом пыль поверх.
        for flying in [false, true] {
            for (i, grain) in self.grains.iter().enumerate() {
                let age = (progress - grain.start) / grain.life;
                if (age > 0.0) != flying || age >= 1.0 {
                    continue;
                }
                let (left, top) = (i % cells * self.grain, i / cells * self.grain);
                let age = age.max(0.0);
                let distance = age * age.sqrt();
                let x = (self.margin + left) as f32 + grain.direction.0 * distance;
                let y = (self.margin + top) as f32 + grain.direction.1 * distance;
                let (x, y) = (x as usize, y as usize);
                let left_alpha = ((1.0 - age) * 256.0) as u32;
                for dy in 0..self.grain.min(size - top) {
                    for dx in 0..self.grain.min(size - left) {
                        let pixel = self.sprite.pixels[(top + dy) * size + left + dx];
                        if let Some(target) = canvas.get_mut((y + dy) * side + x + dx) {
                            *target = if flying { over(fade(pixel, left_alpha), *target) } else { pixel };
                        }
                    }
                }
            }
        }
    }
}

/// Умножает все четыре канала на `amount / 256`.
fn fade(pixel: u32, amount: u32) -> u32 {
    let even = (pixel & 0x00FF_00FF) * amount >> 8 & 0x00FF_00FF;
    let odd = (pixel >> 8 & 0x00FF_00FF) * amount & 0xFF00_FF00;
    even | odd
}

fn over(top: u32, bottom: u32) -> u32 {
    top + fade(bottom, 255 - (top >> 24))
}

/// Положение на отрезке `0..=length`, если всё время отскакивать от его концов, как логотип DVD.
pub fn bounce(travelled: f32, length: f32) -> f32 {
    if length <= 0.0 {
        return 0.0;
    }
    let position = travelled.rem_euclid(2.0 * length);
    position.min(2.0 * length - position)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap() -> Snap {
        let bytes: Vec<u8> = [200, 100, 50, 255].repeat(64 * 64);
        let mut state = 1u64;
        Snap::new(Sprite::parse(&bytes, 96).unwrap(), || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        })
    }

    #[test]
    fn starts_whole_and_leaves_nothing() {
        let snap = snap();
        let mut canvas = vec![7; snap.canvas() * snap.canvas()];
        let mut visible = |progress| {
            snap.draw(progress, &mut canvas);
            canvas.iter().filter(|p| **p >> 24 > 0).count()
        };
        assert_eq!(visible(0.0), 96 * 96);
        let half = visible(0.5);
        assert!(half > 500 && half < 96 * 96, "{half}");
        assert_eq!(visible(1.0), 0, "ни одной непрозрачной точки");
    }

    #[test]
    fn colors_stay_premultiplied() {
        let snap = snap();
        let mut canvas = vec![0; snap.canvas() * snap.canvas()];
        for step in 0..=20 {
            snap.draw(step as f32 / 20.0, &mut canvas);
            assert!(canvas.iter().all(|p| [16, 8, 0].iter().all(|s| p >> s & 255 <= p >> 24)));
        }
    }

    #[test]
    fn rejects_broken_files() {
        for length in [0, 4, 15, 4 * 63] {
            assert!(Sprite::parse(&vec![0; length], 10).is_none(), "{length}");
        }
    }

    #[test]
    fn bounces_between_edges() {
        for (travelled, expected) in [(0.0, 0.0), (60.0, 60.0), (100.0, 100.0), (130.0, 70.0), (200.0, 0.0), (210.0, 10.0)] {
            assert_eq!(bounce(travelled, 100.0), expected);
        }
        assert_eq!(bounce(50.0, -5.0), 0.0);
    }
}
