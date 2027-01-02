//! Every closed set a caller names by string, and what it says when it says no.
//!
//! A vocabulary's accepted spellings are declared once — by `impl_vocabulary!`
//! or `impl_code_vocabulary!` — and the parser is generated from that
//! declaration. This file holds the three obligations that make the declaration
//! worth having:
//!
//! 1. **Everything advertised parses.** A message that names a spelling the
//!    parser refuses is worse than one that names nothing, because it sends the
//!    caller to a value that will fail again.
//! 2. **A rejection names the set, or names the set's shape.** A rejection that
//!    names neither leaves the caller to read the source.
//! 3. **The list below is the whole crate.** A vocabulary added to `src` and not
//!    registered here fails the completeness scan by name, so the coverage is a
//!    property of the crate rather than of whoever last edited this file.
//!
//! The third is what keeps the other two honest. Rust has no reflection, so the
//! probes must name their types in code; the scan is what stops that list going
//! stale.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use helixrs::ProductKind;
use helixrs::VocabularyParseError;
use helixrs::curves::fit::{FitWeights, FittedFormKind};
use helixrs::instruments::swaptions::CallableBy;
use helixrs::statics::templates::fx_vol::{AtmConvention, ButterflyForm};
use helixrs::{
    AccrualCompounding, Amortisation, AssetSwapKind, BondOptionEngine, BusinessDayConvention,
    CallKind, CapFloorKind, CmeMaturityRounding, CouponDiscounting, Currency, CurveReading,
    DayCountFraction, DayOfWeek, DayType, DeltaConvention, Frequency, ImmCycle, LevelInterpolation,
    OvernightSpreadCompounding, ResetCompounding, RollConvention, StrikeAxis, StripScheme,
    StubPeriodType, SwaptionEngine, SwaptionSettlement, VolConvention,
};
use helixrs::{
    BasketMethod, ColumnKind, CouponTreatment, IndexKind, LoanCollateral, ReferenceKind, RepoTier,
    TemplateFamily, XccyLegSide,
};
use helixrs::{CreditQuoteKind, IborProjection, PeriodUnit};
use helixrs::{LegRole, RepackEngine, RepackRole};

use helixrs::Direction;
use helixrs::MarginVolShock;
use helixrs::{AccrualBias, ForwardsInCouponPeriod, NumericalFix, SettlementDateFlows};

use helixrs::{Aggregation, AssetClass, Basis, Preset, QuantityKind, RiskAxis, Scale};

use helixrs::instruments::bond_derivatives::BondStrikeKind;

use helixrs::MonthObservation;
use helixrs::{
    BarrierAction, FundingDiscounting, FundingValuation, InflationReceives, LoanSide, MeetingNode,
    MoneyMarketDirection, MoneyMarketKind, Position, ProtectionSide, ReinvestmentHorizon, RepoSide,
    RepoValuation, Sensitivity, Side, TotalReturnSide, TrsCouponTreatment, TrsFunding,
};

use helixrs::Dimension;

use helixrs::statics::recipes::{Overlap, Role};

use helixrs::MarketKind;
use helixrs::StubRule;
use helixrs::{CarryRollLeg, FixingWindowRule, SwapLeg};

use helixrs::{CmsSpreadCorrelation, Interpolation, TrancheMark};

use helixrs::models::analytic::{BarrierKind, OptionKind};

use helixrs::statics::calc_methods::LinkerConvention;

use helixrs::YieldQuoteConvention;

use helixrs::statics::templates::credit::CreditIndexFamily;

use helixrs::SigmaShape;
use helixrs::statics::conventions::{Compounding, DateGenerationRule};
use helixrs::{
    AccrualOnDefault, CdsOptionStyle, CdsStrikeType, DefaultPaymentTime, ExerciseStyle,
    JointCalendarRule, PremiumStyle, ShiftType,
};

use helixrs::statics::indices::price::IndexInterpolation;

use helixrs::statics::meetings::TurnPeriod;

use helixrs::QuoteWeighting;
use helixrs::marketdata::listed_vol::{OptionQuoteConvention, SmileDynamics};
use helixrs::marketdata::sabr::{SabrParameter, SabrRegistry};
use helixrs::models::sabr::SabrFormula;
use helixrs::statics::credit_identity::DocClause;
use helixrs::statics::listed_future::FuturesExchange;

use helixrs::statics::securities::{
    BondMeasure, CouponType, PriceBasis, QuoteUnits, Seniority, StreetYieldConvention,
};

/// A spelling no vocabulary in the crate accepts, and that no open tail parses:
/// not a period, not a day of the month, not a code in any scheme.
const NOT_A_SPELLING: &str = "__not a spelling__";

/// One closed vocabulary, reduced to what the obligations need: the spellings it
/// advertises, whether a given spelling parses, and the error it produces when
/// one does not.
struct Vocabulary {
    /// The Rust type's name, as the completeness scan reads it from `src`.
    type_name: &'static str,
    /// Every spelling the vocabulary advertises. Empty for a vocabulary that
    /// carries a form instead of a list.
    accepted: &'static [&'static str],
    /// Whether a spelling parses.
    parses: fn(&str) -> bool,
    /// The rejection a spelling outside the vocabulary produces.
    reject: fn(&str) -> Option<VocabularyParseError>,
    /// The member a spelling parses to, by its variant name. `None` for a
    /// form vocabulary, whose values are not a list of members.
    member: fn(&str) -> Option<String>,
    /// What a spelling's member displays as, beside its code.
    displayed: fn(&str) -> Option<(String, String)>,
}

/// Builds a [`Vocabulary`] probe for a type whose `FromStr` a macro generated.
macro_rules! probe {
    ($ty:ty) => {
        Vocabulary {
            type_name: stringify!($ty),
            accepted: <$ty>::ACCEPTED,
            parses: |s| <$ty>::from_str(s).is_ok(),
            reject: |s| <$ty>::from_str(s).err(),
            member: |s| <$ty>::from_str(s).ok().map(|m| format!("{m:?}")),
            displayed: |s| {
                <$ty>::from_str(s)
                    .ok()
                    .map(|m| (m.to_string(), m.code().to_string()))
            },
        }
    };
    ($ty:ty, $code:expr) => {
        Vocabulary {
            type_name: stringify!($ty),
            accepted: <$ty>::ACCEPTED,
            parses: |s| <$ty>::from_str(s).is_ok(),
            reject: |s| <$ty>::from_str(s).err(),
            member: |s| <$ty>::from_str(s).ok().map(|m| format!("{m:?}")),
            displayed: |s| <$ty>::from_str(s).ok().map(|m| (m.to_string(), $code(&m))),
        }
    };
}

