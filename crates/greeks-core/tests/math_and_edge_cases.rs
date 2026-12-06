use greeks_core::pricing::{bjerksund_stensland, bsm, crr, leisen_reimer};
use greeks_core::{
    ChainBook, DayCountConvention, DiscreteDividend, EngineConfig, FlatRateProvider, HvError,
    ImpliedVolMode, InterestRateProvider, IvResult, MarkPricePolicy, MarketTick, OhlcBar,
    OptionInputs, OptionQuote, OptionRight, PricingModel, ProviderError, QuoteQuality,
    RateInterpolation, RatePoint, ResultStatus, SpotTickMode, StrategyLegSpec,
    TermStructureRateProvider, bivariate_norm_cdf, check_calendar_arbitrage, close_to_close,
    compute, compute_chain, compute_convergence_profile, compute_scenario_grid, fit_svi_slice,
    garman_klass, norm_cdf, norm_pdf, parkinson, snap_to_legacy_grid, solve_american_iv,
    solve_european_iv, yang_zhang,
};

#[test]
fn test_norm_cdf_precision_and_negative_tail() {
    assert!((norm_cdf(0.0) - 0.5).abs() < 1e-15);
    for x in [-10.0, -8.5, -5.0, -1.96, -0.5, 0.5, 1.96, 5.0, 8.5, 10.0] {
        assert!(
            (norm_cdf(x) + norm_cdf(-x) - 1.0).abs() < 1e-15,
            "symmetry broken at x={x}"
        );
    }
    // Bug #1 fix: deep negative tail must never underflow to 0.0
    let c85 = norm_cdf(-8.5);
    assert!(c85 > 9.4e-18 && c85 < 9.6e-18, "norm_cdf(-8.5)={c85}");
    let c10 = norm_cdf(-10.0);
    assert!(c10 > 7.5e-24 && c10 < 7.8e-24, "norm_cdf(-10.0)={c10}");
    assert!((norm_pdf(0.0) - 0.3989422804014327).abs() < 1e-15);
    assert!(norm_cdf(f64::INFINITY) == 1.0);
    assert!(norm_cdf(f64::NEG_INFINITY) == 0.0);
    assert!(norm_cdf(f64::NAN).is_nan());
}

#[test]
fn test_bivariate_norm_cdf_properties() {
    // Independent (rho = 0)
    assert!((bivariate_norm_cdf(0.5, -0.3, 0.0) - norm_cdf(0.5) * norm_cdf(-0.3)).abs() < 1e-14);
    // Perfect positive correlation (rho = 1)
    assert!((bivariate_norm_cdf(0.5, -0.3, 1.0) - norm_cdf(-0.3)).abs() < 1e-14);
    // Orthant P(X <= 0, Y <= 0) = 0.25 + asin(rho)/(2*pi)
    for rho in [-0.8_f64, -0.5, 0.0, 0.5, 0.8] {
        let expected = 0.25 + rho.asin() / (2.0 * std::f64::consts::PI);
        let got = bivariate_norm_cdf(0.0, 0.0, rho);
        assert!(
            (got - expected).abs() < 1e-12,
            "rho={rho}: got={got}, expected={expected}"
        );
    }
}

#[test]
fn test_bsm_hull_worked_example() {
    let call = bsm::price(
        &OptionInputs {
            spot: 42.0,
            strike: 40.0,
            time_to_expiry: 0.5,
            risk_free_rate: 0.10,
            dividend_yield: 0.0,
            volatility: 0.20,
            right: OptionRight::Call,
        },
        &[],
    );
    let put = bsm::price(
        &OptionInputs {
            spot: 42.0,
            strike: 40.0,
            time_to_expiry: 0.5,
            risk_free_rate: 0.10,
            dividend_yield: 0.0,
            volatility: 0.20,
            right: OptionRight::Put,
        },
        &[],
    );
    assert!((call.theoretical_price - 4.7594).abs() < 5e-4);
    assert!((put.theoretical_price - 0.80859).abs() < 5e-4);
    assert!((call.delta - 0.7791).abs() < 5e-4);
    assert_eq!(call.status, ResultStatus::Ok);
}

