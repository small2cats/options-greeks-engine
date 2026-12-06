#ifndef GREEKS_ENGINE_H
#define GREEKS_ENGINE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/** Sentinel handle returned by registration functions on error. */
#define GREEKS_INVALID_HANDLE UINT32_MAX

/* --------------------------------------------------------------------------
 * Enumerations (wire-compatible with Rust #[repr(u8)] discriminants)
 * -------------------------------------------------------------------------- */

/** OptionRight: exercise direction. */
typedef enum GreeksOptionRight {
    GREEKS_RIGHT_CALL = 0,
    GREEKS_RIGHT_PUT  = 1
} GreeksOptionRight;

/** PricingModel: theoretical pricing & exercise model. */
typedef enum GreeksPricingModel {
    GREEKS_MODEL_BLACK_SCHOLES_MERTON    = 0,
    GREEKS_MODEL_COX_ROSS_RUBINSTEIN     = 1,
    GREEKS_MODEL_LEISEN_REIMER           = 2,
    GREEKS_MODEL_BJERKSUND_STENSLAND2002 = 3
} GreeksPricingModel;

/** VolatilitySource: volatility source feeding Theoretical Price and Greeks. */
typedef enum GreeksVolatilitySource {
    GREEKS_VOL_IMPLIED        = 0,
    GREEKS_VOL_HISTORICAL     = 1,
    GREEKS_VOL_INPUT_OVERRIDE = 2
} GreeksVolatilitySource;

/** ImpliedVolMode: implied volatility reporting / quantization mode. */
typedef enum GreeksImpliedVolMode {
    GREEKS_IV_PRECISE                  = 0,
    GREEKS_IV_LEGACY_GRID_DISPLAY_ONLY = 1,
    GREEKS_IV_LEGACY_GRID_STRICT       = 2
} GreeksImpliedVolMode;

/** DayCountConvention: time-to-expiry and Theta scaling convention. */
typedef enum GreeksDayCountConvention {
    GREEKS_DAYCOUNT_ACT365                  = 0,
    GREEKS_DAYCOUNT_ACT252                  = 1,
    GREEKS_DAYCOUNT_INTRADAY_MARKET_MINUTES = 2
} GreeksDayCountConvention;

/** ResultStatus: explicit pricing/solver status code. */
typedef enum GreeksResultStatus {
    GREEKS_STATUS_OK                          = 0,
    GREEKS_STATUS_AT_EXPIRY                   = 1,
    GREEKS_STATUS_AT_EXPIRY_PINNED            = 2,
    GREEKS_STATUS_ZERO_VOL_DETERMINISTIC      = 3,
    GREEKS_STATUS_FALLBACK_TO_HISTORICAL      = 4,
    GREEKS_STATUS_ARBITRAGE_VIOLATION         = 5,
    GREEKS_STATUS_NOT_CONVERGED               = 6,
    GREEKS_STATUS_INVALID_INPUT               = 7
} GreeksResultStatus;

/** MarkPricePolicy: quote mark selection rule for streaming ChainBook. */
typedef enum GreeksMarkPricePolicy {
    GREEKS_MARK_MID          = 0,
    GREEKS_MARK_MICROPRICE   = 1,
    GREEKS_MARK_WEIGHTED_MID = 2,
    GREEKS_MARK_LAST         = 3
} GreeksMarkPricePolicy;

/** QuoteQuality: market quote sanity classification emitted on tick events. */
typedef enum GreeksQuoteQuality {
    GREEKS_QUOTE_VALID             = 0,
    GREEKS_QUOTE_CROSSED_OR_LOCKED = 1,
    GREEKS_QUOTE_ONE_SIDED_ZERO_BID = 2,
    GREEKS_QUOTE_WIDE_SPREAD_STALE = 3,
    GREEKS_QUOTE_INVALID           = 4
} GreeksQuoteQuality;

/** SpotTickMode: repricing strategy on underlying spot updates. */
typedef enum GreeksSpotTickMode {
    GREEKS_SPOT_STICKY_VOL_FAST_REPRICE = 0,
    GREEKS_SPOT_EXACT_WARM_REINVERT     = 1
} GreeksSpotTickMode;

/** MarketTickKind: discriminator for GreeksMarketTickC batch ingestion. */
typedef enum GreeksMarketTickKind {
    GREEKS_TICK_OPTION     = 0,
    GREEKS_TICK_UNDERLYING = 1
} GreeksMarketTickKind;

/* --------------------------------------------------------------------------
 * C ABI Structs (byte-for-byte identical to crates/greeks-ffi/src/lib.rs)
 * -------------------------------------------------------------------------- */

typedef struct GreeksOptionQuoteC {
    double spot;
    double strike;
    double time_to_expiry_years;
    double market_price;
    double bid;
    double ask;
    uint8_t right;
    uint8_t _pad[7];
} GreeksOptionQuoteC;

