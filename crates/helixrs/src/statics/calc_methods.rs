//! vendor calc-type registry — the `VendorCalcMethod` convention bundles.
//!
//! The **Calc Type** field encodes, per market, how a bond's
//! analytics are conventioned: the coupon accrual basis, the (possibly
//! different) accrued-interest basis, the ex-dividend rule, and the yield quote
//! method. The registry describes the supported subset and flags pending
//! conventions. The quote tests use synthetic cash flows. Unknown codes
//! return an error.
//! (The full vendor list spans warrants, preferreds, loans, floaters, and
//! Bradys; only bond codes belong here, each tagged with the instrument kind
//! it applies to.)
//!
//! Deliberately **excluded** (structure not representable
//! — a wrong booking is worse than a missing row): preferred / preference
//! shares (56, 57, 103, 104, 192, 721), warrants (125, 126, 199), partly-paid
//! (59), sinking-fund / amortizing (77, 785 — the product exists, as a
//! [`FixedRateBond`](crate::instruments::bonds::FixedRateBond) with a notional
//! profile, but the static carries no schedule to build one from), stepped /
//! multi-coupon schedules (133, 720), Indonesian fix-to-float (742), Brady
//! MCF / Russian IANs (772), callable interest-at-maturity (791),
//! long-last-coupon schedules (241 — the backward
//! short-stub schedule generator cannot produce a merged final period),
//! zero-redemption interest-only strips (276 — `FixedRateBond` always
//! redeems face), Canadian / special multi-coupon steps (292, 320), inverse
//! floaters (303, 305 — fixed-rate-minus-benchmark coupons), long-last
//! coupons also at 327 (373 is registered: a static states its penultimate
//! coupon),
//! FX-linked cashflows (1409 FX-linked notes, 1451 Israel Gilboa USD/ILS
//! coupons), intra-period sinking factors (1459).
//!
//! The **pay-in-kind** family is unregistered for three different reasons, and
//! the distinction is deliberate — a user who hits one needs to know which
//! boundary they crossed. The structure itself is representable:
//! [`PaymentInKindBond`](crate::instruments::pik::PaymentInKindBond)
//! books a fixed-rate PIK through the contractual-accretion seam.
//!
//! - **111** (pay-in-kind) — *convention not yet confirmed*. The instrument is
//!   supported, but a registry row must state the accretion convention (rate,
//!   frequency, day count, and quote basis) rather than guess it. Until that
//!   convention is confirmed the code stays unregistered and
//!   a PIK is booked through its own constructor. Not a statement about the
//!   structure.
//! - **212** (% PIK preferred) — *elective*. Whether a period pays cash or
//!   capitalises is issuer discretion carried as trade state, not a contractual
//!   formula a static convention bundle can express.
//! - **1423, 1445** (pay-in-kind floats and toggles) — *rate-dependent or
//!   elective*. A capitalisation rate driven by a forecast index makes the
//!   accreted face a function of market data, which the build-once bond
//!   cashflow model cannot hold safely (the coupons would re-derive on a curve
//!   bump while the face denominating every price and accrued quantity went
//!   stale).
//!
//! None of these three is "not modelled"; all are scoped out with a stated
//! obstacle.
//!
//! Inflation-linked calc types carry the `InflationLinked` kind and book
//! through [`InflationLinkedBond`](crate::instruments::bonds::InflationLinkedBond)
//! materialisation. Graduated rows (44, 175, 314, 1193, 1195, plus the
//! reserved-internal TIPS/RRB rows) also resolve a [`LinkerConvention`].
//!
//! Both halves of the convention layer dispatch. [`YieldQuoteMethod`]
//! resolves to a [`YieldKernel`] the nominal yield-space entry points evaluate,
//! and [`LinkerConvention`] resolves to the per-market quote arithmetic in
//! [`instruments::bonds::linker`](crate::instruments::bonds::linker). Each
//! selects how a security is *quoted*; neither is read when one is priced.
//!
//! The top of the code space (65000+) is **reserved internal**: library-assigned
//! codes for US TIPS (which also resolve under vendor code 621) and Canadian
//! RRBs (no confirmed vendor code). They are swappable — when the security
//! master supplies the vendor code, the row moves and the constant follows.

use crate::core::vocabulary::impl_vocabulary;
use crate::statics::conventions::DayType;
use crate::statics::conventions::{Frequency, YieldBasis};
use crate::statics::daycounts::DayCountFraction;
use crate::statics::securities::{ExDivRule, StreetYieldConvention};

/// The instrument kind a calc-type code applies to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BondKind {
    /// A fixed-coupon bullet bond (`BondStatic` → `FixedRateBond`).
    FixedBullet,
    /// A floating-rate bond (`FloatingRateNote`).
    FloatingRate,
    /// An inflation-linked bond (`InflationLinkedBond`).
    InflationLinked,
    /// Any structure — street-family codes (999) that apply across fixed and
    /// floating bonds.
    Any,
}

/// The market's primary yield quote convention.
///
/// This is the *name* a market gives its quote; [`YieldKernel`] is the
/// arithmetic it resolves to, via [`YieldQuoteMethod::kernel`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum YieldQuoteMethod {
    /// Periodic compounding, at whatever frequency the bond's
    /// [`StreetYieldConvention`] quotes on.
    Compound,
    /// The Japanese simple yield (JGBs, code 51): a closed form in the clean
    /// price, not a discounting relationship.
    JapaneseSimple,
    /// Periodic compounding except in the last coupon period, where the
    /// yield is simple interest on ACT/365: the Turkish ISE definition (code
    /// 1014) and the South African one (368).
    FinalPeriodSimple,
    /// Money-market simple interest — the zero-coupon / interest-at-maturity
    /// families (990, 994).
    SimpleInterest,
    /// Periodic compounding once a year, whatever the bond pays: the yield
    /// Italian Treasury bonds (code 523) are quoted on, semi-annual coupons
    /// and all.
    AnnualCompound,
    /// The US Treasury post-auction street convention (code 102): periodic
    /// compounding, except in the last coupon period, where the yield is
    /// simple interest on the bond's own day count.
    StreetFinalSimple,
    /// The US Treasury bill's bond-equivalent yield (code 5): simple interest
    /// on the days in the year up to half a year to maturity, the Treasury's
    /// quadratic beyond it.
    TreasuryBill,
}

/// The arithmetic a [`YieldQuoteMethod`] resolves to.
///
/// There are five, and the count is kept small on purpose. Most of what the
/// market calls a distinct yield convention is the crate's single price/yield
/// body at a different [`YieldBasis`]; the other four are genuinely something
/// else, and each is named here rather than hidden inside another basis field.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum YieldKernel {
    /// The price/yield body at this basis. Serves periodic compounding and
    /// money-market simple interest, and is both arms of [`Self::Ise`].
    Discounted(YieldBasis),
    /// The ISE convention (calc 1014): [`Self::Discounted`] at the bond's own
    /// basis before the final coupon period, and at simple interest over
    /// ACT/365 inside it — where exactly one flow remains, so the "closed form"
    /// the market quotes *is* the body with a single term.
    ///
    /// Settlement decides which arm applies, so this cannot be one basis.
    Ise,
    /// The Japanese simple yield: `(c·100 + (100 − clean)/n) / clean`.
    ///
    /// The one true outsider. It is linear in the **clean** price, discounts
    /// nothing, and inverts in closed form both ways — so it never reaches the
    /// body and never reaches a solver.
    JapaneseSimple,
    /// [`Self::Discounted`] at the bond's own compounding before the final
    /// coupon period, and at simple interest on the bond's own day count inside
    /// it: the US Treasury post-auction street convention. Unlike [`Self::Ise`],
    /// the final period is measured on the bond's day count, not ACT/365.
    StreetFinalSimple,
    /// The US Treasury bill's bond-equivalent yield (31 CFR 356, Appendix B):
    /// with `r` days to maturity in a year of `y` days (366 when a 29 February
    /// falls in the year after settlement), simple interest `(100/P − 1)·y/r`
    /// up to half a year, and beyond it the root of
    /// `P·(1 + i/2)·(1 + i·(r/y − ½)) = 100`. Closed form both ways.
    TreasuryBill,
}

impl YieldQuoteMethod {
    /// The kernel this quote method evaluates through, for a bond paying at
    /// `bond_frequency` and quoting under `convention`.
    ///
    /// `convention` is read only by [`Self::Compound`]: the street conventions
    /// vary the compounding *frequency*, which is meaningless once a method has
    /// chosen simple interest or abandoned discounting altogether.
    #[must_use]
    pub fn kernel(
        self,
        bond_frequency: Frequency,
        convention: StreetYieldConvention,
    ) -> YieldKernel {
        match self {
            YieldQuoteMethod::Compound => YieldKernel::Discounted(convention.basis(bond_frequency)),
            YieldQuoteMethod::SimpleInterest => YieldKernel::Discounted(YieldBasis::simple()),
            YieldQuoteMethod::FinalPeriodSimple => YieldKernel::Ise,
            YieldQuoteMethod::JapaneseSimple => YieldKernel::JapaneseSimple,
            YieldQuoteMethod::TreasuryBill => YieldKernel::TreasuryBill,
            YieldQuoteMethod::StreetFinalSimple => YieldKernel::StreetFinalSimple,
            YieldQuoteMethod::AnnualCompound => {
                YieldKernel::Discounted(YieldBasis::compounded_at(1.0))
            }
        }
    }
}

/// The convention a **quoted** yield is stated under, by the one name a caller
/// gives it.
///
/// A caller naming a yield says one word — `"ust"`, `"semiannual"`,
/// `"continuous"`, `"jgb"` — and that word may be a street convention (a
/// [`StreetYieldConvention`], compounding at the market's frequency), a fixed
/// compounding, or one of the two [`YieldQuoteMethod`]s that are not a
/// discounting relationship at all. This vocabulary is that word: one closed
/// set, so the spellings a rejection advertises and the spellings the parser
/// takes cannot drift, and so a caller can hold the value rather than the
/// string. It *resolves* through the two types above and adds no arithmetic of
/// its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum YieldQuoteConvention {
    /// The bond's own payment frequency under periodic compounding.
    Default,
    /// US Treasury street convention: semiannual periodic compounding.
    UsStreet,
    /// UK gilt convention: semiannual periodic compounding.
    UkGilt,
    /// German government convention: annual periodic compounding.
    DeGovt,
    /// Periodic compounding once a year, whatever the bond pays.
    Annual,
    /// Periodic compounding twice a year, whatever the bond pays.
    SemiAnnual,
    /// Periodic compounding four times a year, whatever the bond pays.
    Quarterly,
    /// Periodic compounding twelve times a year, whatever the bond pays.
    Monthly,
    /// Continuous compounding.
    Continuous,
    /// Money-market simple interest: no compounding at all.
    Simple,
    /// The ISE (Turkish) convention: [`YieldKernel::Ise`].
    Ise,
    /// The Japanese simple yield: [`YieldKernel::JapaneseSimple`].
    JapaneseSimple,
}

impl_vocabulary! {
    YieldQuoteConvention, "yield convention";
    Default        => "Default", ["own"];
    UsStreet       => "UsStreet", ["ust"];
    UkGilt         => "UkGilt", ["gilt"];
    DeGovt         => "DeGovt", ["bund"];
    Annual         => "Annual";
    SemiAnnual     => "SemiAnnual";
    Quarterly      => "Quarterly";
    Monthly        => "Monthly";
    Continuous     => "Continuous";
    Simple         => "Simple";
    Ise            => "Ise", ["turkish"];
    JapaneseSimple => "JapaneseSimple", ["jgb"];
}

