use crate::models::{DiscreteDividend, FullGreeks, OptionInputs, OptionRight, ResultStatus};
use crate::numerics::{bivariate_norm_cdf, norm_cdf};
use crate::pricing::{EPSILON, bsm, inputs_valid};
use crate::providers::pv_discrete_dividends;

#[inline]
fn bs_phi(s: f64, t: f64, gamma: f64, h: f64, i: f64, r: f64, b: f64, sigma: f64) -> f64 {
    let v2 = sigma * sigma;
    let sig_sqrt_t = sigma * t.sqrt();
    let lambda = (-r + gamma * b + 0.5 * gamma * (gamma - 1.0) * v2) * t;
    let d1 = -((s / h).ln() + (b + (gamma - 0.5) * v2) * t) / sig_sqrt_t;
    let d2 = d1 - 2.0 * (i / s).ln() / sig_sqrt_t;
    let kappa = (2.0 * b) / v2 + (2.0 * gamma - 1.0);
    lambda.exp() * s.powf(gamma) * (norm_cdf(d1) - (i / s).powf(kappa) * norm_cdf(d2))
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn bs_psi(
    s: f64,
    t: f64,
    gamma: f64,
    h: f64,
    i2: f64,
    i1: f64,
    t1: f64,
    r: f64,
    b: f64,
    sigma: f64,
) -> f64 {
    let v2 = sigma * sigma;
    let sig_sqrt_t1 = sigma * t1.sqrt();
    let sig_sqrt_t = sigma * t.sqrt();
    let drift_t1 = (b + (gamma - 0.5) * v2) * t1;
    let drift_t = (b + (gamma - 0.5) * v2) * t;

    let e1 = ((s / i1).ln() + drift_t1) / sig_sqrt_t1;
    let e2 = ((i2 * i2 / (s * i1)).ln() + drift_t1) / sig_sqrt_t1;
    let e3 = ((s / i1).ln() - drift_t1) / sig_sqrt_t1;
    let e4 = ((i2 * i2 / (s * i1)).ln() - drift_t1) / sig_sqrt_t1;

    let f1 = ((s / h).ln() + drift_t) / sig_sqrt_t;
    let f2 = ((i2 * i2 / (s * h)).ln() + drift_t) / sig_sqrt_t;
    let f3 = ((i1 * i1 / (s * h)).ln() + drift_t) / sig_sqrt_t;
    let f4 = (((s * i1 * i1) / (h * i2 * i2)).ln() + drift_t) / sig_sqrt_t;

    let rho = (t1 / t).sqrt();
    let lambda = (-r + gamma * b + 0.5 * gamma * (gamma - 1.0) * v2) * t;
    let kappa = (2.0 * b) / v2 + (2.0 * gamma - 1.0);

    let term = bivariate_norm_cdf(-e1, -f1, rho)
        - (i2 / s).powf(kappa) * bivariate_norm_cdf(-e2, -f2, rho)
        - (i1 / s).powf(kappa) * bivariate_norm_cdf(-e3, -f3, -rho)
        + (i1 / i2).powf(kappa) * bivariate_norm_cdf(-e4, -f4, -rho);

    lambda.exp() * s.powf(gamma) * term
}

fn american_call_2002(s: f64, x: f64, t: f64, r: f64, b: f64, sigma: f64) -> (f64, bool) {
    // When carry b >= r (i.e. q <= 0), early exercise of an American call is never optimal.
    if b >= r {
        let eur = bsm::theoretical_price(s, x, t, r, r - b, sigma, OptionRight::Call, &[]);
        return (eur, false);
    }

    let v2 = sigma * sigma;
    let disc_term = ((b / v2 - 0.5).powi(2) + 2.0 * r / v2).max(0.0).sqrt();
    let beta = (0.5 - b / v2) + disc_term;
    // Guard beta <= 1 (can occur if r <= 0 with b < r)
    if beta <= 1.0 + 1e-12 {
        let eur = bsm::theoretical_price(s, x, t, r, r - b, sigma, OptionRight::Call, &[]);
        return (eur.max(s - x), s - x > eur);
    }

    let b_inf = (beta / (beta - 1.0)) * x;
    let b_0 = x.max((r / (r - b)) * x);

    if (b_inf - b_0).abs() <= 1e-12 * x {
        let eur = bsm::theoretical_price(s, x, t, r, r - b, sigma, OptionRight::Call, &[]);
        return (eur.max(s - x), false);
    }

    let t1 = 0.5 * (5.0_f64.sqrt() - 1.0) * t;
    let tau_rem = t - t1;
    let h1 = -(b * tau_rem + 2.0 * sigma * tau_rem.sqrt()) * ((x * x) / ((b_inf - b_0) * b_0));
    let h2 = -(b * t + 2.0 * sigma * t.sqrt()) * ((x * x) / ((b_inf - b_0) * b_0));

    let i1 = b_0 + (b_inf - b_0) * (1.0 - h1.exp());
    let i2 = b_0 + (b_inf - b_0) * (1.0 - h2.exp());

    if s >= i2 {
        return (s - x, true);
    }

    let alpha1 = (i1 - x) * i1.powf(-beta);
    let alpha2 = (i2 - x) * i2.powf(-beta);

    let val = alpha2 * s.powf(beta) - alpha2 * bs_phi(s, t1, beta, i2, i2, r, b, sigma)
        + bs_phi(s, t1, 1.0, i2, i2, r, b, sigma)
        - bs_phi(s, t1, 1.0, i1, i2, r, b, sigma)
        - x * bs_phi(s, t1, 0.0, i2, i2, r, b, sigma)
        + x * bs_phi(s, t1, 0.0, i1, i2, r, b, sigma)
        + alpha1 * bs_phi(s, t1, beta, i1, i2, r, b, sigma)
        - alpha1 * bs_psi(s, t, beta, i1, i2, i1, t1, r, b, sigma)
        + bs_psi(s, t, 1.0, i1, i2, i1, t1, r, b, sigma)
        - bs_psi(s, t, 1.0, x, i2, i1, t1, r, b, sigma)
        - x * bs_psi(s, t, 0.0, i1, i2, i1, t1, r, b, sigma)
        + x * bs_psi(s, t, 0.0, x, i2, i1, t1, r, b, sigma);

    let eur = bsm::theoretical_price(s, x, t, r, r - b, sigma, OptionRight::Call, &[]);
    let intrinsic = (s - x).max(0.0);
    let clamped = val.max(eur).max(intrinsic);
    let early = intrinsic > 0.0 && (clamped - intrinsic).abs() <= 1e-8 * s.max(1.0);
    (clamped, early)
}

/// Fast Bjerksund-Stensland (2002) closed-form American option price only.
pub fn american_price_only(
    s_raw: f64,
    k: f64,
    t: f64,
    r: f64,
    q: f64,
    sigma: f64,
    right: OptionRight,
    dividends: &[DiscreteDividend],
) -> f64 {
    if !inputs_valid(s_raw, k, t, r, q, sigma) {
        return f64::NAN;
    }
    let eta = right.sign();
    if t <= EPSILON || sigma <= EPSILON {
        return bsm::theoretical_price(s_raw, k, t, r, q, sigma, right, dividends);
    }
    let pv_divs = if dividends.is_empty() {
        0.0
    } else {
        pv_discrete_dividends(dividends, t, r)
    };
    let s = (s_raw - pv_divs).max(EPSILON);
    let b = r - q;
    let (p, _) = match right {
        OptionRight::Call => american_call_2002(s, k, t, r, b, sigma),
        // Bjerksund-Stensland put-call transformation: P(S, K, T, r, b, sig) = C(K, S, T, r-b, -b, sig)
        OptionRight::Put => american_call_2002(k, s, t, r - b, -b, sigma),
    };
    p.max((eta * (s_raw - k)).max(0.0))
}

/// Full Bjerksund-Stensland (2002) American price + finite-difference 11 Greeks.
pub fn price(o: &OptionInputs, dividends: &[DiscreteDividend]) -> FullGreeks {
    let (s_raw, k, t, r, q, sigma) = (
        o.spot,
        o.strike,
        o.time_to_expiry,
        o.risk_free_rate,
        o.dividend_yield,
        o.volatility,
    );
    if !inputs_valid(s_raw, k, t, r, q, sigma) {
        return FullGreeks::invalid(ResultStatus::InvalidInput);
    }
    let eta = o.right.sign();
    if t <= EPSILON || sigma <= EPSILON {
        return bsm::price(o, dividends);
    }

    let pv_divs = if dividends.is_empty() {
        0.0
    } else {
        pv_discrete_dividends(dividends, t, r)
    };
    let s = (s_raw - pv_divs).max(EPSILON);
    let b = r - q;
    let eval = |sx: f64, tx: f64, rx: f64, sigx: f64| -> (f64, bool) {
        let bx = rx - q;
        let (p, early) = match o.right {
            OptionRight::Call => american_call_2002(sx, k, tx, rx, bx, sigx),
            OptionRight::Put => american_call_2002(k, sx, tx, rx - bx, -bx, sigx),
        };
        (p, early)
    };
    let _ = b;

    let (theo, early) = eval(s, t, r, sigma);
    let intrinsic_raw = (eta * (s_raw - k)).max(0.0);
    let theo = theo.max(intrinsic_raw);

    let hs = (s * 1e-3).max(1e-4);
    let hsig = (1e-3_f64).min(0.25 * sigma).max(1e-6);
    let hr = 1e-4;
    let ht = (t * 1e-3).min(1e-4).max(1e-7);

    let p_sp = eval(s + hs, t, r, sigma).0;
    let p_sm = eval((s - hs).max(EPSILON), t, r, sigma).0;
    let p_s2p = eval(s + 2.0 * hs, t, r, sigma).0;
    let p_s2m = eval((s - 2.0 * hs).max(EPSILON), t, r, sigma).0;

    let delta = (p_sp - p_sm) / (2.0 * hs);
    let gamma = (p_sp - 2.0 * theo + p_sm) / (hs * hs);
    let speed = (p_s2p - 2.0 * p_sp + 2.0 * p_sm - p_s2m) / (2.0 * hs * hs * hs);

    let p_vp = eval(s, t, r, sigma + hsig).0;
    let p_vm = eval(s, t, r, sigma - hsig).0;
    let vega = (p_vp - p_vm) / (2.0 * hsig);
    let volga = (p_vp - 2.0 * theo + p_vm) / (hsig * hsig);

    let p_sp_vp = eval(s + hs, t, r, sigma + hsig).0;
    let p_sp_vm = eval(s + hs, t, r, sigma - hsig).0;
    let p_sm_vp = eval((s - hs).max(EPSILON), t, r, sigma + hsig).0;
    let p_sm_vm = eval((s - hs).max(EPSILON), t, r, sigma - hsig).0;
    let vanna = (p_sp_vp - p_sp_vm - p_sm_vp + p_sm_vm) / (4.0 * hs * hsig);
    let g_vp = (p_sp_vp - 2.0 * p_vp + p_sm_vp) / (hs * hs);
    let g_vm = (p_sp_vm - 2.0 * p_vm + p_sm_vm) / (hs * hs);
    let zomma = (g_vp - g_vm) / (2.0 * hsig);

    let (theta, charm, color) = if t > 2.0 * ht {
        let p_tp = eval(s, t + ht, r, sigma).0;
        let p_tm = eval(s, t - ht, r, sigma).0;
        let theta = -(p_tp - p_tm) / (2.0 * ht);
        let d_tp = (eval(s + hs, t + ht, r, sigma).0 - eval((s - hs).max(EPSILON), t + ht, r, sigma).0) / (2.0 * hs);
        let d_tm = (eval(s + hs, t - ht, r, sigma).0 - eval((s - hs).max(EPSILON), t - ht, r, sigma).0) / (2.0 * hs);
        let charm = -(d_tp - d_tm) / (2.0 * ht);
        let g_tp = (eval(s + hs, t + ht, r, sigma).0 - 2.0 * p_tp + eval((s - hs).max(EPSILON), t + ht, r, sigma).0) / (hs * hs);
        let g_tm = (eval(s + hs, t - ht, r, sigma).0 - 2.0 * p_tm + eval((s - hs).max(EPSILON), t - ht, r, sigma).0) / (hs * hs);
        let color = -(g_tp - g_tm) / (2.0 * ht);
        (theta, charm, color)
    } else {
        let p_tp = eval(s, t + ht, r, sigma).0;
        let theta = -(p_tp - theo) / ht;
        (theta, 0.0, 0.0)
    };

    let rho = (eval(s, t, r + hr, sigma).0 - eval(s, t, r - hr, sigma).0) / (2.0 * hr);

    FullGreeks {
        theoretical_price: theo,
        delta,
        gamma,
        vega,
        theta,
        rho,
        vanna,
        volga,
        charm,
        speed,
        zomma,
        color,
        early_exercise_optimal: early,
        status: ResultStatus::Ok,
    }
}
