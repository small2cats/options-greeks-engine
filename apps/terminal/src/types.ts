export type OptionRight = 0 | 1; // 0 = Call, 1 = Put

export type PricingModel = 0 | 1 | 2 | 3; // 0=BSM, 1=CRR, 2=LeisenReimer, 3=BS2002
export type DayCountConvention = 0 | 1 | 2; // 0=Act365, 1=Act252, 2=IntradayMarketMinutes
export type VolatilitySource = 0 | 1 | 2; // 0=Implied, 1=Historical, 2=InputOverride
export type ImpliedVolMode = 0 | 1 | 2; // 0=Precise, 1=LegacyGridDisplayOnly, 2=LegacyGridStrict
export type MarkPricePolicy = 0 | 1 | 2 | 3; // 0=Mid, 1=Microprice, 2=WeightedMid, 3=Last

export type ViewId = 'chain' | 'surface' | 'scenario' | 'curves' | 'inspector';
export type WidgetId = 'chain' | 'surface' | 'scenario' | 'curves' | 'inspector';
export type SeatTier = 'dma_basic' | 'electronic_cob' | 'floor_institutional' | 'custom';

export interface GreeksEntitlementPolicy {
  tier: SeatTier;
  greeksMask: number;
  maxLegs?: number;
}

export interface RatePoint {
  tenor_years: number;
  rate: number;
}

export interface DiscreteDividend {
  time_years: number;
  amount: number;
}

export interface EngineParams {
  model: PricingModel;
  treeSteps: number;
  volSource: VolatilitySource;
  impliedVolMode: ImpliedVolMode;
  dayCount: DayCountConvention;
  dividendYield: number;
  historicalVolatility: number;
  overrideVolatility?: number;
  ratePoints: RatePoint[];
  discreteDividends: DiscreteDividend[];
}

export interface ChainContractInput {
  id: string;
  symbol: string;
  expiryLabel: string;
  expirationIso: string;
  spot: number;
  strike: number;
  timeToExpiryYears: number;
  right: OptionRight;
  marketPrice: number;
  bid: number;
  ask: number;
  bidSize: number;
  askSize: number;
  last: number;
  volume: number;
  openInterest: number;
}

export interface GreeksOutput {
  theoretical_price: number;
  implied_volatility: number;
  historical_volatility: number;
  volatility_used: number;
  delta: number;
  gamma: number;
  theta: number;
  vega: number;
  rho: number;
  vanna: number;
  volga: number;
  charm: number;
  speed: number;
  zomma: number;
  color: number;
  early_exercise_optimal: boolean;
  status: string;
}

export interface EvaluatedContract extends ChainContractInput {
  greeks: GreeksOutput;
}

export interface SviParams {
  a: number;
  b: number;
  rho: number;
  m: number;
  sigma: number;
  rmse_vol: number;
  butterfly_arbitrage_free: boolean;
  min_durrleman_g: number;
}

export interface SviSmilePoint {
  strike: number;
  log_moneyness: number;
  market_iv: number;
  fitted_iv: number;
  durrleman_g: number;
}

export interface SviFitReport {
  params: SviParams;
  points: SviSmilePoint[];
}

export interface StrategyLeg {
  contractId: string;
  symbol: string;
  right: OptionRight;
  strike: number;
  expirationIso: string;
  timeToExpiryYears: number;
  quantity: number;
  multiplier: number;
  entryPrice: number;
  baseVolatility: number;
  dividendYield: number;
  greeks: GreeksOutput;
}

export interface ScenarioCell {
  spot_shock_pct: number;
  vol_shock_pts: number;
  spot: number;
  vol: number;
  pnl: number;
  theoretical_price: number;
  delta: number;
  gamma: number;
  vega: number;
  theta: number;
  vanna: number;
  charm: number;
}

export interface ConvergenceSample {
  steps: number;
  crr_price: number;
  leisen_reimer_price: number;
  bsm_price: number;
  bs2002_price: number;
}

export interface WasmBenchmarkSummary {
  bsmSingleNs: number;
  lr101SingleNs: number;
  bs2002SingleNs: number;
  chain500BsmMs: number;
  chain500LrMs: number;
  stickyStream1000Us: number;
}

export interface MarketPreset {
  id: string;
  symbol: string;
  name: string;
  badge: string;
  spot: number;
  dividendYield: number;
  historicalVol: number;
  defaultModel: PricingModel;
  defaultDayCount: DayCountConvention;
  ratePoints: RatePoint[];
  discreteDividends: DiscreteDividend[];
  contracts: ChainContractInput[];
}