#[test]
fn test_bsm_put_call_parity_with_and_without_dividends() {
    let cases = [
        (100.0, 100.0, 1.0, 0.05, 0.02, 0.25, vec![]),
        (120.0, 90.0, 0.25, 0.03, 0.00, 0.40, vec![]),
        (50.0, 75.0, 2.0, -0.01, 0.05, 0.15, vec![]),
        (
            185.0,
            180.0,
            0.5,
            0.045,
            0.0,
            0.28,
            vec![
                DiscreteDividend {
                    time_years: 0.12,
                    amount: 0.25,
                },
                DiscreteDividend {
                    time_years: 0.37,
                    amount: 0.25,
                },
            ],
        ),
    ];
    for (s, k, t, r, q, sig, divs) in cases {
        let c = bsm::price(
            &OptionInputs {
                spot: s,
                strike: k,
                time_to_expiry: t,
                risk_free_rate: r,
                dividend_yield: q,
                volatility: sig,
                right: OptionRight::Call,
            },
            &divs,
        );
        let p = bsm::price(
            &OptionInputs {
                spot: s,
                strike: k,
                time_to_expiry: t,
                risk_free_rate: r,
                dividend_yield: q,
                volatility: sig,
                right: OptionRight::Put,
            },
            &divs,
        );
        let pv_divs = greeks_core::pv_discrete_dividends(&divs, t, r);
        let rhs = (s - pv_divs) * (-q * t).exp() - k * (-r * t).exp();
        assert!(
            ((c.theoretical_price - p.theoretical_price) - rhs).abs() < 1e-10,
            "parity failed for S={s}, K={k}"
        );
    }
}

#[test]
fn test_bsm_all_11_analytical_greeks_vs_finite_difference() {
    let cases = [
        (100.0, 105.0, 1.0, 0.05, 0.02, 0.25, OptionRight::Call),
        (100.0, 105.0, 1.0, 0.05, 0.02, 0.25, OptionRight::Put),
        (110.0, 95.0, 0.35, -0.005, 0.015, 0.32, OptionRight::Call),
        (85.0, 100.0, 0.15, 0.04, 0.03, 0.45, OptionRight::Put),
    ];
    for (s, k, t, r, q, sig, right) in cases {
        let g = bsm::price(
            &OptionInputs {
                spot: s,
                strike: k,
                time_to_expiry: t,
                risk_free_rate: r,
                dividend_yield: q,
                volatility: sig,
                right,
            },
            &[],
        );
        let px = |ss: f64, tt: f64, rr: f64, ssig: f64| {
            bsm::theoretical_price(ss, k, tt, rr, q, ssig, right, &[])
        };
        let full = |ss: f64, tt: f64, ssig: f64| {
            bsm::price(
                &OptionInputs {
                    spot: ss,
                    strike: k,
                    time_to_expiry: tt,
                    risk_free_rate: r,
                    dividend_yield: q,
                    volatility: ssig,
                    right,
                },
                &[],
            )
        };

        let hs = s * 1e-4;
        let hsig = 1e-5;
        let hr = 1e-5;
        let ht = 1e-5;

        let fd_delta = (px(s + hs, t, r, sig) - px(s - hs, t, r, sig)) / (2.0 * hs);
        let fd_gamma =
            (px(s + hs, t, r, sig) - 2.0 * px(s, t, r, sig) + px(s - hs, t, r, sig)) / (hs * hs);
        let fd_vega = (px(s, t, r, sig + hsig) - px(s, t, r, sig - hsig)) / (2.0 * hsig);
        let fd_rho = (px(s, t, r + hr, sig) - px(s, t, r - hr, sig)) / (2.0 * hr);
        let fd_theta = -(px(s, t + ht, r, sig) - px(s, t - ht, r, sig)) / (2.0 * ht);

        let fd_vanna = (full(s, t, sig + hsig).delta - full(s, t, sig - hsig).delta) / (2.0 * hsig);
        let fd_volga = (full(s, t, sig + hsig).vega - full(s, t, sig - hsig).vega) / (2.0 * hsig);
        let fd_charm = -(full(s, t + ht, sig).delta - full(s, t - ht, sig).delta) / (2.0 * ht);
        let fd_speed = (full(s + hs, t, sig).gamma - full(s - hs, t, sig).gamma) / (2.0 * hs);
        let fd_zomma = (full(s, t, sig + hsig).gamma - full(s, t, sig - hsig).gamma) / (2.0 * hsig);
        let fd_color = -(full(s, t + ht, sig).gamma - full(s, t - ht, sig).gamma) / (2.0 * ht);

        assert!((g.delta - fd_delta).abs() < 1e-6, "delta: {} vs {fd_delta}", g.delta);
        assert!((g.gamma - fd_gamma).abs() < 1e-6, "gamma: {} vs {fd_gamma}", g.gamma);
        assert!((g.vega - fd_vega).abs() < 1e-5, "vega: {} vs {fd_vega}", g.vega);
        assert!((g.rho - fd_rho).abs() < 1e-5, "rho: {} vs {fd_rho}", g.rho);
        assert!((g.theta - fd_theta).abs() < 1e-5, "theta: {} vs {fd_theta}", g.theta);
        assert!((g.vanna - fd_vanna).abs() < 1e-5, "vanna: {} vs {fd_vanna}", g.vanna);
        assert!((g.volga - fd_volga).abs() < 1e-4, "volga: {} vs {fd_volga}", g.volga);
        assert!((g.charm - fd_charm).abs() < 1e-5, "charm: {} vs {fd_charm}", g.charm);
        assert!((g.speed - fd_speed).abs() < 1e-6, "speed: {} vs {fd_speed}", g.speed);
        assert!((g.zomma - fd_zomma).abs() < 1e-5, "zomma: {} vs {fd_zomma}", g.zomma);
        assert!((g.color - fd_color).abs() < 1e-4, "color: {} vs {fd_color}", g.color);
    }
}

