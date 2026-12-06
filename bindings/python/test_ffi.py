"""Comprehensive FFI ABI, accuracy, and throughput verification for libgreeks_ffi."""

from __future__ import annotations

import ctypes
import math
import time

from greeks_engine import (
    ChainBook,
    DayCountConvention,
    GreeksDiscreteDividendC,
    GreeksEngineSettingsC,
    GreeksEntitlementPolicyC,
    GreeksMarketTickC,
    GreeksOptionQuoteC,
    GreeksOutputC,
    GreeksRatePointC,
    GreeksSviParamsC,
    GreeksTickEventC,
    MarkPricePolicy,
    OptionRight,
    PricingModel,
    QuoteQuality,
    ResultStatus,
    SpotTickMode,
    VolatilitySource,
    compute_chain,
    compute_single,
    compute_single_with_policy,
    fit_svi,
    policy_preset,
    solve_iv,
)


def test_abi_struct_sizes() -> None:
    assert ctypes.sizeof(GreeksOptionQuoteC) == 56
    assert ctypes.sizeof(GreeksEngineSettingsC) == 40
    assert ctypes.sizeof(GreeksOutputC) == 128
    assert ctypes.sizeof(GreeksMarketTickC) == 56
    assert ctypes.sizeof(GreeksTickEventC) == 160
    assert ctypes.sizeof(GreeksRatePointC) == 16
    assert ctypes.sizeof(GreeksDiscreteDividendC) == 16
    assert ctypes.sizeof(GreeksSviParamsC) == 64
    assert ctypes.sizeof(GreeksEntitlementPolicyC) == 8
    print("[PASS] C ABI struct sizes verified (56, 40, 128, 56, 160, 16, 16, 64, 8 bytes)")


def test_hull_example() -> None:
    # Hull Example 15.6: S0=42, K=40, r=0.10, q=0, sigma=0.20, T=0.5
    settings = GreeksEngineSettingsC.default(
        risk_free_rate=0.10,
        dividend_yield=0.0,
        override_volatility=0.20,
        vol_source=VolatilitySource.INPUT_OVERRIDE,
    )
    call_q = GreeksOptionQuoteC(
        spot=42.0,
        strike=40.0,
        time_to_expiry_years=0.5,
        market_price=4.7594,
        bid=4.75,
        ask=4.77,
        right=OptionRight.CALL,
    )
    put_q = GreeksOptionQuoteC(
        spot=42.0,
        strike=40.0,
        time_to_expiry_years=0.5,
        market_price=0.80859,
        bid=0.80,
        ask=0.82,
        right=OptionRight.PUT,
    )

    call_out = compute_single(call_q, settings)
    put_out = compute_single(put_q, settings)

    assert call_out.status == ResultStatus.OK
    assert put_out.status == ResultStatus.OK
    assert math.isclose(call_out.theoretical_price, 4.7594, abs_tol=1e-4), call_out.theoretical_price
    assert math.isclose(put_out.theoretical_price, 0.80859, abs_tol=1e-4), put_out.theoretical_price
    assert math.isclose(call_out.delta, 0.7791, abs_tol=1e-4), call_out.delta

    solved_iv = solve_iv(
        market_price=call_out.theoretical_price,
        spot=42.0,
        strike=40.0,
        time_to_expiry_years=0.5,
        rate=0.10,
        dividend_yield=0.0,
        right=OptionRight.CALL,
        model=PricingModel.BLACK_SCHOLES_MERTON,
    )
    assert math.isclose(solved_iv, 0.20, abs_tol=1e-6), solved_iv
    print(
        f"[PASS] Hull benchmark: call={call_out.theoretical_price:.4f}, "
        f"put={put_out.theoretical_price:.4f}, delta={call_out.delta:.4f}, iv={solved_iv:.6f}"
    )


