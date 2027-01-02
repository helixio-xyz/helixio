//! `helixrs` — a mode-generic fixed-income substrate.
//!
//! # Build compatibility
//!
//! Pin the Git tag shown in the installation guide for the release you use.
//! Backward compatibility is not guaranteed. Even patch releases may change
//! the public API. Saved markets and books require the same crate version
//! and serialization format. Keep the original inputs for upgrades.
//!
//! What a user may rely on already: a valuation is bit-identical across the
//! AD modes (the mode-routing gate), and the Rust and Python surfaces
//! agree member for member (the binding marshals and does not calculate).
//! Nothing else is promised yet.
//!
//! # The scalar is the caller's choice
//!
//! Nothing in this crate fixes a numeric scalar. Pricing code is written once
//! against [`crate::qad::Real`] and instantiated at the call site with the mode that
//! matches the problem's derivative shape:
//!
//! | Mode | Shape | Used for |
//! |---|---|---|
//! | `f64` | no derivatives | value-only pricing |
//! | `FirstOrderForward` | one input, one output | the sequential calibration solve |
//! | `SecondOrderForward` | second order, one direction | gamma; the P&L explain's quadratic term, along the whole move and split by axis pair |
//! | `Adjoint` + tape | many inputs, one output | risk ladders; the calibration Jacobian above `REVERSE_FROM` pillars |
//! | `MultiDirectionForward` | `K` inputs per tape-free pass | the calibration Jacobian at or below `REVERSE_FROM` pillars, and the bond-curve fit |
//!
//! There is no crate-wide scalar alias and no Cargo feature selecting a mode, so
//! one process may price without derivatives and take risk in the same run.
//!
//! A mode is *admitted* by implementing the lift seam, which makes it available
//! to every generic body and puts it under the cross-mode value-identity gate;
//! it is *used* only where an entry point has its derivative shape. `MultiDirectionForward` is
//! used in exactly two places, and the mode-routing test holds the list: the
//! calibration Jacobian `∂q/∂z` (every par quote against every pillar, wanted
//! as a whole matrix) on ladders of at most `REVERSE_FROM` pillars, and the
//! bond-curve fit's `∂price/∂β` over a form's coefficients, which is the same
//! shape. Each seeds eight directions at a time with its own block loop. Eight is
//! measured, not chosen: on a forty-pillar ladder the Jacobian costs +140% of
//! the solve in eight directions where one direction costs +575%.
//!
//! Above `REVERSE_FROM` the Jacobian is **routed by size** to the reverse
//! mode: one recording of every calibration instrument on a tape calibration keeps per thread,
//! read back by one scalar sweep per quote, so the calibration instruments are never
//! re-recorded. A
//! calibration never nests a recording: with one already open on the thread
//! it takes the eight-direction engine whatever the size, so it runs inside a risk
//! pass unnoticed. Which engine built a ladder is reported on its provenance.
//!
//! # Conversions
//!
//! A value a caller commonly has in another form converts by the standard
//! traits, so a call site names neither a variant nor a parser.
//!
//! - **Currencies.** Each registered currency is a constant,
//!   [`Currency::USD`], equal to the code parsed; [`Currency::new`], `parse`
//!   and `TryFrom<&str>` take a code met at run time.
//! - **Collateral.** A currency is its own standard collateral, so a verb
//!   taking `impl Into<CollateralSpec>` takes `Currency::USD` as written. A
//!   named collateral is parsed, with its type stated: the form is fallible.
//! - **Products.** Every product converts into [`AnyInstrument`] with
//!   `into()`, from the product or a box of it. Whether an arm stores its
//!   product boxed is not the caller's concern.
//! - **Terminations.** A date, a [`Period`], a [`ForwardTenor`] or text
//!   converts into a [`Termination`].
//! - **Frequencies and periods.** A [`Frequency`] converts into its
//!   [`Period`]; a period converts back where a frequency names it, and is
//!   refused with [`NoFrequency`] otherwise.
//! - **Vocabularies.** Every vocabulary value displays as its canonical code.
//!
//! ```
//! use helixrs::{
//!     AnyInstrument, BusinessDayConvention, CollateralSpec, Currency, CurvePin, CurveReading,
//!     Frequency, Period, Termination,
//! };
//!
//! let usd: CollateralSpec = Currency::USD.into();
//! assert_eq!(usd, "USD".parse::<CollateralSpec>()?);
//! assert_eq!(Currency::try_from("EUR")?, Currency::EUR);
//!
//! let date = helixrs::dates::from_ymd(2031, 1, 5).expect("a real date");
//! let pin: AnyInstrument = CurvePin::new(Currency::USD, date, CurveReading::ZeroRate).into();
//! assert_eq!(pin.product_name(), "CurvePin");
//!
//! let five_years = Period::try_from("5Y")?;
//! assert_eq!(Termination::from(five_years), Termination::try_from("5Y")?);
//! assert_eq!(Period::from(Frequency::SemiAnnual), Period::try_from("6M")?);
//! assert!(Frequency::try_from(Period::try_from("5M")?).is_err());
//!
//! assert_eq!(BusinessDayConvention::ModifiedFollowing.to_string(), "MODFOLLOWING");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # The market is active; the trade is data
//!
//! Contract terms — notionals, rates, spreads, strikes — are passive `f64`. Only
//! market inputs are differentiable: curve parameters, volatility nodes, credit
//! parameters, FX rates, observed fixings, and declared exogenous scalars.
//!
//! Consequently the trading layer — containers, lenses, scenarios — and the
//! product-construction layer carry no scalar type parameter at all — a book is
//! a book regardless of the mode a valuation runs in.
//!
//! # Curves: storage, view, evaluation
//!
//! A stored curve holds passive parameters and no AD state. A lift produces a
//! view for one mode, borrowing the storage rather than copying it; the view
//! implements the evaluation trait. Adjoint read-back is a property of the
//! active view, not of each curve family.

