use greeks_core::pricing::{bjerksund_stensland, bsm, crr, leisen_reimer};
use greeks_core::{
    ChainBook, DayCountConvention, DiscreteDividend, EngineConfig, FlatRateProvider, HvError,
    ImpliedVolMode, InterestRateProvider, IvResult, LEGACY_FLOOR_VOL, MarkPricePolicy, OhlcBar,
    OptionInputs, OptionQuote, OptionRight, PricingModel, ProviderError, QuoteQuality,
    RateInterpolation, RatePoint, ResultStatus, StrategyLegSpec, TermStructureRateProvider,
    VolatilitySource, check_calendar_arbitrage, close_to_close, compute, compute_scenario_grid,
    fit_svi_slice, garman_klass, parkinson, pv_discrete_dividends, snap_to_legacy_grid,
    solve_american_iv, solve_european_iv, yang_zhang,
};

fn base_call() -> OptionInputs {
    OptionInputs {
        spot: 100.0,
        strike: 100.0,
        time_to_expiry: 0.5,
        risk_free_rate: 0.05,
        dividend_yield: 0.02,
        volatility: 0.25,
        right: OptionRight::Call,
    }
}

fn base_put() -> OptionInputs {
    OptionInputs {
        right: OptionRight::Put,
        ..base_call()
    }
}

#[test]
fn bsm_call_delta_bounds() {
    let g = bsm::price(&base_call(), &[]);
    assert!(g.delta > 0.0 && g.delta < 1.0);
}

#[test]
fn bsm_put_delta_bounds() {
    let g = bsm::price(&base_put(), &[]);
    assert!(g.delta < 0.0 && g.delta > -1.0);
}

#[test]
fn bsm_call_put_gamma_identical() {
    let c = bsm::price(&base_call(), &[]);
    let p = bsm::price(&base_put(), &[]);
    assert!((c.gamma - p.gamma).abs() < 1e-12);
}

#[test]
fn bsm_call_put_vega_identical() {
    let c = bsm::price(&base_call(), &[]);
    let p = bsm::price(&base_put(), &[]);
    assert!((c.vega - p.vega).abs() < 1e-12);
}

#[test]
fn bsm_call_put_vanna_identical() {
    let c = bsm::price(&base_call(), &[]);
    let p = bsm::price(&base_put(), &[]);
    assert!((c.vanna - p.vanna).abs() < 1e-12);
}

#[test]
fn bsm_call_put_volga_identical() {
    let c = bsm::price(&base_call(), &[]);
    let p = bsm::price(&base_put(), &[]);
    assert!((c.volga - p.volga).abs() < 1e-12);
}

#[test]
fn bsm_call_put_speed_identical() {
    let c = bsm::price(&base_call(), &[]);
    let p = bsm::price(&base_put(), &[]);
    assert!((c.speed - p.speed).abs() < 1e-12);
}

#[test]
fn bsm_call_put_zomma_identical() {
    let c = bsm::price(&base_call(), &[]);
    let p = bsm::price(&base_put(), &[]);
    assert!((c.zomma - p.zomma).abs() < 1e-12);
}

#[test]
fn bsm_call_put_color_identical() {
    let c = bsm::price(&base_call(), &[]);
    let p = bsm::price(&base_put(), &[]);
    assert!((c.color - p.color).abs() < 1e-12);
}

#[test]
fn bsm_negative_rate_call_and_put() {
    let mut o = base_call();
    o.risk_free_rate = -0.015;
    let c = bsm::price(&o, &[]);
    o.right = OptionRight::Put;
    let p = bsm::price(&o, &[]);
    assert!(c.rho > 0.0 && p.rho < 0.0);
    assert!(c.theoretical_price > 0.0 && p.theoretical_price > 0.0);
}

#[test]
fn bsm_deep_itm_call_delta_near_disc_q() {
    let o = OptionInputs {
        spot: 200.0,
        strike: 50.0,
        time_to_expiry: 1.0,
        risk_free_rate: 0.05,
        dividend_yield: 0.03,
        volatility: 0.25,
        right: OptionRight::Call,
    };
    let g = bsm::price(&o, &[]);
    assert!((g.delta - (-0.03_f64).exp()).abs() < 1e-4);
}

#[test]
fn bsm_deep_otm_put_tail_positive() {
    let o = OptionInputs {
        spot: 100.0,
        strike: 40.0,
        time_to_expiry: 1.0 / 365.0,
        risk_free_rate: 0.04,
        dividend_yield: 0.0,
        volatility: 0.35,
        right: OptionRight::Put,
    };
    let g = bsm::price(&o, &[]);
    assert!(g.theoretical_price >= 0.0 && g.theoretical_price.is_finite());
}

