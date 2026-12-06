pub mod engine;
pub mod entitlements;
pub mod hv;
pub mod iv;
pub mod models;
pub mod numerics;
pub mod pricing;
pub mod providers;
pub mod streaming;
pub mod svi;

pub use engine::{
    ConvergenceSample, EngineConfig, PayoffStudioGreeks, PayoffStudioInteropPayload,
    PayoffStudioLeg, ScenarioCell, StrategyLegSpec, compute, compute_chain,
    compute_convergence_profile, compute_scenario_grid, price_raw,
};
pub use entitlements::{
    EntitlementError, GreeksEntitlementPolicy, GreeksSeatTier, compute_chain_with_policy,
    compute_with_policy, greeks_cap,
};
pub use hv::{HvError, OhlcBar, TRADING_DAYS_PER_YEAR, close_to_close, garman_klass, parkinson, yang_zhang};
pub use iv::{
    IvResult, LEGACY_FLOOR_VOL, MAX_VOL, MIN_VOL, snap_to_legacy_grid, solve_american_iv,
    solve_european_iv,
};
pub use models::{
    DayCountConvention, DiscreteDividend, FullGreeks, GreeksOutput, ImpliedVolMode, OptionInputs,
    OptionQuote, OptionRight, PricingModel, ResultStatus, VolatilitySource,
};
pub use numerics::{bivariate_norm_cdf, norm_cdf, norm_pdf};
pub use providers::{
    FlatRateProvider, InterestRateProvider, ProviderError, RateInterpolation, RatePoint,
    TermStructureRateProvider, pv_discrete_dividends,
};
pub use streaming::{
    ChainBook, ContractId, GreeksTickEvent, MarkPricePolicy, MarketTick, QuoteQuality,
    SpotTickMode, UnderlyingId,
};
pub use svi::{SviFitReport, SviParams, SviSmilePoint, check_calendar_arbitrage, fit_svi_slice};
