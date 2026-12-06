"""Zero-dependency ctypes bindings for options-greeks-engine (libgreeks_ffi)."""

from __future__ import annotations

import ctypes
import ctypes.util
import math
import os
import sys
from enum import IntEnum
from pathlib import Path
from typing import Iterable, Sequence

__all__ = [
    "INVALID_HANDLE",
    "OptionRight",
    "PricingModel",
    "VolatilitySource",
    "ImpliedVolMode",
    "DayCountConvention",
    "ResultStatus",
    "MarkPricePolicy",
    "QuoteQuality",
    "SpotTickMode",
    "MarketTickKind",
    "GreeksOptionQuoteC",
    "GreeksEngineSettingsC",
    "GreeksRatePointC",
    "GreeksDiscreteDividendC",
    "GreeksOutputC",
    "GreeksMarketTickC",
    "GreeksTickEventC",
    "GreeksSviParamsC",
    "compute_single",
    "compute_chain",
    "solve_iv",
    "fit_svi",
    "ChainBook",
    "load_library",
]

INVALID_HANDLE = 0xFFFFFFFF


class OptionRight(IntEnum):
    CALL = 0
    PUT = 1


class PricingModel(IntEnum):
    BLACK_SCHOLES_MERTON = 0
    COX_ROSS_RUBINSTEIN = 1
    LEISEN_REIMER = 2
    BJERKSUND_STENSLAND_2002 = 3


class VolatilitySource(IntEnum):
    IMPLIED = 0
    HISTORICAL = 1
    INPUT_OVERRIDE = 2


class ImpliedVolMode(IntEnum):
    PRECISE = 0
    LEGACY_GRID_DISPLAY_ONLY = 1
    LEGACY_GRID_STRICT = 2


class DayCountConvention(IntEnum):
    ACT365 = 0
    ACT252 = 1
    INTRADAY_MARKET_MINUTES = 2


class ResultStatus(IntEnum):
    OK = 0
    AT_EXPIRY = 1
    AT_EXPIRY_PINNED = 2
    ZERO_VOL_DETERMINISTIC = 3
    FALLBACK_TO_HISTORICAL = 4
    ARBITRAGE_VIOLATION = 5
    NOT_CONVERGED = 6
    INVALID_INPUT = 7


class MarkPricePolicy(IntEnum):
    MID = 0
    MICROPRICE = 1
    WEIGHTED_MID = 2
    LAST = 3


class QuoteQuality(IntEnum):
    VALID = 0
    CROSSED_OR_LOCKED = 1
    ONE_SIDED_ZERO_BID = 2
    WIDE_SPREAD_STALE = 3
    INVALID_QUOTE = 4


class SpotTickMode(IntEnum):
    STICKY_VOL_FAST_REPRICE = 0
    EXACT_WARM_REINVERT = 1


class MarketTickKind(IntEnum):
    OPTION = 0
    UNDERLYING = 1


class GreeksOptionQuoteC(ctypes.Structure):
    _fields_ = [
        ("spot", ctypes.c_double),
        ("strike", ctypes.c_double),
        ("time_to_expiry_years", ctypes.c_double),
        ("market_price", ctypes.c_double),
        ("bid", ctypes.c_double),
        ("ask", ctypes.c_double),
        ("right", ctypes.c_uint8),
        ("_pad", ctypes.c_uint8 * 7),
    ]


class GreeksEngineSettingsC(ctypes.Structure):
    _fields_ = [
        ("risk_free_rate", ctypes.c_double),
        ("dividend_yield", ctypes.c_double),
        ("historical_volatility", ctypes.c_double),
        ("override_volatility", ctypes.c_double),
        ("tree_steps", ctypes.c_uint32),
        ("model", ctypes.c_uint8),
        ("vol_source", ctypes.c_uint8),
        ("implied_vol_mode", ctypes.c_uint8),
        ("day_count", ctypes.c_uint8),
    ]

    @classmethod
    def default(
        cls,
        risk_free_rate: float = 0.05,
        dividend_yield: float = 0.0,
        historical_volatility: float = 0.25,
        override_volatility: float = math.nan,
        tree_steps: int = 101,
        model: int = PricingModel.BLACK_SCHOLES_MERTON,
        vol_source: int = VolatilitySource.IMPLIED,
        implied_vol_mode: int = ImpliedVolMode.PRECISE,
        day_count: int = DayCountConvention.ACT365,
    ) -> "GreeksEngineSettingsC":
        return cls(
            risk_free_rate=risk_free_rate,
            dividend_yield=dividend_yield,
            historical_volatility=historical_volatility,
            override_volatility=override_volatility,
            tree_steps=tree_steps,
            model=int(model),
            vol_source=int(vol_source),
            implied_vol_mode=int(implied_vol_mode),
            day_count=int(day_count),
        )