impl YieldQuoteConvention {
    /// The kernel this convention evaluates through, for a bond paying at
    /// `bond_frequency`.
    #[must_use]
    pub fn kernel(self, bond_frequency: Frequency) -> YieldKernel {
        use YieldQuoteConvention as C;
        match self {
            C::Default => {
                YieldQuoteMethod::Compound.kernel(bond_frequency, StreetYieldConvention::Default)
            }
            C::UsStreet => {
                YieldQuoteMethod::Compound.kernel(bond_frequency, StreetYieldConvention::UsStreet)
            }
            C::UkGilt => {
                YieldQuoteMethod::Compound.kernel(bond_frequency, StreetYieldConvention::UkGilt)
            }
            C::DeGovt => {
                YieldQuoteMethod::Compound.kernel(bond_frequency, StreetYieldConvention::DeGovt)
            }
            C::Annual => YieldKernel::Discounted(YieldBasis::compounded_at(1.0)),
            C::SemiAnnual => YieldKernel::Discounted(YieldBasis::compounded_at(2.0)),
            C::Quarterly => YieldKernel::Discounted(YieldBasis::compounded_at(4.0)),
            C::Monthly => YieldKernel::Discounted(YieldBasis::compounded_at(12.0)),
            C::Continuous => YieldKernel::Discounted(YieldBasis::continuous()),
            C::Simple => YieldQuoteMethod::SimpleInterest
                .kernel(bond_frequency, StreetYieldConvention::Default),
            C::Ise => YieldQuoteMethod::FinalPeriodSimple
                .kernel(bond_frequency, StreetYieldConvention::Default),
            C::JapaneseSimple => YieldQuoteMethod::JapaneseSimple
                .kernel(bond_frequency, StreetYieldConvention::Default),
        }
    }

    /// The single compounding basis this convention quotes on, where it has
    /// one. `None` for [`Ise`](Self::Ise) and
    /// [`JapaneseSimple`](Self::JapaneseSimple), whose arithmetic is not one
    /// basis: a reading that needs a basis — a duration, a convexity — refuses
    /// them by name rather than picking one for the caller.
    #[must_use]
    pub fn basis(self, bond_frequency: Frequency) -> Option<YieldBasis> {
        match self.kernel(bond_frequency) {
            YieldKernel::Discounted(basis) => Some(basis),
            _ => None,
        }
    }

    /// The kernel this convention names on a bond of `bond_frequency`, with a
    /// discounted kernel re-based on `day_count` where one is given. The
    /// resolution a bond's `price` and `yield_` take their convention
    /// through, on both surfaces; a kernel that is not a single discounting
    /// (ISE, JGB) carries no basis to re-base and is returned as it is.
    #[must_use]
    pub fn kernel_on(
        self,
        bond_frequency: Frequency,
        day_count: Option<crate::statics::daycounts::DayCountFraction>,
    ) -> YieldKernel {
        match (self.kernel(bond_frequency), day_count) {
            (YieldKernel::Discounted(basis), Some(day_count)) => {
                YieldKernel::Discounted(basis.on(day_count))
            }
            (kernel, _) => kernel,
        }
    }

    /// The single compounding basis this convention resolves to, re-based on
    /// `day_count` where one is given — what a yield moment needs, since a
    /// duration is a derivative under one discounting.
    ///
    /// # Errors
    /// [`NoSingleBasis`] for a convention whose kernel is not one discounting
    /// (ISE, JGB), naming the convention and the ones that would serve.
    pub fn basis_on(
        self,
        bond_frequency: Frequency,
        day_count: Option<crate::statics::daycounts::DayCountFraction>,
    ) -> Result<YieldBasis, NoSingleBasis> {
        match self.kernel_on(bond_frequency, day_count) {
            YieldKernel::Discounted(basis) => Ok(basis),
            _ => Err(NoSingleBasis {
                convention: self.code(),
            }),
        }
    }
}

/// A yield convention asked for a reading that needs one compounding basis
/// when its kernel has none — the ISE and JGB simple-yield conventions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoSingleBasis {
    convention: &'static str,
}

impl NoSingleBasis {
    /// The convention's code.
    #[must_use]
    pub fn convention(&self) -> &'static str {
        self.convention
    }
}

impl std::fmt::Display for NoSingleBasis {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} is a yield convention with no single compounding basis, and this reading needs \
             one; name a compounding (SemiAnnual, Continuous, …) or a street convention \
             (UsStreet, UkGilt, DeGovt)",
            self.convention
        )
    }
}

impl std::error::Error for NoSingleBasis {}

#[cfg(test)]
mod yield_quote_convention_tests {
    use super::*;
    use std::str::FromStr;

    /// The day-count override re-bases a discounted kernel and leaves a
    /// simple-yield kernel alone; a basis is refused where there is none.
    #[test]
    fn the_override_rebases_a_discounted_kernel_only() {
        use crate::statics::daycounts::DayCountFraction;
        let semi = Frequency::SemiAnnual;
        let ust = YieldQuoteConvention::from_str("ust").unwrap();
        let YieldKernel::Discounted(rebased) = ust.kernel_on(semi, Some(DayCountFraction::Act360))
        else {
            panic!("a street convention discounts")
        };
        assert_eq!(rebased.day_count, Some(DayCountFraction::Act360));
        assert_eq!(ust.kernel_on(semi, None), ust.kernel(semi));
        let ise = YieldQuoteConvention::from_str("ise").unwrap();
        assert_eq!(
            ise.kernel_on(semi, Some(DayCountFraction::Act360)),
            YieldKernel::Ise
        );
        assert_eq!(ust.basis_on(semi, None).unwrap(), ust.basis(semi).unwrap());
        let refused = ise.basis_on(semi, None).unwrap_err();
        assert_eq!(refused.convention(), "Ise");
        assert!(refused.to_string().contains("no single compounding basis"));
    }

    fn periodic(kernel: YieldKernel) -> f64 {
        match kernel {
            YieldKernel::Discounted(b) => b.per_year,
            other => panic!("expected a discounted kernel, got {other:?}"),
        }
    }

    #[test]
    fn every_spelling_resolves_to_the_kernel_the_table_gave() {
        let semi = Frequency::SemiAnnual;
        assert_eq!(
            periodic(YieldQuoteConvention::from_str("ust").unwrap().kernel(semi)),
            2.0
        );
        assert_eq!(
            periodic(
                YieldQuoteConvention::from_str("us_street")
                    .unwrap()
                    .kernel(semi)
            ),
            2.0
        );
        assert_eq!(
            periodic(YieldQuoteConvention::from_str("bund").unwrap().kernel(semi)),
            1.0
        );
        assert_eq!(
            periodic(
                YieldQuoteConvention::from_str("gilt")
                    .unwrap()
                    .kernel(Frequency::Annual)
            ),
            2.0
        );
        assert_eq!(
            periodic(
                YieldQuoteConvention::from_str("default")
                    .unwrap()
                    .kernel(Frequency::Quarterly)
            ),
            4.0
        );
        assert_eq!(
            periodic(
                YieldQuoteConvention::from_str("own")
                    .unwrap()
                    .kernel(Frequency::Annual)
            ),
            1.0
        );
        assert_eq!(
            periodic(
                YieldQuoteConvention::from_str("semiannual")
                    .unwrap()
                    .kernel(Frequency::Annual)
            ),
            2.0
        );
        assert_eq!(
            periodic(
                YieldQuoteConvention::from_str("monthly")
                    .unwrap()
                    .kernel(semi)
            ),
            12.0
        );
        assert_eq!(
            YieldQuoteConvention::from_str("continuous")
                .unwrap()
                .kernel(semi),
            YieldKernel::Discounted(YieldBasis::continuous())
        );
        assert_eq!(
            YieldQuoteConvention::from_str("simple")
                .unwrap()
                .kernel(semi),
            YieldKernel::Discounted(YieldBasis::simple())
        );
        assert_eq!(
            YieldQuoteConvention::from_str("ise").unwrap().kernel(semi),
            YieldKernel::Ise
        );
        assert_eq!(
            YieldQuoteConvention::from_str("turkish")
                .unwrap()
                .kernel(semi),
            YieldKernel::Ise
        );
        assert_eq!(
            YieldQuoteConvention::from_str("jgb").unwrap().kernel(semi),
            YieldKernel::JapaneseSimple
        );
        assert_eq!(
            YieldQuoteConvention::from_str("japanese_simple")
                .unwrap()
                .kernel(semi),
            YieldKernel::JapaneseSimple
        );
    }

    #[test]
    fn only_the_two_methods_have_no_single_basis() {
        for c in [
            YieldQuoteConvention::Default,
            YieldQuoteConvention::UsStreet,
            YieldQuoteConvention::Continuous,
            YieldQuoteConvention::Simple,
        ] {
            assert!(c.basis(Frequency::SemiAnnual).is_some(), "{c:?}");
        }
        assert!(
            YieldQuoteConvention::Ise
                .basis(Frequency::SemiAnnual)
                .is_none()
        );
        assert!(
            YieldQuoteConvention::JapaneseSimple
                .basis(Frequency::SemiAnnual)
                .is_none()
        );
    }

    #[test]
    fn a_rejection_names_the_whole_set() {
        let err = YieldQuoteConvention::from_str("sideways")
            .unwrap_err()
            .to_string();
        for spelling in [
            "yield convention",
            "UsStreet",
            "ust",
            "Ise",
            "jgb",
            "Continuous",
        ] {
            assert!(err.contains(spelling), "{err}");
        }
    }
}

/// The per-market linker street convention a graduated inflation-linked row
/// resolves to — the linker analogue of [`StreetYieldConvention`] for nominal street
/// yields.
///
/// **Dispatched.** Every variant here reaches quote arithmetic in
/// [`instruments::bonds::linker`](crate::instruments::bonds::linker): a
/// reference-index observation and rounding chain per market, the real-yield
/// quartet for TIPS/RRB/UK-three-month, the UK money quote at eight months, the
/// ANBIMA BUS/252 chain, and the Australian `Kt` recursion.
///
/// It selects a **quote**, never a value. An inflation-linked bond's price
/// comes from the index at a plainly lagged date and reads none of this — the
/// same split a nominal bond has between curve-space and yield-space.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LinkerConvention {
    /// US TIPS: semiannual real yield on real flows, 3-month lag with
    /// daily-interpolated reference CPI, **deflation floor on redemption**.
    UsTipsReal,
    /// Canadian Real Return Bonds: the TIPS mechanics (semiannual real yield,
    /// 3-month lag, daily-interpolated reference CPI) **without** a deflation
    /// floor — RRB principal deflates below par.
    CanadianRrb,
    /// UK DMO index-linked gilts: money yield / real yield per the DMO
    /// methodology, the 8-month-lag (flat monthly observation) and 3-month-lag
    /// generations selected by the static's indexation lag. No floor.
    UkDmo,
    /// Australian capital-indexed bonds: the Kt quarterly indexation-factor
    /// chain (published rounding) and price-per-100 from real yield. No floor.
    AustralianKt,
    /// Brazilian NTN-B/NTN-C: BUS/252 discounting of real flows, VNA scaling,
    /// ANBIMA truncation/rounding chain. No floor.
    AnbimaBus252,
}

impl_vocabulary! {
    LinkerConvention, "linker convention";
    UsTipsReal   => "us_tips", ["tips"];
    CanadianRrb  => "canadian_rrb", ["rrb"];
    UkDmo        => "uk_dmo", ["gilt"];
    AnbimaBus252 => "anbima", ["ntnb"];
    AustralianKt => "aofm", ["australian"];
}

impl LinkerConvention {
    /// Human label used in analytics errors.
    pub fn label(self) -> &'static str {
        match self {
            LinkerConvention::UsTipsReal => "US TIPS real-yield",
            LinkerConvention::CanadianRrb => "Canadian RRB",
            LinkerConvention::UkDmo => "UK DMO",
            LinkerConvention::AustralianKt => "Australian capital-indexed",
            LinkerConvention::AnbimaBus252 => "ANBIMA BUS/252",
        }
    }
}

/// Reserved-internal calc code for US TIPS (swappable — see the module docs).
pub(crate) const CALC_US_TIPS: u16 = 65001;
/// Reserved-internal calc code for Canadian Real Return Bonds (no confirmed
/// vendor code; swappable — see the module docs).
pub(crate) const CALC_CANADIAN_RRB: u16 = 65002;

