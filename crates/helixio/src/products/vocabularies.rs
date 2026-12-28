//! Product conventions shared by constructors and templates.

use helixrs::AssetSwapKind;
use helixrs::instruments::bond_derivatives::BondStrikeKind;
use pyo3::prelude::*;

crate::vocab::simple_vocabulary! {
    /// The shape a Hull-White volatility is calibrated in: `Flat` by least
    /// squares, or `Piecewise`, one piece per strip expiry.
    PySigmaShape, helixrs::SigmaShape, "SigmaShape", "helixio.calibration",
    "a Hull-White sigma shape";
    Flat,
    Piecewise,
}

crate::vocab::simple_vocabulary! {
    /// Where a single barrier sits and what touching it does.
    PyBarrierKind, helixrs::BarrierKind, "BarrierKind", "helixio.products",
    "a barrier kind";
    DownIn,
    DownOut,
    UpIn,
    UpOut,
}

crate::vocab::simple_vocabulary! {
    /// An option's right: a `Call` or a `Put`.
    PyOptionKind, helixrs::models::analytic::OptionKind, "OptionKind", "helixio.products",
    "an option kind";
    Call,
    Put,
}

crate::vocab::simple_vocabulary! {
    /// What a default before a CDS option's expiry does to it: `SingleName`
    /// knocks out, `FrontEndProtection` settles it as the payer's protection,
    /// `Index` is an index option with its exercise price.
    PyCdsOptionStyle, helixrs::CdsOptionStyle, "CdsOptionStyle", "helixio.products",
    "a CDS option style";
    SingleName,
    FrontEndProtection,
    Index,
}

crate::vocab::simple_vocabulary! {
    /// How a CDS option's strike is quoted: a `Spread`, or a `Price` per unit
    /// notional the holder enters the index at.
    PyCdsStrikeType, helixrs::CdsStrikeType, "CdsStrikeType", "helixio.products",
    "a CDS option strike type";
    Spread,
    Price,
}

crate::vocab::simple_vocabulary! {
    /// How a swaption settles on exercise: into the swap (`Physical`) or for
    /// its value (`Cash`).
    PySwaptionSettlement, helixrs::SwaptionSettlement, "SwaptionSettlement", "helixio.products",
    "a swaption settlement";
    Physical,
    Cash,
}

crate::vocab::simple_vocabulary! {
    /// Which model prices a swaption: the market's vol `Surface`, or `HullWhite`.
    PySwaptionEngine, helixrs::SwaptionEngine, "SwaptionEngine", "helixio.products",
    "a swaption engine";
    Surface,
    HullWhite,
}

crate::vocab::simple_vocabulary! {
    /// How an option on a future settles its premium: `FuturesStyle` (margined
    /// daily, Eurex and ICE) or `Paid` up front (CBOT).
    PyPremiumStyle, helixrs::PremiumStyle, "PremiumStyle", "helixio.products",
    "a premium style";
    FuturesStyle,
    Paid,
}

crate::vocab::simple_vocabulary! {
    /// When an option on a future may be exercised: `European` or `American`.
    PyExerciseStyle, helixrs::ExerciseStyle, "ExerciseStyle", "helixio.products",
    "an exercise style";
    European,
    American,
    Bermudan,
}

crate::vocab::simple_vocabulary! {
    /// Which model prices a bond option: the bond's `YieldVol`, or `HullWhite`.
    PyBondOptionEngine, helixrs::BondOptionEngine, "BondOptionEngine", "helixio.products",
    "a bond option engine";
    YieldVol,
    HullWhite,
}

crate::vocab::simple_vocabulary! {
    /// A `Cap` or a `Floor`.
    PyCapFloorKind, helixrs::CapFloorKind, "CapFloorKind", "helixio.products", "a cap-floor kind";
    Cap,
    Floor,
}

crate::vocab::simple_vocabulary! {
    /// How an asset swap is packaged: `ParPar` or `Proceeds`.
    PyAssetSwapKind, AssetSwapKind, "AssetSwapKind", "helixio.products", "an asset swap convention";
    ParPar,
    Proceeds,
}