pub mod analytics;
pub mod calibration;
pub mod cashflows;
pub mod core;
pub mod curves;
pub mod dates;
pub mod error;
pub mod fpml;
pub mod instruments;
pub mod market;
pub mod marketdata;
pub mod models;
pub mod prelude;
pub mod products;
pub mod statics;
pub mod trading;

/// The differentiation modes the generic entry points instantiate. helixrs
/// defines them itself, in its own `qad` module, so a caller names
/// them from here and needs no AD dependency of its own.
///
/// `Real` is the bound every generic body is written against; the table in
/// the crate docs says which concrete mode serves which shape. The tape types
/// ride along because `Adjoint` is unusable without one. `MultiDirectionForward` is exported
/// because it is routed: the calibration Jacobian and the bond-curve fit are
/// computed in it, and a caller building on either names the type the result
/// was computed in. Exporting it is not an invitation to route it further. The
/// mode-routing test (`tests/market_mode_routing.rs`) holds the manifest of
/// its consumers, and a third one must be declared there.
pub mod qad;

/// Engine state as bytes: markets, instruments and books saved whole and
/// read back equal, shared handles still shared. Behind the `serde` feature.
#[cfg(feature = "serde")]
pub mod persist;

// --- the public vocabulary, flat ---------------------------------------------
pub use crate::error::{Error, Result};
//
// One import line per concept, so a caller writes `helixrs::Book` without
// knowing the module map. This block is the crate's public vocabulary.

