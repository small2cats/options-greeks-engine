import React, { useEffect, useRef } from 'react';
import type {
  ConvergenceSample,
  RatePoint,
  ScenarioCell,
  SviFitReport,
} from '../types';

function setupHiDpiCanvas(
  canvas: HTMLCanvasElement,
  width: number,
  height: number,
): CanvasRenderingContext2D | null {
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  canvas.width = Math.max(1, Math.floor(width * dpr));
  canvas.height = Math.max(1, Math.floor(height * dpr));
  const ctx = canvas.getContext('2d');
  if (!ctx) return null;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  return ctx;
}

function useContainerSize(ref: React.RefObject<HTMLDivElement | null>) {
  const [size, setSize] = React.useState({ width: 720, height: 320 });
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const update = () => {
      const rect = el.getBoundingClientRect();
      if (rect.width > 40 && rect.height > 40) {
        setSize({ width: rect.width, height: rect.height });
      }
    };
    update();
    const obs = new ResizeObserver(update);
    obs.observe(el);
    return () => obs.disconnect();
  }, [ref]);
  return size;
}

export interface SmileSeries {
  label: string;
  color: string;
  points: { strike: number; iv: number }[];
  svi?: SviFitReport | null;
}

export const SmileCanvas: React.FC<{
  series: SmileSeries[];
  spot: number;
  height?: number;
}> = ({ series, spot, height = 340 }) => {
  const wrapRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const { width } = useContainerSize(wrapRef);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = setupHiDpiCanvas(canvas, width, height);
    if (!ctx) return;

    ctx.fillStyle = '#0A0F1C';
    ctx.fillRect(0, 0, width, height);

    const pad = { l: 56, r: 22, t: 28, b: 36 };
    const pw = Math.max(10, width - pad.l - pad.r);
    const ph = Math.max(10, height - pad.t - pad.b);

    const allPts = series.flatMap((s) => s.points);
    if (allPts.length === 0) {
      ctx.fillStyle = '#64748B';
      ctx.font = '12px ui-monospace, monospace';
      ctx.fillText('No implied volatility points available', pad.l + 20, pad.t + 40);
      return;
    }

    const minK = Math.min(...allPts.map((p) => p.strike));
    const maxK = Math.max(...allPts.map((p) => p.strike));
    const kSpan = Math.max(1e-6, maxK - minK);

    let minIv = Math.min(...allPts.map((p) => p.iv));
    let maxIv = Math.max(...allPts.map((p) => p.iv));
    for (const s of series) {
      if (s.svi) {
        for (const sp of s.svi.points) {
          minIv = Math.min(minIv, sp.fitted_iv);
          maxIv = Math.max(maxIv, sp.fitted_iv);
        }
      }
    }
    const ivPad = Math.max(0.015, (maxIv - minIv) * 0.15);
    const yMin = Math.max(0, minIv - ivPad);
    const yMax = maxIv + ivPad;
    const ySpan = Math.max(1e-4, yMax - yMin);

    const xOf = (k: number) => pad.l + ((k - minK) / kSpan) * pw;
    const yOf = (iv: number) => pad.t + ph - ((iv - yMin) / ySpan) * ph;

    // Grid lines
    ctx.strokeStyle = '#182236';
    ctx.lineWidth = 1;
    ctx.font = '11px ui-monospace, monospace';
    ctx.fillStyle = '#94A3B8';
    for (let i = 0; i <= 5; i++) {
      const y = pad.t + (ph * i) / 5;
      const val = yMax - (ySpan * i) / 5;
      ctx.beginPath();
      ctx.moveTo(pad.l, y);
      ctx.lineTo(pad.l + pw, y);
      ctx.stroke();
      ctx.textAlign = 'right';
      ctx.fillText(`${(val * 100).toFixed(1)}%`, pad.l - 8, y + 4);
    }

    const xTicks = 6;
    ctx.textAlign = 'center';
    for (let i = 0; i <= xTicks; i++) {
      const k = minK + (kSpan * i) / xTicks;
      const x = xOf(k);
      ctx.beginPath();
      ctx.moveTo(x, pad.t);
      ctx.lineTo(x, pad.t + ph);
      ctx.stroke();
      ctx.fillText(k.toFixed(1), x, pad.t + ph + 16);
    }

    // Spot ATM vertical reference
    if (spot >= minK && spot <= maxK) {
      const sx = xOf(spot);
      ctx.save();
      ctx.setLineDash([4, 4]);
      ctx.strokeStyle = '#F59E0B';
      ctx.lineWidth = 1.25;
      ctx.beginPath();
      ctx.moveTo(sx, pad.t);
      ctx.lineTo(sx, pad.t + ph);
      ctx.stroke();
      ctx.restore();
      ctx.fillStyle = '#F59E0B';
      ctx.textAlign = 'left';
      ctx.fillText(`SPOT ${spot.toFixed(2)}`, sx + 5, pad.t + 14);
    }

    // Series curves and SVI overlays
    for (const s of series) {
      if (s.svi && s.svi.points.length >= 2) {
        const sorted = [...s.svi.points].sort((a, b) => a.strike - b.strike);
        ctx.strokeStyle = s.color;
        ctx.lineWidth = 2;
        ctx.beginPath();
        sorted.forEach((p, idx) => {
          const x = xOf(p.strike);
          const y = yOf(p.fitted_iv);
          if (idx === 0) ctx.moveTo(x, y);
          else ctx.lineTo(x, y);
        });
        ctx.stroke();
      } else if (s.points.length >= 2) {
        const sorted = [...s.points].sort((a, b) => a.strike - b.strike);
        ctx.strokeStyle = s.color;
        ctx.lineWidth = 1.6;
        ctx.beginPath();
        sorted.forEach((p, idx) => {
          const x = xOf(p.strike);
          const y = yOf(p.iv);
          if (idx === 0) ctx.moveTo(x, y);
          else ctx.lineTo(x, y);
        });
        ctx.stroke();
      }

      // Market IV scatter dots
      for (const p of s.points) {
        ctx.fillStyle = s.color;
        ctx.beginPath();
        ctx.arc(xOf(p.strike), yOf(p.iv), 3.4, 0, Math.PI * 2);
        ctx.fill();
        ctx.strokeStyle = '#070A12';
        ctx.lineWidth = 1;
        ctx.stroke();
      }
    }

    // Axis border
    ctx.strokeStyle = '#25334F';
    ctx.lineWidth = 1;
    ctx.strokeRect(pad.l, pad.t, pw, ph);

    // Legend top-right
    let lx = pad.l + pw - 10;
    ctx.textAlign = 'right';
    ctx.font = '11px ui-sans-serif, system-ui, sans-serif';
    for (let i = series.length - 1; i >= 0; i--) {
      const s = series[i];
      ctx.fillStyle = s.color;
      ctx.fillText(`● ${s.label}`, lx, 16);
      lx -= ctx.measureText(`● ${s.label}`).width + 16;
    }
  }, [series, spot, width, height]);

  return (
    <div ref={wrapRef} className="w-full" style={{ height }}>
      <canvas ref={canvasRef} style={{ width: '100%', height }} className="block rounded-lg" />
    </div>
  );
};

