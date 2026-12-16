//! Deterministic elementary functions for the laws.
//!
//! The platform `exp`, `ln`, `sin`, `cos`, and `tan` come from the system math library, whose
//! last bit differs between platforms. The laws in [`crate::radiance`],
//! [`crate::extinction`], and [`crate::lod`], and the rotation law in
//! [`crate::rotation`] need those functions and are held
//! to the determinism rule of `docs/determinism.md`, so this module writes
//! them out with `+`, `-`, `*`, `/`, `round`, and exact power of two scaling
//! only. Every operation used is correctly rounded in IEEE 754, so the result
//! is bitwise identical on every platform. Accuracy is within a few units in
//! the last place over the ranges the laws use.

/// High part of `ln 2`, with trailing zero bits so `k * LN2_HI` is exact for
/// `|k| < 2^11`.
const LN2_HI: f64 = f64::from_bits(0x3FE6_2E42_FEE0_0000);
/// `ln 2 - LN2_HI`.
const LN2_LO: f64 = f64::from_bits(0x3DEA_39EF_3579_3C76);
/// `1 / ln 2`.
const LOG2_E: f64 = core::f64::consts::LOG2_E;

/// `2^n` for `n` in `-1022..=1023`, built from its bit pattern.
fn pow2(n: i64) -> f64 {
    debug_assert!((-1022..=1023).contains(&n));
    f64::from_bits(((n + 1023) as u64) << 52)
}

/// `p * 2^k` for `k` in `-1075..=1024`, in at most two exact steps.
fn scale(p: f64, k: i64) -> f64 {
    if k > 1023 {
        p * pow2(1023) * pow2(k - 1023)
    } else if k < -1022 {
        p * pow2(-1022) * pow2(k + 1022)
    } else {
        p * pow2(k)
    }
}

/// Taylor series of `e^r - 1` to `terms` terms, in Horner form.
fn taylor_expm1(r: f64, terms: u32) -> f64 {
    let mut acc = 1.0;
    for n in (2..=terms).rev() {
        acc = 1.0 + r / f64::from(n) * acc;
    }
    r * acc
}

/// `e^x`.
///
/// Reduces `x = k ln 2 + r` with `|r| <= ln 2 / 2`, sums the Taylor series of
/// `e^r` to 16 terms, and scales by `2^k`. Returns 0 below -745.2,
/// infinity above 709.8, and NaN for NaN.
pub fn exp(x: f64) -> f64 {
    if x.is_nan() {
        return x;
    }
    if x > 709.8 {
        return f64::INFINITY;
    }
    if x < -745.2 {
        return 0.0;
    }
    let k = (x * LOG2_E).round();
    let r = (x - k * LN2_HI) - k * LN2_LO;
    scale(1.0 + taylor_expm1(r, 16), k as i64)
}

/// `e^x - 1`, accurate near 0 where `exp(x) - 1` would cancel.
pub fn expm1(x: f64) -> f64 {
    if x.abs() < 0.5 {
        taylor_expm1(x, 22)
    } else {
        exp(x) - 1.0
    }
}

/// `ln(x)`, the natural logarithm.
///
/// Splits `x = m * 2^k` from its bit pattern with `m` in `[sqrt(1/2),
/// sqrt(2))` (subnormal `x` are first scaled by `2^54`), then sums
/// `ln(m) = 2 atanh(s)`, `s = (m - 1) / (m + 1)`, to the `s^27` term in
/// Horner form and adds `k ln 2` in two parts. Returns NaN for NaN and
/// for `x < 0`, minus infinity for 0, and infinity for infinity.
pub fn ln(x: f64) -> f64 {
    if x.is_nan() || x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    if x == f64::INFINITY {
        return x;
    }
    let (x, mut k) = if x < f64::MIN_POSITIVE {
        (x * pow2(54), -54i64)
    } else {
        (x, 0i64)
    };
    let bits = x.to_bits();
    k += ((bits >> 52) & 0x7ff) as i64 - 1023;
    let mut m = f64::from_bits((bits & 0x000f_ffff_ffff_ffff) | 0x3ff0_0000_0000_0000);
    if m > core::f64::consts::SQRT_2 {
        m *= 0.5;
        k += 1;
    }
    let s = (m - 1.0) / (m + 1.0);
    let s2 = s * s;
    let mut acc = 0.0;
    for n in (1..=13u32).rev() {
        acc = s2 * (1.0 / f64::from(2 * n + 1) + acc);
    }
    let ln_m = 2.0 * s + 2.0 * s * acc;
    let k = k as f64;
    k * LN2_HI + (k * LN2_LO + ln_m)
}

/// `tan(x)` for `|x| < pi / 2`, from the Taylor series of sine and cosine
/// to the `x^35` and `x^34` terms.
pub fn tan(x: f64) -> f64 {
    let x2 = x * x;
    let mut sin = 1.0;
    let mut cos = 1.0;
    for n in (1..=17u32).rev() {
        let n = f64::from(n);
        sin = 1.0 - x2 / ((2.0 * n) * (2.0 * n + 1.0)) * sin;
        cos = 1.0 - x2 / ((2.0 * n - 1.0) * (2.0 * n)) * cos;
    }
    x * sin / cos
}