crate::vocab::simple_vocabulary! {
    /// How a CME contract group rounds a deliverable's maturity: to the `Month`
    /// (the 2-, 3- and 5-year contracts) or the `Quarter` (the 10-year and
    /// bond contracts).
    PyCmeMaturityRounding, helixrs::CmeMaturityRounding, "CmeMaturityRounding", "helixio.products",
    "a CME maturity rounding";
    Month,
    Quarter,
}

crate::vocab::simple_vocabulary! {
    /// How caplet vols are stripped from cap quotes: `ConstantBetweenQuotes`,
    /// or one vol `PerCaplet`.
    PyStripScheme, helixrs::StripScheme, "StripScheme", "helixio.vols", "a strip scheme";
    ConstantBetweenQuotes,
    PerCaplet,
}

crate::vocab::simple_vocabulary! {
    /// The discount curve for interim bond forward coupons.
    PyCouponDiscounting, helixrs::CouponDiscounting, "CouponDiscounting", "helixio.bonds",
    "a coupon discounting convention";
    Repo,
    Csa,
}

crate::vocab::simple_vocabulary! {
    /// Whether a bond price includes accrued interest (`Dirty`) or not (`Clean`).
    PyPriceBasis, helixrs::statics::securities::PriceBasis, "PriceBasis", "helixio.bonds",
    "a price basis";
    Clean,
    Dirty,
}

crate::vocab::simple_vocabulary! {
    /// The days a lag counts: `Business` days on a calendar, or `Calendar`
    /// days. A settlement lag, a payment lag and a bond's ex-dividend period
    /// are each stated in one or the other.
    PyDayType, helixrs::DayType, "DayType", "helixio.dates", "a day type";
    Business,
    Calendar,
}

crate::vocab::simple_vocabulary! {
    /// Whose option a callability is: the issuer's `Call` or the holder's `Put`.
    PyCallKind, helixrs::CallKind, "CallKind", "helixio.bonds", "a call kind";
    Call,
    Put,
}

crate::vocab::simple_vocabulary! {
    /// How premium accrued since the last coupon settles on default:
    /// `Proportional` (the ISDA standard model's), `Halfway`, or `NoAccrual`
    /// (code `none`).
    PyAccrualOnDefault, helixrs::AccrualOnDefault, "AccrualOnDefault", "helixio.credit", "an accrual-on-default convention";
    Proportional,
    Halfway,
    None => "NoAccrual",
}

crate::vocab::simple_vocabulary! {
    /// How a credit-linked swap's leg depends on the reference entity's
    /// default: `Independent` (paid whatever happens), `Contingent` (paid
    /// while the entity survives), `Default` (paid on default, scaled by the
    /// loss) or `Recovery` (paid on default, scaled by the recovery).
    PyLegRole, helixrs::LegRole, "LegRole", "helixio.credit", "a credit-linked leg role";
    Independent,
    Contingent,
    Default,
    Recovery,
}

crate::vocab::simple_vocabulary! {
    /// When a credit-linked swap's default-contingent payment is made:
    /// `AtDefault` (the interval's midpoint), `AtPeriodEnd` (the first
    /// scheduled payment date on or after the default) or `AtMaturity`.
    #[allow(clippy::enum_variant_names)]
    PyDefaultPaymentTime, helixrs::DefaultPaymentTime, "DefaultPaymentTime", "helixio.credit", "a default payment time";
    AtDefault,
    AtPeriodEnd,
    AtMaturity,
}

crate::vocab::simple_vocabulary! {
    /// What a bond option's strike is stated as: a `Clean` or `Dirty` price, or
    /// a `Yield`.
    PyBondStrikeKind, BondStrikeKind, "BondStrikeKind", "helixio.bonds", "a bond strike kind";
    Clean,
    Dirty,
    Yield,
}

crate::vocab::simple_vocabulary! {
    /// Which side of a swap draft the fixed leg is on: a `Payer` pays fixed, a
    /// `Receiver` receives it.
    PySide, helixrs::Side, "Side", "helixio.products", "a swap side";
    Payer,
    Receiver,
}

crate::vocab::simple_vocabulary! {
    /// Repo balance to report before the optional dirty collateral offset.
    PyRepoValuation, helixrs::RepoValuation, "RepoValuation", "helixio.products", "a repo valuation";
    NetCash,
    OutstandingCash,
    Accrual,
}