export const SurfaceHeatmapCanvas: React.FC<{
  strikes: number[];
  expiries: string[];
  matrix: (number | null)[][]; // [expiryIdx][strikeIdx]
  height?: number;
}> = ({ strikes, expiries, matrix, height = 250 }) => {
  const wrapRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const { width } = useContainerSize(wrapRef);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = setupHiDpiCanvas(canvas, width, height);
    if (!ctx) return;

    ctx.fillStyle = '#0A0F1C';
    ctx.fillRect(0, 0, width, height);

    if (strikes.length === 0 || expiries.length === 0) return;

    const pad = { l: 96, r: 16, t: 24, b: 30 };
    const pw = Math.max(10, width - pad.l - pad.r);
    const ph = Math.max(10, height - pad.t - pad.b);

    const flatVals = matrix.flat().filter((v): v is number => v !== null && Number.isFinite(v));
    const minV = flatVals.length ? Math.min(...flatVals) : 0.1;
    const maxV = flatVals.length ? Math.max(...flatVals) : 0.5;
    const span = Math.max(1e-4, maxV - minV);

    const cw = pw / strikes.length;
    const ch = ph / expiries.length;

    for (let r = 0; r < expiries.length; r++) {
      ctx.fillStyle = '#94A3B8';
      ctx.font = '11px ui-monospace, monospace';
      ctx.textAlign = 'right';
      ctx.fillText(expiries[r], pad.l - 8, pad.t + r * ch + ch * 0.55);

      for (let c = 0; c < strikes.length; c++) {
        const v = matrix[r]?.[c] ?? null;
        const x = pad.l + c * cw;
        const y = pad.t + r * ch;
        if (v === null || !Number.isFinite(v)) {
          ctx.fillStyle = '#111827';
        } else {
          const norm = Math.max(0, Math.min(1, (v - minV) / span));
          // Deep slate-cyan to emerald to amber/rose gradient
          const red = Math.round(14 + norm * 225);
          const green = Math.round(65 + (1 - Math.abs(norm - 0.45) * 1.4) * 140);
          const blue = Math.round(180 * (1 - norm) + 45);
          ctx.fillStyle = `rgb(${red},${Math.max(30, green)},${blue})`;
        }
        ctx.fillRect(x + 1, y + 1, Math.max(1, cw - 2), Math.max(1, ch - 2));

        if (v !== null && cw > 42 && ch > 22) {
          ctx.fillStyle = '#F8FAFC';
          ctx.font = '10px ui-monospace, monospace';
          ctx.textAlign = 'center';
          ctx.fillText(`${(v * 100).toFixed(1)}%`, x + cw * 0.5, y + ch * 0.56);
        }
      }
    }

    ctx.fillStyle = '#94A3B8';
    ctx.font = '10px ui-monospace, monospace';
    ctx.textAlign = 'center';
    strikes.forEach((k, idx) => {
      if (strikes.length <= 12 || idx % 2 === 0) {
        ctx.fillText(k.toFixed(0), pad.l + idx * cw + cw * 0.5, pad.t + ph + 16);
      }
    });
  }, [strikes, expiries, matrix, width, height]);

  return (
    <div ref={wrapRef} className="w-full" style={{ height }}>
      <canvas ref={canvasRef} style={{ width: '100%', height }} className="block rounded-lg" />
    </div>
  );
};

