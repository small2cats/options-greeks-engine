using System.Runtime.InteropServices;

namespace GreeksEngine.Native;

/// <summary>Exercise direction (<c>OptionRight</c> in <c>greeks_engine.h</c>).</summary>
public enum OptionRight : byte
{
    Call = 0,
    Put = 1,
}

/// <summary>Theoretical pricing and exercise model (<c>PricingModel</c>).</summary>
public enum PricingModel : byte
{
    BlackScholesMerton = 0,
    CoxRossRubinstein = 1,
    LeisenReimer = 2,
    BjerksundStensland2002 = 3,
}

/// <summary>Volatility source feeding theoretical price and Greeks (<c>VolatilitySource</c>).</summary>
public enum VolatilitySource : byte
{
    Implied = 0,
    Historical = 1,
    InputOverride = 2,
}

/// <summary>Implied volatility reporting / quantization mode (<c>ImpliedVolMode</c>).</summary>
public enum ImpliedVolMode : byte
{
    Precise = 0,
    LegacyGridDisplayOnly = 1,
    LegacyGridStrict = 2,
}

/// <summary>Time-to-expiry and Theta scaling convention (<c>DayCountConvention</c>).</summary>
public enum DayCountConvention : byte
{
    Act365 = 0,
    Act252 = 1,
    IntradayMarketMinutes = 2,
}

/// <summary>Explicit solver and pricing status (<c>ResultStatus</c>).</summary>
public enum ResultStatus : byte
{
    Ok = 0,
    AtExpiry = 1,
    AtExpiryPinned = 2,
    ZeroVolatilityDeterministic = 3,
    FallbackToHistorical = 4,
    ArbitrageViolation = 5,
    NotConverged = 6,
    InvalidInput = 7,
}

/// <summary>Mark price selection policy for streaming <c>ChainBook</c> ticks.</summary>
public enum MarkPricePolicy : byte
{
    Mid = 0,
    Microprice = 1,
    WeightedMid = 2,
    Last = 3,
}

/// <summary>Market quote quality classification emitted on streaming tick events.</summary>
public enum QuoteQuality : byte
{
    Valid = 0,
    CrossedOrLocked = 1,
    OneSidedZeroBid = 2,
    WideSpreadStale = 3,
    InvalidQuote = 4,
}

/// <summary>Repricing strategy when an underlying spot tick arrives.</summary>
public enum SpotTickMode : byte
{
    StickyVolFastReprice = 0,
    ExactWarmReinvert = 1,
}

/// <summary>Discriminator for mixed <see cref="MarketTickNative"/> batch ingestion.</summary>
public enum MarketTickKind : byte
{
    Option = 0,
    Underlying = 1,
}

/// <summary>
/// Blittable 56-byte option quote input matching <c>GreeksOptionQuoteC</c>.
/// </summary>
[StructLayout(LayoutKind.Sequential)]
public struct OptionQuoteNative
{
    public double Spot;
    public double Strike;
    public double TimeToExpiryYears;
    public double MarketPrice;
    public double Bid;
    public double Ask;
    public OptionRight Right;
    private byte _pad0;
    private byte _pad1;
    private byte _pad2;
    private byte _pad3;
    private byte _pad4;
    private byte _pad5;
    private byte _pad6;

    public OptionQuoteNative(
        double spot,
        double strike,
        double timeToExpiryYears,
        double marketPrice,
        OptionRight right,
        double bid = double.NaN,
        double ask = double.NaN)
    {
        Spot = spot;
        Strike = strike;
        TimeToExpiryYears = timeToExpiryYears;
        MarketPrice = marketPrice;
        Bid = bid;
        Ask = ask;
        Right = right;
        _pad0 = _pad1 = _pad2 = _pad3 = _pad4 = _pad5 = _pad6 = 0;
    }
}

/// <summary>
/// Blittable 40-byte engine configuration matching <c>GreeksEngineSettingsC</c>.
/// </summary>
[StructLayout(LayoutKind.Sequential)]
public struct EngineSettingsNative
{
    public double RiskFreeRate;
    public double DividendYield;
    public double HistoricalVolatility;
    public double OverrideVolatility;
    public uint TreeSteps;
    public PricingModel Model;
    public VolatilitySource VolSource;
    public ImpliedVolMode ImpliedVolMode;
    public DayCountConvention DayCount;

    public static EngineSettingsNative Default(double riskFreeRate = 0.05, double dividendYield = 0.0) => new()
    {
        RiskFreeRate = riskFreeRate,
        DividendYield = dividendYield,
        HistoricalVolatility = 0.25,
        OverrideVolatility = double.NaN,
        TreeSteps = 101,
        Model = PricingModel.BlackScholesMerton,
        VolSource = VolatilitySource.Implied,
        ImpliedVolMode = ImpliedVolMode.Precise,
        DayCount = DayCountConvention.Act365,
    };
}

