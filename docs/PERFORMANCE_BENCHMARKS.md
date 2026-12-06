# Performance Benchmarks & Memory Verification

**Benchmark Artifact**: [BENCHMARK_RESULTS.json](../BENCHMARK_RESULTS.json)  
**Benchmark Harness**: `crates/greeks-bench/src/main.rs`  
**Engine Version**: `1.0.0`

---

## 1. Environment & Measurement Methodology

- **Host Profile**: 8-thread x86\_64 Linux workstation (`cpu_threads: 8`).
- **Compiler Profile (`Cargo.toml`)**:
  - `opt-level = 3`
  - `lto = "thin"`
  - `codegen-units = 1`
- **Zero-Allocation Proof (`CountingAllocator`)**: `greeks-bench` installs a custom `#[global_allocator]` (`CountingAllocator`) wrapping `std::alloc::System` with atomic counters (`ALLOC_COUNT`, `ALLOC_BYTES`). Counters are reset after warmup and sampled across all measured iterations—providing deterministic proof of heap behavior on hot paths rather than relying on external profilers.

---

## 2. Full `greeks-bench` Results (`BENCHMARK_RESULTS.json`)

| Benchmark | Iters | Items/Iter | p50 | p99 | p99.9 | Mean | Throughput | Total Allocs (Bytes) |
| :--- | :---: | :---: | ---: | ---: | ---: | ---: | ---: | :---: |
| `single_bsm_iv_and_11_greeks` | 10,000 | 1 | **833 ns** | **1,427 ns** | 8,226 ns | 895.54 ns | **1,116,648 contracts/s** | **0 (0 B)** |
| `single_bs2002_iv_and_11_greeks` | 10,000 | 1 | **299.48 µs** | **437.67 µs** | 564.07 µs | 302.67 µs | **3,304 contracts/s** | **0 (0 B)** |
| `single_lr_101_iv_and_11_greeks` | 1,000 | 1 | **233.47 µs** | **777.53 µs** | 848.54 µs | 360.25 µs | **2,776 contracts/s** | **0 (0 B)** |
| `single_crr_100_iv_and_11_greeks` | 1,000 | 1 | **236.79 µs** | **726.15 µs** | 786.73 µs | 283.26 µs | **3,530 contracts/s** | **0 (0 B)** |
| `single_crr_256_iv_and_11_greeks` | 500 | 1 | **1.53 ms** | **3.25 ms** | 3.42 ms | 1.71 ms | **583 contracts/s** | **0 (0 B)** |
| `chain_500_bsm_seq` | 200 | 500 | **521.12 µs** | **571.08 µs** | 600.36 µs | 518.80 µs | **963,769 contracts/s** | **0 (0 B)** |
| `chain_500_bsm_parallel` | 200 | 500 | **136.93 µs** | **242.62 µs** | 839.94 µs | 143.87 µs | **3,475,468 contracts/s** | 203 (12,804,560 B)* |
| `chain_500_lr_101_parallel` | 50 | 500 | **42.64 ms** | **51.68 ms** | 51.68 ms | 43.42 ms | **11,515 contracts/s** | 51 (3,201,520 B)* |
| `chain_500_crr_256_parallel` | 30 | 500 | **238.82 ms** | **298.86 ms** | 298.86 ms | 245.70 ms | **2,035 contracts/s** | 30 (1,920,000 B)* |
| `stream_option_tick_bsm_warm` | 20,000 | 1 | **692 ns** | **1,203 ns** | 1,847 ns | 745.34 ns | **1,341,670 ticks/s** | **0 (0 B)** |
| `stream_underlying_1000_sticky_reprice` | 1,000 | 1,000 | **185.40 µs** | **300.41 µs** | 313.81 µs | 198.08 µs | **5,048,492 reprices/s** | **0 (0 B)** |
| `stream_batch_100k_mixed_ticks` | 20 | 100,000 | **90.79 ms** | **102.02 ms** | 102.02 ms | 92.00 ms | **1,086,910 ticks/s** | **0 (0 B)** |

*\*Note on parallel batch allocations*: `compute_chain` returns a newly allocated `Vec<GreeksOutput>` (`500 * 128 B = 64,000 B` per iteration) and uses Rayon's parallel `par_iter().collect()`. Every individual contract calculation and every streaming `ChainBook` callback/batch executes with **0 allocations and 0 bytes** across all 20,000+ iterations.

---

## 3. Cross-Language Python FFI Verification (`bindings/python/test_ffi.py`)

Measured end-to-end across the `ctypes` boundary against `target/release/libgreeks_ffi.so`:

- **500-contract batch (term-structure rate curve + discrete cash dividends + BSM IV + 11 Greeks)**: **0.49 ms**
- **100,000-tick unthrottled `ChainBook` mixed burst (99,000 option ticks + 1,000 underlying spot ticks across 20 contracts = 119,000 emitted `GreeksTickEventC` records)**: **845.41 ms** (**118,286 ticks/sec** | **140,761 Greek events/sec**)
- **SVI Smile Calibration (11-strike synthetic smile)**: `rmse_vol = 9.49e-08`, `min_durrleman_g = 0.3228` (`butterfly_arbitrage_free = 1`)

---

## 4. Architectural Reasons for Measured Speed & Zero Jitter

1. **Stack-Allocated Binomial Lattice Buffers (`with_tree_scratch`)**:
   - In `crates/greeks-core/src/pricing/mod.rs`, any lattice with `len <= 513` (up to `512` tree steps) uses an on-stack `[0.0_f64; 513]` buffer—avoiding both heap allocation and `thread_local!` lookup overhead. Above 512 steps, it reuses a pre-grown thread-local `Vec<f64>`.
2. **Zero-Extra-Pass Lattice Derivatives**:
   - `crr.rs` and `leisen_reimer.rs` capture tree nodes at steps `0..=4` during the single backward induction sweep, computing `Delta`, `Gamma`, `Theta`, `Speed`, `Charm`, and `Color` without re-running the tree.
3. **Branchless IEEE-754 `erfc` Normal CDF**:
   - `0.5 * libm::erfc(-x * FRAC_1_SQRT_2)` avoids piecewise polynomial branches and deep-tail underflow, keeping `single_bsm_iv_and_11_greeks` at **833 ns (p50)**.
4. **Warm-Started Halley & Tight-Bracket American IV**:
   - `ChainBook` caches each slot's solved `warm_iv`. Subsequent ticks converge in 1–2 Halley iterations (`692 ns` p50), while American tree IV (`solve_american_iv`) seeds from `BS2002` or `warm_iv` and tests `[0.72 * seed, 1.28 * seed]` first—eliminating $4\times\text{--}6\times$ redundant tree sweeps.
5. **Contiguous `ContractId(u32)` / `UnderlyingId(u32)` Indexing**:
   - `ChainBook` indexes flat `Vec<UnderlyingSlot>` and `Vec<ContractSlot>` buffers directly by `u32` handle IDs—eliminating string keys, `HashMap` hashing, and pointer chasing during L1 market-data bursts.