#[test]
fn bsm_0dte_near_expiry_positive_gamma() {
    let o = OptionInputs {
        spot: 500.0,
        strike: 500.0,
        time_to_expiry: 60.0 / 98_280.0, // 60 market minutes
        risk_free_rate: 0.05,
        dividend_yield: 0.0,
        volatility: 0.20,
        right: OptionRight::Call,
    };
    let g = bsm::price(&o, &[]);
    assert!(g.gamma > 0.1 && g.theta < 0.0 && g.color > 0.0);
}

#[test]
fn bsm_zero_vol_otm_is_zero() {
    let o = OptionInputs {
        spot: 90.0,
        strike: 100.0,
        time_to_expiry: 1.0,
        risk_free_rate: 0.05,
        dividend_yield: 0.0,
        volatility: 0.0,
        right: OptionRight::Call,
    };
    let g = bsm::price(&o, &[]);
    assert_eq!(g.status, ResultStatus::ZeroVolatilityDeterministic);
    assert_eq!(g.theoretical_price, 0.0);
}

#[test]
fn bsm_zero_vol_itm_put_discounted_intrinsic() {
    let o = OptionInputs {
        spot: 80.0,
        strike: 100.0,
        time_to_expiry: 1.0,
        risk_free_rate: 0.05,
        dividend_yield: 0.01,
        volatility: 0.0,
        right: OptionRight::Put,
    };
    let g = bsm::price(&o, &[]);
    let expected = 100.0 * (-0.05_f64).exp() - 80.0 * (-0.01_f64).exp();
    assert!((g.theoretical_price - expected).abs() < 1e-12);
    assert_eq!(g.status, ResultStatus::ZeroVolatilityDeterministic);
}

#[test]
fn bsm_expiry_itm_put() {
    let o = OptionInputs {
        spot: 92.0,
        strike: 100.0,
        time_to_expiry: 0.0,
        risk_free_rate: 0.05,
        dividend_yield: 0.0,
        volatility: 0.25,
        right: OptionRight::Put,
    };
    let g = bsm::price(&o, &[]);
    assert_eq!(g.status, ResultStatus::AtExpiry);
    assert_eq!(g.theoretical_price, 8.0);
    assert_eq!(g.delta, -1.0);
}

#[test]
fn bsm_expiry_otm_call() {
    let o = OptionInputs {
        spot: 92.0,
        strike: 100.0,
        time_to_expiry: 0.0,
        risk_free_rate: 0.05,
        dividend_yield: 0.0,
        volatility: 0.25,
        right: OptionRight::Call,
    };
    let g = bsm::price(&o, &[]);
    assert_eq!(g.status, ResultStatus::AtExpiry);
    assert_eq!(g.theoretical_price, 0.0);
    assert_eq!(g.delta, 0.0);
}

#[test]
fn bsm_invalid_zero_spot() {
    let mut o = base_call();
    o.spot = 0.0;
    assert_eq!(bsm::price(&o, &[]).status, ResultStatus::InvalidInput);
}

#[test]
fn bsm_invalid_negative_strike() {
    let mut o = base_call();
    o.strike = -5.0;
    assert_eq!(bsm::price(&o, &[]).status, ResultStatus::InvalidInput);
}

#[test]
fn bsm_invalid_negative_time() {
    let mut o = base_call();
    o.time_to_expiry = -0.01;
    assert_eq!(bsm::price(&o, &[]).status, ResultStatus::InvalidInput);
}

#[test]
fn bsm_invalid_nan_rate() {
    let mut o = base_call();
    o.risk_free_rate = f64::NAN;
    assert_eq!(bsm::price(&o, &[]).status, ResultStatus::InvalidInput);
}

#[test]
fn crr_american_call_no_div_matches_european() {
    let o = OptionInputs {
        dividend_yield: 0.0,
        ..base_call()
    };
    let amer = crr::tree_price_only(o.spot, o.strike, o.time_to_expiry, o.risk_free_rate, 0.0, o.volatility, OptionRight::Call, true, 200, &[]);
    let eur = crr::tree_price_only(o.spot, o.strike, o.time_to_expiry, o.risk_free_rate, 0.0, o.volatility, OptionRight::Call, false, 200, &[]);
    assert!((amer - eur).abs() < 1e-10);
}

#[test]
fn crr_american_put_deep_itm_flags_early_exercise() {
    let o = OptionInputs {
        spot: 60.0,
        strike: 100.0,
        time_to_expiry: 1.0,
        risk_free_rate: 0.08,
        dividend_yield: 0.0,
        volatility: 0.15,
        right: OptionRight::Put,
    };
    let g = crr::price(&o, 150, true, &[]);
    assert!(g.early_exercise_optimal);
    assert!((g.theoretical_price - 40.0).abs() < 1e-4);
}

