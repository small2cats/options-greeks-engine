use greeks_core::entitlements::{GreeksEntitlementPolicy, GreeksSeatTier, compute_with_policy};
use greeks_core::iv::{IvResult, solve_american_iv, solve_european_iv};
use greeks_core::models::{
    DayCountConvention, DiscreteDividend, FullGreeks, GreeksOutput, ImpliedVolMode, OptionQuote,
    OptionRight, PricingModel, ResultStatus, VolatilitySource,
};
use greeks_core::providers::{
    FlatRateProvider, RateInterpolation, RatePoint, TermStructureRateProvider,
};
use greeks_core::streaming::{
    ChainBook, ContractId, GreeksTickEvent, MarkPricePolicy, SpotTickMode, UnderlyingId,
};
use greeks_core::{EngineConfig, compute, compute_chain, fit_svi_slice};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::slice;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GreeksOptionQuoteC {
    pub spot: f64,
    pub strike: f64,
    pub time_to_expiry_years: f64,
    pub market_price: f64,
    pub bid: f64,
    pub ask: f64,
    pub right: u8,
    pub _pad: [u8; 7],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GreeksEngineSettingsC {
    pub risk_free_rate: f64,
    pub dividend_yield: f64,
    pub historical_volatility: f64,
    pub override_volatility: f64,
    pub tree_steps: u32,
    pub model: u8,
    pub vol_source: u8,
    pub implied_vol_mode: u8,
    pub day_count: u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GreeksRatePointC {
    pub tenor_years: f64,
    pub rate: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GreeksOutputC {
    pub theoretical_price: f64,
    pub implied_volatility: f64,
    pub historical_volatility: f64,
    pub volatility_used: f64,
    pub delta: f64,
    pub gamma: f64,
    pub theta: f64,
    pub vega: f64,
    pub rho: f64,
    pub vanna: f64,
    pub volga: f64,
    pub charm: f64,
    pub speed: f64,
    pub zomma: f64,
    pub color: f64,
    pub early_exercise_optimal: u8,
    pub status: u8,
    pub _pad: [u8; 6],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GreeksMarketTickC {
    pub tick_kind: u8, // 0 = Option, 1 = Underlying
    pub spot_mode: u8, // SpotTickMode
    pub _pad: [u8; 2],
    pub handle_id: u32,
    pub ts_ns: u64,
    pub f0: f64,
    pub f1: f64,
    pub f2: f64,
    pub f3: f64,
    pub f4: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GreeksTickEventC {
    pub contract_id: u32,
    pub quality: u8,
    pub _pad: [u8; 3],
    pub seq_no: u64,
    pub ts_ns: u64,
    pub mark_price: f64,
    pub output: GreeksOutputC,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GreeksSviParamsC {
    pub a: f64,
    pub b: f64,
    pub rho: f64,
    pub m: f64,
    pub sigma: f64,
    pub rmse_vol: f64,
    pub min_durrleman_g: f64,
    pub butterfly_arbitrage_free: u8,
    pub converged: u8,
    pub _pad: [u8; 6],
}

pub struct GreeksChainBookHandle {
    book: ChainBook,
}

#[inline]
fn map_right(v: u8) -> OptionRight {
    if v == 1 {
        OptionRight::Put
    } else {
        OptionRight::Call
    }
}

#[inline]
fn map_model(v: u8) -> PricingModel {
    match v {
        1 => PricingModel::CoxRossRubinstein,
        2 => PricingModel::LeisenReimer,
        3 => PricingModel::BjerksundStensland2002,
        _ => PricingModel::BlackScholesMerton,
    }
}

#[inline]
fn map_vol_source(v: u8) -> VolatilitySource {
    match v {
        1 => VolatilitySource::Historical,
        2 => VolatilitySource::InputOverride,
        _ => VolatilitySource::Implied,
    }
}

#[inline]
fn map_iv_mode(v: u8) -> ImpliedVolMode {
    match v {
        1 => ImpliedVolMode::LegacyGridDisplayOnly,
        2 => ImpliedVolMode::LegacyGridStrict,
        _ => ImpliedVolMode::Precise,
    }
}

#[inline]
fn map_day_count(v: u8) -> DayCountConvention {
    match v {
        1 => DayCountConvention::Act252,
        2 => DayCountConvention::IntradayMarketMinutes,
        _ => DayCountConvention::Act365,
    }
}

#[inline]
fn map_mark_policy(v: u8) -> MarkPricePolicy {
    match v {
        1 => MarkPricePolicy::Microprice,
        2 => MarkPricePolicy::WeightedMid,
        3 => MarkPricePolicy::Last,
        _ => MarkPricePolicy::Mid,
    }
}

#[inline]
fn map_spot_mode(v: u8) -> SpotTickMode {
    if v == 1 {
        SpotTickMode::ExactWarmReinvert
    } else {
        SpotTickMode::StickyVolFastReprice
    }
}

#[inline]
fn to_c_output(o: GreeksOutput) -> GreeksOutputC {
    GreeksOutputC {
        theoretical_price: o.theoretical_price,
        implied_volatility: o.implied_volatility,
        historical_volatility: o.historical_volatility,
        volatility_used: o.volatility_used,
        delta: o.delta,
        gamma: o.gamma,
        theta: o.theta,
        vega: o.vega,
        rho: o.rho,
        vanna: o.vanna,
        volga: o.volga,
        charm: o.charm,
        speed: o.speed,
        zomma: o.zomma,
        color: o.color,
        early_exercise_optimal: u8::from(o.early_exercise_optimal),
        status: o.status as u8,
        _pad: [0; 6],
    }
}

#[inline]
fn invalid_c_output() -> GreeksOutputC {
    to_c_output(GreeksOutput::from_raw(
        FullGreeks::invalid(ResultStatus::InvalidInput),
        f64::NAN,
        f64::NAN,
        f64::NAN,
        DayCountConvention::Act365,
        Some(ResultStatus::InvalidInput),
    ))
}

#[inline]
fn to_c_event(ev: GreeksTickEvent) -> GreeksTickEventC {
    GreeksTickEventC {
        contract_id: ev.contract.0,
        quality: ev.quality as u8,
        _pad: [0; 3],
        seq_no: ev.seq_no,
        ts_ns: ev.ts_ns,
        mark_price: ev.mark_price,
        output: to_c_output(ev.output),
    }
}

#[inline]
fn build_config(
    s: &GreeksEngineSettingsC,
    divs: &[DiscreteDividend],
) -> EngineConfig {
    EngineConfig {
        model: map_model(s.model),
        tree_steps: (s.tree_steps as usize).max(5),
        vol_source: map_vol_source(s.vol_source),
        implied_vol_mode: map_iv_mode(s.implied_vol_mode),
        day_count: map_day_count(s.day_count),
        dividend_yield: s.dividend_yield,
        historical_volatility: s.historical_volatility,
        override_volatility: if s.override_volatility.is_finite() && s.override_volatility >= 0.0 {
            Some(s.override_volatility)
        } else {
            None
        },
        discrete_dividends: divs.to_vec(),
    }
}

#[inline]
fn quote_from_c(q: &GreeksOptionQuoteC) -> OptionQuote {
    OptionQuote {
        symbol: String::new(),
        spot: q.spot,
        strike: q.strike,
        time_to_expiry_years: q.time_to_expiry_years,
        right: map_right(q.right),
        market_price: q.market_price,
        bid: q.bid.is_finite().then_some(q.bid),
        ask: q.ask.is_finite().then_some(q.ask),
    }
}

/// Evaluates a single option quote against flat rate & engine settings.
/// # Safety
/// `quote`, `settings`, and `out` must be valid aligned non-null pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn greeks_compute_single(
    quote: *const GreeksOptionQuoteC,
    settings: *const GreeksEngineSettingsC,
    divs: *const DiscreteDividend,
    div_count: usize,
    out: *mut GreeksOutputC,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        if quote.is_null() || settings.is_null() || out.is_null() {
            return -1;
        }
        let q_c = unsafe { &*quote };
        let s_c = unsafe { &*settings };
        let div_slice = if !divs.is_null() && div_count > 0 {
            unsafe { slice::from_raw_parts(divs, div_count) }
        } else {
            &[]
        };
        let cfg = build_config(s_c, div_slice);
        let rate_p = FlatRateProvider::new(s_c.risk_free_rate);
        let res = compute(&quote_from_c(q_c), &cfg, &rate_p, None);
        unsafe { *out = to_c_output(res) };
        0
    }))
    .unwrap_or(-2)
}

/// Evaluates a batch of option quotes across CPU cores with optional term-structure curve and dividends.
/// # Safety
/// `quotes` and `outputs` must point to at least `count` contiguous elements; `settings` non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn greeks_compute_chain_batch(
    quotes: *const GreeksOptionQuoteC,
    count: usize,
    settings: *const GreeksEngineSettingsC,
    rate_curve: *const GreeksRatePointC,
    rate_count: usize,
    divs: *const DiscreteDividend,
    div_count: usize,
    outputs: *mut GreeksOutputC,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        if settings.is_null() || (count > 0 && (quotes.is_null() || outputs.is_null())) {
            return -1;
        }
        if count == 0 {
            return 0;
        }
        let q_slice = unsafe { slice::from_raw_parts(quotes, count) };
        let out_slice = unsafe { slice::from_raw_parts_mut(outputs, count) };
        let s_c = unsafe { &*settings };
        let div_slice = if !divs.is_null() && div_count > 0 {
            unsafe { slice::from_raw_parts(divs, div_count) }
        } else {
            &[]
        };
        let cfg = build_config(s_c, div_slice);

        let rust_quotes: Vec<OptionQuote> = q_slice.iter().map(quote_from_c).collect();
        let results = if !rate_curve.is_null() && rate_count > 0 {
            let pts: Vec<RatePoint> = unsafe { slice::from_raw_parts(rate_curve, rate_count) }
                .iter()
                .map(|p| RatePoint {
                    tenor_years: p.tenor_years,
                    rate: p.rate,
                })
                .collect();
            match TermStructureRateProvider::new(pts, RateInterpolation::LinearRate) {
                Ok(provider) => compute_chain(&rust_quotes, &cfg, &provider),
                Err(_) => {
                    for o in out_slice.iter_mut() {
                        *o = invalid_c_output();
                    }
                    return -3;
                }
            }
        } else {
            let flat = FlatRateProvider::new(s_c.risk_free_rate);
            compute_chain(&rust_quotes, &cfg, &flat)
        };

        for (dst, src) in out_slice.iter_mut().zip(results.into_iter()) {
            *dst = to_c_output(src);
        }
        0
    }))
    .unwrap_or(-2)
}

