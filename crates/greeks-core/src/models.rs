use serde::{Deserialize, Serialize};

/// Exercise direction (`Call` or `Put`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OptionRight {
    Call = 0,
    Put = 1,
}

impl OptionRight {
    /// Returns `+1.0` for Call, `-1.0` for Put.
    #[inline]
    pub const fn sign(self) -> f64 {
        match self {
            OptionRight::Call => 1.0,
            OptionRight::Put => -1.0,
        }
    }
}

/// Supported theoretical pricing & exercise models.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PricingModel {
    /// European closed-form Generalized Black-Scholes-Merton (escrowed spot when discrete divs supplied).
    BlackScholesMerton = 0,
    /// American Cox-Ross-Rubinstein recombining binomial tree with drift guard.
    CoxRossRubinstein = 1,
    /// American Leisen-Reimer odd-step Peizer-Pratt Method 2 tree (eliminates strike sawtooth error).
    LeisenReimer = 2,
    /// Fast two-stage closed-form American Bjerksund-Stensland (2002) approximation.
    BjerksundStensland2002 = 3,
}

/// Time-to-expiry and Theta display scaling convention.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DayCountConvention {
    /// Calendar days / 365.0; Theta displayed per calendar day (`/ 365.0`).
    Act365 = 0,
    /// Trading days / 252.0; Theta displayed per trading day (`/ 252.0`).
    Act252 = 1,
    /// 0DTE intraday regular market minutes (252 * 390 = 98,280 min/yr); Theta displayed per trading day (`/ 252.0`).
    IntradayMarketMinutes = 2,
}

impl DayCountConvention {
    #[inline]
    pub const fn theta_divisor(self) -> f64 {
        match self {
            DayCountConvention::Act365 => 365.0,
            DayCountConvention::Act252 | DayCountConvention::IntradayMarketMinutes => 252.0,
        }
    }
}

/// Which volatility feeds the pricer for Theoretical Price and Greeks.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VolatilitySource {
    /// Use solved Implied Volatility from the market quote (falling back to Historical if unavailable).
    Implied = 0,
    /// Use historical volatility from the HV provider.
    Historical = 1,
    /// Use an explicit volatility override supplied per-config or per-quote.
    InputOverride = 2,
}

/// Implied volatility reporting mode.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ImpliedVolMode {
    /// Default: continuous high-precision solver; exact sigma drives Greeks.
    Precise = 0,
    /// Quantize displayed `implied_volatility` to the legacy 8.75% OMS grid, while pricing Greeks with exact sigma.
    LegacyGridDisplayOnly = 1,
    /// Strict legacy OMS parity: quantize Binomial IV to 8.75% grid (and 0.3505 floor) before pricing.
    LegacyGridStrict = 2,
}

/// Explicit result status — prevents silent NaN masking or misinterpreted clamped boundaries.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ResultStatus {
    Ok = 0,
    AtExpiry = 1,
    AtExpiryPinned = 2,
    ZeroVolatilityDeterministic = 3,
    FallbackToHistorical = 4,
    ArbitrageViolation = 5,
    NotConverged = 6,
    InvalidInput = 7,
}

/// A scheduled discrete cash dividend prior to expiration.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DiscreteDividend {
    /// Time until ex-dividend date in years.
    pub time_years: f64,
    /// Cash dividend per share (`> 0`).
    pub amount: f64,
}

/// Pure pricing inputs (raw volatility provided directly).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OptionInputs {
    pub spot: f64,
    pub strike: f64,
    pub time_to_expiry: f64,
    pub risk_free_rate: f64,
    pub dividend_yield: f64,
    pub volatility: f64,
    pub right: OptionRight,
}

/// Raw canonical pricer result (Theta per year, Vega per 1.0 vol, Rho per 1.0 rate).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FullGreeks {
    pub theoretical_price: f64,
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
    pub early_exercise_optimal: bool,
    pub status: ResultStatus,
}

impl FullGreeks {
    pub fn invalid(status: ResultStatus) -> Self {
        Self {
            theoretical_price: f64::NAN,
            delta: f64::NAN,
            gamma: f64::NAN,
            vega: f64::NAN,
            theta: f64::NAN,
            rho: f64::NAN,
            vanna: f64::NAN,
            volga: f64::NAN,
            charm: f64::NAN,
            speed: f64::NAN,
            zomma: f64::NAN,
            color: f64::NAN,
            early_exercise_optimal: false,
            status,
        }
    }

    pub fn zeroed(price: f64, delta: f64, status: ResultStatus) -> Self {
        Self {
            theoretical_price: price,
            delta,
            gamma: 0.0,
            vega: 0.0,
            theta: 0.0,
            rho: 0.0,
            vanna: 0.0,
            volga: 0.0,
            charm: 0.0,
            speed: 0.0,
            zomma: 0.0,
            color: 0.0,
            early_exercise_optimal: false,
            status,
        }
    }
}

/// Input quote for a single contract evaluated through the analytics facade.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptionQuote {
    pub symbol: String,
    pub spot: f64,
    pub strike: f64,
    pub time_to_expiry_years: f64,
    pub right: OptionRight,
    pub market_price: f64,
    #[serde(default)]
    pub bid: Option<f64>,
    #[serde(default)]
    pub ask: Option<f64>,
}

/// Facade display output (Theta scaled by day-count divisor, Vega/Rho/Vanna/Volga/Zomma scaled cleanly).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GreeksOutput {
    pub theoretical_price: f64,
    pub implied_volatility: f64,
    pub historical_volatility: f64,
    pub volatility_used: f64,
    pub delta: f64,
    pub gamma: f64,
    pub theta: f64,   // per day (ACT/365 or ACT/252)
    pub vega: f64,    // per 1% vol (+0.01)
    pub rho: f64,     // per 1% rate (+0.01)
    pub vanna: f64,   // dDelta / d(1% vol) = raw * 0.01
    pub volga: f64,   // dVega(per 1%) / d(1% vol) = raw * 1e-4
    pub charm: f64,   // dDelta / day = raw / theta_divisor
    pub speed: f64,   // dGamma / dS
    pub zomma: f64,   // dGamma / d(1% vol) = raw * 0.01
    pub color: f64,   // dGamma / day = raw / theta_divisor
    pub early_exercise_optimal: bool,
    pub status: ResultStatus,
}

impl GreeksOutput {
    pub fn from_raw(
        raw: FullGreeks,
        implied_volatility: f64,
        historical_volatility: f64,
        volatility_used: f64,
        day_count: DayCountConvention,
        status_override: Option<ResultStatus>,
    ) -> Self {
        let tdiv = day_count.theta_divisor();
        Self {
            theoretical_price: raw.theoretical_price,
            implied_volatility,
            historical_volatility,
            volatility_used,
            delta: raw.delta,
            gamma: raw.gamma,
            theta: raw.theta / tdiv,
            vega: raw.vega * 0.01,
            rho: raw.rho * 0.01,
            vanna: raw.vanna * 0.01,
            volga: raw.volga * 1e-4,
            charm: raw.charm / tdiv,
            speed: raw.speed,
            zomma: raw.zomma * 0.01,
            color: raw.color / tdiv,
            early_exercise_optimal: raw.early_exercise_optimal,
            status: status_override.unwrap_or(raw.status),
        }
    }
}
