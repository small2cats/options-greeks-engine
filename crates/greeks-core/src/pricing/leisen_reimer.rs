use crate::models::{DiscreteDividend, FullGreeks, OptionInputs, OptionRight, ResultStatus};
use crate::pricing::{EPSILON, inputs_valid, with_tree_scratch};
use crate::providers::pv_discrete_dividends;

/// Peizer-Pratt Method 2 binomial inversion function `h(z)` for odd step count `n`.
#[inline]
fn peizer_pratt_2(z: f64, n: usize) -> f64 {
    let nf = n as f64;
    let denom = nf + (1.0 / 3.0) + 0.1 / (nf + 1.0);
    let inner = z / denom;
    let exponent = -(inner * inner) * (nf + 1.0 / 6.0);
    let term = (0.25 - 0.25 * exponent.exp()).max(0.0).sqrt();
    if z >= 0.0 { 0.5 + term } else { 0.5 - term }
}

#[inline]
fn lr_params(s_risky: f64, k: f64, t: f64, r: f64, q: f64, sigma: f64, steps: usize) -> (usize, f64, f64, f64, f64, f64) {
    let n_base = steps.max(5);
    let n = if n_base % 2 == 0 { n_base + 1 } else { n_base };
    let dt = t / n as f64;
    let sig_sqrt_t = sigma * t.sqrt();
    let d1 = ((s_risky / k).ln() + (r - q + 0.5 * sigma * sigma) * t) / sig_sqrt_t;
    let d2 = d1 - sig_sqrt_t;

    let p = peizer_pratt_2(d2, n).clamp(1e-12, 1.0 - 1e-12);
    let p_prime = peizer_pratt_2(d1, n).clamp(1e-12, 1.0 - 1e-12);
    let growth = ((r - q) * dt).exp();
    let u = growth * (p_prime / p);
    let d = ((growth - p * u) / (1.0 - p)).max(1e-12);
    let disc = (-r * dt).exp();
    (n, dt, u, d, p, disc)
}

#[derive(Debug, Clone, Copy)]
struct LrCore {
    price: f64,
    delta: f64,
    gamma: f64,
    theta: f64,
    speed: f64,
    charm: f64,
    color: f64,
    early_exercise_optimal: bool,
}

fn eval_lr_core(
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
) -> LrCore {
    let pv_total = if dividends.is_empty() {
        0.0
    } else {
        pv_discrete_dividends(dividends, t, r)
    };
    let s_risky = (s_raw - pv_total).max(EPSILON);
    let (n, dt, u, d, p, disc) = lr_params(s_risky, k, t, r, q, sigma, steps);
    let one_minus_p = 1.0 - p;
    let u_over_d = u / d;
    let eta = right.sign();
    let has_divs = !dividends.is_empty();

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
            spot *= u_over_d;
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
                    level_spot *= u_over_d;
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

    // In Leisen-Reimer, u * d != 1 so s21 = s * u * d != s; Taylor-adjust Theta back to s!
    let ud = u * d;
    let s10 = s_raw * d;
    let s11 = s_raw * u;
    let s20 = s_raw * d * d;
    let s21 = s_raw * ud;
    let s22 = s_raw * u * u;

    let delta = (f11 - f10) / (s11 - s10);
    let d2_up = (f22 - f21) / (s22 - s21);
    let d2_dn = (f21 - f20) / (s21 - s20);
    let gamma = (d2_up - d2_dn) / (0.5 * (s22 - s20));
    let ds21 = s21 - s_raw;
    let f21_at_s = f21 - delta * ds21 - 0.5 * gamma * ds21 * ds21;
    let theta = (f21_at_s - f00) / (2.0 * dt);

    let s30 = s20 * d;
    let s31 = s21 * d;
    let s32 = s21 * u;
    let s33 = s22 * u;
    let d3_top = (f33 - f32) / (s33 - s32);
    let d3_mid = (f32 - f31) / (s32 - s31);
    let d3_bot = (f31 - f30) / (s31 - s30);
    let g3_up = (d3_top - d3_mid) / (0.5 * (s33 - s31));
    let g3_dn = (d3_mid - d3_bot) / (0.5 * (s32 - s30));
    let speed = (g3_up - g3_dn) / (0.5 * (s22 - s20));

    let s1_mid = 0.5 * (s11 + s10);
    let s3_mid = 0.5 * (s32 + s31);
    let d3_at_s1 = d3_mid - gamma * (s3_mid - s1_mid);
    let charm = (d3_at_s1 - delta) / (2.0 * dt);

    let s41 = s_raw * ud * d * d;
    let s42 = s_raw * ud * ud;
    let s43 = s_raw * ud * u * u;
    let d4_up = (f43 - f42) / (s43 - s42);
    let d4_dn = (f42 - f41) / (s42 - s41);
    let gamma4 = (d4_up - d4_dn) / (0.5 * (s43 - s41));
    let color = (gamma4 - gamma) / (2.0 * dt);

    let intrinsic_0 = (eta * (s_raw - k)).max(0.0);
    let early_exercise_optimal =
        american && intrinsic_0 > 0.0 && (f00 - intrinsic_0).abs() <= 1e-7 * s_raw.max(1.0);

    LrCore {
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

/// Leisen-Reimer price only (no Greeks).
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
    if sigma <= EPSILON {
        return crate::pricing::crr::tree_price_only(
            s_raw, k, t, r, q, sigma, right, american, steps, dividends,
        );
    }
    let pv_total = if dividends.is_empty() {
        0.0
    } else {
        pv_discrete_dividends(dividends, t, r)
    };
    let s_risky = (s_raw - pv_total).max(EPSILON);
    let (n, dt, u, d, p, disc) = lr_params(s_risky, k, t, r, q, sigma, steps);
    let one_minus_p = 1.0 - p;
    let u_over_d = u / d;
    let has_divs = !dividends.is_empty();

    with_tree_scratch(n + 1, |v| {
        let mut spot = s_risky * d.powi(n as i32);
        for val in v.iter_mut().take(n + 1) {
            *val = (eta * (spot - k)).max(0.0);
            spot *= u_over_d;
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
                    level_spot *= u_over_d;
                } else {
                    v[j] = cont;
                }
            }
        }
        v[0]
    })
}

/// Full price + 11 Greeks via Leisen-Reimer odd-step tree.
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

    let core = eval_lr_core(s_raw, k, t, r, q, sigma, o.right, american, steps, dividends);

    let dsigma = (0.01_f64).min(0.25 * sigma).max(1e-6);
    let up_sig = eval_lr_core(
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
    let dn_sig = eval_lr_core(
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
