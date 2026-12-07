import type { ChainContractInput, MarketPreset } from '../types';

function erf(x: number): number {
  const sign = x >= 0 ? 1 : -1;
  const ax = Math.abs(x);
  const t = 1 / (1 + 0.3275911 * ax);
  const y =
    1 -
    (((((1.061405429 * t - 1.453152027) * t + 1.421413741) * t - 0.284496736) * t + 0.254829592) *
      t) *
      Math.exp(-ax * ax);
  return sign * y;
}

function normCdf(x: number): number {
  return 0.5 * (1 + erf(x / Math.SQRT2));
}

function bsmQuick(
  s: number,
  k: number,
  t: number,
  r: number,
  q: number,
  vol: number,
  isCall: boolean,
): number {
  if (t <= 1e-8) return isCall ? Math.max(s - k, 0) : Math.max(k - s, 0);
  const srt = vol * Math.sqrt(t);
  const d1 = (Math.log(s / k) + (r - q + 0.5 * vol * vol) * t) / srt;
  const d2 = d1 - srt;
  const dq = Math.exp(-q * t);
  const dr = Math.exp(-r * t);
  return isCall
    ? s * dq * normCdf(d1) - k * dr * normCdf(d2)
    : k * dr * normCdf(-d2) - s * dq * normCdf(-d1);
}

interface ExpirySpec {
  label: string;
  iso: string;
  days: number;
  atmVol: number;
  skewSlope: number;
  smileCurvature: number;
}

function buildChainContracts(
  symbol: string,
  spot: number,
  strikes: number[],
  expiries: ExpirySpec[],
  r: number,
  q: number,
  spreadFactor: number,
): ChainContractInput[] {
  const out: ChainContractInput[] = [];
  for (const exp of expiries) {
    const t = exp.days / 365.0;
    for (let idx = 0; idx < strikes.length; idx++) {
      const k = strikes[idx];
      const logM = Math.log(k / spot);
      const vol = Math.max(
        0.08,
        exp.atmVol + exp.skewSlope * logM + exp.smileCurvature * logM * logM,
      );
      for (const right of [0, 1] as const) {
        const theo = bsmQuick(spot, k, t, r, q, vol, right === 0);
        const halfSpread = Math.max(0.01, +(theo * spreadFactor + 0.005).toFixed(2));
        const mid = Math.max(0.01, +theo.toFixed(2));
        const bid = Math.max(0.01, +(mid - halfSpread).toFixed(2));
        const ask = +(mid + halfSpread).toFixed(2);
        const dist = Math.abs(k - spot) / spot;
        const oi = Math.round(4500 * Math.exp(-12 * dist * dist) + 120);
        const volume = Math.round(oi * (0.25 + ((idx * 7) % 10) * 0.04));
        out.push({
          id: `${symbol}_${exp.label}_${k}_${right === 0 ? 'C' : 'P'}`,
          symbol,
          expiryLabel: exp.label,
          expirationIso: exp.iso,
          spot,
          strike: k,
          timeToExpiryYears: t,
          right,
          marketPrice: +((bid + ask) * 0.5).toFixed(2),
          bid,
          ask,
          bidSize: 40 + ((idx * 17) % 180),
          askSize: 35 + ((idx * 23) % 180),
          last: mid,
          volume,
          openInterest: oi,
        });
      }
    }
  }
  return out;
}

const DEFAULT_RATE_CURVE = [
  { tenor_years: 0.02, rate: 0.0432 },
  { tenor_years: 0.08, rate: 0.0438 },
  { tenor_years: 0.25, rate: 0.0446 },
  { tenor_years: 0.5, rate: 0.0441 },
  { tenor_years: 1.0, rate: 0.0428 },
  { tenor_years: 2.0, rate: 0.0415 },
];

