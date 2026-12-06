# Production Integration Guide

This guide covers embedding `options-greeks-engine` across C/C++ feed handlers, C# .NET 8 desktop OMS/EMS workstations, Python research pipelines, browser/OpenFin terminals, CLI Unix streams, REST/WebSocket IPC services, and **Options Payoff Studio** strategy handoffs.

---

## 1. C / C++ Native Feed Handlers (`bindings/c/greeks_engine.h`)

Build the C ABI shared and static libraries (`target/release/libgreeks_ffi.so`, `libgreeks_ffi.a`, or `greeks_ffi.dll` on Windows):

```bash
cargo build --release -p greeks-ffi
```

### 1.1 ABI Struct Layout Guarantees
All structs match Rust `#[repr(C)]` byte-for-byte and are verified at compile time via `GREEKS_STATIC_ASSERT` in [bindings/c/greeks_engine.h](bindings/c/greeks_engine.h):

| C Struct | Size (Bytes) | Role |
| :--- | :---: | :--- |
| `GreeksOptionQuoteC` | `56` | Single option quote input (`spot`, `strike`, `time_to_expiry_years`, `market_price`, `bid`, `ask`, `right`) |
| `GreeksEngineSettingsC` | `40` | Model, `tree_steps`, `vol_source`, `implied_vol_mode`, `day_count`, rate/div/HV/override |
| `GreeksRatePointC` | `16` | `{ tenor_years, rate }` curve point |
| `GreeksDiscreteDividendC` | `16` | `{ time_years, amount }` ex-dividend point |
| `GreeksOutputC` | `128` | Price, IV, HV, vol used, all 11 Greeks, `early_exercise_optimal`, `status` |
| `GreeksMarketTickC` | `56` | Mixed batch option (`tick_kind=0`) / underlying (`tick_kind=1`) tick |
| `GreeksTickEventC` | `160` | Emitted tick event (`contract_id`, `quality`, `seq_no`, `ts_ns`, `mark_price`, `output`) |
| `GreeksSviParamsC` | `64` | Calibrated Raw-SVI parameters, `rmse_vol`, `min_durrleman_g`, flags |

### 1.2 Zero-Allocation Feed Callback Pattern
See [bindings/c/example_activ_stream.c](bindings/c/example_activ_stream.c) for a complete runnable L1 feed-handler template:

```c
#include "greeks_engine.h"

// 1. Setup once at feed startup
GreeksChainBookHandle *book = greeks_chain_book_new(
    GREEKS_MODEL_BLACK_SCHOLES_MERTON, 101,
    GREEKS_DAYCOUNT_ACT365, GREEKS_MARK_MICROPRICE);
uint32_t uid = greeks_chain_book_register_underlying(book, 100.0, 0.015, 0.25);
uint32_t cid = greeks_chain_book_register_contract(book, uid, 100.0, 0.25, GREEKS_RIGHT_CALL, 0.048);

// 2. Inside L1 option quote callback (0 B heap allocation)
GreeksTickEventC ev;
if (greeks_chain_book_on_option_tick(book, cid, bid, ask, bid_sz, ask_sz, last, ts_ns, &ev) == 0) {
    // consume ev.mark_price, ev.quality, ev.output.delta, ...
}

// 3. Inside L1 underlying trade callback or mixed burst
GreeksTickEventC ring[1024];
int32_t n = greeks_chain_book_on_underlying_tick(
    book, uid, spot, ts_ns, GREEKS_SPOT_STICKY_VOL_FAST_REPRICE, ring, 1024);

// Or burst ingestion of mixed GreeksMarketTickC frames:
int32_t m = greeks_chain_book_ingest_batch(book, ticks, tick_count, ring, 1024);
```

Compile & run:

```bash
gcc -O3 -std=c11 bindings/c/example_activ_stream.c -Ibindings/c \
  -Ltarget/release -lgreeks_ffi -lm -Wl,-rpath,'$ORIGIN/../../target/release' -o /tmp/activ_stream
/tmp/activ_stream
```

---

## 2. C# / .NET 8 WPF & WinForms OMS (`bindings/csharp/GreeksEngine.Native/`)