export type ScenarioMetric = 'pnl' | 'delta' | 'gamma' | 'vega' | 'theta' | 'vanna' | 'charm';

export const ScenarioHeatmapCanvas: React.FC<{
  cells: ScenarioCell[];
  spotShocks: number[];
  volShocks: number[];
  metric: ScenarioMetric;
  height?: number;
}> = ({ cells, spotShocks, volShocks, metric, height = 360 }) => {
  const wrapRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const { width } = useContainerSize(wrapRef);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = setupHiDpiCanvas(canvas, width, height);
    if (!ctx) return;

    ctx.fillStyle = '#0A0F1C';
    ctx.fillRect(0, 0, width, height);

    if (cells.length === 0 || spotShocks.length === 0 || volShocks.length === 0) return;

    const pad = { l: 82, r: 16, t: 28, b: 40 };
    const pw = Math.max(10, width - pad.l - pad.r);
    const ph = Math.max(10, height - pad.t - pad.b);

    const vals = cells.map((c) => c[metric]);
    const maxAbs = Math.max(1e-6, ...vals.map((v) => Math.abs(v)));

    const cols = spotShocks.length;
    const rows = volShocks.length;
    const cw = pw / cols;
    const ch = ph / rows;

    // Rows top-to-bottom: highest vol shock at top
    for (let r = 0; r < rows; r++) {
      const volIdx = rows - 1 - r;
      const dv = volShocks[volIdx];
      ctx.fillStyle = '#94A3B8';
      ctx.font = '11px ui-monospace, monospace';
      ctx.textAlign = 'right';
      ctx.fillText(
        `${dv >= 0 ? '+' : ''}${(dv * 100).toFixed(0)}v`,
        pad.l - 8,
        pad.t + r * ch + ch * 0.56,
      );

      for (let c = 0; c < cols; c++) {
        const cell = cells[c * rows + volIdx];
        if (!cell) continue;
        const val = cell[metric];
        const intensity = Math.min(1, Math.abs(val) / maxAbs);
        const x = pad.l + c * cw;
        const y = pad.t + r * ch;

        if (val >= 0) {
          ctx.fillStyle = `rgba(16, 185, 129, ${0.12 + 0.62 * intensity})`;
        } else {
          ctx.fillStyle = `rgba(244, 63, 94, ${0.12 + 0.62 * intensity})`;
        }
        ctx.fillRect(x + 1, y + 1, Math.max(1, cw - 2), Math.max(1, ch - 2));

        if (Math.abs(spotShocks[c]) < 1e-9 && Math.abs(dv) < 1e-9) {
          ctx.strokeStyle = '#06B6D4';
          ctx.lineWidth = 2;
          ctx.strokeRect(x + 1.5, y + 1.5, cw - 3, ch - 3);
        }

        if (cw > 52 && ch > 22) {
          ctx.fillStyle = '#F8FAFC';
          ctx.font = '11px ui-monospace, monospace';
          ctx.textAlign = 'center';
          const text =
            metric === 'pnl'
              ? `${val >= 0 ? '+' : ''}${val.toFixed(0)}`
              : val.toFixed(metric === 'gamma' || metric === 'vanna' || metric === 'charm' ? 2 : 1);
          ctx.fillText(text, x + cw * 0.5, y + ch * 0.56);
        }
      }
    }

    ctx.fillStyle = '#94A3B8';
    ctx.font = '11px ui-monospace, monospace';
    ctx.textAlign = 'center';
    for (let c = 0; c < cols; c++) {
      const ds = spotShocks[c];
      ctx.fillText(
        `${ds >= 0 ? '+' : ''}${(ds * 100).toFixed(0)}%`,
        pad.l + c * cw + cw * 0.5,
        pad.t + ph + 16,
      );
    }
    ctx.fillStyle = '#64748B';
    ctx.fillText('Spot Shock (%)', pad.l + pw * 0.5, pad.t + ph + 33);
  }, [cells, spotShocks, volShocks, metric, width, height]);

  return (
    <div ref={wrapRef} className="w-full" style={{ height }}>
      <canvas ref={canvasRef} style={{ width: '100%', height }} className="block rounded-lg" />
    </div>
  );
};