crate::vocab::simple_vocabulary! {
    /// Which way a repo's cash goes: `Repo` borrows cash against the
    /// collateral, `Reverse` lends it.
    PyRepoSide, helixrs::RepoSide, "RepoSide", "helixio.products", "a repo side";
    Repo,
    ReverseRepo => "Reverse",
}

crate::vocab::simple_vocabulary! {
    /// Which way a securities loan's bond goes: the desk `Lend`s it out or
    /// `Borrow`s it in.
    PyLoanSide, helixrs::LoanSide, "LoanSide", "helixio.products", "a securities loan side";
    Lend,
    Borrow,
}

crate::vocab::simple_vocabulary! {
    /// Who may cancel a callable swap: the `Holder` (a right bought) or the
    /// `Counterparty` (a right sold).
    PyCallableBy, helixrs::instruments::swaptions::CallableBy, "CallableBy", "helixio.products",
    "a callable-by";
    Holder,
    Counterparty,
}

crate::vocab::simple_vocabulary! {
    /// What a money-market trade is booked as: a `Deposit` or a `Loan`. The
    /// kind changes no feature; a deposit's principal dated the valuation
    /// date is still to be placed, a loan's has been drawn.
    PyMoneyMarketKind, helixrs::MoneyMarketKind, "MoneyMarketKind", "helixio.products",
    "a money-market kind";
    Deposit,
    Loan,
}

crate::vocab::simple_vocabulary! {
    /// Which way a money-market trade's cash goes: the desk `Lend`s it or
    /// `Borrow`s it.
    PyMoneyMarketDirection, helixrs::MoneyMarketDirection, "MoneyMarketDirection",
    "helixio.products", "a money-market direction";
    Lend,
    Borrow,
}

crate::vocab::simple_vocabulary! {
    /// A money-market trade's amortisation profile: `StraightLine` repays
    /// equal principal each period, `Annuity` pays one level amount of
    /// interest and principal.
    PyAmortisation, helixrs::Amortisation, "Amortisation", "helixio.products", "an amortisation";
    StraightLine,
    Annuity,
}

crate::vocab::simple_vocabulary! {
    /// A curve's own reading pinned by `curve_pin`: its `DiscountFactor` or
    /// its `ZeroRate` at a date.
    PyCurveReading, helixrs::CurveReading, "CurveReading", "helixio.products", "a curve reading";
    DiscountFactor,
    ZeroRate,
}

crate::vocab::simple_vocabulary! {
    /// Where a meeting-OIS template nodes its calibration instruments: at the `WindowEnd` (where
    /// each decision's rate takes effect) or the swap's `PaymentDate`.
    PyMeetingNode, helixrs::MeetingNode, "MeetingNode", "helixio.products", "a meeting node";
    WindowEnd,
    PaymentDate,
}

crate::vocab::simple_vocabulary! {
    /// How an inflation index is read inside a month: the published `Month`
    /// figure, or `Interpolated` by the day-of-month fraction.
    PyIndexInterpolation, helixrs::statics::indices::price::IndexInterpolation,
    "IndexInterpolation", "helixio.products", "an index interpolation";
    Month,
    Interpolated,
}

crate::vocab::simple_vocabulary! {
    /// Which leg an inflation swap's holder receives: the `Inflation` leg (the
    /// default) or the `Fixed` leg.
    PyInflationReceives, helixrs::InflationReceives, "InflationReceives", "helixio.products",
    "an inflation swap receiving leg";
    Inflation,
    Fixed,
}

crate::vocab::simple_vocabulary! {
    /// How a linker's street reference index observes the lagged month: `Flat`
    /// (one published figure) or `DailyInterpolated` between it and the next.
    PyMonthObservation, helixrs::MonthObservation, "MonthObservation", "helixio.linker",
    "a month observation";
    Flat,
    DailyInterpolated,
}

crate::vocab::simple_vocabulary! {
    /// A linker market's street convention for its index ratio and real price.
    PyLinkerConvention, helixrs::statics::calc_methods::LinkerConvention, "LinkerConvention",
    "helixio.linker", "a linker convention";
    UsTipsReal,
    CanadianRrb,
    UkDmo,
    AnbimaBus252,
    AustralianKt,
}

