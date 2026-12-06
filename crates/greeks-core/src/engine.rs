use crate::iv::{LEGACY_FLOOR_VOL, snap_to_legacy_grid, solve_american_iv, solve_european_iv};
use crate::models::{
    DayCountConvention, DiscreteDividend, FullGreeks, GreeksOutput, ImpliedVolMode, OptionInputs,
    OptionQuote, OptionRight, PricingModel, ResultStatus, VolatilitySource,
};
use crate::pricing::{bjerksund_stensland, bsm, crr, leisen_reimer};
use crate::providers::InterestRateProvider;
#[cfg(feature = "parallel")]
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineConfig {
    pub model: PricingModel,
    pub tree_steps: usize,
    pub vol_source: VolatilitySource,
    pub implied_vol_mode: ImpliedVolMode,
    pub day_count: DayCountConvention,
    pub dividend_yield: f64,
    pub historical_volatility: f64,
    #[serde(default)]
    pub override_volatility: Option<f64>,
    #[serde(default)]
    pub discrete_dividends: Vec<DiscreteDividend>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            model: PricingModel::BlackScholesMerton,
            tree_steps: 101,
            vol_source: VolatilitySource::Implied,
            implied_vol_mode: ImpliedVolMode::Precise,
            day_count: DayCountConvention::Act365,
            dividend_yield: 0.0,
            historical_volatility: 0.25,
            override_volatility: None,
            discrete_dividends: Vec::new(),
        }
    }
}

/// Pure single-model pricing + 11 raw Greeks without IV solving.
#[inline]
pub fn price_raw(
    inputs: &OptionInputs,
    model: PricingModel,
    tree_steps: usize,
    dividends: &[DiscreteDividend],
) -> FullGreeks {
    match model {
        PricingModel::BlackScholesMerton => bsm::price(inputs, dividends),
        PricingModel::CoxRossRubinstein => crr::price(inputs, tree_steps, true, dividends),
        PricingModel::LeisenReimer => leisen_reimer::price(inputs, tree_steps, true, dividends),
        PricingModel::BjerksundStensland2002 => bjerksund_stensland::price(inputs, dividends),
    }
}

/// Evaluates a single quote through the full analytics pipeline (rate lookup -> IV solve ->
/// vol fallback & status resolution -> model pricing -> display unit scaling).
pub fn compute(
    quote: &OptionQuote,
    config: &EngineConfig,
    rate_provider: &dyn InterestRateProvider,
    warm_start_iv: Option<f64>,
) -> GreeksOutput {
    let s = quote.spot;
    let k = quote.strike;
    let t = quote.time_to_expiry_years;
    let r = rate_provider.get_rate(t);
    let q = config.dividend_yield;
    let hv = config.historical_volatility;

    if !s.is_finite() || !k.is_finite() || !t.is_finite() || !r.is_finite() || !q.is_finite() || s <= 0.0 || k <= 0.0 || t < 0.0 {
        return GreeksOutput::from_raw(
            FullGreeks::invalid(ResultStatus::InvalidInput),
            f64::NAN,
            hv,
            f64::NAN,
            config.day_count,
            Some(ResultStatus::InvalidInput),
        );
    }

    // Step 1: Solve model-consistent implied volatility (unless at expiry)
    let iv_res = if t <= 1e-12 {
        crate::iv::IvResult::NotConverged
    } else if config.model == PricingModel::BlackScholesMerton {
        solve_european_iv(
            quote.market_price,
            s,
            k,
            t,
            r,
            q,
            quote.right,
            &config.discrete_dividends,
            warm_start_iv,
        )
    } else {
        solve_american_iv(
            quote.market_price,
            s,
            k,
            t,
            r,
            q,
            quote.right,
            config.model,
            config.tree_steps,
            &config.discrete_dividends,
            warm_start_iv,
        )
    };

    let exact_iv = iv_res.value().unwrap_or(f64::NAN);

    // Step 2: Apply ImpliedVolMode (Precise is default; LegacyGridDisplayOnly leaves pricing sigma exact)
    let is_tree_model = matches!(
        config.model,
        PricingModel::CoxRossRubinstein | PricingModel::LeisenReimer
    );
    let (display_iv, pricing_iv) = match config.implied_vol_mode {
        ImpliedVolMode::Precise => (exact_iv, exact_iv),
        ImpliedVolMode::LegacyGridDisplayOnly => {
            let disp = if is_tree_model && exact_iv.is_finite() {
                snap_to_legacy_grid(exact_iv)
            } else {
                exact_iv
            };
            (disp, exact_iv)
        }
        ImpliedVolMode::LegacyGridStrict => {
            if is_tree_model {
                let snapped = if exact_iv.is_finite() {
                    snap_to_legacy_grid(exact_iv)
                } else {
                    LEGACY_FLOOR_VOL
                };
                (snapped, snapped)
            } else {
                (exact_iv, exact_iv)
            }
        }
    };

    // Step 3: Select driving sigma + explicit status tracking (no silent HV/NaN mismatch!)
    let (sigma, status_override) = match config.vol_source {
        VolatilitySource::Implied => {
            if pricing_iv.is_finite() && pricing_iv > 0.0 {
                (pricing_iv, None)
            } else if t <= 1e-12 {
                // At expiry, pricer computes intrinsic even with hv or 0
                (if hv.is_finite() && hv >= 0.0 { hv } else { 0.0 }, None)
            } else if hv.is_finite() && hv > 0.0 {
                (hv, Some(ResultStatus::FallbackToHistorical))
            } else {
                let fail_status = match iv_res {
                    crate::iv::IvResult::ArbitrageViolation => ResultStatus::ArbitrageViolation,
                    crate::iv::IvResult::InvalidInput => ResultStatus::InvalidInput,
                    _ => ResultStatus::NotConverged,
                };
                return GreeksOutput::from_raw(
                    FullGreeks::invalid(fail_status),
                    display_iv,
                    hv,
                    f64::NAN,
                    config.day_count,
                    Some(fail_status),
                );
            }
        }
        VolatilitySource::Historical => {
            if hv.is_finite() && hv >= 0.0 {
                (hv, None)
            } else {
                return GreeksOutput::from_raw(
                    FullGreeks::invalid(ResultStatus::InvalidInput),
                    display_iv,
                    hv,
                    f64::NAN,
                    config.day_count,
                    Some(ResultStatus::InvalidInput),
                );
            }
        }
        VolatilitySource::InputOverride => {
            let ov = config.override_volatility.unwrap_or(hv);
            if ov.is_finite() && ov >= 0.0 {
                (ov, None)
            } else {
                return GreeksOutput::from_raw(
                    FullGreeks::invalid(ResultStatus::InvalidInput),
                    display_iv,
                    hv,
                    f64::NAN,
                    config.day_count,
                    Some(ResultStatus::InvalidInput),
                );
            }
        }
    };

    let inputs = OptionInputs {
        spot: s,
        strike: k,
        time_to_expiry: t,
        risk_free_rate: r,
        dividend_yield: q,
        volatility: sigma,
        right: quote.right,
    };

    let raw = price_raw(&inputs, config.model, config.tree_steps, &config.discrete_dividends);
    let final_status = if raw.status != ResultStatus::Ok {
        Some(raw.status)
    } else {
        status_override
    };

    GreeksOutput::from_raw(raw, display_iv, hv, sigma, config.day_count, final_status)
}

