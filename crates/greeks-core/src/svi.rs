use serde::{Deserialize, Serialize};

/// Gatheral raw SVI parameters for a single expiration slice:
/// `w(k) = a + b * (rho * (k - m) + sqrt((k - m)^2 + sigma^2))`
/// where `k = ln(K / F)` is log-moneyness and `w(k) = sigma_imp(k)^2 * T` is total implied variance.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SviParams {
    pub a: f64,
    pub b: f64,
    pub rho: f64,
    pub m: f64,
    pub sigma: f64,
    pub rmse_vol: f64,
    pub butterfly_arbitrage_free: bool,
    pub min_durrleman_g: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SviSmilePoint {
    pub strike: f64,
    pub log_moneyness: f64,
    pub market_iv: f64,
    pub fitted_iv: f64,
    pub durrleman_g: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SviFitReport {
    pub params: SviParams,
    pub points: Vec<SviSmilePoint>,
}

impl SviParams {
    #[inline]
    pub fn total_variance(&self, k: f64) -> f64 {
        let dk = k - self.m;
        let rad = (dk * dk + self.sigma * self.sigma).sqrt();
        self.a + self.b * (self.rho * dk + rad)
    }

    #[inline]
    pub fn implied_vol(&self, k: f64, t: f64) -> f64 {
        if t <= 1e-12 {
            return 0.0;
        }
        (self.total_variance(k).max(1e-10) / t).sqrt()
    }

    /// Durrleman's static butterfly arbitrage density function `g(k)`.
    /// No static butterfly arbitrage requires `g(k) >= 0` across all `k`.
    #[inline]
    pub fn durrleman_g(&self, k: f64) -> f64 {
        let dk = k - self.m;
        let s2 = self.sigma * self.sigma;
        let rad = (dk * dk + s2).sqrt();
        let w = (self.a + self.b * (self.rho * dk + rad)).max(1e-12);
        let wp = self.b * (self.rho + dk / rad);
        let wpp = self.b * s2 / (rad * rad * rad);
        let term1 = 1.0 - (k * wp) / (2.0 * w);
        term1 * term1 - 0.25 * wp * wp * (1.0 / w + 0.25) + 0.5 * wpp
    }
}

/// Solves a 3x3 linear system `A * x = rhs` via Gaussian elimination with partial pivoting.
fn solve_3x3(mut a: [[f64; 3]; 3], mut rhs: [f64; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let mut pivot_row = col;
        let mut max_val = a[col][col].abs();
        for (r, row) in a.iter().enumerate().skip(col + 1) {
            if row[col].abs() > max_val {
                max_val = row[col].abs();
                pivot_row = r;
            }
        }
        if max_val < 1e-14 {
            return None;
        }
        a.swap(col, pivot_row);
        rhs.swap(col, pivot_row);
        let inv_diag = 1.0 / a[col][col];
        for r in (col + 1)..3 {
            let factor = a[r][col] * inv_diag;
            for c in col..3 {
                a[r][c] -= factor * a[col][c];
            }
            rhs[r] -= factor * rhs[col];
        }
    }
    let mut x = [0.0; 3];
    for i in (0..3).rev() {
        let mut sum = rhs[i];
        for j in (i + 1)..3 {
            sum -= a[i][j] * x[j];
        }
        x[i] = sum / a[i][i];
    }
    Some(x)
}

/// Zeliade quasi-explicit inner fit: given `(m, sigma)`, analytically solves linear `(alpha, beta, gamma)`
/// and enforces no-arbitrage bounds (`b >= 0`, `|rho| < 0.999`, `a + b*sigma*sqrt(1-rho^2) >= 0`).
fn fit_linear_given_m_sigma(ks: &[f64], ws: &[f64], m: f64, sigma: f64) -> Option<(f64, f64, f64, f64)> {
    let sigma = sigma.clamp(0.015, 2.5);
    let mut xtx = [[0.0_f64; 3]; 3];
    let mut xty = [0.0_f64; 3];
    for (&k, &w) in ks.iter().zip(ws.iter()) {
        let y = (k - m) / sigma;
        let z = (y * y + 1.0).sqrt();
        let row = [1.0, y, z];
        for i in 0..3 {
            xty[i] += row[i] * w;
            for j in 0..3 {
                xtx[i][j] += row[i] * row[j];
            }
        }
    }
    // Tiny Tikhonov ridge for near-collinear short smiles
    xtx[0][0] += 1e-10;
    xtx[1][1] += 1e-10;
    xtx[2][2] += 1e-10;

    let [alpha, beta, gamma] = solve_3x3(xtx, xty)?;
    let b = (gamma / sigma).max(1e-6);
    let rho = if gamma.abs() > 1e-10 {
        (beta / gamma).clamp(-0.995, 0.995)
    } else {
        0.0
    };
    let min_a = -b * sigma * (1.0 - rho * rho).sqrt() + 1e-6;
    let a = alpha.max(min_a);

    let mut sse = 0.0;
    for (&k, &w) in ks.iter().zip(ws.iter()) {
        let dk = k - m;
        let pred = a + b * (rho * dk + (dk * dk + sigma * sigma).sqrt());
        let diff = pred - w;
        sse += diff * diff;
    }
    Some((a, b, rho, sse))
}

/// Calibrates Gatheral raw-SVI parameters to a single expiry slice `(strike, market_iv)`
/// given forward price `forward` and time to expiry `t` (years).
pub fn fit_svi_slice(strikes: &[f64], market_ivs: &[f64], forward: f64, t: f64) -> Option<SviFitReport> {
    if strikes.len() < 3 || strikes.len() != market_ivs.len() || forward <= 0.0 || t <= 1e-12 {
        return None;
    }

    let mut ks = Vec::with_capacity(strikes.len());
    let mut ws = Vec::with_capacity(strikes.len());
    let mut valid_strikes = Vec::with_capacity(strikes.len());
    let mut valid_ivs = Vec::with_capacity(strikes.len());

    for (&k_strike, &iv) in strikes.iter().zip(market_ivs.iter()) {
        if k_strike > 0.0 && iv.is_finite() && iv > 1e-4 && iv < 8.0 {
            ks.push((k_strike / forward).ln());
            ws.push(iv * iv * t);
            valid_strikes.push(k_strike);
            valid_ivs.push(iv);
        }
    }
    if ks.len() < 3 {
        return None;
    }

    let k_min = ks.iter().copied().fold(f64::INFINITY, f64::min);
    let k_max = ks.iter().copied().fold(f64::NEG_INFINITY, f64::max);

    // Coarse 2D grid scan over (m, sigma) followed by Nelder-Mead polish
    let mut best = (0.01_f64, 0.01_f64, 0.0_f64, 0.0_f64, 0.1_f64, f64::INFINITY);
    for mi in 0..=10 {
        let m = k_min - 0.1 + (k_max - k_min + 0.2) * (mi as f64 / 10.0);
        for si in 0..=8 {
            let sig = 0.025 * 1.6_f64.powi(si);
            if let Some((a, b, rho, sse)) = fit_linear_given_m_sigma(&ks, &ws, m, sig)
                && sse < best.5
            {
                best = (a, b, rho, m, sig, sse);
            }
        }
    }

    // 2D Nelder-Mead refinement around best (m, sigma)
    let eval_2d = |m: f64, sig: f64| -> f64 {
        let m_c = m.clamp(k_min - 0.5, k_max + 0.5);
        let s_c = sig.clamp(0.015, 2.5);
        fit_linear_given_m_sigma(&ks, &ws, m_c, s_c)
            .map(|(_, _, _, sse)| sse)
            .unwrap_or(1e30)
    };
    let mut simplex = [
        (best.3, best.4, best.5),
        (best.3 + 0.03, best.4, eval_2d(best.3 + 0.03, best.4)),
        (best.3, best.4 * 1.25, eval_2d(best.3, best.4 * 1.25)),
    ];
    for _ in 0..45 {
        simplex.sort_by(|x, y| x.2.total_cmp(&y.2));
        let (x0, y0, f0) = simplex[0];
        let (x1, y1, f1) = simplex[1];
        let (x2, y2, f2) = simplex[2];
        if (f2 - f0).abs() < 1e-14 {
            break;
        }
        let mx = 0.5 * (x0 + x1);
        let my = 0.5 * (y0 + y1);
        let rx = 2.0 * mx - x2;
        let ry = 2.0 * my - y2;
        let fr = eval_2d(rx, ry);
        if fr < f0 {
            let ex = mx + 2.0 * (rx - mx);
            let ey = my + 2.0 * (ry - my);
            let fe = eval_2d(ex, ey);
            simplex[2] = if fe < fr { (ex, ey, fe) } else { (rx, ry, fr) };
        } else if fr < f1 {
            simplex[2] = (rx, ry, fr);
        } else {
            let cx = mx + 0.5 * (x2 - mx);
            let cy = my + 0.5 * (y2 - my);
            let fc = eval_2d(cx, cy);
            if fc < f2 {
                simplex[2] = (cx, cy, fc);
            } else {
                simplex[1] = (0.5 * (x0 + x1), 0.5 * (y0 + y1), eval_2d(0.5 * (x0 + x1), 0.5 * (y0 + y1)));
                simplex[2] = (0.5 * (x0 + x2), 0.5 * (y0 + y2), eval_2d(0.5 * (x0 + x2), 0.5 * (y0 + y2)));
            }
        }
    }
    simplex.sort_by(|x, y| x.2.total_cmp(&y.2));
    let m_opt = simplex[0].0.clamp(k_min - 0.5, k_max + 0.5);
    let sig_opt = simplex[0].1.clamp(0.015, 2.5);
    let (a, b, rho, _) = fit_linear_given_m_sigma(&ks, &ws, m_opt, sig_opt)?;

    let mut params = SviParams {
        a,
        b,
        rho,
        m: m_opt,
        sigma: sig_opt,
        rmse_vol: 0.0,
        butterfly_arbitrage_free: true,
        min_durrleman_g: f64::INFINITY,
    };

    let mut sq_err = 0.0;
    let mut points = Vec::with_capacity(valid_strikes.len());
    for i in 0..valid_strikes.len() {
        let k = ks[i];
        let fitted_iv = params.implied_vol(k, t);
        let g = params.durrleman_g(k);
        if g < params.min_durrleman_g {
            params.min_durrleman_g = g;
        }
        if g < 0.0 {
            params.butterfly_arbitrage_free = false;
        }
        let err = fitted_iv - valid_ivs[i];
        sq_err += err * err;
        points.push(SviSmilePoint {
            strike: valid_strikes[i],
            log_moneyness: k,
            market_iv: valid_ivs[i],
            fitted_iv,
            durrleman_g: g,
        });
    }
    // Fine dense grid check for butterfly arbitrage between strikes
    for step in 0..=40 {
        let k_scan = (k_min - 0.25) + (k_max - k_min + 0.5) * (step as f64 / 40.0);
        let g_scan = params.durrleman_g(k_scan);
        if g_scan < params.min_durrleman_g {
            params.min_durrleman_g = g_scan;
        }
        if g_scan < -1e-6 {
            params.butterfly_arbitrage_free = false;
        }
    }
    params.rmse_vol = (sq_err / valid_strikes.len() as f64).sqrt();
    Some(SviFitReport { params, points })
}

/// Checks calendar spread arbitrage between two adjacent expirations `T1 < T2` along log-moneyness `k`:
/// Total variance `w(k, T)` must be non-decreasing in `T` (`w2(k) >= w1(k)`).
/// Returns `(is_calendar_arbitrage_free, min_variance_gap)`.
pub fn check_calendar_arbitrage(near: &SviParams, far: &SviParams, k_samples: &[f64]) -> (bool, f64) {
    let mut min_gap = f64::INFINITY;
    for &k in k_samples {
        let gap = far.total_variance(k) - near.total_variance(k);
        if gap < min_gap {
            min_gap = gap;
        }
    }
    (min_gap >= -1e-8, min_gap)
}