pub use crate::analytics::crypto_option::CryptoOptionLedger;
pub use crate::analytics::delta_hedge::{
    DeltaHedgeError, DeltaHedgeReport, HedgeAttribution, HedgePeriod, HedgePnl, HedgeRebalance,
    LegExecution, LegObservation, PackageLegPnl, PackageObservation, PerpetualHedge,
    replay_delta_hedge,
};
pub use crate::analytics::exposure::{
    CollateralAsset, CollateralBasket, CollateralPath, ExposureProfile, MarginAgreement,
    ValuationAdjustments, WrongWayRisk,
};
pub use crate::analytics::funding::{
    FundingAccrual, FundingError, FundingIndex, FundingPolicy, FundingRate, FundingSegment,
    FundingSource, accrue_funding, funding_premium, periodic_funding,
};
pub use crate::analytics::intraday::{
    FeePayment, FillPnl, FundingPayment, IntradayPnl, IntradayPnlError, MarkFault, MarkPrice,
    MarkProblem, OptionSettlement, PositionActivity, PositionContract, PositionFill, PositionPnl,
    PositionTransfer, explain_intraday_pnl,
};
pub use crate::analytics::listed_vol::ListedOptionGreeks;
pub use crate::analytics::option_move::OptionMove;
pub use crate::analytics::perpetual_attribution::{
    AttributionError, StatementLine, StatementPosition, SubaccountReconciliation,
    SubaccountStatement, TradeAttribution, attribute_perpetual, reconcile_subaccount,
};
pub use crate::analytics::perpetual_definition::{
    DefinitionError, PerpetualDefinition, PerpetualDefinitionTerms, PerpetualDefinitions,
    TermEvidence,
};
pub use crate::analytics::perpetual_ledger::{
    LedgerBalance, LedgerEntry, LedgerError, LedgerEvent, LedgerEventKind, PerpetualLedger,
};
pub use crate::analytics::perpetual_valuation::{
    PerpetualPrices, PerpetualValuation, PerpetualValuationError, value_perpetual,
};
pub use crate::analytics::pnl::{
    ExplainLeg, ExplainReport, GammaTerms, LayoutMismatch, MarketDiff, PnlError, PredictedPnl,
    Published, Reconciliation, ReconciliationRow, ResetPnl, ResetRow, default_order, explain_pnl,
    market_diff, predicted_pnl, reconcile, reset_pnl,
};
pub use crate::analytics::portfolio_margin::{
    AccountMarginRules, BucketMargin, CloseoutAssumption, ForwardRules, LossSource, MarginAccount,
    MarginBucket, MarginCollateral, MarginContribution, MarginOption, MarginPerpetual, MarginRate,
    MarginScenario, MarginStress, MarginVolShock, OptionDiscountRules, PortfolioMargin,
    PortfolioMarginError, PositionMargin, SkewRules, StressedPosition, UnderlyingMarginRules,
    UnderlyingStress, VolShockRules, closeout_cost, portfolio_margin, stress_margin_account,
};
pub use crate::analytics::standard_margin::{
    CollateralBalance, CollateralRule, MarginManager, OpenOrder, OrderReserve, OrderedPosition,
    PerpetualCapacity, RiskUniverse, ShortOptionRules, StandardContribution, StandardMargin,
    StandardMarginAccount, StandardMarginRules, StandardMarket, StandardMarketRules,
    resolve_margin_manager, standard_margin,
};
pub use crate::calibration::listed_vol::{
    ListedVolFit, ListedVolFitError, ListedVolResidual, ListedVolSpec, OptionChain, OptionQuote,
    RejectedQuote, RejectionReason, SmileFit, SsviParameters, calibrate_listed_vols,
};
pub use crate::calibration::sabr::{
    SabrCalibrationError, SabrFit, SabrSliceFit, SabrSpec, calibrate_sabr, calibrate_sabr_with_atm,
    caplet_forwards, swaption_forwards,
};
pub use crate::calibration::{
    BondCalibrationInstrumentError, Bound, Calibrated, CalibratedBaseCorrelation,
    CalibratedDensity, CalibratedInflation, CalibratedSurvival, CalibrationError,
    CalibrationInstrument, CalibrationOptions, DroppedQuote, HelperSolve, JacobianEngine,
    JointCalibration, JointCurve, LadderDependency, QuoteKind, QuoteSheet, RecipeQuoteError,
    SheetEntry, SmoothedCalibration, Tolerance, Upstream, bind_sheet, bond_calibration_instrument,
    calibrate_base_correlation, calibrate_cross_currency_on, calibrate_curve_helpers,
    calibrate_inflation_on, calibrate_jointly_on, calibrate_on, calibrate_recipe,
    calibrate_smoothed_on, calibrate_survival_density_on, calibrate_survival_on, calibrate_with_on,
    calibration_instruments_for, check_pillars_ascend, recipe_calibration_instruments_at,
};
pub use crate::calibration::{
    CapQuote, StripScheme, strip_caplet_smile, strip_caplet_vols, strip_overnight_caplet_vols,
};
#[allow(
    unused_imports,
    reason = "the positional forms, for the crate's own solves"
)]
pub(crate) use crate::calibration::{
    calibrate, calibrate_cross_currency, calibrate_inflation, calibrate_smoothed,
    calibrate_survival, calibrate_survival_density, calibrate_with,
};
pub use crate::cashflows::coupons::{
    AnyCoupon, CmsCoupon, CmsSpreadCorrelation, Collar, CpiCoupon, CpiRedemption, Digital,
    DigitalStrike, Direction, FixedRateCoupon, FixingWindowRule, IborCoupon, MultiResetCoupon,
    Observation, OvernightCoupon, OvernightCouponTerms, PayoffError, RangeAccrualCoupon,
    RangeObservation, RatchetError, RatePayoff, Redemption, Reset, ResetCompounding,
    YoyInflationCoupon, ratchet_rates,
};
pub use crate::cashflows::legs::{
    Accumulation, Leg, LegTerms, ObservationConventions, PaymentRule, StubRule,
    accumulated_fixed_leg, accumulated_fixed_leg_by_period, accumulated_float_leg, fixed_rate_leg,
    ibor_leg, ibor_leg_on_index, ibor_leg_with_stubs, multi_reset_leg, overnight_leg,
    overnight_leg_with, overnight_observations, range_accrual_leg, yoy_inflation_leg,
};
pub use crate::cashflows::records::{CASHFLOW_COLUMNS, cashflow_records, leg_cashflow_records};
pub use crate::core::scalar::Scalar;
pub use crate::core::sides::{BarrierAction, Position, ProtectionSide, TotalReturnSide, TradeSide};
pub use crate::core::vocabulary::VocabularyParseError;
pub use crate::curves::discount::{CurveError, PiecewiseDiscount, YieldCurve};
pub use crate::instruments::crypto_option::{CryptoOption, CryptoOptionError};
pub use crate::statics::listed_future::UnsupportedExercise;
pub use crate::statics::securities::NotAPriceBasis;
// The curve families a caller builds by hand, with the conventions a flat
// curve states and the forms and weights `fit_bond_curve` takes.
pub use crate::curves::family::{Curve, Family, Lift};
pub use crate::curves::fit::{FitWeights, FittedForm};
pub use crate::curves::flat::FlatForward;
pub use crate::curves::inflation::{
    Inflation, InflationCurve, LevelInterpolation, PiecewiseInflation, lagged_observation,
};
pub use crate::curves::spread::RepoSpread;
pub use crate::curves::survival::PiecewiseSurvival;
pub use crate::fpml::{PartySelector, ReadOptions, ReferenceKind};
pub use crate::instruments::asset_swap::{
    AssetSwap, AssetSwapError, AssetSwapKind, CrossCurrencyAssetSwap, CrossCurrencyAssetSwapError,
};
pub use crate::instruments::basket::{
    BasketAsset, BasketOption, BasketOptionError, BasketPayoff, BasketTerms,
};
pub use crate::instruments::bond_derivatives::{
    BondFuture, BondFutureAnalysis, BondFutureError, BondFutureOption, BondFutureOptionDiagnostics,
    BondFutureOptionError, BondFuturePosition, BondOption, BondOptionDiagnostics, BondOptionEngine,
    BondOptionError, BondStrike, CmeMaturityRounding, Deliverable, DeliverableAnalysis,
    ExerciseStyle, PremiumStyle, RepoTier, bond_future_option_from_template, cme_conversion_factor,
    eurex_btp_conversion_factor, eurex_chf_conversion_factor, eurex_conversion_factor,
    ice_gilt_conversion_factor, weekly_bond_future_option_from_template,
};
pub use crate::instruments::bonds::linker::{
    AnbimaParcel, AnbimaQuote, MonthObservation, anbima_nominal_value,
    anbima_price_from_real_yield, anbima_real_yield_from_price, australian_coupon_factor,
    australian_indexation_factor, australian_price_from_real_yield,
    australian_real_yield_from_price, invoice, real_price_from_real_yield,
    real_yield_from_real_price, reference_index, street_index_ratio, uk_money_accrued,
    uk_money_dirty_price_from_real_yield, uk_money_yield_from_real_yield,
    uk_real_yield_from_money_dirty_price, uk_real_yield_from_money_yield,
};
pub use crate::instruments::bonds::zero_coupon::ZeroCouponBond;
pub use crate::instruments::bonds::{
    CallKind, CallPrice, CallYieldError, Callability, CallableBond, CouponDiscounting,
    FixedRateBond, FloatingRateNote, FloatingRateNoteError, InflationLinkedBond, SpreadSolveError,
    YieldMoments, YieldSolveError, clean_price, convexity, curve_yield_at, dirty_price, dv01,
    forward_price_on_curves, forward_price_with, g_spread, i_spread, ise_simple_yield,
    japanese_simple_price, japanese_simple_yield, macaulay_duration, modified_duration,
    money_duration, money_dv01, pv_weighted_time, quoted_clean_price, quoted_yield, risky_value,
    spread_over_curve, yield_from_dirty_price, yield_moments, z_spread_on_curve,
};
pub use crate::instruments::bonds::{StaticError, StaticRefusal};
pub use crate::instruments::cap_floor::{CapFloorError, CapFloorKind, InterestRateCapFloor};
pub use crate::instruments::cpi_cap_floor::{
    ZeroCouponInflationCapFloor, ZeroCouponInflationCapFloorTerms,
};
pub use crate::instruments::credit::{
    AccrualBias, AccrualOnDefault, BasketCorrelation, CdoTranche, CdsBuilder, CdsDiagnostics,
    CdsOptionStyle, CdsReference, CdsStrikeType, CdsTerm, ConfiguredCds, CreditDefaultSwap,
    CreditDefaultSwapOption, CreditDefaultSwapOptionError, CreditError, CreditEvent,
    CreditLinkedNote, DefaultPaymentTime, ForwardsInCouponPeriod, IndexCreditDefaultSwap,
    IndexSettlement, IsdaCdsConfig, NthToDefaultSwap, NumericalFix, SettlementDateFlows,
    TrancheCopula, TrancheMark, TrancheRecovery, TrancheSettlement,
};
pub use crate::instruments::credit_linked::{
    CreditLinkedSwap, CreditLinkedSwapError, LegRole, RoleLeg,
};
pub use crate::instruments::curve_pin::{CurvePin, CurveReading};
pub use crate::instruments::equity::{Barrier, EquityOption, EquityOptionError};
pub use crate::instruments::fee::Fee;
pub use crate::instruments::financing::{
    BasketConstituent, BondBasket, BondForward, BondTotalReturnSwap, EquityTotalReturnSwap,
    FinancingError, FundingDiscounting, FundingValuation, ReinvestmentHorizon, TrsCouponTreatment,
    TrsFunding,
};
pub use crate::instruments::fx::{
    FxBarrier, FxError, FxExotic, FxForward, FxOption, FxOptionDiagnostics, FxOptionError,
    FxPayoff, FxSwap, Settlement, Strike,
};
pub use crate::instruments::listed_option::{
    ListedOption, ListedOptionError, ListedOptionTerms, OptionMarket,
};
pub use crate::instruments::money_market::{
    Amortisation, CallableMoneyMarket, CreditLinkedMoneyMarket, MoneyMarket, MoneyMarketDirection,
    MoneyMarketError, MoneyMarketKind, SimpleTerms,
};
pub use crate::instruments::option_package::{OptionPackage, OptionPackageError, PackageLeg};
pub use crate::instruments::perpetual::{
    InversePerpetual, InversePerpetualTerms, LinearPerpetual, LinearPerpetualTerms,
    PerpetualContract, PerpetualError, QuantoPerpetual, QuantoPerpetualTerms,
};
pub use crate::instruments::pik::{
    Accretion, Capitalisation, ContractualAccretion, PaymentInKindBond, PikError,
};
pub use crate::instruments::rates::{
    CrossCurrencyError, CrossCurrencyLeg, CrossCurrencySwap, ForwardRateAgreement,
    ForwardRateAgreementTerms, InflationReceives, OvernightIndexedSwap, RateFuture,
    RateFutureError, RateFutureTerms, TenorBasisSwap, VanillaSwap, YoyInflationSwap,
    ZeroCouponInflationSwap, ZeroCouponSwap,
};
pub use crate::instruments::repack::{
    RepackEngine, RepackError, RepackNote, RepackRole, ValuationTrigger,
};
pub use crate::instruments::repo::{
    CouponTreatment, LoanCollateral, LoanSide, OpenRepo, Repo, RepoAmount, RepoError, RepoMargin,
    RepoRate, RepoSide, RepoTerms, RepoValuation, SecuritiesLoan, TriPartyAllocation, TriPartyRepo,
    reallocate_repo, substitute_repo_collateral, terminate_repo,
};
pub use crate::instruments::spot::{SpotPair, SpotPairError};
pub use crate::instruments::straddle::{Straddle, StraddleError};
pub use crate::instruments::structured::{StructuredNote, StructuredNoteError};
pub use crate::instruments::swaptions::{
    BermudanSwaption, CallableBy, CallableSwap, EuropeanSwaption, SwaptionEngine, SwaptionError,
    SwaptionSettlement, SwaptionUnderlying, expiry_years,
};
pub use crate::instruments::yoy_cap_floor::{YoyInflationCapFloor, YoyInflationCapFloorTerms};
pub use crate::instruments::{AnyInstrument, NotTheProduct, ProductKind};
pub use crate::market::bond_readings::{
    BondReadingError, RepoMarginCall, RepoVariationMargin, ZeroCouponQuotes,
    bond_future_option_diagnostics, bond_option_diagnostics, callable_oas, clean_price_at_oas,
    effective_risk, forward_price, forward_price_with_coupon_discounting, frn_discount_margin,
    frn_simple_margin, frn_spread_duration, note_dirty_price, note_z_spread, package_par_rate,
    package_value, pik_accreted_face, pik_accreted_redemption, pik_capitalisations, repo_margin,
    repo_margin_call, settlement_date, tri_party_allocation, trs_fair_margin, trs_funding,
    trs_settlement_fixings, yield_to_call, yield_to_maturity_scenario, yield_to_worst, z_spread,
    zero_coupon_quotes,
};
pub use crate::market::cms::{CmsSwap, CmsSwapTerms, SwapIndex};
pub use crate::market::context::{
    CollateralSpec, CrisisParameters, CrossCurrencyDynamics, GaussianIntensity, Priceable,
    PricingError, PricingRiskFactors, PricingView, RiskFactors, credit_crisis_default_label,
    credit_crisis_jump_mean_label, credit_crisis_rate_label, credit_intensity_mean_reversion_label,
    credit_intensity_vol_label, credit_rate_correlation_label, fx_credit_correlation_label,
    fx_rate_correlation_label, hull_white_mean_reversion_label, hull_white_sigma_label,
    hull_white_sigma_piece_label, parse_hull_white_sigma_piece_label, rate_rate_correlation_label,
    swaption_normal_vol_label,
};
pub use crate::market::market_bond::{MarketBond, MarketBondError};
pub use crate::market::pricers::{
    BasketMethod, BermudanPortfolio, CdsOptionValue, ExerciseRegion, Gaussian2, IndexIntrinsic,
    IndexSkew, LatticeMoments, NoteComponents, OptionletGreeks, callable_oas_with,
    cds_jump_to_default, cds_option_implied_vol, cds_option_value, clean_price_at_oas_with,
    fair_forward_rate, fair_margin_with, fra_settlement, futures_convexity, futures_price,
    index_intrinsic, index_skew, least_squares_mc, note_z_spread_with, z_spread_with,
};
pub use crate::market::records::{instrument_cashflow_records, refuses_a_cashflow_table};
pub use crate::market::risk::{
    AssetClass, AxisSet, CurveId, MarketInputId, QuantityKind, RiskAxis, RiskEntry, RiskError,
    RiskVector, VolSurfaceId,
};
pub use crate::market::security_source::{
    SecurityAnswer, SecurityAsk, SecurityFillError, SecuritySource,
};
pub use crate::market::source::{
    BondQuoteMark, CalendarSource, CreditQuoteKind, CreditQuotes, DataSource, Demand,
    EquitySpotMark, FetchReport, FuturePriceMark, FxSpot, FxVolQuotes, Gap, MarketData,
    MarketDataSource, MarketKey, MarketKeyError, RecipeAsk, RecipeSource, SnapshotError,
    SourceError, StripKey, StripQuotes, Unresolved, conventional_pair, data_source,
    set_data_source,
};
pub use crate::market::store::{DegenerateHub, MarketKind, PinnedCurve};
pub use crate::market::store::{
    Diagnostics, LiftedMarket, MarketContext, MarketView, ProjectionKey, SigmaPin, npv, risk_with,
};
pub use crate::marketdata::MarketDataError;
pub use crate::marketdata::base_correlation::{BaseCorrelation, BaseCorrelationError};
pub use crate::marketdata::cms_spread_correlation::{
    CmsSpreadCorrelationCurve, CmsSpreadCorrelationView,
};
pub use crate::marketdata::credit_vol::{CreditVolError, CreditVolSurface, CreditVolView};
pub use crate::marketdata::future_option_vol::FutureOptionVolSurface;
pub use crate::marketdata::fx_vol::{
    DeltaConvention, DeltaQuote, FxVolError, FxVolQuote, FxVolSmile, FxVolSurface,
    smile_from_market_quotes,
};
pub use crate::marketdata::inflation_vol::{CpiVolSurface, InflationVolView, YoyVolSurface};
pub use crate::marketdata::listed_vol::{
    ArbitrageKind, ListedVolArbitrage, ListedVolError, ListedVolSlice, ListedVolSurface,
    OptionQuoteConvention, SmileDynamics, SviParameters,
};
pub use crate::marketdata::rate_vol::{
    RateSmile, RateSmileView, RateVolError, RateVolSurface, RateVolView, StrikeAxis, VolConvention,
};
pub use crate::marketdata::sabr::{
    SabrParameter, SabrRegistry, SabrVolSurface, SabrVolSurfaceTerms, SabrVolView,
};
pub use crate::models::credit::{
    Copula, RecoveryModel, basket_survival_probability, expected_tranche_loss, inv_norm_cdf,
    norm_cdf,
};
pub use crate::models::fx_option::{
    DeltaError, atm_delta_neutral_strike, delta, strike_from_delta,
};
pub use crate::models::hull_white::{HullWhiteParameters, SigmaTerm};
pub use crate::models::hw_calibration::{
    CalibratedSigma, InstrumentFit, SigmaShape, StripPoint, calibrate_hull_white,
    calibrate_hull_white_and_pin, calibrate_hull_white_joint, calibrate_hull_white_to_strip,
    market_vega, strip_from_callable,
};
pub use crate::models::lattice::{DiscretizedAsset, HullWhiteLattice, TimeGrid, compounded_oas};
pub use crate::models::repack_gap::{GapCharge, GapRow, repack_gap};
pub use crate::models::repack_sim::{
    GapLegs, GapProfileRow, SimulatedGap, SimulationSettings, simulate_repack_gap,
    simulate_repack_gap_risk,
};
pub use crate::models::sabr::{
    SabrError, SabrFormula, SabrParams, alpha_from_atm, sabr_implied_vol,
};
pub use crate::models::short_rate::{
    HullWhite, SolvedParameter, coupon_bond_option, discount_bond_affine,
    hull_white_compounded_convexity_exponent, hull_white_convexity_bias,
    hull_white_convexity_exponent, instantaneous_forward, payer_swaption, receiver_swaption,
    zero_bond_option,
};
pub use crate::products::{
    CalibrationInstrumentBuildError, FutureContract, FxSwapQuote, Locator, MeetingLocator,
    ProductBuilder, ProductFamily, SwapLegsError, SwapTemplateArg, Termination,
    TerminationParseError, WindowEnd, XccyTemplateArg, cross_currency_calibration_instruments,
    deposit_calibration_instrument, fra_calibration_instrument, future_calibration_instrument,
    fx_swap_calibration_instrument, market_data_needs, meeting_calibration_instrument,
    meeting_overnight_swap, meeting_window, par_calibration_instruments, swap_builder_on_index,
    swap_builder_on_overnight_template, swap_builder_on_template, swap_builder_on_tenor,
    swap_dates_from_tenor, swap_from_legs, swap_index_code, tenor_basis_calibration_instrument,
    turn_calibration_instrument, window_calibration_instrument,
};
pub use crate::statics::conventions::{Compounding, RateConvention, Side};
pub use crate::statics::credit_identity::{
    CreditCurveId, CreditIdParseError, CreditIndexId, DocClause, ReferenceEntity,
};
pub use crate::statics::listed_future::{FuturesExchange, ListedFutureId, ListedFutureIdError};
pub use crate::statics::money::Currency;
pub use crate::statics::securities::Seniority;
pub use crate::statics::securities::{
    AccrualRoll, BondStatic, BondStaticTerms, CouponStep, ExDivRule, FloatSwitch, LinkerTerms,
    PriceBasis, SinkingPayment,
};
pub use crate::statics::security_master::{Securities, SecurityConflict};
pub use crate::statics::templates::registry::{TemplateError, template};
// The measure presets, as a module: `presets::DV01`, `presets::PAR_LADDER`.
pub use crate::trading::presets;

