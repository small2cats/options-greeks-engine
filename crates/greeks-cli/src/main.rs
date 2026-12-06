use clap::{Parser, Subcommand, ValueEnum};
use greeks_core::models::{
    DayCountConvention, DiscreteDividend, GreeksOutput, ImpliedVolMode, OptionQuote, OptionRight,
    PricingModel, VolatilitySource,
};
use greeks_core::providers::{
    FlatRateProvider, InterestRateProvider, RateInterpolation, RatePoint,
    TermStructureRateProvider,
};
use greeks_core::streaming::{
    ChainBook, ContractId, GreeksTickEvent, MarkPricePolicy, MarketTick, SpotTickMode,
    UnderlyingId,
};
use greeks_core::{EngineConfig, PayoffStudioGreeks, PayoffStudioInteropPayload, PayoffStudioLeg, compute, compute_chain};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, BufRead, BufWriter, Read, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Parser)]
#[command(
    name = "greeks-cli",
    version,
    about = "CLI pricer, batch chain evaluator, unthrottled NDJSON streaming pipe, and Payoff Studio exporter"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Price a single option contract and compute IV + 11 Greeks
    Price {
        #[arg(long)]
        spot: f64,
        #[arg(long)]
        strike: f64,
        #[arg(long, required_unless_present = "days")]
        t: Option<f64>,
        #[arg(long, required_unless_present = "t", conflicts_with = "t")]
        days: Option<f64>,
        #[arg(long)]
        market_price: Option<f64>,
        #[arg(long, value_enum, default_value_t = RightArg::Call)]
        right: RightArg,
        #[arg(long, value_enum, default_value_t = ModelArg::Bsm)]
        model: ModelArg,
        #[arg(long, default_value_t = 101)]
        steps: usize,
        #[arg(long, default_value_t = 0.05)]
        rate: f64,
        #[arg(long, default_value_t = 0.0)]
        div: f64,
        #[arg(long, default_value_t = 0.25)]
        hv: f64,
        #[arg(long)]
        override_vol: Option<f64>,
        #[arg(long, value_enum, default_value_t = DayCountArg::Act365)]
        day_count: DayCountArg,
        #[arg(long, value_enum, default_value_t = IvModeArg::Precise)]
        iv_mode: IvModeArg,
        #[arg(long, default_value = "OPT")]
        symbol: String,
        #[arg(long)]
        json: bool,
    },
    /// Evaluate an option chain from CSV or JSON in parallel
    Chain {
        /// Input CSV or JSON path (reads stdin if omitted)
        #[arg(short, long)]
        input: Option<PathBuf>,
        /// Optional positional input path
        #[arg(value_name = "INPUT_FILE", conflicts_with = "input")]
        file: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = ModelArg::Bsm)]
        model: ModelArg,
        #[arg(long, default_value_t = 101)]
        steps: usize,
        #[arg(long, default_value_t = 0.05)]
        rate: f64,
        #[arg(long, default_value_t = 0.0)]
        div: f64,
        #[arg(long, default_value_t = 0.25)]
        hv: f64,
        #[arg(long, value_enum, default_value_t = DayCountArg::Act365)]
        day_count: DayCountArg,
        #[arg(long, value_enum, default_value_t = IvModeArg::Precise)]
        iv_mode: IvModeArg,
        #[arg(long, value_enum, default_value_t = OutputFormatArg::Table)]
        format: OutputFormatArg,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Unthrottled line-by-line NDJSON tick stream on stdin -> stdout via ChainBook
    Stream {
        #[arg(long, value_enum, default_value_t = ModelArg::Bsm)]
        model: ModelArg,
        #[arg(long, default_value_t = 101)]
        steps: usize,
        #[arg(long, value_enum, default_value_t = DayCountArg::Act365)]
        day_count: DayCountArg,
        #[arg(long, value_enum, default_value_t = MarkPolicyArg::Mid)]
        mark_policy: MarkPolicyArg,
        #[arg(long, default_value_t = 0.75)]
        max_spread_ratio: f64,
    },
    /// Convert input chain/legs JSON into PayoffStudioInteropPayload (payoff-studio-interop.v1.json)
    PayoffExport {
        #[arg(short, long)]
        input: Option<PathBuf>,
        #[arg(value_name = "INPUT_FILE", conflicts_with = "input")]
        file: Option<PathBuf>,
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(long, default_value_t = 0.05)]
        rate: f64,
        #[arg(long, value_enum, default_value_t = ModelArg::Bsm)]
        model: ModelArg,
        #[arg(long, default_value_t = 101)]
        steps: usize,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum RightArg {
    Call,
    Put,
}