/// Solves model-consistent Implied Volatility directly (`NaN` on arbitrage/invalid inputs).
#[unsafe(no_mangle)]
pub extern "C" fn greeks_solve_iv(
    market_price: f64,
    spot: f64,
    strike: f64,
    time_to_expiry_years: f64,
    rate: f64,
    dividend_yield: f64,
    right: u8,
    model: u8,
    tree_steps: u32,
) -> f64 {
    catch_unwind(|| {
        let r = map_right(right);
        let m = map_model(model);
        let res = if m == PricingModel::BlackScholesMerton {
            solve_european_iv(market_price, spot, strike, time_to_expiry_years, rate, dividend_yield, r, &[], None)
        } else {
            solve_american_iv(
                market_price,
                spot,
                strike,
                time_to_expiry_years,
                rate,
                dividend_yield,
                r,
                m,
                (tree_steps as usize).max(5),
                &[],
                None,
            )
        };
        match res {
            IvResult::Solved(v) | IvResult::NearIntrinsic(v) => v,
            _ => f64::NAN,
        }
    })
    .unwrap_or(f64::NAN)
}

/// Fits Gatheral raw SVI parameters to a slice of strikes and market IVs.
/// # Safety
/// `strikes` and `ivs` must have length `count`; `out` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn greeks_fit_svi(
    strikes: *const f64,
    ivs: *const f64,
    count: usize,
    forward: f64,
    time_to_expiry_years: f64,
    out: *mut GreeksSviParamsC,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        if strikes.is_null() || ivs.is_null() || out.is_null() || count < 3 {
            return -1;
        }
        let k_slice = unsafe { slice::from_raw_parts(strikes, count) };
        let iv_slice = unsafe { slice::from_raw_parts(ivs, count) };
        match fit_svi_slice(k_slice, iv_slice, forward, time_to_expiry_years) {
            Some(rep) => {
                unsafe {
                    *out = GreeksSviParamsC {
                        a: rep.params.a,
                        b: rep.params.b,
                        rho: rep.params.rho,
                        m: rep.params.m,
                        sigma: rep.params.sigma,
                        rmse_vol: rep.params.rmse_vol,
                        min_durrleman_g: rep.params.min_durrleman_g,
                        butterfly_arbitrage_free: u8::from(rep.params.butterfly_arbitrage_free),
                        converged: 1,
                        _pad: [0; 6],
                    };
                }
                0
            }
            None => {
                unsafe {
                    *out = GreeksSviParamsC {
                        a: f64::NAN,
                        b: f64::NAN,
                        rho: f64::NAN,
                        m: f64::NAN,
                        sigma: f64::NAN,
                        rmse_vol: f64::NAN,
                        min_durrleman_g: f64::NAN,
                        butterfly_arbitrage_free: 0,
                        converged: 0,
                        _pad: [0; 6],
                    };
                }
                -4
            }
        }
    }))
    .unwrap_or(-2)
}