// --- the contract terms ------------------------------------------------------
//
// The words a caller names to *build* an instrument, at the same altitude as the
// words for what it is worth, so a day count is named from the flat vocabulary
// rather than by module path. The block is the contract for these terms.
pub use crate::cashflows::adjustments::LagAdjustment;
pub use crate::curves::interp::Interpolation;
pub use crate::curves::spread::{FlatSpread, PiecewiseSpread};
pub use crate::curves::survival::{DensitySurvival, FlatHazard, ScaledSurvival, Survival};
pub use crate::marketdata::fixings::{FixingHistory, FixingKey, FixingStore};
pub use crate::marketdata::fx::{CurrencyPair, FxRates};
pub use crate::marketdata::intraday::{IntradayFixing, IntradayFixingError, IntradayFixings};
pub use crate::products::nds_calibration_instrument;
pub use crate::statics::calc_methods::{
    LinkerConvention, NoSingleBasis, YieldKernel, YieldQuoteConvention,
};
pub use crate::statics::conventions::{
    AccrualCompounding, BusinessDayConvention, DateGenerationRule, DayType, Frequency, NoFrequency,
    OvernightSettingsError, OvernightSpreadCompounding, RollConvention, StubPeriodType, YieldBasis,
};
pub use crate::statics::daycounts::{
    CanadianReference, DayCountError, DayCountFraction, PeriodContext,
};
pub use crate::statics::templates::registry as template_registry;
// Schedule generation is the date substrate's one composite verb, and the
// Python surface names it, so the type is vocabulary rather than plumbing.
// `ScheduleError` comes with it: it is what `Schedule::from_dates` returns, so
// a caller who can reach the constructor can reach its refusal.
pub use crate::statics::schedules::{Schedule, ScheduleBuilder, ScheduleError};
pub use crate::statics::templates::{
    AnyTemplate, FutureTemplate, MeetingNode, SwapLeg, TemplateFamily,
};
pub use crate::statics::time::period::{ForwardTenor, Period, PeriodUnit};

