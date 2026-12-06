use crate::models::{DiscreteDividend, FullGreeks, OptionInputs, OptionRight, ResultStatus};
use crate::pricing::{EPSILON, inputs_valid, with_tree_scratch};
use crate::providers::pv_discrete_dividends;

#[derive(Debug, Clone, Copy)]
struct TreeCore {
    price: f64,
    delta: f64,
    gamma: f64,
    theta: f64,
    speed: f64,
    charm: f64,
    color: f64,
    early_exercise_optimal: bool,
}

/// Ensures tree step count `n` guarantees `|r - q| * sqrt(dt) < sigma` so risk-neutral
/// probability `p` remains strictly inside `(0, 1)`.
#[inline]
pub(crate) fn drift_safe_steps(requested: usize, t: f64, r: f64, q: f64, sigma: f64) -> usize {
    let mut n = requested.max(5);
    let b = (r - q).abs();
    if b > 0.0 && sigma > EPSILON && t > EPSILON {
        let min_for_drift = ((b * b * t) / (sigma * sigma)).ceil() as usize + 2;
        if min_for_drift > n {
            // Cap adaptive boost at 2048 to preserve bounded runtime on extreme parameters
            n = min_for_drift.min(2048);
        }
    }
    n
}

fn eval_tree_core(
    s_raw: f64,
    k: f64,
    t: f64,
    r: f64,
    q: f64,
    sigma: f64,
    right: OptionRight,
    american: bool,
    steps: usize,
    dividends: &[DiscreteDividend],
) -> TreeCore {
    let n = drift_safe_steps(steps, t, r, q, sigma);
    let dt = t / n as f64;
    let u = (sigma * dt.sqrt()).exp();
    let d = 1.0 / u;
    let u2 = u * u;
    let growth = ((r - q) * dt).exp();
    let p_raw = (growth - d) / (u - d);
    let p = p_raw.clamp(1e-12, 1.0 - 1e-12);
    let one_minus_p = 1.0 - p;
    let disc = (-r * dt).exp();
    let eta = right.sign();

    let pv_total = if dividends.is_empty() {
        0.0
    } else {
        pv_discrete_dividends(dividends, t, r)
    };
    let s_risky = (s_raw - pv_total).max(EPSILON);

    // Precompute PV of remaining discrete dividends at each step 0..=n if dividends exist
    let mut rem_pv_stack = [0.0_f64; 5];
    let has_divs = !dividends.is_empty();
    let rem_pv_at_step = |step_i: usize| -> f64 {
        if !has_divs {
            return 0.0;
        }
        let ti = step_i as f64 * dt;
        let mut pv = 0.0;
        for div in dividends {
            if div.time_years > ti + 1e-12 && div.time_years <= t + 1e-12 && div.amount > 0.0 {
                pv += div.amount * (-r * (div.time_years - ti)).exp();
            }
        }
        pv
    };
    let _ = &mut rem_pv_stack;

    let mut f00 = 0.0;
    let mut f10 = 0.0;
    let mut f11 = 0.0;
    let mut f20 = 0.0;
    let mut f21 = 0.0;
    let mut f22 = 0.0;
    let mut f30 = 0.0;
    let mut f31 = 0.0;
    let mut f32 = 0.0;
    let mut f33 = 0.0;
    let mut f41 = 0.0;
    let mut f42 = 0.0;
    let mut f43 = 0.0;

    with_tree_scratch(n + 1, |v| {
        let mut spot = s_risky * d.powi(n as i32);
        for val in v.iter_mut().take(n + 1) {
            *val = (eta * (spot - k)).max(0.0);
            spot *= u2;
        }

        for i in (0..n).rev() {
            let rem_pv = if american && has_divs {
                rem_pv_at_step(i)
            } else {
                0.0
            };
            let mut level_spot = if american {
                s_risky * d.powi(i as i32)
            } else {
                0.0
            };
            for j in 0..=i {
                let cont = disc * (p * v[j + 1] + one_minus_p * v[j]);
                if american {
                    let full_spot = level_spot + rem_pv;
                    let intr = (eta * (full_spot - k)).max(0.0);
                    v[j] = cont.max(intr);
                    level_spot *= u2;
                } else {
                    v[j] = cont;
                }
            }
            match i {
                4 => {
                    f41 = v[1];
                    f42 = v[2];
                    f43 = v[3];
                }
                3 => {
                    f30 = v[0];
                    f31 = v[1];
                    f32 = v[2];
                    f33 = v[3];
                }
                2 => {
                    f20 = v[0];
                    f21 = v[1];
                    f22 = v[2];
                }
                1 => {
                    f10 = v[0];
                    f11 = v[1];
                }
                0 => {
                    f00 = v[0];
                }
                _ => {}
            }
        }
    });

    let su = s_raw * u;
    let sd = s_raw * d;
    let su2 = s_raw * u2;
    let sd2 = s_raw * d * d;

    let delta = (f11 - f10) / (su - sd);
    let delta_up2 = (f22 - f21) / (su2 - s_raw);
    let delta_dn2 = (f21 - f20) / (s_raw - sd2);
    let gamma = (delta_up2 - delta_dn2) / (0.5 * (su2 - sd2));
    let theta = (f21 - f00) / (2.0 * dt);

    // Step-3 and Step-4 lattice derivatives for Speed, Charm, Color (zero extra tree passes)
    let su3 = s_raw * u2 * u;
    let sd3 = s_raw * d * d * d;
    let d3_top = (f33 - f32) / (su3 - su);
    let d3_mid = (f32 - f31) / (su - sd);
    let d3_bot = (f31 - f30) / (sd - sd3);
    let g3_up = (d3_top - d3_mid) / (0.5 * (su3 - sd));
    let g3_dn = (d3_mid - d3_bot) / (0.5 * (su - sd3));
    let speed = (g3_up - g3_dn) / (0.5 * (su2 - sd2));

    let charm = (d3_mid - delta) / (2.0 * dt);

    let d4_up = (f43 - f42) / (su2 - s_raw);
    let d4_dn = (f42 - f41) / (s_raw - sd2);
    let gamma4 = (d4_up - d4_dn) / (0.5 * (su2 - sd2));
    let color = (gamma4 - gamma) / (2.0 * dt);

    let intrinsic_0 = (eta * (s_raw - k)).max(0.0);
    let early_exercise_optimal =
        american && intrinsic_0 > 0.0 && (f00 - intrinsic_0).abs() <= 1e-7 * s_raw.max(1.0);

    TreeCore {
        price: f00,
        delta,
        gamma,
        theta,
        speed,
        charm,
        color,
        early_exercise_optimal,
    }
}

