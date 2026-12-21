import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Activity,
  ArrowLeft,
  ArrowUpRight,
  BarChart3,
  Check,
  Cpu,
  Flame,
  GitBranch,
  LineChart,
  Lock,
  RotateCcw,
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
  formatDurationUs,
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

const GREEKS_STATE_KEY = 'small2cats.greeks.state.v2';
const SHARED_TRADING_KEY = 'small2cats.trading.shared.v2';

function defaultExpiryForPreset(contracts: ChainContractInput[]): string {
  const m30 = contracts.find((c) => c.expiryLabel.includes('30D'));
  if (m30) return m30.expiryLabel;
  const nonZeroDte = contracts.find((c) => !c.expiryLabel.includes('0DTE'));
  return nonZeroDte?.expiryLabel ?? contracts[0]?.expiryLabel ?? '';
}

interface IncomingInteropLeg {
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
}

interface IncomingInteropPayload {
  symbol?: string;
  spot?: number;
  legs?: IncomingInteropLeg[];
}

interface PersistedGreeksState {
  updatedAt: number;
  presetId: string;
  activeSymbol: string;
  spot: number;
  selectedExpiry: string;
  params: EngineParams;
  markPolicy: MarkPricePolicy;
  streamRateHz: number;
  stickySpotMode: boolean;
  tier: SeatTier;
  legs: StrategyLeg[];
  legsCleared: boolean;
}

interface SharedTradingEnvelope {
  updatedAt: number;
  source: 'greeks' | 'payoff';
  interopPayload?: IncomingInteropPayload;
  seatTier?: SeatTier;
}

function readJsonStorage<T>(key: string): T | null {
  try {
    const raw = window.localStorage.getItem(key);
    return raw ? (JSON.parse(raw) as T) : null;
  } catch {
    return null;
  }
}

function writeJsonStorage(key: string, value: unknown): void {
  try {
    window.localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // Ignore storage quota errors cleanly
  }
}

function resolvePortfolioHref(): string {
  if (typeof window !== 'undefined' && window.location.pathname.includes('/apps/')) {
    return '/#live-lab';
  }
  return 'https://small2cats.github.io/#live-lab';
}

function resolvePayoffHref(): string {
  if (typeof window !== 'undefined' && window.location.pathname.includes('/apps/')) {
    return '/apps/payoff/';
  }
  return 'http://127.0.0.1:4174/';
}