typedef struct GreeksEngineSettingsC {
    double risk_free_rate;
    double dividend_yield;
    double historical_volatility;
    double override_volatility;
    uint32_t tree_steps;
    uint8_t model;
    uint8_t vol_source;
    uint8_t implied_vol_mode;
    uint8_t day_count;
} GreeksEngineSettingsC;

typedef struct GreeksRatePointC {
    double tenor_years;
    double rate;
} GreeksRatePointC;

/** Mirrors greeks_core::models::DiscreteDividend (#[repr(C)]). */
typedef struct GreeksDiscreteDividendC {
    double time_years;
    double amount;
} GreeksDiscreteDividendC;

typedef struct GreeksOutputC {
    double theoretical_price;
    double implied_volatility;
    double historical_volatility;
    double volatility_used;
    double delta;
    double gamma;
    double theta;
    double vega;
    double rho;
    double vanna;
    double volga;
    double charm;
    double speed;
    double zomma;
    double color;
    uint8_t early_exercise_optimal;
    uint8_t status;
    uint8_t _pad[6];
} GreeksOutputC;

typedef struct GreeksMarketTickC {
    uint8_t tick_kind; /* GreeksMarketTickKind: 0 = Option, 1 = Underlying */
    uint8_t spot_mode; /* GreeksSpotTickMode */
    uint8_t _pad[2];
    uint32_t handle_id;
    uint64_t ts_ns;
    double f0;
    double f1;
    double f2;
    double f3;
    double f4;
} GreeksMarketTickC;

typedef struct GreeksTickEventC {
    uint32_t contract_id;
    uint8_t quality;
    uint8_t _pad[3];
    uint64_t seq_no;
    uint64_t ts_ns;
    double mark_price;
    GreeksOutputC output;
} GreeksTickEventC;

typedef struct GreeksSviParamsC {
    double a;
    double b;
    double rho;
    double m;
    double sigma;
    double rmse_vol;
    double min_durrleman_g;
    uint8_t butterfly_arbitrage_free;
    uint8_t converged;
    uint8_t _pad[6];
} GreeksSviParamsC;

#define GREEKS_INVALID_HANDLE UINT32_MAX
#define GREEKS_ERR_ENTITLEMENT_DENIED (-4)

/* Seat tiers & capability bitflags (mirrors schemas/platform-entitlements.v1.json). */
#define GREEKS_TIER_DMA_BASIC 0
#define GREEKS_TIER_ELECTRONIC_COB 1
#define GREEKS_TIER_FLOOR_INSTITUTIONAL 2
#define GREEKS_TIER_CUSTOM 3

#define GREEKS_CAP_BSM_EUROPEAN       (1u << 0)
#define GREEKS_CAP_AMERICAN_TREES     (1u << 1)
#define GREEKS_CAP_FIRST_ORDER        (1u << 2)
#define GREEKS_CAP_HIGHER_ORDER       (1u << 3)
#define GREEKS_CAP_IV_SOLVER          (1u << 4)
#define GREEKS_CAP_SVI_SURFACE        (1u << 5)
#define GREEKS_CAP_HISTORICAL_VOL     (1u << 6)
#define GREEKS_CAP_SCENARIO_MATRIX    (1u << 7)
#define GREEKS_CAP_STREAMING_BOOK     (1u << 8)
#define GREEKS_CAP_CURVES_DIVIDENDS   (1u << 9)
#define GREEKS_CAP_PAYOFF_INTEROP     (1u << 10)
#define GREEKS_CAP_ALL                0xFFFFFFFFu

typedef struct GreeksEntitlementPolicyC {
    uint32_t capability_mask;
    uint16_t max_legs;
    uint8_t tier;
    uint8_t _pad0;
} GreeksEntitlementPolicyC;

/** Opaque handle for stateful streaming ChainBook. */
typedef struct GreeksChainBookHandle GreeksChainBookHandle;

/* --------------------------------------------------------------------------
 * Compile-time ABI size verification
 * -------------------------------------------------------------------------- */
#if defined(__cplusplus)
#define GREEKS_STATIC_ASSERT(cond, msg) static_assert(cond, msg)
#elif defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
#define GREEKS_STATIC_ASSERT(cond, msg) _Static_assert(cond, msg)
#else
#define GREEKS_STATIC_ASSERT(cond, msg)
#endif

GREEKS_STATIC_ASSERT(sizeof(GreeksOptionQuoteC) == 56, "GreeksOptionQuoteC must be 56 bytes");
GREEKS_STATIC_ASSERT(sizeof(GreeksEngineSettingsC) == 40, "GreeksEngineSettingsC must be 40 bytes");
GREEKS_STATIC_ASSERT(sizeof(GreeksRatePointC) == 16, "GreeksRatePointC must be 16 bytes");
GREEKS_STATIC_ASSERT(sizeof(GreeksDiscreteDividendC) == 16, "GreeksDiscreteDividendC must be 16 bytes");
GREEKS_STATIC_ASSERT(sizeof(GreeksOutputC) == 128, "GreeksOutputC must be 128 bytes");
GREEKS_STATIC_ASSERT(sizeof(GreeksMarketTickC) == 56, "GreeksMarketTickC must be 56 bytes");
GREEKS_STATIC_ASSERT(sizeof(GreeksTickEventC) == 160, "GreeksTickEventC must be 160 bytes");
GREEKS_STATIC_ASSERT(sizeof(GreeksSviParamsC) == 64, "GreeksSviParamsC must be 64 bytes");
GREEKS_STATIC_ASSERT(sizeof(GreeksEntitlementPolicyC) == 8, "GreeksEntitlementPolicyC must be 8 bytes");

