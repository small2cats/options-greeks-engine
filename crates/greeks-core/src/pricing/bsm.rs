use crate::models::{DiscreteDividend, FullGreeks, OptionInputs, OptionRight, ResultStatus};
use crate::numerics::{norm_cdf, norm_pdf};
use crate::pricing::{EPSILON, inputs_valid};
use crate::providers::pv_discrete_dividends;

/// Generalized Black-Scholes-Merton European pricer with continuous dividend yield `q`
/// (and optional escrowed discrete cash dividends).
///
/// Computes theoretical price + full 11 analytical Greeks:
/// 1st-order: `delta`, `gamma`, `vega`, `theta`, `rho`
/// 2nd/3rd-order: `vanna`, `volga`, `charm`, `speed`, `zomma`, `color`
///
/// Edge cases handled explicitly:
/// - Non-finite / non-positive `S`, `K`, negative `T` or `sigma` -> `ResultStatus::InvalidInput` (`NaN`)
/// - At expiry (`T <= 1e-12`):
///   - ATM pin (`|S - K| <= 1e-12 * K`) -> `ResultStatus::AtExpiryPinned`, `delta = 0.5 * eta`
///   - Non-ATM -> `ResultStatus::AtExpiry`, intrinsic value + step delta
/// - Zero volatility before expiry (`T > 1e-12 && sigma <= 1e-12`):
///   - Returns discounted forward intrinsic `max(eta * (S*e^{-qT} - K*e^{-rT}), 0)` + exact deterministic Greeks,
///     marked `ResultStatus::ZeroVolatilityDeterministic`.
#[inline]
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

    let is_call = o.right == OptionRight::Call;
    let eta = o.right.sign();

    // At or past expiry
    if t <= EPSILON {
        let intrinsic = (eta * (s_raw - k)).max(0.0);
        if (s_raw - k).abs() <= EPSILON * k {
            return FullGreeks::zeroed(intrinsic, 0.5 * eta, ResultStatus::AtExpiryPinned);
        }
        let edge_delta = if eta * (s_raw - k) > 0.0 { eta } else { 0.0 };
        return FullGreeks::zeroed(intrinsic, edge_delta, ResultStatus::AtExpiry);
    }

    // Escrowed spot adjustment when discrete cash dividends are present
    let pv_divs = if dividends.is_empty() {
        0.0
    } else {
        pv_discrete_dividends(dividends, t, r)
    };
    let s = (s_raw - pv_divs).max(EPSILON);

    let disc_q = (-q * t).exp();
    let disc_r = (-r * t).exp();

    // Zero-volatility deterministic forward limit before expiry
    if sigma <= EPSILON {
        let fwd_signed = eta * (s * disc_q - k * disc_r);
        if fwd_signed > 0.0 {
            let mut g = FullGreeks::zeroed(
                fwd_signed,
                eta * disc_q,
                ResultStatus::ZeroVolatilityDeterministic,
            );
            g.theta = q * eta * s * disc_q - r * eta * k * disc_r;
            g.rho = eta * k * t * disc_r;
            g.charm = -q * eta * disc_q;
            return g;
        }
        return FullGreeks::zeroed(0.0, 0.0, ResultStatus::ZeroVolatilityDeterministic);
    }

    let sqrt_t = t.sqrt();
    let sig_sqrt_t = sigma * sqrt_t;
    let b = r - q;
    let d1 = ((s / k).ln() + (b + 0.5 * sigma * sigma) * t) / sig_sqrt_t;
    let d2 = d1 - sig_sqrt_t;
    let pdf_d1 = norm_pdf(d1);

    let gamma = disc_q * pdf_d1 / (s * sig_sqrt_t);
    let vega = s * disc_q * pdf_d1 * sqrt_t;
    let common_theta = -(s * disc_q * pdf_d1 * sigma) / (2.0 * sqrt_t);
    let common_charm = disc_q * pdf_d1 * (2.0 * b * t - d2 * sig_sqrt_t) / (2.0 * t * sig_sqrt_t);

    let (theo, delta, theta, rho, charm) = if is_call {
        let n1 = norm_cdf(d1);
        let n2 = norm_cdf(d2);
        (
            s * disc_q * n1 - k * disc_r * n2,
            disc_q * n1,
            common_theta - r * k * disc_r * n2 + q * s * disc_q * n1,
            k * t * disc_r * n2,
            q * disc_q * n1 - common_charm,
        )
    } else {
        let nm1 = norm_cdf(-d1);
        let nm2 = norm_cdf(-d2);
        (
            k * disc_r * nm2 - s * disc_q * nm1,
            -disc_q * nm1,
            common_theta + r * k * disc_r * nm2 - q * s * disc_q * nm1,
            -k * t * disc_r * nm2,
            -q * disc_q * nm1 - common_charm,
        )
    };

    let vanna = -disc_q * pdf_d1 * d2 / sigma;
    let volga = vega * d1 * d2 / sigma;
    let speed = -(gamma / s) * (d1 / sig_sqrt_t + 1.0);
    let zomma = gamma * (d1 * d2 - 1.0) / sigma;
    let color = (gamma / (2.0 * t))
        * (2.0 * q * t + 1.0 + d1 * (2.0 * b * t - d2 * sig_sqrt_t) / sig_sqrt_t);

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
        early_exercise_optimal: false,
        status: ResultStatus::Ok,
    }
}

