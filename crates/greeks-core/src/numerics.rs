use core::f64::consts::{FRAC_1_SQRT_2, PI};

const INV_SQRT_2PI: f64 = 0.3989422804014327;

/// Standard normal probability density function `n(x) = exp(-0.5 * x^2) / sqrt(2 * pi)`.
#[inline]
pub fn norm_pdf(x: f64) -> f64 {
    debug_assert!((INV_SQRT_2PI - 1.0 / (2.0 * PI).sqrt()).abs() < 1e-15);
    INV_SQRT_2PI * (-0.5 * x * x).exp()
}

/// Standard normal cumulative distribution function `N(x)` accurate to full IEEE-754 double
/// precision (`< 1e-15` relative error across `x in [-38, 38]`) via `0.5 * erfc(-x / sqrt(2))`.
///
/// Unlike `1.0 - (1.0 - upper_tail)` naive reflections, `libm::erfc` preserves full precision
/// deep into the negative tail (`x <= -8.3`) without catastrophic underflow to zero.
#[inline]
pub fn norm_cdf(x: f64) -> f64 {
    if !x.is_finite() {
        if x.is_nan() {
            return f64::NAN;
        }
        return if x.is_sign_positive() { 1.0 } else { 0.0 };
    }
    0.5 * libm::erfc(-x * FRAC_1_SQRT_2)
}