crate::vocab::simple_vocabulary! {
    /// The parametric form a bond curve is fitted to.
    PyFittedFormKind, helixrs::curves::fit::FittedFormKind, "FittedFormKind", "helixio.curves",
    "a fitted form";
    NelsonSiegel,
    Svensson,
    ExponentialSplines,
    CubicBSplines,
}

crate::vocab::simple_vocabulary! {
    /// How a bond curve fit weights its quotes: by `InverseDuration` or `Equal`.
    PyFitWeights, helixrs::curves::fit::FitWeights, "FitWeights", "helixio.curves", "a fit weighting";
    InverseDuration,
    Equal,
}

crate::vocab::simple_vocabulary! {
    /// Where a schedule's irregular period falls and whether it is short or long:
    /// `ShortInitial`, `LongInitial`, `ShortFinal` or `LongFinal`.
    PyStubPeriodType, helixrs::StubPeriodType, "StubPeriodType", "helixio.dates",
    "a stub period type";
    ShortInitial,
    LongInitial,
    ShortFinal,
    LongFinal,
}

crate::vocab::simple_vocabulary! {
    /// Which period ends a step curve's turns sit on: every `YearEnd`, or every
    /// `QuarterEnd`.
    PyTurnPeriod, helixrs::TurnPeriod, "TurnPeriod", "helixio.dates",
    "a turn period";
    YearEnd,
    QuarterEnd,
}

crate::vocab::simple_vocabulary! {
    /// The unit a tenor counts in: `Day`, `Week`, `Month`, `Year`, or the whole
    /// `Term` as one period. Coded `D`, `W`, `M`, `Y`, `T`.
    PyPeriodUnit, helixrs::PeriodUnit, "PeriodUnit", "helixio.dates",
    "a period unit";
    Day,
    Week,
    Month,
    Year,
    Term,
}

crate::vocab::simple_vocabulary! {
    /// The window an IBOR coupon forwards over: the index's own tenor from the
    /// period start (`IndexTenor`), or the coupon's accrual period (`AccrualPeriod`,
    /// a par coupon).
    PyIborProjection, helixrs::statics::templates::xccy::IborProjection, "IborProjection", "helixio.legs",
    "an IBOR projection";
    IndexTenor,
    AccrualPeriod,
}

crate::vocab::simple_vocabulary! {
    /// A fixing window the index states, where a `(start, end)` pair is not
    /// given: between the value dates of the accrual's two ends (`ValueDates`), or
    /// from the start's value date over the index's tenor (`IndexTenor`).
    PyFixingWindowRule, helixrs::FixingWindowRule, "FixingWindowRule", "helixio.legs",
    "a fixing window";
    ValueDates,
    IndexTenor,
}

crate::vocab::simple_vocabulary! {
    /// Which leg of a single-currency swap template a convention is restated on:
    /// `Fixed` or `Float`.
    PySwapLeg, helixrs::statics::templates::SwapLeg, "SwapLeg", "helixio.templates",
    "a swap leg";
    Fixed,
    Float,
}

crate::vocab::simple_vocabulary! {
    /// How a rate becomes a discount factor: `Simple`, `Continuous`, or
    /// `Compounded` at a frequency. Apart from `AccrualCompounding`, which says how
    /// a coupon's resets combine.
    PyCompounding, helixrs::Compounding, "Compounding", "helixio.curves",
    "a compounding";
    Simple,
    Continuous,
    Compounded,
}

crate::vocab::simple_vocabulary! {
    /// The ISDA standard model's accrual-on-default bias: the model's `HalfDay`,
    /// or `NoBias` (code `none`).
    PyAccrualBias, helixrs::AccrualBias, "AccrualBias", "helixio.credit",
    "an ISDA accrual bias";
    HalfDay,
    None => "NoBias",
}

crate::vocab::simple_vocabulary! {
    /// How the ISDA standard model reads forwards inside a coupon period:
    /// `Piecewise` at the curve's nodes, or `Flat` across the period.
    PyForwardsInCouponPeriod, helixrs::ForwardsInCouponPeriod, "ForwardsInCouponPeriod", "helixio.credit",
    "an ISDA forward treatment";
    Piecewise,
    Flat,
}