/// Hot-path price-only evaluation (no Greeks) used by IV solvers and scenario grids.
#[inline]
pub fn theoretical_price(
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
    if t <= EPSILON {
        return (eta * (s_raw - k)).max(0.0);
    }
    let pv_divs = if dividends.is_empty() {
        0.0
    } else {
        pv_discrete_dividends(dividends, t, r)
    };
    let s = (s_raw - pv_divs).max(EPSILON);
    let disc_q = (-q * t).exp();
    let disc_r = (-r * t).exp();
    if sigma <= EPSILON {
        return (eta * (s * disc_q - k * disc_r)).max(0.0);
    }
    let sig_sqrt_t = sigma * t.sqrt();
    let d1 = ((s / k).ln() + (r - q + 0.5 * sigma * sigma) * t) / sig_sqrt_t;
    let d2 = d1 - sig_sqrt_t;
    if right == OptionRight::Call {
        s * disc_q * norm_cdf(d1) - k * disc_r * norm_cdf(d2)
    } else {
        k * disc_r * norm_cdf(-d2) - s * disc_q * norm_cdf(-d1)
    }
}

/// Hot-path BSM price + Vega + Volga (`dP/dSigma`, `d2P/dSigma2`) for Halley 3rd-order IV solver.
#[inline]
pub fn price_vega_volga(
    s_raw: f64,
    k: f64,
    t: f64,
    r: f64,
    q: f64,
    sigma: f64,
    right: OptionRight,
    dividends: &[DiscreteDividend],
) -> (f64, f64, f64) {
    if !inputs_valid(s_raw, k, t, r, q, sigma) || t <= EPSILON || sigma <= EPSILON {
        return (
            theoretical_price(s_raw, k, t, r, q, sigma, right, dividends),
            0.0,
            0.0,
        );
    }
    let pv_divs = if dividends.is_empty() {
        0.0
    } else {
        pv_discrete_dividends(dividends, t, r)
    };
    let s = (s_raw - pv_divs).max(EPSILON);
    let sqrt_t = t.sqrt();
    let sig_sqrt_t = sigma * sqrt_t;
    let d1 = ((s / k).ln() + (r - q + 0.5 * sigma * sigma) * t) / sig_sqrt_t;
    let d2 = d1 - sig_sqrt_t;
    let disc_q = (-q * t).exp();
    let disc_r = (-r * t).exp();
    let pdf_d1 = norm_pdf(d1);
    let vega = s * disc_q * pdf_d1 * sqrt_t;
    let volga = vega * d1 * d2 / sigma;
    let p = if right == OptionRight::Call {
        s * disc_q * norm_cdf(d1) - k * disc_r * norm_cdf(d2)
    } else {
        k * disc_r * norm_cdf(-d2) - s * disc_q * norm_cdf(-d1)
    };
    (p, vega, volga)
}
