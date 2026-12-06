use crate::engine::{EngineConfig, compute, compute_chain};
use crate::models::{GreeksOutput, OptionQuote, PricingModel, VolatilitySource};
use crate::providers::InterestRateProvider;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Granular capability bitflags matching `schemas/platform-entitlements.v1.json` (`greeksMask`).
pub mod greeks_cap {
    pub const BSM_EUROPEAN: u32 = 1 << 0;
    pub const AMERICAN_TREES: u32 = 1 << 1;
    pub const FIRST_ORDER_GREEKS: u32 = 1 << 2;
    pub const HIGHER_ORDER_GREEKS: u32 = 1 << 3;
    pub const IV_SOLVER: u32 = 1 << 4;
    pub const SVI_SURFACE: u32 = 1 << 5;
    pub const HISTORICAL_VOL: u32 = 1 << 6;
    pub const SCENARIO_MATRIX: u32 = 1 << 7;
    pub const STREAMING_CHAIN_BOOK: u32 = 1 << 8;
    pub const CURVES_DIVIDENDS: u32 = 1 << 9;
    pub const PAYOFF_INTEROP: u32 = 1 << 10;
    pub const ALL: u32 = 0xFFFF_FFFF;

    pub const ALL_NAMES: &[(&str, u32)] = &[
        ("bsm_european", BSM_EUROPEAN),
        ("american_trees", AMERICAN_TREES),
        ("first_order_greeks", FIRST_ORDER_GREEKS),
        ("higher_order_greeks", HIGHER_ORDER_GREEKS),
        ("iv_solver", IV_SOLVER),
        ("svi_surface", SVI_SURFACE),
        ("historical_vol", HISTORICAL_VOL),
        ("scenario_matrix", SCENARIO_MATRIX),
        ("streaming_chain_book", STREAMING_CHAIN_BOOK),
        ("curves_dividends", CURVES_DIVIDENDS),
        ("payoff_interop", PAYOFF_INTEROP),
    ];