/// The convention bundle a calc-type code resolves to.
///
/// `FixedRateBond::from_static` applies three parts of it: the ex-div rule
/// (where the static states none), the accrued-basis override, and the quote
/// method (where it is not plain compounding: a compounding type changes no
/// number). The coupon basis is **not** applied: the static's day count
/// states it, since one code (1, street) covers ICMA governments and 30/360
/// corporates alike. A caller translating a security's day count that is
/// the *accrued* basis (a SAGB's "ACT/365") states the coupon basis here as
/// the static's day count. The yield convention is the static's own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalcConventions {
    /// The coupon accrual basis (drives coupon amounts and the yield-space
    /// time measure). `None` ⇒ the static's own day count is preserved — the
    /// zero-coupon families (990, 994) whose basis is bond-specific.
    pub coupon_day_count: Option<DayCountFraction>,
    /// The accrued-interest basis, when it differs from the coupon basis
    /// (JGB: `NL/365`; SAGB: `ACT/365.FIXED`).
    pub accrued_day_count: Option<DayCountFraction>,
    /// The decimal places accrued interest per 100 is rounded to, where the
    /// market publishes it rounded (Polish government bonds: 3; Hungarian: 4).
    pub accrued_decimals: Option<u8>,
    /// The roll the market's coupon dates take off non-business days, where
    /// they roll: the convention and the business center whose calendar it
    /// rolls on. A static stating its own roll wins.
    pub accrual_roll: Option<(
        crate::statics::conventions::BusinessDayConvention,
        crate::statics::calendars::BusinessCenter,
    )>,
    /// The ex-dividend rule, when the market trades ex-div.
    pub ex_div: Option<ExDivRule>,
    /// The street compounding convention quoted yields use.
    pub yield_convention: StreetYieldConvention,
    /// The market's primary yield quote convention; the compound `ytm` stays
    /// available for every bond.
    pub quote_method: YieldQuoteMethod,
    /// The linker street convention, on graduated inflation-linked rows only
    /// (`None` on nominal rows and on carriage-only linker rows, whose street
    /// analytics fail loud).
    pub linker: Option<LinkerConvention>,
}

/// Whether a calc type's convention is fully pinned.
///
/// The registry books every code it resolves, but for some rows part of the
/// convention — a rounding tail, a tax mode, a projection method — awaits
/// independent confirmation. That part is not guessed at: the row books what
/// is pinned and says, here, what is not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConventionStatus {
    /// Every convention the row books is pinned.
    Pinned,
    /// Part of the convention awaits independent confirmation; the text names
    /// that part.
    Pending(&'static str),
}

impl ConventionStatus {
    /// Whether the whole convention is pinned.
    #[must_use]
    pub fn is_pinned(self) -> bool {
        matches!(self, ConventionStatus::Pinned)
    }
}

/// Every code whose convention partly awaits independent confirmation, and
/// what is outstanding — in ascending code order, matching the row
/// comments in [`VendorCalcMethod::from_code`]. A test re-derives the set
/// from those comments, so a new PENDING note without a row here, or a row
/// whose note has gone, fails by code.
const PENDING_PINS: &[(u16, &str)] = &[
    (
        46,
        "PENDING CONFIRMATION: G33 accuracy/truncation rules, last-period simple yield, no long/short stub adjustment.",
    ),
    (
        48,
        "PENDING CONFIRMATION: the long-accrual cap variant (1 − days-to-next/(365/f)), last-period/zero simple yield on ACT/365, business-day maturity discounting, odd periods, sinking average life.",
    ),
    (
        51,
        "short/long/retail first-coupon cashflows use face · annual · (days ± 1)/365 formulas — all PENDING CONFIRMATION alongside the JSDA compound basis.",
    ),
    (
        52,
        "PENDING CONFIRMATION: the BOJ short-first-coupon formula, STRIPS simple yield under six months.",
    ),
    (
        60,
        "PENDING CONFIRMATION: Moosmuller yield display (see 190/228).",
    ),
    (89, "T+2 — rounding PENDING CONFIRMATION."),
    (
        101,
        "PENDING CONFIRMATION: CD compounding, 6dp price rounding.",
    ),
    (
        119,
        "PENDING CONFIRMATION: last-period simple, the withholding-tax adjusted cashflow formulas (25% pre-March-1990 / 10% after).",
    ),
    (
        127,
        "PENDING CONFIRMATION: 4dp truncation, the pre-Nov-2015 five-business-day trade suspension.",
    ),
    (
        129,
        "French BTAN accrued rounds to 7dp, THB securities to 6dp (PENDING);",
    ),
    (135, "PENDING CONFIRMATION: the tax-adjusted yield/accrual."),
    (
        164,
        "PENDING CONFIRMATION: MSRB G33 accuracy and truncation rules.",
    ),
    (
        180,
        "PENDING CONFIRMATION: the pre-1998 ACT/365 history and T+2/T+3 windows.",
    ),
    (
        183,
        "PENDING CONFIRMATION: that 30/360-reference coupon basis (not expressible yet) and the 14-calendar-day ex-div (pre-April-2015 rule set).",
    ),
    (
        190,
        "PENDING CONFIRMATION: the Moosmuller yield method itself.",
    ),
    (
        195,
        "PENDING CONFIRMATION: the NZ indexation factor and quote conventions.",
    ),
    (
        216,
        "PENDING CONFIRMATION: that split basis (not yet expressible as a single day count).",
    ),
    (219, "PENDING CONFIRMATION: that yield method."),
    (
        227,
        "PENDING CONFIRMATION: discount-margin valuation (CFR title-31 formula), the auction effective-period / re-opening lockout rules, 6dp WI and 9dp rounding;",
    ),
    (228, "PENDING CONFIRMATION: the Moosmuller method."),
    (
        233,
        "PENDING CONFIRMATION: all of the above plus gross/net tax.",
    ),
    (
        284,
        "FNMA Australian-dollar global bonds: \"goes 1-day ex-dividend\" — the day basis (business vs calendar) is not confirmed, so the lag stays PENDING CONFIRMATION and per-bond static data meanwhile.",
    ),
    (299, "PENDING CONFIRMATION: the extra-day first coupon."),
    (
        311,
        "The \"14-day\" rule carries no stated basis — CALENDAR days is assumed here (Swedish-row precedent) and PENDING CONFIRMATION.",
    ),
    (
        324,
        "Japanese non-government fixed-rate bonds quoting the Japanese simple yield: NL/365 basis (switching to ACT/365 when under one calendar year to maturity — PENDING), price and yield truncated to 3dp, Feb-29 counted, T+2 post July-2020, bank-debenture odd-coupon A/365 formulas (PENDING).",
    ),
    (335, "Netting tax and commission remains PENDING."),
    (
        343,
        "Calc-48 Canadian issues sold with settlement before the interest accrual date (trade without accrued for a few days — PENDING);",
    ),
    (
        356,
        "the pre-2001 ISMA 30/360 accrued method is PENDING (issue-date conditional).",
    ),
    (
        364,
        "Swedish government/corporate: annual compounding regardless of coupon frequency, last period simple (PENDING);",
    ),
    (
        377,
        "Pre-1987 French corporates: generates pre-tax (\"super brut\") yields — tax display PENDING.",
    ),
    (393, "accrued truncated, not rounded (PENDING)."),
    (
        523,
        "Italian Treasury bonds (BTPs): semi-annual coupons, ICMA accrued, the yield compounded annually. Accrued rounding to 5dp (PENDING).",
    ),
    (
        716,
        "PENDING CONFIRMATION (display/tax rules): price and accrued rounding to 3dp (USD) / 4dp (IDR) on 100 with the 0.00050/0.000050 half rules, rupiah invoice rounding on corporates, gross/net withholding-tax modes, T+2.",
    ),
    (
        730,
        "PENDING CONFIRMATION: the 18-month compound-interest variant;",
    ),
    (
        738,
        "PENDING CONFIRMATION (analytics unimplemented): price-to-discount-margin — first period simple, later periods compound at assumed rate + discount margin on a flat assumed Rate + Spread, real ACT/ACT (ISMA) discount periods, 4dp clean/accrued rounding with the 0.00005 half rules, gross/net tax;",
    ),
    (
        764,
        "PENDING CONFIRMATION: habitual yield, dirty-basis pricing truncated to 10,000 won, invoice truncation, withholding-tax (I/D modes) and commission formulas.",
    ),
    (
        768,
        "PENDING CONFIRMATION: habitual yield, dirty-basis 10,000-won truncation, the KTB Saturday payment-date rules (payment moves, amount does not), the pseudo-period first-settlement discounting rule, bank-issuer zero-decimal cashflow rounding on 100,000 par, and the withholding/commission formulas.",
    ),
    (
        776,
        "PENDING CONFIRMATION: the Korean withholding-tax and commission formulas (per 10,000 won).",
    ),
    (
        994,
        "PENDING CONFIRMATION (display rules, not implemented): 3-decimal yield rounding shown as the Indonesian Discount Rate, and invoice cash values rounded to the nearest Rupiah.",
    ),
    (
        1018,
        "STILL PENDING CONFIRMATION: the BISTREFI / TLREF index-ratio coupon projection with business-day observation lags, and the discount margin.",
    ),
    (
        1199,
        "PENDING CONFIRMATION: the 20% withholding tax on accrued and capital gains for sub-one-year maturities and the dirty after-tax trading basis.",
    ),
    (
        1401,
        "Brazilian %-of-CDI floaters (debentures): exponential daily BUS/252 accumulation of the DI rate, eight-decimal daily basis, ANDIMA rules — projection PENDING.",
    ),
    (
        1405,
        "Brazilian IGPM-linked domestic debentures: BUS/252, unit-traded, pro-rata daily indexation — ANBIMA exponential indexation and 6dp truncation PENDING.",
    ),
    (
        1418,
        "Brazilian IPCA-linked domestic debentures: as 1405 on the IPCA index — same ANBIMA mechanics PENDING.",
    ),
    (
        1421,
        "Daily-refix FRNs with more than 200 rate re-fixes (see calc 21) — projection PENDING.",
    ),
    (
        1431,
        "India MIBOR floaters, NSERO business-day compounding — accreted-basis accrued and projection PENDING.",
    ),
    (
        1449,
        "Argentine domestic floaters: BADLAR / 7-day-repo average-index coupons, optional FX factor, annual compounding — projection PENDING.",
    ),
    (
        1453,
        "Brazilian international IPCA-linked globals/Eurobonds: all-in priced, BUS/252 basis, NTN-B methodology with the USD/BRL variation — PENDING (carriage only).",
    ),
    (
        1455,
        "regional sub-conventions (HK ILB, Chinese NL/365 domestics, Icelandic, Kazakh) PENDING.",
    ),
    (
        1543,
        "Internationally offered BRL linkers, ALL-IN priced (percentage price inclusive of accrued and inflation), BUS/252 compounded coupons, NTN-B index methodology — PENDING.",
    ),
    (
        1545,
        "PENDING CONFIRMATION: rate-to-next-fix interpolated off the Bank Bill Swap Curve, future coupons off the overnight / bank-bill / NZ-swap curve strip, and the ex-dividend lag (the convention applies without a stated lag — per-bond static data meanwhile).",
    ),
    (
        1547,
        "Thai inflation-linked bonds (Thai All Items CPI): interpolated reference CPI with the 2-/3-month lag rules, index ratio rounded to 6dp — PENDING.",
    ),
    (1551, "invoice = price · index variation · face) — PENDING."),
    (
        1553,
        "PENDING CONFIRMATION: the discount yield (annual yield · days-in-period/365, discount periods as days-in-period-or-remaining / days-in-period) and the assumed-rate defaults (assumed rate, index to next refix, and repo default to the current benchmark value).",
    ),
    (
        1555,
        "PENDING CONFIRMATION: the accumulated interest-factor display, the accrued-value price semantics (a price of 90 means 90% of the daily compounded value at settlement), and T+0 settlement.",
    ),
    (
        1556,
        "Brazilian money-market CDBs and asset-backed kin paying DI + spread: the daily BUS/252 DI accumulation family of 1401 — projection PENDING.",
    ),
    (
        1591,
        "Colombian floating-rate corporates/money markets: dirty priced, ACT/365 annual compound, NPV/clean/adjusted-price truncation chain and assumed-rate projected coupon — PENDING.",
    ),
];

/// A resolved vendor calc-type: the code, its label, and the bundle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VendorCalcMethod {
    /// The vendor calc-type code (e.g. `368`).
    pub code: u16,
    /// The label (e.g. `"S AFRICA EX-DIV BD"`).
    pub name: &'static str,
    /// The conventions the code books with.
    pub conventions: CalcConventions,
    /// The instrument kind the code applies to.
    pub applies_to: BondKind,
    /// Whether the convention is fully pinned, or which part is pending.
    pub status: ConventionStatus,
}

/// Calc-type resolution failure.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CalcMethodError {
    /// The code is not in the curated registry.
    UnknownCode(u16),
    /// The code is retired (no longer in use).
    Retired(u16),
    /// The static declares a capability the pricing layer does not implement —
    /// materialising it as a plain instrument would price the wrong thing
    /// silently, which is worse than refusing.
    UnimplementedCapability {
        /// The static's instrument id.
        instrument_id: String,
        /// The declared capability (e.g. `"payment-in-kind"`).
        capability: &'static str,
    },
}