export const MARKET_PRESETS: MarketPreset[] = [
  {
    id: 'SPY',
    symbol: 'SPY',
    name: 'SPDR S&P 500 ETF',
    badge: '0DTE + Multi-Expiry Skew',
    spot: 584.5,
    dividendYield: 0.0125,
    historicalVol: 0.148,
    defaultModel: 0, // BSM
    defaultDayCount: 0,
    ratePoints: DEFAULT_RATE_CURVE,
    discreteDividends: [],
    contracts: buildChainContracts(
      'SPY',
      584.5,
      [570, 574, 577, 580, 582, 584, 585, 586, 588, 590, 593, 597],
      [
        { label: '0DTE (4h)', iso: '2026-12-06', days: 4 / 24, atmVol: 0.185, skewSlope: -0.65, smileCurvature: 2.2 },
        { label: '7D Weekly', iso: '2026-12-13', days: 7, atmVol: 0.162, skewSlope: -0.78, smileCurvature: 2.8 },
        { label: '30D Monthly', iso: '2027-01-05', days: 30, atmVol: 0.154, skewSlope: -0.65, smileCurvature: 1.9 },
        { label: '90D Quarterly', iso: '2027-03-06', days: 90, atmVol: 0.161, skewSlope: -0.52, smileCurvature: 1.2 },
      ],
      0.044,
      0.0125,
      0.005,
    ),
  },
  {
    id: 'AAPL',
    symbol: 'AAPL',
    name: 'Apple Inc. (Ex-Div Tomorrow)',
    badge: 'Discrete Cash Div + Early Ex',
    spot: 234.0,
    dividendYield: 0.0,
    historicalVol: 0.235,
    defaultModel: 2, // Leisen-Reimer American
    defaultDayCount: 0,
    ratePoints: DEFAULT_RATE_CURVE,
    discreteDividends: [
      { time_years: 0.0003, amount: 2.85 },
      { time_years: 0.25, amount: 0.25 },
    ],
    contracts: (() => {
      const base = buildChainContracts(
        'AAPL',
        234.0,
        [200, 210, 220, 225, 230, 235, 240, 245, 250, 260],
        [
          { label: '14D Ex-Div', iso: '2026-12-20', days: 14, atmVol: 0.245, skewSlope: -0.55, smileCurvature: 1.6 },
          { label: '45D Monthly', iso: '2027-01-20', days: 45, atmVol: 0.252, skewSlope: -0.48, smileCurvature: 1.3 },
          { label: '120D Term', iso: '2027-04-05', days: 120, atmVol: 0.262, skewSlope: -0.41, smileCurvature: 1.0 },
        ],
        0.0445,
        0.0,
        0.011,
      );
      // Reflect American early-exercise intrinsic on deep ITM calls when $2.85 ex-div is tomorrow
      return base.map((c) => {
        if (c.right === 0 && c.strike <= 220) {
          const intr = +(234.0 - c.strike).toFixed(2);
          return {
            ...c,
            marketPrice: Math.max(c.marketPrice, intr),
            bid: Math.max(c.bid, +(intr - 0.05).toFixed(2)),
            ask: Math.max(c.ask, +(intr + 0.05).toFixed(2)),
            last: Math.max(c.last, intr),
          };
        }
        return c;
      });
    })(),
  },
  {
    id: 'NVDA',
    symbol: 'NVDA',
    name: 'NVIDIA Corp.',
    badge: 'High-Vol Earnings Skew',
    spot: 142.0,
    dividendYield: 0.0003,
    historicalVol: 0.54,
    defaultModel: 3, // BS2002
    defaultDayCount: 0,
    ratePoints: DEFAULT_RATE_CURVE,
    discreteDividends: [],
    contracts: buildChainContracts(
      'NVDA',
      142.0,
      [110, 120, 125, 130, 135, 140, 145, 150, 155, 160, 170, 180],
      [
        { label: '7D Event', iso: '2026-12-13', days: 7, atmVol: 0.68, skewSlope: -0.45, smileCurvature: 2.2 },
        { label: '30D Monthly', iso: '2027-01-05', days: 30, atmVol: 0.56, skewSlope: -0.32, smileCurvature: 1.4 },
        { label: '60D Quarterly', iso: '2027-02-04', days: 60, atmVol: 0.51, skewSlope: -0.28, smileCurvature: 1.1 },
      ],
      0.0445,
      0.0003,
      0.012,
    ),
  },
  {
    id: 'QQQ',
    symbol: 'QQQ',
    name: 'Invesco QQQ Trust',
    badge: 'Nasdaq-100 ETF',
    spot: 512.0,
    dividendYield: 0.006,
    historicalVol: 0.195,
    defaultModel: 0,
    defaultDayCount: 0,
    ratePoints: DEFAULT_RATE_CURVE,
    discreteDividends: [],
    contracts: buildChainContracts(
      'QQQ',
      512.0,
      [495, 500, 504, 508, 510, 512, 514, 516, 520, 525, 530],
      [
        { label: '7D Weekly', iso: '2026-12-13', days: 7, atmVol: 0.21, skewSlope: -0.62, smileCurvature: 2.1 },
        { label: '30D Monthly', iso: '2027-01-05', days: 30, atmVol: 0.198, skewSlope: -0.54, smileCurvature: 1.6 },
        { label: '90D Quarterly', iso: '2027-03-06', days: 90, atmVol: 0.204, skewSlope: -0.45, smileCurvature: 1.1 },
      ],
      0.044,
      0.006,
      0.006,
    ),
  },
  {
    id: 'SPX',
    symbol: 'SPX',
    name: 'S&P 500 Index (European)',
    badge: 'Broad Index · Euro',
    spot: 5860.0,
    dividendYield: 0.013,
    historicalVol: 0.145,
    defaultModel: 0,
    defaultDayCount: 0,
    ratePoints: DEFAULT_RATE_CURVE,
    discreteDividends: [],
    contracts: buildChainContracts(
      'SPX',
      5860.0,
      [5750, 5780, 5800, 5825, 5850, 5860, 5875, 5900, 5925, 5950, 6000],
      [
        { label: '0DTE (4h)', iso: '2026-12-06', days: 4 / 24, atmVol: 0.175, skewSlope: -0.7, smileCurvature: 2.3 },
        { label: '30D Monthly', iso: '2027-01-05', days: 30, atmVol: 0.151, skewSlope: -0.64, smileCurvature: 1.8 },
        { label: '90D Quarterly', iso: '2027-03-06', days: 90, atmVol: 0.159, skewSlope: -0.5, smileCurvature: 1.2 },
      ],
      0.044,
      0.013,
      0.004,
    ),
  },
  {
    id: 'F',
    symbol: 'F',
    name: 'Ford Motor Co. (1-DTE Parity)',
    badge: 'Legacy OMS Grid Parity',
    spot: 11.42,
    dividendYield: 0.052,
    historicalVol: 0.34,
    defaultModel: 1, // CRR
    defaultDayCount: 0,
    ratePoints: DEFAULT_RATE_CURVE,
    discreteDividends: [],
    contracts: buildChainContracts(
      'F',
      11.42,
      [9.5, 10.0, 10.5, 11.0, 11.5, 12.0, 12.5, 13.0, 13.5],
      [
        { label: '1D Legacy Test', iso: '2026-12-07', days: 1, atmVol: 0.42, skewSlope: -0.35, smileCurvature: 1.5 },
        { label: '30D Monthly', iso: '2027-01-05', days: 30, atmVol: 0.36, skewSlope: -0.3, smileCurvature: 1.1 },
      ],
      0.044,
      0.052,
      0.02,
    ),
  },
];