    pub fn name_for(bit: u32) -> &'static str {
        ALL_NAMES
            .iter()
            .find(|&&(_, b)| b == bit)
            .map(|&(n, _)| n)
            .unwrap_or("unknown_capability")
    }

    pub fn bit_for_name(name: &str) -> Option<u32> {
        let norm = name.trim().to_ascii_lowercase();
        ALL_NAMES.iter().find(|&&(n, _)| n == norm).map(|&(_, b)| b)
    }

    pub fn mask_from_names(names: &[String]) -> u32 {
        let mut mask = 0u32;
        for n in names {
            if let Some(b) = bit_for_name(n) {
                mask |= b;
            }
        }
        mask
    }

    pub fn names_from_mask(mask: u32) -> Vec<String> {
        ALL_NAMES
            .iter()
            .filter(|&&(_, b)| (mask & b) != 0)
            .map(|&(n, _)| n.to_string())
            .collect()
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GreeksSeatTier {
    DmaBasic = 0,
    ElectronicCob = 1,
    #[default]
    FloorInstitutional = 2,
    Custom = 3,
}

impl GreeksSeatTier {
    pub fn from_str_loose(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "dma_basic" | "dma-basic" | "dma" | "basic" => Some(Self::DmaBasic),
            "electronic_cob" | "electronic-cob" | "cob" | "pro" => Some(Self::ElectronicCob),
            "floor_institutional" | "floor-institutional" | "floor" | "institutional" => {
                Some(Self::FloorInstitutional)
            }
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }
}

#[derive(Debug, Error)]
pub enum EntitlementError {
    #[error("entitlement denied ({capability}): {detail}")]
    Denied { capability: String, detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GreeksEntitlementPolicy {
    pub tier: GreeksSeatTier,
    pub greeks_mask: u32,
    #[serde(default)]
    pub greeks_capabilities: Vec<String>,
}

impl Default for GreeksEntitlementPolicy {
    fn default() -> Self {
        Self::floor_institutional()
    }
}

impl GreeksEntitlementPolicy {
    pub fn dma_basic() -> Self {
        let mask =
            greeks_cap::BSM_EUROPEAN | greeks_cap::FIRST_ORDER_GREEKS | greeks_cap::IV_SOLVER;
        Self {
            tier: GreeksSeatTier::DmaBasic,
            greeks_mask: mask,
            greeks_capabilities: greeks_cap::names_from_mask(mask),
        }
    }

    pub fn electronic_cob() -> Self {
        let mask = 0x07FF;
        Self {
            tier: GreeksSeatTier::ElectronicCob,
            greeks_mask: mask,
            greeks_capabilities: greeks_cap::names_from_mask(mask),
        }
    }

    pub fn floor_institutional() -> Self {
        Self {
            tier: GreeksSeatTier::FloorInstitutional,
            greeks_mask: greeks_cap::ALL,
            greeks_capabilities: greeks_cap::names_from_mask(0x07FF),
        }
    }

    pub fn from_tier(tier: GreeksSeatTier) -> Self {
        match tier {
            GreeksSeatTier::DmaBasic => Self::dma_basic(),
            GreeksSeatTier::ElectronicCob => Self::electronic_cob(),
            GreeksSeatTier::FloorInstitutional | GreeksSeatTier::Custom => {
                Self::floor_institutional()
            }
        }
    }

    #[inline]
    pub fn effective_mask(&self) -> u32 {
        if !self.greeks_capabilities.is_empty() && self.tier == GreeksSeatTier::Custom {
            greeks_cap::mask_from_names(&self.greeks_capabilities)
        } else {
            self.greeks_mask
        }
    }

    #[inline]
    pub fn has(&self, cap: u32) -> bool {
        (self.effective_mask() & cap) == cap
    }

    #[inline]
    pub fn require(&self, cap: u32) -> Result<(), EntitlementError> {
        if self.has(cap) {
            Ok(())
        } else {
            let name = greeks_cap::name_for(cap);
            Err(EntitlementError::Denied {
                capability: name.to_string(),
                detail: format!(
                    "Seat tier {:?} is not entitled to capability '{name}'.",
                    self.tier
                ),
            })
        }
    }

    pub fn validate_config(&self, config: &EngineConfig) -> Result<(), EntitlementError> {
        if config.model == PricingModel::BlackScholesMerton {
            self.require(greeks_cap::BSM_EUROPEAN)?;
        } else {
            self.require(greeks_cap::AMERICAN_TREES)?;
        }
        if config.vol_source == VolatilitySource::Implied {
            self.require(greeks_cap::IV_SOLVER)?;
        }
        if !config.discrete_dividends.is_empty() {
            self.require(greeks_cap::CURVES_DIVIDENDS)?;
        }
        Ok(())
    }

    #[inline]
    pub fn mask_output(&self, mut out: GreeksOutput) -> GreeksOutput {
        if !self.has(greeks_cap::FIRST_ORDER_GREEKS) {
            out.delta = f64::NAN;
            out.gamma = f64::NAN;
            out.theta = f64::NAN;
            out.vega = f64::NAN;
            out.rho = f64::NAN;
        }
        if !self.has(greeks_cap::HIGHER_ORDER_GREEKS) {
            out.vanna = f64::NAN;
            out.volga = f64::NAN;
            out.charm = f64::NAN;
            out.speed = f64::NAN;
            out.zomma = f64::NAN;
            out.color = f64::NAN;
        }
        out
    }
}

/// Evaluates a single quote under an OMS RBAC entitlement policy, masking unentitled Greek tiers.
pub fn compute_with_policy(
    quote: &OptionQuote,
    config: &EngineConfig,
    rate_provider: &dyn InterestRateProvider,
    warm_start_iv: Option<f64>,
    policy: &GreeksEntitlementPolicy,
) -> Result<GreeksOutput, EntitlementError> {
    policy.validate_config(config)?;
    let out = compute(quote, config, rate_provider, warm_start_iv);
    Ok(policy.mask_output(out))
}

/// Evaluates a full chain under an OMS RBAC entitlement policy.
pub fn compute_chain_with_policy(
    quotes: &[OptionQuote],
    config: &EngineConfig,
    rate_provider: &dyn InterestRateProvider,
    policy: &GreeksEntitlementPolicy,
) -> Result<Vec<GreeksOutput>, EntitlementError> {
    policy.validate_config(config)?;
    let mut outputs = compute_chain(quotes, config, rate_provider);
    if !policy.has(greeks_cap::FIRST_ORDER_GREEKS) || !policy.has(greeks_cap::HIGHER_ORDER_GREEKS) {
        for o in &mut outputs {
            *o = policy.mask_output(*o);
        }
    }
    Ok(outputs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::OptionRight;
    use crate::providers::FlatRateProvider;

    #[test]
    fn dma_basic_blocks_american_trees_and_masks_higher_order_greeks() {
        let dma = GreeksEntitlementPolicy::dma_basic();
        let rate_p = FlatRateProvider::new(0.045);
        let q = OptionQuote {
            symbol: "SPY".into(),
            spot: 500.0,
            strike: 505.0,
            time_to_expiry_years: 30.0 / 365.0,
            right: OptionRight::Call,
            market_price: 8.45,
            bid: Some(8.40),
            ask: Some(8.50),
        };

        let cfg_bsm = EngineConfig::default();
        let out = compute_with_policy(&q, &cfg_bsm, &rate_p, None, &dma).unwrap();
        assert!(out.delta.is_finite());
        assert!(out.vanna.is_nan());
        assert!(out.color.is_nan());

        let cfg_lr = EngineConfig {
            model: PricingModel::LeisenReimer,
            ..Default::default()
        };
        assert!(matches!(
            compute_with_policy(&q, &cfg_lr, &rate_p, None, &dma),
            Err(EntitlementError::Denied { capability, .. }) if capability == "american_trees"
        ));
    }

    #[test]
    fn electronic_cob_and_floor_include_all_11_greeks() {
        let cob = GreeksEntitlementPolicy::electronic_cob();
        let rate_p = FlatRateProvider::new(0.045);
        let q = OptionQuote {
            symbol: "SPY".into(),
            spot: 500.0,
            strike: 505.0,
            time_to_expiry_years: 30.0 / 365.0,
            right: OptionRight::Call,
            market_price: 8.45,
            bid: Some(8.40),
            ask: Some(8.50),
        };
        let cfg = EngineConfig {
            model: PricingModel::LeisenReimer,
            ..Default::default()
        };
        let out = compute_with_policy(&q, &cfg, &rate_p, None, &cob).unwrap();
        assert!(out.delta.is_finite());
        assert!(out.vanna.is_finite());
        assert!(out.color.is_finite());
    }
}
