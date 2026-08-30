use glam::Vec3;

pub const DAY_SKY: [f32; 3] = [0.55, 0.75, 0.98];
pub const SUNSET_SKY: [f32; 3] = [0.82, 0.52, 0.32];
pub const NIGHT_SKY: [f32; 3] = [0.02, 0.03, 0.08];

pub const DAY_SUN_INTENSITY: f32 = 1.0;
pub const NIGHT_SUN_INTENSITY: f32 = 0.22;
pub const DAY_AMBIENT: f32 = 0.42;
pub const NIGHT_AMBIENT: f32 = 0.16;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Daylight {
    pub sun_dir: Vec3,
    pub sky: [f32; 3],
    pub intensity: f32,
    pub ambient: f32,
    pub is_night: bool,
}

pub fn compute(fraction: f32) -> Daylight {
    let fraction = fraction.rem_euclid(1.0);
    let angle = fraction * std::f32::consts::TAU;
    let elevation = angle.sin();
    let horizontal = angle.cos();
    let sun_dir = Vec3::new(horizontal * 0.82, -elevation, 0.36).normalize_or_zero();

    let is_night = elevation < -0.08;
    let sunset = (1.0 - (elevation.abs() / 0.28).clamp(0.0, 1.0_f32)).clamp(0.0_f32, 1.0_f32);
    let nightness = (-elevation / 0.28).clamp(0.0, 1.0);
    let mut sky = blend(DAY_SKY, SUNSET_SKY, sunset);
    sky = blend(sky, NIGHT_SKY, nightness);

    let intensity = DAY_SUN_INTENSITY.lerp(
        NIGHT_SUN_INTENSITY,
        nightness,
    );
    let ambient = DAY_AMBIENT.lerp(NIGHT_AMBIENT, nightness);

    Daylight {
        sun_dir,
        sky,
        intensity,
        ambient,
        is_night,
    }
}

fn blend(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

trait Lerp {
    fn lerp(self, other: Self, t: f32) -> Self;
}

impl Lerp for f32 {
    fn lerp(self, other: Self, t: f32) -> Self {
        self + (other - self) * t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noon_is_bright_with_sun_up() {
        let day = compute(0.25);
        assert!(day.sun_dir.y < -0.9, "sun high above horizon");
        assert!(!day.is_night);
        assert!((day.intensity - DAY_SUN_INTENSITY).abs() < 1e-4);
        assert_eq!(day.sky, DAY_SKY);
    }

    #[test]
    fn midnight_is_night_with_sun_below() {
        let night = compute(0.75);
        assert!(night.sun_dir.y > 0.9 || night.is_night);
        assert!(night.is_night);
        assert!(night.intensity < 0.4);
        assert!(night.sky[2] < 0.2, "dark blue sky");
    }

    #[test]
    fn fraction_wraps() {
        let a = compute(0.0);
        let b = compute(1.0);
        assert_eq!(a, b);
    }

    #[test]
    fn sun_dir_is_normalized() {
        for i in 0..24 {
            let day = compute(i as f32 / 24.0);
            assert!((day.sun_dir.length() - 1.0).abs() < 1e-4);
        }
    }
}