/// Builds a probe for a vocabulary that carries a form rather than a list, and
/// so declares no `ACCEPTED`.
macro_rules! form_probe {
    ($ty:ty) => {
        Vocabulary {
            type_name: stringify!($ty),
            accepted: &[],
            parses: |s| <$ty>::from_str(s).is_ok(),
            reject: |s| <$ty>::from_str(s).err(),
            member: |_| None,
            displayed: |s| {
                <$ty>::from_str(s)
                    .ok()
                    .map(|m| (m.to_string(), m.code().to_string()))
            },
        }
    };
}

fn vocabularies() -> Vec<Vocabulary> {
    let mut all = first_vocabularies();
    all.extend(more_vocabularies());
    all
}

fn first_vocabularies() -> Vec<Vocabulary> {
    vec![
        probe!(AccrualCompounding),
        probe!(Aggregation),
        probe!(Amortisation),
        probe!(AssetClass),
        probe!(Basis),
        probe!(JointCalendarRule),
        probe!(CdsOptionStyle),
        probe!(CdsStrikeType),
        probe!(AssetSwapKind),
        probe!(BondMeasure),
        probe!(BondOptionEngine),
        probe!(BondStrikeKind),
        probe!(AccrualOnDefault),
        probe!(AccrualBias),
        probe!(ForwardsInCouponPeriod),
        probe!(NumericalFix),
        probe!(SettlementDateFlows),
        probe!(DefaultPaymentTime),
        probe!(LegRole),
        probe!(BusinessDayConvention),
        probe!(CallKind),
        probe!(CmeMaturityRounding),
        probe!(Compounding),
        probe!(CouponType),
        probe!(CreditIndexFamily),
        probe!(DateGenerationRule),
        probe!(DeltaConvention),
        probe!(DocClause),
        probe!(Direction),
        probe!(CapFloorKind),
        probe!(CurveReading),
        probe!(DayCountFraction),
        probe!(DayOfWeek),
        probe!(DayType),
        probe!(ExerciseStyle),
        probe!(FitWeights),
        probe!(PremiumStyle),
        probe!(FuturesExchange),
        probe!(Frequency),
        probe!(FittedFormKind),
        probe!(ShiftType),
        probe!(ImmCycle),
        probe!(IndexInterpolation),
        probe!(LevelInterpolation),
        probe!(LinkerConvention),
        probe!(OvernightSpreadCompounding),
        probe!(ResetCompounding),
        probe!(MonthObservation),
        probe!(OptionKind),
        probe!(MarginVolShock),
        probe!(BarrierKind),
        // A preset is a named record: its name is its code.
        probe!(Preset, |preset: &Preset| preset.name().to_string()),
        probe!(PriceBasis),
        probe!(CouponDiscounting),
        probe!(QuantityKind),
        probe!(QuoteUnits),
        probe!(RiskAxis),
        probe!(OptionQuoteConvention),
        probe!(QuoteWeighting),
        probe!(SmileDynamics),
        probe!(SabrFormula),
        probe!(SabrParameter),
        probe!(SabrRegistry),
        probe!(RollConvention),
    ]
}

fn more_vocabularies() -> Vec<Vocabulary> {
    vec![
        probe!(Scale),
        probe!(RepackEngine),
        probe!(RepackRole),
        probe!(Seniority),
        probe!(SigmaShape),
        probe!(StripScheme),
        probe!(StrikeAxis),
        probe!(SwaptionEngine),
        probe!(SwaptionSettlement),
        probe!(CallableBy),
        probe!(Side),
        probe!(Position),
        probe!(ProtectionSide),
        probe!(TotalReturnSide),
        probe!(BarrierAction),
        probe!(Sensitivity),
        probe!(Dimension),
        probe!(MeetingNode),
        probe!(InflationReceives),
        probe!(RepoSide),
        probe!(RepoValuation),
        probe!(FundingDiscounting),
        probe!(FundingValuation),
        probe!(ReinvestmentHorizon),
        probe!(TrsCouponTreatment),
        probe!(TrsFunding),
        probe!(LoanSide),
        probe!(MoneyMarketDirection),
        probe!(MoneyMarketKind),
        probe!(StubPeriodType),
        probe!(TurnPeriod),
        probe!(VolConvention),
        probe!(StreetYieldConvention),
        probe!(YieldQuoteConvention),
        probe!(Role),
        probe!(MarketKind),
        probe!(CarryRollLeg),
        probe!(FixingWindowRule),
        probe!(SwapLeg),
        probe!(ProductKind),
        probe!(AtmConvention),
        probe!(ButterflyForm),
        probe!(CreditQuoteKind),
        probe!(IborProjection),
        probe!(PeriodUnit),
        probe!(BasketMethod),
        probe!(ColumnKind),
        probe!(CouponTreatment),
        probe!(IndexKind),
        probe!(LoanCollateral),
        probe!(ReferenceKind),
        probe!(RepoTier),
        probe!(TemplateFamily),
        probe!(XccyLegSide),
        probe!(Overlap),
        // Hand-written: `Interpolated` carries its two indices, so the macro
        // cannot declare it. It keeps the matching rule and the listing.
        probe!(StubRule),
        // Hand-written: two schemes carry parameters. Its list is derived
        // from the schemes themselves.
        probe!(Interpolation),
        // Not a closed set: ISO 4217 is ~180 codes and listing them would bury
        // the correction, so this one carries its form instead.
        form_probe!(Currency),
    ]
}

// --- the obligations -------------------------------------------------------

/// Requirement: everything a vocabulary advertises parses.
///
/// The reason this reaches every vocabulary rather than a sample: an `ACCEPTED`
/// that drifts from the parser beside it is invisible until a caller copies a
/// spelling out of an error message and it fails.
#[test]
fn every_advertised_spelling_parses() {
    let mut refused = Vec::new();
    for v in vocabularies() {
        for spelling in v.accepted {
            if !(v.parses)(spelling) {
                refused.push(format!(
                    "{}: advertises {spelling:?} and refuses it",
                    v.type_name
                ));
            }
        }
    }
    assert!(refused.is_empty(), "{}", refused.join("\n"));
}

