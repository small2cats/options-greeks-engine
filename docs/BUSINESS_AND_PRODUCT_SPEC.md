# Business & Product Specification

**Author**: Umer Farooq Baig ([GitHub](https://github.com/small2cats) · [LinkedIn](https://www.linkedin.com/in/ufb))  
**Scope**: Product requirements, institutional trading desk workflows, edge-residency economics, streaming market-data policy, and legacy OMS reconciliation strategy for `options-greeks-engine`.

---

## 1. Executive Summary & Product Thesis

Institutional options desks depend on sub-millisecond theoretical pricing, implied volatility inversion, and multi-order Greek risk metrics across thousands of live contracts. Historically, many institutional OMS/EMS platforms have delegated these calculations to centralized calculation farms or coupled UI-thread timers—introducing network round-trip jitter, artificial throttling, opaque fallback substitutions, and legacy numerical shortcuts that silently distort risk.

**Options Greeks Engine** is architected around a single product principle: **quantitative computation belongs at the edge, co-located with the market data tick or trader decision surface, using one deterministic kernel across every runtime.**

By compiling `greeks-core` directly into native shared libraries (`greeks-ffi`), WebAssembly (`greeks-wasm`), CLI Unix pipes (`greeks-cli`), and a low-latency IPC server (`greeks-server`), every surface—desktop OMS, browser/OpenFin terminal, feed handler, and Python research notebook—produces bit-consistent analytics with zero heap allocations on hot paths.

---

## 2. Institutional Desk Use Cases

### 2.1 Market-Making Live Option Chain Quoting
- **Workflow**: Automated and semi-automated market makers ingest L1 top-of-book updates across hundreds of strikes per underlying and require immediate IV updates, theoretical fair values, and Delta/Gamma/Vega adjustments before quoting or pulling orders.
- **Engine Capabilities**:
  - `ChainBook` binds each contract to a dense integer `ContractId(u32)` and each underlying to an `UnderlyingId(u32)`—eliminating string-key hash lookups on the feed callback.
  - Configurable `MarkPricePolicy` (`Mid`, `Microprice`, `WeightedMid`, `Last`) aligns fair-value inversion with quote depth imbalance rather than naive `(Bid + Ask) / 2`.
  - Single-contract warm option ticks complete in **692 ns (p50)** with **0 B** heap allocations.

### 2.2 Pre-Trade OMS Risk Checks
- **Workflow**: Before routing a multi-leg spread or sweep order, an OMS/EMS pre-trade risk gate validates theoretical fair value, net portfolio Delta/Gamma/Vega exposure, and quote sanity against live market conditions.
- **Engine Capabilities**:
  - Explicit 8-state `ResultStatus` (`Ok`, `AtExpiry`, `AtExpiryPinned`, `ZeroVolatilityDeterministic`, `FallbackToHistorical`, `ArbitrageViolation`, `NotConverged`, `InvalidInput`) prevents downstream risk checks from silently consuming `NaN` values or mistaking a historical-volatility fallback for a true implied volatility.
  - `TermStructureRateProvider` supports sorted, deduplicated rate curves (`LinearRate` and `LogDiscountFactor` interpolation) so short-dated and LEAPS legs price off the exact yield curve without division-by-zero hazards.

### 2.3 0DTE Intraday Charm, Color & Vanna Decay Tracking
- **Workflow**: Same-day expiration (0DTE) index and single-stock option books experience extreme Gamma acceleration and rapid intraday Delta/Gamma decay (`Charm` and `Color`) as well as spot-volatility cross-sensitivity (`Vanna`). Standard `ACT/365` calendar-day time steps misrepresent remaining trading-session variance during the 6.5-hour cash market window.
- **Engine Capabilities**:
  - `DayCountConvention::IntradayMarketMinutes` measures time-to-expiry in regular session minutes (`252 * 390 = 98,280` minutes/year) while scaling `Theta`, `Charm`, and `Color` per trading day (`/ 252.0`).
  - Full 11-Greek closed-form and lattice support surfaces `Vanna`, `Volga`, `Charm`, `Speed`, `Zomma`, and `Color` natively alongside 1st-order Greeks.

### 2.4 Discrete Ex-Dividend Early Call Exercise Monitoring
- **Workflow**: Prior to an equity ex-dividend date, American call holders must compare remaining time value against the upcoming cash dividend drop to decide whether early exercise is optimal; short call desks face assignment risk if extrinsic value falls below the dividend.
- **Engine Capabilities**:
  - `DiscreteDividend { time_years, amount }` integrates into both BSM (Schroder escrowed-spot adjustment) and American binomial trees (`CoxRossRubinstein`, `LeisenReimer`), adding back the present value of remaining future dividends at each early-exercise lattice node.
  - Outputs `early_exercise_optimal: bool` directly in `FullGreeks` / `GreeksOutput` / `GreeksOutputC` so OMS risk blotters can flag assignment exposure automatically.

### 2.5 Portfolio Scenario Shock Testing & Strategy Handoff
- **Workflow**: Risk managers and volatility traders evaluate multi-leg structures across joint Spot ($\Delta S\%$), Volatility ($\Delta \sigma$ pts), and Time-Decay ($\Delta t$) matrices before exporting validated legs to payoff visualization tools.
- **Engine Capabilities**:
  - `compute_scenario_grid` computes aggregated multi-leg `pnl`, `theoretical_price`, `delta`, `gamma`, `vega`, `theta`, `vanna`, and `charm` across arbitrary `StrategyLegSpec` arrays.
  - `PayoffStudioInteropPayload` (`schemas/payoff-studio-interop.v1.json`) provides a versioned, zero-ambiguity JSON handoff contract to **Options Payoff Studio**.

---

## 3. Edge Residency vs. Centralized Calculation Farm Economics

| Architectural Dimension | Centralized Calculation Farm | Edge-Resident (`options-greeks-engine`) |
| :--- | :--- | :--- |
| **Network & Serialization Overhead** | Every tick or chain snapshot requires IPC/RPC serialization, TCP/WebSocket hops, and server-side queuing (`1–15+ ms` jitter under load). | In-process C11 ABI / WASM execution (`692 ns` single tick; `136.93 µs` for 500-contract BSM chain). Zero network hop. |
| **Bandwidth Consumption** | Requires streaming full market-data fan-out to central farm and streaming full 11-Greek matrices back to every workstation. | Consumes L1 market data already present at the client/feed handler; zero outbound analytics bandwidth. |
| **Tail-Latency SLA Predictability** | Shared multi-tenant servers suffer GC pauses, noisy-neighbor contention, and burst queue backlogs at market open/close. | Zero heap allocations on hot paths (`0 B` verified via `CountingAllocator`); deterministic thread-local or Rayon execution. |
| **Cross-Surface Consistency** | Desktop OMS, web portals, and Python scripts frequently drift onto separate vendor libraries or stale server builds. | One Rust `greeks-core` source of truth compiled to FFI, WASM, CLI, and REST/WS IPC. |

---

## 4. Tick-by-Tick Market Data Design (`ChainBook`)

High-throughput option market data feeds such as **Activ Financial** and **OPRA multicast** produce extreme message asymmetry: an underlying equity tick effectively invalidates the spot input for hundreds of option contracts simultaneously, while individual option top-of-book ticks arrive continuously with heterogeneous quote quality.

### 4.1 Unthrottled Streaming Architecture
- **No artificial UI or feed throttling**: Legacy workstations frequently mask slow calculation engines behind 250 ms–1,000 ms conflation timers. `ChainBook` ingests ticks as fast as the feed callback delivers them (`>1.34M` warm option ticks/sec in Rust; `>118k` mixed ticks/sec even across Python `ctypes` marshaling).
- **Pre-allocated SoA Slot Indexing**: Underlyings and contracts register once at startup (`UnderlyingId(u32)`, `ContractId(u32)`), eliminating hash tables and string allocations on the tick path.

### 4.2 Mark Price Selection (`MarkPricePolicy`)
- `Mid`: `0.5 * (bid + ask)` — standard symmetric top-of-book mark.
- `Microprice` / `WeightedMid`: Size-weighted top-of-book mark `(bid * ask_size + ask * bid_size) / (bid_size + ask_size)` (falls back to `Mid` if total size $\le 0$). Captures short-term order-book pressure on wide option spreads.
- `Last`: Uses `last` trade price when finite and positive, otherwise falls back to `Mid` (or capped to `<= ask` when `bid == 0`).

### 4.3 Quote Sanity & Quality Classification (`QuoteQuality`)
Every `GreeksTickEvent` emits an explicit `QuoteQuality` classification alongside the analytics output:
- `Valid (0)`: Normal two-sided market within `max_spread_ratio` (default `0.75`).
- `CrossedOrLocked (1)`: `bid > ask` (crossed) or `|bid - ask| <= 1e-12` (locked); crossed markets return `NaN` mark and trigger fallback handling rather than corrupting IV.
- `OneSidedZeroBid (2)`: `bid == 0.0 && ask > 0.0` (common in deep OTM options); assigns `0.5 * ask` (or valid `last <= ask` under `Last` policy) while explicitly flagging one-sided liquidity.
- `WideSpreadStale (3)`: `(ask - bid) / mid > max_spread_ratio`; flags stale or stub quotes for downstream quoting/risk filters.
- `InvalidQuote (4)`: Non-finite/negative quotes or `ask == 0.0` without valid fallback.

### 4.4 Underlying Spot Repricing Strategy (`SpotTickMode`)
When an underlying equity/index tick arrives, `ChainBook` supports two explicit modes per tick:
1. **`StickyVolFastReprice` (Default hot path)**: Holds each contract's cached `warm_iv` constant under sticky-strike dynamics and recomputes theoretical price plus all 11 Greeks across the entire chain (`185.40 µs` p50 for 1,000 contracts = `5.05M contract reprices/sec`).
2. **`ExactWarmReinvert`**: Re-inverts implied volatility across every contract in the underlying's chain using each slot's cached `warm_iv` as a tight warm-start seed (parallelized via Rayon when the `parallel` feature is active).

---

## 5. Illustrative Legacy Compatibility Pattern: Coarse-Grid Binomial IV Quantization

### 5.1 Legacy Workstation Compatibility Pattern
Older desktop options workstations sometimes expose coarse binomial implied-volatility search lattices or hard-coded fallback floors when migrating desks onto continuous solvers. To illustrate how an options engine can support migration cutover without polluting live risk, `options-greeks-engine` models two classic legacy anomalies explicitly:
1. **Coarse `8.75%` Quantization Grid**: Binomial implied volatilities snapped to discrete buckets spaced `0.0875` (`8.75%` volatility, matching a `280% / 32` coarse search lattice) anchored at `0.0005`:
   $$\sigma_{\text{legacy}}(b) = 0.0005 + b \times 0.0875, \quad b \in \{0, 1, \dots, 80\}$$
   An option whose true market IV was `18.5%` (`0.1850`) was quantized to bin $2$ (`17.55%`), while `22.0%` snapped to bin $3$ (`26.30%`)—an artificial jump of up to **4.375 volatility points**.
2. **`35.05%` Fallback Floor**: When the legacy coarse search failed to bracket or converge near intrinsic/deep-ITM regions, it silently fell back to bin $4$ (`0.0005 + 4 * 0.0875 = 0.3505`, or `35.05%`) and fed that distorted volatility directly into theoretical price and Delta/Gamma/Vega calculations.

### 5.2 Quantitative & Business Impact
- **Mispriced Vega & Gamma on Low-Vol Equities**: Injecting a `35.05%` floor onto a `16%`-vol utility or index contract inflates theoretical option prices, flattens near-ATM Gamma, and overstates OTM Vega/Delta exposure—leading to distorted hedge ratios in pre-trade risk aggregation.
- **Unexplained P&L Attribution Noise**: When market IV crosses the midpoint between two `8.75%` bins, quantized Delta and Vega jump discontinuously on tiny quote ticks even when market conditions are stable.

### 5.3 Product Solution: `ImpliedVolMode`
To let institutional desks run side-by-side migration checks against coarse-grid legacy displays without polluting production Greeks, `options-greeks-engine` models quantization explicitly through `ImpliedVolMode`:

| Mode | `implied_volatility` Field | Volatility Driving Greeks & Theo | Intended Use |
| :--- | :--- | :--- | :--- |
| **`Precise` (Default)** | Continuous Halley/Brent or BS2002-seeded Brent (`1e-10` tolerance) | Exact solved `implied_volatility` | Production quoting, risk, SVI fitting, and research |
| **`LegacyGridDisplayOnly`** | Snapped via `snap_to_legacy_grid()` on CRR/LR (`0.0005 + bin * 0.0875`) | **Exact continuous IV** | Desk migration UAT where traders compare legacy screen grids while preserving clean risk |
| **`LegacyGridStrict`** | Snapped via `snap_to_legacy_grid()` with `0.3505` non-convergence floor | **Snapped / floored IV** | Exact regression parity testing against legacy OMS/EMS workstation snapshots |

By separating display parity from risk math—and documenting the exact discretization constants in `crates/greeks-core/src/iv.rs`—engineering and product teams gain full auditability during platform cutover.

### 5.4 Production Risk & Decision-Safety Safeguard
Because quantized (`8.75%`) or floored (`35.05%`) volatility directly distorts theoretical fair values, hedge ratios, and pre-trade margin checks, `ImpliedVolMode` enforces strict operational boundaries so legacy compatibility never compromises financial decisions:
- **Safe Production Default (`Precise`)**: Every live pricing, quoting, and risk interface defaults to `ImpliedVolMode::Precise` (`1e-10` continuous convergence), ensuring traders and risk managers never act on bucketed or floored volatility.
- **Display-Only Cutover Isolation (`LegacyGridDisplayOnly`)**: During desk migration UAT, traders accustomed to legacy screen formatting only ever observe quantized numbers in the display column while theoretical fair value, Delta, Gamma, Vega, Theta, and scenario risk strictly consume exact continuous IV—guaranteeing side-by-side familiarity without corrupting hedges or P&L attribution.
- **Offline Regression Gate (`LegacyGridStrict`)**: Strict legacy emulation is restricted strictly to offline regression harnesses verifying historical workstation snapshots and is explicitly gated out of live quoting, order routing, and production risk aggregation.