class GreeksRatePointC(ctypes.Structure):
    _fields_ = [
        ("tenor_years", ctypes.c_double),
        ("rate", ctypes.c_double),
    ]


class GreeksDiscreteDividendC(ctypes.Structure):
    _fields_ = [
        ("time_years", ctypes.c_double),
        ("amount", ctypes.c_double),
    ]


class GreeksOutputC(ctypes.Structure):
    _fields_ = [
        ("theoretical_price", ctypes.c_double),
        ("implied_volatility", ctypes.c_double),
        ("historical_volatility", ctypes.c_double),
        ("volatility_used", ctypes.c_double),
        ("delta", ctypes.c_double),
        ("gamma", ctypes.c_double),
        ("theta", ctypes.c_double),
        ("vega", ctypes.c_double),
        ("rho", ctypes.c_double),
        ("vanna", ctypes.c_double),
        ("volga", ctypes.c_double),
        ("charm", ctypes.c_double),
        ("speed", ctypes.c_double),
        ("zomma", ctypes.c_double),
        ("color", ctypes.c_double),
        ("early_exercise_optimal", ctypes.c_uint8),
        ("status", ctypes.c_uint8),
        ("_pad", ctypes.c_uint8 * 6),
    ]


class GreeksMarketTickC(ctypes.Structure):
    _fields_ = [
        ("tick_kind", ctypes.c_uint8),
        ("spot_mode", ctypes.c_uint8),
        ("_pad", ctypes.c_uint8 * 2),
        ("handle_id", ctypes.c_uint32),
        ("ts_ns", ctypes.c_uint64),
        ("f0", ctypes.c_double),
        ("f1", ctypes.c_double),
        ("f2", ctypes.c_double),
        ("f3", ctypes.c_double),
        ("f4", ctypes.c_double),
    ]

    @classmethod
    def option(
        cls,
        contract_id: int,
        bid: float,
        ask: float,
        bid_size: float,
        ask_size: float,
        last: float,
        ts_ns: int,
    ) -> "GreeksMarketTickC":
        return cls(
            tick_kind=MarketTickKind.OPTION,
            spot_mode=SpotTickMode.STICKY_VOL_FAST_REPRICE,
            handle_id=contract_id,
            ts_ns=ts_ns,
            f0=bid,
            f1=ask,
            f2=bid_size,
            f3=ask_size,
            f4=last,
        )

    @classmethod
    def underlying(
        cls,
        underlying_id: int,
        spot: float,
        ts_ns: int,
        spot_mode: int = SpotTickMode.STICKY_VOL_FAST_REPRICE,
    ) -> "GreeksMarketTickC":
        return cls(
            tick_kind=MarketTickKind.UNDERLYING,
            spot_mode=int(spot_mode),
            handle_id=underlying_id,
            ts_ns=ts_ns,
            f0=spot,
            f1=0.0,
            f2=0.0,
            f3=0.0,
            f4=0.0,
        )


class GreeksTickEventC(ctypes.Structure):
    _fields_ = [
        ("contract_id", ctypes.c_uint32),
        ("quality", ctypes.c_uint8),
        ("_pad", ctypes.c_uint8 * 3),
        ("seq_no", ctypes.c_uint64),
        ("ts_ns", ctypes.c_uint64),
        ("mark_price", ctypes.c_double),
        ("output", GreeksOutputC),
    ]