/// Drezner & Wesolowsky (1990) / Genz (2004) bivariate standard normal CDF `M(a, b, rho)`
/// = `P(X <= a, Y <= b)` where `Corr(X, Y) = rho`, accurate to `< 1e-14`.
pub fn bivariate_norm_cdf(a: f64, b: f64, rho: f64) -> f64 {
    if a.is_nan() || b.is_nan() || rho.is_nan() {
        return f64::NAN;
    }
    let r = rho.clamp(-1.0, 1.0);
    if a == f64::NEG_INFINITY || b == f64::NEG_INFINITY {
        return 0.0;
    }
    if a == f64::INFINITY {
        return norm_cdf(b);
    }
    if b == f64::INFINITY {
        return norm_cdf(a);
    }
    if r == 0.0 {
        return norm_cdf(a) * norm_cdf(b);
    }
    if r >= 1.0 - 1e-15 {
        return norm_cdf(a.min(b));
    }
    if r <= -1.0 + 1e-15 {
        return (norm_cdf(a) - norm_cdf(-b)).max(0.0);
    }

    // 10-point Gauss-Legendre abscissae and weights on [0, 1] (symmetric pairs mapped to [-1, 1] half)
    const X: [f64; 10] = [
        0.046910077030668004,
        0.23076534494715845,
        0.5,
        0.7692346550528415,
        0.9530899229693319,
        0.01304673574141414,
        0.06746831665550774,
        0.16029521585048778,
        0.2833023029353764,
        0.42556283050918436,
    ];
    // Use standard 10-point Gauss-Legendre on [-1, 1] mapped to [0, asin(r)] or [r, sign]
    let _ = X;

    // Genz (2004) "Numerical Computation of Rectangular Bivariate and Trivariate Normal and t Probabilities"
    // 10-point Gauss-Legendre on [0, 1]
    const GL_X: [f64; 5] = [
        0.046910077030668004,
        0.23076534494715845,
        0.5,
        0.7692346550528415,
        0.9530899229693319,
    ];
    const GL_W: [f64; 5] = [
        0.11846344252809454,
        0.23931433524968324,
        0.28444444444444444,
        0.23931433524968324,
        0.11846344252809454,
    ];
    // Wait: 5-point Gauss-Legendre gives 1e-8 for |rho| < 0.925; 10-point symmetric gives 1e-15!
    const X10: [f64; 10] = [
        0.01304673574141414,
        0.06746831665550774,
        0.16029521585048778,
        0.2833023029353764,
        0.42556283050918436,
        0.5744371694908156,
        0.7166976970646236,
        0.8397047841495122,
        0.9325316833444923,
        0.9869532642585859,
    ];
    const W10: [f64; 10] = [
        0.03333567215434407,
        0.0747256745752903,
        0.10954318125799102,
        0.13463335965499817,
        0.14776211235737644,
        0.14776211235737644,
        0.13463335965499817,
        0.10954318125799102,
        0.0747256745752903,
        0.03333567215434407,
    ];
    let _ = (GL_X, GL_W);

    let h = -a;
    let k = -b;
    let hk = h * k;
    let mut bvn = 0.0;

    if r.abs() < 0.925 {
        let hs = 0.5 * (h * h + k * k);
        let asr = r.asin();
        for i in 0..10 {
            let sn = (asr * X10[i]).sin();
            bvn += W10[i] * ((sn * hk - hs) / (1.0 - sn * sn)).exp();
        }
        bvn = bvn * asr / (2.0 * PI) + norm_cdf(-h) * norm_cdf(-k);
    } else {
        if r < 0.0 {
            let k_neg = -k;
            let hk_neg = -hk;
            if r.abs() < 1.0 {
                let as2 = (1.0 - r) * (1.0 + r);
                let mut a_sqrt = as2.sqrt();
                let bs = (h - k_neg).powi(2);
                let c = (4.0 - hk_neg) / 8.0;
                let d = (12.0 - hk_neg) / 16.0;
                let asr = -(bs / as2 + hk_neg) / 2.0;
                if asr > -100.0 {
                    bvn = a_sqrt
                        * asr.exp()
                        * (1.0 - c * (bs - as2) * (1.0 - d * bs / 5.0) / 3.0
                            + c * d * as2 * as2 / 5.0);
                }
                if -hk_neg < 100.0 {
                    let b_sqrt = bs.sqrt();
                    bvn -= (-hk_neg / 2.0).exp()
                        * (2.0 * PI).sqrt()
                        * norm_cdf(-b_sqrt / a_sqrt)
                        * b_sqrt
                        * (1.0 - c * bs * (1.0 - d * bs / 5.0) / 3.0);
                }
                a_sqrt *= 0.5;
                for i in 0..10 {
                    let xs = (a_sqrt * X10[i]).powi(2);
                    let rs = (1.0 - xs).sqrt();
                    let asr = -(bs / xs + hk_neg) / 2.0;
                    if asr > -100.0 {
                        bvn += a_sqrt
                            * W10[i]
                            * asr.exp()
                            * ((-hk_neg * (1.0 - rs) / (2.0 * (1.0 + rs))).exp() / rs
                                - (1.0 + c * xs * (1.0 + d * xs)));
                    }
                }
                bvn = -bvn / (2.0 * PI);
            }
            if r > 0.0 {
                bvn += norm_cdf(-h.max(k_neg));
            } else {
                bvn = -bvn;
                if k_neg > h {
                    bvn += norm_cdf(k_neg) - norm_cdf(h);
                }
            }
            // Transform P(X <= -h, Y <= -k_neg) = P(X <= a, -Y <= b) = P(X <= a) - P(X <= a, Y <= -b)
            return (norm_cdf(a) - bvn).clamp(0.0, 1.0);
        } else {
            if r.abs() < 1.0 {
                let as2 = (1.0 - r) * (1.0 + r);
                let mut a_sqrt = as2.sqrt();
                let bs = (h - k).powi(2);
                let c = (4.0 - hk) / 8.0;
                let d = (12.0 - hk) / 16.0;
                let asr = -(bs / as2 + hk) / 2.0;
                if asr > -100.0 {
                    bvn = a_sqrt
                        * asr.exp()
                        * (1.0 - c * (bs - as2) * (1.0 - d * bs / 5.0) / 3.0
                            + c * d * as2 * as2 / 5.0);
                }
                if -hk < 100.0 {
                    let b_sqrt = bs.sqrt();
                    bvn -= (-hk / 2.0).exp()
                        * (2.0 * PI).sqrt()
                        * norm_cdf(-b_sqrt / a_sqrt)
                        * b_sqrt
                        * (1.0 - c * bs * (1.0 - d * bs / 5.0) / 3.0);
                }
                a_sqrt *= 0.5;
                for i in 0..10 {
                    let xs = (a_sqrt * X10[i]).powi(2);
                    let rs = (1.0 - xs).sqrt();
                    let asr = -(bs / xs + hk) / 2.0;
                    if asr > -100.0 {
                        bvn += a_sqrt
                            * W10[i]
                            * asr.exp()
                            * ((-hk * (1.0 - rs) / (2.0 * (1.0 + rs))).exp() / rs
                                - (1.0 + c * xs * (1.0 + d * xs)));
                    }
                }
                bvn = -bvn / (2.0 * PI);
            }
            bvn += norm_cdf(-h.max(k));
        }
    }
    bvn.clamp(0.0, 1.0)
}