#[test]
fn test_edge_cases_expiry_pin_zero_vol_and_invalid_inputs() {
    // 1. At expiry ATM pinned: S == K, T == 0 -> AtExpiryPinned, delta = +/-0.5
    let pin_call = bsm::price(
        &OptionInputs {
            spot: 100.0,
            strike: 100.0,
            time_to_expiry: 0.0,
            risk_free_rate: 0.05,
            dividend_yield: 0.0,
            volatility: 0.25,
            right: OptionRight::Call,
        },
        &[],
    );
    assert_eq!(pin_call.status, ResultStatus::AtExpiryPinned);
    assert!((pin_call.delta - 0.5).abs() < 1e-12);
    assert_eq!(pin_call.theoretical_price, 0.0);

    let pin_put = bsm::price(
        &OptionInputs {
            spot: 100.0,
            strike: 100.0,
            time_to_expiry: 0.0,
            risk_free_rate: 0.05,
            dividend_yield: 0.0,
            volatility: 0.25,
            right: OptionRight::Put,
        },
        &[],
    );
    assert_eq!(pin_put.status, ResultStatus::AtExpiryPinned);
    assert!((pin_put.delta + 0.5).abs() < 1e-12);

    // 2. Zero-volatility before expiry: discounted forward intrinsic (NOT undiscounted!)
    let zero_vol = bsm::price(
        &OptionInputs {
            spot: 100.0,
            strike: 90.0,
            time_to_expiry: 1.0,
            risk_free_rate: 0.06,
            dividend_yield: 0.02,
            volatility: 0.0,
            right: OptionRight::Call,
        },
        &[],
    );
    assert_eq!(zero_vol.status, ResultStatus::ZeroVolatilityDeterministic);
    let expected_fwd = 100.0 * (-0.02_f64).exp() - 90.0 * (-0.06_f64).exp();
    assert!((zero_vol.theoretical_price - expected_fwd).abs() < 1e-12);
    assert!((zero_vol.delta - (-0.02_f64).exp()).abs() < 1e-12);

    // 3. Invalid inputs (S <= 0, K <= 0, T = NaN, Inf) return InvalidInput cleanly
    for bad in [
        OptionInputs { spot: -10.0, strike: 100.0, time_to_expiry: 0.5, risk_free_rate: 0.05, dividend_yield: 0.0, volatility: 0.2, right: OptionRight::Call },
        OptionInputs { spot: 100.0, strike: 0.0, time_to_expiry: 0.5, risk_free_rate: 0.05, dividend_yield: 0.0, volatility: 0.2, right: OptionRight::Call },
        OptionInputs { spot: 100.0, strike: 100.0, time_to_expiry: f64::NAN, risk_free_rate: 0.05, dividend_yield: 0.0, volatility: 0.2, right: OptionRight::Call },
        OptionInputs { spot: 100.0, strike: 100.0, time_to_expiry: 0.5, risk_free_rate: f64::INFINITY, dividend_yield: 0.0, volatility: 0.2, right: OptionRight::Call },
        OptionInputs { spot: 100.0, strike: 100.0, time_to_expiry: 0.5, risk_free_rate: 0.05, dividend_yield: 0.0, volatility: -0.1, right: OptionRight::Call },
    ] {
        let g = bsm::price(&bad, &[]);
        assert_eq!(g.status, ResultStatus::InvalidInput);
        assert!(g.theoretical_price.is_nan());
    }
}