crate::vocab::simple_vocabulary! {
    /// How the ISDA standard model handles a near-zero exponent: `Automatic`,
    /// the `Taylor` expansion always, or `NoFix` (code `none`).
    PyNumericalFix, helixrs::NumericalFix, "NumericalFix", "helixio.credit",
    "an ISDA numerical fix";
    Automatic,
    Taylor,
    None => "NoFix",
}

crate::vocab::simple_vocabulary! {
    /// Whether a premium paid on the settlement date counts: `Exclude` (the
    /// standard model) or `Include`.
    PySettlementDateFlows, helixrs::SettlementDateFlows, "SettlementDateFlows", "helixio.credit",
    "an ISDA settlement-date flow treatment";
    Exclude,
    Include,
}

crate::vocab::simple_vocabulary! {
    /// A credit index family: `CdxNaIg`, `CdxNaHy`, `ItraxxEurope` or
    /// `ItraxxXover`.
    PyCreditIndexFamily, helixrs::statics::templates::credit::CreditIndexFamily, "CreditIndexFamily", "helixio.credit",
    "a credit index family";
    CdxNaIg,
    CdxNaHy,
    ItraxxEurope,
    ItraxxXover,
}

crate::vocab::simple_vocabulary! {
    /// How a credit ladder's quote is stated: a par `Spread`, a `Quoted`
    /// (conventional) spread beside a standard coupon, or an `Upfront`.
    PyCreditQuoteKind, helixrs::CreditQuoteKind, "CreditQuoteKind", "helixio.credit",
    "a credit quote kind";
    Spread,
    Quoted,
    Upfront,
}

crate::vocab::simple_vocabulary! {
    /// The tier of debt a credit contract references or a bond is.
    PySeniority, helixrs::Seniority, "Seniority", "helixio.credit",
    "a seniority";
    SeniorSec,
    SeniorUnSec,
    SeniorLossAbsorbingCapacity,
    SubTier1,
    SubTier2,
    SubLowerTier2,
    SubTier3,
    Other,
}

crate::vocab::simple_vocabulary! {
    /// The ISDA 2014 restructuring clause a single name trades under: `CR14`,
    /// `MR14`, `MM14` or `XR14`.
    PyDocClause, helixrs::DocClause, "DocClause", "helixio.credit",
    "a documentation clause";
    CR14,
    MR14,
    MM14,
    XR14,
}

crate::vocab::simple_vocabulary! {
    /// What a bond quote is a quote of: its `CleanPrice`, `DirtyPrice`, `Yield`
    /// or `Spread`.
    PyBondMeasure, helixrs::statics::securities::BondMeasure, "BondMeasure", "helixio.bonds",
    "a bond measure";
    CleanPrice,
    DirtyPrice,
    Yield,
    Spread,
}

crate::vocab::simple_vocabulary! {
    /// A bond's coupon type in its security record: `Fixed`, `Float` or `Struct`.
    PyCouponType, helixrs::statics::securities::CouponType, "CouponType", "helixio.bonds",
    "a coupon type";
    Fixed,
    Float,
    Struct,
}

crate::vocab::simple_vocabulary! {
    /// The units a security's price is quoted in: `PercentOfPar`, an `Amount`,
    /// or `BasisPoints`.
    PyQuoteUnits, helixrs::statics::securities::QuoteUnits, "QuoteUnits", "helixio.bonds",
    "quote units";
    PercentOfPar,
    Amount,
    BasisPoints,
}

crate::vocab::simple_vocabulary! {
    /// A security record's street yield convention: `Default`, `UsStreet`,
    /// `DeGovt` or `UkGilt`.
    PyStreetYieldConvention, helixrs::statics::securities::StreetYieldConvention, "StreetYieldConvention", "helixio.bonds",
    "a street yield convention";
    Default,
    UsStreet,
    DeGovt,
    UkGilt,
}

crate::vocab::simple_vocabulary! {
    /// A label a trade carries in a book: its `Name`, or one of the five
    /// dimensions a portfolio groups by.
    PyDimension, helixrs::Dimension, "Dimension", "helixio.risk",
    "a book dimension";
    Name,
    Portfolio,
    Desk,
    Business,
    TradingLocation,
    AccountingTreatment,
}

crate::vocab::simple_vocabulary! {
    /// The kind of quote a sensitivity is to, which a book's `Scales` state a
    /// default scale for.
    PyQuantityKind, helixrs::QuantityKind, "QuantityKind", "helixio.risk",
    "a quantity kind";
    Rate,
    Spread,
    Vol,
    Recovery,
    Correlation,
    Fx,
    Price,
}