The .NET 8 wrapper uses source-generated `[LibraryImport]`, `Span<T>`, `ReadOnlySpan<T>`, and a `SafeHandle`-managed `NativeChainBook` with zero managed-to-native marshaling allocations on tick hot paths.

```bash
dotnet build bindings/csharp/GreeksEngine.Native/GreeksEngine.Native.csproj -c Release
```

### 2.1 Stateless Batch Chain & SVI Calibration
```csharp
using GreeksEngine.Native;

var settings = EngineSettingsNative.Default(riskFreeRate: 0.048, dividendYield: 0.01);
Span<OptionQuoteNative> quotes = stackalloc OptionQuoteNative[2];
quotes[0] = new OptionQuoteNative(150.0, 150.0, 0.25, 6.45, OptionRight.Call);
quotes[1] = new OptionQuoteNative(150.0, 150.0, 0.25, 5.10, OptionRight.Put);

Span<GreeksOutputNative> outputs = stackalloc GreeksOutputNative[2];
ReadOnlySpan<RatePointNative> curve = [new(0.08, 0.044), new(0.50, 0.049)];
ReadOnlySpan<DiscreteDividendNative> divs = [new(0.15, 0.75)];

GreeksEngineClient.ComputeChain(quotes, settings, outputs, curve, divs);
```

### 2.2 Streaming `NativeChainBook` Inside a Desktop OMS Feed Thread
```csharp
using var book = new NativeChainBook(
    PricingModel.BlackScholesMerton,
    treeSteps: 101,
    DayCountConvention.Act365,
    MarkPricePolicy.Microprice);

uint uid = book.RegisterUnderlying(initialSpot: 150.0, dividendYield: 0.01, historicalVolatility: 0.24);
uint cid = book.RegisterContract(uid, strike: 150.0, timeToExpiryYears: 0.25, OptionRight.Call, riskFreeRate: 0.048);

// Zero-allocation single option tick
if (book.OnOptionTick(cid, bid: 6.40, ask: 6.50, bidSize: 30, askSize: 20, last: 6.45, tsNs: 1_700_000_000_000, out var ev))
{
    // Dispatch ev.Output to ObservableCollection / WPF UI model
}

// Mixed burst ingestion into pre-allocated TickEventNative[] ring
Span<MarketTickNative> burst = /* populated from feed socket */;
Span<TickEventNative> eventRing = new TickEventNative[1024];
int written = book.IngestBatch(burst, eventRing);
```

Ensure `greeks_ffi.dll` (Windows) or `libgreeks_ffi.so` (Linux) is copied beside your `.NET` executable output directory.

---

## 3. Python `ctypes` Research & Validation (`bindings/python/`)

[bindings/python/greeks_engine.py](bindings/python/greeks_engine.py) auto-loads `target/release/libgreeks_ffi.so` (or `.dll`/`.dylib`, overridable via `GREEKS_FFI_LIB`) and exposes typed `ctypes.Structure` classes plus `compute_single`, `compute_chain`, `solve_iv`, `fit_svi`, and context-managed `ChainBook`.

```python
from bindings.python.greeks_engine import (
    ChainBook, DayCountConvention, GreeksEngineSettingsC, GreeksOptionQuoteC,
    MarkPricePolicy, OptionRight, PricingModel, VolatilitySource,
    compute_chain, fit_svi,
)

settings = GreeksEngineSettingsC.default(
    risk_free_rate=0.048,
    vol_source=VolatilitySource.IMPLIED,
)
quotes = [
    GreeksOptionQuoteC(spot=150.0, strike=150.0, time_to_expiry_years=0.25, market_price=6.45, bid=6.40, ask=6.50, right=OptionRight.CALL)
]
outputs = compute_chain(quotes, settings)
print(outputs[0].implied_volatility, outputs[0].delta, outputs[0].vanna, outputs[0].color)
```

Verify ABI sizes, Hull benchmark, 500-contract batch, SVI fit, and 100k-tick burst:

```bash
python3 bindings/python/test_ffi.py
```

---

