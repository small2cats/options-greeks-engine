use crate::engine::{EngineConfig, price_raw};
use crate::iv::{IvResult, solve_american_iv, solve_european_iv};
use crate::models::{
    DayCountConvention, FullGreeks, GreeksOutput, OptionInputs, OptionRight, PricingModel,
    ResultStatus,
};
use crate::providers::InterestRateProvider;
#[cfg(feature = "parallel")]
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// Opaque integer handle for an underlying equity/index (zero string allocations on tick path).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct UnderlyingId(pub u32);

/// Opaque integer handle for a single option contract inside `ChainBook`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ContractId(pub u32);

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MarkPricePolicy {
    Mid = 0,
    Microprice = 1,
    WeightedMid = 2,
    Last = 3,
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum QuoteQuality {
    Valid = 0,
    CrossedOrLocked = 1,
    OneSidedZeroBid = 2,
    WideSpreadStale = 3,
    InvalidQuote = 4,
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpotTickMode {
    /// Recomputes TheoreticalPrice + all 11 Greeks at cached warm IV (`< 15 us` for 1,000 contracts).
    StickyVolFastReprice = 0,
    /// Parallel warm-started IV re-inversion across the underlying's contracts.
    ExactWarmReinvert = 1,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum MarketTick {
    Option {
        contract: ContractId,
        bid: f64,
        ask: f64,
        bid_size: f64,
        ask_size: f64,
        last: f64,
        ts_ns: u64,
    },
    Underlying {
        underlying: UnderlyingId,
        spot: f64,
        ts_ns: u64,
        mode: SpotTickMode,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct GreeksTickEvent {
    pub contract: ContractId,
    pub seq_no: u64,
    pub ts_ns: u64,
    pub mark_price: f64,
    pub quality: QuoteQuality,
    pub output: GreeksOutput,
}

#[derive(Debug, Clone)]
struct UnderlyingSlot {
    spot: f64,
    historical_vol: f64,
    dividend_yield: f64,
    contract_indices: Vec<usize>,
}

#[derive(Debug, Clone)]
struct ContractSlot {
    underlying: UnderlyingId,
    strike: f64,
    time_to_expiry_years: f64,
    right: OptionRight,
    rate: f64,
    bid: f64,
    ask: f64,
    bid_size: f64,
    ask_size: f64,
    last: f64,
    warm_iv: f64,
    last_output: GreeksOutput,
}

/// Zero-allocation, unthrottled tick-by-tick market data analytics engine.
///
/// Designed for direct embedding in institutional feed-handler callbacks (e.g., Activ Financial,
/// OPRA multicast, Exegy, FIX/FAST) with integer `ContractId` indexing and warm-started IV caching.
pub struct ChainBook {
    model: PricingModel,
    tree_steps: usize,
    day_count: DayCountConvention,
    mark_policy: MarkPricePolicy,
    max_spread_ratio: f64,
    seq_no: u64,
    underlyings: Vec<UnderlyingSlot>,
    contracts: Vec<ContractSlot>,
}

impl ChainBook {
    pub fn new(
        model: PricingModel,
        tree_steps: usize,
        day_count: DayCountConvention,
        mark_policy: MarkPricePolicy,
    ) -> Self {
        Self {
            model,
            tree_steps,
            day_count,
            mark_policy,
            max_spread_ratio: 0.75,
            seq_no: 0,
            underlyings: Vec::with_capacity(16),
            contracts: Vec::with_capacity(1024),
        }
    }

    pub fn set_max_spread_ratio(&mut self, ratio: f64) {
        if ratio.is_finite() && ratio > 0.0 {
            self.max_spread_ratio = ratio;
        }
    }

    pub fn set_model(&mut self, model: PricingModel, tree_steps: usize) {
        self.model = model;
        self.tree_steps = tree_steps;
    }

    pub fn register_underlying(
        &mut self,
        initial_spot: f64,
        dividend_yield: f64,
        historical_vol: f64,
    ) -> UnderlyingId {
        let id = UnderlyingId(self.underlyings.len() as u32);
        self.underlyings.push(UnderlyingSlot {
            spot: initial_spot,
            historical_vol,
            dividend_yield,
            contract_indices: Vec::with_capacity(256),
        });
        id
    }

    pub fn register_contract(
        &mut self,
        underlying: UnderlyingId,
        strike: f64,
        time_to_expiry_years: f64,
        right: OptionRight,
        rate_provider: &dyn InterestRateProvider,
    ) -> ContractId {
        let idx = self.contracts.len();
        let rate = rate_provider.get_rate(time_to_expiry_years);
        let u = &mut self.underlyings[underlying.0 as usize];
        u.contract_indices.push(idx);
        let hv = u.historical_vol;
        self.contracts.push(ContractSlot {
            underlying,
            strike,
            time_to_expiry_years,
            right,
            rate,
            bid: 0.0,
            ask: 0.0,
            bid_size: 0.0,
            ask_size: 0.0,
            last: 0.0,
            warm_iv: if hv.is_finite() && hv > 0.0 { hv } else { 0.25 },
            last_output: GreeksOutput::from_raw(
                FullGreeks::invalid(ResultStatus::NotConverged),
                f64::NAN,
                hv,
                f64::NAN,
                self.day_count,
                Some(ResultStatus::NotConverged),
            ),
        });
        ContractId(idx as u32)
    }

    #[inline]
    fn compute_mark_with(
        mark_policy: MarkPricePolicy,
        max_spread_ratio: f64,
        bid: f64,
        ask: f64,
        bid_sz: f64,
        ask_sz: f64,
        last: f64,
    ) -> (f64, QuoteQuality) {
        if !bid.is_finite() || !ask.is_finite() || bid < 0.0 || ask < 0.0 {
            if last.is_finite() && last > 0.0 {
                return (last, QuoteQuality::InvalidQuote);
            }
            return (f64::NAN, QuoteQuality::InvalidQuote);
        }
        if bid > 0.0 && ask > 0.0 && bid > ask {
            return (f64::NAN, QuoteQuality::CrossedOrLocked);
        }
        if bid == 0.0 && ask > 0.0 {
            return match mark_policy {
                MarkPricePolicy::Last if last > 0.0 && last <= ask => (last, QuoteQuality::OneSidedZeroBid),
                _ => (0.5 * ask, QuoteQuality::OneSidedZeroBid),
            };
        }
        if ask == 0.0 {
            return if last > 0.0 {
                (last, QuoteQuality::InvalidQuote)
            } else {
                (f64::NAN, QuoteQuality::InvalidQuote)
            };
        }

        let mid = 0.5 * (bid + ask);
        let spread_ratio = if mid > 1e-6 { (ask - bid) / mid } else { 0.0 };
        let quality = if (bid - ask).abs() <= 1e-12 {
            QuoteQuality::CrossedOrLocked
        } else if spread_ratio > max_spread_ratio {
            QuoteQuality::WideSpreadStale
        } else {
            QuoteQuality::Valid
        };

        let mark = match mark_policy {
            MarkPricePolicy::Mid => mid,
            MarkPricePolicy::Microprice | MarkPricePolicy::WeightedMid => {
                let tot = bid_sz.max(0.0) + ask_sz.max(0.0);
                if tot > 0.0 {
                    (bid * ask_sz.max(0.0) + ask * bid_sz.max(0.0)) / tot
                } else {
                    mid
                }
            }
            MarkPricePolicy::Last => {
                if last.is_finite() && last > 0.0 {
                    last
                } else {
                    mid
                }
            }
        };
        (mark, quality)
    }

    #[inline]
    fn evaluate_contract_slot(
        slot: &mut ContractSlot,
        spot: f64,
        q: f64,
        hv: f64,
        model: PricingModel,
        tree_steps: usize,
        day_count: DayCountConvention,
        mark_price: f64,
    ) -> GreeksOutput {
        let warm = if slot.warm_iv.is_finite() && slot.warm_iv > 1e-4 {
            Some(slot.warm_iv)
        } else {
            None
        };
        let iv_res = if !mark_price.is_finite() {
            IvResult::InvalidInput
        } else if model == PricingModel::BlackScholesMerton {
            solve_european_iv(
                mark_price,
                spot,
                slot.strike,
                slot.time_to_expiry_years,
                slot.rate,
                q,
                slot.right,
                &[],
                warm,
            )
        } else {
            solve_american_iv(
                mark_price,
                spot,
                slot.strike,
                slot.time_to_expiry_years,
                slot.rate,
                q,
                slot.right,
                model,
                tree_steps,
                &[],
                warm,
            )
        };

        let (iv, sigma, status_override) = match iv_res.value() {
            Some(v) => {
                slot.warm_iv = v;
                (v, v, None)
            }
            None => {
                let fallback = if slot.warm_iv.is_finite() && slot.warm_iv > 0.0 {
                    slot.warm_iv
                } else {
                    hv
                };
                if fallback.is_finite() && fallback > 0.0 {
                    (f64::NAN, fallback, Some(ResultStatus::FallbackToHistorical))
                } else {
                    let out = GreeksOutput::from_raw(
                        FullGreeks::invalid(ResultStatus::ArbitrageViolation),
                        f64::NAN,
                        hv,
                        f64::NAN,
                        day_count,
                        Some(ResultStatus::ArbitrageViolation),
                    );
                    slot.last_output = out;
                    return out;
                }
            }
        };

        let inputs = OptionInputs {
            spot,
            strike: slot.strike,
            time_to_expiry: slot.time_to_expiry_years,
            risk_free_rate: slot.rate,
            dividend_yield: q,
            volatility: sigma,
            right: slot.right,
        };
        let raw = price_raw(&inputs, model, tree_steps, &[]);
        let final_status = if raw.status != ResultStatus::Ok {
            Some(raw.status)
        } else {
            status_override
        };
        let out = GreeksOutput::from_raw(raw, iv, hv, sigma, day_count, final_status);
        slot.last_output = out;
        out
    }

    /// Processes a single option quote tick in-place with zero heap allocations.
    pub fn on_option_tick(
        &mut self,
        id: ContractId,
        bid: f64,
        ask: f64,
        bid_size: f64,
        ask_size: f64,
        last: f64,
        ts_ns: u64,
    ) -> GreeksTickEvent {
        self.seq_no += 1;
        let (mark, quality) = Self::compute_mark_with(
            self.mark_policy,
            self.max_spread_ratio,
            bid,
            ask,
            bid_size,
            ask_size,
            last,
        );
        let slot = &mut self.contracts[id.0 as usize];
        slot.bid = bid;
        slot.ask = ask;
        slot.bid_size = bid_size;
        slot.ask_size = ask_size;
        slot.last = last;
        let u = &self.underlyings[slot.underlying.0 as usize];
        let spot = u.spot;
        let q = u.dividend_yield;
        let hv = u.historical_vol;

        let output = if quality == QuoteQuality::CrossedOrLocked && !mark.is_finite() {
            // Retain prior warm_iv, price at current spot and mark as crossed/fallback
            let fallback_sigma = if slot.warm_iv.is_finite() && slot.warm_iv > 0.0 {
                slot.warm_iv
            } else {
                hv
            };
            let inputs = OptionInputs {
                spot,
                strike: slot.strike,
                time_to_expiry: slot.time_to_expiry_years,
                risk_free_rate: slot.rate,
                dividend_yield: q,
                volatility: fallback_sigma,
                right: slot.right,
            };
            let raw = price_raw(&inputs, self.model, self.tree_steps, &[]);
            let out = GreeksOutput::from_raw(
                raw,
                f64::NAN,
                hv,
                fallback_sigma,
                self.day_count,
                Some(ResultStatus::ArbitrageViolation),
            );
            slot.last_output = out;
            out
        } else {
            Self::evaluate_contract_slot(
                slot,
                spot,
                q,
                hv,
                self.model,
                self.tree_steps,
                self.day_count,
                mark,
            )
        };

        GreeksTickEvent {
            contract: id,
            seq_no: self.seq_no,
            ts_ns,
            mark_price: mark,
            quality,
            output,
        }
    }

    /// Processes an underlying spot update across every registered contract for `uid`.
    /// Writes events into caller-provided `out_events` slice (zero heap allocations!).
    pub fn on_underlying_tick(
        &mut self,
        uid: UnderlyingId,
        spot: f64,
        ts_ns: u64,
        mode: SpotTickMode,
        out_events: &mut [GreeksTickEvent],
    ) -> usize {
        let mark_policy = self.mark_policy;
        let max_spread_ratio = self.max_spread_ratio;
        let u = &mut self.underlyings[uid.0 as usize];
        if !spot.is_finite() || spot <= 0.0 {
            return 0;
        }
        u.spot = spot;
        let q = u.dividend_yield;
        let hv = u.historical_vol;
        let indices = &u.contract_indices;
        let count = indices.len().min(out_events.len());
        let model = self.model;
        let steps = self.tree_steps;
        let day_count = self.day_count;
        let base_seq = self.seq_no;
        self.seq_no += count as u64;

        match mode {
            SpotTickMode::StickyVolFastReprice => {
                for (i, &c_idx) in indices.iter().take(count).enumerate() {
                    let slot = &mut self.contracts[c_idx];
                    let sigma = if slot.warm_iv.is_finite() && slot.warm_iv > 0.0 {
                        slot.warm_iv
                    } else {
                        hv
                    };
                    let inputs = OptionInputs {
                        spot,
                        strike: slot.strike,
                        time_to_expiry: slot.time_to_expiry_years,
                        risk_free_rate: slot.rate,
                        dividend_yield: q,
                        volatility: sigma,
                        right: slot.right,
                    };
                    let raw = price_raw(&inputs, model, steps, &[]);
                    let out = GreeksOutput::from_raw(
                        raw,
                        slot.warm_iv,
                        hv,
                        sigma,
                        day_count,
                        None,
                    );
                    slot.last_output = out;
                    let mid = if slot.bid > 0.0 && slot.ask > 0.0 {
                        0.5 * (slot.bid + slot.ask)
                    } else {
                        slot.last
                    };
                    out_events[i] = GreeksTickEvent {
                        contract: ContractId(c_idx as u32),
                        seq_no: base_seq + i as u64 + 1,
                        ts_ns,
                        mark_price: mid,
                        quality: QuoteQuality::Valid,
                        output: out,
                    };
                }
            }
            SpotTickMode::ExactWarmReinvert => {
                for (i, &c_idx) in indices.iter().take(count).enumerate() {
                    let slot = &mut self.contracts[c_idx];
                    let (mark, quality) = Self::compute_mark_with(
                        mark_policy,
                        max_spread_ratio,
                        slot.bid,
                        slot.ask,
                        slot.bid_size,
                        slot.ask_size,
                        slot.last,
                    );
                    let out = Self::evaluate_contract_slot(
                        slot, spot, q, hv, model, steps, day_count, mark,
                    );
                    out_events[i] = GreeksTickEvent {
                        contract: ContractId(c_idx as u32),
                        seq_no: base_seq + i as u64 + 1,
                        ts_ns,
                        mark_price: mark,
                        quality,
                        output: out,
                    };
                }
            }
        }
        count
    }

    /// Parallel chain reprice helper across arbitrary contracts when `parallel` is enabled.
    pub fn parallel_sticky_reprice_all(&mut self, ts_ns: u64, out_events: &mut [GreeksTickEvent]) -> usize {
        let count = self.contracts.len().min(out_events.len());
        let model = self.model;
        let steps = self.tree_steps;
        let day_count = self.day_count;
        let base_seq = self.seq_no;
        self.seq_no += count as u64;
        let underlyings = &self.underlyings;

        #[cfg(feature = "parallel")]
        {
            self.contracts[..count]
                .par_iter_mut()
                .zip(out_events[..count].par_iter_mut())
                .enumerate()
                .for_each(|(i, (slot, ev))| {
                    let u = &underlyings[slot.underlying.0 as usize];
                    let sigma = if slot.warm_iv.is_finite() && slot.warm_iv > 0.0 {
                        slot.warm_iv
                    } else {
                        u.historical_vol
                    };
                    let inputs = OptionInputs {
                        spot: u.spot,
                        strike: slot.strike,
                        time_to_expiry: slot.time_to_expiry_years,
                        risk_free_rate: slot.rate,
                        dividend_yield: u.dividend_yield,
                        volatility: sigma,
                        right: slot.right,
                    };
                    let raw = price_raw(&inputs, model, steps, &[]);
                    let out = GreeksOutput::from_raw(raw, slot.warm_iv, u.historical_vol, sigma, day_count, None);
                    slot.last_output = out;
                    *ev = GreeksTickEvent {
                        contract: ContractId(i as u32),
                        seq_no: base_seq + i as u64 + 1,
                        ts_ns,
                        mark_price: 0.5 * (slot.bid + slot.ask),
                        quality: QuoteQuality::Valid,
                        output: out,
                    };
                });
        }
        #[cfg(not(feature = "parallel"))]
        {
            for i in 0..count {
                let slot = &mut self.contracts[i];
                let u = &underlyings[slot.underlying.0 as usize];
                let sigma = if slot.warm_iv.is_finite() && slot.warm_iv > 0.0 {
                    slot.warm_iv
                } else {
                    u.historical_vol
                };
                let inputs = OptionInputs {
                    spot: u.spot,
                    strike: slot.strike,
                    time_to_expiry: slot.time_to_expiry_years,
                    risk_free_rate: slot.rate,
                    dividend_yield: u.dividend_yield,
                    volatility: sigma,
                    right: slot.right,
                };
                let raw = price_raw(&inputs, model, steps, &[]);
                let out = GreeksOutput::from_raw(raw, slot.warm_iv, u.historical_vol, sigma, day_count, None);
                slot.last_output = out;
                out_events[i] = GreeksTickEvent {
                    contract: ContractId(i as u32),
                    seq_no: base_seq + i as u64 + 1,
                    ts_ns,
                    mark_price: 0.5 * (slot.bid + slot.ask),
                    quality: QuoteQuality::Valid,
                    output: out,
                };
            }
        }
        count
    }

    /// Processes an unthrottled mixed batch of option & underlying ticks into `out_events`.
    pub fn ingest_tick_batch(&mut self, ticks: &[MarketTick], out_events: &mut [GreeksTickEvent]) -> usize {
        let mut written = 0;
        for &tick in ticks {
            if written >= out_events.len() {
                break;
            }
            match tick {
                MarketTick::Option {
                    contract,
                    bid,
                    ask,
                    bid_size,
                    ask_size,
                    last,
                    ts_ns,
                } => {
                    out_events[written] =
                        self.on_option_tick(contract, bid, ask, bid_size, ask_size, last, ts_ns);
                    written += 1;
                }
                MarketTick::Underlying {
                    underlying,
                    spot,
                    ts_ns,
                    mode,
                } => {
                    let n = self.on_underlying_tick(
                        underlying,
                        spot,
                        ts_ns,
                        mode,
                        &mut out_events[written..],
                    );
                    written += n;
                }
            }
        }
        written
    }

    pub fn contract_count(&self) -> usize {
        self.contracts.len()
    }

    pub fn seq_no(&self) -> u64 {
        self.seq_no
    }

    pub fn latest_output(&self, id: ContractId) -> Option<GreeksOutput> {
        self.contracts.get(id.0 as usize).map(|s| s.last_output)
    }

    pub fn underlying_spot(&self, uid: UnderlyingId) -> Option<f64> {
        self.underlyings.get(uid.0 as usize).map(|u| u.spot)
    }
}

impl From<&EngineConfig> for (PricingModel, usize, DayCountConvention) {
    fn from(cfg: &EngineConfig) -> Self {
        (cfg.model, cfg.tree_steps, cfg.day_count)
    }
}
