use greeks_core::{
    ChainBook, ContractId, DayCountConvention, DiscreteDividend, EngineConfig, FlatRateProvider,
    GreeksEntitlementPolicy, GreeksSeatTier, ImpliedVolMode, MarkPricePolicy, OhlcBar,
    OptionInputs, OptionQuote, OptionRight, PricingModel, RateInterpolation, RatePoint,
    SpotTickMode, StrategyLegSpec, TermStructureRateProvider, UnderlyingId, VolatilitySource,
    compute, compute_chain, compute_chain_with_policy, compute_convergence_profile,
    compute_scenario_grid, fit_svi_slice, garman_klass, parkinson, solve_american_iv,
    solve_european_iv, yang_zhang, close_to_close,
};
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WasmEngineParams {
    model: u8,
    tree_steps: usize,
    vol_source: u8,
    implied_vol_mode: u8,
    day_count: u8,
    dividend_yield: f64,
    historical_volatility: f64,
    override_volatility: Option<f64>,
    rate_points: Vec<RatePoint>,
    #[serde(default)]
    discrete_dividends: Vec<DiscreteDividend>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WasmQuoteInput {
    symbol: String,
    spot: f64,
    strike: f64,
    time_to_expiry_years: f64,
    right: u8,
    market_price: f64,
    bid: Option<f64>,
    ask: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WasmScenarioRequest {
    legs: Vec<StrategyLegSpec>,
    spot_shocks_pct: Vec<f64>,
    vol_shocks_pts: Vec<f64>,
    time_elapsed_years: f64,
    params: WasmEngineParams,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WasmConvergenceRequest {
    spot: f64,
    strike: f64,
    time_to_expiry_years: f64,
    risk_free_rate: f64,
    dividend_yield: f64,
    volatility: f64,
    right: u8,
    american: bool,
    discrete_dividends: Vec<DiscreteDividend>,
    step_counts: Vec<usize>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WasmBenchmarkSummary {
    bsm_single_ns: f64,
    lr_101_single_ns: f64,
    bs2002_single_ns: f64,
    chain_500_bsm_ms: f64,
    chain_500_lr_ms: f64,
    sticky_stream_1000_us: f64,
}

fn map_model(v: u8) -> PricingModel {
    match v {
        1 => PricingModel::CoxRossRubinstein,
        2 => PricingModel::LeisenReimer,
        3 => PricingModel::BjerksundStensland2002,
        _ => PricingModel::BlackScholesMerton,
    }
}

fn map_vol_source(v: u8) -> VolatilitySource {
    match v {
        1 => VolatilitySource::Historical,
        2 => VolatilitySource::InputOverride,
        _ => VolatilitySource::Implied,
    }
}

fn map_iv_mode(v: u8) -> ImpliedVolMode {
    match v {
        1 => ImpliedVolMode::LegacyGridDisplayOnly,
        2 => ImpliedVolMode::LegacyGridStrict,
        _ => ImpliedVolMode::Precise,
    }
}

fn map_day_count(v: u8) -> DayCountConvention {
    match v {
        1 => DayCountConvention::Act252,
        2 => DayCountConvention::IntradayMarketMinutes,
        _ => DayCountConvention::Act365,
    }
}

fn build_cfg(p: &WasmEngineParams) -> EngineConfig {
    EngineConfig {
        model: map_model(p.model),
        tree_steps: p.tree_steps.max(5),
        vol_source: map_vol_source(p.vol_source),
        implied_vol_mode: map_iv_mode(p.implied_vol_mode),
        day_count: map_day_count(p.day_count),
        dividend_yield: p.dividend_yield,
        historical_volatility: p.historical_volatility,
        override_volatility: p.override_volatility,
        discrete_dividends: p.discrete_dividends.clone(),
    }
}

fn build_rate_provider(points: &[RatePoint]) -> Box<dyn greeks_core::InterestRateProvider> {
    if points.len() >= 2
        && let Ok(curve) = TermStructureRateProvider::new(points.to_vec(), RateInterpolation::LinearRate)
    {
        return Box::new(curve);
    }
    let flat = points.first().map(|p| p.rate).unwrap_or(0.045);
    Box::new(FlatRateProvider::new(flat))
}

#[wasm_bindgen]
pub fn evaluate_chain_json(quotes_json: &str, params_json: &str) -> Result<String, JsValue> {
    let raw_quotes: Vec<WasmQuoteInput> =
        serde_json::from_str(quotes_json).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let params: WasmEngineParams =
        serde_json::from_str(params_json).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let cfg = build_cfg(&params);
    let rate_p = build_rate_provider(&params.rate_points);

    let quotes: Vec<OptionQuote> = raw_quotes
        .into_iter()
        .map(|q| OptionQuote {
            symbol: q.symbol,
            spot: q.spot,
            strike: q.strike,
            time_to_expiry_years: q.time_to_expiry_years,
            right: if q.right == 1 {
                OptionRight::Put
            } else {
                OptionRight::Call
            },
            market_price: q.market_price,
            bid: q.bid,
            ask: q.ask,
        })
        .collect();

    let out = compute_chain(&quotes, &cfg, rate_p.as_ref());
    serde_json::to_string(&out).map_err(|e| JsValue::from_str(&e.to_string()))
}

/// Policy-gated chain evaluation enforcing `greeks_mask` capability bits (`schemas/platform-entitlements.v1.json`).
#[wasm_bindgen]
pub fn evaluate_chain_entitled_json(
    quotes_json: &str,
    params_json: &str,
    greeks_mask: u32,
    tier: u8,
) -> Result<String, JsValue> {
    let raw_quotes: Vec<WasmQuoteInput> =
        serde_json::from_str(quotes_json).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let params: WasmEngineParams =
        serde_json::from_str(params_json).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let cfg = build_cfg(&params);
    let rate_p = build_rate_provider(&params.rate_points);
    let policy = GreeksEntitlementPolicy {
        tier: match tier {
            0 => GreeksSeatTier::DmaBasic,
            1 => GreeksSeatTier::ElectronicCob,
            2 => GreeksSeatTier::FloorInstitutional,
            _ => GreeksSeatTier::Custom,
        },
        greeks_mask,
        greeks_capabilities: Vec::new(),
    };
    let quotes: Vec<OptionQuote> = raw_quotes
        .into_iter()
        .map(|q| OptionQuote {
            symbol: q.symbol,
            spot: q.spot,
            strike: q.strike,
            time_to_expiry_years: q.time_to_expiry_years,
            right: if q.right == 1 {
                OptionRight::Put
            } else {
                OptionRight::Call
            },
            market_price: q.market_price,
            bid: q.bid,
            ask: q.ask,
        })
        .collect();
    let out = compute_chain_with_policy(&quotes, &cfg, rate_p.as_ref(), &policy)
        .map_err(|e| JsValue::from_str(&e.to_string()))?;
    serde_json::to_string(&out).map_err(|e| JsValue::from_str(&e.to_string()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IsolatedIvReq {
    market_price: f64,
    spot: f64,
    strike: f64,
    time_to_expiry_years: f64,
    risk_free_rate: f64,
    dividend_yield: f64,
    right: u8,
    model: u8,
    tree_steps: Option<usize>,
    #[serde(default)]
    discrete_dividends: Vec<DiscreteDividend>,
}

/// Isolated Feature: standalone European/American implied volatility inversion without full chain overhead.
#[wasm_bindgen]
pub fn solve_iv_isolated_json(req_json: &str) -> Result<String, JsValue> {
    let req: IsolatedIvReq =
        serde_json::from_str(req_json).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let right = if req.right == 1 {
        OptionRight::Put
    } else {
        OptionRight::Call
    };
    let model = map_model(req.model);
    let res = if model == PricingModel::BlackScholesMerton {
        solve_european_iv(
            req.market_price,
            req.spot,
            req.strike,
            req.time_to_expiry_years,
            req.risk_free_rate,
            req.dividend_yield,
            right,
            &req.discrete_dividends,
            None,
        )
    } else {
        solve_american_iv(
            req.market_price,
            req.spot,
            req.strike,
            req.time_to_expiry_years,
            req.risk_free_rate,
            req.dividend_yield,
            right,
            model,
            req.tree_steps.unwrap_or(101),
            &req.discrete_dividends,
            None,
        )
    };
    let iv_opt = res.value();
    serde_json::to_string(&serde_json::json!({
        "impliedVolatility": iv_opt,
        "converged": iv_opt.is_some(),
    }))
    .map_err(|e| JsValue::from_str(&e.to_string()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IsolatedHvReq {
    bars: Vec<OhlcBar>,
    annualization: Option<f64>,
}

/// Isolated Feature: standalone Historical Volatility estimators (`closeToClose`, `parkinson`, `garmanKlass`, `yangZhang`).
#[wasm_bindgen]
pub fn compute_hv_isolated_json(req_json: &str) -> Result<String, JsValue> {
    let req: IsolatedHvReq =
        serde_json::from_str(req_json).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let ann = req.annualization.unwrap_or(252.0);
    let closes: Vec<f64> = req.bars.iter().map(|b| b.close).collect();
    let c2c = close_to_close(&closes, ann).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let park = parkinson(&req.bars, ann).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let gk = garman_klass(&req.bars, ann).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let yz = yang_zhang(&req.bars, ann).map_err(|e| JsValue::from_str(&e.to_string()))?;
    serde_json::to_string(&serde_json::json!({
        "closeToClose": c2c,
        "parkinson": park,
        "garmanKlass": gk,
        "yangZhang": yz,
    }))
    .map_err(|e| JsValue::from_str(&e.to_string()))
}

#[wasm_bindgen]
pub fn fit_svi_slice_json(
    strikes_json: &str,
    ivs_json: &str,
    forward: f64,
    time_to_expiry_years: f64,
) -> Result<String, JsValue> {
    let strikes: Vec<f64> =
        serde_json::from_str(strikes_json).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let ivs: Vec<f64> =
        serde_json::from_str(ivs_json).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let rep = fit_svi_slice(&strikes, &ivs, forward, time_to_expiry_years);
    serde_json::to_string(&rep).map_err(|e| JsValue::from_str(&e.to_string()))
}

#[wasm_bindgen]
pub fn compute_scenario_grid_json(req_json: &str) -> Result<String, JsValue> {
    let req: WasmScenarioRequest =
        serde_json::from_str(req_json).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let rate_p = build_rate_provider(&req.params.rate_points);
    let cells = compute_scenario_grid(
        &req.legs,
        &req.spot_shocks_pct,
        &req.vol_shocks_pts,
        req.time_elapsed_years,
        map_model(req.params.model),
        req.params.tree_steps.max(5),
        map_day_count(req.params.day_count),
        rate_p.as_ref(),
        &req.params.discrete_dividends,
    );
    serde_json::to_string(&cells).map_err(|e| JsValue::from_str(&e.to_string()))
}

#[wasm_bindgen]
pub fn compute_convergence_json(req_json: &str) -> Result<String, JsValue> {
    let req: WasmConvergenceRequest =
        serde_json::from_str(req_json).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let inputs = OptionInputs {
        spot: req.spot,
        strike: req.strike,
        time_to_expiry: req.time_to_expiry_years,
        risk_free_rate: req.risk_free_rate,
        dividend_yield: req.dividend_yield,
        volatility: req.volatility,
        right: if req.right == 1 {
            OptionRight::Put
        } else {
            OptionRight::Call
        },
    };
    let out = compute_convergence_profile(
        &inputs,
        req.american,
        &req.discrete_dividends,
        &req.step_counts,
    );
    serde_json::to_string(&out).map_err(|e| JsValue::from_str(&e.to_string()))
}

fn perf_now_ms() -> f64 {
    if let Ok(perf) = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("performance")) {
        if perf.is_object() {
            if let Ok(now_fn) = js_sys::Reflect::get(&perf, &JsValue::from_str("now")) {
                if let Some(f) = now_fn.dyn_ref::<js_sys::Function>() {
                    if let Ok(val) = f.call0(&perf) {
                        if let Some(ms) = val.as_f64() {
                            return ms;
                        }
                    }
                }
            }
        }
    }
    js_sys::Date::now()
}

#[wasm_bindgen]
pub fn run_wasm_microbenchmark() -> Result<String, JsValue> {
    let now = perf_now_ms;
    let rate_p = FlatRateProvider::new(0.045);
    let q = OptionQuote {
        symbol: "BENCH".into(),
        spot: 585.0,
        strike: 590.0,
        time_to_expiry_years: 30.0 / 365.0,
        right: OptionRight::Call,
        market_price: 8.45,
        bid: Some(8.40),
        ask: Some(8.50),
    };

    let cfg_bsm = EngineConfig::default();
    let t0 = now();
    for _ in 0..5_000 {
        std::hint::black_box(compute(&q, &cfg_bsm, &rate_p, Some(0.20)));
    }
    let bsm_single_ns = ((now() - t0) * 1e6) / 5_000.0;

    let cfg_lr = EngineConfig {
        model: PricingModel::LeisenReimer,
        tree_steps: 101,
        ..EngineConfig::default()
    };
    let t1 = now();
    for _ in 0..200 {
        std::hint::black_box(compute(&q, &cfg_lr, &rate_p, Some(0.20)));
    }
    let lr_101_single_ns = ((now() - t1) * 1e6) / 200.0;

    let cfg_bs2 = EngineConfig {
        model: PricingModel::BjerksundStensland2002,
        ..EngineConfig::default()
    };
    let t2 = now();
    for _ in 0..2_000 {
        std::hint::black_box(compute(&q, &cfg_bs2, &rate_p, Some(0.20)));
    }
    let bs2002_single_ns = ((now() - t2) * 1e6) / 2_000.0;

    let chain: Vec<OptionQuote> = (0..500)
        .map(|i| {
            let k = 485.0 + i as f64 * 0.4;
            OptionQuote {
                symbol: "BENCH".into(),
                spot: 585.0,
                strike: k,
                time_to_expiry_years: 30.0 / 365.0,
                right: if i % 2 == 0 {
                    OptionRight::Call
                } else {
                    OptionRight::Put
                },
                market_price: 12.0,
                bid: None,
                ask: None,
            }
        })
        .collect();

    let tc0 = now();
    for _ in 0..20 {
        std::hint::black_box(compute_chain(&chain, &cfg_bsm, &rate_p));
    }
    let chain_500_bsm_ms = (now() - tc0) / 20.0;

    let tc1 = now();
    std::hint::black_box(compute_chain(&chain, &cfg_lr, &rate_p));
    let chain_500_lr_ms = now() - tc1;

    // 1000-contract sticky stream spot reprice
    let mut book = ChainBook::new(
        PricingModel::BlackScholesMerton,
        101,
        DayCountConvention::Act365,
        MarkPricePolicy::Mid,
    );
    let uid = book.register_underlying(585.0, 0.013, 0.18);
    let mut cids = Vec::with_capacity(1000);
    for i in 0..1000 {
        cids.push(book.register_contract(
            uid,
            485.0 + i as f64 * 0.2,
            0.08,
            if i % 2 == 0 {
                OptionRight::Call
            } else {
                OptionRight::Put
            },
            &rate_p,
        ));
    }
    let dummy = book.on_option_tick(cids[0], 9.9, 10.1, 10.0, 10.0, 10.0, 1);
    let mut evs = vec![dummy; 1000];
    let ts0 = now();
    for s in 0..20 {
        book.on_underlying_tick(
            uid,
            585.0 + s as f64 * 0.05,
            s as u64 + 2,
            SpotTickMode::StickyVolFastReprice,
            &mut evs,
        );
    }
    let sticky_stream_1000_us = ((now() - ts0) * 1000.0) / 20.0;

    serde_json::to_string(&WasmBenchmarkSummary {
        bsm_single_ns,
        lr_101_single_ns,
        bs2002_single_ns,
        chain_500_bsm_ms,
        chain_500_lr_ms,
        sticky_stream_1000_us,
    })
    .map_err(|e| JsValue::from_str(&e.to_string()))
}

/// Stateful WASM `ChainBook` for 60 FPS / high-frequency browser WebWorker tick streaming.
#[wasm_bindgen]
pub struct WasmChainBook {
    book: ChainBook,
    underlying: Option<UnderlyingId>,
    contract_ids: Vec<ContractId>,
    scratch_events: Vec<greeks_core::GreeksTickEvent>,
}

#[wasm_bindgen]
impl WasmChainBook {
    #[wasm_bindgen(constructor)]
    pub fn new(model: u8, tree_steps: usize, day_count: u8, mark_policy: u8) -> Self {
        let policy = match mark_policy {
            1 => MarkPricePolicy::Microprice,
            2 => MarkPricePolicy::WeightedMid,
            3 => MarkPricePolicy::Last,
            _ => MarkPricePolicy::Mid,
        };
        Self {
            book: ChainBook::new(
                map_model(model),
                tree_steps.max(5),
                map_day_count(day_count),
                policy,
            ),
            underlying: None,
            contract_ids: Vec::new(),
            scratch_events: Vec::new(),
        }
    }

    pub fn set_model(&mut self, model: u8, tree_steps: usize) {
        self.book.set_model(map_model(model), tree_steps.max(5));
    }

    pub fn init_chain(
        &mut self,
        spot: f64,
        dividend_yield: f64,
        historical_vol: f64,
        quotes_json: &str,
        rate_points_json: &str,
    ) -> Result<usize, JsValue> {
        let raw_quotes: Vec<WasmQuoteInput> =
            serde_json::from_str(quotes_json).map_err(|e| JsValue::from_str(&e.to_string()))?;
        let pts: Vec<RatePoint> =
            serde_json::from_str(rate_points_json).map_err(|e| JsValue::from_str(&e.to_string()))?;
        let rate_p = build_rate_provider(&pts);

        self.book = ChainBook::new(
            PricingModel::BlackScholesMerton,
            101,
            DayCountConvention::Act365,
            MarkPricePolicy::Mid,
        );
        let uid = self.book.register_underlying(spot, dividend_yield, historical_vol);
        self.underlying = Some(uid);
        self.contract_ids.clear();

        for q in &raw_quotes {
            let cid = self.book.register_contract(
                uid,
                q.strike,
                q.time_to_expiry_years,
                if q.right == 1 {
                    OptionRight::Put
                } else {
                    OptionRight::Call
                },
                rate_p.as_ref(),
            );
            let bid = q.bid.unwrap_or((q.market_price - 0.05).max(0.01));
            let ask = q.ask.unwrap_or(q.market_price + 0.05);
            let ev = self.book.on_option_tick(cid, bid, ask, 50.0, 50.0, q.market_price, 0);
            if self.scratch_events.len() <= cid.0 as usize {
                self.scratch_events.resize(cid.0 as usize + 1, ev);
            }
            self.contract_ids.push(cid);
        }
        Ok(self.contract_ids.len())
    }

    pub fn on_option_tick_json(
        &mut self,
        contract_idx: usize,
        bid: f64,
        ask: f64,
        bid_size: f64,
        ask_size: f64,
        last: f64,
        ts_ns: f64,
    ) -> Result<String, JsValue> {
        let cid = *self
            .contract_ids
            .get(contract_idx)
            .ok_or_else(|| JsValue::from_str("invalid contract_idx"))?;
        let ev = self.book.on_option_tick(cid, bid, ask, bid_size, ask_size, last, ts_ns as u64);
        serde_json::to_string(&ev).map_err(|e| JsValue::from_str(&e.to_string()))
    }

    pub fn on_underlying_tick_json(
        &mut self,
        spot: f64,
        ts_ns: f64,
        exact_reinvert: bool,
    ) -> Result<String, JsValue> {
        let uid = self
            .underlying
            .ok_or_else(|| JsValue::from_str("underlying not initialized"))?;
        let mode = if exact_reinvert {
            SpotTickMode::ExactWarmReinvert
        } else {
            SpotTickMode::StickyVolFastReprice
        };
        if self.scratch_events.len() < self.contract_ids.len() {
            return Err(JsValue::from_str("scratch buffer uninitialized"));
        }
        let n = self.book.on_underlying_tick(
            uid,
            spot,
            ts_ns as u64,
            mode,
            &mut self.scratch_events,
        );
        serde_json::to_string(&self.scratch_events[..n])
            .map_err(|e| JsValue::from_str(&e.to_string()))
    }
}