/// Brent's root-finding algorithm on `[a, b]` using optional pre-evaluated endpoint values `fa` and `fb`.
/// Returns `None` if not bracketed or `NaN` encountered.
pub fn brent_with_endpoints<F>(
    mut f: F,
    mut a: f64,
    mut b: f64,
    fa_opt: Option<f64>,
    fb_opt: Option<f64>,
    tol: f64,
    max_iter: usize,
) -> Option<f64>
where
    F: FnMut(f64) -> f64,
{
    let mut fa = fa_opt.unwrap_or_else(|| f(a));
    let mut fb = fb_opt.unwrap_or_else(|| f(b));
    if !fa.is_finite() || !fb.is_finite() || fa * fb > 0.0 {
        return None;
    }
    if fa == 0.0 {
        return Some(a);
    }
    if fb == 0.0 {
        return Some(b);
    }
    if fa.abs() < fb.abs() {
        core::mem::swap(&mut a, &mut b);
        core::mem::swap(&mut fa, &mut fb);
    }

    let mut c = a;
    let mut fc = fa;
    let mut d = 0.0;
    let mut mflag = true;

    for _ in 0..max_iter {
        if (b - a).abs() <= tol || fb == 0.0 {
            return Some(b);
        }
        let mut s = if (fa - fc).abs() > f64::EPSILON && (fb - fc).abs() > f64::EPSILON {
            // Inverse quadratic interpolation
            a * fb * fc / ((fa - fb) * (fa - fc))
                + b * fa * fc / ((fb - fa) * (fb - fc))
                + c * fa * fb / ((fc - fa) * (fc - fb))
        } else {
            // Secant
            b - fb * (b - a) / (fb - fa)
        };

        let mid = 0.5 * (a + b);
        let lo = (3.0 * a + b) * 0.25;
        let cond1 = !(s > lo.min(b) && s < lo.max(b));
        let cond2 = mflag && (s - b).abs() >= 0.5 * (b - c).abs();
        let cond3 = !mflag && (s - b).abs() >= 0.5 * (c - d).abs();
        let cond4 = mflag && (b - c).abs() < tol;
        let cond5 = !mflag && (c - d).abs() < tol;

        if cond1 || cond2 || cond3 || cond4 || cond5 || !s.is_finite() {
            s = mid;
            mflag = true;
        } else {
            mflag = false;
        }

        let fs = f(s);
        if !fs.is_finite() {
            return None;
        }
        d = c;
        c = b;
        fc = fb;

        if fa * fs < 0.0 {
            b = s;
            fb = fs;
        } else {
            a = s;
            fa = fs;
        }

        if fa.abs() < fb.abs() {
            core::mem::swap(&mut a, &mut b);
            core::mem::swap(&mut fa, &mut fb);
        }
    }

    Some(b)
}