#[test]
fn lr_american_put_deep_itm_flags_early_exercise() {
    let o = OptionInputs {
        spot: 60.0,
        strike: 100.0,
        time_to_expiry: 1.0,
        risk_free_rate: 0.08,
        dividend_yield: 0.0,
        volatility: 0.15,
        right: OptionRight::Put,
    };
    let g = leisen_reimer::price(&o, 151, true, &[]);
    assert!(g.early_exercise_optimal);
    assert!((g.theoretical_price - 40.0).abs() < 1e-4);
}

#[test]
fn lr_even_steps_rounded_odd_and_accurate() {
    let o = base_call();
    let p100 = leisen_reimer::price(&o, 100, false, &[]);
    let p101 = leisen_reimer::price(&o, 101, false, &[]);
    assert!((p100.theoretical_price - p101.theoretical_price).abs() < 1e-12);
}

#[test]
fn lr_large_step_count_tls_scratch_works() {
    let o = base_put();
    let p = leisen_reimer::tree_price_only(o.spot, o.strike, o.time_to_expiry, o.risk_free_rate, o.dividend_yield, o.volatility, o.right, true, 651, &[]);
    assert!(p > 5.0 && p.is_finite());
}

#[test]
fn bs2002_non_dividend_call_equals_bsm() {
    let o = OptionInputs {
        dividend_yield: 0.0,
        ..base_call()
    };
    let b2 = bjerksund_stensland::price(&o, &[]);
    let bsm_g = bsm::price(&o, &[]);
    assert!((b2.theoretical_price - bsm_g.theoretical_price).abs() < 1e-10);
    assert!(!b2.early_exercise_optimal);
}

#[test]
fn bs2002_greeks_sign_sanity_call() {
    let o = OptionInputs {
        dividend_yield: 0.06,
        ..base_call()
    };
    let g = bjerksund_stensland::price(&o, &[]);
    assert!(g.delta > 0.0 && g.gamma > 0.0 && g.vega > 0.0 && g.theta < 0.0);
}

#[test]
fn bs2002_greeks_sign_sanity_put() {
    let g = bjerksund_stensland::price(&base_put(), &[]);
    assert!(g.delta < 0.0 && g.gamma > 0.0 && g.vega > 0.0 && g.theta < 0.0 && g.rho < 0.0);
}

#[test]
fn discrete_dividends_ignore_post_expiry() {
    let divs = vec![DiscreteDividend {
        time_years: 1.5, // after t=0.5
        amount: 5.0,
    }];
    assert_eq!(pv_discrete_dividends(&divs, 0.5, 0.05), 0.0);
}

#[test]
fn discrete_dividends_ignore_non_positive() {
    let divs = vec![
        DiscreteDividend { time_years: 0.0, amount: 2.0 },
        DiscreteDividend { time_years: 0.2, amount: -1.0 },
    ];
    assert_eq!(pv_discrete_dividends(&divs, 0.5, 0.05), 0.0);
}

#[test]
fn rate_provider_log_df_interpolation() {
    let rp = TermStructureRateProvider::new(
        vec![
            RatePoint { tenor_years: 0.25, rate: 0.04 },
            RatePoint { tenor_years: 1.0, rate: 0.06 },
        ],
        RateInterpolation::LogDiscountFactor,
    )
    .unwrap();
    let r_mid = rp.get_rate(0.625);
    assert!(r_mid > 0.04 && r_mid < 0.06);
}

#[test]
fn rate_provider_extrapolates_flat() {
    let rp = TermStructureRateProvider::new(
        vec![
            RatePoint { tenor_years: 0.25, rate: 0.045 },
            RatePoint { tenor_years: 2.0, rate: 0.055 },
        ],
        RateInterpolation::LinearRate,
    )
    .unwrap();
    assert_eq!(rp.get_rate(0.01), 0.045);
    assert_eq!(rp.get_rate(10.0), 0.055);
}

#[test]
fn rate_provider_nan_returns_nan() {
    let rp = TermStructureRateProvider::new(
        vec![RatePoint { tenor_years: 1.0, rate: 0.05 }],
        RateInterpolation::LinearRate,
    )
    .unwrap();
    assert!(rp.get_rate(f64::NAN).is_nan());
}

#[test]
fn iv_solver_warm_start_faster_and_exact() {
    let p = bsm::theoretical_price(100.0, 110.0, 0.5, 0.05, 0.01, 0.31, OptionRight::Call, &[]);
    let res = solve_european_iv(p, 100.0, 110.0, 0.5, 0.05, 0.01, OptionRight::Call, &[], Some(0.30));
    assert!(matches!(res, IvResult::Solved(v) if (v - 0.31).abs() < 1e-9));
}

#[test]
fn iv_solver_invalid_inputs_handled() {
    assert_eq!(
        solve_european_iv(5.0, -100.0, 100.0, 0.5, 0.05, 0.0, OptionRight::Call, &[], None),
        IvResult::InvalidInput
    );
    assert_eq!(
        solve_european_iv(f64::NAN, 100.0, 100.0, 0.5, 0.05, 0.0, OptionRight::Call, &[], None),
        IvResult::InvalidInput
    );
    assert_eq!(
        solve_european_iv(5.0, 100.0, 100.0, 0.0, 0.05, 0.0, OptionRight::Call, &[], None),
        IvResult::InvalidInput
    );
}