/// Tree price only (no Greeks) — used by American IV solver and convergence profiles.
pub fn tree_price_only(
    s_raw: f64,
    k: f64,
    t: f64,
    r: f64,
    q: f64,
    sigma: f64,
    right: OptionRight,
    american: bool,
    steps: usize,
    dividends: &[DiscreteDividend],
) -> f64 {
    if !inputs_valid(s_raw, k, t, r, q, sigma) {
        return f64::NAN;
    }
    let eta = right.sign();
    if t <= EPSILON {
        return (eta * (s_raw - k)).max(0.0);
    }
    let pv_total = if dividends.is_empty() {
        0.0
    } else {
        pv_discrete_dividends(dividends, t, r)
    };
    let s_risky = (s_raw - pv_total).max(EPSILON);
    if sigma <= EPSILON {
        if !american {
            return (eta * (s_risky * (-q * t).exp() - k * (-r * t).exp())).max(0.0);
        }
        // Deterministic American forward vs immediate exercise across dividend steps
        let intr_now = (eta * (s_raw - k)).max(0.0);
        let disc_val = (eta * (s_risky * (-q * t).exp() - k * (-r * t).exp())).max(0.0);
        return intr_now.max(disc_val);
    }

    let n = drift_safe_steps(steps, t, r, q, sigma);
    let dt = t / n as f64;
    let u = (sigma * dt.sqrt()).exp();
    let d = 1.0 / u;
    let u2 = u * u;
    let p = (((r - q) * dt).exp() - d) / (u - d);
    let p = p.clamp(1e-12, 1.0 - 1e-12);
    let one_minus_p = 1.0 - p;
    let disc = (-r * dt).exp();
    let has_divs = !dividends.is_empty();

    with_tree_scratch(n + 1, |v| {
        let mut spot = s_risky * d.powi(n as i32);
        for val in v.iter_mut().take(n + 1) {
            *val = (eta * (spot - k)).max(0.0);
            spot *= u2;
        }
        for i in (0..n).rev() {
            let rem_pv = if american && has_divs {
                let ti = i as f64 * dt;
                let mut pv = 0.0;
                for div in dividends {
                    if div.time_years > ti + 1e-12
                        && div.time_years <= t + 1e-12
                        && div.amount > 0.0
                    {
                        pv += div.amount * (-r * (div.time_years - ti)).exp();
                    }
                }
                pv
            } else {
                0.0
            };
            let mut level_spot = if american {
                s_risky * d.powi(i as i32)
            } else {
                0.0
            };
            for j in 0..=i {
                let cont = disc * (p * v[j + 1] + one_minus_p * v[j]);
                if american {
                    let intr = (eta * (level_spot + rem_pv - k)).max(0.0);
                    v[j] = cont.max(intr);
                    level_spot *= u2;
                } else {
                    v[j] = cont;
                }
            }
        }
        v[0]
    })
}

