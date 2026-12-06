use crate::models::DiscreteDividend;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProviderError {
    #[error("term structure requires at least one valid rate point")]
    EmptyRateCurve,
    #[error("rate point contains non-finite value")]
    NonFiniteRatePoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RateInterpolation {
    LinearRate,
    LogDiscountFactor,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RatePoint {
    pub tenor_years: f64,
    pub rate: f64,
}

pub trait InterestRateProvider: Send + Sync {
    fn get_rate(&self, time_to_expiry_years: f64) -> f64;
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct FlatRateProvider {
    pub rate: f64,
}

impl FlatRateProvider {
    pub fn new(rate: f64) -> Self {
        Self { rate }
    }
}

impl InterestRateProvider for FlatRateProvider {
    #[inline]
    fn get_rate(&self, _time_to_expiry_years: f64) -> f64 {
        self.rate
    }
}

/// Term-structure risk-free rate provider.
///
/// Sorts tenors ascending and deduplicates identical tenors (keeping the latest value)
/// so linear interpolation can never divide by zero.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TermStructureRateProvider {
    points: Vec<RatePoint>,
    interpolation: RateInterpolation,
}

impl TermStructureRateProvider {
    pub fn new(
        points: Vec<RatePoint>,
        interpolation: RateInterpolation,
    ) -> Result<Self, ProviderError> {
        if points.is_empty() {
            return Err(ProviderError::EmptyRateCurve);
        }
        for p in &points {
            if !p.tenor_years.is_finite() || !p.rate.is_finite() || p.tenor_years < 0.0 {
                return Err(ProviderError::NonFiniteRatePoint);
            }
        }
        let mut sorted = points;
        sorted.sort_by(|a, b| a.tenor_years.total_cmp(&b.tenor_years));

        // Deduplicate identical/near-identical tenors (within 1e-10) so interpolation never hits dx == 0.
        let mut deduped: Vec<RatePoint> = Vec::with_capacity(sorted.len());
        for p in sorted {
            if let Some(last) = deduped.last_mut()
                && (p.tenor_years - last.tenor_years).abs() <= 1e-10
            {
                last.rate = p.rate;
                continue;
            }
            deduped.push(p);
        }
        if deduped.is_empty() {
            return Err(ProviderError::EmptyRateCurve);
        }
        Ok(Self {
            points: deduped,
            interpolation,
        })
    }

    pub fn points(&self) -> &[RatePoint] {
        &self.points
    }
}

impl InterestRateProvider for TermStructureRateProvider {
    fn get_rate(&self, time_to_expiry_years: f64) -> f64 {
        if !time_to_expiry_years.is_finite() {
            return f64::NAN;
        }
        let first = self.points[0];
        if time_to_expiry_years <= first.tenor_years {
            return first.rate;
        }
        let last = self.points[self.points.len() - 1];
        if time_to_expiry_years >= last.tenor_years {
            return last.rate;
        }
        let idx = self
            .points
            .partition_point(|p| p.tenor_years < time_to_expiry_years);
        if idx == 0 {
            return first.rate;
        }
        let lo = self.points[idx - 1];
        let hi = self.points[idx];
        let span = hi.tenor_years - lo.tenor_years;
        if span <= 1e-12 {
            return hi.rate;
        }
        let w = (time_to_expiry_years - lo.tenor_years) / span;
        match self.interpolation {
            RateInterpolation::LinearRate => lo.rate + w * (hi.rate - lo.rate),
            RateInterpolation::LogDiscountFactor => {
                // Zero-rate r(t) * t interpolated linearly in log-DF space
                if time_to_expiry_years <= 1e-12 {
                    return lo.rate;
                }
                let rt_lo = lo.rate * lo.tenor_years;
                let rt_hi = hi.rate * hi.tenor_years;
                let rt = rt_lo + w * (rt_hi - rt_lo);
                rt / time_to_expiry_years
            }
        }
    }
}

/// Computes the present value of scheduled discrete cash dividends falling inside `(0, t]`
/// using a continuous rate `r`.
#[inline]
pub fn pv_discrete_dividends(dividends: &[DiscreteDividend], t: f64, r: f64) -> f64 {
    let mut pv = 0.0;
    for d in dividends {
        if d.time_years > 0.0 && d.time_years <= t && d.amount > 0.0 && d.amount.is_finite() {
            pv += d.amount * (-r * d.time_years).exp();
        }
    }
    pv
}
