using System.Runtime.InteropServices;

namespace GreeksEngine.Native;

internal static unsafe partial class NativeMethods
{
    private const string LibName = "greeks_ffi";

    [LibraryImport(LibName)]
    internal static partial int greeks_compute_single(
        OptionQuoteNative* quote,
        EngineSettingsNative* settings,
        DiscreteDividendNative* divs,
        nuint divCount,
        GreeksOutputNative* output);

    [LibraryImport(LibName)]
    internal static partial int greeks_compute_chain_batch(
        OptionQuoteNative* quotes,
        nuint count,
        EngineSettingsNative* settings,
        RatePointNative* rateCurve,
        nuint rateCount,
        DiscreteDividendNative* divs,
        nuint divCount,
        GreeksOutputNative* outputs);

    [LibraryImport(LibName)]
    internal static partial double greeks_solve_iv(
        double marketPrice,
        double spot,
        double strike,
        double timeToExpiryYears,
        double rate,
        double dividendYield,
        byte right,
        byte model,
        uint treeSteps);

    [LibraryImport(LibName)]
    internal static partial int greeks_fit_svi(
        double* strikes,
        double* ivs,
        nuint count,
        double forward,
        double timeToExpiryYears,
        SviParamsNative* output);

    [LibraryImport(LibName)]
    internal static partial nint greeks_chain_book_new(
        byte model,
        uint treeSteps,
        byte dayCount,
        byte markPolicy);

    [LibraryImport(LibName)]
    internal static partial void greeks_chain_book_free(nint handle);

    [LibraryImport(LibName)]
    internal static partial uint greeks_chain_book_register_underlying(
        nint handle,
        double initialSpot,
        double dividendYield,
        double historicalVolatility);

    [LibraryImport(LibName)]
    internal static partial uint greeks_chain_book_register_contract(
        nint handle,
        uint underlyingId,
        double strike,
        double timeToExpiryYears,
        byte right,
        double riskFreeRate);

    [LibraryImport(LibName)]
    internal static partial int greeks_chain_book_on_option_tick(
        nint handle,
        uint contractId,
        double bid,
        double ask,
        double bidSize,
        double askSize,
        double last,
        ulong tsNs,
        TickEventNative* outEvent);

    [LibraryImport(LibName)]
    internal static partial int greeks_chain_book_on_underlying_tick(
        nint handle,
        uint underlyingId,
        double spot,
        ulong tsNs,
        byte spotMode,
        TickEventNative* outEvents,
        nuint maxEvents);

    [LibraryImport(LibName)]
    internal static partial int greeks_chain_book_ingest_batch(
        nint handle,
        MarketTickNative* ticks,
        nuint tickCount,
        TickEventNative* outEvents,
        nuint maxEvents);
}

/// <summary>
/// High-level, zero-copy .NET 8 wrapper over <c>libgreeks_ffi</c> for OMS chain valuation and SVI fitting.
/// </summary>
/// <remarks>
/// <para>
/// Designed for desktop WPF / Activ Financial OMS pipelines:
/// </para>
/// <code>
/// // 1. On startup: allocate one NativeChainBook and register contracts -> integer handles.
/// using var book = new NativeChainBook(PricingModel.BlackScholesMerton, 101, DayCountConvention.Act365, MarkPricePolicy.Microprice);
/// uint spyId = book.RegisterUnderlying(520.0, 0.013, 0.16);
/// uint callId = book.RegisterContract(spyId, 525.0, 30.0 / 365.0, OptionRight.Call, 0.045);
///
/// // 2. On Activ feed thread (zero GC allocations): pin stack/pooled Span&lt;TickEventNative&gt; and ingest ticks.
/// if (book.OnOptionTick(callId, bid, ask, bidSz, askSz, last, tsNs, out TickEventNative evt))
/// {
///     // Copy evt into a lock-free ring buffer / snapshot row and notify WPF UI at 30-60 Hz via Dispatcher.
/// }
/// </code>
/// </remarks>
public static class GreeksEngineClient
{
    /// <summary>
    /// Evaluates a single option quote against flat rate settings and optional discrete dividends.
    /// </summary>
    public static unsafe GreeksOutputNative ComputeSingle(
        in OptionQuoteNative quote,
        in EngineSettingsNative settings,
        ReadOnlySpan<DiscreteDividendNative> dividends = default)
    {
        GreeksOutputNative output = default;
        fixed (OptionQuoteNative* pQuote = &quote)
        fixed (EngineSettingsNative* pSettings = &settings)
        fixed (DiscreteDividendNative* pDivs = dividends)
        {
            int rc = NativeMethods.greeks_compute_single(
                pQuote,
                pSettings,
                pDivs,
                (nuint)dividends.Length,
                &output);
            if (rc != 0)
            {
                throw new InvalidOperationException($"greeks_compute_single failed with code {rc}.");
            }
        }
        return output;
    }