impl From<RightArg> for OptionRight {
    fn from(value: RightArg) -> Self {
        match value {
            RightArg::Call => OptionRight::Call,
            RightArg::Put => OptionRight::Put,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum ModelArg {
    Bsm,
    Crr,
    Lr,
    Bs2002,
}

impl From<ModelArg> for PricingModel {
    fn from(value: ModelArg) -> Self {
        match value {
            ModelArg::Bsm => PricingModel::BlackScholesMerton,
            ModelArg::Crr => PricingModel::CoxRossRubinstein,
            ModelArg::Lr => PricingModel::LeisenReimer,
            ModelArg::Bs2002 => PricingModel::BjerksundStensland2002,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum DayCountArg {
    Act365,
    Act252,
    #[value(name = "0dte")]
    ZeroDte,
}

impl From<DayCountArg> for DayCountConvention {
    fn from(value: DayCountArg) -> Self {
        match value {
            DayCountArg::Act365 => DayCountConvention::Act365,
            DayCountArg::Act252 => DayCountConvention::Act252,
            DayCountArg::ZeroDte => DayCountConvention::IntradayMarketMinutes,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum IvModeArg {
    Precise,
    LegacyDisplay,
    LegacyStrict,
}

impl From<IvModeArg> for ImpliedVolMode {
    fn from(value: IvModeArg) -> Self {
        match value {
            IvModeArg::Precise => ImpliedVolMode::Precise,
            IvModeArg::LegacyDisplay => ImpliedVolMode::LegacyGridDisplayOnly,
            IvModeArg::LegacyStrict => ImpliedVolMode::LegacyGridStrict,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum OutputFormatArg {
    Table,
    Json,
    Csv,
}

#[derive(Clone, Copy, ValueEnum)]
enum MarkPolicyArg {
    Mid,
    Microprice,
    WeightedMid,
    Last,
}

impl From<MarkPolicyArg> for MarkPricePolicy {
    fn from(value: MarkPolicyArg) -> Self {
        match value {
            MarkPolicyArg::Mid => MarkPricePolicy::Mid,
            MarkPolicyArg::Microprice => MarkPricePolicy::Microprice,
            MarkPolicyArg::WeightedMid => MarkPricePolicy::WeightedMid,
            MarkPolicyArg::Last => MarkPricePolicy::Last,
        }
    }
}

fn read_input_text(path: Option<PathBuf>) -> Result<String, String> {
    match path {
        Some(p) => fs::read_to_string(&p)
            .map_err(|e| format!("failed to read {}: {e}", p.display())),
        None => {
            let mut buf = String::new();
            io::stdin()
                .read_to_string(&mut buf)
                .map_err(|e| format!("failed to read stdin: {e}"))?;
            Ok(buf)
        }
    }
}

fn write_output_text(path: Option<PathBuf>, text: &str) -> Result<(), String> {
    match path {
        Some(p) => fs::write(&p, text).map_err(|e| format!("failed to write {}: {e}", p.display())),
        None => {
            let mut out = io::stdout().lock();
            out.write_all(text.as_bytes())
                .and_then(|_| out.flush())
                .map_err(|e| format!("failed to write stdout: {e}"))
        }
    }
}

fn parse_right_str(s: &str) -> Result<OptionRight, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "call" | "c" | "0" => Ok(OptionRight::Call),
        "put" | "p" | "1" => Ok(OptionRight::Put),
        other => Err(format!("invalid option right '{other}' (expected call|put)")),
    }
}

#[derive(Deserialize)]
struct CsvQuoteRow {
    symbol: String,
    spot: f64,
    strike: f64,
    time_to_expiry_years: f64,
    right: String,
    market_price: f64,
    #[serde(default)]
    bid: Option<f64>,
    #[serde(default)]
    ask: Option<f64>,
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

#[derive(Deserialize)]
#[serde(untagged)]
enum ChainInputPayload {
    Quotes(Vec<OptionQuote>),
    Envelope {
        quotes: Vec<OptionQuote>,
        #[serde(default)]
        config: Option<EngineConfig>,
        #[serde(default)]
        rate: Option<f64>,
        #[serde(default, alias = "rateCurve")]
        rate_curve: Option<Vec<RatePointInput>>,
        #[serde(default, alias = "discreteDividends")]
        discrete_dividends: Option<Vec<DividendInput>>,
    },
}

#[derive(Serialize)]
struct ChainRowJson<'a> {
    symbol: &'a str,
    right: OptionRight,
    spot: f64,
    strike: f64,
    time_to_expiry_years: f64,
    market_price: f64,
    #[serde(flatten)]
    output: &'a GreeksOutput,
}

fn run_chain(
    input_path: Option<PathBuf>,
    model: ModelArg,
    steps: usize,
    rate: f64,
    div: f64,
    hv: f64,
    day_count: DayCountArg,
    iv_mode: IvModeArg,
    format: OutputFormatArg,
    output_path: Option<PathBuf>,
) -> Result<(), String> {
    let raw = read_input_text(input_path.clone())?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty input".to_string());
    }

    let mut config = EngineConfig {
        model: model.into(),
        tree_steps: steps.max(5),
        vol_source: VolatilitySource::Implied,
        implied_vol_mode: iv_mode.into(),
        day_count: day_count.into(),
        dividend_yield: div,
        historical_volatility: hv,
        override_volatility: None,
        discrete_dividends: Vec::new(),
    };
    let mut flat_rate = rate;
    let mut rate_curve: Option<Vec<RatePoint>> = None;

    let looks_json = input_path
        .as_ref()
        .and_then(|p| p.extension().and_then(|e| e.to_str()))
        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        || trimmed.starts_with('[')
        || trimmed.starts_with('{');

    let quotes: Vec<OptionQuote> = if looks_json {
        let parsed: ChainInputPayload =
            serde_json::from_str(trimmed).map_err(|e| format!("invalid JSON chain input: {e}"))?;
        match parsed {
            ChainInputPayload::Quotes(q) => q,
            ChainInputPayload::Envelope {
                quotes,
                config: cfg,
                rate: r,
                rate_curve: rc,
                discrete_dividends: dd,
            } => {
                if let Some(c) = cfg {
                    config = c;
                }
                if let Some(r_val) = r {
                    flat_rate = r_val;
                }
                if let Some(rc_vals) = rc {
                    rate_curve = Some(
                        rc_vals
                            .into_iter()
                            .map(|p| RatePoint {
                                tenor_years: p.tenor_years,
                                rate: p.rate,
                            })
                            .collect(),
                    );
                }
                if let Some(divs) = dd {
                    config.discrete_dividends = divs
                        .into_iter()
                        .map(|d| DiscreteDividend {
                            time_years: d.time_years,
                            amount: d.amount,
                        })
                        .collect();
                }
                quotes
            }
        }
    } else {
        let mut rdr = csv::ReaderBuilder::new()
            .trim(csv::Trim::All)
            .flexible(true)
            .from_reader(trimmed.as_bytes());
        let mut out = Vec::new();
        for rec in rdr.deserialize::<CsvQuoteRow>() {
            let row = rec.map_err(|e| format!("CSV parse error: {e}"))?;
            out.push(OptionQuote {
                symbol: row.symbol,
                spot: row.spot,
                strike: row.strike,
                time_to_expiry_years: row.time_to_expiry_years,
                right: parse_right_str(&row.right)?,
                market_price: row.market_price,
                bid: row.bid,
                ask: row.ask,
            });
        }
        out
    };

    let provider: Box<dyn InterestRateProvider> = if let Some(points) = rate_curve {
        Box::new(
            TermStructureRateProvider::new(points, RateInterpolation::LinearRate)
                .map_err(|e| format!("invalid rate curve: {e}"))?,
        )
    } else {
        Box::new(FlatRateProvider::new(flat_rate))
    };

    let outputs = compute_chain(&quotes, &config, provider.as_ref());

    let rendered = match format {
        OutputFormatArg::Json => {
            let rows: Vec<ChainRowJson<'_>> = quotes
                .iter()
                .zip(outputs.iter())
                .map(|(q, o)| ChainRowJson {
                    symbol: &q.symbol,
                    right: q.right,
                    spot: q.spot,
                    strike: q.strike,
                    time_to_expiry_years: q.time_to_expiry_years,
                    market_price: q.market_price,
                    output: o,
                })
                .collect();
            serde_json::to_string_pretty(&rows)
                .map_err(|e| format!("JSON serialize error: {e}"))?
                + "\n"
        }
        OutputFormatArg::Csv => {
            let mut wtr = csv::Writer::from_writer(Vec::new());
            wtr.write_record([
                "symbol",
                "right",
                "spot",
                "strike",
                "time_to_expiry_years",
                "market_price",
                "theoretical_price",
                "implied_volatility",
                "historical_volatility",
                "volatility_used",
                "delta",
                "gamma",
                "theta",
                "vega",
                "rho",
                "vanna",
                "volga",
                "charm",
                "speed",
                "zomma",
                "color",
                "early_exercise_optimal",
                "status",
            ])
            .map_err(|e| format!("CSV write error: {e}"))?;
            for (q, o) in quotes.iter().zip(outputs.iter()) {
                wtr.write_record([
                    q.symbol.clone(),
                    format!("{:?}", q.right),
                    format!("{:.6}", q.spot),
                    format!("{:.6}", q.strike),
                    format!("{:.8}", q.time_to_expiry_years),
                    format!("{:.6}", q.market_price),
                    format!("{:.8}", o.theoretical_price),
                    format!("{:.8}", o.implied_volatility),
                    format!("{:.8}", o.historical_volatility),
                    format!("{:.8}", o.volatility_used),
                    format!("{:.8}", o.delta),
                    format!("{:.8}", o.gamma),
                    format!("{:.8}", o.theta),
                    format!("{:.8}", o.vega),
                    format!("{:.8}", o.rho),
                    format!("{:.8}", o.vanna),
                    format!("{:.8}", o.volga),
                    format!("{:.8}", o.charm),
                    format!("{:.8}", o.speed),
                    format!("{:.8}", o.zomma),
                    format!("{:.8}", o.color),
                    o.early_exercise_optimal.to_string(),
                    format!("{:?}", o.status),
                ])
                .map_err(|e| format!("CSV write error: {e}"))?;
            }
            let bytes = wtr.into_inner().map_err(|e| format!("CSV flush error: {e}"))?;
            String::from_utf8(bytes).map_err(|e| format!("UTF-8 error: {e}"))?
        }
        OutputFormatArg::Table => {
            let mut s = String::new();
            s.push_str(&format!(
                "{:<10} {:<4} {:>9} {:>8} {:>9} {:>9} {:>8} {:>8} {:>8} {:>8} {:>8} {:>8} {:<16}\n",
                "SYMBOL", "SIDE", "STRIKE", "T(yr)", "MKT", "THEO", "IV%", "DELTA", "GAMMA", "VEGA", "THETA", "RHO", "STATUS"
            ));
            s.push_str(&"-".repeat(124));
            s.push('\n');
            for (q, o) in quotes.iter().zip(outputs.iter()) {
                let side = match q.right {
                    OptionRight::Call => "C",
                    OptionRight::Put => "P",
                };
                let iv_pct = if o.implied_volatility.is_finite() {
                    format!("{:.2}%", o.implied_volatility * 100.0)
                } else {
                    "NaN".to_string()
                };
                s.push_str(&format!(
                    "{:<10} {:<4} {:>9.2} {:>8.4} {:>9.4} {:>9.4} {:>8} {:>8.4} {:>8.5} {:>8.4} {:>8.4} {:>8.4} {:<16}\n",
                    q.symbol,
                    side,
                    q.strike,
                    q.time_to_expiry_years,
                    q.market_price,
                    o.theoretical_price,
                    iv_pct,
                    o.delta,
                    o.gamma,
                    o.vega,
                    o.theta,
                    o.rho,
                    format!("{:?}", o.status),
                ));
            }
            s
        }
    };

    write_output_text(output_path, &rendered)
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum StreamCommand {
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

fn default_hv() -> f64 {
    0.25
}

fn default_rate() -> f64 {
    0.05
}

fn default_spot_mode() -> SpotTickMode {
    SpotTickMode::StickyVolFastReprice
}

#[derive(Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum StreamControlAck {
    UnderlyingRegistered { underlying_id: u32 },
    ContractRegistered { contract_id: u32 },
    Error { message: String },
}

fn write_ndjson_line<T: Serialize>(out: &mut BufWriter<io::StdoutLock<'_>>, val: &T) -> Result<(), String> {
    serde_json::to_writer(&mut *out, val).map_err(|e| format!("JSON write error: {e}"))?;
    out.write_all(b"\n").map_err(|e| format!("stdout write error: {e}"))?;
    out.flush().map_err(|e| format!("stdout flush error: {e}"))
}

fn run_stream(
    model: ModelArg,
    steps: usize,
    day_count: DayCountArg,
    mark_policy: MarkPolicyArg,
    max_spread_ratio: f64,
) -> Result<(), String> {
    let mut book = ChainBook::new(model.into(), steps.max(5), day_count.into(), mark_policy.into());
    book.set_max_spread_ratio(max_spread_ratio);

    let mut underlying_count: u32 = 0;
    let mut event_buf: Vec<GreeksTickEvent> = Vec::with_capacity(1024);

    let stdin = io::stdin();
    let stdout = io::stdout();
    let reader = io::BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());

    for line_res in reader.lines() {
        let line = line_res.map_err(|e| format!("stdin read error: {e}"))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if let Ok(cmd) = serde_json::from_str::<StreamCommand>(trimmed) {
            match cmd {
                StreamCommand::RegisterUnderlying {
                    initial_spot,
                    dividend_yield,
                    historical_volatility,
                } => {
                    let uid = book.register_underlying(
                        initial_spot,
                        dividend_yield,
                        historical_volatility,
                    );
                    underlying_count += 1;
                    write_ndjson_line(
                        &mut writer,
                        &StreamControlAck::UnderlyingRegistered { underlying_id: uid.0 },
                    )?;
                }
                StreamCommand::RegisterContract {
                    underlying,
                    strike,
                    time_to_expiry_years,
                    right,
                    risk_free_rate,
                } => {
                    if underlying >= underlying_count {
                        write_ndjson_line(
                            &mut writer,
                            &StreamControlAck::Error {
                                message: format!("unknown underlying_id {underlying}"),
                            },
                        )?;
                        continue;
                    }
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
                            write_ndjson_line(
                                &mut writer,
                                &StreamControlAck::ContractRegistered { contract_id: cid.0 },
                            )?;
                        }
                        Err(msg) => {
                            write_ndjson_line(&mut writer, &StreamControlAck::Error { message: msg })?;
                        }
                    }
                }
                StreamCommand::OptionTick {
                    contract,
                    bid,
                    ask,
                    bid_size,
                    ask_size,
                    last,
                    ts_ns,
                } => {
                    if (contract as usize) >= book.contract_count() {
                        write_ndjson_line(
                            &mut writer,
                            &StreamControlAck::Error {
                                message: format!("unknown contract_id {contract}"),
                            },
                        )?;
                        continue;
                    }
                    let ev = book.on_option_tick(
                        ContractId(contract),
                        bid,
                        ask,
                        bid_size,
                        ask_size,
                        last,
                        ts_ns,
                    );
                    write_ndjson_line(&mut writer, &ev)?;
                }
                StreamCommand::UnderlyingTick {
                    underlying,
                    spot,
                    ts_ns,
                    mode,
                } => {
                    if underlying >= underlying_count {
                        write_ndjson_line(
                            &mut writer,
                            &StreamControlAck::Error {
                                message: format!("unknown underlying_id {underlying}"),
                            },
                        )?;
                        continue;
                    }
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
                    for ev in &event_buf[..n] {
                        serde_json::to_writer(&mut writer, ev)
                            .map_err(|e| format!("JSON write error: {e}"))?;
                        writer
                            .write_all(b"\n")
                            .map_err(|e| format!("stdout write error: {e}"))?;
                    }
                    writer.flush().map_err(|e| format!("stdout flush error: {e}"))?;
                }
            }
        } else if let Ok(tick) = serde_json::from_str::<MarketTick>(trimmed) {
            match tick {
                MarketTick::Option {
                    contract,
                    bid,
                    ask,
                    bid_size,
                    ask_size,
                    last,
                    ts_ns,
                } => {
                    if (contract.0 as usize) >= book.contract_count() {
                        write_ndjson_line(
                            &mut writer,
                            &StreamControlAck::Error {
                                message: format!("unknown contract_id {}", contract.0),
                            },
                        )?;
                        continue;
                    }
                    let ev = book.on_option_tick(contract, bid, ask, bid_size, ask_size, last, ts_ns);
                    write_ndjson_line(&mut writer, &ev)?;
                }
                MarketTick::Underlying {
                    underlying,
                    spot,
                    ts_ns,
                    mode,
                } => {
                    if underlying.0 >= underlying_count {
                        write_ndjson_line(
                            &mut writer,
                            &StreamControlAck::Error {
                                message: format!("unknown underlying_id {}", underlying.0),
                            },
                        )?;
                        continue;
                    }
                    let cap = book.contract_count().max(1);
                    if event_buf.len() < cap {
                        event_buf.resize(cap, dummy_tick_event());
                    }
                    let n = book.on_underlying_tick(underlying, spot, ts_ns, mode, &mut event_buf);
                    for ev in &event_buf[..n] {
                        serde_json::to_writer(&mut writer, ev)
                            .map_err(|e| format!("JSON write error: {e}"))?;
                        writer
                            .write_all(b"\n")
                            .map_err(|e| format!("stdout write error: {e}"))?;
                    }
                    writer.flush().map_err(|e| format!("stdout flush error: {e}"))?;
                }
            }
        } else {
            write_ndjson_line(
                &mut writer,
                &StreamControlAck::Error {
                    message: "unrecognized NDJSON tick/command".to_string(),
                },
            )?;
        }
    }
    Ok(())
}

fn dummy_tick_event() -> GreeksTickEvent {
    use greeks_core::{FullGreeks, ResultStatus};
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
enum ExportRequestInput {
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

/// Schema-compliant serialization view matching `schemas/payoff-studio-interop.v1.json` (`camelCase`).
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

fn unix_secs_to_iso8601(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    // Howard Hinnant civil_from_days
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

fn unix_secs_to_date(secs: u64) -> String {
    let iso = unix_secs_to_iso8601(secs);
    iso[..10].to_string()
}

fn finite_or_zero(v: f64) -> f64 {
    if v.is_finite() { v } else { 0.0 }
}

fn run_payoff_export(
    input_path: Option<PathBuf>,
    output_path: Option<PathBuf>,
    default_rate: f64,
    default_model: ModelArg,
    default_steps: usize,
) -> Result<(), String> {
    let raw = read_input_text(input_path)?;
    let parsed: ExportRequestInput =
        serde_json::from_str(raw.trim()).map_err(|e| format!("invalid export JSON: {e}"))?;

    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let (mut symbol, mut spot, val_ts, rate_val, rc_opt, dd_opt, cfg_opt, leg_inputs) =
        match parsed {
            ExportRequestInput::LegsOnly(legs) => (
                None,
                None,
                unix_secs_to_iso8601(now_secs),
                default_rate,
                None,
                None,
                None,
                legs,
            ),
            ExportRequestInput::Object {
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
                rate.unwrap_or(default_rate),
                rate_curve,
                discrete_dividends,
                config,
                legs,
            ),
        };

    if leg_inputs.is_empty() {
        return Err("payoff-export requires at least one leg/quote".to_string());
    }

    if symbol.is_none() {
        symbol = leg_inputs.iter().find_map(|l| l.symbol.clone());
    }
    let final_symbol = symbol.unwrap_or_else(|| "UNDERLYING".to_string());

    if spot.is_none() {
        spot = leg_inputs.iter().find_map(|l| l.spot);
    }
    let final_spot = spot.ok_or_else(|| "spot must be provided at top level or per leg".to_string())?;
    if !final_spot.is_finite() || final_spot <= 0.0 {
        return Err("spot must be > 0".to_string());
    }

    let mut config = cfg_opt.unwrap_or_else(|| EngineConfig {
        model: default_model.into(),
        tree_steps: default_steps.max(5),
        ..EngineConfig::default()
    });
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
    let rate_provider = TermStructureRateProvider::new(rate_points.clone(), RateInterpolation::LinearRate)
        .map_err(|e| format!("invalid rate curve: {e}"))?;

    let mut legs = Vec::with_capacity(leg_inputs.len());
    for (idx, leg) in leg_inputs.into_iter().enumerate() {
        let right = parse_right_str(&leg.right)?;
        let leg_spot = leg.spot.unwrap_or(final_spot);
        let t = match (leg.time_to_expiry_years, leg.days) {
            (Some(tv), _) => tv,
            (None, Some(d)) => d / config.day_count.theta_divisor(),
            (None, None) => return Err(format!("leg {idx} missing time_to_expiry_years or days")),
        };
        let qty = leg.quantity.unwrap_or(1);
        if qty == 0 {
            return Err(format!("leg {idx} quantity cannot be 0"));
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
            let exp_secs = now_secs.saturating_add((t.max(0.0) * 365.0 * 86_400.0).round() as u64);
            unix_secs_to_date(exp_secs)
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
            implied_volatility: out.implied_volatility.is_finite().then_some(out.implied_volatility),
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

    let json = serde_json::to_string_pretty(&schema_view)
        .map_err(|e| format!("JSON serialize error: {e}"))?
        + "\n";
    write_output_text(output_path, &json)
}

fn main() {
    let cli = Cli::parse();
    let res: Result<(), String> = match cli.command {
        Commands::Price {
            spot,
            strike,
            t,
            days,
            market_price,
            right,
            model,
            steps,
            rate,
            div,
            hv,
            override_vol,
            day_count,
            iv_mode,
            symbol,
            json,
        } => {
            let dc: DayCountConvention = day_count.into();
            let t_years = match (t, days) {
                (Some(tv), _) => tv,
                (None, Some(d)) => d / dc.theta_divisor(),
                (None, None) => unreachable!("clap enforces t or days"),
            };
            let (vol_source, mkt_px) = match market_price {
                Some(mp) => (VolatilitySource::Implied, mp),
                None if override_vol.is_some() => (VolatilitySource::InputOverride, 0.0),
                None => (VolatilitySource::Historical, 0.0),
            };
            let config = EngineConfig {
                model: model.into(),
                tree_steps: steps.max(5),
                vol_source,
                implied_vol_mode: iv_mode.into(),
                day_count: dc,
                dividend_yield: div,
                historical_volatility: hv,
                override_volatility: override_vol,
                discrete_dividends: Vec::new(),
            };
            let quote = OptionQuote {
                symbol,
                spot,
                strike,
                time_to_expiry_years: t_years,
                right: right.into(),
                market_price: mkt_px,
                bid: None,
                ask: None,
            };
            let rp = FlatRateProvider::new(rate);
            let out = compute(&quote, &config, &rp, None);
            if json {
                match serde_json::to_string_pretty(&out) {
                    Ok(s) => {
                        println!("{s}");
                        Ok(())
                    }
                    Err(e) => Err(format!("JSON serialize error: {e}")),
                }
            } else {
                println!(
                    "{} {:?} S={:.4} K={:.4} T={:.6}y r={:.4} q={:.4} model={:?} status={:?}",
                    quote.symbol,
                    quote.right,
                    quote.spot,
                    quote.strike,
                    quote.time_to_expiry_years,
                    rate,
                    div,
                    config.model,
                    out.status
                );
                println!("  Theo Price : {:.6}", out.theoretical_price);
                println!(
                    "  IV / Vol   : {:.6} ({:.2}%) | HV: {:.4} | Used: {:.6}",
                    out.implied_volatility,
                    out.implied_volatility * 100.0,
                    out.historical_volatility,
                    out.volatility_used
                );
                println!(
                    "  1st Order  : Delta={:.6}  Gamma={:.6}  Vega={:.6}  Theta={:.6}  Rho={:.6}",
                    out.delta, out.gamma, out.vega, out.theta, out.rho
                );
                println!(
                    "  2nd/3rd    : Vanna={:.6}  Volga={:.6}  Charm={:.6}  Speed={:.6}  Zomma={:.6}  Color={:.6}",
                    out.vanna, out.volga, out.charm, out.speed, out.zomma, out.color
                );
                println!("  EarlyExOpt : {}", out.early_exercise_optimal);
                Ok(())
            }
        }
        Commands::Chain {
            input,
            file,
            model,
            steps,
            rate,
            div,
            hv,
            day_count,
            iv_mode,
            format,
            output,
        } => run_chain(
            input.or(file),
            model,
            steps,
            rate,
            div,
            hv,
            day_count,
            iv_mode,
            format,
            output,
        ),
        Commands::Stream {
            model,
            steps,
            day_count,
            mark_policy,
            max_spread_ratio,
        } => run_stream(model, steps, day_count, mark_policy, max_spread_ratio),
        Commands::PayoffExport {
            input,
            file,
            output,
            rate,
            model,
            steps,
        } => run_payoff_export(input.or(file), output, rate, model, steps),
    };

    if let Err(err) = res {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}