pub use crate::curves::binary::FxImplied;
pub use crate::curves::fit::{BondFitRow, fit_bond_curve};
pub use crate::curves::step::StepForward;
pub use crate::curves::survival::SurvivalProbability;
pub use crate::market::cms::{
    CmsRate, cms_coupon_rate, cms_leg, cms_option, cms_rate, cms_spread_coupon_rate,
    cms_spread_leg, cms_spread_option,
};
pub use crate::market::frame::{
    Aggregation, Basis, Column, ColumnKind, Factor, Label, OwnedRiskFrame, Records, RiskFrame,
    Scale, Scales, reading_records,
};
pub use crate::models::analytic::{
    BarrierKind, OptionKind, bachelier, barrier_option, black76, black76_implied_vol,
};
pub use crate::statics::imm::{cds_standard_maturity, next_cds_imm_date, prior_cds_imm_date};
pub use crate::statics::meetings::{
    CentralBank, KnotKind, MeetingId, MeetingSchedule, TurnPeriod, TurnSchedule,
};
pub use crate::statics::recipes::{
    CurveRecipe, CurveRecipes, Overlap, ProjectionSpec, RecipeSpec, RecipeSpecError, WindowSpec,
};
pub use crate::statics::templates::credit::{
    CdsTemplate, CreditIndexFamily, CreditIndexTemplate, cds_standard, cdx_na_ig, itraxx_europe,
};
pub use crate::trading::{
    Book, BookCache, BookPnlError, BumpedKind, CarryRollLeg, CarryRollReport, CreditBumpError,
    Dimension, FxMode, Horizon, HorizonParseError, How, Lens, Measure, Portfolio, PortfolioExplain,
    Preset, Request, RiskPool, Scenario, ScenarioError, ScenarioLeg, ScenarioPool, Selector,
    Sensitivity, Shift, ShiftType, SizingError, SmileComponent, Trade, TrancheInput,
    correlation_sensitivities, npv_under, quote_delta, quote_held_recovery_sensitivities,
    recovery_sensitivities, report, report_records,
};
// The index definitions: what carries the conventions of an index a caller
// names in a string, so the day count, tenor, fixing calendar and lag an index
// resolves are readable from the root. These are value types: constructing one
// registers nothing.
pub use crate::products::scheduled::ScheduledProductError;
pub use crate::statics::indices::price::IndexInterpolation;
pub use crate::statics::indices::registry::{IndexRegistryError, index_codes, register_index};
pub use crate::statics::indices::{
    AnyIndex, FxIndex, IborIndex, IborIndexTerms, IndexKind, OvernightIndex, PriceIndex,
};