function parseInitialParams(): {
  view: ViewId;
  widget: WidgetId | null;
  embed: boolean;
  tier: SeatTier;
  hasExplicitTier: boolean;
  presetId: string;
  hasExplicitPreset: boolean;
} {
  const qs = new URLSearchParams(window.location.search);
  const hash = window.location.hash.replace(/^#\/?/, '');
  const v = (qs.get('view') || hash || 'chain') as ViewId;
  const validViews: ViewId[] = ['chain', 'surface', 'scenario', 'curves', 'inspector'];
  const w = qs.get('widget') as WidgetId | null;
  const rawTier = qs.get('tier') as SeatTier | null;
  const validTiers: SeatTier[] = ['dma_basic', 'electronic_cob', 'floor_institutional'];
  const rawPreset = qs.get('preset');
  return {
    view: validViews.includes(v) ? v : 'chain',
    widget: w && validViews.includes(w) ? w : null,
    embed: qs.get('embed') === '1' || qs.get('mode') === 'embed' || Boolean(w),
    tier: rawTier && validTiers.includes(rawTier) ? rawTier : 'floor_institutional',
    hasExplicitTier: Boolean(rawTier && validTiers.includes(rawTier)),
    presetId: rawPreset && MARKET_PRESETS.some((p) => p.id === rawPreset) ? rawPreset : 'SPY',
    hasExplicitPreset: Boolean(rawPreset && MARKET_PRESETS.some((p) => p.id === rawPreset)),
  };
}

function buildParamsFromPreset(preset: (typeof MARKET_PRESETS)[number]): EngineParams {
  return {
    model: preset.defaultModel,
    treeSteps: 101,
    volSource: 0,
    impliedVolMode: 0,
    dayCount: preset.defaultDayCount,
    dividendYield: preset.dividendYield,
    historicalVolatility: preset.historicalVol,
    ratePoints: preset.ratePoints,
    discreteDividends: preset.discreteDividends,
  };
}

function convertInteropLegs(
  incomingLegs: IncomingInteropLeg[],
  symbol: string,
  fallbackVol: number,
  divYield: number,
): StrategyLeg[] {
  return incomingLegs.map((l) => ({
    contractId: l.contractId,
    symbol,
    right: l.right === 'Put' ? 1 : 0,
    strike: l.strike,
    expirationIso: l.expirationIso,
    timeToExpiryYears: l.timeToExpiryYears,
    quantity: l.quantity,
    multiplier: l.multiplier || 100,
    entryPrice: l.markPrice,
    baseVolatility: l.impliedVolatility ?? fallbackVol,
    dividendYield: divYield,
    greeks: {
      theoretical_price: l.markPrice,
      implied_volatility: l.impliedVolatility ?? fallbackVol,
      historical_volatility: fallbackVol,
      volatility_used: l.impliedVolatility ?? fallbackVol,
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
  }));
}

export function App() {
  const initial = useMemo(parseInitialParams, []);
  const savedOnBoot = useMemo(() => readJsonStorage<PersistedGreeksState>(GREEKS_STATE_KEY), []);
  const sharedOnBoot = useMemo(() => readJsonStorage<SharedTradingEnvelope>(SHARED_TRADING_KEY), []);

  const bootPresetId = useMemo(() => {
    if (initial.hasExplicitPreset) return initial.presetId;
    if (
      sharedOnBoot?.interopPayload?.symbol &&
      (sharedOnBoot.updatedAt ?? 0) > (savedOnBoot?.updatedAt ?? 0)
    ) {
      const match = MARKET_PRESETS.find((p) => p.symbol === sharedOnBoot.interopPayload?.symbol);
      if (match) return match.id;
    }
    if (savedOnBoot?.presetId && MARKET_PRESETS.some((p) => p.id === savedOnBoot.presetId)) {
      return savedOnBoot.presetId;
    }
    return initial.presetId;
  }, [initial, savedOnBoot, sharedOnBoot]);

  const bootPreset = useMemo(
    () => MARKET_PRESETS.find((p) => p.id === bootPresetId) ?? MARKET_PRESETS[0],
    [bootPresetId],
  );

  const [wasmReady, setWasmReady] = useState(false);
  const [view, setView] = useState<ViewId>(initial.view);
  const [activeWidget, setActiveWidget] = useState<WidgetId>(initial.widget ?? 'chain');
  const [presetId, setPresetId] = useState<string>(bootPreset.id);

  const useSharedBoot =
    !initial.hasExplicitPreset &&
    Boolean(sharedOnBoot?.interopPayload?.legs?.length) &&
    (sharedOnBoot?.updatedAt ?? 0) >= (savedOnBoot?.updatedAt ?? 0);

  const [activeSymbol, setActiveSymbol] = useState<string>(() => {
    if (useSharedBoot && sharedOnBoot?.interopPayload?.symbol) {
      return sharedOnBoot.interopPayload.symbol;
    }
    return savedOnBoot?.activeSymbol || bootPreset.symbol;
  });

  const [spot, setSpot] = useState<number>(() => {
    if (useSharedBoot && typeof sharedOnBoot?.interopPayload?.spot === 'number' && sharedOnBoot.interopPayload.spot > 0) {
      return sharedOnBoot.interopPayload.spot;
    }
    if (!initial.hasExplicitPreset && typeof savedOnBoot?.spot === 'number' && savedOnBoot.spot > 0) {
      return savedOnBoot.spot;
    }
    return bootPreset.spot;
  });

  const [rawContracts, setRawContracts] = useState<ChainContractInput[]>(bootPreset.contracts);
  const [selectedExpiry, setSelectedExpiry] = useState<string>(
    (!initial.hasExplicitPreset && savedOnBoot?.selectedExpiry) ||
      defaultExpiryForPreset(bootPreset.contracts),
  );

  const [params, setParams] = useState<EngineParams>(() =>
    !initial.hasExplicitPreset && savedOnBoot?.params
      ? savedOnBoot.params
      : buildParamsFromPreset(bootPreset),
  );

  const [markPolicy, setMarkPolicy] = useState<MarkPricePolicy>(
    typeof savedOnBoot?.markPolicy === 'number' ? savedOnBoot.markPolicy : 0,
  );
  const [streaming, setStreaming] = useState(false);
  const [streamRateHz, setStreamRateHz] = useState(savedOnBoot?.streamRateHz ?? 500);
  const [stickySpotMode, setStickySpotMode] = useState(savedOnBoot?.stickySpotMode ?? true);
  const [streamStats, setStreamStats] = useState({
    ticksPerSec: 0,
    lastBatchUs: 0,
    totalTicks: 0,
    seqNo: 0,
  });

  const [legsCleared, setLegsCleared] = useState<boolean>(
    useSharedBoot ? false : Boolean(savedOnBoot?.legsCleared),
  );

  const [legs, setLegs] = useState<StrategyLeg[]>(() => {
    if (useSharedBoot && sharedOnBoot?.interopPayload?.legs?.length) {
      const sym = sharedOnBoot.interopPayload.symbol || bootPreset.symbol;
      return convertInteropLegs(
        sharedOnBoot.interopPayload.legs,
        sym,
        bootPreset.historicalVol,
        bootPreset.dividendYield,
      );
    }
    if (!initial.hasExplicitPreset && Array.isArray(savedOnBoot?.legs)) {
      return savedOnBoot.legs;
    }
    return [];
  });

  const [policy, setPolicy] = useState<GreeksEntitlementPolicy>(() => {
    if (initial.hasExplicitTier) return greeksPolicyPreset(initial.tier);
    if (sharedOnBoot?.seatTier && (sharedOnBoot.updatedAt ?? 0) >= (savedOnBoot?.updatedAt ?? 0)) {
      return greeksPolicyPreset(sharedOnBoot.seatTier);
    }
    if (savedOnBoot?.tier) return greeksPolicyPreset(savedOnBoot.tier);
    return greeksPolicyPreset(initial.tier);
  });

  const [sentFlash, setSentFlash] = useState(false);
  const [tandemNotice, setTandemNotice] = useState<string | null>(null);
  const [mobileControlsOpen, setMobileControlsOpen] = useState(false);
  const chainBookRef = useRef<WasmChainBook | null>(null);
  const channelRef = useRef<BroadcastChannel | null>(null);
  const inboundMuteRef = useRef(false);
  const lastAppliedSharedTsRef = useRef<number>(sharedOnBoot?.updatedAt ?? 0);

  useEffect(() => {
    ensureWasm().then(() => setWasmReady(true));
  }, []);

  const applyIncomingPayoffStrategy = useCallback(
    (p: IncomingInteropPayload, updatedAt?: number) => {
      if (!p.legs) return;
      if (updatedAt && updatedAt <= lastAppliedSharedTsRef.current) return;
      if (updatedAt) lastAppliedSharedTsRef.current = updatedAt;

      inboundMuteRef.current = true;
      const incomingSym = p.symbol || activeSymbol;
      const matchingPreset = MARKET_PRESETS.find((mp) => mp.symbol === incomingSym);
      let nextVol = params.historicalVolatility;
      let nextDiv = params.dividendYield;

      if (matchingPreset && matchingPreset.id !== presetId) {
        setPresetId(matchingPreset.id);
        setRawContracts(matchingPreset.contracts);
        setSelectedExpiry(defaultExpiryForPreset(matchingPreset.contracts));
        const nextP = buildParamsFromPreset(matchingPreset);
        setParams(nextP);
        nextVol = nextP.historicalVolatility;
        nextDiv = nextP.dividendYield;
      }

      setActiveSymbol(incomingSym);
      if (typeof p.spot === 'number' && p.spot > 0) {
        setSpot(p.spot);
      }
      setLegsCleared(p.legs.length === 0);
      setLegs(convertInteropLegs(p.legs, incomingSym, nextVol, nextDiv));
      setTandemNotice(`Synced ${p.legs.length} leg(s) (${incomingSym}) from Options Payoff Studio`);
    },
    [activeSymbol, params.dividendYield, params.historicalVolatility, presetId],
  );

  // Bidirectional Tandem Sync over BroadcastChannel, postMessage, and localStorage
  useEffect(() => {
    const ch = typeof BroadcastChannel !== 'undefined' ? new BroadcastChannel('small2cats.trading.v1') : null;
    channelRef.current = ch;

    const handleMsg = (data: unknown) => {
      if (!data || typeof data !== 'object') return;
      const msg = data as {
        type?: string;
        widget?: WidgetId;
        updatedAt?: number;
        policy?: { tier?: SeatTier; greeksMask?: number; maxLegs?: number };
        payload?: IncomingInteropPayload;
      };
      if (msg.type === 'host:set-widget' && msg.widget) {
        const valid: WidgetId[] = ['chain', 'surface', 'scenario', 'curves', 'inspector'];
        if (valid.includes(msg.widget)) setActiveWidget(msg.widget);
        return;
      }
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
        applyIncomingPayoffStrategy(msg.payload, msg.updatedAt);
      }
    };

    const onStorage = (e: StorageEvent) => {
      if (e.key !== SHARED_TRADING_KEY || !e.newValue) return;
      try {
        const shared = JSON.parse(e.newValue) as SharedTradingEnvelope;
        if (shared.source === 'payoff' && shared.interopPayload?.legs) {
          applyIncomingPayoffStrategy(shared.interopPayload, shared.updatedAt);
        }
      } catch {
        // Ignore malformed external writes
      }
    };

    if (ch) ch.onmessage = (ev) => handleMsg(ev.data);
    const onWin = (ev: MessageEvent) => handleMsg(ev.data);
    window.addEventListener('message', onWin);
    window.addEventListener('storage', onStorage);
    return () => {
      ch?.close();
      window.removeEventListener('message', onWin);
      window.removeEventListener('storage', onStorage);
    };
  }, [applyIncomingPayoffStrategy]);

  const broadcastStrategyOutbound = useCallback(
    (targetSymbol: string, targetSpot: number, targetParams: EngineParams, targetLegs: StrategyLeg[], targetPolicy: GreeksEntitlementPolicy) => {
      if (!hasGreeksCap(targetPolicy, GREEKS_CAP.PAYOFF_INTEROP) || targetLegs.length === 0) return;
      const now = Date.now();
      lastAppliedSharedTsRef.current = now;
      const payload = buildPayoffStudioPayload(targetSymbol, targetSpot, targetParams, targetLegs);
      const envelope: SharedTradingEnvelope = {
        updatedAt: now,
        source: 'greeks',
        interopPayload: payload as unknown as IncomingInteropPayload,
        seatTier: targetPolicy.tier,
      };
      writeJsonStorage(SHARED_TRADING_KEY, envelope);
      channelRef.current?.postMessage({ type: 'greeks-to-payoff', payload, updatedAt: now });
    },
    [],
  );

  // Persist Greeks state & auto-sync user leg/spot changes across shared desk
  useEffect(() => {
    if (!wasmReady) return;
    const now = Date.now();
    const snapshot: PersistedGreeksState = {
      updatedAt: now,
      presetId,
      activeSymbol,
      spot,
      selectedExpiry,
      params,
      markPolicy,
      streamRateHz,
      stickySpotMode,
      tier: policy.tier,
      legs,
      legsCleared,
    };
    writeJsonStorage(GREEKS_STATE_KEY, snapshot);

    if (inboundMuteRef.current) {
      inboundMuteRef.current = false;
      return;
    }
    if (!streaming && legs.length > 0) {
      broadcastStrategyOutbound(activeSymbol, spot, params, legs, policy);
    }
  }, [
    wasmReady,
    presetId,
    activeSymbol,
    spot,
    selectedExpiry,
    params,
    markPolicy,
    streamRateHz,
    stickySpotMode,
    policy,
    legs,
    legsCleared,
    streaming,
    broadcastStrategyOutbound,
  ]);

  const updatePolicy = useCallback((next: GreeksEntitlementPolicy) => {
    setPolicy(next);
    if (!hasGreeksCap(next, GREEKS_CAP.AMERICAN_TREES)) {
      setParams((p) => ({ ...p, model: 0 }));
    }
    channelRef.current?.postMessage({ type: 'oms:set-entitlements', policy: next });
  }, []);

  const sendToPayoffStudio = useCallback(() => {
    if (!hasGreeksCap(policy, GREEKS_CAP.PAYOFF_INTEROP) || legs.length === 0) return;
    broadcastStrategyOutbound(activeSymbol, spot, params, legs, policy);
    setSentFlash(true);
    setTandemNotice(`Synced ${legs.length} leg(s) (${activeSymbol} @ $${spot.toFixed(2)}) -> Options Payoff Studio`);
    setTimeout(() => setSentFlash(false), 1500);
  }, [policy, legs, activeSymbol, spot, params, broadcastStrategyOutbound]);

  const selectPreset = useCallback((id: string) => {
    const next = MARKET_PRESETS.find((p) => p.id === id);
    if (!next) return;
    setStreaming(false);
    setPresetId(id);
    setActiveSymbol(next.symbol);
    setSpot(next.spot);
    setRawContracts(next.contracts);
    setSelectedExpiry(defaultExpiryForPreset(next.contracts));
    setParams(buildParamsFromPreset(next));
    setLegsCleared(false);
    setLegs([]);
  }, []);

  const resetAllDefaults = useCallback(() => {
    try {
      window.localStorage.removeItem(GREEKS_STATE_KEY);
      window.localStorage.removeItem(SHARED_TRADING_KEY);
    } catch {
      // ignore
    }
    selectPreset('SPY');
    updatePolicy(greeksPolicyPreset('floor_institutional'));
    setTandemNotice('Reset terminal configuration and strategy to default SPY preset');
  }, [selectPreset, updatePolicy]);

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

  // Seed default 4-leg spread ONLY when not cleared and no persisted/imported legs exist
  useEffect(() => {
    if (!wasmReady || evaluatedContracts.length === 0 || legs.length > 0 || legsCleared) return;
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
    // Seed a balanced 4-leg Iron Condor (short inner strikes, long outer wings)
    push(puts[Math.max(0, atmIdx - 3)], 1);
    push(puts[Math.max(0, atmIdx - 1)], -1);
    push(calls[Math.min(calls.length - 1, atmIdx + 1)], -1);
    push(calls[Math.min(calls.length - 1, atmIdx + 3)], 1);
    if (seeded.length > 0) setLegs(seeded);
  }, [wasmReady, evaluatedContracts, legs.length, legsCleared, selectedExpiry, spot, params.historicalVolatility, params.dividendYield]);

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
        `https://finnhub.io/api/v1/quote?symbol=${encodeURIComponent(activeSymbol)}&token=${encodeURIComponent(key)}`,
      );
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const data = await res.json();
      if (typeof data.c === 'number' && data.c > 0) liveSpot = data.c;
    } else {
      const res = await fetch(
        `https://api.polygon.io/v2/aggs/ticker/${encodeURIComponent(activeSymbol)}/prev?apiKey=${encodeURIComponent(key)}`,
      );
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const data = await res.json();
      const close = data?.results?.[0]?.c;
      if (typeof close === 'number' && close > 0) liveSpot = close;
    }
    if (!liveSpot) throw new Error('No spot price returned');
    setSpot(+liveSpot.toFixed(2));
  };

  const navTabs: { id: ViewId; label: string; tip: string; icon: React.ReactNode }[] = [
    {
      id: 'chain',
      label: 'Option Chain & Stream',
      tip: 'Live option chain matrix, streaming tick simulator, and multi-leg strategy tray',
      icon: <Table2 className="h-3.5 w-3.5" />,
    },
    {
      id: 'surface',
      label: 'Smile & SVI Surface',
      tip: 'Multi-expiry implied volatility smile and Gatheral SVI arbitrage-free calibration',
      icon: <LineChart className="h-3.5 w-3.5" />,
    },
    {
      id: 'scenario',
      label: 'Scenario & 0DTE Risk',
      tip: '2D Spot x Volatility x Intraday time-decay stress heatmap across all Greeks',
      icon: <Flame className="h-3.5 w-3.5" />,
    },
    {
      id: 'curves',
      label: 'Rates & Cash Divs',
      tip: 'Zero-coupon yield curve editor, discrete cash dividend schedule, and early-exercise signals',
      icon: <GitBranch className="h-3.5 w-3.5" />,
    },
    {
      id: 'inspector',
      label: 'Models & Benchmarks',
      tip: 'Tree step convergence plot, 4-model parity cross-check, and live browser WASM microbenchmark',
      icon: <BarChart3 className="h-3.5 w-3.5" />,
    },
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

  const renderActiveView = (targetView: ViewId) => {
    if (targetView === 'chain') {
      return (
        <OptionChainDesk
          symbol={activeSymbol}
          presetId={presetId}
          onSelectPreset={selectPreset}
          onChangeSpot={(nextSpot) => setSpot(Math.max(0.01, nextSpot))}
          embed={initial.embed}
          evalMs={evalMs}
          mobileControlsOpen={mobileControlsOpen}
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
          onAddLeg={(c, qty) => {
            setLegsCleared(false);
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
                entryPrice: qty > 0 ? c.ask || c.marketPrice : c.bid || c.marketPrice,
                baseVolatility: Number.isFinite(c.greeks.implied_volatility)
                  ? c.greeks.implied_volatility
                  : params.historicalVolatility,
                dividendYield: params.dividendYield,
                greeks: c.greeks,
              },
            ]);
          }}
          onFlipLeg={(idx) =>
            setLegs((prev) =>
              prev.map((leg, i) => (i === idx ? { ...leg, quantity: -leg.quantity } : leg)),
            )
          }
          onRemoveLeg={(idx) => {
            setLegs((prev) => {
              const next = prev.filter((_, i) => i !== idx);
              if (next.length === 0) setLegsCleared(true);
              return next;
            });
          }}
          onClearLegs={() => {
            setLegsCleared(true);
            setLegs([]);
          }}
          onImportContracts={(imported) => {
            setRawContracts(imported);
            if (imported[0]) {
              setActiveSymbol(imported[0].symbol);
              setSpot(imported[0].spot);
              setSelectedExpiry(imported[0].expiryLabel);
            }
          }}
          onFetchLiveQuote={handleFetchLiveQuote}
          higherOrderAllowed={higherOrderAllowed}
          interopAllowed={interopAllowed}
          sentFlash={sentFlash}
          onSendToPayoff={sendToPayoffStudio}
        />
      );
    }
    if (targetView === 'surface') {
      return sviAllowed ? (
        <VolatilitySurfaceView spot={spot} contracts={evaluatedContracts} params={params} />
      ) : (
        <GreeksLockedBanner cap="svi_surface" tier={policy.tier} />
      );
    }
    if (targetView === 'scenario') {
      return scenarioAllowed ? (
        <ScenarioRiskView spot={spot} legs={legs} params={params} />
      ) : (
        <GreeksLockedBanner cap="scenario_matrix" tier={policy.tier} />
      );
    }
    if (targetView === 'curves') {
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
    return (
      <main className="min-h-screen bg-[#070A12] p-2 text-[#E2E8F0]">
        <h1 className="sr-only">Options Greeks Engine</h1>
        {!wasmReady ? (
          <div className="flex h-48 items-center justify-center rounded-xl border border-[#1C263B] bg-[#0E1422] text-sm text-slate-400">
            Initializing WASM Widget...
          </div>
        ) : (
          renderActiveView(activeWidget)
        )}
      </main>
    );
  }

  return (
    <div className="min-h-screen bg-[#070A12] text-[#E2E8F0]">
      {/* Institutional Top Telemetry Header */}
      <header className="sticky top-0 z-30 border-b border-[#1C263B] bg-[#0A0F1C]/95 backdrop-blur">
        <div className="mx-auto flex max-w-[1600px] flex-wrap items-center justify-between gap-2 px-3 py-2 sm:gap-3 sm:px-4 sm:py-2.5">
          <div className="flex w-full flex-wrap items-center justify-between gap-2 md:w-auto md:justify-start md:gap-3">
            <div className="flex items-center gap-2 sm:gap-3">
              <a
                href={resolvePortfolioHref()}
                title="Return to Umer Farooq Baig main portfolio website"
                className="inline-flex items-center gap-1 rounded-lg border border-slate-700/80 bg-[#0E1422] px-2 py-1.5 text-xs font-semibold text-slate-200 transition hover:border-emerald-400/60 hover:text-emerald-300 sm:gap-1.5 sm:px-2.5"
              >
                <ArrowLeft className="h-3.5 w-3.5" />
                <span className="hidden sm:inline">Portfolio</span>
              </a>

              <div className="flex items-center gap-2">
                <div className="hidden h-8 w-8 items-center justify-center rounded-lg bg-cyan-500/15 ring-1 ring-cyan-500/40 sm:flex">
                  <Cpu className="h-4 w-4 text-cyan-400" />
                </div>
                <div>
                  <div className="flex items-center gap-1.5 sm:gap-2">
                    <h1 className="text-sm font-bold tracking-tight text-slate-100">
                      Options Greeks Engine
                    </h1>
                    <span className="rounded bg-emerald-500/15 px-1.5 py-0.5 text-[10px] font-semibold text-emerald-300 ring-1 ring-emerald-500/30">
                      v1.0.4 · RUST · WASM
                    </span>
                  </div>
                  <p className="hidden text-[11px] text-slate-400 sm:block">
                    Institutional Pricing, 1st–3rd Order Greeks &amp; Unthrottled Tick Analytics
                  </p>
                </div>
              </div>
            </div>

            <div className="flex items-center gap-2 md:hidden">
              <span className="mono rounded border border-emerald-500/30 bg-emerald-500/10 px-2 py-1 text-[11px] font-semibold text-emerald-300">
                {activeSymbol} ${spot.toFixed(2)}
              </span>
              <button
                type="button"
                aria-expanded={mobileControlsOpen}
                aria-controls="greeks-controls-drawer"
                onClick={() => setMobileControlsOpen((v) => !v)}
                className="inline-flex items-center gap-1 rounded-lg border border-cyan-500/40 bg-cyan-500/15 px-2.5 py-1.5 text-xs font-medium text-cyan-200"
              >
                {mobileControlsOpen ? 'Hide Controls' : 'Controls & Feed'}
              </button>
            </div>
          </div>

          {/* Global Pricing Controls with Inline Micro-Labels & Tooltips */}
          <div
            id="greeks-controls-drawer"
            className={`${mobileControlsOpen ? 'flex' : 'hidden'} md:flex flex-wrap items-center gap-2 text-xs`}
          >
            <label
              title="Select underlying market option-chain snapshot and volatility skew profile"
              className="flex items-center gap-1.5 rounded border border-[#24324D] bg-[#0E1422] px-2 py-1"
            >
              <span className="text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
                Symbol
              </span>
              <select
                aria-label="Underlying Symbol Preset"
                value={presetId}
                onChange={(e) => selectPreset(e.target.value)}
                className="bg-transparent font-semibold text-cyan-300 outline-none"
              >
                {MARKET_PRESETS.map((p) => (
                  <option key={p.id} value={p.id} className="bg-[#0E1422]">
                    {p.symbol} — {p.badge}
                  </option>
                ))}
              </select>
            </label>

            <label
              title="Current underlying spot price ($) used for live IV inversion and Greek valuation"
              className="flex items-center gap-1.5 rounded border border-[#24324D] bg-[#0E1422] px-2 py-1"
            >
              <span className="text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
                Spot $
              </span>
              <input
                aria-label="Underlying Spot Price"
                type="number"
                step="0.25"
                value={spot}
                onChange={(e) => setSpot(Math.max(0.01, Number(e.target.value)))}
                className="mono w-16 bg-transparent font-bold text-emerald-400 outline-none"
              />
            </label>

            <label
              title="Quantitative option pricing model (European BSM vs American Leisen-Reimer, CRR Binomial, or Bjerksund-Stensland 2002)"
              className="flex items-center gap-1.5 rounded border border-[#24324D] bg-[#0E1422] px-2 py-1"
            >
              <span className="text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
                Model
              </span>
              <select
                aria-label="Quantitative Pricing Model"
                value={treesAllowed ? params.model : 0}
                onChange={(e) =>
                  setParams((p) => ({ ...p, model: Number(e.target.value) as PricingModel }))
                }
                className="bg-transparent text-slate-200 outline-none"
              >
                <option value={0} className="bg-[#0E1422]">BSM (European)</option>
                <option value={2} disabled={!treesAllowed} className="bg-[#0E1422]">
                  Leisen-Reimer (Amer){!treesAllowed ? ' [LOCK]' : ''}
                </option>
                <option value={1} disabled={!treesAllowed} className="bg-[#0E1422]">
                  CRR Binomial (Amer){!treesAllowed ? ' [LOCK]' : ''}
                </option>
                <option value={3} disabled={!treesAllowed} className="bg-[#0E1422]">
                  Bjerksund-Stensland 2002{!treesAllowed ? ' [LOCK]' : ''}
                </option>
              </select>
            </label>

            {(params.model === 1 || params.model === 2) && treesAllowed && (
              <label
                title="Lattice depth (number of binomial tree time steps, 11..501)"
                className="flex items-center gap-1 rounded border border-[#24324D] bg-[#0E1422] px-2 py-1"
              >
                <span className="text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
                  Steps
                </span>
                <input
                  aria-label="Binomial Tree Steps"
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
              </label>
            )}

            <label
              title="Day-count annualization convention for time-to-expiry and Theta/Charm decay"
              className="flex items-center gap-1.5 rounded border border-[#24324D] bg-[#0E1422] px-2 py-1"
            >
              <span className="text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
                Day Count
              </span>
              <select
                aria-label="Day Count Convention"
                value={params.dayCount}
                onChange={(e) =>
                  setParams((p) => ({
                    ...p,
                    dayCount: Number(e.target.value) as DayCountConvention,
                  }))
                }
                className="bg-transparent text-slate-200 outline-none"
              >
                <option value={0} className="bg-[#0E1422]">ACT/365</option>
                <option value={1} className="bg-[#0E1422]">ACT/252</option>
                <option value={2} className="bg-[#0E1422]">0DTE Market-Min</option>
              </select>
            </label>

            <label
              title="Implied volatility root-finder mode (Jaeckel-Newton precise solver vs legacy OMS discretized lookup parity)"
              className="flex items-center gap-1.5 rounded border border-[#24324D] bg-[#0E1422] px-2 py-1"
            >
              <span className="text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
                IV Solver
              </span>
              <select
                aria-label="Implied Volatility Solver Mode"
                value={params.impliedVolMode}
                onChange={(e) =>
                  setParams((p) => ({
                    ...p,
                    impliedVolMode: Number(e.target.value) as ImpliedVolMode,
                  }))
                }
                className="bg-transparent text-slate-200 outline-none"
              >
                <option value={0} className="bg-[#0E1422]">Precise</option>
                <option value={1} className="bg-[#0E1422]">Legacy Grid Display</option>
                <option value={2} className="bg-[#0E1422]">Legacy Grid Strict</option>
              </select>
            </label>

            <label
              title="Simulated institutional OMS seat RBAC entitlement tier governing unlocked models, higher-order Greeks, and interop"
              className="flex items-center gap-1 rounded border border-amber-500/35 bg-amber-500/10 px-2 py-1"
            >
              <Shield className="h-3.5 w-3.5 text-amber-400" />
              <span className="text-[10px] font-semibold tracking-wider text-amber-300/80 uppercase">
                Seat
              </span>
              <select
                aria-label="OMS Seat Entitlement Tier"
                value={policy.tier}
                onChange={(e) => updatePolicy(greeksPolicyPreset(e.target.value as SeatTier))}
                className="bg-transparent text-xs font-medium text-amber-200 outline-none"
              >
                <option value="floor_institutional" className="bg-[#0E1422]">Floor / Vol Desk</option>
                <option value="electronic_cob" className="bg-[#0E1422]">Electronic COB</option>
                <option value="dma_basic" className="bg-[#0E1422]">DMA Basic</option>
              </select>
            </label>

            <button
              disabled={!interopAllowed || legs.length === 0}
              onClick={sendToPayoffStudio}
              className="flex items-center gap-1 rounded border border-cyan-500/40 bg-cyan-500/15 px-2.5 py-1.5 font-medium text-cyan-300 hover:bg-cyan-500/25 disabled:opacity-40"
              title="Broadcast and persist active strategy legs live to Options Payoff Studio"
            >
              {sentFlash ? <Check className="h-3.5 w-3.5" /> : <Send className="h-3.5 w-3.5" />}
              {sentFlash ? 'Synced!' : 'Send \u2192 Payoff'}
            </button>

            <a
              href={resolvePayoffHref()}
              title="Open full Options Payoff Studio terminal (retains your synced strategy)"
              className="inline-flex items-center gap-1 rounded border border-[#24324D] bg-[#0E1422] px-2.5 py-1.5 font-medium text-slate-200 transition hover:border-cyan-500/40 hover:text-cyan-300"
            >
              Payoff Studio <ArrowUpRight className="h-3.5 w-3.5" />
            </a>

            <button
              type="button"
              onClick={resetAllDefaults}
              title="Reset saved configuration and strategy back to clean SPY defaults"
              className="inline-flex items-center gap-1 rounded border border-[#24324D] bg-[#0E1422] px-2 py-1.5 text-slate-400 transition hover:border-slate-500 hover:text-slate-200"
            >
              <RotateCcw className="h-3.5 w-3.5" />
              Reset
            </button>

            <div
              title="Total WebAssembly evaluation wall-time for the active option chain"
              className="mono flex items-center gap-1.5 rounded border border-emerald-500/30 bg-emerald-500/10 px-2.5 py-1 text-[11px] text-emerald-300"
            >
              <Activity className="h-3.5 w-3.5" />
              <span>
                {wasmReady
                  ? `${evaluatedContracts.length} opt in ${formatDurationUs(evalMs * 1000)}`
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
                title={t.tip}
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