export const YieldCurveCanvas: React.FC<{
  points: RatePoint[];
  height?: number;
}> = ({ points, height = 270 }) => {
  const wrapRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const { width } = useContainerSize(wrapRef);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = setupHiDpiCanvas(canvas, width, height);
    if (!ctx) return;

    ctx.fillStyle = '#0A0F1C';
    ctx.fillRect(0, 0, width, height);

    const sorted = [...points].sort((a, b) => a.tenor_years - b.tenor_years);
    if (sorted.length === 0) return;

    const pad = { l: 56, r: 22, t: 24, b: 36 };
    const pw = Math.max(10, width - pad.l - pad.r);
    const ph = Math.max(10, height - pad.t - pad.b);

    const minT = 0;
    const maxT = Math.max(2.0, sorted[sorted.length - 1].tenor_years * 1.05);
    const minR = Math.min(...sorted.map((p) => p.rate)) - 0.005;
    const maxR = Math.max(...sorted.map((p) => p.rate)) + 0.005;
    const rSpan = Math.max(0.005, maxR - minR);

    const xOf = (t: number) => pad.l + ((t - minT) / (maxT - minT)) * pw;
    const yOf = (r: number) => pad.t + ph - ((r - minR) / rSpan) * ph;

    ctx.strokeStyle = '#182236';
    ctx.lineWidth = 1;
    ctx.font = '11px ui-monospace, monospace';
    ctx.fillStyle = '#94A3B8';
    for (let i = 0; i <= 4; i++) {
      const y = pad.t + (ph * i) / 4;
      const rVal = maxR - (rSpan * i) / 4;
      ctx.beginPath();
      ctx.moveTo(pad.l, y);
      ctx.lineTo(pad.l + pw, y);
      ctx.stroke();
      ctx.textAlign = 'right';
      ctx.fillText(`${(rVal * 100).toFixed(2)}%`, pad.l - 8, y + 4);
    }

    ctx.textAlign = 'center';
    for (let t = 0; t <= maxT; t += 0.5) {
      const x = xOf(t);
      ctx.beginPath();
      ctx.moveTo(x, pad.t);
      ctx.lineTo(x, pad.t + ph);
      ctx.stroke();
      ctx.fillText(`${t.toFixed(1)}y`, x, pad.t + ph + 16);
    }

    // Flat extrapolation + linear interpolated path
    ctx.strokeStyle = '#06B6D4';
    ctx.lineWidth = 2.2;
    ctx.beginPath();
    ctx.moveTo(xOf(0), yOf(sorted[0].rate));
    sorted.forEach((p) => ctx.lineTo(xOf(p.tenor_years), yOf(p.rate)));
    ctx.lineTo(xOf(maxT), yOf(sorted[sorted.length - 1].rate));
    ctx.stroke();

    sorted.forEach((p) => {
      ctx.fillStyle = '#10B981';
      ctx.beginPath();
      ctx.arc(xOf(p.tenor_years), yOf(p.rate), 4.5, 0, Math.PI * 2);
      ctx.fill();
      ctx.strokeStyle = '#070A12';
      ctx.lineWidth = 1.5;
      ctx.stroke();
    });

    ctx.strokeStyle = '#25334F';
    ctx.strokeRect(pad.l, pad.t, pw, ph);
  }, [points, width, height]);

  return (
    <div ref={wrapRef} className="w-full" style={{ height }}>
      <canvas ref={canvasRef} style={{ width: '100%', height }} className="block rounded-lg" />
    </div>
  );
};