/// <summary>
/// Blittable 16-byte interest rate curve vertex matching <c>GreeksRatePointC</c>.
/// </summary>
[StructLayout(LayoutKind.Sequential)]
public struct RatePointNative
{
    public double TenorYears;
    public double Rate;

    public RatePointNative(double tenorYears, double rate)
    {
        TenorYears = tenorYears;
        Rate = rate;
    }
}

/// <summary>
/// Blittable 16-byte scheduled discrete cash dividend matching <c>GreeksDiscreteDividendC</c>.
/// </summary>
[StructLayout(LayoutKind.Sequential)]
public struct DiscreteDividendNative
{
    public double TimeYears;
    public double Amount;

    public DiscreteDividendNative(double timeYears, double amount)
    {
        TimeYears = timeYears;
        Amount = amount;
    }
}

/// <summary>
/// Blittable 128-byte theoretical price, IV, and 11-Greek output matching <c>GreeksOutputC</c>.
/// </summary>
[StructLayout(LayoutKind.Sequential)]
public struct GreeksOutputNative
{
    public double TheoreticalPrice;
    public double ImpliedVolatility;
    public double HistoricalVolatility;
    public double VolatilityUsed;
    public double Delta;
    public double Gamma;
    public double Theta;
    public double Vega;
    public double Rho;
    public double Vanna;
    public double Volga;
    public double Charm;
    public double Speed;
    public double Zomma;
    public double Color;
    public byte EarlyExerciseOptimal;
    public ResultStatus Status;
    private byte _pad0;
    private byte _pad1;
    private byte _pad2;
    private byte _pad3;
    private byte _pad4;
    private byte _pad5;

    public readonly bool IsEarlyExerciseOptimal => EarlyExerciseOptimal != 0;
}

/// <summary>
/// Blittable 56-byte mixed option/underlying feed tick matching <c>GreeksMarketTickC</c>.
/// </summary>
[StructLayout(LayoutKind.Sequential)]
public struct MarketTickNative
{
    public MarketTickKind TickKind;
    public SpotTickMode SpotMode;
    private byte _pad0;
    private byte _pad1;
    public uint HandleId;
    public ulong TsNs;
    public double F0;
    public double F1;
    public double F2;
    public double F3;
    public double F4;

    public static MarketTickNative Option(
        uint contractId,
        double bid,
        double ask,
        double bidSize,
        double askSize,
        double last,
        ulong tsNs) => new()
    {
        TickKind = MarketTickKind.Option,
        SpotMode = SpotTickMode.StickyVolFastReprice,
        HandleId = contractId,
        TsNs = tsNs,
        F0 = bid,
        F1 = ask,
        F2 = bidSize,
        F3 = askSize,
        F4 = last,
    };

    public static MarketTickNative Underlying(
        uint underlyingId,
        double spot,
        ulong tsNs,
        SpotTickMode spotMode = SpotTickMode.StickyVolFastReprice) => new()
    {
        TickKind = MarketTickKind.Underlying,
        SpotMode = spotMode,
        HandleId = underlyingId,
        TsNs = tsNs,
        F0 = spot,
    };
}

/// <summary>
/// Blittable 160-byte streaming tick output event matching <c>GreeksTickEventC</c>.
/// </summary>
[StructLayout(LayoutKind.Sequential)]
public struct TickEventNative
{
    public uint ContractId;
    public QuoteQuality Quality;
    private byte _pad0;
    private byte _pad1;
    private byte _pad2;
    public ulong SeqNo;
    public ulong TsNs;
    public double MarkPrice;
    public GreeksOutputNative Output;
}

/// <summary>
/// Blittable 64-byte Gatheral raw SVI fit result matching <c>GreeksSviParamsC</c>.
/// </summary>
[StructLayout(LayoutKind.Sequential)]
public struct SviParamsNative
{
    public double A;
    public double B;
    public double Rho;
    public double M;
    public double Sigma;
    public double RmseVol;
    public double MinDurrlemanG;
    public byte ButterflyArbitrageFree;
    public byte Converged;
    private byte _pad0;
    private byte _pad1;
    private byte _pad2;
    private byte _pad3;
    private byte _pad4;
    private byte _pad5;

    public readonly bool IsButterflyArbitrageFree => ButterflyArbitrageFree != 0;
    public readonly bool HasConverged => Converged != 0;
}
