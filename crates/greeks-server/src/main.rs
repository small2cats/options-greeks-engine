use axum::{
    Json, Router,
    extract::ws::{Message, WebSocket, WebSocketUpgrade},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use clap::Parser;
use futures_util::StreamExt;
use greeks_core::entitlements::{
    EntitlementError, GreeksEntitlementPolicy, GreeksSeatTier, compute_chain_with_policy,
    compute_with_policy, greeks_cap,
};
use greeks_core::hv::{OhlcBar, TRADING_DAYS_PER_YEAR, close_to_close, garman_klass, parkinson, yang_zhang};
use greeks_core::iv::{solve_american_iv, solve_european_iv};
use greeks_core::models::{
    DayCountConvention, DiscreteDividend, FullGreeks, GreeksOutput, OptionQuote, OptionRight,
    PricingModel, ResultStatus,
};
use greeks_core::providers::{
    FlatRateProvider, InterestRateProvider, RateInterpolation, RatePoint,
    TermStructureRateProvider,
};
use greeks_core::streaming::{
    ChainBook, ContractId, GreeksTickEvent, MarkPricePolicy, SpotTickMode, UnderlyingId,
};
use greeks_core::{
    EngineConfig, PayoffStudioGreeks, PayoffStudioInteropPayload, PayoffStudioLeg, SviFitReport,
    compute, fit_svi_slice,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tower_http::cors::CorsLayer;

#[derive(Parser)]
#[command(
    name = "greeks-server",
    version,
    about = "Low-latency REST & WebSocket (JSON + 56B/160B binary frame) options analytics server"
)]
struct Args {
    /// Listen address (overrides GREEKS_BIND; default 127.0.0.1:8787)
    #[arg(long)]
    bind: Option<String>,
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    version: &'static str,
    engine: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ErrorBody {
    error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    required_capability: Option<String>,
}

fn bad_request(msg: impl Into<String>) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(ErrorBody {
            error: msg.into(),
            required_capability: None,
        }),
    )
        .into_response()
}

fn entitlement_forbidden(err: EntitlementError) -> Response {
    match err {
        EntitlementError::Denied { capability, detail } => (
            StatusCode::FORBIDDEN,
            Json(ErrorBody {
                error: detail,
                required_capability: Some(capability),
            }),
        )
            .into_response(),
    }
}