/// `sin(x)` for any finite `x`.
///
/// Reduces `x` by a whole number of turns, `x - k 2 pi` with `k` rounded
/// from `x / 2 pi`, then sums the Taylor series to the `x^29` term in Horner
/// form. The reduction subtracts a rounded `2 pi`, so the absolute error
/// grows with `|x|` (about `|x| * 2.4e-16`); the time scale term this serves
/// keeps `|x|` below about 700. Returns NaN for NaN and infinities.
pub fn sin(x: f64) -> f64 {
    if !x.is_finite() {
        return f64::NAN;
    }
    let turn = 2.0 * core::f64::consts::PI;
    let k = (x / turn).round();
    let r = x - k * turn;
    let r2 = r * r;
    let mut acc = 1.0;
    for n in (1..=14u32).rev() {
        let n = f64::from(n);
        acc = 1.0 - r2 / ((2.0 * n) * (2.0 * n + 1.0)) * acc;
    }
    r * acc
}

/// `cos(x)` for any finite `x`.
///
/// Reduces `x` by a whole number of turns as [`sin`] does, then sums the
/// Taylor series to the `x^28` term in Horner form. The absolute error grows
/// with `|x|` in the same way (about `|x| * 2.4e-16`). Returns NaN for NaN
/// and infinities.
pub fn cos(x: f64) -> f64 {
    if !x.is_finite() {
        return f64::NAN;
    }
    let turn = 2.0 * core::f64::consts::PI;
    let k = (x / turn).round();
    let r = x - k * turn;
    let r2 = r * r;
    let mut acc = 1.0;
    for n in (1..=14u32).rev() {
        let n = f64::from(n);
        acc = 1.0 - r2 / ((2.0 * n - 1.0) * (2.0 * n)) * acc;
    }
    acc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, rel: f64) -> bool {
        (a - b).abs() <= rel * b.abs().max(f64::MIN_POSITIVE)
    }

    #[test]
    fn exp_matches_std() {
        let mut x = -740.0;
        while x < 709.0 {
            assert!(close(exp(x), x.exp(), 4e-15), "exp({x})");
            x += 0.371;
        }
        assert_eq!(exp(0.0), 1.0);
        assert_eq!(exp(1000.0), f64::INFINITY);
        assert_eq!(exp(-1000.0), 0.0);
        assert!(exp(f64::NAN).is_nan());
        assert!(close(exp(-1.0), (-1.0f64).exp(), 1e-15));
    }

    #[test]
    fn ln_matches_known_values() {
        assert_eq!(ln(1.0), 0.0);
        assert!(close(ln(2.0), core::f64::consts::LN_2, 2e-16));
        assert!(close(ln(10.0), core::f64::consts::LN_10, 2e-16));
        assert!(close(ln(core::f64::consts::E), 1.0, 2e-16));
        assert!(close(ln(0.5), -core::f64::consts::LN_2, 2e-16));
        assert!(close(ln(1e-310), -310.0 * core::f64::consts::LN_10, 1e-15));
        assert!(close(ln(f64::MAX), 709.782712893384, 1e-15));
        assert!(ln(-1.0).is_nan());
        assert!(ln(f64::NAN).is_nan());
        assert_eq!(ln(0.0), f64::NEG_INFINITY);
        assert_eq!(ln(f64::INFINITY), f64::INFINITY);
    }

    #[test]
    fn ln_matches_std_and_inverts_exp() {
        let mut x = 1e-300;
        while x < 1e300 {
            assert!(
                (ln(x) - x.ln()).abs() <= 4e-16 * x.ln().abs().max(1.0),
                "ln({x})"
            );
            x *= 1.731;
        }
        let mut y = -700.0;
        while y < 700.0 {
            assert!(
                (ln(exp(y)) - y).abs() <= 4e-15 * y.abs().max(1.0),
                "ln(exp({y}))"
            );
            y += 0.917;
        }
        for x in [0.75, 0.999, 1.001, 1.25, 1.41, 1.415] {
            assert!((ln(x) - x.ln()).abs() <= 4e-16, "ln({x})");
        }
    }

    #[test]
    fn expm1_matches_std() {
        for x in [
            -3.0, -0.49, -1e-3, -1e-12, 1e-300, 1e-9, 0.2, 0.499, 0.5, 4.0,
        ] {
            assert!(close(expm1(x), f64::exp_m1(x), 4e-15), "expm1({x})");
        }
        assert_eq!(expm1(0.0), 0.0);
    }

    #[test]
    fn sin_matches_std() {
        let mut x = -700.0;
        while x < 700.0 {
            assert!((sin(x) - x.sin()).abs() < 1e-13, "sin({x})");
            x += 0.0731;
        }
        assert_eq!(sin(0.0), 0.0);
        assert!(sin(f64::NAN).is_nan());
        assert!(sin(f64::INFINITY).is_nan());
    }

    #[test]
    fn cos_matches_std() {
        let mut x = -700.0;
        while x < 700.0 {
            assert!((cos(x) - x.cos()).abs() < 1e-13, "cos({x})");
            x += 0.0731;
        }
        assert_eq!(cos(0.0), 1.0);
        assert!(cos(f64::NAN).is_nan());
        assert!(cos(f64::INFINITY).is_nan());
    }

    #[test]
    fn tan_matches_std() {
        let mut x = -1.5;
        while x < 1.5 {
            assert!(close(tan(x), x.tan(), 1e-14), "tan({x})");
            x += 0.0137;
        }
        assert_eq!(tan(0.0), 0.0);
    }
}
