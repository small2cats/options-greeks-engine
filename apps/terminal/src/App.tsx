import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Activity,
  BarChart3,
  Check,
  Cpu,
  Flame,
  GitBranch,
  LineChart,
  Lock,
  Send,
  Shield,
  Table2,
} from 'lucide-react';
import { MARKET_PRESETS } from './data/presets';
import type {
  ChainContractInput,
  DayCountConvention,
  DiscreteDividend,
  EngineParams,
  EvaluatedContract,
  GreeksEntitlementPolicy,
  ImpliedVolMode,
  MarkPricePolicy,
  PricingModel,
  RatePoint,
  SeatTier,
  StrategyLeg,
  ViewId,
  WidgetId,
} from './types';
import {
  GREEKS_CAP,
  buildPayoffStudioPayload,
  createWasmChainBook,
  ensureWasm,
  evaluateChainWasm,
  greeksPolicyPreset,
  hasGreeksCap,
} from './wasmEngine';
import type { WasmChainBook } from './wasm/greeks_wasm';
import {
  CurvesAndDividendsView,
  ModelInspectorView,
  OptionChainDesk,
  ScenarioRiskView,
  VolatilitySurfaceView,
} from './components/Views';

function parseInitialParams(): {
  view: ViewId;
  widget: WidgetId | null;
  embed: boolean;
  tier: SeatTier;
  presetId: string;
} {
  const qs = new URLSearchParams(window.location.search);
  const hash = window.location.hash.replace(/^#\/?/, '');
  const v = (qs.get('view') || hash || 'chain') as ViewId;
  const validViews: ViewId[] = ['chain', 'surface', 'scenario', 'curves', 'inspector'];
  const w = qs.get('widget') as WidgetId | null;
  const t = (qs.get('tier') || 'floor_institutional') as SeatTier;
  const validTiers: SeatTier[] = ['dma_basic', 'electronic_cob', 'floor_institutional'];
  const preset = qs.get('preset') || 'SPY';
  return {
    view: validViews.includes(v) ? v : 'chain',
    widget: w && validViews.includes(w) ? w : null,
    embed: qs.get('embed') === '1' || qs.get('mode') === 'embed' || Boolean(w),
    tier: validTiers.includes(t) ? t : 'floor_institutional',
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
  const [policy, setPolicy] = useState<GreeksEntitlementPolicy>(() => greeksPolicyPreset(initial.tier));
  const [sentFlash, setSentFlash] = useState(false);
  const [tandemNotice, setTandemNotice] = useState<string | null>(null);
  const chainBookRef = useRef<WasmChainBook | null>(null);
  const channelRef = useRef<BroadcastChannel | null>(null);

  useEffect(() => {
    ensureWasm().then(() => setWasmReady(true));
  }, []);

  // Bidirectional Tandem Sync + Shared OMS Entitlements over BroadcastChannel & window.postMessage
  useEffect(() => {
    const ch = typeof BroadcastChannel !== 'undefined' ? new BroadcastChannel('small2cats.trading.v1') : null;
    channelRef.current = ch;

    const handleMsg = (data: unknown) => {
      if (!data || typeof data !== 'object') return;
      const msg = data as {
        type?: string;
        policy?: { tier?: SeatTier; greeksMask?: number; maxLegs?: number };
        payload?: {
          symbol?: string;
          spot?: number;
          legs?: {
            contractId: string;
            right: 'Call' | 'Put';
            strike: number;
            expirationIso: string;
            timeToExpiryYears: number;
            quantity: number;
            multiplier: number;
            markPrice: number;
            impliedVolatility?: number | null;
            greeks?: Record<string, number>;
          }[];
        };
      };
      if (msg.type === 'oms:set-entitlements' && msg.policy?.tier) {
        const nextPol =
          typeof msg.policy.greeksMask === 'number'
            ? { tier: msg.policy.tier, greeksMask: msg.policy.greeksMask, maxLegs: msg.policy.maxLegs }
            : greeksPolicyPreset(msg.policy.tier);
        setPolicy(nextPol);
        if (!hasGreeksCap(nextPol, GREEKS_CAP.AMERICAN_TREES)) {
          setParams((p) => ({ ...p, model: 0 }));
        }
      } else if (msg.type === 'payoff-to-greeks' && msg.payload?.legs) {
        const p = msg.payload;
        const incomingLegs = msg.payload.legs;
        if (typeof p.spot === 'number' && p.spot > 0) setSpot(p.spot);
        setLegs(
          incomingLegs.map((l) => ({
            contractId: l.contractId,
            symbol: p.symbol ?? preset.symbol,
            right: l.right === 'Put' ? 1 : 0,
            strike: l.strike,
            expirationIso: l.expirationIso,
            timeToExpiryYears: l.timeToExpiryYears,
            quantity: l.quantity,
            multiplier: l.multiplier,
            entryPrice: l.markPrice,
            baseVolatility: l.impliedVolatility ?? params.historicalVolatility,
            dividendYield: params.dividendYield,
            greeks: {
              theoretical_price: l.markPrice,
              implied_volatility: l.impliedVolatility ?? params.historicalVolatility,
              historical_volatility: params.historicalVolatility,
              volatility_used: l.impliedVolatility ?? params.historicalVolatility,
              delta: l.greeks?.delta ?? 0,
              gamma: l.greeks?.gamma ?? 0,
              vega: l.greeks?.vega ?? 0,
              theta: l.greeks?.theta ?? 0,
              rho: l.greeks?.rho ?? 0,
              vanna: l.greeks?.vanna ?? 0,
              volga: l.greeks?.volga ?? 0,
              charm: l.greeks?.charm ?? 0,
              speed: l.greeks?.speed ?? 0,
              zomma: l.greeks?.zomma ?? 0,
              color: l.greeks?.color ?? 0,
              early_exercise_optimal: false,
              status: 'Ok',
            },
          })),
        );
        setTandemNotice(`Imported ${incomingLegs.length} leg(s) from Options Payoff Studio`);
      }
    };

    if (ch) ch.onmessage = (ev) => handleMsg(ev.data);
    const onWin = (ev: MessageEvent) => handleMsg(ev.data);
    window.addEventListener('message', onWin);
    return () => {
      ch?.close();
      window.removeEventListener('message', onWin);
    };
  }, [preset.symbol, params.historicalVolatility, params.dividendYield]);

  const updatePolicy = useCallback((next: GreeksEntitlementPolicy) => {
    setPolicy(next);
    if (!hasGreeksCap(next, GREEKS_CAP.AMERICAN_TREES)) {
      setParams((p) => ({ ...p, model: 0 }));
    }
    channelRef.current?.postMessage({ type: 'oms:set-entitlements', policy: next });
  }, []);

  const sendToPayoffStudio = useCallback(() => {
    if (!hasGreeksCap(policy, GREEKS_CAP.PAYOFF_INTEROP) || legs.length === 0) return;
    const payload = buildPayoffStudioPayload(preset.symbol, spot, params, legs);
    channelRef.current?.postMessage({ type: 'greeks-to-payoff', payload });
    setSentFlash(true);
    setTandemNotice(`Broadcasted ${legs.length} leg(s) (${preset.symbol}) to Options Payoff Studio`);
    setTimeout(() => setSentFlash(false), 1500);
  }, [policy, legs, preset.symbol, spot, params]);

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

  // Re-evaluate full chain via Rust->WASM whenever inputs or seat policy change
  const { evaluatedContracts, evalMs } = useMemo(() => {
    if (!wasmReady) return { evaluatedContracts: [] as EvaluatedContract[], evalMs: 0 };
    const effectiveModel = hasGreeksCap(policy, GREEKS_CAP.AMERICAN_TREES) ? params.model : 0;
    const effectiveDivs = hasGreeksCap(policy, GREEKS_CAP.CURVES_DIVIDENDS) ? params.discreteDividends : [];
    const safeParams = { ...params, model: effectiveModel as PricingModel, discreteDividends: effectiveDivs };
    const updatedSpotContracts = rawContracts.map((c) => ({ ...c, spot }));
    const { outputs, elapsedMs } = evaluateChainWasm(updatedSpotContracts, safeParams, policy);
    const merged: EvaluatedContract[] = updatedSpotContracts.map((c, idx) => ({
      ...c,
      greeks: outputs[idx],
    }));
    return { evaluatedContracts: merged, evalMs: elapsedMs };
  }, [wasmReady, rawContracts, spot, params, policy]);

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

  const treesAllowed = hasGreeksCap(policy, GREEKS_CAP.AMERICAN_TREES);
  const higherOrderAllowed = hasGreeksCap(policy, GREEKS_CAP.HIGHER_ORDER_GREEKS);
  const sviAllowed = hasGreeksCap(policy, GREEKS_CAP.SVI_SURFACE);
  const scenarioAllowed = hasGreeksCap(policy, GREEKS_CAP.SCENARIO_MATRIX);
  const curvesAllowed = hasGreeksCap(policy, GREEKS_CAP.CURVES_DIVIDENDS);
  const interopAllowed = hasGreeksCap(policy, GREEKS_CAP.PAYOFF_INTEROP);

  const renderActiveView = (activeView: ViewId) => {
    if (activeView === 'chain') {
      return (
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
          higherOrderAllowed={higherOrderAllowed}
          interopAllowed={interopAllowed}
          onSendToPayoff={sendToPayoffStudio}
        />
      );
    }
    if (activeView === 'surface') {
      return sviAllowed ? (
        <VolatilitySurfaceView spot={spot} contracts={evaluatedContracts} params={params} />
      ) : (
        <GreeksLockedBanner cap="svi_surface" tier={policy.tier} />
      );
    }
    if (activeView === 'scenario') {
      return scenarioAllowed ? (
        <ScenarioRiskView spot={spot} legs={legs} params={params} />
      ) : (
        <GreeksLockedBanner cap="scenario_matrix" tier={policy.tier} />
      );
    }
    if (activeView === 'curves') {
      return curvesAllowed ? (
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
      ) : (
        <GreeksLockedBanner cap="curves_dividends" tier={policy.tier} />
      );
    }
    return <ModelInspectorView spot={spot} contracts={evaluatedContracts} params={params} />;
  };

  if (initial.embed) {
    const widget = initial.widget ?? 'chain';
    return (
      <div className="min-h-screen bg-[#070A12] p-2 text-[#E2E8F0]">
        {!wasmReady ? (
          <div className="flex h-48 items-center justify-center rounded-xl border border-[#1C263B] bg-[#0E1422] text-sm text-slate-400">
            Initializing WASM Widget...
          </div>
        ) : (
          renderActiveView(widget)
        )}
      </div>
    );
  }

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
                  v1.0.2 · RUST · WASM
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
              value={treesAllowed ? params.model : 0}
              onChange={(e) =>
                setParams((p) => ({ ...p, model: Number(e.target.value) as PricingModel }))
              }
              className="rounded border border-[#24324D] bg-[#0E1422] px-2 py-1.5 text-slate-200"
            >
              <option value={0}>Black-Scholes-Merton (Euro)</option>
              <option value={2} disabled={!treesAllowed}>Leisen-Reimer (Amer){!treesAllowed ? ' [LOCK]' : ''}</option>
              <option value={1} disabled={!treesAllowed}>CRR Binomial (Amer){!treesAllowed ? ' [LOCK]' : ''}</option>
              <option value={3} disabled={!treesAllowed}>Bjerksund-Stensland 2002{!treesAllowed ? ' [LOCK]' : ''}</option>
            </select>

            {(params.model === 1 || params.model === 2) && treesAllowed && (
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

            <div className="flex items-center gap-1 rounded border border-amber-500/35 bg-amber-500/10 px-2 py-1">
              <Shield className="h-3.5 w-3.5 text-amber-400" />
              <select
                aria-label="OMS Seat Entitlement Tier"
                value={policy.tier}
                onChange={(e) => updatePolicy(greeksPolicyPreset(e.target.value as SeatTier))}
                className="bg-transparent text-xs font-medium text-amber-200 outline-none"
              >
                <option value="floor_institutional" className="bg-[#0E1422]">Floor / Vol Desk</option>
                <option value="electronic_cob" className="bg-[#0E1422]">Electronic COB</option>
                <option value="dma_basic" className="bg-[#0E1422]">DMA Basic (BSM · 1st-Order)</option>
              </select>
            </div>

            <button
              disabled={!interopAllowed || legs.length === 0}
              onClick={sendToPayoffStudio}
              className="flex items-center gap-1 rounded border border-cyan-500/40 bg-cyan-500/15 px-2.5 py-1.5 font-medium text-cyan-300 hover:bg-cyan-500/25 disabled:opacity-40"
              title="Send portfolio legs live to Options Payoff Studio"
            >
              {sentFlash ? <Check className="h-3.5 w-3.5" /> : <Send className="h-3.5 w-3.5" />}
              Send &rarr; Payoff
            </button>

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
        {tandemNotice && (
          <div className="mb-3 flex items-center justify-between rounded-lg border border-cyan-500/35 bg-cyan-500/10 px-3 py-1.5 text-xs text-cyan-200">
            <span className="mono">{tandemNotice}</span>
            <button onClick={() => setTandemNotice(null)} className="text-[11px] underline">
              Dismiss
            </button>
          </div>
        )}
        {!wasmReady ? (
          <div className="flex h-64 items-center justify-center rounded-xl border border-[#1C263B] bg-[#0E1422] text-sm text-slate-400">
            Initializing WebAssembly Quantitative Engine...
          </div>
        ) : (
          renderActiveView(view)
        )}
      </main>
    </div>
  );
}

const GreeksLockedBanner: React.FC<{ cap: string; tier: SeatTier }> = ({ cap, tier }) => (
  <div className="flex flex-col items-center justify-center rounded-xl border border-amber-500/30 bg-[#0E1422] p-10 text-center">
    <Lock className="mb-3 h-7 w-7 text-amber-400" />
    <div className="text-sm font-semibold text-slate-200">
      Module Locked by OMS Seat Entitlement ({tier})
    </div>
    <p className="mt-1 max-w-md text-xs text-slate-400">
      Switch seat entitlement to Electronic COB or Floor / Vol Desk to access this analytics module.
    </p>
    <span className="mono mt-3 rounded border border-amber-500/40 bg-amber-500/10 px-2.5 py-1 text-[11px] text-amber-300">
      Required capability: {cap}
    </span>
  </div>
);

export default App;