class GreeksSviParamsC(ctypes.Structure):
    _fields_ = [
        ("a", ctypes.c_double),
        ("b", ctypes.c_double),
        ("rho", ctypes.c_double),
        ("m", ctypes.c_double),
        ("sigma", ctypes.c_double),
        ("rmse_vol", ctypes.c_double),
        ("min_durrleman_g", ctypes.c_double),
        ("butterfly_arbitrage_free", ctypes.c_uint8),
        ("converged", ctypes.c_uint8),
        ("_pad", ctypes.c_uint8 * 6),
    ]


class GreeksEntitlementPolicyC(ctypes.Structure):
    _fields_ = [
        ("capability_mask", ctypes.c_uint32),
        ("max_legs", ctypes.c_uint16),
        ("tier", ctypes.c_uint8),
        ("_pad0", ctypes.c_uint8),
    ]


def _default_lib_filename() -> str:
    if sys.platform == "win32":
        return "greeks_ffi.dll"
    if sys.platform == "darwin":
        return "libgreeks_ffi.dylib"
    return "libgreeks_ffi.so"


def _find_library_path(explicit_path: str | os.PathLike[str] | None = None) -> str:
    if explicit_path is not None:
        return os.fspath(explicit_path)

    env_path = os.environ.get("GREEKS_FFI_PATH")
    if env_path:
        return env_path

    lib_name = _default_lib_filename()
    repo_root = Path(__file__).resolve().parents[2]
    candidates = [
        Path(__file__).resolve().parent / lib_name,
        repo_root / "target" / "release" / lib_name,
        repo_root / "target" / "debug" / lib_name,
    ]
    for candidate in candidates:
        if candidate.is_file():
            return str(candidate)

    found = ctypes.util.find_library("greeks_ffi")
    if found:
        return found

    raise FileNotFoundError(
        f"Unable to locate {lib_name}. Build with `cargo build --release -p greeks-ffi` "
        "or set GREEKS_FFI_PATH."
    )