/// Allocates a stateful `ChainBook` for zero-allocation tick-by-tick market data streaming.
#[unsafe(no_mangle)]
pub extern "C" fn greeks_chain_book_new(
    model: u8,
    tree_steps: u32,
    day_count: u8,
    mark_policy: u8,
) -> *mut GreeksChainBookHandle {
    catch_unwind(|| {
        let book = ChainBook::new(
            map_model(model),
            (tree_steps as usize).max(5),
            map_day_count(day_count),
            map_mark_policy(mark_policy),
        );
        Box::into_raw(Box::new(GreeksChainBookHandle { book }))
    })
    .unwrap_or(std::ptr::null_mut())
}

/// Frees a `ChainBook` previously allocated with `greeks_chain_book_new`.
/// # Safety
/// `handle` must come from `greeks_chain_book_new` and not have been freed already.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn greeks_chain_book_free(handle: *mut GreeksChainBookHandle) {
    if !handle.is_null() {
        let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
            drop(Box::from_raw(handle));
        }));
    }
}

/// Registers an underlying on `ChainBook`, returning `UnderlyingId` (`u32::MAX` on error).
/// # Safety
/// `handle` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn greeks_chain_book_register_underlying(
    handle: *mut GreeksChainBookHandle,
    initial_spot: f64,
    dividend_yield: f64,
    historical_volatility: f64,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() {
            return u32::MAX;
        }
        let h = unsafe { &mut *handle };
        h.book
            .register_underlying(initial_spot, dividend_yield, historical_volatility)
            .0
    }))
    .unwrap_or(u32::MAX)
}