crate::vocab::simple_vocabulary! {
    /// The asset class a preset belongs to.
    PyAssetClass, helixrs::AssetClass, "AssetClass", "helixio.risk",
    "an asset class";
    Rates,
    Credit,
    Fx,
    Inflation,
    Equity,
}

crate::vocab::simple_vocabulary! {
    /// One leg of a carry-and-roll report: `Cash`, `Carry`, `Roll` or their
    /// `Total`.
    PyCarryRollLeg, helixrs::CarryRollLeg, "CarryRollLeg", "helixio.risk",
    "a carry-and-roll leg";
    Cash,
    Carry,
    Roll,
    Total,
}

crate::vocab::simple_vocabulary! {
    /// The kind of input a market holds, as `MarketContext.contents()` lists it
    /// and `MarketContext.has` asks for it.
    PyMarketKind, helixrs::MarketKind, "MarketKind", "helixio",
    "a market input kind";
    Discount,
    Projection,
    Repo,
    SecuritySpread,
    Credit,
    Inflation,
    Fixing,
    Fx,
    FxVol,
    SwaptionVol,
    BondYieldVol,
    CapVol,
    CreditVol,
    YoyInflationVol,
    CpiInflationVol,
    FutureOptionVol,
    EquityVol,
    Recovery,
    BaseCorrelation,
    CmsSpreadCorrelation,
    BasketCorrelation,
    RecoveryFloor,
    CopulaDof,
    FuturePrice,
    EquitySpot,
    Watched,
    Security,
    BondQuote,
}

crate::vocab::simple_vocabulary! {
    /// What a recipe segment's template builds: the role its calibration instruments play in the
    /// curve.
    PyRole, helixrs::statics::recipes::Role, "Role", "helixio.calibration",
    "a recipe role";
    Deposit,
    PolicyPath,
    Futures,
    ParSwaps,
    FxSwaps,
    Basis,
    FixedFloatXccy,
    Ndf,
    Nds,
    TenorBasis,
}

crate::vocab::simple_vocabulary! {
    /// What a recipe does where two segments' calibration instruments overlap: `Trim` the later
    /// segment, `Refuse`, or `Allow` both.
    PyOverlap, helixrs::statics::recipes::Overlap, "Overlap", "helixio.calibration",
    "a recipe overlap rule";
    Trim,
    Refuse,
    Allow,
}

crate::vocab::simple_vocabulary! {
    /// The exchange a listed future trades on, the first part of its spelling:
    /// `Cbot`, `Cme`, `Eurex` or `Ice`.
    PyFuturesExchange, helixrs::FuturesExchange, "FuturesExchange", "helixio.products",
    "a futures exchange";
    Cbot,
    Cme,
    Eurex,
    Ice,
}

crate::vocab::simple_vocabulary! {
    /// A SABR surface's quoted parameter: `AtmVol`, `Rho` or `Nu`.
    PySabrParameter, helixrs::SabrParameter, "SabrParameter", "helixio.vols",
    "a SABR parameter";
    AtmVol,
    Rho,
    Nu,
}

crate::vocab::simple_vocabulary! {
    /// Which market registry a SABR surface is filed in: `Swaption` or `Cap`.
    PySabrRegistry, helixrs::SabrRegistry, "SabrRegistry", "helixio.vols",
    "a SABR registry";
    Swaption,
    Cap,
}

crate::vocab::simple_vocabulary! {
    /// What an FX vol template's at-the-money quote is struck at:
    /// `DeltaNeutral`.
    PyAtmConvention, helixrs::statics::templates::fx_vol::AtmConvention, "AtmConvention", "helixio.vols",
    "an ATM convention";
    DeltaNeutral,
}

crate::vocab::simple_vocabulary! {
    /// How an FX vol template's butterfly is quoted: the `Smile` strangle, or
    /// the `Broker` (market) strangle.
    PyButterflyForm, helixrs::statics::templates::fx_vol::ButterflyForm, "ButterflyForm", "helixio.vols",
    "a butterfly form";
    Smile,
    Broker,
}