#[test]
fn test_crr_low_vol_vega_and_high_rate_drift_guard() {
    // Bug #4 fix: sigma <= 0.01 must NOT produce negative sigma - VegaBump in CRR
    let low_vol = crr::price(
        &OptionInputs {
            spot: 100.0,
            strike: 100.0,
            time_to_expiry: 0.5,
            risk_free_rate: 0.05,
            dividend_yield: 0.0,
            volatility: 0.005, // previously broke sigma - 0.01 = -0.005!
            right: OptionRight::Call,
        },
        100,
        true,
        &[],
    );
    assert_eq!(low_vol.status, ResultStatus::Ok);
    assert!(low_vol.vega.is_finite() && low_vol.vega >= 0.0, "vega={}", low_vol.vega);

    // Bug #5 fix: large |r - q| * sqrt(dt) > sigma must trigger drift-safe step guard and valid price
    let high_drift = crr::price(
        &OptionInputs {
            spot: 100.0,
            strike: 100.0,
            time_to_expiry: 2.0,
            risk_free_rate: 0.25,
            dividend_yield: 0.0,
            volatility: 0.08,
            right: OptionRight::Put,
        },
        15,
        true,
        &[],
    );
    assert_eq!(high_drift.status, ResultStatus::Ok);
    assert!(high_drift.theoretical_price > 0.0 && high_drift.theoretical_price < 100.0);
}

