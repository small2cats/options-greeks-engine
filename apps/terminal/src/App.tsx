import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Activity,
  BarChart3,
  Cpu,
  Flame,
  GitBranch,
  LineChart,
  Table2,
} from 'lucide-react';
import { MARKET_PRESETS } from './data/presets';
import type {
  ChainContractInput,
  DayCountConvention,
  DiscreteDividend,
  EngineParams,
  EvaluatedContract,
  ImpliedVolMode,
  MarkPricePolicy,
  PricingModel,
  RatePoint,
  StrategyLeg,
  ViewId,
} from './types';
import {
  createWasmChainBook,
  ensureWasm,
  evaluateChainWasm,
} from './wasmEngine';
import type { WasmChainBook } from './wasm/greeks_wasm';
import {
  CurvesAndDividendsView,
  ModelInspectorView,
  OptionChainDesk,
  ScenarioRiskView,
  VolatilitySurfaceView,
} from './components/Views';

function parseInitialParams(): { view: ViewId; presetId: string } {
  const qs = new URLSearchParams(window.location.search);
  const hash = window.location.hash.replace(/^#\/?/, '');
  const v = (qs.get('view') || hash || 'chain') as ViewId;
  const validViews: ViewId[] = ['chain', 'surface', 'scenario', 'curves', 'inspector'];
  const preset = qs.get('preset') || 'SPY';
  return {
    view: validViews.includes(v) ? v : 'chain',
    presetId: MARKET_PRESETS.some((p) => p.id === preset) ? preset : 'SPY',
  };
}

export function App() {
  const initial = useMemo(parseInitialParams, []);
  const [wasmReady, setWasmReady] = useState(false);
  const [view, setView] = useState<ViewId>(initial.view);
  const [presetId, setPresetId] = useState<string>(initial.presetId);

  const preset = useMemo(
    () => MARKET_PRESETS.find((p) => p.id === presetId) ?? MARKET_PRESETS[0],
    [presetId],
  );

  const [spot, setSpot] = useState(preset.spot);
  const [rawContracts, setRawContracts] = useState<ChainContractInput[]>(preset.contracts);
  const [selectedExpiry, setSelectedExpiry] = useState<string>(
    preset.contracts[0]?.expiryLabel ?? '',
  );

  const [params, setParams] = useState<EngineParams>({
    model: preset.defaultModel,
    treeSteps: 101,
    volSource: 0,
    impliedVolMode: 0,
    dayCount: preset.defaultDayCount,
    dividendYield: preset.dividendYield,
    historicalVolatility: preset.historicalVol,
    ratePoints: preset.ratePoints,
    discreteDividends: preset.discreteDividends,
  });

  const [markPolicy, setMarkPolicy] = useState<MarkPricePolicy>(0);
  const [streaming, setStreaming] = useState(false);
  const [streamRateHz, setStreamRateHz] = useState(500);
  const [stickySpotMode, setStickySpotMode] = useState(true);
  const [streamStats, setStreamStats] = useState({
    ticksPerSec: 0,
    lastBatchUs: 0,
    totalTicks: 0,
    seqNo: 0,
  });

  const [legs, setLegs] = useState<StrategyLeg[]>([]);
  const chainBookRef = useRef<WasmChainBook | null>(null);

  useEffect(() => {
    ensureWasm().then(() => setWasmReady(true));
  }, []);

  const selectPreset = useCallback((id: string) => {
    const next = MARKET_PRESETS.find((p) => p.id === id);
    if (!next) return;
    setStreaming(false);
    setPresetId(id);
    setSpot(next.spot);
    setRawContracts(next.contracts);
    setSelectedExpiry(next.contracts[0]?.expiryLabel ?? '');
    setParams({
      model: next.defaultModel,
      treeSteps: 101,
      volSource: 0,
      impliedVolMode: 0,
      dayCount: next.defaultDayCount,
      dividendYield: next.dividendYield,
      historicalVolatility: next.historicalVol,
      ratePoints: next.ratePoints,
      discreteDividends: next.discreteDividends,
    });
    setLegs([]);
  }, []);

  // Re-evaluate full chain via Rust->WASM whenever inputs change
  const { evaluatedContracts, evalMs } = useMemo(() => {
    if (!wasmReady) return { evaluatedContracts: [] as EvaluatedContract[], evalMs: 0 };
    const updatedSpotContracts = rawContracts.map((c) => ({ ...c, spot }));
    const { outputs, elapsedMs } = evaluateChainWasm(updatedSpotContracts, params);
    const merged: EvaluatedContract[] = updatedSpotContracts.map((c, idx) => ({
      ...c,
      greeks: outputs[idx],
    }));
    return { evaluatedContracts: merged, evalMs: elapsedMs };
  }, [wasmReady, rawContracts, spot, params]);

  // Seed default 4-leg Iron Condor / ATM Straddle once contracts are evaluated for the active preset
  useEffect(() => {
    if (!wasmReady || evaluatedContracts.length === 0 || legs.length > 0) return;
    const firstExp = selectedExpiry || evaluatedContracts[0].expiryLabel;
    const slice = evaluatedContracts.filter((c) => c.expiryLabel === firstExp);
    const calls = slice.filter((c) => c.right === 0).sort((a, b) => a.strike - b.strike);
    const puts = slice.filter((c) => c.right === 1).sort((a, b) => a.strike - b.strike);
    const atmIdx = calls.reduce(
      (best, c, i) =>
        Math.abs(c.strike - spot) < Math.abs(calls[best].strike - spot) ? i : best,
      0,
    );
    const seeded: StrategyLeg[] = [];
    const push = (c: EvaluatedContract | undefined, qty: number) => {
      if (!c) return;
      seeded.push({
        contractId: c.id,
        symbol: c.symbol,
        right: c.right,
        strike: c.strike,
        expirationIso: c.expirationIso,
        timeToExpiryYears: c.timeToExpiryYears,
        quantity: qty,
        multiplier: 100,
        entryPrice: c.marketPrice,
        baseVolatility: Number.isFinite(c.greeks.implied_volatility)
          ? c.greeks.implied_volatility
          : params.historicalVolatility,
        dividendYield: params.dividendYield,
        greeks: c.greeks,
      });
    };
    push(calls[atmIdx], 2);
    push(puts[atmIdx], 2);
    push(calls[Math.min(calls.length - 1, atmIdx + 2)], -2);
    push(puts[Math.max(0, atmIdx - 2)], -2);
    if (seeded.length > 0) setLegs(seeded);
  }, [wasmReady, evaluatedContracts, legs.length, selectedExpiry, spot, params.historicalVolatility, params.dividendYield]);

  // Initialize stateful WasmChainBook whenever streaming starts or contract list changes
  useEffect(() => {
    if (!wasmReady) return;
    chainBookRef.current?.free();
    const book = createWasmChainBook(params.model, params.treeSteps, params.dayCount, markPolicy);
    const payloadQuotes = rawContracts.map((c) => ({
      symbol: c.symbol,
      spot,
      strike: c.strike,
      timeToExpiryYears: c.timeToExpiryYears,
      right: c.right,
      marketPrice: c.marketPrice,
      bid: c.bid,
      ask: c.ask,
    }));
    book.init_chain(
      spot,
      params.dividendYield,
      params.historicalVolatility,
      JSON.stringify(payloadQuotes),
      JSON.stringify(params.ratePoints),
    );
    chainBookRef.current = book;
    return () => {
      chainBookRef.current?.free();
      chainBookRef.current = null;
    };
  }, [wasmReady, rawContracts, markPolicy, params.model, params.treeSteps, params.dayCount]);

  // Unthrottled WASM Tick Simulator Loop
  useEffect(() => {
    if (!streaming || !wasmReady) return;
    let totalTicks = streamStats.totalTicks;
    let seqNo = streamStats.seqNo;

    const timer = window.setInterval(() => {
      const book = chainBookRef.current;
      if (!book || rawContracts.length === 0) return;

      const ticksPerInterval = Math.max(1, Math.round(streamRateHz / 10));
      const t0 = performance.now();
      const updated = [...rawContracts];
      let nextSpot = spot;

      for (let i = 0; i < ticksPerInterval; i++) {
        if (i % 15 === 0) {
          // Underlying spot tick
          const drift = (Math.random() - 0.5) * spot * 0.0008;
          nextSpot = Math.max(1, +(nextSpot + drift).toFixed(2));
          book.on_underlying_tick_json(nextSpot, performance.now() * 1e6, !stickySpotMode);
          seqNo += updated.length;
        } else {
          const idx = Math.floor(Math.random() * updated.length);
          const c = updated[idx];
          const shock = 1 + (Math.random() - 0.5) * 0.015;
          const mid = Math.max(0.02, +(c.marketPrice * shock).toFixed(2));
          const half = Math.max(0.01, +((c.ask - c.bid) * 0.5).toFixed(2));
          const bid = Math.max(0.01, +(mid - half).toFixed(2));
          const ask = +(mid + half).toFixed(2);
          book.on_option_tick_json(idx, bid, ask, 50, 50, mid, performance.now() * 1e6);
          updated[idx] = { ...c, bid, ask, marketPrice: mid, last: mid };
          seqNo += 1;
        }
        totalTicks += 1;
      }

      const elapsedMs = Math.max(0.01, performance.now() - t0);
      const tps = Math.round((ticksPerInterval / elapsedMs) * 1000);
      setSpot(nextSpot);
      setRawContracts(updated);
      setStreamStats({
        ticksPerSec: tps,
        lastBatchUs: elapsedMs * 1000,
        totalTicks,
        seqNo,
      });
    }, 100);

    return () => window.clearInterval(timer);
  }, [streaming, wasmReady, streamRateHz, stickySpotMode, rawContracts, spot]);

  const handleFetchLiveQuote = async (provider: 'finnhub' | 'polygon', key: string) => {
    let liveSpot: number | null = null;
    if (provider === 'finnhub') {
      const res = await fetch(
        `https://finnhub.io/api/v1/quote?symbol=${encodeURIComponent(preset.symbol)}&token=${encodeURIComponent(key)}`,
      );
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const data = await res.json();
      if (typeof data.c === 'number' && data.c > 0) liveSpot = data.c;
    } else {
      const res = await fetch(
        `https://api.polygon.io/v2/aggs/ticker/${encodeURIComponent(preset.symbol)}/prev?apiKey=${encodeURIComponent(key)}`,
      );
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const data = await res.json();
      const close = data?.results?.[0]?.c;
      if (typeof close === 'number' && close > 0) liveSpot = close;
    }
    if (!liveSpot) throw new Error('No spot price returned');
    setSpot(+liveSpot.toFixed(2));
  };

  const navTabs: { id: ViewId; label: string; icon: React.ReactNode }[] = [
    { id: 'chain', label: 'Option Chain & Stream', icon: <Table2 className="h-3.5 w-3.5" /> },
    { id: 'surface', label: 'Smile & SVI Surface', icon: <LineChart className="h-3.5 w-3.5" /> },
    { id: 'scenario', label: 'Scenario & 0DTE Risk', icon: <Flame className="h-3.5 w-3.5" /> },
    { id: 'curves', label: 'Rates & Cash Divs', icon: <GitBranch className="h-3.5 w-3.5" /> },
    { id: 'inspector', label: 'Models & Benchmarks', icon: <BarChart3 className="h-3.5 w-3.5" /> },
  ];

  const switchView = (next: ViewId) => {
    setView(next);
    const url = new URL(window.location.href);
    url.searchParams.set('view', next);
    window.history.replaceState({}, '', url);
  };

  return (
    <div className="min-h-screen bg-[#070A12] text-[#E2E8F0]">
      {/* Institutional Top Telemetry Header */}
      <header className="sticky top-0 z-30 border-b border-[#1C263B] bg-[#0A0F1C]/95 backdrop-blur">
        <div className="mx-auto flex max-w-[1600px] flex-wrap items-center justify-between gap-3 px-4 py-2.5">
          <div className="flex items-center gap-3">
            <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-cyan-500/15 ring-1 ring-cyan-500/40">
              <Cpu className="h-4 w-4 text-cyan-400" />
            </div>
            <div>
              <div className="flex items-center gap-2">
                <h1 className="text-sm font-bold tracking-tight text-slate-100">
                  Options Greeks Engine
                </h1>
                <span className="rounded bg-emerald-500/15 px-1.5 py-0.5 text-[10px] font-semibold text-emerald-300 ring-1 ring-emerald-500/30">
                  RUST · WASM
                </span>
              </div>
              <p className="text-[11px] text-slate-400">
                Institutional Pricing, 1st–3rd Order Greeks &amp; Unthrottled Tick Analytics
              </p>
            </div>
          </div>

          {/* Global Pricing Controls */}
          <div className="flex flex-wrap items-center gap-2 text-xs">
            <select
              aria-label="Symbol Preset"
              value={presetId}
              onChange={(e) => selectPreset(e.target.value)}
              className="rounded border border-[#24324D] bg-[#0E1422] px-2.5 py-1.5 font-semibold text-cyan-300"
            >
              {MARKET_PRESETS.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.symbol} — {p.badge}
                </option>
              ))}
            </select>

            <div className="flex items-center gap-1 rounded border border-[#24324D] bg-[#0E1422] px-2 py-1">
              <span className="text-slate-400">Spot $</span>
              <input
                type="number"
                step="0.25"
                value={spot}
                onChange={(e) => setSpot(Math.max(0.01, Number(e.target.value)))}
                className="mono w-16 bg-transparent font-bold text-emerald-400 outline-none"
              />
            </div>

            <select
              aria-label="Pricing Model"
              value={params.model}
              onChange={(e) =>
                setParams((p) => ({ ...p, model: Number(e.target.value) as PricingModel }))
              }
              className="rounded border border-[#24324D] bg-[#0E1422] px-2 py-1.5 text-slate-200"
            >
              <option value={0}>Black-Scholes-Merton (Euro)</option>
              <option value={2}>Leisen-Reimer (Amer)</option>
              <option value={1}>CRR Binomial (Amer)</option>
              <option value={3}>Bjerksund-Stensland 2002</option>
            </select>

            {(params.model === 1 || params.model === 2) && (
              <div className="flex items-center gap-1 rounded border border-[#24324D] bg-[#0E1422] px-2 py-1">
                <span className="text-slate-400">Steps</span>
                <input
                  type="number"
                  min={11}
                  max={501}
                  step={10}
                  value={params.treeSteps}
                  onChange={(e) =>
                    setParams((p) => ({
                      ...p,
                      treeSteps: Math.max(5, Math.min(501, Number(e.target.value))),
                    }))
                  }
                  className="mono w-12 bg-transparent text-cyan-300 outline-none"
                />
              </div>
            )}

            <select
              aria-label="Day Count"
              value={params.dayCount}
              onChange={(e) =>
                setParams((p) => ({
                  ...p,
                  dayCount: Number(e.target.value) as DayCountConvention,
                }))
              }
              className="rounded border border-[#24324D] bg-[#0E1422] px-2 py-1.5 text-slate-200"
            >
              <option value={0}>ACT/365</option>
              <option value={1}>ACT/252</option>
              <option value={2}>0DTE Market-Min</option>
            </select>

            <select
              aria-label="IV Mode"
              value={params.impliedVolMode}
              onChange={(e) =>
                setParams((p) => ({
                  ...p,
                  impliedVolMode: Number(e.target.value) as ImpliedVolMode,
                }))
              }
              className="rounded border border-[#24324D] bg-[#0E1422] px-2 py-1.5 text-slate-200"
            >
              <option value={0}>IV: Precise</option>
              <option value={1}>IV: Legacy Grid Display</option>
              <option value={2}>IV: Legacy Grid Strict</option>
            </select>

            <div className="mono flex items-center gap-1.5 rounded border border-emerald-500/30 bg-emerald-500/10 px-2.5 py-1 text-[11px] text-emerald-300">
              <Activity className="h-3.5 w-3.5" />
              <span>
                {wasmReady
                  ? `${evaluatedContracts.length} opt in ${evalMs < 0.05 ? '<0.05 ms' : `${evalMs.toFixed(2)} ms`}`
                  : 'Loading WASM...'}
              </span>
            </div>
          </div>
        </div>

        {/* Navigation Tabs */}
        <div className="border-t border-[#141D2E]/80">
          <div className="mx-auto flex max-w-[1600px] items-center gap-1.5 overflow-x-auto px-4 py-2">
            {navTabs.map((t) => (
              <button
                key={t.id}
                onClick={() => switchView(t.id)}
                className={`flex items-center gap-1.5 rounded-md border px-3 py-1.5 text-xs font-medium whitespace-nowrap transition ${
                  view === t.id
                    ? 'border-cyan-500/50 bg-cyan-500/20 text-cyan-300 shadow-[0_0_10px_rgba(6,182,212,0.12)]'
                    : 'border-transparent text-slate-400 hover:bg-[#121A2B] hover:text-slate-200'
                }`}
              >
                {t.icon}
                {t.label}
              </button>
            ))}
          </div>
        </div>
      </header>

      {/* Main Workspace */}
      <main className="mx-auto max-w-[1600px] p-4">
        {!wasmReady ? (
          <div className="flex h-64 items-center justify-center rounded-xl border border-[#1C263B] bg-[#0E1422] text-sm text-slate-400">
            Initializing WebAssembly Quantitative Engine...
          </div>
        ) : (
          <>
            {view === 'chain' && (
              <OptionChainDesk
                symbol={preset.symbol}
                spot={spot}
                contracts={evaluatedContracts}
                params={params}
                selectedExpiry={selectedExpiry}
                onSelectExpiry={setSelectedExpiry}
                streaming={streaming}
                onToggleStream={() => setStreaming((s) => !s)}
                streamRateHz={streamRateHz}
                onChangeStreamRate={setStreamRateHz}
                stickySpotMode={stickySpotMode}
                onToggleStickySpotMode={() => setStickySpotMode((v) => !v)}
                markPolicy={markPolicy}
                onChangeMarkPolicy={setMarkPolicy}
                streamStats={streamStats}
                legs={legs}
                onAddLeg={(c, qty) =>
                  setLegs((prev) => [
                    ...prev,
                    {
                      contractId: c.id,
                      symbol: c.symbol,
                      right: c.right,
                      strike: c.strike,
                      expirationIso: c.expirationIso,
                      timeToExpiryYears: c.timeToExpiryYears,
                      quantity: qty,
                      multiplier: 100,
                      entryPrice: c.marketPrice,
                      baseVolatility: Number.isFinite(c.greeks.implied_volatility)
                        ? c.greeks.implied_volatility
                        : params.historicalVolatility,
                      dividendYield: params.dividendYield,
                      greeks: c.greeks,
                    },
                  ])
                }
                onRemoveLeg={(idx) => setLegs((prev) => prev.filter((_, i) => i !== idx))}
                onClearLegs={() => setLegs([])}
                onImportContracts={(imported) => {
                  setRawContracts(imported);
                  if (imported[0]) {
                    setSpot(imported[0].spot);
                    setSelectedExpiry(imported[0].expiryLabel);
                  }
                }}
                onFetchLiveQuote={handleFetchLiveQuote}
              />
            )}

            {view === 'surface' && (
              <VolatilitySurfaceView spot={spot} contracts={evaluatedContracts} params={params} />
            )}

            {view === 'scenario' && (
              <ScenarioRiskView spot={spot} legs={legs} params={params} />
            )}

            {view === 'curves' && (
              <CurvesAndDividendsView
                spot={spot}
                params={params}
                contracts={evaluatedContracts}
                onUpdateRatePoints={(pts: RatePoint[]) =>
                  setParams((p) => ({ ...p, ratePoints: pts }))
                }
                onUpdateDiscreteDividends={(divs: DiscreteDividend[]) =>
                  setParams((p) => ({ ...p, discreteDividends: divs }))
                }
              />
            )}

            {view === 'inspector' && (
              <ModelInspectorView spot={spot} contracts={evaluatedContracts} params={params} />
            )}
          </>
        )}
      </main>
    </div>
  );
}

export default App;