#undef GREEKS_STATIC_ASSERT

/* --------------------------------------------------------------------------
 * Stateless Evaluation, IV Solver, and SVI Calibration
 * -------------------------------------------------------------------------- */

/** Returns default seat entitlement policy preset (0=DMA Basic, 1=Electronic COB, 2=Floor). */
GreeksEntitlementPolicyC greeks_policy_preset(uint8_t tier);

/** Evaluates a single quote under an OMS RBAC entitlement policy (returns -4 on denial). */
int32_t greeks_compute_single_with_policy(
    const GreeksOptionQuoteC *quote,
    const GreeksEngineSettingsC *settings,
    const GreeksDiscreteDividendC *divs,
    size_t div_count,
    const GreeksEntitlementPolicyC *policy,
    GreeksOutputC *out
);

/** Evaluates a single option quote against flat rate & engine settings. Returns 0 on success. */
int32_t greeks_compute_single(
    const GreeksOptionQuoteC *quote,
    const GreeksEngineSettingsC *settings,
    const GreeksDiscreteDividendC *divs,
    size_t div_count,
    GreeksOutputC *out
);

/** Evaluates a batch of option quotes across CPU cores with optional rate curve and dividends. */
int32_t greeks_compute_chain_batch(
    const GreeksOptionQuoteC *quotes,
    size_t count,
    const GreeksEngineSettingsC *settings,
    const GreeksRatePointC *rate_curve,
    size_t rate_count,
    const GreeksDiscreteDividendC *divs,
    size_t div_count,
    GreeksOutputC *outputs
);

/** Solves model-consistent Implied Volatility directly (returns NaN on arbitrage/invalid inputs). */
double greeks_solve_iv(
    double market_price,
    double spot,
    double strike,
    double time_to_expiry_years,
    double rate,
    double dividend_yield,
    uint8_t right,
    uint8_t model,
    uint32_t tree_steps
);

/** Fits Gatheral raw SVI parameters to strikes and market IVs (count >= 3). Returns 0 on success. */
int32_t greeks_fit_svi(
    const double *strikes,
    const double *ivs,
    size_t count,
    double forward,
    double time_to_expiry_years,
    GreeksSviParamsC *out
);

/* --------------------------------------------------------------------------
 * Stateful Zero-Allocation Streaming ChainBook
 * -------------------------------------------------------------------------- */

/** Allocates a stateful ChainBook for tick-by-tick market data streaming. */
GreeksChainBookHandle *greeks_chain_book_new(
    uint8_t model,
    uint32_t tree_steps,
    uint8_t day_count,
    uint8_t mark_policy
);

/** Frees a ChainBook previously allocated with greeks_chain_book_new. */
void greeks_chain_book_free(GreeksChainBookHandle *handle);

/** Registers an underlying on ChainBook, returning UnderlyingId (GREEKS_INVALID_HANDLE on error). */
uint32_t greeks_chain_book_register_underlying(
    GreeksChainBookHandle *handle,
    double initial_spot,
    double dividend_yield,
    double historical_volatility
);

/** Registers an option contract on ChainBook, returning ContractId (GREEKS_INVALID_HANDLE on error). */
uint32_t greeks_chain_book_register_contract(
    GreeksChainBookHandle *handle,
    uint32_t underlying_id,
    double strike,
    double time_to_expiry_years,
    uint8_t right,
    double risk_free_rate
);

/** Hot-path single option tick callback (zero heap allocations). Returns 0 on success. */
int32_t greeks_chain_book_on_option_tick(
    GreeksChainBookHandle *handle,
    uint32_t contract_id,
    double bid,
    double ask,
    double bid_size,
    double ask_size,
    double last,
    uint64_t ts_ns,
    GreeksTickEventC *out_event
);

/** Hot-path underlying spot tick callback across all contracts of underlying_id. Returns events written (< 0 on error). */
int32_t greeks_chain_book_on_underlying_tick(
    GreeksChainBookHandle *handle,
    uint32_t underlying_id,
    double spot,
    uint64_t ts_ns,
    uint8_t spot_mode,
    GreeksTickEventC *out_events,
    size_t max_events
);

/** Processes a burst of mixed option/underlying ticks into caller buffer out_events. Returns events written (< 0 on error). */
int32_t greeks_chain_book_ingest_batch(
    GreeksChainBookHandle *handle,
    const GreeksMarketTickC *ticks,
    size_t tick_count,
    GreeksTickEventC *out_events,
    size_t max_events
);

#ifdef __cplusplus
}
#endif

#endif /* GREEKS_ENGINE_H */