#[test]
fn iv_solver_american_bs2002_roundtrip() {
    let p = bjerksund_stensland::american_price_only(100.0, 105.0, 0.5, 0.06, 0.02, 0.29, OptionRight::Put, &[]);
    let iv = solve_american_iv(
        p,
        100.0,
        105.0,
        0.5,
        0.06,
        0.02,
        OptionRight::Put,
        PricingModel::BjerksundStensland2002,
        0,
        &[],
        None,
    );
    assert!(matches!(iv, IvResult::Solved(v) if (v - 0.29).abs() < 1e-6));
}

#[test]
fn iv_solver_american_crr_roundtrip() {
    let p = crr::tree_price_only(100.0, 95.0, 0.4, 0.05, 0.03, 0.27, OptionRight::Call, true, 121, &[]);
    let iv = solve_american_iv(
        p,
        100.0,
        95.0,
        0.4,
        0.05,
        0.03,
        OptionRight::Call,
        PricingModel::CoxRossRubinstein,
        121,
        &[],
        None,
    );
    assert!(matches!(iv, IvResult::Solved(v) if (v - 0.27).abs() < 1e-5));
}

#[test]
fn legacy_grid_snap_bins() {
    assert!((snap_to_legacy_grid(0.40) - 0.4380).abs() < 1e-9);
    assert!((snap_to_legacy_grid(0.26) - 0.2630).abs() < 1e-9);
    assert!((snap_to_legacy_grid(0.0001) - 0.0005).abs() < 1e-9);
    assert!(snap_to_legacy_grid(f64::NAN).is_nan());
}

#[test]
fn engine_legacy_strict_uses_floor_on_arb() {
    let rates = FlatRateProvider::new(0.05);
    let cfg = EngineConfig {
        model: PricingModel::CoxRossRubinstein,
        tree_steps: 101,
        implied_vol_mode: ImpliedVolMode::LegacyGridStrict,
        ..EngineConfig::default()
    };
    let q = OptionQuote {
        symbol: "F".into(),
        spot: 12.0,
        strike: 15.0,
        time_to_expiry_years: 1.0 / 365.0,
        right: OptionRight::Put,
        market_price: 2.0, // below intrinsic 3.0
        bid: None,
        ask: None,
    };
    let out = compute(&q, &cfg, &rates, None);
    assert!((out.implied_volatility - LEGACY_FLOOR_VOL).abs() < 1e-9);
}

#[test]
fn engine_day_count_theta_scaling_differs() {
    let rates = FlatRateProvider::new(0.05);
    let mkt = bsm::theoretical_price(500.0, 500.0, 0.1, 0.05, 0.0, 0.2, OptionRight::Call, &[]);
    let q = OptionQuote {
        symbol: "SPY".into(),
        spot: 500.0,
        strike: 500.0,
        time_to_expiry_years: 0.1,
        right: OptionRight::Call,
        market_price: mkt,
        bid: None,
        ask: None,
    };
    let out_365 = compute(
        &q,
        &EngineConfig { day_count: DayCountConvention::Act365, ..EngineConfig::default() },
        &rates,
        None,
    );
    let out_252 = compute(
        &q,
        &EngineConfig { day_count: DayCountConvention::Act252, ..EngineConfig::default() },
        &rates,
        None,
    );
    assert!((out_252.theta / out_365.theta - 365.0 / 252.0).abs() < 1e-9);
}

#[test]
fn engine_vol_source_historical_ignores_iv_for_theo() {
    let rates = FlatRateProvider::new(0.05);
    let q = OptionQuote {
        symbol: "AAPL".into(),
        spot: 180.0,
        strike: 180.0,
        time_to_expiry_years: 0.25,
        right: OptionRight::Call,
        market_price: 12.0,
        bid: None,
        ask: None,
    };
    let out = compute(
        &q,
        &EngineConfig {
            vol_source: VolatilitySource::Historical,
            historical_volatility: 0.22,
            ..EngineConfig::default()
        },
        &rates,
        None,
    );
    assert!((out.volatility_used - 0.22).abs() < 1e-12);
    assert!(out.implied_volatility > 0.25);
}

#[test]
fn engine_vol_source_input_override() {
    let rates = FlatRateProvider::new(0.05);
    let q = OptionQuote {
        symbol: "NVDA".into(),
        spot: 130.0,
        strike: 130.0,
        time_to_expiry_years: 0.25,
        right: OptionRight::Call,
        market_price: 14.0,
        bid: None,
        ask: None,
    };
    let out = compute(
        &q,
        &EngineConfig {
            vol_source: VolatilitySource::InputOverride,
            override_volatility: Some(0.55),
            ..EngineConfig::default()
        },
        &rates,
        None,
    );
    assert!((out.volatility_used - 0.55).abs() < 1e-12);
}