impl std::fmt::Display for CalcMethodError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CalcMethodError::UnknownCode(code) => write!(
                f,
                "vendor calc type {code} is not in the curated registry \
                 (see the `calc_methods` module docs for known, retired, deferred, \
                 and excluded codes)"
            ),
            CalcMethodError::Retired(code) => {
                write!(f, "vendor calc type {code} is retired (no longer in use)")
            }
            CalcMethodError::UnimplementedCapability {
                instrument_id,
                capability,
            } => write!(
                f,
                "bond {instrument_id}: the static declares {capability}, which the \
                 pricing layer does not implement — refusing rather than pricing the \
                 cash-coupon instrument in its place. The declaration itself remains \
                 valid data and round-trips"
            ),
        }
    }
}

impl std::error::Error for CalcMethodError {}

/// The ICMA-coupon default bundle (street/ISMA family): coupons on the
/// reference-period basis, accrued on the same basis, yields compounded at the
/// bond's own frequency.
const STREET: CalcConventions = CalcConventions {
    coupon_day_count: Some(DayCountFraction::ActActIcma),
    accrued_day_count: None,
    accrued_decimals: None,
    accrual_roll: None,
    ex_div: None,
    yield_convention: StreetYieldConvention::Default,
    quote_method: YieldQuoteMethod::Compound,
    linker: None,
};

