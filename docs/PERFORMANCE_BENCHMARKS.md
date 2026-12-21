# Performance Benchmarks & Memory Verification

**Benchmark Artifact**: [BENCHMARK_RESULTS.json](../BENCHMARK_RESULTS.json)  
**Benchmark Harness**: `crates/greeks-bench/src/main.rs`  
**Engine Version**: `1.0.4`

---

## 1. Environment & Measurement Methodology

- **Host Profile**: 8-thread x86\_64 Linux workstation (`11th Gen Intel(R) Core(TM) i7-1165G7 @ 2.80GHz`, `cpu_threads: 8`, `rustc 1.100.1`, Chrome `159.0.8154.112`).
- **Compiler Profile (`Cargo.toml`)**:
  - `opt-level = 3`
  - `lto = "thin"`
  - `codegen-units = 1`
- **Zero-Allocation Proof (`CountingAllocator`)**: `greeks-bench` installs a custom `#[global_allocator]` (`CountingAllocator`) wrapping `std::alloc::System` with atomic counters (`ALLOC_COUNT`, `ALLOC_BYTES`). Counters are reset after warmup and sampled across all measured iterations—providing deterministic proof of heap behavior on hot paths.
- **Browser WASM Methodology**: 31 measured chunks per workload via `performance.now()` inside 1T headless Chrome `159.0.8154.112` **including** JS ↔ WASM JSON serialization/deserialization overhead (unlike zero-alloc in-process native Rust).

---

## 2. Native Rust `greeks-bench` Results (`BENCHMARK_RESULTS.json`)

| Benchmark | Iters | Items/Iter | p50 | p99 | p99.9 | Mean | Throughput | Total Allocs (Bytes) |
| :--- | :---: | :---: | ---: | ---: | ---: | ---: | ---: | :---: |
| `single_bsm_iv_and_11_greeks` | 10,000 | 1 | **263 ns** | **327 ns** | 349 ns | **272.3 ns** | **3,672,337 contracts/s** | **0 (0 B)** |
| `single_bs2002_iv_and_11_greeks` | 10,000 | 1 | **102.37 µs** | **135.20 µs** | 194.85 µs | **105.60 µs** | **9,470 contracts/s** | **0 (0 B)** |
| `single_lr_101_iv_and_11_greeks` | 1,000 | 1 | **83.33 µs** | **263.12 µs** | 271.22 µs | **122.79 µs** | **8,144 contracts/s** | **0 (0 B)** |
| `single_crr_100_iv_and_11_greeks` | 1,000 | 1 | **89.76 µs** | **265.69 µs** | 385.34 µs | **105.65 µs** | **9,465 contracts/s** | **0 (0 B)** |
| `single_crr_256_iv_and_11_greeks` | 500 | 1 | **470.37 µs** | **607.08 µs** | 672.86 µs | **488.09 µs** | **2,049 contracts/s** | **0 (0 B)** |
| `chain_500_bsm_seq` | 200 | 500 | **177.68 µs** | **220.14 µs** | 252.78 µs | **182.43 µs** | **2,740,759 contracts/s** | **0 (0 B)** |
| `chain_500_bsm_parallel` | 200 | 500 | **50.96 µs** | **87.78 µs** | 287.33 µs | **53.47 µs** | **9,351,133 contracts/s** | 203 (12,804,560 B)* |
| `chain_500_lr_101_parallel` | 50 | 500 | **16.33 ms** | **20.35 ms** | 20.35 ms | **16.80 ms** | **29,757 contracts/s** | 51 (3,201,520 B)* |
| `chain_500_crr_256_parallel` | 30 | 500 | **91.20 ms** | **105.14 ms** | 105.14 ms | **92.19 ms** | **5,424 contracts/s** | 30 (1,920,000 B)* |
| `stream_option_tick_bsm_warm` | 20,000 | 1 | **281 ns** | **343 ns** | 362 ns | **284.4 ns** | **3,516,677 ticks/s** | **0 (0 B)** |
| `stream_underlying_1000_sticky_reprice` | 1,000 | 1,000 | **64.35 µs** | **73.13 µs** | 89.30 µs | **65.62 µs** | **15,239,247 reprices/s** | **0 (0 B)** |
| `stream_batch_100k_mixed_ticks` | 20 | 100,000 | **32.13 ms** | **34.37 ms** | 34.37 ms | **32.31 ms** | **3,094,897 ticks/s** | **0 (0 B)** |

*\*Note on parallel batch allocations*: `compute_chain` returns a newly allocated `Vec<GreeksOutput>` (`500 * 128 B = 64,000 B` per iteration) and uses Rayon's parallel `par_iter().collect()`. Every individual contract calculation and every streaming `ChainBook` callback/batch executes with **0 allocations and 0 bytes**.

---

## 3. 1T Headless Chrome WASM Results (incl. JS ↔ WASM JSON)

| Benchmark | Chunks × Iters | Items/Iter | p50 | Mean | p99 | Throughput |
| :--- | :---: | :---: | ---: | ---: | ---: | ---: |
| `single_bsm_iv_and_11_greeks_json` | 31 × 1,500 | 1 | **3.67 µs** | **3.77 µs** | 6.40 µs | 265,108 contracts/s |
| `chain_500_bsm_json` | 31 × 10 | 500 | **930.00 µs** | **926.13 µs** | 950.00 µs | 539,882 contracts/s |
| `warm_option_tick_chainbook_json` | 31 × 1,500 | 1 | **2.07 µs** | **2.15 µs** | 2.93 µs | 464,535 ticks/s |
| `underlying_1000_sticky_reprice_json` | 31 × 8 | 1,000 | **1.26 ms** | **1.31 ms** | 2.33 ms | 766,141 reprices/s |

---

## 4. Architectural Reasons for Measured Speed & Zero Jitter

1. **Stack-Allocated Binomial Lattice Buffers (`with_tree_scratch`)**: Up to 512 tree steps run on-stack (`[0.0_f64; 513]`), avoiding heap and `thread_local!` lookup overhead.
2. **Zero-Extra-Pass Lattice Derivatives**: `crr.rs` and `leisen_reimer.rs` capture tree nodes at steps `0..=4` during backward induction.
3. **Branchless IEEE-754 `erfc` Normal CDF**: `0.5 * libm::erfc(-x * FRAC_1_SQRT_2)` avoids piecewise polynomial branches and deep-tail underflow.
4. **Warm-Started Halley & Tight-Bracket American IV**: `ChainBook` caches solved `warm_iv` per slot so subsequent ticks converge in 1–2 iterations.
5. **Contiguous `ContractId(u32)` / `UnderlyingId(u32)` Indexing**: Flat `Vec` slots eliminate string keys and `HashMap` hashing during L1 market-data bursts.