## 4. Web, OpenFin & Electron (`crates/greeks-wasm`)

Build the `wasm32` ES module:

```bash
cargo build --release --target wasm32-unknown-unknown -p greeks-wasm
wasm-bindgen --target web --out-dir apps/terminal/src/wasm \
  target/wasm32-unknown-unknown/release/greeks_wasm.wasm
```

Exported functions & stateful class in [crates/greeks-wasm/src/lib.rs](crates/greeks-wasm/src/lib.rs):
- `evaluate_chain_json(quotes_json, params_json)` — full chain pricing + IV + 11 Greeks
- `fit_svi_slice_json(strikes_json, ivs_json, forward, time_to_expiry_years)` — Gatheral Raw-SVI calibration + Durrleman $g(k)$
- `compute_scenario_grid_json(req_json)` — multi-leg Spot $\times$ Vol $\times$ Time shock matrix
- `compute_convergence_json(req_json)` — CRR vs. Leisen-Reimer vs. BSM vs. BS2002 step-convergence profile
- `run_wasm_microbenchmark()` — in-browser latency verification
- `WasmChainBook`: stateful browser/OpenFin streaming book with `new(model, tree_steps, day_count, mark_policy)`, `set_model(model, tree_steps)`, `init_chain(...)`, `on_option_tick_json(...)`, and `on_underlying_tick_json(...)`.

---

## 5. CLI Pipes & Batch Processing (`greeks-cli`)

`greeks-cli` provides four subcommands:
- `price`: Single contract valuation (`--spot`, `--strike`, `--t` or `--days`, `--market-price`, `--right`, `--model`, `--steps`, `--rate`, `--div`, `--hv`, `--override-vol`, `--day-count`, `--iv-mode`, `--json`).
- `chain`: Parallel CSV or JSON chain evaluation (`--input` / positional file or stdin, `--format table|json|csv`, `--output`).
- `stream`: Unthrottled line-by-line NDJSON `stdin -> stdout` `ChainBook` processor (`--model`, `--steps`, `--day-count`, `--mark-policy`, `--max-spread-ratio`).
- `payoff-export`: Converts chain/legs JSON into a `PayoffStudioInteropPayload` conforming to `schemas/payoff-studio-interop.v1.json`.

---

## 6. REST OpenAPI 3.1 & Binary WebSocket IPC (`greeks-server`)

Start the server (defaults to `127.0.0.1:8787`, overridable via `--bind` or `GREEKS_BIND`):

```bash
cargo run --release -p greeks-server -- --bind 127.0.0.1:8787
```

### 6.1 HTTP Endpoints
- `GET /health` — Service status, version, and engine identity (`greeks-core`).
- `GET /api/v1/openapi.json` — Live OpenAPI 3.1 specification.
- `POST /api/v1/price` — Single option pricing + 11 Greeks (flat rate or `rateCurve` + `discreteDividends`).
- `POST /api/v1/chain` — Parallel batch chain evaluation.
- `POST /api/v1/iv` — **Isolated** European/American implied volatility inversion without full chain/Greeks overhead.
- `POST /api/v1/hv` — **Isolated** Historical Volatility estimators (`closeToClose`, `parkinson`, `garmanKlass`, `yangZhang`).
- `POST /api/v1/svi-fit` — Single-expiry Raw-SVI calibration & butterfly arbitrage report.
- `POST /api/v1/export/payoff-studio` — Generates a validated `payoff-studio-interop.v1.json` payload.

All REST endpoints honor `X-Entitlement-Tier` (`dma_basic | electronic_cob | floor_institutional`), `X-Entitlement-Mask`, and `X-Entitlement-Caps` headers per [schemas/platform-entitlements.v1.json](../schemas/platform-entitlements.v1.json), returning `HTTP 403 Forbidden` with `requiredCapability` when an unentitled primitive is requested and masking higher-order Greeks (`vanna..color`) on basic DMA seats.