impl VendorCalcMethod {
    /// Resolves a vendor calc-type code, failing loud on unknown codes.
    ///
    /// # Errors
    ///
    /// [`CalcMethodError`] carrying `code` when the table has no entry for it.
    /// Unknown codes fail loud rather than falling back to the street
    /// convention, because a silently defaulted calc method reprices a bond
    /// without saying so.
    #[allow(
        clippy::too_many_lines,
        reason = "a vendor code table: one arm per code, each naming its \
                  conventions. Splitting it would scatter one lookup across \
                  several functions and make a missing code harder to see"
    )]
    pub fn from_code(code: u16) -> Result<VendorCalcMethod, CalcMethodError> {
        use BondKind::{Any, FixedBullet, FloatingRate, InflationLinked};
        let (name, conventions, applies_to) = match code {
            1 => ("Notes and Bonds, Street Convention", STREET, FixedBullet),
            26 => (
                "UK Domestic Notes and Bonds (DMO Method)",
                CalcConventions {
                    ex_div: Some(ExDivRule {
                        days: 7,
                        day_type: DayType::Business,
                    }),
                    yield_convention: StreetYieldConvention::UkGilt,
                    ..STREET
                },
                FixedBullet,
            ),
            51 => (
                // Market convention truncates price and
                // yield to 3dp; institutional post-2001 JGBs pay a full first
                // semiannual coupon with the accrual starting six months prior
                // to the first payment; short/long/retail first-coupon
                // cashflows use face · annual · (days ± 1)/365 formulas —
                // all PENDING CONFIRMATION alongside the JSDA compound basis.
                "Japanese Government Bonds",
                CalcConventions {
                    accrued_day_count: Some(DayCountFraction::Nl365),
                    quote_method: YieldQuoteMethod::JapaneseSimple,
                    ..STREET
                },
                FixedBullet,
            ),
            // Post-1987 OATs; accrued rounded to 7dp
            // (3dp before April 2005); T+2 — rounding PENDING CONFIRMATION.
            89 => ("French Fixed Rate Bonds", STREET, FixedBullet),
            // US government post-auction street —
            // S/A compounding with last-period simple yield on the bond's own
            // ACT/ACT, T+1.
            102 => (
                "Street Convention",
                CalcConventions {
                    quote_method: YieldQuoteMethod::StreetFinalSimple,
                    ..STREET
                },
                FixedBullet,
            ),
            // ISMA compounded all periods; French
            // BTAN accrued rounds to 7dp, THB securities to 6dp (PENDING);
            // pairs with the ICMA ACT/ACT day count.
            129 => ("ISMA Convention", STREET, FixedBullet),
            5 => (
                // US Treasury bills, quoted on a discount rate (ACT/360) and
                // yielding the bond-equivalent yield.
                "Discount",
                CalcConventions {
                    coupon_day_count: None,
                    quote_method: YieldQuoteMethod::TreasuryBill,
                    ..STREET
                },
                FixedBullet,
            ),
            523 => (
                // Italian Treasury bonds (BTPs): semi-annual coupons, ICMA
                // accrued, the yield compounded annually. Accrued rounding to 5dp (PENDING).
                "Italy: Treasury Bonds",
                CalcConventions {
                    quote_method: YieldQuoteMethod::AnnualCompound,
                    ..STREET
                },
                FixedBullet,
            ),
            662 => (
                // Hungarian fixed-rate government bonds: street convention,
                // the accrued per 100 rounded to 4dp.
                "Hungarian Bonds",
                CalcConventions {
                    accrued_decimals: Some(4),
                    ..STREET
                },
                FixedBullet,
            ),
            852 => (
                // Chinese government bonds (onshore): street convention.
                "Chinese Govt Bonds",
                STREET,
                FixedBullet,
            ),
            1385 => (
                // Offshore Chinese government bonds roll coupon dates
                // modified following on the Hong Kong calendar alone.
                "Pay Adj Mod Follow",
                CalcConventions {
                    accrual_roll: Some((
                        crate::statics::conventions::BusinessDayConvention::ModifiedFollowing,
                        crate::statics::calendars::BusinessCenter::Hkhk,
                    )),
                    ..STREET
                },
                FixedBullet,
            ),
            621 => (
                // US TIPS: real price and real yield on the real flows, the
                // reference index three months back, interpolated daily.
                "U.S. I/L Real Yld",
                CalcConventions {
                    linker: Some(LinkerConvention::UsTipsReal),
                    ..STREET
                },
                InflationLinked,
            ),
            1216 => (
                // UK index-linked gilts on the three-month lag: real price and
                // real yield on the real flows.
                "UK I/L Bond",
                STREET,
                InflationLinked,
            ),
            864 => (
                // French OATi, on French CPI: real price and real yield.
                "France I/L: Street",
                STREET,
                InflationLinked,
            ),
            1103 => (
                // Euro linkers on euro HICP (OAT€i, DBRi and others): real
                // price and real yield.
                "Euro I/L: Street",
                STREET,
                InflationLinked,
            ),
            1143 => (
                // Italian BTP€i: real price, real yield compounded annually,
                // as BTPs are.
                "Italian I/L Bond",
                CalcConventions {
                    quote_method: YieldQuoteMethod::AnnualCompound,
                    ..STREET
                },
                InflationLinked,
            ),
            1561 => (
                // BTP Italia, on Italian FOI: real price, real yield compounded
                // annually.
                "BTP Italia",
                CalcConventions {
                    quote_method: YieldQuoteMethod::AnnualCompound,
                    ..STREET
                },
                InflationLinked,
            ),
            1203 => (
                // Polish linkers: real price and real yield.
                "Poland: I/L Bond",
                STREET,
                InflationLinked,
            ),
            1025 => (
                // South African linkers: a fixed half coupon accrued on
                // ACT/365 and a simple final period, as SAGBs (368).
                "S Africa: I/L Bonds",
                CalcConventions {
                    accrued_day_count: Some(DayCountFraction::Act365Fixed),
                    quote_method: YieldQuoteMethod::FinalPeriodSimple,
                    ..STREET
                },
                InflationLinked,
            ),
            1350 => (
                // Turkish CPI-linked bonds: 182-day coupon steps and the ISE
                // final period, as Turkish fixed bonds (1014).
                "Turkey: I/L Bond",
                CalcConventions {
                    quote_method: YieldQuoteMethod::FinalPeriodSimple,
                    ..STREET
                },
                InflationLinked,
            ),
            1014 => (
                // Coupons chain in exact 91/182/364-day steps — the bond-specific
                // step lives on the static (`coupon_step_days`), not in this row.
                "Turkey:Fixed Bonds",
                CalcConventions {
                    quote_method: YieldQuoteMethod::FinalPeriodSimple,
                    ..STREET
                },
                FixedBullet,
            ),
            1018 => (
                // Turkish government FRNs use the same 91/182/364-day
                // chains as 1014. Not implemented: the assumed-rate
                // accrued and simple yield, which take the current
                // in-arrears coupon and an assumed rate as inputs.
                // STILL PENDING CONFIRMATION: the BISTREFI /
                // TLREF index-ratio coupon projection with business-day
                // observation lags, and the discount margin.
                "Turkey:Floating Rate",
                CalcConventions {
                    quote_method: YieldQuoteMethod::FinalPeriodSimple,
                    ..STREET
                },
                FloatingRate,
            ),
            // --- codes 44–199, ascending ------------- //
            // --- inflation-linked rows ------------------------------------ //
            44 => (
                // Old-style UK RPI index-linked gilts and RPI corporates:
                // 8-month indexation lag, monthly (flat) index observation,
                // no deflation floor. GRADUATED: DMO money/real yield via
                // `LinkerConvention::UkDmo` (generation from the static's
                // lag); gilt 7-business-day ex-div (code-26 precedent). An independent
                // check would additionally confirm the accrued/price
                // rounding tails and the inflation-INCLUSIVE money-price
                // display.
                "Index-Linked Gilts and UK RPI Corporate Bonds",
                CalcConventions {
                    coupon_day_count: None,
                    ex_div: Some(ExDivRule {
                        days: 7,
                        day_type: DayType::Business,
                    }),
                    linker: Some(LinkerConvention::UkDmo),
                    ..STREET
                },
                InflationLinked,
            ),
            175 => (
                // Australian CPI capital-indexed bonds, 7-day ex-dividend
                // (CALENDAR basis assumed, 311 precedent). GRADUATED: the Kt
                // capital-indexation factor (two-quarter average CPI movement,
                // Kt rounded per the RBA formula) and price-per-100 from real
                // yield via `LinkerConvention::AustralianKt`. An independent check would
                // additionally confirm the display truncation.
                "Australian Index-Linked, 7-Days Ex-Dividend",
                CalcConventions {
                    coupon_day_count: None,
                    ex_div: Some(ExDivRule {
                        days: 7,
                        day_type: DayType::Calendar,
                    }),
                    linker: Some(LinkerConvention::AustralianKt),
                    ..STREET
                },
                InflationLinked,
            ),
            195 => (
                // New Zealand CPI capital-indexed bonds. PENDING CONFIRMATION:
                // the NZ indexation factor and quote conventions.
                "New Zealand Index-Linked",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                InflationLinked,
            ),
            314 => (
                // As 175 with the 14-day ex-dividend rule; next-day settlement.
                // GRADUATED with 175 (same Kt chain); an independent check would
                // additionally confirm the display rounding.
                "Australian Index-Linked, 14-Days Ex-Dividend",
                CalcConventions {
                    coupon_day_count: None,
                    ex_div: Some(ExDivRule {
                        days: 14,
                        day_type: DayType::Calendar,
                    }),
                    linker: Some(LinkerConvention::AustralianKt),
                    ..STREET
                },
                InflationLinked,
            ),
            1280 => (
                // Discount bills quoted on a discount rate, whose yield is the
                // money-market simple yield on ACT/365: Nigerian OMO bills.
                "Disc/CD Yld",
                CalcConventions {
                    coupon_day_count: None,
                    quote_method: YieldQuoteMethod::SimpleInterest,
                    ..STREET
                },
                FixedBullet,
            ),
            1193 => (
                // Brazilian NTN-B (IPCA), ANDIMA standard:
                // BUS/252 exponential coupons, yield truncated to 4dp,
                // unitary price truncated to 6dp, T+1. GRADUATED: the ANBIMA
                // pro-rata indexation and truncation chain via
                // `LinkerConvention::AnbimaBus252` (the BUS/252 and BRBD
                // machinery shared with 712). An independent check would additionally
                // confirm the VNA display truncation.
                "Brazilian NTN-B (ANDIMA Standard)",
                CalcConventions {
                    coupon_day_count: None,
                    linker: Some(LinkerConvention::AnbimaBus252),
                    ..STREET
                },
                InflationLinked,
            ),
            1195 => (
                // Brazilian NTN-C (IGP-M): NTN-B mechanics off
                // the IGP-M index — GRADUATED with 1193 (same ANBIMA chain).
                "Brazilian NTN-C (ANDIMA Standard)",
                CalcConventions {
                    coupon_day_count: None,
                    linker: Some(LinkerConvention::AnbimaBus252),
                    ..STREET
                },
                InflationLinked,
            ),
            // Reserved-internal rows (65000+): no verified vendor code yet —
            // swappable when the security master supplies the real one.
            CALC_US_TIPS => (
                // US Treasury inflation-protected securities: semiannual real
                // yield on real flows, 3-month lag with daily-interpolated
                // reference CPI, deflation floor on redemption.
                "US TIPS (Reserved Internal Code)",
                CalcConventions {
                    coupon_day_count: None,
                    linker: Some(LinkerConvention::UsTipsReal),
                    ..STREET
                },
                InflationLinked,
            ),
            CALC_CANADIAN_RRB => (
                // Canadian Real Return Bonds: the TIPS real-yield mechanics
                // without the deflation floor (RRB principal deflates).
                "Canadian Real Return Bonds (Reserved Internal Code)",
                CalcConventions {
                    coupon_day_count: None,
                    linker: Some(LinkerConvention::CanadianRrb),
                    ..STREET
                },
                InflationLinked,
            ),
            1405 => (
                // Brazilian IGPM-linked domestic debentures:
                // BUS/252, unit-traded, pro-rata daily indexation — ANBIMA
                // exponential indexation and 6dp truncation PENDING.
                "Brazilian I/L Debentures (IGPM)",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                InflationLinked,
            ),
            1418 => (
                // Brazilian IPCA-linked domestic debentures: as
                // 1405 on the IPCA index — same ANBIMA mechanics PENDING.
                "Brazilian I/L Debentures (IPCA)",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                InflationLinked,
            ),
            1453 => (
                // Brazilian international IPCA-linked globals/Eurobonds:
                // all-in priced, BUS/252 basis, NTN-B methodology with the
                // USD/BRL variation — PENDING (carriage only).
                "Brazil International I/L Bonds",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                InflationLinked,
            ),
            1543 => (
                // Internationally offered BRL linkers, ALL-IN priced
                // (percentage price inclusive of accrued and inflation),
                // BUS/252 compounded coupons, NTN-B index methodology —
                // PENDING.
                "BRL International I/L, All-In Price",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                InflationLinked,
            ),
            1547 => (
                // Thai inflation-linked bonds (Thai All Items CPI):
                // interpolated reference CPI with the 2-/3-month lag rules,
                // index ratio rounded to 6dp — PENDING.
                "Thailand Index-Linked",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                InflationLinked,
            ),
            1551 => (
                // Internationally offered BRL linkers, DIRTY priced
                // (inclusive of accrued, exclusive of inflation; invoice =
                // price · index variation · face) — PENDING.
                "BRL International I/L, Dirty Price",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                InflationLinked,
            ),
            // --- end inflation-linked rows -------------------------------- //
            46 => (
                // Long-term fixed-rate US munis: compounded at coupon
                // frequency per MSRB rule G33; zeros compound; muni sinkers
                // flag. PENDING CONFIRMATION: G33 accuracy/truncation rules,
                // last-period simple yield, no long/short stub adjustment.
                "Municipal Bonds",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            48 => (
                // Canadian government/corporate: standard coupons are coupon/frequency · face
                // (ICMA basis) and accrued is days/365 · annual coupon
                // (ACT/365) — the SAGB-style hybrid. PENDING CONFIRMATION: the
                // long-accrual cap variant (1 − days-to-next/(365/f)),
                // last-period/zero simple yield on ACT/365, business-day
                // maturity discounting, odd periods, sinking average life.
                "Canadian Bonds",
                CalcConventions {
                    accrued_day_count: Some(DayCountFraction::Act365Fixed),
                    ..STREET
                },
                FixedBullet,
            ),
            49 => (
                // USD convertibles: "same calculations as calc type 1" on the
                // bond side. Conversion features are NOT modelled — this row
                // books the street bond-side analytics only.
                "USD Convertible Bonds",
                STREET,
                FixedBullet,
            ),
            52 => (
                // JGB strips and when-issued JGBs: semiannual compound on the
                // NL/365 static basis, truncation to 3dp. PENDING CONFIRMATION:
                // the BOJ short-first-coupon formula, STRIPS simple yield
                // under six months.
                "Japanese Government Strips and When-Issued JGBs",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            54 => return Err(CalcMethodError::Retired(54)),
            60 => (
                // German government/agency/corporate, ISMA method; last
                // period simple. PENDING CONFIRMATION: Moosmuller yield display
                // (see 190/228).
                "German Fixed Rate Bonds (ISMA Method)",
                STREET,
                FixedBullet,
            ),
            71 => (
                // Austrian ISMA — identical to 129 except it distinguishes
                // domestic from international issues.
                "Austrian Fixed Rate Bonds (ISMA Method)",
                STREET,
                FixedBullet,
            ),
            99 => (
                // No analytics are defined for these (loans, revolvers,
                // synthetic letters of credit, inactive issues); accrued is
                // supplied by hand. Booking-only semantics.
                "Special No-Calculation (Fixed Rate)",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            101 => (
                // US government when-issued (with accrued): Treasury WI
                // auction yield. PENDING CONFIRMATION: CD compounding, 6dp
                // price rounding.
                "U.S. Government When Issued Yield",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            108 => (
                // French BTFs: short-term zero-coupon, simple
                // yield.
                "French Discount T-Bills (BTF)",
                CalcConventions {
                    coupon_day_count: None,
                    quote_method: YieldQuoteMethod::SimpleInterest,
                    ..STREET
                },
                FixedBullet,
            ),
            113 => (
                // Czech domestic government/corporate: compounded, last
                // period simple. The CZGB 29-calendar-day ex-div applies only
                // to bonds issued before 2023 (varies after) — issue-date
                // conditional, so the lag stays per-bond static data.
                "Czech Domestic Bonds",
                STREET,
                FixedBullet,
            ),
            119 => (
                // Belgian government: ICMA ACT/ACT compounded. PENDING CONFIRMATION: last-period simple, the withholding-tax adjusted
                // cashflow formulas (25% pre-March-1990 / 10% after).
                "Belgian Government Bonds",
                STREET,
                FixedBullet,
            ),
            127 => (
                // Japanese Treasury discount paper (JTDB): zero-coupon,
                // simple yield on ACT/365. PENDING CONFIRMATION: 4dp truncation,
                // the pre-Nov-2015 five-business-day trade suspension.
                "Japanese Government Treasury Discount Bills",
                CalcConventions {
                    coupon_day_count: None,
                    quote_method: YieldQuoteMethod::SimpleInterest,
                    ..STREET
                },
                FixedBullet,
            ),
            130 => (
                // Defaulted fixed-rate bonds: trade flat — NO accrued, and
                // the discount assumes the next cashflow is unpaid
                // (settlement past stated maturity allowed). Booking-side
                // semantics only.
                "Defaulted Bonds",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            135 => (
                // Italian short-term ECU BTEs (post Sept-1987): 12.5%
                // withholding, 2-day settlement. PENDING CONFIRMATION: the tax-
                // adjusted yield/accrual.
                "Italian BTEs - 12.5% Withholding Tax",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            144 => ("New Zealand Government Bonds", STREET, FixedBullet),
            147 => (
                // New South Wales Treasury Corp: the Australian ex-dividend
                // family (rounding as calc 23); the ex-div lag is pending a
                // pin and stays per-bond static data meanwhile.
                "New South Wales Treasury Corp, Ex-Dividend Australians",
                STREET,
                FixedBullet,
            ),
            150 => (
                // Swedish government/corporate: goes ex-dividend 15 calendar
                // days prior to the coupon.
                "Swedish Government Bonds, 15-Days Ex-Dividend",
                CalcConventions {
                    ex_div: Some(ExDivRule {
                        days: 15,
                        day_type: DayType::Calendar,
                    }),
                    ..STREET
                },
                FixedBullet,
            ),
            153 => (
                // Swedish government/corporate: 5-calendar-day ex-dividend.
                "Swedish Government Bonds, 5-Days Ex-Dividend",
                CalcConventions {
                    ex_div: Some(ExDivRule {
                        days: 5,
                        day_type: DayType::Calendar,
                    }),
                    ..STREET
                },
                FixedBullet,
            ),
            164 => (
                // Fixed-rate municipal short-term notes paying interest only
                // at maturity. PENDING CONFIRMATION: MSRB G33 accuracy and
                // truncation rules.
                "Municipal Notes",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            177 => return Err(CalcMethodError::Retired(177)),
            180 => (
                // Spanish domestic fixed-rate (conventional method, annual
                // yield): ACT/ACT accrued; no YTM when maturity falls on a
                // weekend. PENDING CONFIRMATION: the pre-1998
                // ACT/365 history and T+2/T+3 windows.
                "Spanish Domestic Bonds (Conventional Method)",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            183 => (
                // Norwegian government/corporate: annual compound, a fixed
                // annual coupon with ACT/365 accrued, and broken discount
                // periods. PENDING CONFIRMATION: the 14-calendar-day ex-div
                // (pre-April-2015 rule set).
                "Norway Fixed",
                CalcConventions {
                    coupon_day_count: None,
                    accrued_day_count: Some(DayCountFraction::Act365Fixed),
                    ..STREET
                },
                FixedBullet,
            ),
            186 => (
                // Irish government/corporate, ISMA method, T+1; the ex-div
                // schedule is per-bond static data, not a registry lag.
                "Irish Gilts (ISMA Method)",
                STREET,
                FixedBullet,
            ),
            190 => (
                // German zeros/fixed applying the Moosmuller convention:
                // compound to the next payment, then simple to settlement.
                // PENDING CONFIRMATION: the Moosmuller yield method itself.
                "Moosmuller Method",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            197 => (
                // Bank of Canada method — "the same as Calc Type 48": the
                // ICMA-coupon + ACT/365-accrued hybrid; see 48 for the
                // pending list.
                "Bank of Canada Method",
                CalcConventions {
                    accrued_day_count: Some(DayCountFraction::Act365Fixed),
                    ..STREET
                },
                FixedBullet,
            ),
            198 => (
                // No analytics are defined for these FRNs (accrued supplied by
                // hand); booking-only semantics on the floating side.
                "Special No-Calculation (FRNs)",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FloatingRate,
            ),
            // --- codes 212–269, ascending ------------- //
            216 => (
                // Canadian issues whose accrual splits day counts within one
                // coupon period: ACT/365 in non-leap years, ACT/366 in leap
                // years. PENDING CONFIRMATION: that split basis (not yet
                // expressible as a single day count).
                "Special Canadian Accrued (ACT/365 & ACT/366)",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            219 => (
                // German Schuldscheindarlehen (loan-form): the
                // current-period cashflow is computed from settlement to the
                // next pay date, so ACCRUED IS NOT APPLICABLE;
                // yield is Moosmuller / CD compounding. PENDING CONFIRMATION:
                // that yield method.
                "German Schuldscheindarlehen",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            223 => (
                // Schuldscheindarlehen, ISMA variant: compound changing to
                // simple in the last period; accrued not applicable (as 219).
                "German Schuldscheindarlehen/Isma",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            227 => (
                // US Treasury FRNs linked to the 13-week auction high discount rate
                // (Act/360 money-market conversion). PENDING CONFIRMATION: discount-margin valuation (CFR title-31 formula), the
                // auction effective-period / re-opening lockout rules, 6dp WI
                // and 9dp rounding; T+1.
                "US Treasury Floater",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FloatingRate,
            ),
            228 => (
                // DEM-denominated German corporates (Kommunalobligationen &
                // Pfandbriefe): Moosmuller / CD-compounding present-value
                // formula (CF/(1+y·days/basis)·…); similar to 60 except the
                // primary yield. PENDING CONFIRMATION: the Moosmuller method.
                "German Corporates/Moosmueller",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            233 => (
                // Italian government/corporate FRNs (CCTs): price to discount
                // margin — first period simple, later periods compound at
                // assumed rate + DM; ACT/360 discount formula with a
                // leap-year adjustment factor; Euro AFB day-count support;
                // accrued rounded to 5dp on governments. PENDING CONFIRMATION:
                // all of the above plus gross/net tax.
                "Italian CCT",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FloatingRate,
            ),
            235 => return Err(CalcMethodError::Retired(235)),
            238 => return Err(CalcMethodError::Retired(238)),
            269 => (
                // Zero-coupon / all-interest-at-maturity bonds on an annual
                // compound basis; the stated coupon is the REAL rate paid at
                // maturity, not an annualized rate. Simple-yield
                // sibling is calc 7.
                "Coupon Rate Paid at Maturity",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            // --- codes 273–325, ascending ------------- //
            273 => (
                // Norwegian government discount paper: zero-coupon on an annual
                // compound basis; price rounded to 4dp; no ex-dividend; T+2
                // (post Oct-2014).
                "Norwegian Government Treasury Bills",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            280 => (
                // Corporate principal-only strips (coupon = 0) and Dutch
                // domestic Sparbrieven (savings bonds): a plain zero-coupon
                // booking. (The IO sibling, 276, is excluded — redemption 0
                // is not representable.)
                "Corporate PO (Principal Only) Coupon = 0",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            284 => (
                // FNMA Australian-dollar global bonds: "goes 1-day
                // ex-dividend" — the day basis (business vs calendar) is not
                // confirmed, so the lag stays PENDING CONFIRMATION and
                // per-bond static data meanwhile.
                "Australian$ Global Bonds",
                STREET,
                FixedBullet,
            ),
            287 => (
                // Medium-term zero-coupon CDs quoting an annual percentage
                // yield: APY = (FV/PV)^(1/(DCF/basis)) − 1 —
                // annual compounding over the day-count fraction.
                "Medium Term CD APY",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            299 => (
                // Yen global bonds trading during the first coupon period on
                // the Eurobond accrual method, paying an EXTRA DAY on the
                // first pay date only (calc-51-family issues, simple yield).
                // PENDING CONFIRMATION: the extra-day first coupon.
                "Yen Global Bonds: Extra Day at End of 1st Coupon (Simple)",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            300 => (
                // As 299 for calc-52-family issues (compound yield).
                "Yen Global Bonds: Extra Day at End of 1st Coupon (Compound)",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            311 => (
                // Australian government/corporate issues on the 14-day
                // ex-dividend rule; T+3. The "14-day" rule carries no stated
                // basis — CALENDAR days is assumed here (Swedish-row
                // precedent) and PENDING CONFIRMATION.
                "Australian Government Bonds, 14-Days Ex-Dividend",
                CalcConventions {
                    ex_div: Some(ExDivRule {
                        days: 14,
                        day_type: DayType::Calendar,
                    }),
                    ..STREET
                },
                FixedBullet,
            ),
            317 => (
                // Mexican Cetes: simple-interest zeros whose redemption
                // value is 10 (book with `face_amount = 10`); T+2.
                "Mexican Cetes RV = 10 (Price/CD Yield)",
                CalcConventions {
                    coupon_day_count: None,
                    quote_method: YieldQuoteMethod::SimpleInterest,
                    ..STREET
                },
                FixedBullet,
            ),
            324 => (
                // Japanese non-government fixed-rate bonds quoting the
                // Japanese simple yield: NL/365 basis (switching to ACT/365
                // when under one calendar year to maturity — PENDING), price
                // and yield truncated to 3dp, Feb-29 counted, T+2 post
                // July-2020, bank-debenture odd-coupon A/365 formulas
                // (PENDING).
                "Japanese Fixed Rate Bonds - Simple Yield",
                CalcConventions {
                    coupon_day_count: None,
                    quote_method: YieldQuoteMethod::JapaneseSimple,
                    ..STREET
                },
                FixedBullet,
            ),
            325 => return Err(CalcMethodError::Retired(325)),
            368 => (
                // Coupons are a fixed half of the annual rate, accrued on
                // ACT/365, and the yield is simple on ACT/365 inside the final
                // coupon period.
                "S Africa Ex-Div BD",
                CalcConventions {
                    accrued_day_count: Some(DayCountFraction::Act365Fixed),
                    quote_method: YieldQuoteMethod::FinalPeriodSimple,
                    ex_div: Some(ExDivRule {
                        days: 10,
                        day_type: DayType::Calendar,
                    }),
                    ..STREET
                },
                FixedBullet,
            ),
            712 => (
                // Brazilian LTN / BBC zero-coupon paper: quoted in unitary
                // price (PU per 1,000), yield compounded annually on the
                // Brazilian business-days/252 basis — the static's BUS/252 day
                // count is preserved and the bond's calendar (BRBD) drives the
                // business-day count.
                "Brazil: BBCs/LTNs",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            714 => return Err(CalcMethodError::Retired(714)),
            716 => (
                // Indonesian fixed-rate government/corporate bonds: yields
                // compound at the coupon frequency; the day count is the
                // bond's basis. PENDING CONFIRMATION (display/tax rules): price
                // and accrued rounding to 3dp (USD) / 4dp (IDR) on 100 with
                // the 0.00050/0.000050 half rules, rupiah invoice rounding on
                // corporates, gross/net withholding-tax modes, T+2.
                "Indonesian Fixed-Rate Bonds",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            730 => (
                // Spanish Letras: zero-coupon paper quoting simple interest
                // for the 6- and 12-month maturities. PENDING CONFIRMATION: the
                // 18-month compound-interest variant; T+2.
                "Spanish Letras",
                CalcConventions {
                    coupon_day_count: None,
                    quote_method: YieldQuoteMethod::SimpleInterest,
                    ..STREET
                },
                FixedBullet,
            ),
            738 => (
                // Indonesian government/corporate floaters. PENDING CONFIRMATION
                // (analytics unimplemented): price-to-discount-margin — first
                // period simple, later periods compound at assumed rate +
                // discount margin on a flat assumed Rate + Spread, real
                // ACT/ACT (ISMA) discount periods, 4dp clean/accrued rounding
                // with the 0.00005 half rules, gross/net tax; T+2.
                "Indonesian Floaters",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FloatingRate,
            ),
            751 => (
                // Only accrued interest is defined for these fixed-rate
                // issues. The booking uses a plain fixed bullet.
                "Accrued Only",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            752 => (
                // UK gilt strips (coupon and residual): zero-coupon,
                // semiannually compounded yields, no rounding, no ex-div,
                // T+1 — exactly the street bundle over a single redemption.
                "UK Strips (Coupon and Residual)",
                STREET,
                FixedBullet,
            ),
            760 => (
                // Polish fixed-rate government bonds: street convention, the
                // accrued per 100 rounded to 3dp (0.01 PLN on a 1,000 PLN
                // bond).
                "Polish Government Bonds",
                CalcConventions {
                    accrued_decimals: Some(3),
                    ..STREET
                },
                FixedBullet,
            ),
            764 => (
                // South Korean compound bonds (interest paid at maturity) and
                // zero coupons. PENDING CONFIRMATION: habitual yield, dirty-basis
                // pricing truncated to 10,000 won, invoice truncation,
                // withholding-tax (I/D modes) and commission formulas.
                "South Korean Compound Bonds",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            768 => (
                // South Korean fixed-rate bonds (KTB/KORMSB). PENDING CONFIRMATION: habitual yield, dirty-basis 10,000-won truncation, the
                // KTB Saturday payment-date rules (payment moves, amount does
                // not), the pseudo-period first-settlement discounting rule,
                // bank-issuer zero-decimal cashflow rounding on 100,000 par,
                // and the withholding/commission formulas.
                "South Korean Fixed-Rate Bonds",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            776 => (
                // South Korean simple-interest bonds. PENDING CONFIRMATION: the
                // Korean withholding-tax and commission formulas (per 10,000
                // won).
                "South Korean Simple Interest Bonds",
                CalcConventions {
                    coupon_day_count: None,
                    quote_method: YieldQuoteMethod::SimpleInterest,
                    ..STREET
                },
                FixedBullet,
            ),
            787 => return Err(CalcMethodError::Retired(787)),
            990 => (
                // Zero-coupon / interest-at-maturity bonds; the day count
                // is the bond's local basis, so the bundle preserves it.
                "Interest at Maturity",
                CalcConventions {
                    coupon_day_count: None,
                    quote_method: YieldQuoteMethod::SimpleInterest,
                    ..STREET
                },
                FixedBullet,
            ),
            994 => (
                // Short-term zero-coupon Indonesian domestic bonds: simple
                // basis on the bond's own ACT/360 or ACT/365 day count.
                // PENDING CONFIRMATION (display rules, not implemented):
                // 3-decimal yield rounding shown as the Indonesian Discount
                // Rate, and invoice cash values rounded to the nearest Rupiah.
                "Indonesian T-Bills",
                CalcConventions {
                    coupon_day_count: None,
                    quote_method: YieldQuoteMethod::SimpleInterest,
                    ..STREET
                },
                FixedBullet,
            ),
            999 => (
                // Street-alike conventions across coupon structures (fixed,
                // floater, variable, step) — the street bundle, any kind.
                "Street Convention",
                STREET,
                Any,
            ),
            // --- codes 325–1459, 5593, ascending ------ //
            327 => return Err(CalcMethodError::UnknownCode(327)), // long-last (excluded)
            328 => return Err(CalcMethodError::Retired(328)),
            334 => (
                // French government 2- and 5-year BTANs denominated in ECU.
                "French BTANs - ECU",
                STREET,
                FixedBullet,
            ),
            335 => (
                // Portuguese fixed-rate domestics: compounded in all periods
                // including the last; Netting tax and commission remains PENDING.
                "Portuguese Domestic Bonds",
                STREET,
                FixedBullet,
            ),
            343 => (
                // Calc-48 Canadian issues sold with settlement before the
                // interest accrual date (trade without accrued for a few
                // days — PENDING); the Canadian hybrid bundle applies. See
                // 411 for reopenings.
                "Special Issue Canadian",
                CalcConventions {
                    accrued_day_count: Some(DayCountFraction::Act365Fixed),
                    ..STREET
                },
                FixedBullet,
            ),
            347 => return Err(CalcMethodError::Retired(347)),
            348 => (
                // Hong Kong government/corporate: street (primary) yields
                // compound ANNUALLY regardless of coupon frequency — the
                // annual street yield convention.
                "Hong Kong Domestic Bonds",
                CalcConventions {
                    coupon_day_count: None,
                    yield_convention: StreetYieldConvention::DeGovt,
                    ..STREET
                },
                FixedBullet,
            ),
            352 => (
                // Hong Kong treasury discount paper: simple yield, T+1.
                "Hong Kong T-Bills",
                CalcConventions {
                    coupon_day_count: None,
                    quote_method: YieldQuoteMethod::SimpleInterest,
                    ..STREET
                },
                FixedBullet,
            ),
            356 => (
                // Greek fixed-rate governments: ACT/ACT accrued for
                // post-2001 issues; the pre-2001 ISMA 30/360 accrued method
                // is PENDING (issue-date conditional).
                "Greek Government Bonds",
                STREET,
                FixedBullet,
            ),
            359 => return Err(CalcMethodError::Retired(359)),
            360 => return Err(CalcMethodError::Retired(360)),
            364 => (
                // Swedish government/corporate: annual compounding regardless
                // of coupon frequency, last period simple (PENDING); price
                // rounded to 3dp; accrued applies a 4-BUSINESS-day
                // ex-dividend convention.
                "Sweden Government",
                CalcConventions {
                    coupon_day_count: None,
                    yield_convention: StreetYieldConvention::DeGovt,
                    ex_div: Some(ExDivRule {
                        days: 4,
                        day_type: DayType::Business,
                    }),
                    ..STREET
                },
                FixedBullet,
            ),
            373 => (
                // Bonds with a long odd last period: street convention, the
                // last regular coupon stated as the static's
                // `penultimate_coupon`, from
                // which the final period runs long to maturity.
                "Long Odd-Last Bonds",
                STREET,
                FixedBullet,
            ),
            377 => (
                // Pre-1987 French corporates: generates pre-tax ("super
                // brut") yields — tax display PENDING.
                "French Domestics Super Brut",
                STREET,
                FixedBullet,
            ),
            393 => (
                // Calc 51 with NO rounding: JGB simple-interest method with
                // the extra first-coupon day; accrued truncated, not rounded
                // (PENDING).
                "Japan Simple Interest Method (Calc 51, No Rounding)",
                CalcConventions {
                    coupon_day_count: None,
                    quote_method: YieldQuoteMethod::JapaneseSimple,
                    ..STREET
                },
                FixedBullet,
            ),
            394 => (
                // Calc 52 with no rounding (compound sibling of 393).
                "Japan Compound Method (Calc 52, No Rounding)",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            397 => (
                // Calc 299 (yen global extra-day) with no rounding.
                "Japan Simple Interest (Calc 299, No Rounding)",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            1401 => (
                // Brazilian %-of-CDI floaters (debentures): exponential
                // daily BUS/252 accumulation of the DI rate, eight-decimal
                // daily basis, ANDIMA rules — projection PENDING.
                "Brazil Percent DI",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FloatingRate,
            ),
            1407 => (
                // Accrued-only variant of the fixed-rate ISDA calcs 962/1297:
                // split accrual basis for periods crossing a leap boundary.
                // ACCRUED ONLY is defined for these.
                "Accrued-Only Fixed-Rate ISDA (962/1297)",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            1409 => return Err(CalcMethodError::UnknownCode(1409)), // FX-linked (excluded)
            1421 => (
                // Daily-refix FRNs with more than 200 rate re-fixes (see
                // calc 21) — projection PENDING.
                "Daily Refix Floating-Rate Notes",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FloatingRate,
            ),
            1423 => return Err(CalcMethodError::UnknownCode(1423)), // PIK (excluded)
            1431 => (
                // India MIBOR floaters, NSERO business-day compounding —
                // accreted-basis accrued and projection PENDING.
                "India MIBOR Floaters, Business Day Compounding",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FloatingRate,
            ),
            1432 => (
                // India MIBOR floaters, seven-day compounding (MIBOR only).
                "India MIBOR Floaters, Seven Day Compounding",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FloatingRate,
            ),
            1435 => (
                // India MIBOR floaters, business-day compounding with the
                // spread portion uncompounded.
                "India MIBOR Floaters, Business Day Compounding Spread Only",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FloatingRate,
            ),
            1441 => return Err(CalcMethodError::Retired(1441)),
            1445 => return Err(CalcMethodError::UnknownCode(1445)), // PIK toggle (excluded)
            1449 => (
                // Argentine domestic floaters: BADLAR / 7-day-repo average-
                // index coupons, optional
                // FX factor, annual compounding — projection PENDING.
                "Argentine Floaters",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FloatingRate,
            ),
            1451 => return Err(CalcMethodError::UnknownCode(1451)), // FX-linked (excluded)
            1455 => (
                // The generic current-coupon floater: fixed-like valuation on
                // assumed-rate projected coupons with a discount-margin
                // equivalent — the closest published cousin of the
                // assumed-rate machinery implemented for 1018; regional
                // sub-conventions (HK ILB, Chinese NL/365 domestics,
                // Icelandic, Kazakh) PENDING.
                "Current Coupon Floater",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FloatingRate,
            ),
            1459 => return Err(CalcMethodError::UnknownCode(1459)), // intra-period sink (excluded)
            1591 => (
                // Colombian floating-rate corporates/money markets: dirty
                // priced, ACT/365 annual compound, NPV/clean/adjusted-price
                // truncation chain and assumed-rate projected coupon
                // — PENDING.
                "Colombia Floating Rate",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FloatingRate,
            ),
            5593 => (
                // Interest-bearing commercial paper: discount-quoted
                // instruments traded at par; converts the discount rate to a
                // simple money-market yield paid at redemption.
                "Interest Bearing Commercial Paper",
                CalcConventions {
                    coupon_day_count: None,
                    quote_method: YieldQuoteMethod::SimpleInterest,
                    ..STREET
                },
                FixedBullet,
            ),
            // --- codes 1193–1556, ascending ------------ //
            1199 => (
                // Taiwan certificates of deposit: simple interest on money-
                // market conventions, ACT/365 accrued and price-to-yield basis
                // (the static's own day count), T+0. PENDING CONFIRMATION:
                // the 20% withholding tax on accrued and capital gains for
                // sub-one-year maturities and the dirty after-tax trading
                // basis.
                "Taiwan Certificate of Deposits",
                CalcConventions {
                    coupon_day_count: None,
                    quote_method: YieldQuoteMethod::SimpleInterest,
                    ..STREET
                },
                FixedBullet,
            ),
            1545 => (
                // New Zealand domestic FRNs linked to NZ bank bill rates,
                // NZFMA conventions; T+2. PENDING CONFIRMATION: rate-to-next-fix
                // interpolated off the Bank Bill Swap Curve,
                // future coupons off the overnight / bank-bill / NZ-swap curve
                // strip, and the ex-dividend lag (the
                // convention applies without a stated lag —
                // per-bond static data meanwhile).
                "New Zealand Floater",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FloatingRate,
            ),
            1553 => (
                // Egyptian government floaters: coupons chain on exact day pay
                // bases (7/14/28/91/182/364 days — book via
                // `coupon_step_days`), coupons and accrued on ACT/365.
                // PENDING CONFIRMATION: the discount yield (annual yield ·
                // days-in-period/365, discount periods as days-in-period-or-
                // remaining / days-in-period) and the assumed-rate defaults
                // (assumed rate, index to next refix, and repo default to the
                // current benchmark value).
                "Egypt Floater",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FloatingRate,
            ),
            1555 => (
                // Brazilian CDB securities paying a fixed rate at redemption:
                // the redemption value is the daily compounded value of the
                // fixed rate on the BUS/252 basis with CETIP rounding.
                // PENDING CONFIRMATION: the accumulated interest-factor
                // display, the accrued-value price semantics (a price of 90
                // means 90% of the daily compounded value at settlement), and
                // T+0 settlement.
                "Fixed Rate CDB",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FixedBullet,
            ),
            1556 => (
                // Brazilian money-market CDBs and asset-backed kin paying
                // DI + spread: the daily BUS/252 DI accumulation family of
                // 1401 — projection PENDING.
                "CDB DI + Spread",
                CalcConventions {
                    coupon_day_count: None,
                    ..STREET
                },
                FloatingRate,
            ),
            other => return Err(CalcMethodError::UnknownCode(other)),
        };
        Ok(VendorCalcMethod {
            code,
            name,
            conventions,
            applies_to,
            status: Self::status_of(code),
        })
    }

    /// The status of `code`'s convention: pending where the table names it.
    fn status_of(code: u16) -> ConventionStatus {
        PENDING_PINS
            .binary_search_by_key(&code, |(c, _)| *c)
            .map_or(ConventionStatus::Pinned, |i| {
                ConventionStatus::Pending(PENDING_PINS[i].1)
            })
    }

    /// Every code whose convention partly awaits independent confirmation, with
    /// what is outstanding, in ascending code order.
    #[must_use]
    pub fn pending() -> &'static [(u16, &'static str)] {
        PENDING_PINS
    }

    /// Every code the registry resolves, ascending — read off
    /// [`from_code`](Self::from_code) across the whole code range, so no
    /// second list can drift from the table.
    #[must_use]
    pub fn codes() -> Vec<u16> {
        (0..=u16::MAX)
            .filter(|code| Self::from_code(*code).is_ok())
            .collect()
    }

    /// Every method the registry holds, in code order.
    #[must_use]
    pub fn registry() -> Vec<VendorCalcMethod> {
        Self::codes()
            .into_iter()
            .filter_map(|code| Self::from_code(code).ok())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_quote_method_resolves_to_a_kernel() {
        use crate::statics::conventions::Compounding;

        let f = Frequency::SemiAnnual;
        assert_eq!(
            YieldQuoteMethod::Compound.kernel(f, StreetYieldConvention::DeGovt),
            YieldKernel::Discounted(YieldBasis::compounded_at(1.0)),
            "the compound method reads the street convention's frequency"
        );
        match YieldQuoteMethod::SimpleInterest.kernel(f, StreetYieldConvention::UsStreet) {
            YieldKernel::Discounted(basis) => {
                assert_eq!(basis.compounding, Compounding::Simple);
            }
            other => panic!("money-market simple interest discounts: {other:?}"),
        }
        assert_eq!(
            YieldQuoteMethod::FinalPeriodSimple.kernel(f, StreetYieldConvention::Default),
            YieldKernel::Ise
        );
        assert_eq!(
            YieldQuoteMethod::JapaneseSimple.kernel(f, StreetYieldConvention::Default),
            YieldKernel::JapaneseSimple
        );
    }

    #[test]
    fn the_convention_is_read_only_where_it_means_something() {
        // A street convention varies the compounding frequency; once a method
        // has chosen simple interest or abandoned discounting, it has nothing
        // left to vary.
        let f = Frequency::Annual;
        for method in [
            YieldQuoteMethod::SimpleInterest,
            YieldQuoteMethod::FinalPeriodSimple,
            YieldQuoteMethod::JapaneseSimple,
        ] {
            assert_eq!(
                method.kernel(f, StreetYieldConvention::Default),
                method.kernel(f, StreetYieldConvention::UsStreet),
                "{method:?} should not read the street convention"
            );
        }
    }

    // Known code resolves to its bundle.
    #[test]
    fn known_codes_resolve_to_their_bundles() {
        let sa = VendorCalcMethod::from_code(368).unwrap();
        assert_eq!(
            sa.conventions.coupon_day_count,
            Some(DayCountFraction::ActActIcma)
        );
        assert_eq!(
            sa.conventions.accrued_day_count,
            Some(DayCountFraction::Act365Fixed)
        );
        assert_eq!(
            sa.conventions.ex_div,
            Some(ExDivRule {
                days: 10,
                day_type: DayType::Calendar
            })
        );
        let jgb = VendorCalcMethod::from_code(51).unwrap();
        assert_eq!(
            jgb.conventions.accrued_day_count,
            Some(DayCountFraction::Nl365)
        );
        assert_eq!(
            jgb.conventions.quote_method,
            YieldQuoteMethod::JapaneseSimple
        );
        let tr = VendorCalcMethod::from_code(1014).unwrap();
        assert_eq!(
            tr.conventions.quote_method,
            YieldQuoteMethod::FinalPeriodSimple
        );
        assert_eq!(
            tr.conventions.coupon_day_count,
            Some(DayCountFraction::ActActIcma)
        );
        assert!(tr.conventions.ex_div.is_none() && tr.conventions.accrued_day_count.is_none());
        assert!(jgb.conventions.ex_div.is_none());
        let dmo = VendorCalcMethod::from_code(26).unwrap();
        assert_eq!(
            dmo.conventions.ex_div,
            Some(ExDivRule {
                days: 7,
                day_type: DayType::Business
            })
        );
        assert_eq!(
            dmo.conventions.yield_convention,
            StreetYieldConvention::UkGilt
        );
        // Aliases of the street bundle.
        for code in [1, 89, 129] {
            assert_eq!(
                VendorCalcMethod::from_code(code).unwrap().conventions,
                STREET
            );
        }
        // Post-auction street: the street bundle with a simple last period.
        assert_eq!(
            VendorCalcMethod::from_code(102).unwrap().conventions,
            CalcConventions {
                quote_method: YieldQuoteMethod::StreetFinalSimple,
                ..STREET
            }
        );
    }

    // Calc-method rows are instrument-kind aware.
    #[test]
    fn rows_carry_their_instrument_kind() {
        assert_eq!(
            VendorCalcMethod::from_code(1018).unwrap().applies_to,
            BondKind::FloatingRate
        );
        assert_eq!(
            VendorCalcMethod::from_code(1018)
                .unwrap()
                .conventions
                .quote_method,
            YieldQuoteMethod::FinalPeriodSimple
        );
        for code in [1, 26, 51, 89, 102, 129, 368, 1014] {
            assert_eq!(
                VendorCalcMethod::from_code(code).unwrap().applies_to,
                BondKind::FixedBullet
            );
        }
    }

    // Zero-coupon and street-family calc types.
    #[test]
    fn zero_coupon_and_any_kind_rows() {
        let iam = VendorCalcMethod::from_code(990).unwrap();
        assert_eq!(iam.conventions.coupon_day_count, None);
        assert_eq!(
            iam.conventions.quote_method,
            YieldQuoteMethod::SimpleInterest
        );
        assert_eq!(iam.applies_to, BondKind::FixedBullet);
        let idn = VendorCalcMethod::from_code(994).unwrap();
        assert_eq!(idn.conventions.coupon_day_count, None);
        assert_eq!(
            idn.conventions.quote_method,
            YieldQuoteMethod::SimpleInterest
        );
        let street = VendorCalcMethod::from_code(999).unwrap();
        assert_eq!(street.applies_to, BondKind::Any);
    }

    // Brazilian LTN calc type 712 + retired 714.
    #[test]
    fn brazil_rows_and_retired_code() {
        let ltn = VendorCalcMethod::from_code(712).unwrap();
        assert_eq!(ltn.conventions.coupon_day_count, None);
        assert_eq!(ltn.conventions.quote_method, YieldQuoteMethod::Compound);
        assert_eq!(ltn.applies_to, BondKind::FixedBullet);
        let err = VendorCalcMethod::from_code(714).unwrap_err();
        assert_eq!(err, CalcMethodError::Retired(714));
        assert!(err.to_string().contains("retired"));
    }

    #[test]
    fn codes_716_to_791_rows_retired_and_exclusions() {
        assert_eq!(
            VendorCalcMethod::from_code(738).unwrap().applies_to,
            BondKind::FloatingRate
        );
        for code in [716, 730, 751, 752, 760, 764, 768, 776] {
            assert_eq!(
                VendorCalcMethod::from_code(code).unwrap().applies_to,
                BondKind::FixedBullet
            );
        }
        for code in [730, 776] {
            assert_eq!(
                VendorCalcMethod::from_code(code)
                    .unwrap()
                    .conventions
                    .quote_method,
                YieldQuoteMethod::SimpleInterest
            );
        }
        assert_eq!(
            VendorCalcMethod::from_code(752).unwrap().conventions,
            STREET
        );
        // Polish government bonds: street convention, accrued rounded to 3dp.
        assert_eq!(
            VendorCalcMethod::from_code(760).unwrap().conventions,
            CalcConventions {
                accrued_decimals: Some(3),
                ..STREET
            }
        );
        for code in [716, 730, 738, 751, 764, 768, 776] {
            assert_eq!(
                VendorCalcMethod::from_code(code)
                    .unwrap()
                    .conventions
                    .coupon_day_count,
                None,
                "code {code} must preserve the static's day count"
            );
        }
        assert_eq!(
            VendorCalcMethod::from_code(787).unwrap_err(),
            CalcMethodError::Retired(787)
        );
        // Structures the library cannot represent stay unknown.
        for code in [720, 721, 742, 772, 785, 791] {
            assert_eq!(
                VendorCalcMethod::from_code(code).unwrap_err(),
                CalcMethodError::UnknownCode(code)
            );
        }
    }

    #[test]
    fn codes_44_to_199_rows_retired_deferred_and_excluded() {
        // Canadian hybrid: ICMA coupons + ACT/365 accrued (48 ≡ 197).
        for code in [48, 197] {
            let c = VendorCalcMethod::from_code(code).unwrap().conventions;
            assert_eq!(c.coupon_day_count, Some(DayCountFraction::ActActIcma));
            assert_eq!(c.accrued_day_count, Some(DayCountFraction::Act365Fixed));
            assert_eq!(c.quote_method, YieldQuoteMethod::Compound);
        }
        // Swedish ex-div lags.
        for (code, days) in [(150, 15), (153, 5)] {
            assert_eq!(
                VendorCalcMethod::from_code(code)
                    .unwrap()
                    .conventions
                    .ex_div,
                Some(ExDivRule {
                    days,
                    day_type: DayType::Calendar
                })
            );
        }
        // Zero-coupon simple-interest quotes.
        for code in [108, 127] {
            assert_eq!(
                VendorCalcMethod::from_code(code)
                    .unwrap()
                    .conventions
                    .quote_method,
                YieldQuoteMethod::SimpleInterest
            );
        }
        // 198 is the floating no-calc row; the rest of this range is fixed.
        assert_eq!(
            VendorCalcMethod::from_code(198).unwrap().applies_to,
            BondKind::FloatingRate
        );
        for code in [
            46, 49, 52, 60, 71, 99, 101, 113, 119, 130, 135, 144, 147, 164, 180, 183, 186, 190,
        ] {
            assert_eq!(
                VendorCalcMethod::from_code(code).unwrap().applies_to,
                BondKind::FixedBullet,
                "code {code}"
            );
        }
        // Retired.
        for code in [54, 177] {
            assert_eq!(
                VendorCalcMethod::from_code(code).unwrap_err(),
                CalcMethodError::Retired(code)
            );
        }
        // Deferred inflation-linked and excluded structures stay unknown.
        for code in [56, 57, 59, 77, 103, 104, 111, 125, 126, 133, 192, 199] {
            assert_eq!(
                VendorCalcMethod::from_code(code).unwrap_err(),
                CalcMethodError::UnknownCode(code),
                "code {code}"
            );
        }
    }

    #[test]
    fn codes_212_to_269_rows_retired_and_excluded() {
        for code in [216, 219, 223, 228, 269] {
            assert_eq!(
                VendorCalcMethod::from_code(code).unwrap().applies_to,
                BondKind::FixedBullet,
                "code {code}"
            );
        }
        for code in [227, 233] {
            assert_eq!(
                VendorCalcMethod::from_code(code).unwrap().applies_to,
                BondKind::FloatingRate,
                "code {code}"
            );
        }
        for code in [235, 238] {
            assert_eq!(
                VendorCalcMethod::from_code(code).unwrap_err(),
                CalcMethodError::Retired(code)
            );
        }
        for code in [212, 241] {
            assert_eq!(
                VendorCalcMethod::from_code(code).unwrap_err(),
                CalcMethodError::UnknownCode(code)
            );
        }
    }

    #[test]
    fn codes_273_to_325_rows_retired_excluded_and_deferred() {
        for code in [273, 280, 284, 287, 299, 300, 311, 317, 324] {
            assert_eq!(
                VendorCalcMethod::from_code(code).unwrap().applies_to,
                BondKind::FixedBullet,
                "code {code}"
            );
        }
        assert_eq!(
            VendorCalcMethod::from_code(311).unwrap().conventions.ex_div,
            Some(ExDivRule {
                days: 14,
                day_type: DayType::Calendar
            })
        );
        assert_eq!(
            VendorCalcMethod::from_code(317)
                .unwrap()
                .conventions
                .quote_method,
            YieldQuoteMethod::SimpleInterest
        );
        assert_eq!(
            VendorCalcMethod::from_code(324)
                .unwrap()
                .conventions
                .quote_method,
            YieldQuoteMethod::JapaneseSimple
        );
        assert_eq!(
            VendorCalcMethod::from_code(325).unwrap_err(),
            CalcMethodError::Retired(325)
        );
        for code in [276, 292, 303, 305, 320] {
            assert_eq!(
                VendorCalcMethod::from_code(code).unwrap_err(),
                CalcMethodError::UnknownCode(code),
                "code {code}"
            );
        }
    }

    #[test]
    fn codes_325_to_5593_rows_retired_excluded_and_deferred() {
        for code in [
            334, 335, 343, 348, 352, 356, 364, 377, 393, 394, 397, 1407, 5593,
        ] {
            assert_eq!(
                VendorCalcMethod::from_code(code).unwrap().applies_to,
                BondKind::FixedBullet,
                "code {code}"
            );
        }
        for code in [1401, 1421, 1431, 1432, 1435, 1449, 1455, 1591] {
            assert_eq!(
                VendorCalcMethod::from_code(code).unwrap().applies_to,
                BondKind::FloatingRate,
                "code {code}"
            );
        }
        // 343 reuses the Canadian hybrid; 348/364 the annual street basis.
        let c343 = VendorCalcMethod::from_code(343).unwrap().conventions;
        assert_eq!(c343.accrued_day_count, Some(DayCountFraction::Act365Fixed));
        for code in [348, 364] {
            assert_eq!(
                VendorCalcMethod::from_code(code)
                    .unwrap()
                    .conventions
                    .yield_convention,
                StreetYieldConvention::DeGovt,
                "code {code}"
            );
        }
        assert_eq!(
            VendorCalcMethod::from_code(364).unwrap().conventions.ex_div,
            Some(ExDivRule {
                days: 4,
                day_type: DayType::Business
            })
        );
        assert_eq!(
            VendorCalcMethod::from_code(393)
                .unwrap()
                .conventions
                .quote_method,
            YieldQuoteMethod::JapaneseSimple
        );
        for code in [352, 5593] {
            assert_eq!(
                VendorCalcMethod::from_code(code)
                    .unwrap()
                    .conventions
                    .quote_method,
                YieldQuoteMethod::SimpleInterest
            );
        }
        for code in [328, 347, 359, 360, 1441] {
            assert_eq!(
                VendorCalcMethod::from_code(code).unwrap_err(),
                CalcMethodError::Retired(code)
            );
        }
        for code in [327, 1409, 1423, 1445, 1451, 1459] {
            assert_eq!(
                VendorCalcMethod::from_code(code).unwrap_err(),
                CalcMethodError::UnknownCode(code),
                "code {code}"
            );
        }
    }

    #[test]
    fn codes_1193_to_1556_rows_and_deferred_linkers() {
        let tw = VendorCalcMethod::from_code(1199).unwrap();
        assert_eq!(tw.applies_to, BondKind::FixedBullet);
        assert_eq!(
            tw.conventions.quote_method,
            YieldQuoteMethod::SimpleInterest
        );
        let cdb = VendorCalcMethod::from_code(1555).unwrap();
        assert_eq!(cdb.applies_to, BondKind::FixedBullet);
        assert_eq!(cdb.conventions.quote_method, YieldQuoteMethod::Compound);
        for code in [1545, 1553, 1556] {
            assert_eq!(
                VendorCalcMethod::from_code(code).unwrap().applies_to,
                BondKind::FloatingRate,
                "code {code}"
            );
        }
        // Each of these rows preserves the static's day count.
        for code in [1199, 1545, 1553, 1555, 1556] {
            assert_eq!(
                VendorCalcMethod::from_code(code)
                    .unwrap()
                    .conventions
                    .coupon_day_count,
                None,
                "code {code}"
            );
        }
    }

    // Inflation-linked instrument kind and calc-type
    // carriage: every linker code (twelve vendor rows + two reserved-internal)
    // resolves with the InflationLinked kind; graduated rows carry a
    // `LinkerConvention`, carriage-only rows none; the Australian rows carry
    // their ex-div lags and 44 the gilt rule.
    #[test]
    fn inflation_linked_rows_and_kind() {
        for code in [
            44,
            175,
            195,
            314,
            1193,
            1195,
            1405,
            1418,
            1453,
            1543,
            1547,
            1551,
            CALC_US_TIPS,
            CALC_CANADIAN_RRB,
        ] {
            let m = VendorCalcMethod::from_code(code).unwrap();
            assert_eq!(m.applies_to, BondKind::InflationLinked, "code {code}");
            assert_eq!(m.conventions.coupon_day_count, None, "code {code}");
        }
        // Graduated rows expose their street convention…
        for (code, conv) in [
            (44, LinkerConvention::UkDmo),
            (175, LinkerConvention::AustralianKt),
            (314, LinkerConvention::AustralianKt),
            (1193, LinkerConvention::AnbimaBus252),
            (1195, LinkerConvention::AnbimaBus252),
            (CALC_US_TIPS, LinkerConvention::UsTipsReal),
            (CALC_CANADIAN_RRB, LinkerConvention::CanadianRrb),
        ] {
            assert_eq!(
                VendorCalcMethod::from_code(code)
                    .unwrap()
                    .conventions
                    .linker,
                Some(conv),
                "code {code}"
            );
        }
        // …carriage-only rows stay convention-less.
        for code in [195, 1405, 1418, 1453, 1543, 1547, 1551] {
            assert!(
                VendorCalcMethod::from_code(code)
                    .unwrap()
                    .conventions
                    .linker
                    .is_none(),
                "code {code}"
            );
        }
        assert_eq!(
            VendorCalcMethod::from_code(175).unwrap().conventions.ex_div,
            Some(ExDivRule {
                days: 7,
                day_type: DayType::Calendar
            })
        );
        assert_eq!(
            VendorCalcMethod::from_code(314).unwrap().conventions.ex_div,
            Some(ExDivRule {
                days: 14,
                day_type: DayType::Calendar
            })
        );
        // 44 carries the gilt 7-business-day rule (code-26 precedent).
        assert_eq!(
            VendorCalcMethod::from_code(44).unwrap().conventions.ex_div,
            Some(ExDivRule {
                days: 7,
                day_type: DayType::Business
            })
        );
        // Kind guards: the predicate rejects cross-kind bookings.
    }

    // Unknown code fails loud.
    #[test]
    fn unknown_code_fails_loud_naming_the_code() {
        let err = VendorCalcMethod::from_code(597).unwrap_err();
        assert_eq!(err, CalcMethodError::UnknownCode(597));
        assert!(err.to_string().contains("597"));
    }
}