fn policy_from_headers(headers: &HeaderMap) -> GreeksEntitlementPolicy {
    let tier = headers
        .get("x-entitlement-tier")
        .and_then(|v| v.to_str().ok())
        .and_then(GreeksSeatTier::from_str_loose)
        .unwrap_or(GreeksSeatTier::FloorInstitutional);
    let mut pol = GreeksEntitlementPolicy::from_tier(tier);

    if let Some(mask_str) = headers.get("x-entitlement-mask").and_then(|v| v.to_str().ok()) {
        let parsed = if let Some(hex) = mask_str.strip_prefix("0x") {
            u32::from_str_radix(hex, 16).ok()
        } else {
            mask_str.parse::<u32>().ok()
        };
        if let Some(m) = parsed {
            pol.tier = GreeksSeatTier::Custom;
            pol.greeks_mask = m;
            pol.greeks_capabilities = greeks_cap::names_from_mask(m);
        }
    }

    if let Some(caps_str) = headers.get("x-entitlement-caps").and_then(|v| v.to_str().ok()) {
        let list: Vec<String> = caps_str
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if !list.is_empty() {
            pol.tier = GreeksSeatTier::Custom;
            pol.greeks_mask = greeks_cap::mask_from_names(&list);
            pol.greeks_capabilities = list;
        }
    }
    pol
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RatePointInput {
    #[serde(alias = "tenor_years")]
    tenor_years: f64,
    rate: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DividendInput {
    #[serde(alias = "time_years")]
    time_years: f64,
    amount: f64,
}

fn build_rate_provider(
    rate: Option<f64>,
    rate_curve: Option<Vec<RatePointInput>>,
    interpolation: Option<RateInterpolation>,
) -> Result<Box<dyn InterestRateProvider>, String> {
    if let Some(pts) = rate_curve
        && !pts.is_empty()
    {
        let mapped: Vec<RatePoint> = pts
            .into_iter()
            .map(|p| RatePoint {
                tenor_years: p.tenor_years,
                rate: p.rate,
            })
            .collect();
        let interp = interpolation.unwrap_or(RateInterpolation::LinearRate);
        let provider = TermStructureRateProvider::new(mapped, interp)
            .map_err(|e| format!("invalid rate curve: {e}"))?;
        return Ok(Box::new(provider));
    }
    Ok(Box::new(FlatRateProvider::new(rate.unwrap_or(0.05))))
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PriceRequest {
    Wrapped {
        quote: OptionQuote,
        #[serde(default)]
        config: Option<EngineConfig>,
        #[serde(default)]
        rate: Option<f64>,
        #[serde(default, alias = "rateCurve")]
        rate_curve: Option<Vec<RatePointInput>>,
        #[serde(default, alias = "discreteDividends")]
        discrete_dividends: Option<Vec<DividendInput>>,
        #[serde(default)]
        interpolation: Option<RateInterpolation>,
    },
    Flat {
        #[serde(flatten)]
        quote: OptionQuote,
        #[serde(default)]
        config: Option<EngineConfig>,
        #[serde(default)]
        rate: Option<f64>,
        #[serde(default, alias = "rateCurve")]
        rate_curve: Option<Vec<RatePointInput>>,
        #[serde(default, alias = "discreteDividends")]
        discrete_dividends: Option<Vec<DividendInput>>,
        #[serde(default)]
        interpolation: Option<RateInterpolation>,
    },
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
        engine: "greeks-core",
    })
}

async fn price_handler(headers: HeaderMap, Json(req): Json<PriceRequest>) -> Response {
    let policy = policy_from_headers(&headers);
    let (quote, config_opt, rate, rate_curve, divs_opt, interp) = match req {
        PriceRequest::Wrapped {
            quote,
            config,
            rate,
            rate_curve,
            discrete_dividends,
            interpolation,
        } => (quote, config, rate, rate_curve, discrete_dividends, interpolation),
        PriceRequest::Flat {
            quote,
            config,
            rate,
            rate_curve,
            discrete_dividends,
            interpolation,
        } => (quote, config, rate, rate_curve, discrete_dividends, interpolation),
    };

    let mut config = config_opt.unwrap_or_default();
    if let Some(divs) = divs_opt {
        config.discrete_dividends = divs
            .into_iter()
            .map(|d| DiscreteDividend {
                time_years: d.time_years,
                amount: d.amount,
            })
            .collect();
    }

    let provider = match build_rate_provider(rate, rate_curve, interp) {
        Ok(p) => p,
        Err(msg) => return bad_request(msg),
    };

    match compute_with_policy(&quote, &config, provider.as_ref(), None, &policy) {
        Ok(output) => Json(output).into_response(),
        Err(e) => entitlement_forbidden(e),
    }
}

#[derive(Deserialize)]
struct ChainRequest {
    quotes: Vec<OptionQuote>,
    #[serde(default)]
    config: Option<EngineConfig>,
    #[serde(default)]
    rate: Option<f64>,
    #[serde(default, alias = "rateCurve")]
    rate_curve: Option<Vec<RatePointInput>>,
    #[serde(default, alias = "discreteDividends")]
    discrete_dividends: Option<Vec<DividendInput>>,
    #[serde(default)]
    interpolation: Option<RateInterpolation>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChainResponse {
    outputs: Vec<GreeksOutput>,
    elapsed_us: u64,
}

async fn chain_handler(headers: HeaderMap, Json(req): Json<ChainRequest>) -> Response {
    let policy = policy_from_headers(&headers);
    let mut config = req.config.unwrap_or_default();
    if let Some(divs) = req.discrete_dividends {
        config.discrete_dividends = divs
            .into_iter()
            .map(|d| DiscreteDividend {
                time_years: d.time_years,
                amount: d.amount,
            })
            .collect();
    }

    let provider = match build_rate_provider(req.rate, req.rate_curve, req.interpolation) {
        Ok(p) => p,
        Err(msg) => return bad_request(msg),
    };

    let t0 = Instant::now();
    match compute_chain_with_policy(&req.quotes, &config, provider.as_ref(), &policy) {
        Ok(outputs) => {
            let elapsed_us = t0.elapsed().as_micros() as u64;
            Json(ChainResponse { outputs, elapsed_us }).into_response()
        }
        Err(e) => entitlement_forbidden(e),
    }
}

#[derive(Deserialize)]
struct SviFitRequest {
    strikes: Vec<f64>,
    ivs: Vec<f64>,
    forward: f64,
    #[serde(alias = "timeToExpiryYears")]
    time_to_expiry_years: f64,
}

async fn svi_fit_handler(headers: HeaderMap, Json(req): Json<SviFitRequest>) -> Response {
    let policy = policy_from_headers(&headers);
    if let Err(e) = policy.require(greeks_cap::SVI_SURFACE) {
        return entitlement_forbidden(e);
    }
    match fit_svi_slice(
        &req.strikes,
        &req.ivs,
        req.forward,
        req.time_to_expiry_years,
    ) {
        Some(report) => {
            let report: SviFitReport = report;
            Json(report).into_response()
        }
        None => bad_request("SVI calibration failed: require >= 3 valid strikes/IVs, matching lengths, forward > 0, time_to_expiry_years > 0"),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IsolatedIvRequest {
    #[serde(alias = "market_price")]
    market_price: f64,
    spot: f64,
    strike: f64,
    #[serde(alias = "time_to_expiry_years")]
    time_to_expiry_years: f64,
    #[serde(default = "default_rate", alias = "risk_free_rate")]
    rate: f64,
    #[serde(default, alias = "dividend_yield")]
    dividend_yield: f64,
    right: String,
    #[serde(default)]
    model: Option<PricingModel>,
    #[serde(default, alias = "tree_steps")]
    tree_steps: Option<usize>,
    #[serde(default, alias = "discrete_dividends")]
    discrete_dividends: Vec<DividendInput>,
}

async fn iv_handler(headers: HeaderMap, Json(req): Json<IsolatedIvRequest>) -> Response {
    let policy = policy_from_headers(&headers);
    if let Err(e) = policy.require(greeks_cap::IV_SOLVER) {
        return entitlement_forbidden(e);
    }
    let model = req.model.unwrap_or(PricingModel::BlackScholesMerton);
    if model != PricingModel::BlackScholesMerton
        && let Err(e) = policy.require(greeks_cap::AMERICAN_TREES)
    {
        return entitlement_forbidden(e);
    }
    let right = match parse_right_str(&req.right) {
        Ok(r) => r,
        Err(msg) => return bad_request(msg),
    };
    let divs: Vec<DiscreteDividend> = req
        .discrete_dividends
        .into_iter()
        .map(|d| DiscreteDividend {
            time_years: d.time_years,
            amount: d.amount,
        })
        .collect();
    let res = if model == PricingModel::BlackScholesMerton {
        solve_european_iv(
            req.market_price,
            req.spot,
            req.strike,
            req.time_to_expiry_years,
            req.rate,
            req.dividend_yield,
            right,
            &divs,
            None,
        )
    } else {
        solve_american_iv(
            req.market_price,
            req.spot,
            req.strike,
            req.time_to_expiry_years,
            req.rate,
            req.dividend_yield,
            right,
            model,
            req.tree_steps.unwrap_or(101),
            &divs,
            None,
        )
    };
    let val = res.value();
    Json(json!({
        "impliedVolatility": val,
        "converged": val.is_some(),
        "model": model
    }))
    .into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IsolatedHvRequest {
    bars: Vec<OhlcBar>,
    annualization: Option<f64>,
}

async fn hv_handler(headers: HeaderMap, Json(req): Json<IsolatedHvRequest>) -> Response {
    let policy = policy_from_headers(&headers);
    if let Err(e) = policy.require(greeks_cap::HISTORICAL_VOL) {
        return entitlement_forbidden(e);
    }
    let ann = req.annualization.unwrap_or(TRADING_DAYS_PER_YEAR);
    let closes: Vec<f64> = req.bars.iter().map(|b| b.close).collect();
    let (Ok(c2c), Ok(pk), Ok(gk), Ok(yz)) = (
        close_to_close(&closes, ann),
        parkinson(&req.bars, ann),
        garman_klass(&req.bars, ann),
        yang_zhang(&req.bars, ann),
    ) else {
        return bad_request("Invalid or insufficient OHLC bars (need >= 3 consistent bars)");
    };
    Json(json!({
        "annualization": ann,
        "closeToClose": c2c,
        "parkinson": pk,
        "garmanKlass": gk,
        "yangZhang": yz
    }))
    .into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportLegInput {
    #[serde(default, alias = "contract_id")]
    contract_id: Option<String>,
    #[serde(default)]
    symbol: Option<String>,
    #[serde(default)]
    spot: Option<f64>,
    strike: f64,
    #[serde(default, alias = "time_to_expiry_years")]
    time_to_expiry_years: Option<f64>,
    #[serde(default)]
    days: Option<f64>,
    #[serde(default, alias = "expiration_iso")]
    expiration_iso: Option<String>,
    right: String,
    #[serde(default)]
    quantity: Option<i32>,
    #[serde(default)]
    multiplier: Option<f64>,
    #[serde(default, alias = "market_price")]
    market_price: Option<f64>,
    #[serde(default)]
    bid: Option<f64>,
    #[serde(default)]
    ask: Option<f64>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ExportPayoffRequest {
    LegsOnly(Vec<ExportLegInput>),
    Object {
        #[serde(default)]
        symbol: Option<String>,
        #[serde(default)]
        spot: Option<f64>,
        #[serde(default, alias = "valuationTimestampUtc", alias = "valuation_timestamp_utc")]
        valuation_timestamp_utc: Option<String>,
        #[serde(default, alias = "risk_free_rate")]
        rate: Option<f64>,
        #[serde(default, alias = "rateCurve", alias = "rate_curve")]
        rate_curve: Option<Vec<RatePointInput>>,
        #[serde(default, alias = "discreteDividends", alias = "discrete_dividends")]
        discrete_dividends: Option<Vec<DividendInput>>,
        #[serde(default)]
        config: Option<EngineConfig>,
        #[serde(default, alias = "quotes")]
        legs: Vec<ExportLegInput>,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SchemaPayoffPayload<'a> {
    schema_version: &'a str,
    source_engine: &'a str,
    symbol: &'a str,
    spot: f64,
    valuation_timestamp_utc: &'a str,
    rate_curve: Vec<SchemaRatePoint>,
    discrete_dividends: Vec<SchemaDividend>,
    legs: &'a [PayoffStudioLeg],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SchemaRatePoint {
    tenor_years: f64,
    rate: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SchemaDividend {
    time_years: f64,
    amount: f64,
}

fn parse_right_str(s: &str) -> Result<OptionRight, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "call" | "c" | "0" => Ok(OptionRight::Call),
        "put" | "p" | "1" => Ok(OptionRight::Put),
        other => Err(format!("invalid option right '{other}'")),
    }
}

fn unix_secs_to_iso8601(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

fn finite_or_zero(v: f64) -> f64 {
    if v.is_finite() { v } else { 0.0 }
}

async fn export_payoff_handler(headers: HeaderMap, Json(req): Json<ExportPayoffRequest>) -> Response {
    let policy = policy_from_headers(&headers);
    if let Err(e) = policy.require(greeks_cap::PAYOFF_INTEROP) {
        return entitlement_forbidden(e);
    }
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let (mut symbol, mut spot, val_ts, rate_val, rc_opt, dd_opt, cfg_opt, leg_inputs) = match req
    {
        ExportPayoffRequest::LegsOnly(legs) => (
            None,
            None,
            unix_secs_to_iso8601(now_secs),
            0.05,
            None,
            None,
            None,
            legs,
        ),
        ExportPayoffRequest::Object {
            symbol,
            spot,
            valuation_timestamp_utc,
            rate,
            rate_curve,
            discrete_dividends,
            config,
            legs,
        } => (
            symbol,
            spot,
            valuation_timestamp_utc.unwrap_or_else(|| unix_secs_to_iso8601(now_secs)),
            rate.unwrap_or(0.05),
            rate_curve,
            discrete_dividends,
            config,
            legs,
        ),
    };

    if leg_inputs.is_empty() {
        return bad_request("at least one leg/quote is required");
    }

    if symbol.is_none() {
        symbol = leg_inputs.iter().find_map(|l| l.symbol.clone());
    }
    let final_symbol = symbol.unwrap_or_else(|| "UNDERLYING".to_string());

    if spot.is_none() {
        spot = leg_inputs.iter().find_map(|l| l.spot);
    }
    let Some(final_spot) = spot else {
        return bad_request("spot must be provided at top level or per leg");
    };
    if !final_spot.is_finite() || final_spot <= 0.0 {
        return bad_request("spot must be > 0");
    }

    let mut config = cfg_opt.unwrap_or_default();
    if let Some(divs) = dd_opt {
        config.discrete_dividends = divs
            .into_iter()
            .map(|d| DiscreteDividend {
                time_years: d.time_years,
                amount: d.amount,
            })
            .collect();
    }

    let rate_points: Vec<RatePoint> = match rc_opt {
        Some(pts) if !pts.is_empty() => pts
            .into_iter()
            .map(|p| RatePoint {
                tenor_years: p.tenor_years,
                rate: p.rate,
            })
            .collect(),
        _ => vec![
            RatePoint {
                tenor_years: 0.0,
                rate: rate_val,
            },
            RatePoint {
                tenor_years: 1.0,
                rate: rate_val,
            },
        ],
    };
    let rate_provider =
        match TermStructureRateProvider::new(rate_points.clone(), RateInterpolation::LinearRate) {
            Ok(p) => p,
            Err(e) => return bad_request(format!("invalid rate curve: {e}")),
        };

    let mut legs = Vec::with_capacity(leg_inputs.len());
    for (idx, leg) in leg_inputs.into_iter().enumerate() {
        let right = match parse_right_str(&leg.right) {
            Ok(r) => r,
            Err(e) => return bad_request(e),
        };
        let leg_spot = leg.spot.unwrap_or(final_spot);
        let t = match (leg.time_to_expiry_years, leg.days) {
            (Some(tv), _) => tv,
            (None, Some(d)) => d / config.day_count.theta_divisor(),
            (None, None) => {
                return bad_request(format!("leg {idx} missing time_to_expiry_years or days"));
            }
        };
        let qty = leg.quantity.unwrap_or(1);
        if qty == 0 {
            return bad_request(format!("leg {idx} quantity cannot be 0"));
        }
        let mult = leg.multiplier.unwrap_or(100.0);
        let mark_price = leg
            .market_price
            .or_else(|| match (leg.bid, leg.ask) {
                (Some(b), Some(a)) if b >= 0.0 && a >= b => Some(0.5 * (b + a)),
                _ => None,
            })
            .unwrap_or(0.0);

        let quote = OptionQuote {
            symbol: leg.symbol.unwrap_or_else(|| final_symbol.clone()),
            spot: leg_spot,
            strike: leg.strike,
            time_to_expiry_years: t,
            right,
            market_price: mark_price,
            bid: leg.bid,
            ask: leg.ask,
        };
        let out = compute(&quote, &config, &rate_provider, None);
        let exp_iso = leg.expiration_iso.unwrap_or_else(|| {
            let exp_secs =
                now_secs.saturating_add((t.max(0.0) * 365.0 * 86_400.0).round() as u64);
            unix_secs_to_iso8601(exp_secs)[..10].to_string()
        });
        let contract_id = leg.contract_id.unwrap_or_else(|| {
            let side = match right {
                OptionRight::Call => 'C',
                OptionRight::Put => 'P',
            };
            format!("{}_{}_{}{:.0}", quote.symbol, exp_iso, side, leg.strike)
        });

        legs.push(PayoffStudioLeg {
            contract_id,
            right,
            strike: leg.strike,
            expiration_iso: exp_iso,
            time_to_expiry_years: t,
            quantity: qty,
            multiplier: mult,
            mark_price: mark_price.max(0.0),
            theoretical_price: finite_or_zero(out.theoretical_price).max(0.0),
            implied_volatility: out
                .implied_volatility
                .is_finite()
                .then_some(out.implied_volatility),
            greeks: PayoffStudioGreeks {
                delta: finite_or_zero(out.delta),
                gamma: finite_or_zero(out.gamma),
                vega: finite_or_zero(out.vega),
                theta: finite_or_zero(out.theta),
                rho: finite_or_zero(out.rho),
                vanna: finite_or_zero(out.vanna),
                volga: finite_or_zero(out.volga),
                charm: finite_or_zero(out.charm),
                speed: finite_or_zero(out.speed),
                zomma: finite_or_zero(out.zomma),
                color: finite_or_zero(out.color),
            },
        });
    }

    let payload = PayoffStudioInteropPayload {
        schema_version: "1.0".to_string(),
        source_engine: "options-greeks-engine".to_string(),
        symbol: final_symbol,
        spot: final_spot,
        valuation_timestamp_utc: val_ts,
        rate_curve: rate_points,
        discrete_dividends: config.discrete_dividends,
        legs,
    };

    let schema_view = SchemaPayoffPayload {
        schema_version: &payload.schema_version,
        source_engine: &payload.source_engine,
        symbol: &payload.symbol,
        spot: payload.spot,
        valuation_timestamp_utc: &payload.valuation_timestamp_utc,
        rate_curve: payload
            .rate_curve
            .iter()
            .map(|p| SchemaRatePoint {
                tenor_years: p.tenor_years,
                rate: p.rate,
            })
            .collect(),
        discrete_dividends: payload
            .discrete_dividends
            .iter()
            .map(|d| SchemaDividend {
                time_years: d.time_years,
                amount: d.amount,
            })
            .collect(),
        legs: &payload.legs,
    };

    Json(schema_view).into_response()
}

async fn openapi_handler() -> Json<Value> {
    Json(json!({
        "openapi": "3.1.0",
        "info": {
            "title": "options-greeks-engine API",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "Institutional options pricing, 11-Greek analytical/tree analytics, SVI calibration, Payoff Studio interop, and unthrottled JSON/binary WebSocket streaming."
        },
        "paths": {
            "/health": {
                "get": {
                    "summary": "Service health check",
                    "responses": {
                        "200": {
                            "description": "OK",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/HealthResponse" } } }
                        }
                    }
                }
            },
            "/api/v1/openapi.json": {
                "get": {
                    "summary": "OpenAPI 3.1 specification",
                    "responses": { "200": { "description": "OpenAPI JSON document" } }
                }
            },
            "/api/v1/price": {
                "post": {
                    "summary": "Price a single option quote and compute IV + 11 Greeks",
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/PriceRequest" } } }
                    },
                    "responses": {
                        "200": {
                            "description": "Computed Greeks output",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/GreeksOutput" } } }
                        }
                    }
                }
            },
            "/api/v1/chain": {
                "post": {
                    "summary": "Evaluate an option chain in parallel with optional rate curve and discrete dividends",
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ChainRequest" } } }
                    },
                    "responses": {
                        "200": {
                            "description": "Batch chain outputs and elapsed microseconds",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ChainResponse" } } }
                        }
                    }
                }
            },
            "/api/v1/iv": {
                "post": {
                    "summary": "Isolated European/American implied volatility inversion endpoint",
                    "responses": { "200": { "description": "Implied volatility JSON" } }
                }
            },
            "/api/v1/hv": {
                "post": {
                    "summary": "Isolated Historical Volatility (Close-to-Close, Parkinson, Garman-Klass, Yang-Zhang)",
                    "responses": { "200": { "description": "Volatility estimators JSON" } }
                }
            },
            "/api/v1/svi-fit": {
                "post": {
                    "summary": "Calibrate Gatheral raw-SVI smile parameters with Durrleman butterfly arbitrage checks",
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/SviFitRequest" } } }
                    },
                    "responses": {
                        "200": {
                            "description": "SVI fit report",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/SviFitReport" } } }
                        }
                    }
                }
            },
            "/api/v1/export/payoff-studio": {
                "post": {
                    "summary": "Export multi-leg strategy payload conforming to schemas/payoff-studio-interop.v1.json",
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "type": "object" } } }
                    },
                    "responses": {
                        "200": {
                            "description": "PayoffStudioInteropPayload v1.0",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/PayoffStudioInteropPayload" } } }
                        }
                    }
                }
            },
            "/ws/v1/stream": {
                "get": {
                    "summary": "Stateful per-connection ChainBook WebSocket (text JSON ops + 56-byte/160-byte binary LE frames)",
                    "responses": { "101": { "description": "WebSocket Switching Protocols" } }
                }
            }
        },
        "components": {
            "schemas": {
                "HealthResponse": {
                    "type": "object",
                    "properties": {
                        "status": { "type": "string" },
                        "version": { "type": "string" },
                        "engine": { "type": "string" }
                    }
                },
                "OptionQuote": {
                    "type": "object",
                    "required": ["symbol", "spot", "strike", "time_to_expiry_years", "right", "market_price"],
                    "properties": {
                        "symbol": { "type": "string" },
                        "spot": { "type": "number" },
                        "strike": { "type": "number" },
                        "time_to_expiry_years": { "type": "number" },
                        "right": { "type": "string", "enum": ["Call", "Put"] },
                        "market_price": { "type": "number" },
                        "bid": { "type": ["number", "null"] },
                        "ask": { "type": ["number", "null"] }
                    }
                },
                "RatePoint": {
                    "type": "object",
                    "required": ["tenorYears", "rate"],
                    "properties": {
                        "tenorYears": { "type": "number" },
                        "rate": { "type": "number" }
                    }
                },
                "DiscreteDividend": {
                    "type": "object",
                    "required": ["timeYears", "amount"],
                    "properties": {
                        "timeYears": { "type": "number" },
                        "amount": { "type": "number" }
                    }
                },
                "EngineConfig": {
                    "type": "object",
                    "properties": {
                        "model": { "type": "string", "enum": ["BlackScholesMerton", "CoxRossRubinstein", "LeisenReimer", "BjerksundStensland2002"] },
                        "tree_steps": { "type": "integer" },
                        "vol_source": { "type": "string", "enum": ["Implied", "Historical", "InputOverride"] },
                        "implied_vol_mode": { "type": "string", "enum": ["Precise", "LegacyGridDisplayOnly", "LegacyGridStrict"] },
                        "day_count": { "type": "string", "enum": ["Act365", "Act252", "IntradayMarketMinutes"] },
                        "dividend_yield": { "type": "number" },
                        "historical_volatility": { "type": "number" },
                        "override_volatility": { "type": ["number", "null"] }
                    }
                },
                "PriceRequest": {
                    "type": "object",
                    "properties": {
                        "quote": { "$ref": "#/components/schemas/OptionQuote" },
                        "config": { "$ref": "#/components/schemas/EngineConfig" },
                        "rate": { "type": "number" },
                        "rateCurve": { "type": "array", "items": { "$ref": "#/components/schemas/RatePoint" } }
                    }
                },
                "ChainRequest": {
                    "type": "object",
                    "required": ["quotes"],
                    "properties": {
                        "quotes": { "type": "array", "items": { "$ref": "#/components/schemas/OptionQuote" } },
                        "config": { "$ref": "#/components/schemas/EngineConfig" },
                        "rate": { "type": "number" },
                        "rateCurve": { "type": "array", "items": { "$ref": "#/components/schemas/RatePoint" } },
                        "discreteDividends": { "type": "array", "items": { "$ref": "#/components/schemas/DiscreteDividend" } }
                    }
                },
                "ChainResponse": {
                    "type": "object",
                    "properties": {
                        "outputs": { "type": "array", "items": { "$ref": "#/components/schemas/GreeksOutput" } },
                        "elapsedUs": { "type": "integer" }
                    }
                },
                "GreeksOutput": {
                    "type": "object",
                    "properties": {
                        "theoretical_price": { "type": "number" },
                        "implied_volatility": { "type": ["number", "null"] },
                        "historical_volatility": { "type": "number" },
                        "volatility_used": { "type": "number" },
                        "delta": { "type": "number" },
                        "gamma": { "type": "number" },
                        "theta": { "type": "number" },
                        "vega": { "type": "number" },
                        "rho": { "type": "number" },
                        "vanna": { "type": "number" },
                        "volga": { "type": "number" },
                        "charm": { "type": "number" },
                        "speed": { "type": "number" },
                        "zomma": { "type": "number" },
                        "color": { "type": "number" },
                        "early_exercise_optimal": { "type": "boolean" },
                        "status": { "type": "string" }
                    }
                },
                "SviFitRequest": {
                    "type": "object",
                    "required": ["strikes", "ivs", "forward", "time_to_expiry_years"],
                    "properties": {
                        "strikes": { "type": "array", "items": { "type": "number" } },
                        "ivs": { "type": "array", "items": { "type": "number" } },
                        "forward": { "type": "number" },
                        "time_to_expiry_years": { "type": "number" }
                    }
                },
                "SviFitReport": {
                    "type": "object",
                    "properties": {
                        "params": { "type": "object" },
                        "points": { "type": "array", "items": { "type": "object" } }
                    }
                },
                "PayoffStudioInteropPayload": {
                    "type": "object",
                    "properties": {
                        "schemaVersion": { "type": "string" },
                        "sourceEngine": { "type": "string" },
                        "symbol": { "type": "string" },
                        "spot": { "type": "number" },
                        "valuationTimestampUtc": { "type": "string" },
                        "rateCurve": { "type": "array", "items": { "$ref": "#/components/schemas/RatePoint" } },
                        "discreteDividends": { "type": "array", "items": { "$ref": "#/components/schemas/DiscreteDividend" } },
                        "legs": { "type": "array", "items": { "type": "object" } }
                    }
                }
            }
        }
    }))
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum WsCommand {
    Configure {
        #[serde(default = "default_model")]
        model: PricingModel,
        #[serde(default = "default_steps")]
        tree_steps: usize,
        #[serde(default)]
        max_spread_ratio: Option<f64>,
    },
    RegisterUnderlying {
        initial_spot: f64,
        #[serde(default)]
        dividend_yield: f64,
        #[serde(default = "default_hv")]
        historical_volatility: f64,
    },
    RegisterContract {
        #[serde(alias = "underlying_id")]
        underlying: u32,
        strike: f64,
        time_to_expiry_years: f64,
        right: String,
        #[serde(alias = "rate", default = "default_rate")]
        risk_free_rate: f64,
    },
    OptionTick {
        #[serde(alias = "contract_id")]
        contract: u32,
        bid: f64,
        ask: f64,
        #[serde(default)]
        bid_size: f64,
        #[serde(default)]
        ask_size: f64,
        #[serde(default)]
        last: f64,
        #[serde(default)]
        ts_ns: u64,
    },
    UnderlyingTick {
        #[serde(alias = "underlying_id")]
        underlying: u32,
        spot: f64,
        #[serde(default)]
        ts_ns: u64,
        #[serde(default = "default_spot_mode")]
        mode: SpotTickMode,
    },
}

fn default_model() -> PricingModel {
    PricingModel::BlackScholesMerton
}

fn default_steps() -> usize {
    101
}

fn default_hv() -> f64 {
    0.25
}

fn default_rate() -> f64 {
    0.05
}

fn default_spot_mode() -> SpotTickMode {
    SpotTickMode::StickyVolFastReprice
}

fn dummy_tick_event() -> GreeksTickEvent {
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
    }
}

/// Decodes a 56-byte `GreeksMarketTickC`-compatible little-endian frame.
struct BinaryTickFrame {
    tick_kind: u8,
    spot_mode: u8,
    handle_id: u32,
    ts_ns: u64,
    f0: f64,
    f1: f64,
    f2: f64,
    f3: f64,
    f4: f64,
}

#[inline]
fn decode_tick_frame_56(chunk: &[u8]) -> BinaryTickFrame {
    BinaryTickFrame {
        tick_kind: chunk[0],
        spot_mode: chunk[1],
        handle_id: u32::from_le_bytes(chunk[4..8].try_into().unwrap()),
        ts_ns: u64::from_le_bytes(chunk[8..16].try_into().unwrap()),
        f0: f64::from_le_bytes(chunk[16..24].try_into().unwrap()),
        f1: f64::from_le_bytes(chunk[24..32].try_into().unwrap()),
        f2: f64::from_le_bytes(chunk[32..40].try_into().unwrap()),
        f3: f64::from_le_bytes(chunk[40..48].try_into().unwrap()),
        f4: f64::from_le_bytes(chunk[48..56].try_into().unwrap()),
    }
}

/// Encodes a `GreeksTickEvent` into a 160-byte `GreeksTickEventC`-compatible little-endian frame.
#[inline]
fn encode_event_frame_160(ev: &GreeksTickEvent, dst: &mut Vec<u8>) {
    dst.extend_from_slice(&ev.contract.0.to_le_bytes());
    dst.push(ev.quality as u8);
    dst.extend_from_slice(&[0u8; 3]);
    dst.extend_from_slice(&ev.seq_no.to_le_bytes());
    dst.extend_from_slice(&ev.ts_ns.to_le_bytes());
    dst.extend_from_slice(&ev.mark_price.to_le_bytes());

    let o = &ev.output;
    for val in [
        o.theoretical_price,
        o.implied_volatility,
        o.historical_volatility,
        o.volatility_used,
        o.delta,
        o.gamma,
        o.theta,
        o.vega,
        o.rho,
        o.vanna,
        o.volga,
        o.charm,
        o.speed,
        o.zomma,
        o.color,
    ] {
        dst.extend_from_slice(&val.to_le_bytes());
    }
    dst.push(u8::from(o.early_exercise_optimal));
    dst.push(o.status as u8);
    dst.extend_from_slice(&[0u8; 6]);
}

async fn ws_stream_handler(ws: WebSocketUpgrade) -> impl IntoResponse {
    ws.on_upgrade(handle_ws_connection)
}

async fn handle_ws_connection(mut socket: WebSocket) {
    let mut book = ChainBook::new(
        PricingModel::BlackScholesMerton,
        101,
        DayCountConvention::Act365,
        MarkPricePolicy::Mid,
    );
    let mut underlying_count: u32 = 0;
    let mut event_buf: Vec<GreeksTickEvent> = Vec::with_capacity(256);
    let mut bin_out: Vec<u8> = Vec::with_capacity(160 * 64);

    while let Some(Ok(msg)) = socket.next().await {
        match msg {
            Message::Text(text) => {
                let reply = match serde_json::from_str::<WsCommand>(&text) {
                    Ok(WsCommand::Configure {
                        model,
                        tree_steps,
                        max_spread_ratio,
                    }) => {
                        book.set_model(model, tree_steps.max(5));
                        if let Some(r) = max_spread_ratio {
                            book.set_max_spread_ratio(r);
                        }
                        json!({ "op": "configured" }).to_string()
                    }
                    Ok(WsCommand::RegisterUnderlying {
                        initial_spot,
                        dividend_yield,
                        historical_volatility,
                    }) => {
                        let uid = book.register_underlying(
                            initial_spot,
                            dividend_yield,
                            historical_volatility,
                        );
                        underlying_count += 1;
                        json!({ "op": "underlying_registered", "underlying_id": uid.0 })
                            .to_string()
                    }
                    Ok(WsCommand::RegisterContract {
                        underlying,
                        strike,
                        time_to_expiry_years,
                        right,
                        risk_free_rate,
                    }) => {
                        if underlying >= underlying_count {
                            json!({ "op": "error", "message": format!("unknown underlying_id {underlying}") }).to_string()
                        } else {
                            match parse_right_str(&right) {
                                Ok(parsed_right) => {
                                    let rp = FlatRateProvider::new(risk_free_rate);
                                    let cid = book.register_contract(
                                        UnderlyingId(underlying),
                                        strike,
                                        time_to_expiry_years,
                                        parsed_right,
                                        &rp,
                                    );
                                    json!({ "op": "contract_registered", "contract_id": cid.0 })
                                        .to_string()
                                }
                                Err(e) => json!({ "op": "error", "message": e }).to_string(),
                            }
                        }
                    }
                    Ok(WsCommand::OptionTick {
                        contract,
                        bid,
                        ask,
                        bid_size,
                        ask_size,
                        last,
                        ts_ns,
                    }) => {
                        if (contract as usize) >= book.contract_count() {
                            json!({ "op": "error", "message": format!("unknown contract_id {contract}") }).to_string()
                        } else {
                            let ev = book.on_option_tick(
                                ContractId(contract),
                                bid,
                                ask,
                                bid_size,
                                ask_size,
                                last,
                                ts_ns,
                            );
                            serde_json::to_string(&ev).unwrap_or_default()
                        }
                    }
                    Ok(WsCommand::UnderlyingTick {
                        underlying,
                        spot,
                        ts_ns,
                        mode,
                    }) => {
                        if underlying >= underlying_count {
                            json!({ "op": "error", "message": format!("unknown underlying_id {underlying}") }).to_string()
                        } else {
                            let cap = book.contract_count().max(1);
                            if event_buf.len() < cap {
                                event_buf.resize(cap, dummy_tick_event());
                            }
                            let n = book.on_underlying_tick(
                                UnderlyingId(underlying),
                                spot,
                                ts_ns,
                                mode,
                                &mut event_buf,
                            );
                            serde_json::to_string(&event_buf[..n]).unwrap_or_default()
                        }
                    }
                    Err(e) => json!({ "op": "error", "message": format!("invalid command: {e}") })
                        .to_string(),
                };
                if socket.send(Message::Text(reply.into())).await.is_err() {
                    break;
                }
            }
            Message::Binary(bytes) => {
                if bytes.is_empty() || bytes.len() % 56 != 0 {
                    let err = json!({
                        "op": "error",
                        "message": format!("binary tick frame must be a non-zero multiple of 56 bytes (got {})", bytes.len())
                    })
                    .to_string();
                    if socket.send(Message::Text(err.into())).await.is_err() {
                        break;
                    }
                    continue;
                }

                bin_out.clear();
                for chunk in bytes.chunks_exact(56) {
                    let f = decode_tick_frame_56(chunk);
                    if f.tick_kind == 0 {
                        if (f.handle_id as usize) < book.contract_count() {
                            let ev = book.on_option_tick(
                                ContractId(f.handle_id),
                                f.f0,
                                f.f1,
                                f.f2,
                                f.f3,
                                f.f4,
                                f.ts_ns,
                            );
                            encode_event_frame_160(&ev, &mut bin_out);
                        }
                    } else if f.handle_id < underlying_count {
                        let mode = if f.spot_mode == 1 {
                            SpotTickMode::ExactWarmReinvert
                        } else {
                            SpotTickMode::StickyVolFastReprice
                        };
                        let cap = book.contract_count().max(1);
                        if event_buf.len() < cap {
                            event_buf.resize(cap, dummy_tick_event());
                        }
                        let n = book.on_underlying_tick(
                            UnderlyingId(f.handle_id),
                            f.f0,
                            f.ts_ns,
                            mode,
                            &mut event_buf,
                        );
                        for ev in &event_buf[..n] {
                            encode_event_frame_160(ev, &mut bin_out);
                        }
                    }
                }
                if !bin_out.is_empty()
                    && socket
                        .send(Message::Binary(bin_out.clone().into()))
                        .await
                        .is_err()
                {
                    break;
                }
            }
            Message::Ping(payload) => {
                if socket.send(Message::Pong(payload)).await.is_err() {
                    break;
                }
            }
            Message::Close(_) => break,
            Message::Pong(_) => {}
        }
    }
}

pub fn build_router() -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/api/v1/openapi.json", get(openapi_handler))
        .route("/api/v1/price", post(price_handler))
        .route("/api/v1/chain", post(chain_handler))
        .route("/api/v1/iv", post(iv_handler))
        .route("/api/v1/hv", post(hv_handler))
        .route("/api/v1/svi-fit", post(svi_fit_handler))
        .route("/api/v1/export/payoff-studio", post(export_payoff_handler))
        .route("/ws/v1/stream", get(ws_stream_handler))
        .layer(CorsLayer::permissive())
}