#[test]
fn test_leisen_reimer_and_bjerksund_stensland_vs_trees() {
    let eur_inputs = OptionInputs {
        spot: 100.0,
        strike: 100.0,
        time_to_expiry: 1.0,
        risk_free_rate: 0.05,
        dividend_yield: 0.02,
        volatility: 0.25,
        right: OptionRight::Call,
    };
    let bsm_g = bsm::price(&eur_inputs, &[]);
    let lr_eur = leisen_reimer::price(&eur_inputs, 101, false, &[]);
    let crr_eur = crr::price(&eur_inputs, 101, false, &[]);
    assert!((lr_eur.theoretical_price - bsm_g.theoretical_price).abs() < 1e-3);
    assert!((lr_eur.theoretical_price - bsm_g.theoretical_price).abs() <= (crr_eur.theoretical_price - bsm_g.theoretical_price).abs());
    assert!((lr_eur.delta - bsm_g.delta).abs() < 1e-3);
    assert!((lr_eur.gamma - bsm_g.gamma).abs() < 2e-3);
    assert!((lr_eur.vega - bsm_g.vega).abs() < 5e-2);
    assert!((lr_eur.theta - bsm_g.theta).abs() < 5e-2);

    // American Put: BS2002 vs Leisen-Reimer 501-step tree
    let amer_put = OptionInputs {
        spot: 100.0,
        strike: 110.0,
        time_to_expiry: 0.75,
        risk_free_rate: 0.06,
        dividend_yield: 0.01,
        volatility: 0.30,
        right: OptionRight::Put,
    };
    let bs2 = bjerksund_stensland::price(&amer_put, &[]);
    let lr501 = leisen_reimer::price(&amer_put, 501, true, &[]);
    let eur_put = bsm::price(&amer_put, &[]);
    assert!(bs2.theoretical_price > eur_put.theoretical_price);
    assert!(
        (bs2.theoretical_price - lr501.theoretical_price).abs() < 0.05,
        "BS2002={} vs LR501={}",
        bs2.theoretical_price,
        lr501.theoretical_price
    );
    assert!((bs2.delta - lr501.delta).abs() < 0.01);
    assert!((bs2.gamma - lr501.gamma).abs() < 0.005);

    // American Call with dividend yield q > 0 vs European Call
    let amer_call_div = OptionInputs {
        spot: 125.0,
        strike: 100.0,
        time_to_expiry: 1.0,
        risk_free_rate: 0.03,
        dividend_yield: 0.08,
        volatility: 0.25,
        right: OptionRight::Call,
    };
    let bs2_c = bjerksund_stensland::price(&amer_call_div, &[]);
    let lr_c = leisen_reimer::price(&amer_call_div, 401, true, &[]);
    let eur_c = bsm::price(&amer_call_div, &[]);
    assert!(lr_c.theoretical_price > eur_c.theoretical_price + 0.1);
    assert!((bs2_c.theoretical_price - lr_c.theoretical_price).abs() < 0.05);
}

#[test]
fn test_discrete_cash_dividend_early_call_exercise() {
    // Deep ITM call with large ex-dividend shortly before expiry: American call MUST exceed European call
    // and flag early exercise opportunity when intrinsic >= continuation.
    let divs = vec![DiscreteDividend {
        time_years: 0.04,
        amount: 4.50,
    }];
    let call_in = OptionInputs {
        spot: 120.0,
        strike: 90.0,
        time_to_expiry: 0.25,
        risk_free_rate: 0.04,
        dividend_yield: 0.0,
        volatility: 0.20,
        right: OptionRight::Call,
    };
    let eur = bsm::price(&call_in, &divs);
    let amer = leisen_reimer::price(&call_in, 151, true, &divs);
    assert!(
        amer.theoretical_price > eur.theoretical_price + 3.0,
        "amer={} eur={}",
        amer.theoretical_price,
        eur.theoretical_price
    );
    // Ex-dividend is 14.6 days in the future: hold until ex-div, do not exercise today at t=0.
    assert!(!amer.early_exercise_optimal);

    // Imminent ex-dividend (tomorrow, t_div <= dt): immediate early exercise IS optimal today!
    let imminent = vec![DiscreteDividend {
        time_years: 0.001,
        amount: 4.50,
    }];
    let amer_imminent = leisen_reimer::price(&call_in, 151, true, &imminent);
    assert!(amer_imminent.early_exercise_optimal);
}