def _configure_library(lib: ctypes.CDLL) -> ctypes.CDLL:
    lib.greeks_compute_single.argtypes = [
        ctypes.POINTER(GreeksOptionQuoteC),
        ctypes.POINTER(GreeksEngineSettingsC),
        ctypes.POINTER(GreeksDiscreteDividendC),
        ctypes.c_size_t,
        ctypes.POINTER(GreeksOutputC),
    ]
    lib.greeks_compute_single.restype = ctypes.c_int32

    lib.greeks_compute_chain_batch.argtypes = [
        ctypes.POINTER(GreeksOptionQuoteC),
        ctypes.c_size_t,
        ctypes.POINTER(GreeksEngineSettingsC),
        ctypes.POINTER(GreeksRatePointC),
        ctypes.c_size_t,
        ctypes.POINTER(GreeksDiscreteDividendC),
        ctypes.c_size_t,
        ctypes.POINTER(GreeksOutputC),
    ]
    lib.greeks_compute_chain_batch.restype = ctypes.c_int32

    lib.greeks_solve_iv.argtypes = [
        ctypes.c_double,
        ctypes.c_double,
        ctypes.c_double,
        ctypes.c_double,
        ctypes.c_double,
        ctypes.c_double,
        ctypes.c_uint8,
        ctypes.c_uint8,
        ctypes.c_uint32,
    ]
    lib.greeks_solve_iv.restype = ctypes.c_double

    lib.greeks_fit_svi.argtypes = [
        ctypes.POINTER(ctypes.c_double),
        ctypes.POINTER(ctypes.c_double),
        ctypes.c_size_t,
        ctypes.c_double,
        ctypes.c_double,
        ctypes.POINTER(GreeksSviParamsC),
    ]
    lib.greeks_fit_svi.restype = ctypes.c_int32

    lib.greeks_chain_book_new.argtypes = [
        ctypes.c_uint8,
        ctypes.c_uint32,
        ctypes.c_uint8,
        ctypes.c_uint8,
    ]
    lib.greeks_chain_book_new.restype = ctypes.c_void_p

    lib.greeks_chain_book_free.argtypes = [ctypes.c_void_p]
    lib.greeks_chain_book_free.restype = None

    lib.greeks_chain_book_register_underlying.argtypes = [
        ctypes.c_void_p,
        ctypes.c_double,
        ctypes.c_double,
        ctypes.c_double,
    ]
    lib.greeks_chain_book_register_underlying.restype = ctypes.c_uint32

    lib.greeks_chain_book_register_contract.argtypes = [
        ctypes.c_void_p,
        ctypes.c_uint32,
        ctypes.c_double,
        ctypes.c_double,
        ctypes.c_uint8,
        ctypes.c_double,
    ]
    lib.greeks_chain_book_register_contract.restype = ctypes.c_uint32

    lib.greeks_chain_book_on_option_tick.argtypes = [
        ctypes.c_void_p,
        ctypes.c_uint32,
        ctypes.c_double,
        ctypes.c_double,
        ctypes.c_double,
        ctypes.c_double,
        ctypes.c_double,
        ctypes.c_uint64,
        ctypes.POINTER(GreeksTickEventC),
    ]
    lib.greeks_chain_book_on_option_tick.restype = ctypes.c_int32

    lib.greeks_chain_book_on_underlying_tick.argtypes = [
        ctypes.c_void_p,
        ctypes.c_uint32,
        ctypes.c_double,
        ctypes.c_uint64,
        ctypes.c_uint8,
        ctypes.POINTER(GreeksTickEventC),
        ctypes.c_size_t,
    ]
    lib.greeks_chain_book_on_underlying_tick.restype = ctypes.c_int32

    lib.greeks_chain_book_ingest_batch.argtypes = [
        ctypes.c_void_p,
        ctypes.POINTER(GreeksMarketTickC),
        ctypes.c_size_t,
        ctypes.POINTER(GreeksTickEventC),
        ctypes.c_size_t,
    ]
    lib.greeks_chain_book_ingest_batch.restype = ctypes.c_int32

    lib.greeks_policy_preset.argtypes = [ctypes.c_uint8]
    lib.greeks_policy_preset.restype = GreeksEntitlementPolicyC

    lib.greeks_compute_single_with_policy.argtypes = [
        ctypes.POINTER(GreeksOptionQuoteC),
        ctypes.POINTER(GreeksEngineSettingsC),
        ctypes.POINTER(GreeksDiscreteDividendC),
        ctypes.c_size_t,
        ctypes.POINTER(GreeksEntitlementPolicyC),
        ctypes.POINTER(GreeksOutputC),
    ]
    lib.greeks_compute_single_with_policy.restype = ctypes.c_int32

    return lib


_LIB: ctypes.CDLL | None = None


def load_library(path: str | os.PathLike[str] | None = None) -> ctypes.CDLL:
    global _LIB
    if path is None and _LIB is not None:
        return _LIB
    lib_path = _find_library_path(path)
    lib = _configure_library(ctypes.CDLL(lib_path))
    if path is None:
        _LIB = lib
    return lib


def _to_c_array(items: Sequence | ctypes.Array | None, c_type: type[ctypes.Structure]):
    if items is None:
        return None, 0
    if isinstance(items, ctypes.Array) and items._type_ is c_type:
        return items, len(items)
    seq = list(items)
    n = len(seq)
    if n == 0:
        return None, 0
    arr = (c_type * n)(*seq)
    return arr, n


def compute_single(
    quote: GreeksOptionQuoteC,
    settings: GreeksEngineSettingsC,
    dividends: Sequence[GreeksDiscreteDividendC] | ctypes.Array | None = None,
) -> GreeksOutputC:
    lib = load_library()
    div_arr, div_count = _to_c_array(dividends, GreeksDiscreteDividendC)
    out = GreeksOutputC()
    rc = lib.greeks_compute_single(
        ctypes.byref(quote),
        ctypes.byref(settings),
        div_arr,
        div_count,
        ctypes.byref(out),
    )
    if rc != 0:
        raise RuntimeError(f"greeks_compute_single failed with code {rc}")
    return out


def policy_preset(tier: int) -> GreeksEntitlementPolicyC:
    lib = load_library()
    return lib.greeks_policy_preset(int(tier))


