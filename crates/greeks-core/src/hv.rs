use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const TRADING_DAYS_PER_YEAR: f64 = 252.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OhlcBar {
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
}

#[derive(Debug, Error, PartialEq)]
pub enum HvError {
    #[error("insufficient observations for volatility estimator")]
    InsufficientData,
    #[error("invalid non-positive or inconsistent price/OHLC bar at index {0}")]
    InvalidPriceBar(usize),
}

fn validate_bars(bars: &[OhlcBar]) -> Result<(), HvError> {
    for (idx, b) in bars.iter().enumerate() {
        if !b.open.is_finite()
            || !b.high.is_finite()
            || !b.low.is_finite()
            || !b.close.is_finite()
            || b.low <= 0.0
            || b.open < b.low
            || b.close < b.low
            || b.high < b.open
            || b.high < b.close
            || b.high < b.low
        {
            return Err(HvError::InvalidPriceBar(idx));
        }
    }
    Ok(())
}

/// Close-to-close annualized log-return volatility (`sqrt(annualization)`).
pub fn close_to_close(closes: &[f64], annualization: f64) -> Result<f64, HvError> {
    if closes.len() < 3 || !annualization.is_finite() || annualization <= 0.0 {
        return Err(HvError::InsufficientData);
    }
    for (idx, &c) in closes.iter().enumerate() {
        if !c.is_finite() || c <= 0.0 {
            return Err(HvError::InvalidPriceBar(idx));
        }
    }
    let m = closes.len() - 1;
    let mut sum = 0.0;
    let mut sum_sq = 0.0;
    // Welford's one-pass numerically stable sample variance (zero allocations!)
    let mut mean = 0.0;
    for i in 0..m {
        let r = (closes[i + 1] / closes[i]).ln();
        sum += r;
        let k = (i + 1) as f64;
        let delta = r - mean;
        mean += delta / k;
        sum_sq += delta * (r - mean);
    }
    let _ = sum;
    let var = (sum_sq / (m - 1) as f64).max(0.0);
    Ok((var * annualization).sqrt())
}

/// Parkinson (1980) high-low range volatility estimator.
pub fn parkinson(bars: &[OhlcBar], annualization: f64) -> Result<f64, HvError> {
    if bars.is_empty() || !annualization.is_finite() || annualization <= 0.0 {
        return Err(HvError::InsufficientData);
    }
    validate_bars(bars)?;
    let n = bars.len() as f64;
    let mut sum_sq = 0.0;
    for b in bars {
        let hl = (b.high / b.low).ln();
        sum_sq += hl * hl;
    }
    let var = (sum_sq / (4.0 * 2.0_f64.ln() * n)).max(0.0);
    Ok((var * annualization).sqrt())
}

/// Garman-Klass (1980) OHLC volatility estimator.
pub fn garman_klass(bars: &[OhlcBar], annualization: f64) -> Result<f64, HvError> {
    if bars.is_empty() || !annualization.is_finite() || annualization <= 0.0 {
        return Err(HvError::InsufficientData);
    }
    validate_bars(bars)?;
    let coeff = 2.0 * 2.0_f64.ln() - 1.0;
    let mut sum = 0.0;
    for b in bars {
        let hl = (b.high / b.low).ln();
        let co = (b.close / b.open).ln();
        sum += 0.5 * hl * hl - coeff * co * co;
    }
    let var = (sum / bars.len() as f64).max(0.0);
    Ok((var * annualization).sqrt())
}

/// Yang-Zhang (2000) drift- and overnight-gap-robust OHLC volatility estimator.
pub fn yang_zhang(bars: &[OhlcBar], annualization: f64) -> Result<f64, HvError> {
    if bars.len() < 3 || !annualization.is_finite() || annualization <= 0.0 {
        return Err(HvError::InsufficientData);
    }
    validate_bars(bars)?;
    let n = bars.len();
    let m = n - 1;

    let mut mean_o = 0.0;
    let mut mean_c = 0.0;
    let mut rs_sum = 0.0;

    // Two-pass Welford without allocating vectors
    for t in 1..n {
        let b = bars[t];
        let o = (b.open / bars[t - 1].close).ln();
        let c = (b.close / b.open).ln();
        mean_o += o;
        mean_c += c;
        rs_sum += (b.high / b.close).ln() * (b.high / b.open).ln()
            + (b.low / b.close).ln() * (b.low / b.open).ln();
    }
    let mf = m as f64;
    mean_o /= mf;
    mean_c /= mf;

    let mut var_o = 0.0;
    let mut var_c = 0.0;
    for t in 1..n {
        let b = bars[t];
        let o = (b.open / bars[t - 1].close).ln() - mean_o;
        let c = (b.close / b.open).ln() - mean_c;
        var_o += o * o;
        var_c += c * c;
    }
    var_o /= (m - 1) as f64;
    var_c /= (m - 1) as f64;
    let var_rs = rs_sum / mf;

    let k = 0.34 / (1.34 + (m + 1) as f64 / (m - 1) as f64);
    let yz_var = (var_o + k * var_c + (1.0 - k) * var_rs).max(0.0);
    Ok((yz_var * annualization).sqrt())
}