/// Full price + 11 Greeks via Cox-Ross-Rubinstein binomial tree.
pub fn price(
    o: &OptionInputs,
    steps: usize,
    american: bool,
    dividends: &[DiscreteDividend],
) -> FullGreeks {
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
    if t <= EPSILON {
        let intrinsic = (eta * (s_raw - k)).max(0.0);
        if (s_raw - k).abs() <= EPSILON * k {
            return FullGreeks::zeroed(intrinsic, 0.5 * eta, ResultStatus::AtExpiryPinned);
        }
        let edge_delta = if eta * (s_raw - k) > 0.0 { eta } else { 0.0 };
        return FullGreeks::zeroed(intrinsic, edge_delta, ResultStatus::AtExpiry);
    }
    if sigma <= EPSILON {
        return crate::pricing::bsm::price(o, dividends);
    }

    let core = eval_tree_core(s_raw, k, t, r, q, sigma, o.right, american, steps, dividends);

    // Adaptive volatility bump guarantees sigma - dsigma > 0 even for ultra-low-vol contracts
    let dsigma = (0.01_f64).min(0.25 * sigma).max(1e-6);
    let up_sig = eval_tree_core(
        s_raw,
        k,
        t,
        r,
        q,
        sigma + dsigma,
        o.right,
        american,
        steps,
        dividends,
    );
    let dn_sig = eval_tree_core(
        s_raw,
        k,
        t,
        r,
        q,
        sigma - dsigma,
        o.right,
        american,
        steps,
        dividends,
    );

    let vega = (up_sig.price - dn_sig.price) / (2.0 * dsigma);
    let volga = (up_sig.price - 2.0 * core.price + dn_sig.price) / (dsigma * dsigma);
    let vanna = (up_sig.delta - dn_sig.delta) / (2.0 * dsigma);
    let zomma = (up_sig.gamma - dn_sig.gamma) / (2.0 * dsigma);

    let dr = 1e-4;
    let p_r_up = tree_price_only(
        s_raw,
        k,
        t,
        r + dr,
        q,
        sigma,
        o.right,
        american,
        steps,
        dividends,
    );
    let p_r_dn = tree_price_only(
        s_raw,
        k,
        t,
        r - dr,
        q,
        sigma,
        o.right,
        american,
        steps,
        dividends,
    );
    let rho = (p_r_up - p_r_dn) / (2.0 * dr);

    FullGreeks {
        theoretical_price: core.price,
        delta: core.delta,
        gamma: core.gamma,
        vega,
        theta: core.theta,
        rho,
        vanna,
        volga,
        charm: core.charm,
        speed: core.speed,
        zomma,
        color: core.color,
        early_exercise_optimal: core.early_exercise_optimal,
        status: ResultStatus::Ok,
    }
}