/// Requirement: a rejection names the accepted set, or names the set's shape.
///
/// A vocabulary carrying neither fails here by name — which is what makes the
/// promise a promise rather than a habit that held wherever anyone checked.
#[test]
fn every_rejection_names_its_set_or_its_shape() {
    let mut silent = Vec::new();
    for v in vocabularies() {
        let Some(err) = (v.reject)(NOT_A_SPELLING) else {
            silent.push(format!(
                "{}: accepted {NOT_A_SPELLING:?}, so its rejection could not be read",
                v.type_name
            ));
            continue;
        };
        if err.accepted().is_empty() && err.form().is_none() {
            silent.push(format!(
                "{}: rejects without naming its accepted set or its shape",
                v.type_name
            ));
        }
    }
    assert!(silent.is_empty(), "{}", silent.join("\n"));
}

/// The rendered message carries what the error holds. Holding the set and
/// printing something else would satisfy the previous test and help nobody.
#[test]
fn the_rendered_message_carries_the_set_or_the_shape() {
    let mut mute = Vec::new();
    for v in vocabularies() {
        let Some(err) = (v.reject)(NOT_A_SPELLING) else {
            continue;
        };
        let msg = err.to_string();
        let names_input = msg.contains(NOT_A_SPELLING);
        let names_set = err.accepted().first().is_some_and(|s| msg.contains(s));
        let names_form = err.form().is_some_and(|f| msg.contains(f));
        if !names_input || !(names_set || names_form) {
            mute.push(format!("{}: {msg}", v.type_name));
        }
    }
    assert!(mute.is_empty(), "{}", mute.join("\n"));
}

/// A vocabulary with an open tail lists its names *and* names the tail. Reading
/// only the list, a caller would conclude `"6M"` is not a frequency.
#[test]
fn an_open_tail_is_named_alongside_the_list() {
    let err = Frequency::from_str(NOT_A_SPELLING).expect_err("not a frequency");
    let msg = err.to_string();
    assert!(msg.contains("SemiAnnual"), "{msg}");
    assert!(msg.contains("period code"), "{msg}");
    assert!(Frequency::from_str("6M").is_ok(), "the tail parses");

    let err = RollConvention::from_str(NOT_A_SPELLING).expect_err("not a roll convention");
    let msg = err.to_string();
    assert!(msg.contains("EOM"), "{msg}");
    assert!(msg.contains("day of the month"), "{msg}");
    assert!(RollConvention::from_str("15").is_ok(), "the tail parses");
}

/// A form-only vocabulary states the shape well enough to correct the common
/// mistake. `"usd"` fails on case; the message says so.
#[test]
fn a_form_message_corrects_the_common_mistake() {
    let err = Currency::from_str("usd").expect_err("lower case is not a currency code");
    let msg = err.to_string();
    assert!(msg.contains("usd"), "{msg}");
    assert!(msg.contains("upper case"), "names the mistake: {msg}");
    assert!(!msg.contains("AED"), "does not enumerate ISO 4217: {msg}");
}

/// The FpML vocabularies list without normalizing: `"ACT/365"` is refused
/// rather than folded into `"ACT/365.FIXED"`, and is told what it missed.
#[test]
fn an_fpml_vocabulary_lists_without_normalizing() {
    let err = DayCountFraction::from_str("ACT/365").expect_err("punctuation is significant");
    let msg = err.to_string();
    assert!(
        msg.contains("ACT/365.FIXED"),
        "names what it was one dot from: {msg}"
    );

    // Case folds; punctuation does not.
    assert!(DayCountFraction::from_str("act/365.fixed").is_ok());
    for stripped in ["ACT365FIXED", "ACT/365 FIXED", "ACT-365.FIXED"] {
        assert!(
            DayCountFraction::from_str(stripped).is_err(),
            "{stripped} must not normalize into a day count"
        );
    }
}

/// A hand-written vocabulary matches as a generated one does: case and the
/// separators `_`, `-` and space are not significant.
#[test]
fn a_hand_written_vocabulary_matches_as_a_generated_one_does() {
    for spelling in ["own_accrual", "Own_Accrual", "OWNACCRUAL", "own-accrual"] {
        assert!(
            matches!(StubRule::from_str(spelling), Ok(StubRule::OwnAccrual)),
            "{spelling}"
        );
    }
    assert!(matches!(
        StubRule::from_str("Index Tenor"),
        Ok(StubRule::IndexTenor)
    ));
    let msg = StubRule::from_str(NOT_A_SPELLING)
        .expect_err("not a stub rule")
        .to_string();
    assert!(
        msg.contains("index_tenor") && msg.contains("two tenors"),
        "{msg}"
    );

    assert_eq!(Role::from_str("FX-Swaps"), Ok(Role::FxSwaps));
    assert_eq!(Overlap::from_str(" Refuse "), Ok(Overlap::Refuse));
}

/// An interpolation scheme is named with or without separators, in any case.
#[test]
fn an_interpolation_scheme_parses_with_separators_and_case() {
    for spelling in [
        "loglinear",
        "log_linear",
        "LogLinear",
        "LOG-LINEAR",
        "Log Linear",
    ] {
        assert_eq!(
            Interpolation::from_str(spelling),
            Ok(Interpolation::LogLinear),
            "{spelling}"
        );
    }
    assert_eq!(
        Interpolation::from_str("monotone_convex"),
        Ok(Interpolation::MonotoneConvex)
    );
    assert!(Interpolation::from_str("log").is_err());
}

/// The market sentinel beside a number is read in any case; a number is
/// still a number, and anything else is refused.
#[test]
fn the_market_sentinel_is_read_in_any_case() {
    for spelling in ["Market", "market", "MARKET", " market "] {
        assert!(
            matches!(TrancheMark::from_str(spelling), Ok(TrancheMark::Market)),
            "{spelling}"
        );
        assert!(
            matches!(
                CmsSpreadCorrelation::from_str(spelling),
                Ok(CmsSpreadCorrelation::Market)
            ),
            "{spelling}"
        );
    }
    assert!(matches!(
        TrancheMark::from_str("0.4"),
        Ok(TrancheMark::Contract(v)) if v == 0.4
    ));
    assert!(matches!(
        CmsSpreadCorrelation::from_str(" 0.9"),
        Ok(CmsSpreadCorrelation::Contract(v)) if v == 0.9
    ));
    assert!(TrancheMark::from_str("mark").is_err());
    assert!(CmsSpreadCorrelation::from_str("mkt").is_err());
}

// --- completeness ----------------------------------------------------------