crate::vocab::simple_vocabulary! {
    /// What happens to a coupon the collateral pays inside a repo's term:
    /// manufactured back as it falls due (`Classic`), or carried to the far leg and
    /// netted there (`BuySellBack`).
    PyCouponTreatment, helixrs::CouponTreatment, "CouponTreatment", "helixio.products",
    "a coupon treatment";
    Classic,
    BuySellBack,
}

crate::vocab::simple_vocabulary! {
    /// What a securities loan is collateralised with: other `Securities`, which
    /// value nothing on the loan, or `Cash`, valued as the repo at the rebate.
    PyLoanCollateral, helixrs::LoanCollateral, "LoanCollateral", "helixio.products",
    "a loan collateral";
    Securities,
    Cash,
}

crate::vocab::simple_vocabulary! {
    /// How a Bermudan swaption's calibration basket is chosen: co-terminal
    /// at-the-money swaptions (`Naive`), or matched on delta and gamma
    /// (`DeltaGamma`).
    PyBasketMethod, helixrs::BasketMethod, "BasketMethod", "helixio.products",
    "a basket method";
    Naive,
    DeltaGamma,
}

crate::vocab::simple_vocabulary! {
    /// Which leg of a cross-currency template is meant: `Leg1` or `Leg2`. A
    /// method that takes one also takes the leg's currency as a string.
    PyXccyLegSide, helixrs::XccyLegSide, "XccyLegSide", "helixio.templates",
    "a cross-currency leg";
    Leg1,
    Leg2,
}

crate::vocab::simple_vocabulary! {
    /// The family a template belongs to: which product its conventions draft.
    PyTemplateFamily, helixrs::TemplateFamily, "TemplateFamily", "helixio.templates",
    "a template family";
    Ois,
    MeetingOis,
    Vanilla,
    Zcs,
    Xccy,
    FxSwap,
    FxVol,
    Cds,
    CreditIndex,
    Deposit,
    Future,
    Fra,
    TenorBasis,
    Trs,
    Bond,
    Swaption,
    Ndf,
    Nds,
    FutureOption,
    Ndo,
    Repo,
    FloatFloatSwaption,
    ConvertibleBond,
    CatastropheBond;
    methods {
        /// The family's name as prose — what a catalogue row and a refusal
        /// print (`"OIS"`, `"zero-coupon swap"`).
        fn label(&self) -> &'static str {
            helixrs::TemplateFamily::from(*self).label()
        }
    }
}

crate::vocab::simple_vocabulary! {
    /// Which kind of index a registry entry is: `Overnight`, `Ibor` (a term
    /// rate), `Fx` or `Price` (inflation).
    PyIndexKind, helixrs::IndexKind, "IndexKind", "helixio",
    "an index kind";
    Overnight,
    Ibor,
    Fx,
    Price,
}

crate::vocab::simple_vocabulary! {
    /// The kind of value a `Records` column holds: `Text`, `Number` or `Date`.
    PyColumnKind, helixrs::ColumnKind, "ColumnKind", "helixio",
    "a column kind";
    Text,
    Number,
    Date,
}

crate::vocab::simple_vocabulary! {
    /// What a trade document refers to in a master the caller supplies: a
    /// `Counterparty`, a `Security`, or a credit trade's `CreditReference`.
    PyReferenceKind, helixrs::ReferenceKind, "ReferenceKind", "helixio.fpml",
    "a reference kind";
    Counterparty,
    Security,
    CreditReference,
}

crate::vocab::simple_vocabulary! {
    /// Which tier of the repo resolution supplied a deliverable's carry curve: the
    /// `Security` itself, its repo `Group`, or the `Currency`'s general collateral.
    PyRepoTier, helixrs::RepoTier, "RepoTier", "helixio.bonds",
    "a repo tier";
    Security,
    Group,
    Currency,
}