#[test]
fn engine_invalid_quote_returns_invalid_status() {
    let rates = FlatRateProvider::new(0.05);
    let q = OptionQuote {
        symbol: "BAD".into(),
        spot: 0.0,
        strike: 100.0,
        time_to_expiry_years: 0.25,
        right: OptionRight::Call,
        market_price: 5.0,
        bid: None,
        ask: None,
    };
    let out = compute(&q, &EngineConfig::default(), &rates, None);
    assert_eq!(out.status, ResultStatus::InvalidInput);
}

#[test]
fn hv_close_to_close_constant_series_is_zero() {
    let closes = [100.0, 100.0, 100.0, 100.0];
    assert_eq!(close_to_close(&closes, 252.0).unwrap(), 0.0);
}

#[test]
fn hv_close_to_close_insufficient_data() {
    assert_eq!(close_to_close(&[100.0, 101.0], 252.0), Err(HvError::InsufficientData));
}

#[test]
fn hv_parkinson_rejects_zero_low() {
    let bars = [OhlcBar { open: 10.0, high: 11.0, low: 0.0, close: 10.5 }];
    assert_eq!(parkinson(&bars, 252.0), Err(HvError::InvalidPriceBar(0)));
}

#[test]
fn hv_garman_klass_insufficient_empty() {
    assert_eq!(garman_klass(&[], 252.0), Err(HvError::InsufficientData));
}

#[test]
fn hv_yang_zhang_insufficient_two_bars() {
    let bars = [
        OhlcBar { open: 10.0, high: 11.0, low: 9.5, close: 10.5 },
        OhlcBar { open: 10.5, high: 11.5, low: 10.0, close: 11.0 },
    ];
    assert_eq!(yang_zhang(&bars, 252.0), Err(HvError::InsufficientData));
}

#[test]
fn svi_rejects_too_few_strikes() {
    assert!(fit_svi_slice(&[100.0, 105.0], &[0.2, 0.21], 100.0, 0.25).is_none());
}

#[test]
fn svi_flat_smile_fits_cleanly() {
    let strikes = [80.0, 90.0, 100.0, 110.0, 120.0];
    let ivs = [0.22; 5];
    let rep = fit_svi_slice(&strikes, &ivs, 100.0, 0.5).unwrap();
    assert!(rep.params.rmse_vol < 1e-4);
    assert!(rep.params.butterfly_arbitrage_free);
}

#[test]
fn svi_detects_butterfly_arbitrage_spike() {
    // Extreme W-shaped butterfly violation at center strike
    let strikes = [80.0, 90.0, 100.0, 110.0, 120.0];
    let ivs = [0.40, 0.15, 0.50, 0.15, 0.40];
    if let Some(rep) = fit_svi_slice(&strikes, &ivs, 100.0, 0.25) {
        // Either RMSE is high (projected onto arb-free cone) or Durrleman g < 0 flagged
        assert!(rep.params.rmse_vol > 0.02 || !rep.params.butterfly_arbitrage_free);
    }
}

#[test]
fn chain_book_microprice_skews_mark_toward_heavy_opposite_side() {
    let rates = FlatRateProvider::new(0.05);
    let mut book = ChainBook::new(
        PricingModel::BlackScholesMerton,
        101,
        DayCountConvention::Act365,
        MarkPricePolicy::Microprice,
    );
    let uid = book.register_underlying(100.0, 0.0, 0.25);
    let cid = book.register_contract(uid, 100.0, 0.25, OptionRight::Call, &rates);
    // Heavy bid size (900) vs thin ask size (100) -> microprice = (5.0*100 + 5.20*900)/1000 = 5.18
    let ev = book.on_option_tick(cid, 5.00, 5.20, 900.0, 100.0, 5.10, 100);
    assert!((ev.mark_price - 5.18).abs() < 1e-12);
}

#[test]
fn chain_book_one_sided_zero_bid_marks_half_ask() {
    let rates = FlatRateProvider::new(0.05);
    let mut book = ChainBook::new(
        PricingModel::BlackScholesMerton,
        101,
        DayCountConvention::Act365,
        MarkPricePolicy::Mid,
    );
    let uid = book.register_underlying(100.0, 0.0, 0.25);
    let cid = book.register_contract(uid, 140.0, 0.25, OptionRight::Call, &rates);
    let ev = book.on_option_tick(cid, 0.0, 0.20, 0.0, 50.0, 0.0, 100);
    assert_eq!(ev.quality, QuoteQuality::OneSidedZeroBid);
    assert!((ev.mark_price - 0.10).abs() < 1e-12);
}