fn crate_src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("a readable source directory") {
        let path = entry.expect("a readable entry").path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Every type the crate declares a vocabulary for, read from the macro
/// invocations in `src`.
///
/// The invocation's first token is the type, after an optional `normalized;`
/// marker naming the match rule.
fn declared_vocabularies() -> BTreeSet<String> {
    let mut files = Vec::new();
    rust_sources(&crate_src(), &mut files);
    let mut found = BTreeSet::new();
    for file in files {
        // The macros' own definition site declares no vocabulary, and its
        // doc examples and test module would otherwise read as one.
        if file.ends_with("core/vocabulary.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&file).expect("a readable source file");
        let lines: Vec<&str> = text.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            let trimmed = line.trim();
            // A path-qualified invocation declares a vocabulary as much as an
            // imported one does.
            let invoked = trimmed.rsplit("::").next().unwrap_or(trimmed);
            if invoked != "impl_vocabulary! {" && invoked != "impl_code_vocabulary! {" {
                continue;
            }
            let header = lines.get(i + 1).expect("a macro header line").trim();
            let header = header.strip_prefix("normalized;").unwrap_or(header).trim();
            let ty = header
                .split(',')
                .next()
                .expect("a type name before the label")
                .trim();
            found.insert(ty.to_string());
        }
    }
    found
}

/// Requirement: the probe list above is the whole crate.
///
/// A vocabulary declared in `src` and absent here would be a set nothing holds
/// to the obligations, leaving the binding layer to invent its own messages
/// for it.
#[test]
fn the_probes_cover_every_declared_vocabulary() {
    let declared = declared_vocabularies();
    let probed: BTreeSet<String> = vocabularies()
        .iter()
        .map(|v| v.type_name.to_string())
        .collect();

    let unprobed: Vec<&String> = declared.difference(&probed).collect();
    assert!(
        unprobed.is_empty(),
        "declared in src and not probed here — add each to `vocabularies()`: {unprobed:?}"
    );

    // `Currency` is probed and macro-declared nowhere, by design: it carries a
    // form rather than a list. `Preset` is declared by its own table macro,
    // because a preset is a struct of values rather than a unit variant. Any
    // `StubRule` and `Interpolation` are written by hand, each with members
    // that carry values. Any
    // other unmatched probe is a stale entry.
    let stale: Vec<&String> = probed
        .difference(&declared)
        .filter(|name| {
            !matches!(
                name.as_str(),
                "Currency" | "Preset" | "StubRule" | "Interpolation"
            )
        })
        .collect();
    assert!(
        stale.is_empty(),
        "probed here and declared nowhere in src: {stale:?}"
    );
}

/// The scan can see a vocabulary the probe list omits. Without this, the
/// completeness test could pass by finding nothing at all.
#[test]
fn the_completeness_scan_finds_the_vocabularies_it_claims_to() {
    let declared = declared_vocabularies();
    assert!(
        declared.len() >= 20,
        "the scan found only {} vocabularies, so it is not reading src",
        declared.len()
    );
    for expected in [
        "DayCountFraction",
        "Frequency",
        "BusinessDayConvention",
        "DayType",
    ] {
        assert!(declared.contains(expected), "the scan missed {expected}");
    }
}

// --- the gates can fail ----------------------------------------------------

/// The names-its-set gate fails on a rejection carrying neither a list nor a
/// form.
#[test]
fn the_naming_gate_catches_a_silent_rejection() {
    let silent = VocabularyParseError::new("silent", "nope", &[]);
    assert!(silent.accepted().is_empty() && silent.form().is_none());
    let msg = silent.to_string();
    assert!(
        msg.contains("declares nowhere"),
        "a silent rejection renders as one rather than pretending: {msg}"
    );
}

/// The 31st is not a day a roll is spelled with, and the refusal says what
/// is: it quotes the spelling given and points at the month end.
#[test]
fn a_roll_on_the_thirty_first_is_refused_pointing_at_the_month_end() {
    let text = "31"
        .parse::<helixrs::RollConvention>()
        .expect_err("FpML spells no 31st")
        .to_string();
    assert!(text.contains("31") && text.contains("EOM"), "{text}");
    assert!("30".parse::<helixrs::RollConvention>().is_ok());
}

/// Every side-like enum carries a sign and its reverse through one trait, and
/// the two agree: reversing flips the sign.
#[test]
fn every_side_carries_a_sign_and_its_reverse() {
    use helixrs::{
        Direction, InflationReceives, LoanSide, MoneyMarketDirection, Position, ProtectionSide,
        RepoSide, Side, TotalReturnSide, TradeSide,
    };

    fn holds<S: TradeSide + PartialEq + std::fmt::Debug>(plus: S, minus: S) {
        assert_eq!(plus.sign(), 1.0, "{plus:?}");
        assert_eq!(minus.sign(), -1.0, "{minus:?}");
        assert_eq!(plus.reversed(), minus);
        assert_eq!(minus.reversed(), plus);
    }

    holds(Side::Payer, Side::Receiver);
    holds(Direction::Receive, Direction::Pay);
    holds(RepoSide::ReverseRepo, RepoSide::Repo);
    holds(LoanSide::Borrow, LoanSide::Lend);
    holds(MoneyMarketDirection::Lend, MoneyMarketDirection::Borrow);
    holds(InflationReceives::Inflation, InflationReceives::Fixed);
    holds(Position::Long, Position::Short);
    holds(ProtectionSide::Buyer, ProtectionSide::Seller);
    holds(TotalReturnSide::Receiver, TotalReturnSide::Payer);

    assert_eq!(Side::Payer.fixed_leg_direction(), Direction::Pay);
    assert_eq!(Side::Receiver.fixed_leg_direction(), Direction::Receive);
}

/// The conversions between vocabularies that overlap: each direction, and the
/// members with no counterpart refused rather than guessed.
#[test]
fn overlapping_vocabularies_convert() {
    use helixrs::instruments::bond_derivatives::BondStrikeKind;
    use helixrs::models::analytic::OptionKind;
    use helixrs::statics::calc_methods::YieldQuoteConvention;
    use helixrs::statics::securities::{BondMeasure, StreetYieldConvention};
    use helixrs::{CapFloorKind, PriceBasis};

    assert_eq!(OptionKind::from(CapFloorKind::Cap), OptionKind::Call);
    assert_eq!(OptionKind::from(CapFloorKind::Floor), OptionKind::Put);

    for basis in [PriceBasis::Clean, PriceBasis::Dirty] {
        assert_eq!(PriceBasis::try_from(BondStrikeKind::from(basis)), Ok(basis));
        assert_eq!(PriceBasis::try_from(BondMeasure::from(basis)), Ok(basis));
    }
    assert_eq!(
        BondStrikeKind::from(PriceBasis::Dirty),
        BondStrikeKind::Dirty
    );
    assert_eq!(
        BondMeasure::from(PriceBasis::Clean),
        BondMeasure::CleanPrice
    );
    let refused = PriceBasis::try_from(BondStrikeKind::Yield).unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("a yield strike is not a price")
    );
    assert!(PriceBasis::try_from(BondMeasure::Yield).is_err());
    assert!(
        PriceBasis::try_from(BondMeasure::Spread)
            .unwrap_err()
            .to_string()
            .contains("a spread")
    );

    for (street, quote) in [
        (
            StreetYieldConvention::Default,
            YieldQuoteConvention::Default,
        ),
        (
            StreetYieldConvention::UsStreet,
            YieldQuoteConvention::UsStreet,
        ),
        (StreetYieldConvention::DeGovt, YieldQuoteConvention::DeGovt),
        (StreetYieldConvention::UkGilt, YieldQuoteConvention::UkGilt),
    ] {
        assert_eq!(YieldQuoteConvention::from(street), quote);
    }
}

