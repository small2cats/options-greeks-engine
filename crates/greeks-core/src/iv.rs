use crate::models::{DiscreteDividend, OptionRight, PricingModel};
use crate::numerics::brent_with_endpoints;
use crate::pricing::{EPSILON, bjerksund_stensland, bsm, crr, leisen_reimer};
use crate::providers::pv_discrete_dividends;
use serde::{Deserialize, Serialize};

pub const MIN_VOL: f64 = 1e-6;
pub const MAX_VOL: f64 = 10.0;
pub const LEGACY_GRID_LO: f64 = 0.0005;
pub const LEGACY_GRID_STEP: f64 = 0.0875;
pub const LEGACY_GRID_MAX_BIN: i32 = 80;
pub const LEGACY_FLOOR_VOL: f64 = LEGACY_GRID_LO + 4.0 * LEGACY_GRID_STEP; // 0.3505

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum IvResult {
    Solved(f64),
    NearIntrinsic(f64),
    ArbitrageViolation,
    InvalidInput,
    NotConverged,
}

impl IvResult {
    #[inline]
    pub fn value(self) -> Option<f64> {
        match self {
            IvResult::Solved(v) | IvResult::NearIntrinsic(v) => Some(v),
            _ => None,
        }
    }
}

/// Quantizes an implied volatility to the legacy OMS coarse ~8.75% grid (`0.0005 + bin * 0.0875`).
#[inline]
pub fn snap_to_legacy_grid(iv: f64) -> f64 {
    if !iv.is_finite() {
        return f64::NAN;
    }
    if iv <= LEGACY_GRID_LO {
        return LEGACY_GRID_LO;
    }
    let bin = ((iv - LEGACY_GRID_LO) / LEGACY_GRID_STEP)
        .round_ties_even()
        .clamp(0.0, LEGACY_GRID_MAX_BIN as f64);
    LEGACY_GRID_LO + bin * LEGACY_GRID_STEP
}

#[inline]
fn initial_seed(s_eff: f64, k: f64, t: f64, r: f64, q: f64, warm_start: Option<f64>) -> f64 {
    if let Some(w) = warm_start
        && w.is_finite()
        && w > 1e-4
        && w < MAX_VOL - 0.1
    {
        return w;
    }
    // Manaster-Koehler inflection point seed
    let mk = (((s_eff / k).ln() + (r - q) * t).abs() * 2.0 / t).sqrt();
    if mk.is_finite() && (1e-4..=5.0).contains(&mk) {
        mk
    } else {
        0.25
    }
}

/// Solves European BSM implied volatility using Halley's 3rd-order method with cached-endpoint
/// Brent fallback. Eliminates intrinsic-boundary dead zones and tail underflow.
#[allow(clippy::too_many_arguments)]
pub fn solve_european_iv(
    market_price: f64,
    s: f64,
    k: f64,
    t: f64,
    r: f64,
    q: f64,
    right: OptionRight,
    dividends: &[DiscreteDividend],
    warm_start: Option<f64>,
) -> IvResult {
    if !market_price.is_finite()
        || !s.is_finite()
        || !k.is_finite()
        || !t.is_finite()
        || !r.is_finite()
        || !q.is_finite()
        || s <= 0.0
        || k <= 0.0
        || t <= EPSILON
        || market_price < 0.0
    {
        return IvResult::InvalidInput;
    }

    let pv_divs = if dividends.is_empty() {
        0.0
    } else {
        pv_discrete_dividends(dividends, t, r)
    };
    let s_eff = (s - pv_divs).max(EPSILON);
    let disc_q = (-q * t).exp();
    let disc_r = (-r * t).exp();
    let (lower, upper) = match right {
        OptionRight::Call => ((s_eff * disc_q - k * disc_r).max(0.0), s_eff * disc_q),
        OptionRight::Put => ((k * disc_r - s_eff * disc_q).max(0.0), k * disc_r),
    };
    let arb_tol = 1e-8 * s.max(1.0);
    if market_price < lower - arb_tol || market_price > upper + arb_tol {
        return IvResult::ArbitrageViolation;
    }

    let p_min = bsm::theoretical_price(s, k, t, r, q, MIN_VOL, right, dividends);
    if market_price <= p_min {
        return IvResult::NearIntrinsic(MIN_VOL);
    }
    let p_max = bsm::theoretical_price(s, k, t, r, q, MAX_VOL, right, dividends);
    if market_price >= p_max {
        return IvResult::ArbitrageViolation;
    }

    let mut lo = MIN_VOL;
    let mut hi = MAX_VOL;
    let mut f_lo = p_min - market_price;
    let mut f_hi = p_max - market_price;

    let mut sigma = initial_seed(s_eff, k, t, r, q, warm_start).clamp(MIN_VOL * 2.0, MAX_VOL * 0.9);
    let price_tol = 1e-9 * market_price.max(1e-4);

    for _ in 0..16 {
        let (p, vega, volga) = bsm::price_vega_volga(s, k, t, r, q, sigma, right, dividends);
        let diff = p - market_price;
        if diff.abs() <= price_tol {
            return IvResult::Solved(sigma);
        }
        if diff < 0.0 {
            if sigma > lo {
                lo = sigma;
                f_lo = diff;
            }
        } else if sigma < hi {
            hi = sigma;
            f_hi = diff;
        }
        if vega < 1e-12 {
            break;
        }
        // Halley's 3rd-order step: sigma_new = sigma - diff / (vega - 0.5 * diff * volga / vega)
        let denom = vega - 0.5 * diff * (volga / vega);
        let next = if denom > 1e-12 {
            sigma - diff / denom
        } else {
            sigma - diff / vega
        };
        if !next.is_finite() || next <= lo || next >= hi {
            break;
        }
        if (next - sigma).abs() <= 1e-11 {
            return IvResult::Solved(next);
        }
        sigma = next;
    }

    match brent_with_endpoints(
        |trial| bsm::theoretical_price(s, k, t, r, q, trial, right, dividends) - market_price,
        lo,
        hi,
        Some(f_lo),
        Some(f_hi),
        1e-10,
        80,
    ) {
        Some(iv) => IvResult::Solved(iv),
        None => IvResult::NotConverged,
    }
}