crate::vocab::simple_vocabulary! {
    /// Which product an instrument is: one member per product the library books,
    /// coded by the product's name (`VanillaSwap`, `CreditDefaultSwap`).
    PyProductKind, helixrs::ProductKind, "ProductKind", "helixio.products",
    "a product";
    Vanilla => "VanillaSwap",
    Ois => "OvernightIndexedSwap",
    Cds => "CreditDefaultSwap",
    Callable => "CallableBond",
    FxForward,
    CurvePin,
    InterestRateCapFloor,
    CmsSwap,
    FxSwap,
    FxOption,
    BondForward,
    BondFuturePosition,
    BondTotalReturnSwap,
    Repo,
    OpenRepo,
    SecuritiesLoan,
    TriPartyRepo,
    CrossCurrencyAssetSwap,
    Fra => "ForwardRateAgreement",
    ZeroCouponBond,
    RateFuture,
    Zcs => "ZeroCouponSwap",
    ZeroCouponInflationSwap,
    YoyInflationSwap,
    TenorBasis => "TenorBasisSwap",
    CrossCurrency => "CrossCurrencySwap",
    FloatingRateNote,
    InflationLinkedBond,
    IndexCds => "IndexCreditDefaultSwap",
    CreditLinkedNote,
    CreditLinkedSwap,
    CdsOption => "CreditDefaultSwapOption",
    CdoTranche,
    NthToDefault => "NthToDefaultSwap",
    EuropeanSwaption,
    BermudanSwaption,
    BondOption,
    PaymentInKindBond,
    AssetSwap,
    StructuredNote,
    YoyInflationCapFloor,
    ZeroCouponInflationCapFloor,
    BondFutureOption,
    RepackNote,
    CallableSwap,
    EquityTotalReturnSwap,
    BasketOption,
    EquityOption,
    Fee,
    MoneyMarket,
    CreditLinkedMoneyMarket,
    CallableMoneyMarket,
    Straddle,
    MortgagePool,
    FloatFloatSwaption,
    ConvertibleBond,
    CatastropheBond,
    ConfiguredCds,
    FxExotic,
    LatticeConvertible,
}

crate::vocab::simple_vocabulary! {
    /// Long or short a security, a future or an option: `Long` holds it,
    /// `Short` sold or wrote it — for a note, its issuer.
    PyPosition, helixrs::Position, "Position", "helixio.products",
    "a position";
    Long,
    Short,
}

crate::vocab::simple_vocabulary! {
    /// Which side of credit protection: the `Buyer` pays the premium and is
    /// paid on default, the `Seller` the reverse.
    PyProtectionSide, helixrs::ProtectionSide, "ProtectionSide", "helixio.credit",
    "a protection side";
    Buyer,
    Seller,
}

crate::vocab::simple_vocabulary! {
    /// Which side of a total return swap: the `Receiver` is paid the asset's
    /// return and pays the financing, the `Payer` the reverse.
    PyTotalReturnSide, helixrs::TotalReturnSide, "TotalReturnSide", "helixio.products",
    "a total return side";
    Receiver,
    Payer,
}

crate::vocab::simple_vocabulary! {
    /// What touching a barrier does to the option behind it: `KnockIn` brings
    /// it alive, `KnockOut` ends it.
    PyBarrierAction, helixrs::BarrierAction, "BarrierAction", "helixio.products",
    "a barrier action";
    KnockIn,
    KnockOut,
}

crate::vocab::simple_vocabulary! {
    /// How the swap delivers bond coupons.
    PyTrsCouponTreatment, helixrs::TrsCouponTreatment, "TrsCouponTreatment", "helixio.products", "trs_coupon_treatment";
    Deferred,
    Paid,
    Reinvested,
}

crate::vocab::simple_vocabulary! {
    /// When reinvested coupons are paid.
    PyReinvestmentHorizon, helixrs::ReinvestmentHorizon, "ReinvestmentHorizon", "helixio.products", "reinvestment_horizon";
    NextReset,
    Maturity,
}

crate::vocab::simple_vocabulary! {
    /// How the funding leg is valued.
    PyFundingValuation, helixrs::FundingValuation, "FundingValuation", "helixio.products", "funding_valuation";
    Mtm,
    Accrual,
}

crate::vocab::simple_vocabulary! {
    /// Discount curve for funding payments.
    PyFundingDiscounting, helixrs::FundingDiscounting, "FundingDiscounting", "helixio.products", "funding_discounting";
    Csa,
    Repo,
}

crate::vocab::simple_vocabulary! {
    /// Funding structure of a bond total return swap.
    PyTrsFunding, helixrs::TrsFunding, "TrsFunding", "helixio.products", "trs_funding";
    PartiallyFunded,
    FullyFunded,
}