#[tokio::main]
async fn main() {
    let args = Args::parse();
    let bind_addr = args
        .bind
        .or_else(|| std::env::var("GREEKS_BIND").ok())
        .unwrap_or_else(|| "127.0.0.1:8787".to_string());
    let addr: SocketAddr = bind_addr.parse().unwrap_or_else(|e| {
        eprintln!("invalid bind address '{bind_addr}': {e}");
        std::process::exit(1);
    });

    let app = build_router();

    let listener = tokio::net::TcpListener::bind(addr).await.unwrap_or_else(|e| {
        eprintln!("failed to bind {addr}: {e}");
        std::process::exit(1);
    });
    println!("greeks-server listening on http://{addr}");
    if let Err(e) = axum::serve(listener, app).await {
        eprintln!("server error: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    async fn post_json(app: &Router, uri: &str, body: Value, tier: Option<&str>) -> (StatusCode, Value) {
        let mut b = Request::builder()
            .method("POST")
            .uri(uri)
            .header("content-type", "application/json");
        if let Some(t) = tier {
            b = b.header("x-entitlement-tier", t);
        }
        let req = b.body(Body::from(body.to_string())).unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 1_048_576).await.unwrap();
        let val = serde_json::from_slice(&bytes).unwrap_or(json!({}));
        (status, val)
    }

    #[tokio::test]
    async fn isolated_iv_hv_and_rbac_403_enforcement() {
        let app = build_router();

        // Isolated IV works on dma_basic
        let (st, iv_res) = post_json(
            &app,
            "/api/v1/iv",
            json!({
                "marketPrice": 8.45,
                "spot": 500.0,
                "strike": 505.0,
                "timeToExpiryYears": 30.0 / 365.0,
                "rate": 0.045,
                "dividendYield": 0.01,
                "right": "Call"
            }),
            Some("dma_basic"),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(iv_res["converged"].as_bool().unwrap());

        // Isolated HV and SVI blocked on dma_basic with HTTP 403
        let (st_svi, err_svi) = post_json(
            &app,
            "/api/v1/svi-fit",
            json!({
                "strikes": [90.0, 100.0, 110.0],
                "ivs": [0.22, 0.20, 0.21],
                "forward": 100.0,
                "timeToExpiryYears": 0.1
            }),
            Some("dma_basic"),
        )
        .await;
        assert_eq!(st_svi, StatusCode::FORBIDDEN);
        assert_eq!(err_svi["requiredCapability"], "svi_surface");

        // Isolated HV succeeds on electronic_cob
        let (st_hv, hv_res) = post_json(
            &app,
            "/api/v1/hv",
            json!({
                "bars": [
                    { "open": 100.0, "high": 101.5, "low": 99.5, "close": 101.0 },
                    { "open": 101.0, "high": 102.0, "low": 100.2, "close": 100.5 },
                    { "open": 100.5, "high": 102.5, "low": 100.0, "close": 102.0 },
                    { "open": 102.0, "high": 103.0, "low": 101.0, "close": 101.8 }
                ]
            }),
            Some("electronic_cob"),
        )
        .await;
        assert_eq!(st_hv, StatusCode::OK);
        assert!(hv_res["yangZhang"].as_f64().unwrap() > 0.0);
    }
}