/// Registers an option contract on `ChainBook`, returning `ContractId` (`u32::MAX` on error).
/// # Safety
/// `handle` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn greeks_chain_book_register_contract(
    handle: *mut GreeksChainBookHandle,
    underlying_id: u32,
    strike: f64,
    time_to_expiry_years: f64,
    right: u8,
    risk_free_rate: f64,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() {
            return u32::MAX;
        }
        let h = unsafe { &mut *handle };
        let rp = FlatRateProvider::new(risk_free_rate);
        h.book
            .register_contract(
                UnderlyingId(underlying_id),
                strike,
                time_to_expiry_years,
                map_right(right),
                &rp,
            )
            .0
    }))
    .unwrap_or(u32::MAX)
}

/// Hot-path single option tick callback (zero heap allocations).
/// # Safety
/// `handle` and `out_event` must be valid non-null pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn greeks_chain_book_on_option_tick(
    handle: *mut GreeksChainBookHandle,
    contract_id: u32,
    bid: f64,
    ask: f64,
    bid_size: f64,
    ask_size: f64,
    last: f64,
    ts_ns: u64,
    out_event: *mut GreeksTickEventC,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() || out_event.is_null() {
            return -1;
        }
        let h = unsafe { &mut *handle };
        let ev = h.book.on_option_tick(
            ContractId(contract_id),
            bid,
            ask,
            bid_size,
            ask_size,
            last,
            ts_ns,
        );
        unsafe { *out_event = to_c_event(ev) };
        0
    }))
    .unwrap_or(-2)
}