    /// <summary>
    /// Evaluates a full option chain batch in-place without managed copies, using Rayon parallelism inside Rust.
    /// </summary>
    public static unsafe void ComputeChain(
        ReadOnlySpan<OptionQuoteNative> quotes,
        in EngineSettingsNative settings,
        Span<GreeksOutputNative> outputs,
        ReadOnlySpan<RatePointNative> rateCurve = default,
        ReadOnlySpan<DiscreteDividendNative> dividends = default)
    {
        if (outputs.Length < quotes.Length)
        {
            throw new ArgumentException("Output span length must be at least quotes.Length.", nameof(outputs));
        }
        if (quotes.IsEmpty)
        {
            return;
        }

        fixed (OptionQuoteNative* pQuotes = quotes)
        fixed (EngineSettingsNative* pSettings = &settings)
        fixed (RatePointNative* pRates = rateCurve)
        fixed (DiscreteDividendNative* pDivs = dividends)
        fixed (GreeksOutputNative* pOut = outputs)
        {
            int rc = NativeMethods.greeks_compute_chain_batch(
                pQuotes,
                (nuint)quotes.Length,
                pSettings,
                pRates,
                (nuint)rateCurve.Length,
                pDivs,
                (nuint)dividends.Length,
                pOut);
            if (rc != 0)
            {
                throw new InvalidOperationException($"greeks_compute_chain_batch failed with code {rc}.");
            }
        }
    }

    /// <summary>
    /// Solves model-consistent implied volatility directly (returns <see cref="double.NaN"/> on arbitrage or invalid inputs).
    /// </summary>
    public static double SolveImpliedVolatility(
        double marketPrice,
        double spot,
        double strike,
        double timeToExpiryYears,
        double rate,
        double dividendYield,
        OptionRight right,
        PricingModel model = PricingModel.BlackScholesMerton,
        uint treeSteps = 101)
    {
        return NativeMethods.greeks_solve_iv(
            marketPrice,
            spot,
            strike,
            timeToExpiryYears,
            rate,
            dividendYield,
            (byte)right,
            (byte)model,
            treeSteps);
    }

    /// <summary>
    /// Fits Gatheral raw SVI parameters to a slice of strikes and implied volatilities.
    /// </summary>
    public static unsafe bool TryFitSvi(
        ReadOnlySpan<double> strikes,
        ReadOnlySpan<double> impliedVols,
        double forward,
        double timeToExpiryYears,
        out SviParamsNative result)
    {
        if (strikes.Length != impliedVols.Length)
        {
            throw new ArgumentException("Strikes and impliedVols spans must have identical length.");
        }
        if (strikes.Length < 3)
        {
            result = default;
            return false;
        }

        fixed (double* pStrikes = strikes)
        fixed (double* pIvs = impliedVols)
        fixed (SviParamsNative* pOut = &result)
        {
            int rc = NativeMethods.greeks_fit_svi(
                pStrikes,
                pIvs,
                (nuint)strikes.Length,
                forward,
                timeToExpiryYears,
                pOut);
            return rc == 0;
        }
    }
}

/// <summary>
/// SafeHandle-managed wrapper around the stateful, zero-allocation Rust <c>ChainBook</c> streaming engine.
/// </summary>
/// <remarks>
/// Threading: a <see cref="NativeChainBook"/> instance is intended to be driven from a single market-data
/// feed thread (such as an Activ Financial <c>ContentGatewayClient</c> callback thread) with caller-owned
/// <see cref="Span{TickEventNative}"/> buffers so tick bursts incur zero GC allocations.
/// </remarks>
public sealed class NativeChainBook : SafeHandle
{
    public const uint InvalidHandleId = uint.MaxValue;