// The date substrate. Every dated term in the vocabulary above — a schedule, a
// settlement, a fixing lag, an accrual — is written in these, so a caller who
// names a convention from the root has something at the root to apply it to.
// Kept as its own block: it is one layer, and it is
// the layer a caller reaches for without reaching for a market.
pub use crate::statics::calendars::{
    BusinessCenter, Calendar, CalendarAmendError, CalendarIngestError, CalendarParseError,
    CalendarSpec, DataCalendar, JointCalendar, JointCalendarRule, NullCalendar, RegisteredCalendar,
    SettlementLag, WeekendsOnly, add_period, amended, ingest_calendar, ingest_calendars,
    ingested_calendars, last_day_of_month, registered_calendars,
};
// `lookup` is not re-exported flat: three modules declare one — calendars,
// the index registry, the template registry — and a flat name could not say
// which. Each reaches the root under the spelling its Python constructor has
// instead: `index(code)` and `calendar(expression)`, beside `template(code)`.
pub use crate::statics::calendars::lookup as calendar;
pub use crate::statics::imm::{
    ImmCycle, imm_code_of, imm_code_to_dates, imm_date, is_imm_date, next_imm_date, prior_imm_date,
};
pub use crate::statics::indices::registry::lookup as index;
pub use crate::statics::time::day_of_week::{DayOfWeek, next_weekday, nth_weekday};