/// Hot-path underlying spot tick callback across all contracts of `underlying_id`.
/// Returns number of events written into `out_events` (`< 0` on error).
/// # Safety
/// `handle` and `out_events` (capacity `max_events`) must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn greeks_chain_book_on_underlying_tick(
    handle: *mut GreeksChainBookHandle,
    underlying_id: u32,
    spot: f64,
    ts_ns: u64,
    spot_mode: u8,
    out_events: *mut GreeksTickEventC,
    max_events: usize,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() || (max_events > 0 && out_events.is_null()) {
            return -1;
        }
        let h = unsafe { &mut *handle };
        let mut scratch = vec![
            GreeksTickEvent {
                contract: ContractId(0),
                seq_no: 0,
                ts_ns: 0,
                mark_price: 0.0,
                quality: greeks_core::QuoteQuality::Valid,
                output: GreeksOutput::from_raw(
                    FullGreeks::invalid(ResultStatus::NotConverged),
                    f64::NAN,
                    f64::NAN,
                    f64::NAN,
                    DayCountConvention::Act365,
                    None,
                ),
            };
            max_events
        ];
        let count = h.book.on_underlying_tick(
            UnderlyingId(underlying_id),
            spot,
            ts_ns,
            map_spot_mode(spot_mode),
            &mut scratch,
        );
        let out_slice = unsafe { slice::from_raw_parts_mut(out_events, count) };
        for i in 0..count {
            out_slice[i] = to_c_event(scratch[i]);
        }
        count as i32
    }))
    .unwrap_or(-2)
}