/// One exercise vocabulary, each product refusing what it cannot price and
/// naming what it can.
#[test]
fn a_product_refuses_an_exercise_style_it_cannot_price() {
    use helixrs::ExerciseStyle;

    let refused = ExerciseStyle::European
        .supported_by(
            "a callable bond",
            &[ExerciseStyle::Bermudan, ExerciseStyle::American],
        )
        .unwrap_err();
    assert_eq!(
        refused.to_string(),
        "a callable bond has no european exercise; supported styles: bermudan, american"
    );
    assert_eq!(
        ExerciseStyle::American.supported_by(
            "an FX option",
            &[ExerciseStyle::European, ExerciseStyle::American]
        ),
        Ok(ExerciseStyle::American)
    );
}

/// Every canonical code as it stood before the codes were put in one style:
/// `(type, code, member)`. A code that was canonical once is in saved
/// spreadsheets, scripts and notes, so each still parses to the member it
/// named — by normalisation where only case or a separator moved, by an alias
/// where the word itself changed.
const PRIOR_CODES: &[(&str, &str, &str)] = &[
    ("StripScheme", "constant", "ConstantBetweenQuotes"),
    ("StripScheme", "per_caplet", "PerCaplet"),
    ("Direction", "Receive", "Receive"),
    ("Direction", "Pay", "Pay"),
    ("FixingWindowRule", "value_dates", "ValueDates"),
    ("FixingWindowRule", "index_tenor", "IndexTenor"),
    ("ResetCompounding", "straight", "Straight"),
    ("ResetCompounding", "flat", "Flat"),
    ("ResetCompounding", "spread_exclusive", "SpreadExclusive"),
    ("ResetCompounding", "averaged", "Averaged"),
    ("Position", "long", "Long"),
    ("Position", "short", "Short"),
    ("ProtectionSide", "buyer", "Buyer"),
    ("ProtectionSide", "seller", "Seller"),
    ("TotalReturnSide", "receiver", "Receiver"),
    ("TotalReturnSide", "payer", "Payer"),
    ("BarrierAction", "knock_in", "KnockIn"),
    ("BarrierAction", "knock_out", "KnockOut"),
    ("FittedFormKind", "nelson_siegel", "NelsonSiegel"),
    ("FittedFormKind", "svensson", "Svensson"),
    (
        "FittedFormKind",
        "exponential_splines",
        "ExponentialSplines",
    ),
    ("FittedFormKind", "cubic_b_splines", "CubicBSplines"),
    ("FitWeights", "inverse_duration", "InverseDuration"),
    ("FitWeights", "equal", "Equal"),
    ("LevelInterpolation", "linear", "Linear"),
    ("LevelInterpolation", "log_linear", "LogLinear"),
    ("ReferenceKind", "counterparty", "Counterparty"),
    ("ReferenceKind", "security", "Security"),
    ("ReferenceKind", "credit_reference", "CreditReference"),
    ("AssetSwapKind", "par_par", "ParPar"),
    ("AssetSwapKind", "proceeds", "Proceeds"),
    ("BondStrikeKind", "clean", "Clean"),
    ("BondStrikeKind", "dirty", "Dirty"),
    ("BondStrikeKind", "yield", "Yield"),
    ("BondOptionEngine", "yield_vol", "YieldVol"),
    ("BondOptionEngine", "hull_white", "HullWhite"),
    ("RepoTier", "security", "Security"),
    ("RepoTier", "group", "Group"),
    ("RepoTier", "currency", "Currency"),
    ("CmeMaturityRounding", "month", "Month"),
    ("CmeMaturityRounding", "quarter", "Quarter"),
    ("MonthObservation", "flat", "Flat"),
    ("MonthObservation", "daily", "DailyInterpolated"),
    ("CapFloorKind", "cap", "Cap"),
    ("CapFloorKind", "floor", "Floor"),
    ("AccrualOnDefault", "proportional", "Proportional"),
    ("AccrualOnDefault", "halfway", "Halfway"),
    ("AccrualOnDefault", "none", "None"),
    ("DefaultPaymentTime", "at_default", "AtDefault"),
    ("DefaultPaymentTime", "at_period_end", "AtPeriodEnd"),
    ("DefaultPaymentTime", "at_maturity", "AtMaturity"),
    ("CdsOptionStyle", "single_name", "SingleName"),
    (
        "CdsOptionStyle",
        "front_end_protection",
        "FrontEndProtection",
    ),
    ("CdsOptionStyle", "index", "Index"),
    ("CdsStrikeType", "spread", "Spread"),
    ("CdsStrikeType", "price", "Price"),
    ("AccrualBias", "half_day", "HalfDay"),
    ("AccrualBias", "none", "None"),
    ("ForwardsInCouponPeriod", "piecewise", "Piecewise"),
    ("ForwardsInCouponPeriod", "flat", "Flat"),
    ("NumericalFix", "automatic", "Automatic"),
    ("NumericalFix", "taylor", "Taylor"),
    ("NumericalFix", "none", "None"),
    ("SettlementDateFlows", "exclude", "Exclude"),
    ("SettlementDateFlows", "include", "Include"),
    ("LegRole", "independent", "Independent"),
    ("LegRole", "contingent", "Contingent"),
    ("LegRole", "default", "Default"),
    ("LegRole", "recovery", "Recovery"),
    ("CurveReading", "discount_factor", "DiscountFactor"),
    ("CurveReading", "zero_rate", "ZeroRate"),
    ("MoneyMarketKind", "deposit", "Deposit"),
    ("MoneyMarketKind", "loan", "Loan"),
    ("MoneyMarketDirection", "lend", "Lend"),
    ("MoneyMarketDirection", "borrow", "Borrow"),
    ("Amortisation", "Straight-Line", "StraightLine"),
    ("Amortisation", "Annuity", "Annuity"),
    ("InflationReceives", "inflation", "Inflation"),
    ("InflationReceives", "fixed", "Fixed"),
    ("RepackRole", "swap_counterparty", "SwapCounterparty"),
    ("RepackRole", "noteholder", "Noteholder"),
    ("RepackEngine", "independent", "Independent"),
    ("RepackEngine", "correlated", "Correlated"),
    ("RepoSide", "repo", "Repo"),
    ("RepoSide", "reverse", "ReverseRepo"),
    ("LoanSide", "lend", "Lend"),
    ("LoanSide", "borrow", "Borrow"),
    ("CouponTreatment", "classic", "Classic"),
    ("CouponTreatment", "buy_sell_back", "BuySellBack"),
    ("LoanCollateral", "securities", "Securities"),
    ("LoanCollateral", "cash", "Cash"),
    ("SwaptionEngine", "surface", "Surface"),
    ("SwaptionEngine", "hull_white", "HullWhite"),
    ("SwaptionSettlement", "physical", "Physical"),
    ("SwaptionSettlement", "cash", "Cash"),
    ("CallableBy", "holder", "Holder"),
    ("CallableBy", "counterparty", "Counterparty"),
    ("Basis", "zero", "Zero"),
    ("Basis", "par", "Par"),
    ("Aggregation", "total", "Total"),
    ("Aggregation", "bucketed", "Bucketed"),
    ("Aggregation", "by-curve", "ByCurve"),
    ("Aggregation", "ladder", "Ladder"),
    ("ColumnKind", "text", "Text"),
    ("ColumnKind", "number", "Number"),
    ("ColumnKind", "date", "Date"),
    ("BasketMethod", "naive", "Naive"),
    ("BasketMethod", "delta_gamma", "DeltaGamma"),
    ("RiskAxis", "rate", "Rate"),
    ("RiskAxis", "credit", "Credit"),
    ("RiskAxis", "fx", "Fx"),
    ("RiskAxis", "inflation", "Inflation"),
    ("RiskAxis", "security_spread", "SecuritySpread"),
    ("RiskAxis", "repo", "Repo"),
    ("RiskAxis", "fx_vol", "FxVol"),
    ("RiskAxis", "rate_vol", "RateVol"),
    ("RiskAxis", "correlation", "Correlation"),
    ("RiskAxis", "recovery", "Recovery"),
    ("RiskAxis", "credit_vol", "CreditVol"),
    ("RiskAxis", "inflation_vol", "InflationVol"),
    ("RiskAxis", "future_price", "FuturePrice"),
    ("RiskAxis", "equity", "Equity"),
    ("RiskAxis", "equity_vol", "EquityVol"),
    ("AssetClass", "rates", "Rates"),
    ("AssetClass", "credit", "Credit"),
    ("AssetClass", "fx", "Fx"),
    ("AssetClass", "inflation", "Inflation"),
    ("AssetClass", "equity", "Equity"),
    ("QuantityKind", "rate", "Rate"),
    ("QuantityKind", "spread", "Spread"),
    ("QuantityKind", "vol", "Vol"),
    ("QuantityKind", "recovery", "Recovery"),
    ("QuantityKind", "correlation", "Correlation"),
    ("QuantityKind", "fx", "Fx"),
    ("QuantityKind", "price", "Price"),
    ("CreditQuoteKind", "spread", "Spread"),
    ("CreditQuoteKind", "quoted", "Quoted"),
    ("CreditQuoteKind", "upfront", "Upfront"),
    ("MarketKind", "discount", "Discount"),
    ("MarketKind", "projection", "Projection"),
    ("MarketKind", "repo", "Repo"),
    ("MarketKind", "security_spread", "SecuritySpread"),
    ("MarketKind", "credit", "Credit"),
    ("MarketKind", "inflation", "Inflation"),
    ("MarketKind", "fixing", "Fixing"),
    ("MarketKind", "fx", "Fx"),
    ("MarketKind", "fx_vol", "FxVol"),
    ("MarketKind", "swaption_vol", "SwaptionVol"),
    ("MarketKind", "bond_yield_vol", "BondYieldVol"),
    ("MarketKind", "cap_vol", "CapVol"),
    ("MarketKind", "credit_vol", "CreditVol"),
    ("MarketKind", "yoy_inflation_vol", "YoyInflationVol"),
    ("MarketKind", "cpi_inflation_vol", "CpiInflationVol"),
    ("MarketKind", "future_option_vol", "FutureOptionVol"),
    ("MarketKind", "equity_vol", "EquityVol"),
    ("MarketKind", "recovery", "Recovery"),
    ("MarketKind", "base_correlation", "BaseCorrelation"),
    (
        "MarketKind",
        "cms_spread_correlation",
        "CmsSpreadCorrelation",
    ),
    ("MarketKind", "basket_correlation", "BasketCorrelation"),
    ("MarketKind", "recovery_floor", "RecoveryFloor"),
    ("MarketKind", "copula_dof", "CopulaDof"),
    ("MarketKind", "future_price", "FuturePrice"),
    ("MarketKind", "equity_spot", "EquitySpot"),
    ("MarketKind", "watched", "Watched"),
    ("MarketKind", "security", "Security"),
    ("MarketKind", "bond_quote", "BondQuote"),
    ("DeltaConvention", "spot", "Spot"),
    ("DeltaConvention", "forward", "Fwd"),
    ("DeltaConvention", "spot_premium", "PaSpot"),
    ("DeltaConvention", "forward_premium", "PaFwd"),
    ("VolConvention", "normal", "Normal"),
    ("VolConvention", "lognormal", "Lognormal"),
    ("StrikeAxis", "absolute", "Absolute"),
    ("StrikeAxis", "spread_to_atm", "SpreadToAtm"),
    ("SabrParameter", "atm_vol", "AtmVol"),
    ("SabrParameter", "rho", "Rho"),
    ("SabrParameter", "nu", "Nu"),
    ("SabrRegistry", "swaption", "Swaption"),
    ("SabrRegistry", "cap", "Cap"),
    ("OptionKind", "call", "Call"),
    ("OptionKind", "put", "Put"),
    ("BarrierKind", "down_in", "DownIn"),
    ("BarrierKind", "down_out", "DownOut"),
    ("BarrierKind", "up_in", "UpIn"),
    ("BarrierKind", "up_out", "UpOut"),
    ("SigmaShape", "flat", "Flat"),
    ("SigmaShape", "piecewise", "Piecewise"),
    ("SabrFormula", "hagan_lognormal", "HaganLognormal"),
    ("SabrFormula", "hagan_normal", "HaganNormal"),
    ("SabrFormula", "normal_beta_zero", "NormalBetaZero"),
    ("YieldQuoteConvention", "Default", "Default"),
    ("YieldQuoteConvention", "UsStreet", "UsStreet"),
    ("YieldQuoteConvention", "UkGilt", "UkGilt"),
    ("YieldQuoteConvention", "DeGovt", "DeGovt"),
    ("YieldQuoteConvention", "Annual", "Annual"),
    ("YieldQuoteConvention", "SemiAnnual", "SemiAnnual"),
    ("YieldQuoteConvention", "Quarterly", "Quarterly"),
    ("YieldQuoteConvention", "Monthly", "Monthly"),
    ("YieldQuoteConvention", "Continuous", "Continuous"),
    ("YieldQuoteConvention", "Simple", "Simple"),
    ("YieldQuoteConvention", "Ise", "Ise"),
    ("YieldQuoteConvention", "JapaneseSimple", "JapaneseSimple"),
    ("LinkerConvention", "us_tips", "UsTipsReal"),
    ("LinkerConvention", "canadian_rrb", "CanadianRrb"),
    ("LinkerConvention", "uk_dmo", "UkDmo"),
    ("LinkerConvention", "anbima", "AnbimaBus252"),
    ("LinkerConvention", "aofm", "AustralianKt"),
    ("JointCalendarRule", "join_holidays", "JoinHolidays"),
    (
        "JointCalendarRule",
        "join_business_days",
        "JoinBusinessDays",
    ),
    ("AccrualCompounding", "Simple", "Simple"),
    ("AccrualCompounding", "Compounded", "Compounded"),
    ("AccrualCompounding", "Continuous", "Continuous"),
    ("Side", "payer", "Payer"),
    ("Side", "receiver", "Receiver"),
    ("DateGenerationRule", "Backward", "Backward"),
    ("DateGenerationRule", "Forward", "Forward"),
    ("DateGenerationRule", "Cds", "Cds"),
    ("DayType", "business", "Business"),
    ("DayType", "calendar", "Calendar"),
    ("OvernightSpreadCompounding", "simple", "Simple"),
    ("OvernightSpreadCompounding", "daily", "Daily"),
    ("DocClause", "CR14", "CR14"),
    ("DocClause", "MR14", "MR14"),
    ("DocClause", "MM14", "MM14"),
    ("DocClause", "XR14", "XR14"),
    ("ImmCycle", "Quarterly", "Quarterly"),
    ("ImmCycle", "Monthly", "Monthly"),
    ("IndexKind", "overnight", "Overnight"),
    ("IndexKind", "ibor", "Ibor"),
    ("IndexKind", "fx", "Fx"),
    ("IndexKind", "price", "Price"),
    ("IndexInterpolation", "Month", "Month"),
    ("IndexInterpolation", "Interpolated", "Interpolated"),
    ("FuturesExchange", "CBOT", "Cbot"),
    ("FuturesExchange", "CME", "Cme"),
    ("FuturesExchange", "EUREX", "Eurex"),
    ("FuturesExchange", "ICE", "Ice"),
    ("PremiumStyle", "futures_style", "FuturesStyle"),
    ("PremiumStyle", "paid", "Paid"),
    ("ExerciseStyle", "european", "European"),
    ("ExerciseStyle", "american", "American"),
    ("ExerciseStyle", "bermudan", "Bermudan"),
    ("TurnPeriod", "YearEnd", "YearEnd"),
    ("TurnPeriod", "QuarterEnd", "QuarterEnd"),
    ("Role", "deposit", "Deposit"),
    ("Role", "policy", "PolicyPath"),
    ("Role", "futures", "Futures"),
    ("Role", "swaps", "ParSwaps"),
    ("Role", "fx_swaps", "FxSwaps"),
    ("Role", "basis", "Basis"),
    ("Role", "fixed_float_xccy", "FixedFloatXccy"),
    ("Role", "ndf", "Ndf"),
    ("Role", "nds", "Nds"),
    ("Role", "tenor_basis", "TenorBasis"),
    ("Overlap", "trim", "Trim"),
    ("Overlap", "refuse", "Refuse"),
    ("Overlap", "allow", "Allow"),
    ("CouponType", "Fixed", "Fixed"),
    ("CouponType", "Float", "Float"),
    ("CouponType", "Struct", "Struct"),
    ("Seniority", "SeniorSec", "SeniorSec"),
    ("Seniority", "SeniorUnSec", "SeniorUnSec"),
    (
        "Seniority",
        "SeniorLossAbsorbingCapacity",
        "SeniorLossAbsorbingCapacity",
    ),
    ("Seniority", "SubTier1", "SubTier1"),
    ("Seniority", "SubTier2", "SubTier2"),
    ("Seniority", "SubLowerTier2", "SubLowerTier2"),
    ("Seniority", "SubTier3", "SubTier3"),
    ("Seniority", "Other", "Other"),
    ("CallKind", "call", "Call"),
    ("CallKind", "put", "Put"),
    ("StreetYieldConvention", "Default", "Default"),
    ("StreetYieldConvention", "UsStreet", "UsStreet"),
    ("StreetYieldConvention", "DeGovt", "DeGovt"),
    ("StreetYieldConvention", "UkGilt", "UkGilt"),
    ("BondMeasure", "CleanGrossCurrentMarketPrice", "CleanPrice"),
    ("BondMeasure", "DirtyGrossCurrentMarketPrice", "DirtyPrice"),
    ("BondMeasure", "Yield", "Yield"),
    ("BondMeasure", "CreditSpread", "Spread"),
    ("QuoteUnits", "PercentOfPar", "PercentOfPar"),
    ("QuoteUnits", "Amount", "Amount"),
    ("QuoteUnits", "BasisPoints", "BasisPoints"),
    ("PriceBasis", "clean", "Clean"),
    ("PriceBasis", "dirty", "Dirty"),
    ("CreditIndexFamily", "CDX.NA.IG", "CdxNaIg"),
    ("CreditIndexFamily", "CDX.NA.HY", "CdxNaHy"),
    ("CreditIndexFamily", "ITRAXX.EUROPE", "ItraxxEurope"),
    ("CreditIndexFamily", "ITRAXX.XOVER", "ItraxxXover"),
    ("AtmConvention", "delta_neutral", "DeltaNeutral"),
    ("ButterflyForm", "smile", "Smile"),
    ("ButterflyForm", "broker", "Broker"),
    ("MeetingNode", "window_end", "WindowEnd"),
    ("MeetingNode", "payment_date", "PaymentDate"),
    ("SwapLeg", "fixed", "Fixed"),
    ("SwapLeg", "float", "Float"),
    ("TemplateFamily", "ois", "Ois"),
    ("TemplateFamily", "meeting_ois", "MeetingOis"),
    ("TemplateFamily", "irs", "Vanilla"),
    ("TemplateFamily", "zero_coupon_swap", "Zcs"),
    ("TemplateFamily", "cross_currency_swap", "Xccy"),
    ("TemplateFamily", "fx_swap", "FxSwap"),
    ("TemplateFamily", "fx_vol", "FxVol"),
    ("TemplateFamily", "cds", "Cds"),
    ("TemplateFamily", "credit_index", "CreditIndex"),
    ("TemplateFamily", "deposit", "Deposit"),
    ("TemplateFamily", "rate_future", "Future"),
    ("TemplateFamily", "fra", "Fra"),
    ("TemplateFamily", "tenor_basis", "TenorBasis"),
    ("TemplateFamily", "total_return_swap", "Trs"),
    ("TemplateFamily", "bond", "Bond"),
    ("TemplateFamily", "swaption", "Swaption"),
    ("TemplateFamily", "ndf", "Ndf"),
    ("TemplateFamily", "nds", "Nds"),
    ("TemplateFamily", "bond_future_option", "FutureOption"),
    ("TemplateFamily", "ndo", "Ndo"),
    ("TemplateFamily", "repo", "Repo"),
    (
        "TemplateFamily",
        "float_float_swaption",
        "FloatFloatSwaption",
    ),
    ("TemplateFamily", "convertible_bond", "ConvertibleBond"),
    ("TemplateFamily", "catastrophe_bond", "CatastropheBond"),
    ("IborProjection", "index_tenor", "IndexTenor"),
    ("IborProjection", "accrual_period", "AccrualPeriod"),
    ("XccyLegSide", "leg1", "Leg1"),
    ("XccyLegSide", "leg2", "Leg2"),
    ("DayOfWeek", "Monday", "Monday"),
    ("DayOfWeek", "Tuesday", "Tuesday"),
    ("DayOfWeek", "Wednesday", "Wednesday"),
    ("DayOfWeek", "Thursday", "Thursday"),
    ("DayOfWeek", "Friday", "Friday"),
    ("DayOfWeek", "Saturday", "Saturday"),
    ("DayOfWeek", "Sunday", "Sunday"),
    ("Dimension", "name", "Name"),
    ("Dimension", "portfolio", "Portfolio"),
    ("Dimension", "desk", "Desk"),
    ("Dimension", "business", "Business"),
    ("Dimension", "trading_location", "TradingLocation"),
    ("Dimension", "accounting_treatment", "AccountingTreatment"),
    ("Sensitivity", "correlation", "Correlation"),
    ("Sensitivity", "recovery", "Recovery"),
    ("Sensitivity", "recovery-quote-held", "RecoveryQuoteHeld"),
    ("ShiftType", "relative", "Relative"),
    ("ShiftType", "absolute", "Absolute"),
    ("CarryRollLeg", "cash", "Cash"),
    ("CarryRollLeg", "carry", "Carry"),
    ("CarryRollLeg", "roll", "Roll"),
    ("CarryRollLeg", "total", "Total"),
];