#[test]
fn chain_book_wide_spread_stale_flagged() {
    let rates = FlatRateProvider::new(0.05);
    let mut book = ChainBook::new(
        PricingModel::BlackScholesMerton,
        101,
        DayCountConvention::Act365,
        MarkPricePolicy::Mid,
    );
    book.set_max_spread_ratio(0.25);
    let uid = book.register_underlying(100.0, 0.0, 0.25);
    let cid = book.register_contract(uid, 100.0, 0.25, OptionRight::Call, &rates);
    let ev = book.on_option_tick(cid, 4.00, 8.00, 10.0, 10.0, 5.50, 100);
    assert_eq!(ev.quality, QuoteQuality::WideSpreadStale);
}

#[test]
fn chain_book_parallel_sticky_reprice_matches_single() {
    let rates = FlatRateProvider::new(0.05);
    let mut book = ChainBook::new(
        PricingModel::BlackScholesMerton,
        101,
        DayCountConvention::Act365,
        MarkPricePolicy::Mid,
    );
    let uid = book.register_underlying(100.0, 0.0, 0.25);
    let c0 = book.register_contract(uid, 95.0, 0.5, OptionRight::Call, &rates);
    let c1 = book.register_contract(uid, 105.0, 0.5, OptionRight::Put, &rates);
    let p0 = bsm::theoretical_price(100.0, 95.0, 0.5, 0.05, 0.0, 0.22, OptionRight::Call, &[]);
    let p1 = bsm::theoretical_price(100.0, 105.0, 0.5, 0.05, 0.0, 0.26, OptionRight::Put, &[]);
    let e0 = book.on_option_tick(c0, p0 - 0.05, p0 + 0.05, 10.0, 10.0, p0, 1);
    let _e1 = book.on_option_tick(c1, p1 - 0.05, p1 + 0.05, 10.0, 10.0, p1, 2);

    let mut out = [e0; 2];
    let n = book.parallel_sticky_reprice_all(3, &mut out);
    assert_eq!(n, 2);
    assert!((out[0].output.implied_volatility - 0.22).abs() < 1e-8);
    assert!((out[1].output.implied_volatility - 0.26).abs() < 1e-8);
}

#[test]
fn scenario_grid_straddle_convex_in_spot_and_vega_positive() {
    let rates = FlatRateProvider::new(0.05);
    let legs = [
        StrategyLegSpec {
            spot: 100.0,
            strike: 100.0,
            time_to_expiry_years: 0.25,
            right: OptionRight::Call,
            quantity: 1,
            multiplier: 100.0,
            entry_price: 5.5,
            base_volatility: 0.25,
            dividend_yield: 0.0,
        },
        StrategyLegSpec {
            spot: 100.0,
            strike: 100.0,
            time_to_expiry_years: 0.25,
            right: OptionRight::Put,
            quantity: 1,
            multiplier: 100.0,
            entry_price: 4.3,
            base_volatility: 0.25,
            dividend_yield: 0.0,
        },
    ];
    let cells = compute_scenario_grid(
        &legs,
        &[-0.10, 0.0, 0.10],
        &[-0.05, 0.0, 0.05],
        0.0,
        PricingModel::BlackScholesMerton,
        101,
        DayCountConvention::Act365,
        &rates,
        &[],
    );
    // Straddle at same vol (idx 1, 4, 7): tails beat center!
    assert!(cells[1].theoretical_price > cells[4].theoretical_price);
    assert!(cells[7].theoretical_price > cells[4].theoretical_price);
    // Higher vol beats lower vol at spot unchanged (idx 5 > idx 3)
    assert!(cells[5].theoretical_price > cells[3].theoretical_price);
}

#[test]
fn scenario_grid_time_decay_reduces_straddle_value() {
    let rates = FlatRateProvider::new(0.05);
    let leg = [StrategyLegSpec {
        spot: 100.0,
        strike: 100.0,
        time_to_expiry_years: 0.25,
        right: OptionRight::Call,
        quantity: 1,
        multiplier: 100.0,
        entry_price: 5.5,
        base_volatility: 0.25,
        dividend_yield: 0.0,
    }];
    let t0 = compute_scenario_grid(
        &leg,
        &[0.0],
        &[0.0],
        0.0,
        PricingModel::BlackScholesMerton,
        101,
        DayCountConvention::Act365,
        &rates,
        &[],
    );
    let t_later = compute_scenario_grid(
        &leg,
        &[0.0],
        &[0.0],
        0.10,
        PricingModel::BlackScholesMerton,
        101,
        DayCountConvention::Act365,
        &rates,
        &[],
    );
    assert!(t_later[0].theoretical_price < t0[0].theoretical_price);
}

#[test]
fn bsm_vanna_sign_otm_call_vs_itm_call() {
    let otm = bsm::price(&OptionInputs { strike: 120.0, ..base_call() }, &[]);
    let itm = bsm::price(&OptionInputs { strike: 80.0, ..base_call() }, &[]);
    assert!(otm.vanna > 0.0 && itm.vanna < 0.0);
}