/// Processes a burst of mixed option/underlying ticks into caller buffer `out_events`.
/// Returns number of events written (`< 0` on error).
/// # Safety
/// `ticks` must contain `tick_count` elements; `out_events` must have capacity `max_events`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn greeks_chain_book_ingest_batch(
    handle: *mut GreeksChainBookHandle,
    ticks: *const GreeksMarketTickC,
    tick_count: usize,
    out_events: *mut GreeksTickEventC,
    max_events: usize,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() || (tick_count > 0 && ticks.is_null()) || (max_events > 0 && out_events.is_null()) {
            return -1;
        }
        let h = unsafe { &mut *handle };
        let c_ticks = unsafe { slice::from_raw_parts(ticks, tick_count) };
        let mut written = 0usize;
        let out_slice = unsafe { slice::from_raw_parts_mut(out_events, max_events) };

        for ct in c_ticks {
            if written >= max_events {
                break;
            }
            if ct.tick_kind == 0 {
                let ev = h.book.on_option_tick(
                    ContractId(ct.handle_id),
                    ct.f0,
                    ct.f1,
                    ct.f2,
                    ct.f3,
                    ct.f4,
                    ct.ts_ns,
                );
                out_slice[written] = to_c_event(ev);
                written += 1;
            } else {
                // Reprice contracts into remaining output slice directly
                let rem = max_events - written;
                let n = {
                    let mut tmp = vec![
                        GreeksTickEvent {
                            contract: ContractId(0),
                            seq_no: 0,
                            ts_ns: 0,
                            mark_price: 0.0,
                            quality: greeks_core::QuoteQuality::Valid,
                            output: GreeksOutput::from_raw(
                                FullGreeks::invalid(ResultStatus::NotConverged),
                                f64::NAN,
                                f64::NAN,
                                f64::NAN,
                                DayCountConvention::Act365,
                                None,
                            ),
                        };
                        rem
                    ];
                    let cnt = h.book.on_underlying_tick(
                        UnderlyingId(ct.handle_id),
                        ct.f0,
                        ct.ts_ns,
                        map_spot_mode(ct.spot_mode),
                        &mut tmp,
                    );
                    for i in 0..cnt {
                        out_slice[written + i] = to_c_event(tmp[i]);
                    }
                    cnt
                };
                written += n;
            }
        }
        written as i32
    }))
    .unwrap_or(-2)
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GreeksEntitlementPolicyC {
    pub capability_mask: u32,
    pub max_legs: u16,
    pub tier: u8,
    pub _pad0: u8,
}

#[unsafe(no_mangle)]
pub extern "C" fn greeks_policy_preset(tier: u8) -> GreeksEntitlementPolicyC {
    let pol = match tier {
        0 => GreeksEntitlementPolicy::dma_basic(),
        1 => GreeksEntitlementPolicy::electronic_cob(),
        _ => GreeksEntitlementPolicy::floor_institutional(),
    };
    GreeksEntitlementPolicyC {
        capability_mask: pol.greeks_mask,
        max_legs: match tier {
            0 => 4,
            1 => 16,
            _ => 1000,
        },
        tier: pol.tier as u8,
        _pad0: 0,
    }
}

/// Evaluates a single option quote under an OMS RBAC entitlement policy (returns -4 on denial).
/// # Safety
/// `quote`, `settings`, `out`, and optional `divs`/`policy` pointers must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn greeks_compute_single_with_policy(
    quote: *const GreeksOptionQuoteC,
    settings: *const GreeksEngineSettingsC,
    divs: *const DiscreteDividend,
    div_count: usize,
    policy: *const GreeksEntitlementPolicyC,
    out: *mut GreeksOutputC,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        if quote.is_null() || settings.is_null() || out.is_null() || (div_count > 0 && divs.is_null()) {
            return -1;
        }
        let q_c = unsafe { &*quote };
        let s_c = unsafe { &*settings };
        let div_slice = if div_count == 0 {
            &[]
        } else {
            unsafe { slice::from_raw_parts(divs, div_count) }
        };
        let pol = if policy.is_null() {
            GreeksEntitlementPolicy::floor_institutional()
        } else {
            let pc = unsafe { *policy };
            GreeksEntitlementPolicy {
                tier: match pc.tier {
                    0 => GreeksSeatTier::DmaBasic,
                    1 => GreeksSeatTier::ElectronicCob,
                    2 => GreeksSeatTier::FloorInstitutional,
                    _ => GreeksSeatTier::Custom,
                },
                greeks_mask: pc.capability_mask,
                greeks_capabilities: Vec::new(),
            }
        };

        let cfg = build_config(s_c, div_slice);
        let q = quote_from_c(q_c);
        let rp = FlatRateProvider::new(s_c.risk_free_rate);
        match compute_with_policy(&q, &cfg, &rp, None, &pol) {
            Ok(res) => {
                unsafe { *out = to_c_output(res) };
                0
            }
            Err(_) => -4,
        }
    }))
    .unwrap_or(-2)
}