/// Solves American implied volatility for `BjerksundStensland2002`, `CoxRossRubinstein`, or `LeisenReimer`.
///
/// For tree models (`CRR`, `LeisenReimer`), automatically seeds from either `warm_start` or
/// `BjerksundStensland2002` closed-form American IV, bracketing `[0.7 * seed, 1.3 * seed]` first to cut
/// tree evaluations by 4x–6x compared to a blind `[1e-6, 10.0]` bracket.
#[allow(clippy::too_many_arguments)]
pub fn solve_american_iv(
    market_price: f64,
    s: f64,
    k: f64,
    t: f64,
    r: f64,
    q: f64,
    right: OptionRight,
    model: PricingModel,
    steps: usize,
    dividends: &[DiscreteDividend],
    warm_start: Option<f64>,
) -> IvResult {
    if model == PricingModel::BlackScholesMerton {
        return solve_european_iv(market_price, s, k, t, r, q, right, dividends, warm_start);
    }
    if !market_price.is_finite()
        || !s.is_finite()
        || !k.is_finite()
        || !t.is_finite()
        || !r.is_finite()
        || !q.is_finite()
        || s <= 0.0
        || k <= 0.0
        || t <= EPSILON
        || market_price < 0.0
    {
        return IvResult::InvalidInput;
    }

    let eta = right.sign();
    let intrinsic = (eta * (s - k)).max(0.0);
    let upper = if right == OptionRight::Call { s } else { k };
    let arb_tol = 1e-8 * s.max(1.0);
    if market_price < intrinsic - arb_tol || market_price > upper + arb_tol {
        return IvResult::ArbitrageViolation;
    }

    let eval_price = |sig: f64| -> f64 {
        match model {
            PricingModel::BjerksundStensland2002 => {
                bjerksund_stensland::american_price_only(s, k, t, r, q, sig, right, dividends)
            }
            PricingModel::CoxRossRubinstein => {
                crr::tree_price_only(s, k, t, r, q, sig, right, true, steps, dividends)
            }
            PricingModel::LeisenReimer => {
                leisen_reimer::tree_price_only(s, k, t, r, q, sig, right, true, steps, dividends)
            }
            PricingModel::BlackScholesMerton => unreachable!(),
        }
    };

    // Fast path: if warm_start or BS2002 seed exists, try a tight bracket before evaluating full MIN_VOL..MAX_VOL
    let seed = if let Some(w) = warm_start
        && w.is_finite()
        && w > 1e-4
        && w < MAX_VOL - 0.1
    {
        Some(w)
    } else if model != PricingModel::BjerksundStensland2002 {
        match solve_american_iv(
            market_price,
            s,
            k,
            t,
            r,
            q,
            right,
            PricingModel::BjerksundStensland2002,
            steps,
            dividends,
            None,
        ) {
            IvResult::Solved(v) | IvResult::NearIntrinsic(v) => Some(v),
            _ => solve_european_iv(market_price, s, k, t, r, q, right, dividends, None).value(),
        }
    } else {
        solve_european_iv(market_price, s, k, t, r, q, right, dividends, None).value()
    };

    if let Some(seed_val) = seed {
        // Check tight bracket [seed * 0.72, seed * 1.28] first
        let lo_tight = (seed_val * 0.72).max(MIN_VOL);
        let hi_tight = (seed_val * 1.28).min(MAX_VOL);
        if hi_tight > lo_tight + 1e-8 {
            let f_lo_t = eval_price(lo_tight) - market_price;
            if f_lo_t.abs() <= 1e-9 * market_price.max(1e-4) {
                return IvResult::Solved(lo_tight);
            }
            let f_hi_t = eval_price(hi_tight) - market_price;
            if f_hi_t.abs() <= 1e-9 * market_price.max(1e-4) {
                return IvResult::Solved(hi_tight);
            }
            if f_lo_t.is_finite() && f_hi_t.is_finite() && f_lo_t * f_hi_t <= 0.0
                && let Some(iv) = brent_with_endpoints(
                    |trial| eval_price(trial) - market_price,
                    lo_tight,
                    hi_tight,
                    Some(f_lo_t),
                    Some(f_hi_t),
                    1e-8,
                    45,
                )
            {
                return IvResult::Solved(iv);
            }
        }
    }

    // Wide fallback bracket (evaluates MIN_VOL and MAX_VOL once and passes to Brent)
    let p_min = eval_price(MIN_VOL);
    if !p_min.is_finite() {
        return IvResult::NotConverged;
    }
    if market_price <= p_min {
        return if market_price >= intrinsic - arb_tol {
            IvResult::NearIntrinsic(MIN_VOL)
        } else {
            IvResult::ArbitrageViolation
        };
    }
    let p_max = eval_price(MAX_VOL);
    if !p_max.is_finite() || market_price > p_max + arb_tol {
        return IvResult::ArbitrageViolation;
    }
    if market_price >= p_max {
        return IvResult::Solved(MAX_VOL);
    }

    match brent_with_endpoints(
        |trial| eval_price(trial) - market_price,
        MIN_VOL,
        MAX_VOL,
        Some(p_min - market_price),
        Some(p_max - market_price),
        1e-8,
        64,
    ) {
        Some(iv) => IvResult::Solved(iv),
        None => IvResult::NotConverged,
    }
}
