//! The crossfade curve.

use std::f64::consts::FRAC_PI_2;
use std::time::Duration;

/// How loud the ending and the starting song are at this point of a fade, 0.0 to 1.0. Their
/// combined power stays the same, so the music doesn't get quieter halfway.
pub(crate) fn gains(elapsed: Duration, length: Duration) -> (f64, f64) {
    let progress = if length.is_zero() {
        1.0
    } else {
        (elapsed.as_secs_f64() / length.as_secs_f64()).min(1.0)
    };
    let (fade_in, fade_out) = (progress * FRAC_PI_2).sin_cos();
    (fade_out.max(0.0), fade_in)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fades_across_at_steady_power() {
        let length = Duration::from_secs(5);
        assert_eq!(gains(Duration::ZERO, length), (1.0, 0.0));
        let (out, r#in) = gains(length, length);
        assert!(out < 1e-9 && r#in == 1.0);
        for tenth in 0..=10 {
            let (out, r#in) = gains(length * tenth / 10, length);
            assert!((out * out + r#in * r#in - 1.0).abs() < 1e-9);
        }
        assert_eq!(gains(Duration::ZERO, Duration::ZERO).1, 1.0);
    }
}
