//! Time of day: sun direction and the colours every renderer term is built from.
//!
//! Everything here is linear radiance, not sRGB: the shaders light in linear
//! space and tonemap once at the end, so the values below are allowed to exceed
//! 1.0. The sun is a directional light, the sky is a gradient that doubles as
//! the ambient term, and both are tinted by elevation so dawn and dusk look
//! warm without any special case in the shader.

use glam::Vec3;

// These are linear radiances, not display colours, and the tonemap desaturates
// on its way down to display range. So they are authored more saturated than the
// sky is meant to look, and the bright ones deliberately exceed 1.0.
/// Horizon colour at midday. Kept public: the interface and fog reuse it.
pub const DAY_SKY: [f32; 3] = [0.35, 0.62, 1.05];
pub const SUNSET_SKY: [f32; 3] = [1.15, 0.46, 0.20];
pub const NIGHT_SKY: [f32; 3] = [0.015, 0.028, 0.075];

pub const DAY_SUN_INTENSITY: f32 = 1.0;
pub const NIGHT_SUN_INTENSITY: f32 = 0.22;
pub const DAY_AMBIENT: f32 = 0.42;
pub const NIGHT_AMBIENT: f32 = 0.16;

/// Sun tint at its highest point: very slightly warm white.
const SUN_NOON: [f32; 3] = [1.0, 0.97, 0.92];
/// Sun tint near the horizon, where the atmosphere eats the blue end.
const SUN_HORIZON: [f32; 3] = [1.0, 0.52, 0.22];
/// Moonlight: dim and cold, so night reads as night rather than as dusk.
const MOON_COLOR: [f32; 3] = [0.42, 0.52, 0.78];

/// Zenith colour at midday. Deeper than the horizon, which is what makes the
/// sky look like a sky instead of a flat fill.
const ZENITH_DAY: [f32; 3] = [0.10, 0.28, 0.95];
const ZENITH_NIGHT: [f32; 3] = [0.004, 0.008, 0.032];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Daylight {
    /// Direction the sunlight travels, so it points down while the sun is up.
    pub sun_dir: Vec3,
    /// Horizon colour. Also the fog anchor and the colour the interface samples.
    pub sky: [f32; 3],
    /// Sky colour straight up.
    pub zenith: [f32; 3],
    /// Colour of the direct sun (or moon) disc and of its directional light.
    pub sun_color: [f32; 3],
    /// Colour of the sky-light term that reaches surfaces the sun cannot see.
    pub ambient_color: [f32; 3],
    /// Direct light strength, multiplying [`Daylight::sun_color`].
    pub intensity: f32,
    /// Sky light strength, multiplying [`Daylight::ambient_color`].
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
    // The golden hour is wide on purpose. Tied to the sun's true angular height
    // it would last a couple of seconds of a game day and never be seen.
    let sunset = (1.0 - (elevation.abs() / 0.55).clamp(0.0, 1.0_f32)).powf(1.4);
    let nightness = (-elevation / 0.28).clamp(0.0, 1.0);
    let mut sky = blend(DAY_SKY, SUNSET_SKY, sunset);
    sky = blend(sky, NIGHT_SKY, nightness);

    let intensity = DAY_SUN_INTENSITY.lerp(NIGHT_SUN_INTENSITY, nightness);
    let ambient = DAY_AMBIENT.lerp(NIGHT_AMBIENT, nightness);

    // The disc turns orange as it approaches the horizon and hands over to the
    // moon once it is below it. `sunset` already peaks exactly at the horizon.
    let day_sun = blend(SUN_NOON, SUN_HORIZON, sunset);
    let sun_color = blend(day_sun, MOON_COLOR, nightness);
    let zenith = blend(ZENITH_DAY, ZENITH_NIGHT, nightness);
    // Sky light is the sky seen from the ground: mostly zenith, warmed by the
    // horizon band, which is what gives shadows their blue cast at noon.
    let ambient_color = blend(zenith, sky, 0.45);

    Daylight {
        sun_dir,
        sky,
        zenith,
        sun_color,
        ambient_color,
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

    #[test]
    fn the_zenith_stays_darker_than_the_horizon() {
        // A sky that is brighter overhead than at the horizon reads as fog, not
        // as sky, so this ordering has to hold all day long.
        for i in 0..24 {
            let day = compute(i as f32 / 24.0);
            let zenith: f32 = day.zenith.iter().sum();
            let horizon: f32 = day.sky.iter().sum();
            assert!(zenith <= horizon, "zenith brighter than horizon at {i}h");
        }
    }

    #[test]
    fn the_sun_warms_towards_the_horizon_and_cools_at_night() {
        let noon = compute(0.25);
        let dusk = compute(0.5);
        let midnight = compute(0.75);
        let warmth = |c: [f32; 3]| c[0] - c[2];
        assert!(
            warmth(dusk.sun_color) > warmth(noon.sun_color),
            "dusk is warmer than noon"
        );
        assert!(
            midnight.sun_color[2] > midnight.sun_color[0],
            "moonlight is blue"
        );
    }
}
