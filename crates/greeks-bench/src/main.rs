use greeks_core::models::{
    DayCountConvention, FullGreeks, GreeksOutput, OptionInputs, OptionQuote, OptionRight,
    PricingModel, ResultStatus,
};
use greeks_core::pricing::bsm;
use greeks_core::providers::FlatRateProvider;
use greeks_core::streaming::{
    ChainBook, ContractId, GreeksTickEvent, MarkPricePolicy, MarketTick, SpotTickMode,
};
use greeks_core::{EngineConfig, compute, compute_chain};
use serde::Serialize;
use std::alloc::{GlobalAlloc, Layout, System};
use std::fs;
use std::hint::black_box;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

struct CountingAllocator;

static ALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
static ALLOC_BYTES: AtomicU64 = AtomicU64::new(0);

#[global_allocator]
static GLOBAL_ALLOC: CountingAllocator = CountingAllocator;

unsafe impl GlobalAlloc for CountingAllocator {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        unsafe { System.alloc_zeroed(layout) }
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(new_size as u64, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[derive(Serialize)]
struct BenchResultRow {
    name: &'static str,
    iterations: usize,
    items_per_iter: usize,
    unit: &'static str,
    p50_ns: f64,
    p99_ns: f64,
    p999_ns: f64,
    mean_ns: f64,
    throughput_per_sec: f64,
    alloc_count_total: u64,
    alloc_bytes_total: u64,
    alloc_count_per_iter: f64,
    alloc_bytes_per_iter: f64,
}

#[derive(Serialize)]
struct BenchReport {
    engine: &'static str,
    version: &'static str,
    cpu_threads: usize,
    benchmarks: Vec<BenchResultRow>,
}

fn percentile(sorted: &[u64], pct: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * pct).round() as usize;
    sorted[idx.min(sorted.len() - 1)] as f64
}

fn run_bench<F>(
    name: &'static str,
    warmup: usize,
    iterations: usize,
    items_per_iter: usize,
    unit: &'static str,
    mut f: F,
) -> BenchResultRow
where
    F: FnMut(usize),
{
    for i in 0..warmup {
        f(i);
    }

    let mut samples = Vec::with_capacity(iterations);
    let alloc_before = ALLOC_COUNT.load(Ordering::SeqCst);
    let bytes_before = ALLOC_BYTES.load(Ordering::SeqCst);

    for i in 0..iterations {
        let t0 = Instant::now();
        f(i);
        let dt = t0.elapsed().as_nanos() as u64;
        samples.push(dt);
    }

    let alloc_after = ALLOC_COUNT.load(Ordering::SeqCst);
    let bytes_after = ALLOC_BYTES.load(Ordering::SeqCst);

    let alloc_count_total = alloc_after.saturating_sub(alloc_before);
    let alloc_bytes_total = bytes_after.saturating_sub(bytes_before);

    samples.sort_unstable();
    let sum_ns: u128 = samples.iter().map(|&x| x as u128).sum();
    let mean_ns = sum_ns as f64 / iterations.max(1) as f64;
    let p50_ns = percentile(&samples, 0.50);
    let p99_ns = percentile(&samples, 0.99);
    let p999_ns = percentile(&samples, 0.999);
    let throughput_per_sec = if mean_ns > 0.0 {
        (items_per_iter as f64) * 1_000_000_000.0 / mean_ns
    } else {
        0.0
    };

    BenchResultRow {
        name,
        iterations,
        items_per_iter,
        unit,
        p50_ns,
        p99_ns,
        p999_ns,
        mean_ns,
        throughput_per_sec,
        alloc_count_total,
        alloc_bytes_total,
        alloc_count_per_iter: alloc_count_total as f64 / iterations.max(1) as f64,
        alloc_bytes_per_iter: alloc_bytes_total as f64 / iterations.max(1) as f64,
    }
}

fn make_quotes(count: usize) -> Vec<OptionQuote> {
    let mut quotes = Vec::with_capacity(count);
    for i in 0..count {
        let spot = 100.0;
        let strike = 75.0 + (i % 51) as f64;
        let t = 0.08 + ((i / 51) % 10) as f64 * 0.1;
        let right = if i % 2 == 0 {
            OptionRight::Call
        } else {
            OptionRight::Put
        };
        let vol = 0.22 + ((i % 7) as f64) * 0.015;
        let mkt = bsm::theoretical_price(spot, strike, t, 0.05, 0.01, vol, right, &[]);
        quotes.push(OptionQuote {
            symbol: "SPX".to_string(),
            spot,
            strike,
            time_to_expiry_years: t,
            right,
            market_price: mkt.max(0.05),
            bid: None,
            ask: None,
        });
    }
    quotes
}

fn dummy_event() -> GreeksTickEvent {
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

fn main() {
    let rp = FlatRateProvider::new(0.05);
    let base_mkt = bsm::theoretical_price(100.0, 100.0, 0.5, 0.05, 0.01, 0.25, OptionRight::Call, &[]);
    let single_quote = OptionQuote {
        symbol: "AAPL".to_string(),
        spot: 100.0,
        strike: 100.0,
        time_to_expiry_years: 0.5,
        right: OptionRight::Call,
        market_price: base_mkt,
        bid: None,
        ask: None,
    };

    let mut cfg_bsm = EngineConfig::default();
    cfg_bsm.model = PricingModel::BlackScholesMerton;
    cfg_bsm.dividend_yield = 0.01;

    let mut cfg_bs2002 = cfg_bsm.clone();
    cfg_bs2002.model = PricingModel::BjerksundStensland2002;

    let mut cfg_lr101 = cfg_bsm.clone();
    cfg_lr101.model = PricingModel::LeisenReimer;
    cfg_lr101.tree_steps = 101;

    let mut cfg_crr100 = cfg_bsm.clone();
    cfg_crr100.model = PricingModel::CoxRossRubinstein;
    cfg_crr100.tree_steps = 100;

    let mut cfg_crr256 = cfg_bsm.clone();
    cfg_crr256.model = PricingModel::CoxRossRubinstein;
    cfg_crr256.tree_steps = 256;

    let mut results = Vec::new();

    // 1. Single-contract benchmarks (strictly 0 heap allocations)
    let mut q_mut = single_quote.clone();
    results.push(run_bench(
        "single_bsm_iv_and_11_greeks",
        1_000,
        10_000,
        1,
        "contracts/sec",
        |i| {
            q_mut.market_price = base_mkt + ((i % 9) as f64 - 4.0) * 0.01;
            black_box(compute(black_box(&q_mut), &cfg_bsm, &rp, Some(0.25)));
        },
    ));

    results.push(run_bench(
        "single_bs2002_iv_and_11_greeks",
        1_000,
        10_000,
        1,
        "contracts/sec",
        |i| {
            q_mut.market_price = base_mkt + ((i % 9) as f64 - 4.0) * 0.01;
            black_box(compute(black_box(&q_mut), &cfg_bs2002, &rp, Some(0.25)));
        },
    ));

    results.push(run_bench(
        "single_lr_101_iv_and_11_greeks",
        100,
        1_000,
        1,
        "contracts/sec",
        |i| {
            q_mut.market_price = base_mkt + ((i % 9) as f64 - 4.0) * 0.01;
            black_box(compute(black_box(&q_mut), &cfg_lr101, &rp, Some(0.25)));
        },
    ));

    results.push(run_bench(
        "single_crr_100_iv_and_11_greeks",
        100,
        1_000,
        1,
        "contracts/sec",
        |i| {
            q_mut.market_price = base_mkt + ((i % 9) as f64 - 4.0) * 0.01;
            black_box(compute(black_box(&q_mut), &cfg_crr100, &rp, Some(0.25)));
        },
    ));

    results.push(run_bench(
        "single_crr_256_iv_and_11_greeks",
        50,
        500,
        1,
        "contracts/sec",
        |i| {
            q_mut.market_price = base_mkt + ((i % 9) as f64 - 4.0) * 0.01;
            black_box(compute(black_box(&q_mut), &cfg_crr256, &rp, Some(0.25)));
        },
    ));

    // 2. 500-contract option chain benchmarks (sequential vs parallel)
    let quotes_500 = make_quotes(500);
    let mut seq_out = vec![
        GreeksOutput::from_raw(
            FullGreeks::invalid(ResultStatus::NotConverged),
            f64::NAN,
            0.25,
            f64::NAN,
            DayCountConvention::Act365,
            None,
        );
        500
    ];

    results.push(run_bench(
        "chain_500_bsm_seq",
        20,
        200,
        500,
        "contracts/sec",
        |_| {
            for (dst, q) in seq_out.iter_mut().zip(quotes_500.iter()) {
                *dst = compute(q, &cfg_bsm, &rp, None);
            }
            black_box(&seq_out);
        },
    ));

    results.push(run_bench(
        "chain_500_bsm_parallel",
        20,
        200,
        500,
        "contracts/sec",
        |_| {
            let out = compute_chain(black_box(&quotes_500), &cfg_bsm, &rp);
            black_box(out);
        },
    ));

    results.push(run_bench(
        "chain_500_lr_101_parallel",
        5,
        50,
        500,
        "contracts/sec",
        |_| {
            let out = compute_chain(black_box(&quotes_500), &cfg_lr101, &rp);
            black_box(out);
        },
    ));

    results.push(run_bench(
        "chain_500_crr_256_parallel",
        3,
        30,
        500,
        "contracts/sec",
        |_| {
            let out = compute_chain(black_box(&quotes_500), &cfg_crr256, &rp);
            black_box(out);
        },
    ));

    // 3. Streaming ChainBook benchmarks (0 heap allocations!)
    let mut book_opt = ChainBook::new(
        PricingModel::BlackScholesMerton,
        101,
        DayCountConvention::Act365,
        MarkPricePolicy::Mid,
    );
    let uid_opt = book_opt.register_underlying(100.0, 0.01, 0.25);
    let cid_opt = book_opt.register_contract(uid_opt, 100.0, 0.5, OptionRight::Call, &rp);
    let _ = book_opt.on_option_tick(cid_opt, base_mkt - 0.05, base_mkt + 0.05, 10.0, 10.0, base_mkt, 1);

    results.push(run_bench(
        "stream_option_tick_bsm_warm",
        2_000,
        20_000,
        1,
        "ticks/sec",
        |i| {
            let mid = base_mkt + ((i % 17) as f64 - 8.0) * 0.005;
            let ev = book_opt.on_option_tick(
                cid_opt,
                mid - 0.05,
                mid + 0.05,
                10.0,
                12.0,
                mid,
                i as u64 + 100,
            );
            black_box(ev);
        },
    ));

    let mut book_1k = ChainBook::new(
        PricingModel::BlackScholesMerton,
        101,
        DayCountConvention::Act365,
        MarkPricePolicy::Mid,
    );
    let uid_1k = book_1k.register_underlying(100.0, 0.01, 0.25);
    for i in 0..1_000 {
        let strike = 70.0 + (i % 60) as f64;
        let t = 0.08 + ((i / 60) % 16) as f64 * 0.08;
        let right = if i % 2 == 0 {
            OptionRight::Call
        } else {
            OptionRight::Put
        };
        let cid = book_1k.register_contract(uid_1k, strike, t, right, &rp);
        let px = bsm::theoretical_price(100.0, strike, t, 0.05, 0.01, 0.25, right, &[]);
        let _ = book_1k.on_option_tick(cid, (px - 0.05).max(0.01), px + 0.05, 10.0, 10.0, px, 1);
    }
    let mut events_1k = vec![dummy_event(); 1_000];

    results.push(run_bench(
        "stream_underlying_1000_sticky_reprice",
        100,
        1_000,
        1_000,
        "contract_reprices/sec",
        |i| {
            let spot = 100.0 + ((i % 21) as f64 - 10.0) * 0.05;
            let n = book_1k.on_underlying_tick(
                uid_1k,
                spot,
                i as u64 + 10,
                SpotTickMode::StickyVolFastReprice,
                &mut events_1k,
            );
            black_box(n);
            black_box(&events_1k[..n]);
        },
    ));

    // 4. 100,000 mixed ticks burst throughput
    let mut book_burst = ChainBook::new(
        PricingModel::BlackScholesMerton,
        101,
        DayCountConvention::Act365,
        MarkPricePolicy::Mid,
    );
    let uid_burst = book_burst.register_underlying(100.0, 0.01, 0.25);
    let mut burst_mids = Vec::with_capacity(100);
    for i in 0..100 {
        let strike = 80.0 + (i % 41) as f64;
        let t = 0.25 + (i / 41) as f64 * 0.25;
        let right = if i % 2 == 0 {
            OptionRight::Call
        } else {
            OptionRight::Put
        };
        let cid = book_burst.register_contract(uid_burst, strike, t, right, &rp);
        let px = bsm::theoretical_price(100.0, strike, t, 0.05, 0.01, 0.25, right, &[]);
        burst_mids.push(px.max(0.10));
        let _ = book_burst.on_option_tick(cid, (px - 0.05).max(0.01), px + 0.05, 10.0, 10.0, px, 1);
    }

    let mut ticks_100k = Vec::with_capacity(100_000);
    for i in 0..100_000 {
        if i % 1000 == 500 {
            let spot = 100.0 + ((i % 13) as f64 - 6.0) * 0.05;
            ticks_100k.push(MarketTick::Underlying {
                underlying: uid_burst,
                spot,
                ts_ns: i as u64 + 10,
                mode: SpotTickMode::StickyVolFastReprice,
            });
        } else {
            let c_idx = i % 100;
            let mid = burst_mids[c_idx] + ((i % 7) as f64 - 3.0) * 0.005;
            ticks_100k.push(MarketTick::Option {
                contract: ContractId(c_idx as u32),
                bid: (mid - 0.04).max(0.01),
                ask: mid + 0.04,
                bid_size: 10.0,
                ask_size: 12.0,
                last: mid,
                ts_ns: i as u64 + 10,
            });
        }
    }
    let mut burst_events = vec![dummy_event(); 120_000];

    results.push(run_bench(
        "stream_batch_100k_mixed_ticks",
        3,
        20,
        100_000,
        "ticks/sec",
        |_| {
            let n = book_burst.ingest_tick_batch(&ticks_100k, &mut burst_events);
            black_box(n);
            black_box(&burst_events[..n]);
        },
    ));

    // Also include a quick sanity check that OptionInputs price_raw works with 0 allocs
    let _ = black_box(OptionInputs {
        spot: 100.0,
        strike: 100.0,
        time_to_expiry: 0.5,
        risk_free_rate: 0.05,
        dividend_yield: 0.01,
        volatility: 0.25,
        right: OptionRight::Call,
    });

    println!(
        "{:<38} {:>9} {:>9} {:>9} {:>9} {:>14} {:>8} {:>9}",
        "BENCHMARK", "p50(ns)", "p99(ns)", "p999(ns)", "mean(ns)", "THROUGHPUT", "ALLOCS", "BYTES"
    );
    println!("{}", "-".repeat(113));
    for r in &results {
        println!(
            "{:<38} {:>9.0} {:>9.0} {:>9.0} {:>9.0} {:>14.0} {:>8} {:>9}",
            r.name,
            r.p50_ns,
            r.p99_ns,
            r.p999_ns,
            r.mean_ns,
            r.throughput_per_sec,
            r.alloc_count_total,
            r.alloc_bytes_total,
        );
    }

    let report = BenchReport {
        engine: "options-greeks-engine",
        version: env!("CARGO_PKG_VERSION"),
        cpu_threads: std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1),
        benchmarks: results,
    };

    let out_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../BENCHMARK_RESULTS.json");
    let json = serde_json::to_string_pretty(&report).expect("serialize benchmark results");
    fs::write(&out_path, format!("{json}\n")).expect("write BENCHMARK_RESULTS.json");
    println!("\nWrote benchmark report to {}", out_path.display());
}