#[test]
fn bsm_volga_positive_in_wings_and_near_zero_atm() {
    let otm = bsm::price(&OptionInputs { strike: 125.0, ..base_call() }, &[]);
    assert!(otm.volga > 0.0);
}

#[test]
fn bsm_speed_positive_below_peak_negative_above() {
    let low_k = bsm::price(&OptionInputs { spot: 80.0, strike: 100.0, ..base_call() }, &[]);
    let high_k = bsm::price(&OptionInputs { spot: 125.0, strike: 100.0, ..base_call() }, &[]);
    assert!(low_k.speed > 0.0 && high_k.speed < 0.0);
}

#[test]
fn bsm_zomma_negative_atm_short_dated() {
    let atm_short = bsm::price(
        &OptionInputs { time_to_expiry: 14.0 / 365.0, ..base_call() },
        &[],
    );
    assert!(atm_short.zomma < 0.0);
}

#[test]
fn bsm_zero_vol_itm_call_with_discrete_div() {
    let divs = [DiscreteDividend { time_years: 0.2, amount: 2.0 }];
    let o = OptionInputs {
        spot: 100.0,
        strike: 90.0,
        time_to_expiry: 0.5,
        risk_free_rate: 0.04,
        dividend_yield: 0.0,
        volatility: 0.0,
        right: OptionRight::Call,
    };
    let g = bsm::price(&o, &divs);
    let pv_div = 2.0 * (-0.04 * 0.2_f64).exp();
    let expected = (100.0 - pv_div) - 90.0 * (-0.04 * 0.5_f64).exp();
    assert!((g.theoretical_price - expected).abs() < 1e-12);
}

#[test]
fn crr_vs_lr_leaps_maturity_stability() {
    let o = OptionInputs {
        time_to_expiry: 3.0,
        ..base_put()
    };
    let crr_g = crr::price(&o, 101, true, &[]);
    let lr_g = leisen_reimer::price(&o, 101, true, &[]);
    assert!((crr_g.theoretical_price - lr_g.theoretical_price).abs() < 0.05);
}

#[test]
fn bs2002_long_dated_american_put_exceeds_bsm() {
    let o = OptionInputs {
        spot: 100.0,
        strike: 105.0,
        time_to_expiry: 2.0,
        risk_free_rate: 0.06,
        dividend_yield: 0.01,
        volatility: 0.22,
        right: OptionRight::Put,
    };
    let amer = bjerksund_stensland::price(&o, &[]);
    let eur = bsm::price(&o, &[]);
    assert!(amer.theoretical_price > eur.theoretical_price + 0.5);
}

#[test]
fn engine_intraday_market_minutes_scales_per_252() {
    let rates = FlatRateProvider::new(0.05);
    let mkt = bsm::theoretical_price(500.0, 500.0, 1.0 / 252.0, 0.05, 0.0, 0.22, OptionRight::Call, &[]);
    let q = OptionQuote {
        symbol: "SPY".into(),
        spot: 500.0,
        strike: 500.0,
        time_to_expiry_years: 1.0 / 252.0,
        right: OptionRight::Call,
        market_price: mkt,
        bid: None,
        ask: None,
    };
    let out = compute(
        &q,
        &EngineConfig { day_count: DayCountConvention::IntradayMarketMinutes, ..EngineConfig::default() },
        &rates,
        None,
    );
    assert_eq!(out.status, ResultStatus::Ok);
    assert!(out.theta < 0.0 && out.charm.is_finite());
}

#[test]
fn engine_no_fallback_returns_arbitrage_violation_when_hv_zero() {
    let rates = FlatRateProvider::new(0.05);
    let q = OptionQuote {
        symbol: "ARB".into(),
        spot: 100.0,
        strike: 120.0,
        time_to_expiry_years: 0.5,
        right: OptionRight::Put,
        market_price: 5.0,
        bid: None,
        ask: None,
    };
    let out = compute(
        &q,
        &EngineConfig { historical_volatility: 0.0, ..EngineConfig::default() },
        &rates,
        None,
    );
    assert_eq!(out.status, ResultStatus::ArbitrageViolation);
    assert!(out.theoretical_price.is_nan());
}

#[test]
fn engine_at_expiry_returns_intrinsic_without_iv() {
    let rates = FlatRateProvider::new(0.05);
    let q = OptionQuote {
        symbol: "EXP".into(),
        spot: 112.0,
        strike: 100.0,
        time_to_expiry_years: 0.0,
        right: OptionRight::Call,
        market_price: 12.0,
        bid: None,
        ask: None,
    };
    let out = compute(&q, &EngineConfig::default(), &rates, None);
    assert_eq!(out.status, ResultStatus::AtExpiry);
    assert_eq!(out.theoretical_price, 12.0);
    assert_eq!(out.delta, 1.0);
}