export const ConvergenceCanvas: React.FC<{
  samples: ConvergenceSample[];
  american: boolean;
  height?: number;
}> = ({ samples, american, height = 300 }) => {
  const wrapRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const { width } = useContainerSize(wrapRef);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = setupHiDpiCanvas(canvas, width, height);
    if (!ctx) return;

    ctx.fillStyle = '#0A0F1C';
    ctx.fillRect(0, 0, width, height);
    if (samples.length === 0) return;

    const pad = { l: 60, r: 22, t: 28, b: 36 };
    const pw = Math.max(10, width - pad.l - pad.r);
    const ph = Math.max(10, height - pad.t - pad.b);

    const prices = samples.flatMap((s) => [
      s.crr_price,
      s.leisen_reimer_price,
      american ? s.bs2002_price : s.bsm_price,
    ]);
    const minP = Math.min(...prices);
    const maxP = Math.max(...prices);
    const spanP = Math.max(1e-3, maxP - minP);
    const yMin = minP - spanP * 0.12;
    const yMax = maxP + spanP * 0.12;
    const ySpan = Math.max(1e-3, yMax - yMin);

    const minN = samples[0].steps;
    const maxN = samples[samples.length - 1].steps;
    const nSpan = Math.max(1, maxN - minN);

    const xOf = (n: number) => pad.l + ((n - minN) / nSpan) * pw;
    const yOf = (p: number) => pad.t + ph - ((p - yMin) / ySpan) * ph;

    ctx.strokeStyle = '#182236';
    ctx.lineWidth = 1;
    ctx.font = '11px ui-monospace, monospace';
    ctx.fillStyle = '#94A3B8';
    for (let i = 0; i <= 4; i++) {
      const y = pad.t + (ph * i) / 4;
      const v = yMax - (ySpan * i) / 4;
      ctx.beginPath();
      ctx.moveTo(pad.l, y);
      ctx.lineTo(pad.l + pw, y);
      ctx.stroke();
      ctx.textAlign = 'right';
      ctx.fillText(v.toFixed(4), pad.l - 8, y + 4);
    }

    ctx.textAlign = 'center';
    samples.forEach((s, idx) => {
      if (samples.length <= 12 || idx % 2 === 0) {
        ctx.fillText(`${s.steps}`, xOf(s.steps), pad.t + ph + 16);
      }
    });

    // Reference baseline (BSM or BS2002)
    const refVal = american ? samples[0].bs2002_price : samples[0].bsm_price;
    ctx.save();
    ctx.setLineDash([5, 4]);
    ctx.strokeStyle = '#F59E0B';
    ctx.lineWidth = 1.4;
    ctx.beginPath();
    ctx.moveTo(pad.l, yOf(refVal));
    ctx.lineTo(pad.l + pw, yOf(refVal));
    ctx.stroke();
    ctx.restore();

    // CRR sawtooth curve
    ctx.strokeStyle = '#F43F5E';
    ctx.lineWidth = 1.75;
    ctx.beginPath();
    samples.forEach((s, idx) => {
      const x = xOf(s.steps);
      const y = yOf(s.crr_price);
      if (idx === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    });
    ctx.stroke();

    // Leisen-Reimer smooth curve
    ctx.strokeStyle = '#10B981';
    ctx.lineWidth = 2.2;
    ctx.beginPath();
    samples.forEach((s, idx) => {
      const x = xOf(s.steps);
      const y = yOf(s.leisen_reimer_price);
      if (idx === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    });
    ctx.stroke();

    ctx.strokeStyle = '#25334F';
    ctx.strokeRect(pad.l, pad.t, pw, ph);

    ctx.font = '11px ui-sans-serif, system-ui, sans-serif';
    ctx.textAlign = 'right';
    ctx.fillStyle = '#10B981';
    ctx.fillText('— Leisen-Reimer (Smooth)', pad.l + pw - 210, 16);
    ctx.fillStyle = '#F43F5E';
    ctx.fillText('— CRR (Sawtooth)', pad.l + pw - 95, 16);
    ctx.fillStyle = '#F59E0B';
    ctx.fillText(american ? '-- BS2002' : '-- BSM Exact', pad.l + pw - 8, 16);
  }, [samples, american, width, height]);

  return (
    <div ref={wrapRef} className="w-full" style={{ height }}>
      <canvas ref={canvasRef} style={{ width: '100%', height }} className="block rounded-lg" />
    </div>
  );
};