#[test]
fn test_iv_solver_precision_intrinsic_boundary_and_american_speed() {
    // 1. Round-trip across regimes including deep OTM
    let cases = [
        (100.0, 105.0, 0.75, 0.04, 0.01, 0.30, OptionRight::Call),
        (100.0, 95.0, 0.50, 0.05, 0.00, 0.22, OptionRight::Put),
        (100.0, 150.0, 0.15, 0.03, 0.00, 0.65, OptionRight::Call),
        (100.0, 60.0, 0.05, 0.04, 0.01, 0.80, OptionRight::Put),
    ];
    for (s, k, t, r, q, sig, right) in cases {
        let p = bsm::theoretical_price(s, k, t, r, q, sig, right, &[]);
        let iv = solve_european_iv(p, s, k, t, r, q, right, &[], None);
        match iv {
            IvResult::Solved(v) => assert!((v - sig).abs() < 1e-8, "got {v} vs {sig}"),
            other => panic!("expected Solved, got {other:?}"),
        }
    }

    // 2. Bug #7 fix: quote right at discounted lower bound must return NearIntrinsic, NOT NaN
    let lower_call = (100.0 - 80.0 * (-0.05_f64).exp()).max(0.0);
    let near = solve_european_iv(lower_call, 100.0, 80.0, 1.0, 0.05, 0.0, OptionRight::Call, &[], None);
    assert!(matches!(near, IvResult::NearIntrinsic(_)));

    // 3. Arbitrage violations
    assert_eq!(
        solve_european_iv(10.0, 100.0, 80.0, 1.0, 0.0, 0.0, OptionRight::Call, &[], None),
        IvResult::ArbitrageViolation
    );
    assert_eq!(
        solve_european_iv(105.0, 100.0, 80.0, 1.0, 0.0, 0.0, OptionRight::Call, &[], None),
        IvResult::ArbitrageViolation
    );

    // 4. American IV round-trip on Leisen-Reimer & BS2002
    let p_lr = leisen_reimer::tree_price_only(100.0, 110.0, 0.5, 0.05, 0.01, 0.34, OptionRight::Put, true, 101, &[]);
    let iv_lr = solve_american_iv(
        p_lr,
        100.0,
        110.0,
        0.5,
        0.05,
        0.01,
        OptionRight::Put,
        PricingModel::LeisenReimer,
        101,
        &[],
        None,
    );
    match iv_lr {
        IvResult::Solved(v) => assert!((v - 0.34).abs() < 1e-5, "LR IV={v}"),
        other => panic!("expected Solved LR IV, got {other:?}"),
    }
}

#[test]
fn test_engine_facade_modes_and_hv_fallback_fix() {
    let rate_p = TermStructureRateProvider::new(
        vec![
            RatePoint { tenor_years: 0.25, rate: 0.05 },
            RatePoint { tenor_years: 0.25, rate: 0.052 }, // duplicate tenor safe!
            RatePoint { tenor_years: 1.0, rate: 0.048 },
        ],
        RateInterpolation::LinearRate,
    )
    .unwrap();
    assert!((rate_p.get_rate(0.25) - 0.052).abs() < 1e-12);
    assert!((rate_p.get_rate(0.625) - 0.050).abs() < 1e-12);

    assert!(matches!(
        TermStructureRateProvider::new(vec![], RateInterpolation::LinearRate),
        Err(ProviderError::EmptyRateCurve)
    ));

    // Bug #2 & #3 fix: Precise is default (does NOT snap Binomial IV to 8.75% grid),
    // and HV fallback explicitly sets volatility_used = HV + FallbackToHistorical status!
    let cfg_precise = EngineConfig {
        model: PricingModel::LeisenReimer,
        tree_steps: 101,
        historical_volatility: 0.28,
        ..EngineConfig::default()
    };
    let arb_quote = OptionQuote {
        symbol: "TEST".into(),
        spot: 100.0,
        strike: 120.0,
        time_to_expiry_years: 0.5,
        right: OptionRight::Put,
        market_price: 15.0, // intrinsic is 20 -> arbitrage violation -> triggers HV fallback
        bid: Some(14.9),
        ask: Some(15.1),
    };
    let out = compute(&arb_quote, &cfg_precise, &rate_p, None);
    assert_eq!(out.status, ResultStatus::FallbackToHistorical);
    assert!(out.implied_volatility.is_nan());
    assert!((out.volatility_used - 0.28).abs() < 1e-12);

    // LegacyGridDisplayOnly snaps displayed IV without corrupting TheoreticalPrice!
    let mkt = leisen_reimer::tree_price_only(100.0, 100.0, 0.25, 0.052, 0.0, 0.30, OptionRight::Call, true, 101, &[]);
    let q_valid = OptionQuote {
        symbol: "TEST".into(),
        spot: 100.0,
        strike: 100.0,
        time_to_expiry_years: 0.25,
        right: OptionRight::Call,
        market_price: mkt,
        bid: None,
        ask: None,
    };
    let out_disp = compute(
        &q_valid,
        &EngineConfig {
            implied_vol_mode: ImpliedVolMode::LegacyGridDisplayOnly,
            ..cfg_precise
        },
        &rate_p,
        None,
    );
    assert!((out_disp.implied_volatility - snap_to_legacy_grid(0.30)).abs() < 1e-9);
    assert!((out_disp.theoretical_price - mkt).abs() < 1e-4);
    assert!((out_disp.volatility_used - 0.30).abs() < 1e-4);
}

