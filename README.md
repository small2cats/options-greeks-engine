<div align="center">

# Options Greeks Engine

**Deterministic, Zero-Allocation Quantitative Pricing, Implied Volatility & Streaming Analytics Engine at the Edge**

[![CI](https://img.shields.io/github/actions/workflow/status/small2cats/options-greeks-engine/ci.yml?branch=main&style=flat-square&label=CI)](.github/workflows/ci.yml)
[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-blue.svg?style=flat-square)](LICENSE)
[![Stack](https://img.shields.io/badge/Stack-Rust%20%2B%20WASM%20%2B%20FFI-orange.svg?style=flat-square)](Cargo.toml)
[![Release](https://img.shields.io/github/v/release/small2cats/options-greeks-engine?style=flat-square&label=Release&color=2EA44F)](https://github.com/small2cats/options-greeks-engine/releases/latest)

[Download Release](https://github.com/small2cats/options-greeks-engine/releases/latest) • [Business & Product Spec](docs/BUSINESS_AND_PRODUCT_SPEC.md) • [Mathematical Specification](docs/MATHEMATICAL_SPECIFICATION.md) • [Integration Guide](docs/INTEGRATION_GUIDE.md) • [Performance Benchmarks](docs/PERFORMANCE_BENCHMARKS.md)

</div>

---

## Why This Exists

Centralized pricing farms and remote risk servers break down under modern options market data bursts. A single underlying spot move across an active equity or index option chain triggers hundreds of simultaneous repricing events across strikes and expirations. When every chain refresh has to traverse serialization, network hops, server queues, and GC-paused runtimes, traders see multi-second grid freezes, stale Deltas on fast market moves, and silent tail-latency spikes right when liquidity matters most.

**Options Greeks Engine** eliminates the round-trip bottleneck by placing a deterministic, zero-allocation quantitative engine directly at the edge—inside a C# .NET desktop OMS/EMS workstation, a native C/C++ feed-handler callback, a browser or OpenFin terminal via WebAssembly, or a dedicated IPC sidecar. On an 8-thread release build, evaluating a full **500-contract BSM chain (IV inversion + 11 Greeks)** drops from multi-second centralized round-trips to **136.93 µs (p50)** (`3.48M contracts/sec`), while single-tick streaming updates on `ChainBook` execute in **692 ns (p50)** with **0 B of heap allocation**.

Built to fix the real-world bottlenecks that show up in live options chains when quotes start moving fast:

- **Eliminating silent edge-case bugs**: Explicit 8-state `ResultStatus` reporting (`AtExpiryPinned`, `ZeroVolatilityDeterministic`, `FallbackToHistorical`, `ArbitrageViolation`, etc.) rather than silent `NaN` masking or unflagged fallback substitutions.
- **No artificial feed or UI throttling**: `ChainBook` processes bursty L1 option and underlying ticks synchronously on integer `ContractId` / `UnderlyingId` handles with zero heap churn.
- **Deterministic parity across every surface**: Desktop OMS (C#/.NET 8), native feed handlers (C/C++), Python research, browser/OpenFin terminals (WASM), CLI pipes, and REST/WebSocket IPC all execute the exact same `greeks-core` IEEE-754 arithmetic.
- **À la carte isolation & shared OMS RBAC (`v1.0.2`)**: Every analytic (`POST /api/v1/iv`, `POST /api/v1/hv`, `solve_iv_isolated_json`, `compute_hv_isolated_json`, `?widget=<id>&embed=1`) works standalone in isolation, enforces institutional seat entitlements via `schemas/platform-entitlements.v1.json` (`X-Entitlement-Tier`, `X-Entitlement-Mask`, `greeks_compute_single_with_policy`), and pairs 1-click live with **[options-payoff-studio](https://github.com/small2cats/options-payoff-studio)** over `BroadcastChannel` and `payoff-studio-interop.v1.json`.
- **Legacy reconciliation without production compromise**: Isolates coarse `8.75%` binomial IV quantization and `35.05%` fallback floors observed in legacy institutional OMS/EMS workstations behind explicit `ImpliedVolMode` flags while keeping `Precise` continuous solving as the default.

---

## Architecture

```mermaid
flowchart LR
    CORE["greeks-core (Zero-Alloc Rust Quant Kernel)"]

    CORE --> FFI["greeks-ffi (C11 ABI cdylib / staticlib)"]
    CORE --> WASM["greeks-wasm (wasm32 + wasm-bindgen)"]
    CORE --> CLI["greeks-cli (Batch CSV/JSON & NDJSON Stream)"]
    CORE --> SRV["greeks-server (Axum REST + Binary WS)"]

    FFI --> CPP["C / C++ Feed Handlers (56B Tick / 160B Event)"]
    FFI --> CSHARP["C# .NET 8 WPF / WinForms OMS (LibraryImport + Span)"]
    FFI --> PY["Python ctypes Research & Validation"]

    WASM --> TERM["React 19 + Vite Terminal (Browser / OpenFin)"]
    SRV --> REST["OpenAPI 3.1 REST (/api/v1/*)"]
    SRV --> WS["Binary WebSocket IPC (/ws/v1/stream)"]

    TERM --> PAYOFF["Options Payoff Studio (payoff-studio-interop.v1.json)"]
    CLI --> PAYOFF
    SRV --> PAYOFF
```

---

## Terminal Showcase (`apps/terminal`)

The browser/OpenFin workstation embeds `greeks-wasm` directly in-process—running live option chains, SVI smile calibration, scenario shock matrices, yield/dividend curves, and tree convergence diagnostics locally at native speed.

| Option Chain Desk & Live Stream | SVI Volatility Surface & Arbitrage Monitor |
| :---: | :---: |
| ![Option Chain Desk](docs/screenshots/01_option_chain_desk.png) | ![Volatility SVI Surface](docs/screenshots/02_volatility_svi_surface.png) |
| *Live multi-strike chain with unthrottled `WasmChainBook` ticks, all 11 Greeks, quote-quality badges, and `ImpliedVolMode` inspector.* | *Gatheral Raw-SVI calibration (Zeliade + Nelder-Mead) with Durrleman $g(k)$ butterfly and calendar arbitrage checks.* |

| Scenario Risk Matrix | Rates Term Structure & Discrete Dividends |
| :---: | :---: |
| ![Scenario Risk Matrix](docs/screenshots/03_scenario_risk_matrix.png) | ![Rates and Dividends](docs/screenshots/04_rates_and_dividends.png) |
| *Multi-leg Spot $\times$ Vol $\times$ Time decay PnL and 1st/2nd-order Greek shock heatmaps.* | *Zero-curve interpolation (`LinearRate` / `LogDiscountFactor`) and scheduled cash ex-dividend early-exercise flags.* |

<div align="center">

| Binomial Model Convergence Inspector |
| :---: |
| ![Model Convergence Inspector](docs/screenshots/05_model_convergence_inspector.png) |
| *Side-by-side step-count convergence comparing CRR strike sawtooth error against smooth odd-step Leisen-Reimer, BSM, and BS2002.* |

</div>

---

## Key Capabilities & Quantitative Highlights

- **Four Institutional Pricing Models**:
  - **Generalized Black-Scholes-Merton (`BSM`)**: Continuous carry ($b = r - q$) with full IEEE-754 `libm::erfc` Normal CDF (accurate deep into $\pm 38\sigma$ tails) and Schroder escrowed-spot adjustment for discrete cash dividends.
  - **Cox-Ross-Rubinstein (`CRR`)**: American recombining binomial tree with automatic `drift_safe_steps` guard ($|r - q|\sqrt{\Delta t} < \sigma$), adaptive `VegaBump`, and zero-extra-pass step-3/step-4 lattice derivatives.
  - **Leisen-Reimer (`LR`)**: Odd-step Peizer-Pratt Method 2 inversion eliminating $O(1/N)$ CRR strike sawtooth oscillation for rapid convergence at $N = 101$.
  - **Bjerksund-Stensland (2002) (`BS2002`)**: Two-stage closed-form American approximation using Genz 10-point Gauss-Legendre bivariate normal CDF and exact Put-Call transformation.
- **Complete 1st-, 2nd-, and 3rd-Order Greeks (11 Sensitivities)**:
  - **1st Order**: `Delta`, `Gamma`, `Vega`, `Theta`, `Rho`
  - **2nd & 3rd Order**: `Vanna`, `Volga` (Vomma), `Charm`, `Speed`, `Zomma`, `Color`
  - Configurable `DayCountConvention` scaling: `Act365` (`/ 365.0`), `Act252` (`/ 252.0`), and 0DTE `IntradayMarketMinutes` (`252 * 390 = 98,280` min/yr).
- **Robust Implied Volatility & Volatility Analytics**:
  - **European IV**: 3rd-order Halley solver with cached-endpoint Brent fallback, Manaster-Koehler inflection seeding, and explicit `NearIntrinsic` / `ArbitrageViolation` boundary states.
  - **American IV**: `BS2002` or warm-start tight bracketing (`[0.72 * seed, 1.28 * seed]`) cutting binomial tree evaluations by $4\times\text{--}6\times$.
  - **SVI Surface & Arbitrage Monitor**: Gatheral Raw-SVI calibration via Zeliade quasi-explicit linear reduction + 2D Nelder-Mead refinement, dense Durrleman $g(k)$ butterfly arbitrage scanning, and cross-expiry calendar spread checks.
  - **Historical Volatility Estimators**: Zero-allocation Welford `close_to_close`, `parkinson`, `garman_klass`, and overnight-gap-robust `yang_zhang`.
- **Unthrottled Streaming `ChainBook`**:
  - Integer `UnderlyingId(u32)` / `ContractId(u32)` slot indexing, `MarkPricePolicy` (`Mid`, `Microprice`, `WeightedMid`, `Last`), quote-quality classification (`CrossedOrLocked`, `OneSidedZeroBid`, `WideSpreadStale`, `InvalidQuote`), and `SpotTickMode` (`StickyVolFastReprice` vs `ExactWarmReinvert`).

---

## Measured Performance Summary

Measured via `greeks-bench` on an 8-thread x86\_64 Linux host (`11th Gen Intel i7-1165G7`, `rustc 1.100.1`, `--release`, `lto = "thin"`, `codegen-units = 1`) instrumented with `CountingAllocator` ([BENCHMARK_RESULTS.json](BENCHMARK_RESULTS.json) | [Full Benchmark Report](docs/PERFORMANCE_BENCHMARKS.md)):

| Benchmark | Items / Iter | Native p50 | Native Mean | Native p99 | Heap Allocs / Iter |
| :--- | :---: | ---: | ---: | ---: | :---: |
| `single_bsm_iv_and_11_greeks` | 1 | **263 ns** | 272.3 ns | 327 ns | **0 (0 B)** |
| `single_bs2002_iv_and_11_greeks` | 1 | **102.37 µs** | 105.60 µs | 135.20 µs | **0 (0 B)** |
| `single_lr_101_iv_and_11_greeks` | 1 | **83.33 µs** | 122.79 µs | 263.12 µs | **0 (0 B)** |
| `single_crr_100_iv_and_11_greeks` | 1 | **89.76 µs** | 105.65 µs | 265.69 µs | **0 (0 B)** |
| `single_crr_256_iv_and_11_greeks` | 1 | **470.37 µs** | 488.09 µs | 607.08 µs | **0 (0 B)** |
| `chain_500_bsm_seq` | 500 | **177.68 µs** | 182.43 µs | 220.14 µs | **0 (0 B)** |
| `chain_500_bsm_parallel` | 500 | **50.96 µs** | 53.47 µs | 87.78 µs | ~1.0 (Rayon/Vec) |
| `chain_500_lr_101_parallel` | 500 | **16.33 ms** | 16.80 ms | 20.35 ms | ~1.0 (Rayon/Vec) |
| `chain_500_crr_256_parallel` | 500 | **91.20 ms** | 92.19 ms | 105.14 ms | 1.0 (Rayon/Vec) |
| `stream_option_tick_bsm_warm` | 1 | **281 ns** | 284.4 ns | 343 ns | **0 (0 B)** |
| `stream_underlying_1000_sticky_reprice` | 1,000 | **64.35 µs** | 65.62 µs | 73.13 µs | **0 (0 B)** |
| `stream_batch_100k_mixed_ticks` | 100,000 | **32.13 ms** | 32.31 ms | 34.37 ms | **0 (0 B)** |

**1T Headless Chrome WASM (v1.0.4, incl. JS ↔ WASM JSON serialization, 31 chunks):** Single BSM IV + 11 Greeks `3.67 µs` p50 / `3.77 µs` mean; 500-contract BSM chain `930.00 µs` p50 / `926.13 µs` mean; warm option tick `2.07 µs` p50 / `2.15 µs` mean; 1,000-contract sticky reprice `1.26 ms` p50 / `1.31 ms` mean.

Via Python `ctypes` FFI (`bindings/python/test_ffi.py`), a 500-contract batch with term-structure rates and discrete dividends solves in **0.49 ms**, and a 100,000-tick mixed `ChainBook` burst executes in **845.41 ms** (**118,286 ticks/sec**, **140,761 Greek events/sec**).

---

## Quickstart

### 1. Build & Verify the Rust Workspace

```bash
cargo test --workspace --release
cargo run --release -p greeks-bench
```

### 2. Run the Web / OpenFin Terminal Locally

```bash
# Compile greeks-wasm and generate JS/TS bindings
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
cargo build --release --target wasm32-unknown-unknown -p greeks-wasm
wasm-bindgen --target web --out-dir apps/terminal/src/wasm \
  target/wasm32-unknown-unknown/release/greeks_wasm.wasm

# Start the React 19 + Vite terminal
pnpm --dir apps/terminal install --frozen-lockfile
pnpm --dir apps/terminal dev
```

### 3. CLI (`greeks-cli`)

```bash
# Single contract valuation + 11 Greeks
cargo run --release -p greeks-cli -- price \
  --spot 42 --strike 40 --t 0.5 --rate 0.10 --market-price 4.7594 --right call --json

# Parallel batch evaluation from CSV/JSON
cargo run --release -p greeks-cli -- chain --input chain.csv --model leisen-reimer --steps 101 --format json

# Unthrottled NDJSON stdin -> stdout streaming pipe
cat ticks.ndjson | cargo run --release -p greeks-cli -- stream --mark-policy microprice
```

### 4. REST + Binary WebSocket Server (`greeks-server`)

```bash
cargo run --release -p greeks-server -- --bind 127.0.0.1:8787
# OpenAPI 3.1 spec:   GET  http://127.0.0.1:8787/api/v1/openapi.json
# Core & Isolated API: POST /api/v1/{price,chain,iv,hv,svi-fit,export/payoff-studio}
# RBAC headers:       X-Entitlement-Tier (dma_basic | electronic_cob | floor_institutional), X-Entitlement-Mask
# Streaming IPC:      WS   ws://127.0.0.1:8787/ws/v1/stream (JSON commands or 56B/160B binary frames)
```

### 5. Native FFI (C / C++ / C# .NET 8 / Python)

```bash
# Build shared & static C ABI libraries (libgreeks_ffi.so / .a / .dll)
cargo build --release -p greeks-ffi

# Validate C11 / C++20 headers & run C feed-handler sample
gcc -fsyntax-only -Wall -Wextra -std=c11 bindings/c/greeks_engine.h
g++ -x c++ -std=c++20 -Wall -Wextra -fsyntax-only bindings/c/greeks_engine.h
gcc -O3 -std=c11 bindings/c/example_activ_stream.c -Ibindings/c -Ltarget/release -lgreeks_ffi -lm -Wl,-rpath,'$ORIGIN/../../target/release' -o /tmp/activ_stream && /tmp/activ_stream

# Run Python FFI ABI, accuracy, and 100k-tick burst verification
python3 bindings/python/test_ffi.py

# Build C# .NET 8 Native Interop library
dotnet build bindings/csharp/GreeksEngine.Native/GreeksEngine.Native.csproj -c Release
```

---

## Author & License

- **Author**: **Umer Farooq Baig** · [GitHub](https://github.com/small2cats) · [LinkedIn](https://www.linkedin.com/in/ufb)
- **License**: Licensed under the **GNU General Public License v3.0 (`GPL-3.0-or-later`)**. See [LICENSE](LICENSE) and [Cargo.toml](Cargo.toml).