pub use crate::statics::counterparty::{Counterparties, Counterparty};
// The one seam every product builder and calibration helper resolves an
// effective date through. Public because a caller who wants to check their own
// date arithmetic against the engine's has to be able to ask it.
pub use crate::statics::templates::spot_effective_date;
pub use crate::statics::templates::xccy::{
    CsaSpec, IborProjection, XccyLegSide, XccySwapTemplate, XccyTemplateError,
};

pub use crate::instruments::contingent::{
    CatastropheBond, ConvertibleBond, ConvertibleRight, FloatFloatSwaption, LatticeConvertible,
};

// New exports go here, one full path per line, in no set order. The wrapped
// lists above are closed: rustfmt re-flows them, so two branches that each add
// a name to one conflict. Git merges this file line by line (`.gitattributes`).
#[rustfmt::skip]
pub use crate::{
    analytics::fx_paths::FxPathError,
    analytics::settlement_window::SettlementWindow,
    analytics::settlement_window::WindowValue,
    analytics::account_margin::AccountContribution,
    analytics::account_margin::AccountMargin,
    analytics::account_margin::AccountStress,
    analytics::account_margin::EffectiveManager,
    analytics::account_margin::ManagerAssignment,
    analytics::account_margin::MarginComparison,
    analytics::account_margin::MarginDetail,
    analytics::account_margin::MarginDifference,
    analytics::account_margin::MarginMethod,
    analytics::account_margin::MarginRulebook,
    analytics::account_margin::MarginSnapshot,
    analytics::account_margin::PortfolioCollateralRule,
    analytics::account_margin::PortfolioManagerRules,
    analytics::account_margin::PortfolioMarketRules,
    analytics::account_margin::SnapshotFigure,
    analytics::account_margin::StressEffect,
    analytics::account_margin::StressedAccountMargin,
    analytics::account_margin::Subaccount,
    analytics::account_margin::account_margin,
    analytics::account_margin::compare_margins,
    analytics::account_margin::compare_to_snapshot,
    analytics::account_margin::resolve_subaccount_manager,
    analytics::perpetual_marks::BookLevel,
    analytics::perpetual_marks::BookSide,
    analytics::perpetual_marks::ClampBound,
    analytics::perpetual_marks::ImpactNotional,
    analytics::perpetual_marks::ImpactPrices,
    analytics::perpetual_marks::MarkComparison,
    analytics::perpetual_marks::MarkError,
    analytics::perpetual_marks::MarkObservation,
    analytics::perpetual_marks::MarkProfile,
    analytics::perpetual_marks::OrderBook,
    analytics::perpetual_marks::ReconstructedMark,
    analytics::perpetual_marks::impact_prices,
    analytics::perpetual_marks::reconcile_marks,
    analytics::perpetual_marks::reconstruct_mark,
    analytics::liquidation::BreachCrossing,
    analytics::liquidation::ClosedPosition,
    analytics::liquidation::CloseoutOutcome,
    analytics::liquidation::CloseoutTerms,
    analytics::liquidation::FactorBreach,
    analytics::liquidation::LiquidationBoundary,
    analytics::liquidation::MarginFactor,
    analytics::liquidation::MarginShock,
    analytics::liquidation::MarginedAccount,
    analytics::liquidation::NoThreshold,
    analytics::liquidation::PartialClose,
    analytics::liquidation::PartialCloseout,
    analytics::liquidation::ShockRange,
    analytics::liquidation::ShockRanges,
    analytics::liquidation::ShockScope,
    analytics::liquidation::SurfacePoint,
    analytics::liquidation::liquidation_boundary,
    analytics::liquidation::partial_closeout,
    analytics::swap_credit::CreditAdjustmentError,
    analytics::swap_credit::CreditAdjustmentRequest,
    analytics::swap_credit::CreditInterval,
    analytics::swap_credit::SwapCreditAdjustments,
    analytics::swap_credit::swap_credit_adjustments,
    market::pricers::Refinancing,
    market::pricers::mortgage::MortgageModelError,
    analytics::price_distribution::PriceDistribution,
    analytics::price_distribution::PriceDistributionError,
    analytics::price_distribution::PriceMoments,
    analytics::price_distribution::PriceQuantilesError,
    calibration::option_quotes::ImpliedForward,
    calibration::option_quotes::MarketOptionQuote,
    calibration::option_quotes::OptionQuotesError,
    calibration::option_quotes::PreparedOptionChain,
    calibration::option_quotes::QuoteRules,
    calibration::option_quotes::QuoteWeighting,
    calibration::option_quotes::implied_forward,
    calibration::option_quotes::prepare_option_chain,
};

/// The version of this crate, as declared in `Cargo.toml`.
#[must_use]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