    public NativeChainBook(
        PricingModel model = PricingModel.BlackScholesMerton,
        uint treeSteps = 101,
        DayCountConvention dayCount = DayCountConvention.Act365,
        MarkPricePolicy markPolicy = MarkPricePolicy.Microprice)
        : base(IntPtr.Zero, ownsHandle: true)
    {
        nint ptr = NativeMethods.greeks_chain_book_new(
            (byte)model,
            treeSteps,
            (byte)dayCount,
            (byte)markPolicy);
        if (ptr == IntPtr.Zero)
        {
            throw new OutOfMemoryException("Failed to allocate native GreeksChainBookHandle.");
        }
        SetHandle(ptr);
    }

    public override bool IsInvalid => handle == IntPtr.Zero;

    protected override bool ReleaseHandle()
    {
        NativeMethods.greeks_chain_book_free(handle);
        return true;
    }

    /// <summary>Registers an underlying asset and returns its integer handle.</summary>
    public uint RegisterUnderlying(double initialSpot, double dividendYield, double historicalVolatility)
    {
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            uint id = NativeMethods.greeks_chain_book_register_underlying(
                DangerousGetHandle(),
                initialSpot,
                dividendYield,
                historicalVolatility);
            if (id == InvalidHandleId)
            {
                throw new InvalidOperationException("Failed to register underlying on NativeChainBook.");
            }
            return id;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    /// <summary>Registers an option contract under an existing underlying and returns its contract handle.</summary>
    public uint RegisterContract(
        uint underlyingId,
        double strike,
        double timeToExpiryYears,
        OptionRight right,
        double riskFreeRate)
    {
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            uint id = NativeMethods.greeks_chain_book_register_contract(
                DangerousGetHandle(),
                underlyingId,
                strike,
                timeToExpiryYears,
                (byte)right,
                riskFreeRate);
            if (id == InvalidHandleId)
            {
                throw new InvalidOperationException("Failed to register contract on NativeChainBook.");
            }
            return id;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    /// <summary>
    /// Hot-path single option quote tick callback (zero heap allocations).
    /// </summary>
    public unsafe bool OnOptionTick(
        uint contractId,
        double bid,
        double ask,
        double bidSize,
        double askSize,
        double last,
        ulong tsNs,
        out TickEventNative outEvent)
    {
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            fixed (TickEventNative* pOut = &outEvent)
            {
                int rc = NativeMethods.greeks_chain_book_on_option_tick(
                    DangerousGetHandle(),
                    contractId,
                    bid,
                    ask,
                    bidSize,
                    askSize,
                    last,
                    tsNs,
                    pOut);
                return rc == 0;
            }
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    /// <summary>
    /// Hot-path underlying spot update across all registered contracts of <paramref name="underlyingId"/>.
    /// Returns the number of events written into <paramref name="outEvents"/>.
    /// </summary>
    public unsafe int OnUnderlyingTick(
        uint underlyingId,
        double spot,
        ulong tsNs,
        SpotTickMode spotMode,
        Span<TickEventNative> outEvents)
    {
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            fixed (TickEventNative* pOut = outEvents)
            {
                int count = NativeMethods.greeks_chain_book_on_underlying_tick(
                    DangerousGetHandle(),
                    underlyingId,
                    spot,
                    tsNs,
                    (byte)spotMode,
                    pOut,
                    (nuint)outEvents.Length);
                if (count < 0)
                {
                    throw new InvalidOperationException($"greeks_chain_book_on_underlying_tick failed with code {count}.");
                }
                return count;
            }
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    /// <summary>
    /// Ingests a mixed batch of option and underlying ticks into caller-owned <paramref name="outEvents"/>.
    /// Returns the number of events written.
    /// </summary>
    public unsafe int IngestBatch(
        ReadOnlySpan<MarketTickNative> ticks,
        Span<TickEventNative> outEvents)
    {
        if (ticks.IsEmpty)
        {
            return 0;
        }

        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            fixed (MarketTickNative* pTicks = ticks)
            fixed (TickEventNative* pOut = outEvents)
            {
                int count = NativeMethods.greeks_chain_book_ingest_batch(
                    DangerousGetHandle(),
                    pTicks,
                    (nuint)ticks.Length,
                    pOut,
                    (nuint)outEvents.Length);
                if (count < 0)
                {
                    throw new InvalidOperationException($"greeks_chain_book_ingest_batch failed with code {count}.");
                }
                return count;
            }
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }
}