def compute_single_with_policy(
    quote: GreeksOptionQuoteC,
    settings: GreeksEngineSettingsC,
    policy: GreeksEntitlementPolicyC,
    dividends: Sequence[GreeksDiscreteDividendC] | ctypes.Array = (),
) -> tuple[int, GreeksOutputC]:
    lib = load_library()
    div_arr, div_count = _to_c_array(dividends, GreeksDiscreteDividendC)
    out = GreeksOutputC()
    rc = lib.greeks_compute_single_with_policy(
        ctypes.byref(quote),
        ctypes.byref(settings),
        div_arr,
        div_count,
        ctypes.byref(policy),
        ctypes.byref(out),
    )
    return rc, out


def compute_chain(
    quotes: Sequence[GreeksOptionQuoteC] | ctypes.Array,
    settings: GreeksEngineSettingsC,
    rate_curve: Sequence[GreeksRatePointC] | ctypes.Array | None = None,
    dividends: Sequence[GreeksDiscreteDividendC] | ctypes.Array | None = None,
    out_buffer: ctypes.Array | None = None,
) -> ctypes.Array:
    lib = load_library()
    q_arr, count = _to_c_array(quotes, GreeksOptionQuoteC)
    if count == 0:
        return (GreeksOutputC * 0)()

    if out_buffer is None:
        out_arr = (GreeksOutputC * count)()
    else:
        if len(out_buffer) < count:
            raise ValueError("out_buffer length must be >= len(quotes)")
        out_arr = out_buffer

    rate_arr, rate_count = _to_c_array(rate_curve, GreeksRatePointC)
    div_arr, div_count = _to_c_array(dividends, GreeksDiscreteDividendC)

    rc = lib.greeks_compute_chain_batch(
        q_arr,
        count,
        ctypes.byref(settings),
        rate_arr,
        rate_count,
        div_arr,
        div_count,
        out_arr,
    )
    if rc != 0:
        raise RuntimeError(f"greeks_compute_chain_batch failed with code {rc}")
    return out_arr


def solve_iv(
    market_price: float,
    spot: float,
    strike: float,
    time_to_expiry_years: float,
    rate: float,
    dividend_yield: float = 0.0,
    right: int = OptionRight.CALL,
    model: int = PricingModel.BLACK_SCHOLES_MERTON,
    tree_steps: int = 101,
) -> float:
    lib = load_library()
    return float(
        lib.greeks_solve_iv(
            market_price,
            spot,
            strike,
            time_to_expiry_years,
            rate,
            dividend_yield,
            int(right),
            int(model),
            int(tree_steps),
        )
    )


def fit_svi(
    strikes: Sequence[float] | ctypes.Array,
    ivs: Sequence[float] | ctypes.Array,
    forward: float,
    time_to_expiry_years: float,
) -> GreeksSviParamsC:
    lib = load_library()
    if len(strikes) != len(ivs):
        raise ValueError("strikes and ivs must have the same length")
    count = len(strikes)
    if count < 3:
        raise ValueError("At least 3 strikes are required for SVI calibration")

    k_arr = (
        strikes
        if isinstance(strikes, ctypes.Array) and strikes._type_ is ctypes.c_double
        else (ctypes.c_double * count)(*strikes)
    )
    iv_arr = (
        ivs
        if isinstance(ivs, ctypes.Array) and ivs._type_ is ctypes.c_double
        else (ctypes.c_double * count)(*ivs)
    )
    out = GreeksSviParamsC()
    rc = lib.greeks_fit_svi(
        k_arr,
        iv_arr,
        count,
        forward,
        time_to_expiry_years,
        ctypes.byref(out),
    )
    if rc != 0:
        raise RuntimeError(f"greeks_fit_svi failed with code {rc}")
    return out