#[test]
fn every_prior_canonical_code_still_parses_to_its_member() {
    let probes = vocabularies();
    let mut checked = 0;
    for (type_name, code, member) in PRIOR_CODES {
        let Some(probe) = probes.iter().find(|p| p.type_name == *type_name) else {
            panic!("{type_name} has prior codes recorded and no probe");
        };
        assert_eq!(
            (probe.member)(code).as_deref(),
            Some(*member),
            "{type_name}: the prior code {code:?} no longer names {member}"
        );
        checked += 1;
    }
    assert!(checked > 300, "the recorded list was read: {checked}");
}

/// A code the library defines is lower-case with underscores. The vocabularies
/// excepted carry an outside scheme's identifiers, which are not the library's
/// to respell.
#[test]
fn a_library_code_is_lower_case_with_underscores() {
    const OUTSIDE_SCHEMES: &[&str] = &[
        "CreditIndexFamily",    // index family names: CDX.NA.IG
        "DocClause",            // ISDA restructuring clauses: CR14
        "FuturesExchange",      // exchange acronyms: CBOT
        "Seniority",            // FpML creditSeniority scheme: SeniorUnSec
        "CouponType",           // FpML couponType scheme: Fixed
        "QuoteUnits",           // FpML price-quote-units scheme: PercentOfPar
        "BondMeasure",          // FpML asset-measure scheme: CleanGrossCurrentMarketPrice
        "YieldQuoteConvention", // the calculation-method table's own words
    ];
    let snake = |code: &str| {
        !code.is_empty()
            && code
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    };
    for (type_name, _, member) in PRIOR_CODES {
        if OUTSIDE_SCHEMES.contains(type_name) {
            continue;
        }
        let probe = vocabularies()
            .into_iter()
            .find(|p| p.type_name == *type_name)
            .expect("probed above");
        let canonical: Vec<&str> = probe
            .accepted
            .iter()
            .copied()
            .filter(|spelling| (probe.member)(spelling).as_deref() == Some(*member))
            .collect();
        assert!(
            canonical.iter().any(|c| snake(c)),
            "{type_name}::{member} has no lower-case code among {canonical:?}"
        );
    }
}

/// A vocabulary value displays as its canonical code: `to_string()` is
/// `code()` for the member every advertised spelling names, in every
/// vocabulary probed here.
#[test]
fn every_member_displays_as_its_code() {
    let mut checked = 0;
    for vocabulary in vocabularies() {
        for spelling in vocabulary.accepted {
            let (displayed, code) = (vocabulary.displayed)(spelling)
                .unwrap_or_else(|| panic!("{}: {spelling:?} parses", vocabulary.type_name));
            assert_eq!(displayed, code, "{}", vocabulary.type_name);
            checked += 1;
        }
    }
    assert!(checked > 400, "the vocabularies were read: {checked}");
}