#[test]
fn test_svi_fit_and_arbitrage_detection() {
    let f: f64 = 500.0;
    let t: f64 = 30.0 / 365.0;
    let strikes: [f64; 9] = [440.0, 460.0, 480.0, 490.0, 500.0, 510.0, 520.0, 540.0, 560.0];
    // Realistic equity skew smile generated from true SVI params
    let true_a = 0.002;
    let true_b = 0.045;
    let true_rho = -0.45;
    let true_m = 0.01;
    let true_sig = 0.08;
    let ivs: Vec<f64> = strikes
        .iter()
        .map(|&k| {
            let log_k = (k / f).ln();
            let dk = log_k - true_m;
            let w = true_a + true_b * (true_rho * dk + (dk * dk + true_sig * true_sig).sqrt());
            (w / t).sqrt()
        })
        .collect();

    let report = fit_svi_slice(&strikes, &ivs, f, t).expect("SVI should fit");
    assert!(report.params.rmse_vol < 1e-3, "rmse={}", report.params.rmse_vol);
    assert!(report.params.butterfly_arbitrage_free);

    // Calendar check against longer expiry
    let far_ivs: Vec<f64> = ivs.iter().map(|v| v * 1.05).collect();
    let far_report = fit_svi_slice(&strikes, &far_ivs, f, 90.0 / 365.0).unwrap();
    let ks: Vec<f64> = strikes.iter().map(|&k| (k / f).ln()).collect();
    let (cal_ok, _) = check_calendar_arbitrage(&report.params, &far_report.params, &ks);
    assert!(cal_ok);
}

#[test]
fn test_historical_volatility_estimators_and_guards() {
    let closes = [100.0, 102.0, 101.0, 104.0, 103.5, 106.0, 105.0, 108.0];
    let hv_cc = close_to_close(&closes, 252.0).unwrap();
    assert!(hv_cc > 0.10 && hv_cc < 0.60);

    let bars = [
        OhlcBar { open: 100.0, high: 103.0, low: 99.0, close: 102.0 },
        OhlcBar { open: 102.5, high: 104.0, low: 100.5, close: 101.0 },
        OhlcBar { open: 101.2, high: 105.0, low: 101.0, close: 104.0 },
        OhlcBar { open: 103.8, high: 105.5, low: 102.0, close: 103.5 },
        OhlcBar { open: 104.0, high: 107.0, low: 103.0, close: 106.0 },
    ];
    assert!(parkinson(&bars, 252.0).unwrap() > 0.0);
    assert!(garman_klass(&bars, 252.0).unwrap() > 0.0);
    assert!(yang_zhang(&bars, 252.0).unwrap() > 0.0);

    // Corrupt OHLC bar (high < low) caught explicitly
    let bad = [OhlcBar { open: 100.0, high: 95.0, low: 99.0, close: 100.0 }];
    assert_eq!(parkinson(&bad, 252.0), Err(HvError::InvalidPriceBar(0)));
}