class ChainBook:
    """Stateful streaming ChainBook wrapper with zero-copy batch ingestion support."""

    def __init__(
        self,
        model: int = PricingModel.BLACK_SCHOLES_MERTON,
        tree_steps: int = 101,
        day_count: int = DayCountConvention.ACT365,
        mark_policy: int = MarkPricePolicy.MICROPRICE,
    ) -> None:
        self._lib = load_library()
        self._handle: int | None = self._lib.greeks_chain_book_new(
            int(model),
            int(tree_steps),
            int(day_count),
            int(mark_policy),
        )
        if not self._handle:
            raise MemoryError("greeks_chain_book_new returned NULL")

    def close(self) -> None:
        if getattr(self, "_handle", None):
            self._lib.greeks_chain_book_free(self._handle)
            self._handle = None

    def __del__(self) -> None:
        self.close()

    def __enter__(self) -> "ChainBook":
        return self

    def __exit__(self, *_exc: object) -> None:
        self.close()

    def _require_handle(self) -> int:
        if not self._handle:
            raise RuntimeError("ChainBook handle is closed")
        return self._handle

    def register_underlying(
        self,
        initial_spot: float,
        dividend_yield: float = 0.0,
        historical_volatility: float = 0.25,
    ) -> int:
        uid = int(
            self._lib.greeks_chain_book_register_underlying(
                self._require_handle(),
                initial_spot,
                dividend_yield,
                historical_volatility,
            )
        )
        if uid == INVALID_HANDLE:
            raise RuntimeError("Failed to register underlying on ChainBook")
        return uid

    def register_contract(
        self,
        underlying_id: int,
        strike: float,
        time_to_expiry_years: float,
        right: int,
        risk_free_rate: float,
    ) -> int:
        cid = int(
            self._lib.greeks_chain_book_register_contract(
                self._require_handle(),
                underlying_id,
                strike,
                time_to_expiry_years,
                int(right),
                risk_free_rate,
            )
        )
        if cid == INVALID_HANDLE:
            raise RuntimeError("Failed to register contract on ChainBook")
        return cid

    def on_option_tick(
        self,
        contract_id: int,
        bid: float,
        ask: float,
        bid_size: float,
        ask_size: float,
        last: float,
        ts_ns: int,
        out_event: GreeksTickEventC | None = None,
    ) -> GreeksTickEventC:
        evt = out_event if out_event is not None else GreeksTickEventC()
        rc = self._lib.greeks_chain_book_on_option_tick(
            self._require_handle(),
            contract_id,
            bid,
            ask,
            bid_size,
            ask_size,
            last,
            ts_ns,
            ctypes.byref(evt),
        )
        if rc != 0:
            raise RuntimeError(f"greeks_chain_book_on_option_tick failed with code {rc}")
        return evt

    def on_underlying_tick(
        self,
        underlying_id: int,
        spot: float,
        ts_ns: int,
        spot_mode: int = SpotTickMode.STICKY_VOL_FAST_REPRICE,
        out_events: ctypes.Array | None = None,
        max_events: int = 1024,
    ) -> tuple[int, ctypes.Array]:
        buf = out_events if out_events is not None else (GreeksTickEventC * max_events)()
        n = int(
            self._lib.greeks_chain_book_on_underlying_tick(
                self._require_handle(),
                underlying_id,
                spot,
                ts_ns,
                int(spot_mode),
                buf,
                len(buf),
            )
        )
        if n < 0:
            raise RuntimeError(f"greeks_chain_book_on_underlying_tick failed with code {n}")
        return n, buf

    def ingest_batch(
        self,
        ticks: Sequence[GreeksMarketTickC] | ctypes.Array,
        out_events: ctypes.Array | None = None,
        max_events: int | None = None,
    ) -> tuple[int, ctypes.Array]:
        tick_arr, tick_count = _to_c_array(ticks, GreeksMarketTickC)
        if tick_count == 0:
            buf = out_events if out_events is not None else (GreeksTickEventC * 0)()
            return 0, buf

        if out_events is None:
            cap = max_events if max_events is not None else tick_count
            buf = (GreeksTickEventC * cap)()
        else:
            buf = out_events

        n = int(
            self._lib.greeks_chain_book_ingest_batch(
                self._require_handle(),
                tick_arr,
                tick_count,
                buf,
                len(buf),
            )
        )
        if n < 0:
            raise RuntimeError(f"greeks_chain_book_ingest_batch failed with code {n}")
        return n, buf
