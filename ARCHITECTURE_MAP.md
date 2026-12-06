# Architecture Map — options-greeks-engine

- `crates/greeks-core` (`libm`, `serde`, optional `rayon`):
  - `numerics`: `norm_pdf`, `norm_cdf` (full IEEE-754 `erfc`), `bivariate_norm_cdf` (Genz), `brent_with_endpoints`
  - `models`: `OptionRight`, `PricingModel` (`BlackScholesMerton`, `CoxRossRubinstein`, `LeisenReimer`, `BjerksundStensland2002`), `DayCountConvention` (`Act365`, `Act252`, `IntradayMarketMinutes`), `VolatilitySource`, `ImpliedVolMode` (`Precise` default, `LegacyGridDisplayOnly`, `LegacyGridStrict`), `ResultStatus`, `DiscreteDividend`, `OptionInputs`, `FullGreeks` (11 Greeks + `early_exercise_optimal`), `OptionQuote`, `GreeksOutput`
  - `pricing`: `bsm::price`, `crr::price`, `leisen_reimer::price`, `bjerksund_stensland::price`
  - `iv`: `solve_european_iv` (Halley+Brent), `solve_american_iv` (BS2002/warm-seeded Brent), `snap_to_legacy_grid`
  - `svi`: `fit_svi_slice` (Zeliade quasi-explicit + Nelder-Mead), `durrleman_g`, `check_calendar_arbitrage`
  - `hv`: `close_to_close`, `parkinson`, `garman_klass`, `yang_zhang`
  - `providers`: `FlatRateProvider`, `TermStructureRateProvider` (deduped tenors), `pv_discrete_dividends`
  - `engine`: `EngineConfig`, `compute`, `compute_chain`, `compute_convergence_profile`, `compute_scenario_grid`, `PayoffStudioInteropPayload`
  - `streaming`: `ChainBook` (`UnderlyingId`, `ContractId`, `MarkPricePolicy`, `QuoteQuality`, `SpotTickMode`, `on_option_tick`, `on_underlying_tick`, `ingest_tick_batch`)
- `crates/greeks-ffi`: C ABI (`cdylib`/`staticlib`) exporting `GreeksOptionQuoteC`, `GreeksEngineSettingsC`, `GreeksRatePointC`, `GreeksOutputC`, `GreeksMarketTickC`, `GreeksTickEventC`, `GreeksSviParamsC`, `greeks_compute_*`, `greeks_solve_iv`, `greeks_fit_svi`, `greeks_chain_book_*`
- `crates/greeks-wasm`: `wasm32` exports (`evaluate_chain_json`, `fit_svi_slice_json`, `compute_scenario_grid_json`, `compute_convergence_json`, `run_wasm_microbenchmark`, `WasmChainBook`)
- `crates/greeks-cli` | `crates/greeks-server` | `crates/greeks-bench`
- `bindings/{c,csharp,python}` | `apps/terminal` (React 19 + TS + Tailwind + WASM) | `schemas/payoff-studio-interop.v1.json`