#[test]
fn test_chain_book_unthrottled_tick_streaming_invariants() {
    let rates = FlatRateProvider::new(0.05);
    let mut book = ChainBook::new(
        PricingModel::BlackScholesMerton,
        101,
        DayCountConvention::Act365,
        MarkPricePolicy::Mid,
    );
    let spy = book.register_underlying(500.0, 0.013, 0.18);
    let cid_call = book.register_contract(spy, 505.0, 30.0 / 365.0, OptionRight::Call, &rates);
    let cid_put = book.register_contract(spy, 495.0, 30.0 / 365.0, OptionRight::Put, &rates);

    let true_p = bsm::theoretical_price(500.0, 505.0, 30.0 / 365.0, 0.05, 0.013, 0.22, OptionRight::Call, &[]);
    let ev1 = book.on_option_tick(cid_call, true_p - 0.05, true_p + 0.05, 100.0, 100.0, true_p, 1_000);
    assert_eq!(ev1.quality, QuoteQuality::Valid);
    assert_eq!(ev1.seq_no, 1);
    assert!((ev1.output.implied_volatility - 0.22).abs() < 1e-8);

    // Crossed quote flagged explicitly
    let ev_cross = book.on_option_tick(cid_put, 5.20, 5.00, 10.0, 10.0, 5.10, 2_000);
    assert_eq!(ev_cross.quality, QuoteQuality::CrossedOrLocked);
    assert_eq!(ev_cross.seq_no, 2);

    // Underlying spot shock batch reprice + mixed ingest_tick_batch
    let mut out_buf = [ev1; 8];
    let n = book.on_underlying_tick(spy, 502.5, 3_000, SpotTickMode::StickyVolFastReprice, &mut out_buf);
    assert_eq!(n, 2);
    assert_eq!(out_buf[0].seq_no, 3);
    assert_eq!(out_buf[1].seq_no, 4);
    assert!((out_buf[0].output.implied_volatility - 0.22).abs() < 1e-8);

    let ticks = [
        MarketTick::Option {
            contract: cid_call,
            bid: true_p + 1.05,
            ask: true_p + 1.15,
            bid_size: 50.0,
            ask_size: 50.0,
            last: true_p + 1.10,
            ts_ns: 4_000,
        },
        MarketTick::Underlying {
            underlying: spy,
            spot: 503.0,
            ts_ns: 5_000,
            mode: SpotTickMode::ExactWarmReinvert,
        },
    ];
    let written = book.ingest_tick_batch(&ticks, &mut out_buf);
    assert_eq!(written, 3);
    assert_eq!(book.seq_no(), 7);
}

#[test]
fn test_chain_batch_convergence_and_scenario_grid() {
    let rates = FlatRateProvider::new(0.05);
    let cfg = EngineConfig::default();
    let quotes: Vec<OptionQuote> = (0..20)
        .map(|i| {
            let k = 80.0 + i as f64 * 2.0;
            let mkt = bsm::theoretical_price(100.0, k, 0.25, 0.05, 0.0, 0.24, OptionRight::Call, &[]);
            OptionQuote {
                symbol: "SPY".into(),
                spot: 100.0,
                strike: k,
                time_to_expiry_years: 0.25,
                right: OptionRight::Call,
                market_price: mkt,
                bid: Some(mkt - 0.05),
                ask: Some(mkt + 0.05),
            }
        })
        .collect();

    let chain = compute_chain(&quotes, &cfg, &rates);
    assert_eq!(chain.len(), 20);
    for out in chain {
        assert_eq!(out.status, ResultStatus::Ok);
        assert!((out.implied_volatility - 0.24).abs() < 1e-8);
    }

    let conv = compute_convergence_profile(
        &OptionInputs {
            spot: 100.0,
            strike: 100.0,
            time_to_expiry: 0.5,
            risk_free_rate: 0.05,
            dividend_yield: 0.0,
            volatility: 0.25,
            right: OptionRight::Call,
        },
        false,
        &[],
        &[11, 25, 51, 101],
    );
    assert_eq!(conv.len(), 4);
    assert!((conv[3].leisen_reimer_price - conv[3].bsm_price).abs() < 1e-3);

    let legs = [StrategyLegSpec {
        spot: 100.0,
        strike: 100.0,
        time_to_expiry_years: 0.25,
        right: OptionRight::Call,
        quantity: 10,
        multiplier: 100.0,
        entry_price: 5.0,
        base_volatility: 0.25,
        dividend_yield: 0.0,
    }];
    let grid = compute_scenario_grid(
        &legs,
        &[-0.05, 0.0, 0.05],
        &[-0.05, 0.0, 0.05],
        0.0,
        PricingModel::BlackScholesMerton,
        101,
        DayCountConvention::Act365,
        &rates,
        &[],
    );
    assert_eq!(grid.len(), 9);
    assert!(grid[8].pnl > grid[0].pnl);
}