### 6.2 WebSocket Streaming (`/ws/v1/stream`)
Supports both JSON control/tick frames and packed little-endian binary frames:
- **JSON Control Commands**: `configure`, `register_underlying`, `register_contract`, `option_tick`, `underlying_tick`.
- **Binary Inbound Frame (`56` bytes per tick, multiples of 56 bytes accepted)**:
  - `[0]` `tick_kind` (`0` = Option, `1` = Underlying)
  - `[1]` `spot_mode` (`0` = `StickyVolFastReprice`, `1` = `ExactWarmReinvert`)
  - `[2..4]` padding (`2` bytes)
  - `[4..8]` `handle_id` (`u32` LE: `ContractId` or `UnderlyingId`)
  - `[8..16]` `ts_ns` (`u64` LE)
  - `[16..56]` five `f64` LE values (`f0..f4`: option `[bid, ask, bid_size, ask_size, last]`; underlying `[spot, ...]`)
- **Binary Outbound Frame (`160` bytes per `GreeksTickEventC` event)**:
  - `[0..4]` `contract_id` (`u32` LE), `[4]` `quality` (`u8`), `[5..8]` padding, `[8..16]` `seq_no` (`u64` LE), `[16..24]` `ts_ns` (`u64` LE), `[24..32]` `mark_price` (`f64` LE), `[32..152]` 15 `f64` LE analytics fields (`theoretical_price` through `color`), `[152]` `early_exercise_optimal` (`u8`), `[153]` `status` (`u8`), `[154..160]` padding.

---

## 7. Options Payoff Studio JSON Interop (`schemas/payoff-studio-interop.v1.json`)

Multi-leg strategies constructed in `apps/terminal`, `greeks-cli payoff-export`, or `POST /api/v1/export/payoff-studio` serialize directly to [schemas/payoff-studio-interop.v1.json](schemas/payoff-studio-interop.v1.json) (`schemaVersion: "1.0"`):

```json
{
  "schemaVersion": "1.0",
  "sourceEngine": "options-greeks-engine",
  "symbol": "SPY",
  "spot": 585.40,
  "valuationTimestampUtc": "2026-12-06T14:30:00Z",
  "rateCurve": [{ "tenorYears": 0.08, "rate": 0.045 }],
  "discreteDividends": [{ "timeYears": 0.12, "amount": 1.65 }],
  "legs": [
    {
      "contractId": "SPY-585C-30D",
      "right": "Call",
      "strike": 585.0,
      "expirationIso": "2027-01-05",
      "timeToExpiryYears": 0.08219,
      "quantity": 10,
      "multiplier": 100,
      "markPrice": 11.20,
      "theoreticalPrice": 11.20,
      "impliedVolatility": 0.1642,
      "greeks": {
        "delta": 0.521, "gamma": 0.014, "vega": 0.668, "theta": -0.184, "rho": 0.241,
        "vanna": -0.009, "volga": 0.004, "charm": -0.002, "speed": -0.0003, "zomma": 0.0008, "color": -0.0005
      }
---

## 8. Single-Widget Isolation, Shared RBAC & Tandem Bridge (`v1.0.2`)

- **Chromeless Single-Widget Embed:** Mount any isolated terminal panel inside an OMS frame via `?widget=chain|surface|scenario|curves|inspector&embed=1&tier=electronic_cob` and push live seat permissions over `window.postMessage({ type: 'oms:set-entitlements', policy }, '*')`.
- **Policy-Gated Native FFI:** Call `greeks_compute_single_with_policy(..., &policy, &out)` (`greeks_policy_preset(GREEKS_TIER_DMA_BASIC)`) to mask 2nd/3rd-order Greeks (`NaN`) and reject American tree models (`-4`) inside C/C#/.NET/Python runtimes.
- **1-Click Tandem Bridge (`BroadcastChannel('small2cats.trading.v1')`):** Clicking **Send -> Payoff** in `apps/terminal` broadcasts a `payoff-studio-interop.v1.json` envelope (`{ type: 'greeks-to-payoff', payload }`) directly into **[options-payoff-studio](https://github.com/small2cats/options-payoff-studio)**, while `{ type: 'payoff-to-greeks', payload }` and `{ type: 'oms:set-entitlements', policy }` synchronize legs and seat tiers in reverse.