def test_500_contract_batch_with_curve_and_dividends() -> None:
    n_contracts = 500
    spot = 150.0
    rate_curve = [
        GreeksRatePointC(tenor_years=0.08, rate=0.042),
        GreeksRatePointC(tenor_years=0.25, rate=0.046),
        GreeksRatePointC(tenor_years=0.50, rate=0.049),
        GreeksRatePointC(tenor_years=1.00, rate=0.052),
    ]
    dividends = [
        GreeksDiscreteDividendC(time_years=0.15, amount=0.75),
        GreeksDiscreteDividendC(time_years=0.40, amount=0.75),
    ]

    # Seed realistic market prices via BSM override=0.24, then solve IV + Greeks across all 500 contracts
    seed_settings = GreeksEngineSettingsC.default(
        risk_free_rate=0.048,
        dividend_yield=0.0,
        override_volatility=0.24,
        vol_source=VolatilitySource.INPUT_OVERRIDE,
    )
    quotes = (GreeksOptionQuoteC * n_contracts)()
    for i in range(n_contracts):
        strike = 100.0 + (i % 50) * 2.0
        expiry = 0.10 + (i // 50) * 0.08
        right = OptionRight.CALL if (i % 2 == 0) else OptionRight.PUT
        quotes[i] = GreeksOptionQuoteC(
            spot=spot,
            strike=strike,
            time_to_expiry_years=expiry,
            market_price=0.0,
            bid=math.nan,
            ask=math.nan,
            right=right,
        )

    seeded = compute_chain(quotes, seed_settings, rate_curve=rate_curve, dividends=dividends)
    for i in range(n_contracts):
        assert seeded[i].status == ResultStatus.OK, (i, seeded[i].status)
        quotes[i].market_price = seeded[i].theoretical_price

    iv_settings = GreeksEngineSettingsC.default(
        risk_free_rate=0.048,
        dividend_yield=0.0,
        vol_source=VolatilitySource.IMPLIED,
    )
    t0 = time.perf_counter()
    results = compute_chain(quotes, iv_settings, rate_curve=rate_curve, dividends=dividends)
    elapsed_ms = (time.perf_counter() - t0) * 1000.0

    for i in range(n_contracts):
        out = results[i]
        assert out.status == ResultStatus.OK, (i, out.status)
        assert math.isfinite(out.implied_volatility)
        assert math.isfinite(out.delta)
        assert math.isfinite(out.gamma)
        assert math.isfinite(out.vanna)
        assert math.isfinite(out.color)
        assert math.isclose(out.theoretical_price, quotes[i].market_price, abs_tol=1e-6), (
            i,
            out.theoretical_price,
            quotes[i].market_price,
        )
        if out.vega > 0.01:
            assert math.isclose(out.implied_volatility, 0.24, abs_tol=1e-4), (
                i,
                out.implied_volatility,
                out.vega,
            )

    print(
        f"[PASS] 500-contract batch (term-structure curve + discrete dividends) "
        f"solved in {elapsed_ms:.2f} ms"
    )


def test_svi_smile_fit() -> None:
    forward = 100.0
    t_exp = 0.25
    # Generate synthetic Gatheral raw SVI smile: a=0.01, b=0.08, rho=-0.45, m=0.02, sigma=0.15
    a_true, b_true, rho_true, m_true, sigma_true = 0.01, 0.08, -0.45, 0.02, 0.15
    strikes = [75.0, 80.0, 85.0, 90.0, 95.0, 100.0, 105.0, 110.0, 115.0, 120.0, 125.0]
    ivs = []
    for k in strikes:
        x = math.log(k / forward)
        w = a_true + b_true * (rho_true * (x - m_true) + math.sqrt((x - m_true) ** 2 + sigma_true**2))
        ivs.append(math.sqrt(w / t_exp))

    svi = fit_svi(strikes, ivs, forward, t_exp)
    assert svi.converged == 1
    assert svi.butterfly_arbitrage_free == 1
    assert svi.min_durrleman_g >= 0.0
    assert svi.rmse_vol < 5e-4, svi.rmse_vol
    print(
        f"[PASS] SVI fit: a={svi.a:.5f} b={svi.b:.5f} rho={svi.rho:.4f} "
        f"m={svi.m:.4f} sigma={svi.sigma:.4f} rmse={svi.rmse_vol:.2e} "
        f"min_g={svi.min_durrleman_g:.4f}"
    )


def test_chain_book_100k_tick_burst() -> None:
    n_ticks = 100_000
    n_contracts = 20

    with ChainBook(
        model=PricingModel.BLACK_SCHOLES_MERTON,
        tree_steps=101,
        day_count=DayCountConvention.ACT365,
        mark_policy=MarkPricePolicy.MICROPRICE,
    ) as book:
        uid = book.register_underlying(initial_spot=100.0, dividend_yield=0.01, historical_volatility=0.22)
        cids = [
            book.register_contract(
                underlying_id=uid,
                strike=90.0 + i * 1.0,
                time_to_expiry_years=0.25,
                right=OptionRight.CALL if i % 2 == 0 else OptionRight.PUT,
                risk_free_rate=0.05,
            )
            for i in range(n_contracts)
        ]

        # Seed realistic fair option quotes so sticky-vol fast reprice and IV inversion are exercised
        seed_settings = GreeksEngineSettingsC.default(
            risk_free_rate=0.05,
            dividend_yield=0.01,
            override_volatility=0.22,
            vol_source=VolatilitySource.INPUT_OVERRIDE,
        )
        base_mids = []
        for i in range(n_contracts):
            q = GreeksOptionQuoteC(
                spot=100.0,
                strike=90.0 + i * 1.0,
                time_to_expiry_years=0.25,
                market_price=0.0,
                bid=math.nan,
                ask=math.nan,
                right=OptionRight.CALL if i % 2 == 0 else OptionRight.PUT,
            )
            base_mids.append(compute_single(q, seed_settings).theoretical_price)

        # Build 100,000-tick burst: 99,000 option ticks + 1,000 underlying spot ticks (each reprices 20 contracts)
        ticks = (GreeksMarketTickC * n_ticks)()
        expected_events = 0
        base_ts = 1_700_000_000_000_000_000
        for i in range(n_ticks):
            ts_ns = base_ts + i * 1_000
            if i % 100 == 99:
                spot = 100.0 + 0.05 * math.sin(i * 0.01)
                ticks[i] = GreeksMarketTickC.underlying(
                    uid,
                    spot,
                    ts_ns,
                    SpotTickMode.STICKY_VOL_FAST_REPRICE,
                )
                expected_events += n_contracts
            else:
                slot = i % n_contracts
                mid = max(0.05, base_mids[slot] + 0.02 * math.cos(i * 0.005))
                ticks[i] = GreeksMarketTickC.option(
                    cids[slot],
                    bid=mid - 0.02,
                    ask=mid + 0.02,
                    bid_size=25.0,
                    ask_size=25.0,
                    last=mid,
                    ts_ns=ts_ns,
                )
                expected_events += 1

        out_events = (GreeksTickEventC * expected_events)()

        t0 = time.perf_counter()
        written, _ = book.ingest_batch(ticks, out_events=out_events)
        elapsed_s = time.perf_counter() - t0

        assert written == expected_events, (written, expected_events)
        # Spot-check first, middle, and last events
        for idx in (0, written // 2, written - 1):
            ev = out_events[idx]
            assert ev.quality == QuoteQuality.VALID, (idx, ev.quality)
            assert ev.output.status == ResultStatus.OK, (idx, ev.output.status)
            assert math.isfinite(ev.output.delta)
            assert math.isfinite(ev.output.gamma)

        ticks_per_sec = n_ticks / elapsed_s
        events_per_sec = written / elapsed_s
        print(
            f"[PASS] 100,000-tick unthrottled ChainBook burst: "
            f"{elapsed_s * 1000.0:.2f} ms | "
            f"{ticks_per_sec:,.0f} ticks/sec | "
            f"{events_per_sec:,.0f} greek-events/sec ({written:,} events)"
        )


def test_entitlement_rbac_policy() -> None:
    dma = policy_preset(0)
    cob = policy_preset(1)
    q = GreeksOptionQuoteC(
        spot=500.0,
        strike=505.0,
        time_to_expiry_years=30.0 / 365.0,
        market_price=8.45,
        bid=8.40,
        ask=8.50,
        right=OptionRight.CALL,
    )
    bsm_cfg = GreeksEngineSettingsC(
        risk_free_rate=0.045,
        dividend_yield=0.01,
        historical_volatility=0.20,
        override_volatility=-1.0,
        tree_steps=101,
        model=PricingModel.BLACK_SCHOLES_MERTON,
        vol_source=VolatilitySource.IMPLIED,
        implied_vol_mode=0,
        day_count=DayCountConvention.ACT365,
    )
    rc, out_dma = compute_single_with_policy(q, bsm_cfg, dma)
    assert rc == 0 and math.isfinite(out_dma.delta) and math.isnan(out_dma.vanna)

    lr_cfg = GreeksEngineSettingsC(
        risk_free_rate=0.045,
        dividend_yield=0.01,
        historical_volatility=0.20,
        override_volatility=-1.0,
        tree_steps=101,
        model=PricingModel.LEISEN_REIMER,
        vol_source=VolatilitySource.IMPLIED,
        implied_vol_mode=0,
        day_count=DayCountConvention.ACT365,
    )
    rc_denied, _ = compute_single_with_policy(q, lr_cfg, dma)
    assert rc_denied == -4
    rc_cob, out_cob = compute_single_with_policy(q, lr_cfg, cob)
    assert rc_cob == 0 and math.isfinite(out_cob.vanna)
    print("[PASS] OMS RBAC entitlement gating verified (DMA Basic -4 on Trees, masks 2nd/3rd Greeks)")


def main() -> None:
    test_abi_struct_sizes()
    test_hull_example()
    test_500_contract_batch_with_curve_and_dividends()
    test_svi_smile_fit()
    test_chain_book_100k_tick_burst()
    test_entitlement_rbac_policy()
    print("ALL PYTHON FFI TESTS PASSED")


if __name__ == "__main__":
    main()