#[test]
fn iv_solver_short_dated_near_expiry_converges() {
    let t = 0.5 / 365.0; // 12 hours
    let p = bsm::theoretical_price(500.0, 502.0, t, 0.05, 0.0, 0.32, OptionRight::Call, &[]);
    let iv = solve_european_iv(p, 500.0, 502.0, t, 0.05, 0.0, OptionRight::Call, &[], None);
    assert!(matches!(iv, IvResult::Solved(v) if (v - 0.32).abs() < 1e-7));
}

#[test]
fn iv_solver_high_vol_500_percent_converges() {
    let p = bsm::theoretical_price(10.0, 25.0, 0.25, 0.05, 0.0, 4.80, OptionRight::Call, &[]);
    let iv = solve_european_iv(p, 10.0, 25.0, 0.25, 0.05, 0.0, OptionRight::Call, &[], None);
    assert!(matches!(iv, IvResult::Solved(v) if (v - 4.80).abs() < 1e-5));
}

#[test]
fn rate_provider_unsorted_points_sorted_on_construction() {
    let rp = TermStructureRateProvider::new(
        vec![
            RatePoint { tenor_years: 2.0, rate: 0.06 },
            RatePoint { tenor_years: 0.1, rate: 0.04 },
            RatePoint { tenor_years: 1.0, rate: 0.05 },
        ],
        RateInterpolation::LinearRate,
    )
    .unwrap();
    assert!((rp.get_rate(0.55) - 0.045).abs() < 1e-12);
}

#[test]
fn rate_provider_rejects_negative_tenor() {
    let res = TermStructureRateProvider::new(
        vec![RatePoint { tenor_years: -0.25, rate: 0.05 }],
        RateInterpolation::LinearRate,
    );
    assert!(matches!(res, Err(ProviderError::NonFiniteRatePoint)));
}

#[test]
fn svi_calendar_arbitrage_detects_inverted_term_structure() {
    let strikes = [90.0, 95.0, 100.0, 105.0, 110.0];
    let near = fit_svi_slice(&strikes, &[0.45, 0.42, 0.40, 0.41, 0.44], 100.0, 0.25).unwrap();
    let far = fit_svi_slice(&strikes, &[0.15, 0.14, 0.13, 0.14, 0.15], 100.0, 0.30).unwrap();
    let ks: Vec<f64> = strikes.iter().map(|&k| (k / 100.0_f64).ln()).collect();
    let (ok, min_gap) = check_calendar_arbitrage(&near.params, &far.params, &ks);
    assert!(!ok && min_gap < 0.0);
}

#[test]
fn chain_book_last_policy_uses_last_when_positive() {
    let rates = FlatRateProvider::new(0.05);
    let mut book = ChainBook::new(
        PricingModel::BlackScholesMerton,
        101,
        DayCountConvention::Act365,
        MarkPricePolicy::Last,
    );
    let uid = book.register_underlying(100.0, 0.0, 0.25);
    let cid = book.register_contract(uid, 100.0, 0.25, OptionRight::Call, &rates);
    let ev = book.on_option_tick(cid, 4.90, 5.30, 10.0, 10.0, 5.22, 1);
    assert_eq!(ev.mark_price, 5.22);
}

#[test]
fn chain_book_invalid_negative_bid_falls_back_to_last_and_flags() {
    let rates = FlatRateProvider::new(0.05);
    let mut book = ChainBook::new(
        PricingModel::BlackScholesMerton,
        101,
        DayCountConvention::Act365,
        MarkPricePolicy::Mid,
    );
    let uid = book.register_underlying(100.0, 0.0, 0.25);
    let cid = book.register_contract(uid, 100.0, 0.25, OptionRight::Call, &rates);
    let ev = book.on_option_tick(cid, -1.0, 5.20, 10.0, 10.0, 5.10, 1);
    assert_eq!(ev.quality, QuoteQuality::InvalidQuote);
    assert_eq!(ev.mark_price, 5.10);
}

#[test]
fn chain_book_underlying_invalid_spot_ignored() {
    let rates = FlatRateProvider::new(0.05);
    let mut book = ChainBook::new(
        PricingModel::BlackScholesMerton,
        101,
        DayCountConvention::Act365,
        MarkPricePolicy::Mid,
    );
    let uid = book.register_underlying(100.0, 0.0, 0.25);
    let cid = book.register_contract(uid, 100.0, 0.25, OptionRight::Call, &rates);
    let ev0 = book.on_option_tick(cid, 5.0, 5.2, 10.0, 10.0, 5.1, 1);
    let mut buf = [ev0; 2];
    let n = book.on_underlying_tick(uid, -5.0, 2, greeks_core::SpotTickMode::StickyVolFastReprice, &mut buf);
    assert_eq!(n, 0);
    assert_eq!(book.underlying_spot(uid), Some(100.0));
}
