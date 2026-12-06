import initWasm, {
  WasmChainBook,
  compute_convergence_json,
  compute_scenario_grid_json,
  evaluate_chain_json,
  fit_svi_slice_json,
  run_wasm_microbenchmark,
} from './wasm/greeks_wasm.js';
import type {
  ChainContractInput,
  ConvergenceSample,
  EngineParams,
  GreeksOutput,
  MarkPricePolicy,
  ScenarioCell,
  StrategyLeg,
  SviFitReport,
  WasmBenchmarkSummary,
} from './types';

let wasmReadyPromise: Promise<void> | null = null;

export async function ensureWasm(): Promise<void> {
  if (!wasmReadyPromise) {
    wasmReadyPromise = initWasm().then(() => undefined);
  }
  return wasmReadyPromise;
}

export function evaluateChainWasm(
  contracts: ChainContractInput[],
  params: EngineParams,
): { outputs: GreeksOutput[]; elapsedMs: number } {
  const t0 = performance.now();
  const payloadQuotes = contracts.map((c) => ({
    symbol: c.symbol,
    spot: c.spot,
    strike: c.strike,
    timeToExpiryYears: c.timeToExpiryYears,
    right: c.right,
    marketPrice: c.marketPrice,
    bid: c.bid,
    ask: c.ask,
  }));
  const raw = evaluate_chain_json(JSON.stringify(payloadQuotes), JSON.stringify(params));
  const outputs: GreeksOutput[] = JSON.parse(raw);
  return { outputs, elapsedMs: performance.now() - t0 };
}

export function fitSviWasm(
  strikes: number[],
  ivs: number[],
  forward: number,
  timeToExpiryYears: number,
): SviFitReport | null {
  const raw = fit_svi_slice_json(
    JSON.stringify(strikes),
    JSON.stringify(ivs),
    forward,
    timeToExpiryYears,
  );
  return JSON.parse(raw);
}

export function computeScenarioGridWasm(
  legs: StrategyLeg[],
  spotShocksPct: number[],
  volShocksPts: number[],
  timeElapsedYears: number,
  params: EngineParams,
  currentSpot: number,
): ScenarioCell[] {
  const req = {
    legs: legs.map((l) => ({
      spot: currentSpot,
      strike: l.strike,
      time_to_expiry_years: l.timeToExpiryYears,
      right: l.right === 0 ? 'Call' : 'Put',
      quantity: l.quantity,
      multiplier: l.multiplier,
      entry_price: l.entryPrice,
      base_volatility: l.baseVolatility,
      dividend_yield: params.dividendYield,
    })),
    spotShocksPct,
    volShocksPts,
    timeElapsedYears,
    params,
  };
  return JSON.parse(compute_scenario_grid_json(JSON.stringify(req)));
}

export function computeConvergenceWasm(
  spot: number,
  strike: number,
  timeToExpiryYears: number,
  riskFreeRate: number,
  dividendYield: number,
  volatility: number,
  right: 0 | 1,
  american: boolean,
  discreteDividends: EngineParams['discreteDividends'],
  stepCounts: number[],
): ConvergenceSample[] {
  const req = {
    spot,
    strike,
    timeToExpiryYears,
    riskFreeRate,
    dividendYield,
    volatility,
    right,
    american,
    discreteDividends,
    stepCounts,
  };
  return JSON.parse(compute_convergence_json(JSON.stringify(req)));
}

export function runWasmMicrobenchmarkNow(): WasmBenchmarkSummary {
  return JSON.parse(run_wasm_microbenchmark());
}

export function createWasmChainBook(
  model: number,
  treeSteps: number,
  dayCount: number,
  markPolicy: MarkPricePolicy,
): WasmChainBook {
  return new WasmChainBook(model, treeSteps, dayCount, markPolicy);
}

export function buildPayoffStudioPayload(
  symbol: string,
  spot: number,
  params: EngineParams,
  legs: StrategyLeg[],
) {
  return {
    schemaVersion: '1.0',
    sourceEngine: 'options-greeks-engine',
    symbol,
    spot,
    valuationTimestampUtc: new Date().toISOString(),
    rateCurve: params.ratePoints,
    discreteDividends: params.discreteDividends,
    legs: legs.map((leg) => ({
      contractId: leg.contractId,
      right: leg.right === 0 ? 'Call' : 'Put',
      strike: leg.strike,
      expirationIso: leg.expirationIso,
      timeToExpiryYears: leg.timeToExpiryYears,
      quantity: leg.quantity,
      multiplier: leg.multiplier,
      markPrice: leg.entryPrice,
      theoreticalPrice: leg.greeks.theoretical_price,
      impliedVolatility: Number.isFinite(leg.greeks.implied_volatility)
        ? leg.greeks.implied_volatility
        : null,
      greeks: {
        delta: leg.greeks.delta,
        gamma: leg.greeks.gamma,
        vega: leg.greeks.vega,
        theta: leg.greeks.theta,
        rho: leg.greeks.rho,
        vanna: leg.greeks.vanna,
        volga: leg.greeks.volga,
        charm: leg.greeks.charm,
        speed: leg.greeks.speed,
        zomma: leg.greeks.zomma,
        color: leg.greeks.color,
      },
    })),
  };
}

export function parseCsvChain(text: string, fallbackSymbol: string): ChainContractInput[] {
  const lines = text
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean);
  if (lines.length < 2) return [];
  const headers = lines[0].split(',').map((h) => h.trim().toLowerCase());
  const idx = (name: string) => headers.indexOf(name);
  const res: ChainContractInput[] = [];

  for (let i = 1; i < lines.length; i++) {
    const cols = lines[i].split(',').map((c) => c.trim());
    const num = (colName: string, def = 0) => {
      const k = idx(colName);
      if (k < 0 || k >= cols.length) return def;
      const v = Number(cols[k]);
      return Number.isFinite(v) ? v : def;
    };
    const str = (colName: string, def = '') => {
      const k = idx(colName);
      return k >= 0 && k < cols.length && cols[k] ? cols[k] : def;
    };
    const spot = num('spot', 100);
    const strike = num('strike', 100);
    const t = num('time_to_expiry_years', num('days', 30) / 365);
    const rightStr = str('right', 'call').toLowerCase();
    const right: 0 | 1 = rightStr.startsWith('p') ? 1 : 0;
    const bid = num('bid', num('market_price', 1));
    const ask = num('ask', num('market_price', 1));
    const marketPrice = num('market_price', 0.5 * (bid + ask));
    const symbol = str('symbol', fallbackSymbol);
    res.push({
      id: `${symbol}_CSV_${i}_${strike}_${right === 0 ? 'C' : 'P'}`,
      symbol,
      expiryLabel: str('expiry', `${Math.round(t * 365)}D`),
      expirationIso: str('expiration_iso', '2027-01-15'),
      spot,
      strike,
      timeToExpiryYears: t,
      right,
      marketPrice,
      bid,
      ask,
      bidSize: num('bid_size', 50),
      askSize: num('ask_size', 50),
      last: num('last', marketPrice),
      volume: num('volume', 100),
      openInterest: num('open_interest', 500),
    });
  }
  return res;
}