/// Evaluates an entire option chain in batch (parallelized across CPU cores when `parallel` feature is active).
pub fn compute_chain(
    quotes: &[OptionQuote],
    config: &EngineConfig,
    rate_provider: &dyn InterestRateProvider,
) -> Vec<GreeksOutput> {
    #[cfg(feature = "parallel")]
    {
        quotes
            .par_iter()
            .map(|q| compute(q, config, rate_provider, None))
            .collect()
    }
    #[cfg(not(feature = "parallel"))]
    {
        quotes
            .iter()
            .map(|q| compute(q, config, rate_provider, None))
            .collect()
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ConvergenceSample {
    pub steps: usize,
    pub crr_price: f64,
    pub leisen_reimer_price: f64,
    pub bsm_price: f64,
    pub bs2002_price: f64,
}

/// Generates a step-count convergence comparison comparing CRR sawtooth vs Leisen-Reimer smooth convergence.
pub fn compute_convergence_profile(
    inputs: &OptionInputs,
    american: bool,
    dividends: &[DiscreteDividend],
    step_counts: &[usize],
) -> Vec<ConvergenceSample> {
    let bsm_p = bsm::theoretical_price(
        inputs.spot,
        inputs.strike,
        inputs.time_to_expiry,
        inputs.risk_free_rate,
        inputs.dividend_yield,
        inputs.volatility,
        inputs.right,
        dividends,
    );
    let bs2002_p = bjerksund_stensland::american_price_only(
        inputs.spot,
        inputs.strike,
        inputs.time_to_expiry,
        inputs.risk_free_rate,
        inputs.dividend_yield,
        inputs.volatility,
        inputs.right,
        dividends,
    );
    step_counts
        .iter()
        .map(|&steps| {
            let crr_p = crr::tree_price_only(
                inputs.spot,
                inputs.strike,
                inputs.time_to_expiry,
                inputs.risk_free_rate,
                inputs.dividend_yield,
                inputs.volatility,
                inputs.right,
                american,
                steps,
                dividends,
            );
            let lr_p = leisen_reimer::tree_price_only(
                inputs.spot,
                inputs.strike,
                inputs.time_to_expiry,
                inputs.risk_free_rate,
                inputs.dividend_yield,
                inputs.volatility,
                inputs.right,
                american,
                steps,
                dividends,
            );
            ConvergenceSample {
                steps,
                crr_price: crr_p,
                leisen_reimer_price: lr_p,
                bsm_price: bsm_p,
                bs2002_price: bs2002_p,
            }
        })
        .collect()
}

/// Spot x Volatility scenario shock cell for portfolio/contract risk heatmaps.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ScenarioCell {
    pub spot_shock_pct: f64,
    pub vol_shock_pts: f64,
    pub spot: f64,
    pub vol: f64,
    pub pnl: f64,
    pub theoretical_price: f64,
    pub delta: f64,
    pub gamma: f64,
    pub vega: f64,
    pub theta: f64,
    pub vanna: f64,
    pub charm: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StrategyLegSpec {
    pub spot: f64,
    pub strike: f64,
    pub time_to_expiry_years: f64,
    pub right: OptionRight,
    pub quantity: i32,
    pub multiplier: f64,
    pub entry_price: f64,
    pub base_volatility: f64,
    pub dividend_yield: f64,
}

#[allow(clippy::too_many_arguments)]
pub fn compute_scenario_grid(
    legs: &[StrategyLegSpec],
    spot_shocks_pct: &[f64],
    vol_shocks_pts: &[f64],
    time_elapsed_years: f64,
    model: PricingModel,
    tree_steps: usize,
    day_count: DayCountConvention,
    rate_provider: &dyn InterestRateProvider,
    dividends: &[DiscreteDividend],
) -> Vec<ScenarioCell> {
    let mut out = Vec::with_capacity(spot_shocks_pct.len() * vol_shocks_pts.len());
    let tdiv = day_count.theta_divisor();
    for &ds in spot_shocks_pct {
        for &dv in vol_shocks_pts {
            let mut total_pnl = 0.0;
            let mut total_theo = 0.0;
            let mut sum_delta = 0.0;
            let mut sum_gamma = 0.0;
            let mut sum_vega = 0.0;
            let mut sum_theta = 0.0;
            let mut sum_vanna = 0.0;
            let mut sum_charm = 0.0;
            let mut ref_spot = 0.0;
            let mut ref_vol = 0.0;

            for leg in legs {
                let s_shocked = (leg.spot * (1.0 + ds)).max(1e-4);
                let v_shocked = (leg.base_volatility + dv).max(1e-4);
                let t_rem = (leg.time_to_expiry_years - time_elapsed_years).max(0.0);
                let r = rate_provider.get_rate(t_rem);
                ref_spot = s_shocked;
                ref_vol = v_shocked;
                let inputs = OptionInputs {
                    spot: s_shocked,
                    strike: leg.strike,
                    time_to_expiry: t_rem,
                    risk_free_rate: r,
                    dividend_yield: leg.dividend_yield,
                    volatility: v_shocked,
                    right: leg.right,
                };
                let g = price_raw(&inputs, model, tree_steps, dividends);
                let w = leg.quantity as f64 * leg.multiplier;
                total_theo += g.theoretical_price * w;
                total_pnl += (g.theoretical_price - leg.entry_price) * w;
                sum_delta += g.delta * w;
                sum_gamma += g.gamma * w;
                sum_vega += g.vega * 0.01 * w;
                sum_theta += (g.theta / tdiv) * w;
                sum_vanna += g.vanna * 0.01 * w;
                sum_charm += (g.charm / tdiv) * w;
            }

            out.push(ScenarioCell {
                spot_shock_pct: ds,
                vol_shock_pts: dv,
                spot: ref_spot,
                vol: ref_vol,
                pnl: total_pnl,
                theoretical_price: total_theo,
                delta: sum_delta,
                gamma: sum_gamma,
                vega: sum_vega,
                theta: sum_theta,
                vanna: sum_vanna,
                charm: sum_charm,
            });
        }
    }
    out
}

/// Shared leg/chain payload compatible with `schemas/payoff-studio-interop.v1.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PayoffStudioInteropPayload {
    pub schema_version: String,
    pub source_engine: String,
    pub symbol: String,
    pub spot: f64,
    pub valuation_timestamp_utc: String,
    pub rate_curve: Vec<crate::providers::RatePoint>,
    pub discrete_dividends: Vec<DiscreteDividend>,
    pub legs: Vec<PayoffStudioLeg>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PayoffStudioLeg {
    pub contract_id: String,
    pub right: OptionRight,
    pub strike: f64,
    pub expiration_iso: String,
    pub time_to_expiry_years: f64,
    pub quantity: i32,
    pub multiplier: f64,
    pub mark_price: f64,
    pub theoretical_price: f64,
    pub implied_volatility: Option<f64>,
    pub greeks: PayoffStudioGreeks,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PayoffStudioGreeks {
    pub delta: f64,
    pub gamma: f64,
    pub vega: f64,
    pub theta: f64,
    pub rho: f64,
    pub vanna: f64,
    pub volga: f64,
    pub charm: f64,
    pub speed: f64,
    pub zomma: f64,
    pub color: f64,
}
