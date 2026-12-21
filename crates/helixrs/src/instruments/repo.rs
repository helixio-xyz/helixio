//! A repo: cash against a bond, returned at a far date for cash plus interest.
//!
//! By default the trade values the **cash leg** on the
//! repo curve the collateral finances on — the deposit's three datings, with the
//! far amount the contract fixes — and the collateral sits beside it as readings:
//! what it is worth, what the margin ratio requires, and what the trade is worth
//! as a package with the bond. A reverse repo is the same trade with the sign
//! flipped. [`RepoValuation`] also supports outstanding and accrued balances,
//! optionally net of the dirty collateral mark.
//!
//! The coupon a bond pays inside the term is the one thing the two contract
//! forms disagree on. A **classic** repo (GMRA) manufactures it back to the cash
//! borrower as it falls due, so the far amount is the cash plus interest. A
//! **buy/sell-back** carries it to the far leg instead, compounded at the
//! repo's own rate, and nets it there.

use std::fmt;

use jiff::civil::Date;

use crate::cashflows::coupons::OvernightCoupon;
use crate::core::vocabulary::impl_vocabulary;
use crate::instruments::bonds::FixedRateBond;
use crate::instruments::financing::FinancingError;
use crate::market::context::CollateralSpec;
use crate::statics::conventions::AccrualCompounding;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::indices::{AnyIndex, registry as index_registry};
use crate::statics::money::Currency;
use crate::statics::securities::PriceBasis;

/// Which cash balance a repo reports, before the optional security leg.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum RepoValuation {
    /// Discount unpaid cash flows including the opening exchange through its date.
    #[default]
    NetCash,
    /// Discount unpaid interest and redemption, excluding the opening exchange.
    OutstandingCash,
    /// Principal plus unpaid interest accrued to the valuation date, undiscounted.
    Accrual,
}

impl_vocabulary! {
    RepoValuation, "repo valuation";
    NetCash => "net_cash";
    OutstandingCash => "outstanding_cash";
    Accrual => "accrual";
}

/// Which way the cash goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum RepoSide {
    /// The desk borrows cash and delivers the collateral.
    Repo,
    /// The desk lends cash and receives the collateral.
    ReverseRepo,
}

impl_vocabulary! {
    RepoSide, "repo side";
    Repo        => "repo";
    ReverseRepo => "reverse", ["reverse_repo"];
}

/// Which way a securities loan's bond goes: the desk `Lend`s it out, or
/// `Borrow`s it in. A lender's loan is the repo that delivers the bond; a
/// borrower's the reverse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoanSide {
    /// The desk lends the bond and takes collateral.
    Lend,
    /// The desk borrows the bond and gives collateral.
    Borrow,
}

impl_vocabulary! {
    LoanSide, "securities loan side";
    Lend   => "lend";
    Borrow => "borrow";
}

impl LoanSide {
    /// The repo side the loan's cash leg is booked as.
    #[must_use]
    pub fn repo_side(self) -> RepoSide {
        match self {
            LoanSide::Lend => RepoSide::Repo,
            LoanSide::Borrow => RepoSide::ReverseRepo,
        }
    }
}

impl RepoSide {
    /// `+1` for the cash lender (reverse repo), `−1` for the borrower — the
    /// orientation a lending deposit carries.
    #[must_use]
    pub fn sign(self) -> f64 {
        match self {
            RepoSide::Repo => -1.0,
            RepoSide::ReverseRepo => 1.0,
        }
    }
}

impl crate::core::sides::TradeSide for RepoSide {
    fn sign(self) -> f64 {
        RepoSide::sign(self)
    }

    fn reversed(self) -> Self {
        match self {
            RepoSide::Repo => RepoSide::ReverseRepo,
            RepoSide::ReverseRepo => RepoSide::Repo,
        }
    }
}

/// `+1` borrowing the bond, `−1` lending it: the sign of the repo the loan's
/// cash leg is booked as.
impl crate::core::sides::TradeSide for LoanSide {
    fn sign(self) -> f64 {
        self.repo_side().sign()
    }

    fn reversed(self) -> Self {
        match self {
            LoanSide::Lend => LoanSide::Borrow,
            LoanSide::Borrow => LoanSide::Lend,
        }
    }
}

/// The rate the cash accrues at.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum RepoRate {
    /// A fixed simple rate, as a decimal.
    Fixed(f64),
    /// A compounded overnight index plus a simple spread, as decimals.
    Floating {
        /// The overnight index's registry code, `USD-SOFR`.
        index: String,
        /// The spread over the compounded rate.
        spread: f64,
    },
}

/// What happens to a coupon the collateral pays inside the term.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CouponTreatment {
    /// Manufactured back to the cash borrower as it falls due; the far amount
    /// is the cash plus interest.
    Classic,
    /// Carried to the far leg, compounded at the repo's own rate, and netted
    /// there.
    BuySellBack,
}

impl_vocabulary! {
    CouponTreatment, "coupon treatment";
    Classic     => "classic";
    BuySellBack => "buy_sell_back";
}

/// What a securities loan is collateralised with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum LoanCollateral {
    /// Other securities, which value nothing on the loan.
    Securities,
    /// Cash, valued as the repo at the rebate.
    Cash,
}

impl_vocabulary! {
    LoanCollateral, "loan collateral";
    Securities => "securities", ["non_cash"];
    Cash       => "cash";
}

/// The terms both constructors share.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RepoTerms {
    /// Which way the cash goes.
    pub side: RepoSide,
    /// The cash currency.
    pub currency: Currency,
    /// The near date: cash and collateral change hands.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub start: Date,
    /// The far date: they change back.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub end: Date,
    /// The rate the cash accrues at.
    pub rate: RepoRate,
    /// The accrual day count.
    pub day_count: DayCountFraction,
    /// Collateral value over cash: `1.02` is 102% margin, a 1.96% haircut.
    pub margin_ratio: f64,
    /// Whether the margin ratio applies to the clean or the dirty price.
    pub margin_basis: PriceBasis,
}

impl RepoTerms {
    /// Resolve either quote to collateral value divided by cash. With
    /// neither quote the full collateral value is advanced.
    ///
    /// # Errors
    /// Rejects two quotes, a non-positive or non-finite margin ratio, or
    /// a haircut outside the half-open interval `[0, 1)`.
    pub fn resolve_margin_ratio(
        margin_ratio: Option<f64>,
        haircut: Option<f64>,
    ) -> Result<f64, RepoError> {
        match (margin_ratio, haircut) {
            (Some(_), Some(_)) => Err(RepoError::Malformed(
                "margin_ratio and haircut are mutually exclusive",
            )),
            (None, Some(h)) if (0.0..1.0).contains(&h) => Ok(1.0 / (1.0 - h)),
            (None, Some(_)) => Err(RepoError::Malformed("haircut must be a decimal in [0, 1)")),
            (ratio, None) => {
                let ratio = ratio.unwrap_or(1.0);
                positive(ratio, "the margin ratio must be positive")?;
                Ok(ratio)
            }
        }
    }

    /// The terms a repo drafted on `template` carries: its currency, its
    /// money-market basis and its margin basis, with the caller's side,
    /// dates and rate — [`RepoTemplate::floating`](crate::statics::templates::repo::RepoTemplate::floating)
    /// for one on the market's overnight index.
    ///
    /// # Errors
    /// [`RepoError::Malformed`] if the template's currency is not a currency.
    pub fn from_template(
        template: &crate::statics::templates::repo::RepoTemplate,
        side: RepoSide,
        start: Date,
        end: Date,
        rate: RepoRate,
        margin_ratio: f64,
    ) -> Result<Self, RepoError> {
        let currency: Currency = template
            .currency
            .parse()
            .map_err(|_| RepoError::Malformed("the template's currency is not a currency"))?;
        Ok(Self {
            side,
            currency,
            start,
            end,
            rate,
            day_count: template.day_count,
            margin_ratio,
            margin_basis: template.margin_basis,
        })
    }
}

/// One coupon the cash lender is entitled to over the term, per 100 face.
///
/// Entitlement, not payment: a coupon paid inside the term belongs to the
/// holder, and so does one paid **after** the far date when the bond goes back
/// ex-dividend — its record date passed while the lender held it. The second
/// has a reinvestment period running backwards, from its payment date to the
/// far date.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct WindowCoupon {
    /// The payment date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub date: Date,
    /// The amount per 100 face.
    pub per_100: f64,
    /// For a floating buy/sell-back, the strip between the coupon's date and
    /// the far date — forwards when it pays inside the term, backwards when it
    /// pays after it.
    pub reinvested: Option<OvernightCoupon>,
}

impl WindowCoupon {
    /// Whether the coupon pays after the far date: entitled ex-dividend.
    #[must_use]
    pub fn paid_after(&self, end: Date) -> bool {
        self.date > end
    }
}

/// A repo, reverse repo or buy/sell-back on one bond.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Repo {
    /// The shared terms.
    pub terms: RepoTerms,
    /// Balance to report. Defaults to net cash.
    pub valuation: RepoValuation,
    /// Explicit trade choices take precedence over the book's convention.
    pub(crate) valuation_explicit: bool,
    /// Offset an outstanding or accrued balance with the dirty collateral mark.
    pub include_security_leg: bool,
    /// The near-leg cash amount.
    pub cash: f64,
    /// The collateral bond.
    pub collateral: FixedRateBond,
    /// The collateral's face amount.
    pub face: f64,
    /// The repo keys tried in order: the security's, its group's, the
    /// currency's general collateral. The first the market holds prices; a
    /// trade naming one key holds that key alone.
    pub repo_keys: Vec<String>,
    /// What happens to a coupon inside the term.
    pub coupons: CouponTreatment,
    /// The counterparty, for reporting.
    pub counterparty: Option<String>,
    /// The discount key the seam needs; the cash leg reads the repo curve.
    pub discount: CollateralSpec,
    /// For a floating repo, the compounding strip over `[start, end]`, at unit
    /// notional and carrying the spread.
    pub floating: Option<OvernightCoupon>,
    /// The collateral's coupons the repo passes on: those paid in
    /// `(start, end]` to a holder from the start, and one paid after the end
    /// that the returned bond has already gone ex-dividend on.
    pub window: Vec<WindowCoupon>,
    /// Interim dates the cash leg pays its interest on, strictly inside the
    /// term. Empty pays it all at the far date with the principal.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub interest_dates: Vec<Date>,
    /// For a scheduled floating repo, the compounding strip of each interim
    /// period, in order; the last period's is [`floating`](Self::floating).
    pub interest_strips: Vec<OvernightCoupon>,
    /// For a cross-currency repo, the contract FX rate the cash and the
    /// collateral were sized at: cash-currency units per collateral-currency
    /// unit. `None` when the two share a currency.
    pub fx_rate: Option<f64>,
    /// For a cross-currency repo, the collateral currency's cash collateral:
    /// the curve its bond is valued on for margin.
    pub collateral_discount: Option<CollateralSpec>,
}

/// Why a repo could not be built.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum RepoError {
    /// The cash and its floating index are in different currencies.
    MixedCurrencies(FinancingError),
    /// A term the contract cannot carry.
    Malformed(&'static str),
    /// A repo was drafted on a template of another family.
    NotARepoTemplate {
        /// The family the template is.
        family: &'static str,
    },
}

/// How much a repo is for: the collateral's face, the cash following at the
/// price and margin ratio, or the cash, the face following.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RepoAmount {
    /// The collateral face.
    Nominal(f64),
    /// The near-leg cash.
    Cash(f64),
}

impl fmt::Display for RepoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RepoError::MixedCurrencies(e) => write!(f, "{e}"),
            RepoError::Malformed(reason) => write!(f, "a repo cannot be built: {reason}"),
            RepoError::NotARepoTemplate { family } => {
                write!(
                    f,
                    "a repo is drafted on a repo template, not a {family} template"
                )
            }
        }
    }
}

impl std::error::Error for RepoError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::MixedCurrencies(error) => Some(error),
            _ => None,
        }
    }
}

fn positive(x: f64, what: &'static str) -> Result<(), RepoError> {
    if x.is_finite() && x > 0.0 {
        Ok(())
    } else {
        Err(RepoError::Malformed(what))
    }
}

impl Repo {
    /// A repo for `amount` — the collateral's face, or the near-leg cash —
    /// at `price` (per 100, on the margin basis). The other amount follows
    /// at the margin ratio: `cash = face·price/100/margin_ratio`.
    ///
    /// # Errors
    /// [`RepoError::MixedCurrencies`] when a floating index is not in the cash
    /// currency; [`RepoError::Malformed`] for an end not after the start, a
    /// non-positive amount, price or margin ratio, a rate or spread that is
    /// not finite, a collateral in another currency than the cash, a
    /// collateral maturing on or before the far date, or an index the
    /// registry does not hold as an overnight index.
    pub fn new(
        terms: RepoTerms,
        collateral: FixedRateBond,
        amount: RepoAmount,
        price: f64,
    ) -> Result<Self, RepoError> {
        match amount {
            RepoAmount::Nominal(face) => Self::from_collateral(terms, collateral, face, price),
            RepoAmount::Cash(cash) => Self::from_cash(terms, collateral, cash, price),
        }
    }

    /// A cross-currency repo for `amount` — the collateral's face, or the
    /// near-leg cash — the collateral in its own currency at `price` (per
    /// 100, in the collateral's currency, on the margin basis) and the
    /// contract `fx_rate` (cash units per collateral unit):
    /// `cash = face·price·fx_rate/100/margin_ratio`. Classic: the
    /// collateral's coupons are manufactured in its currency.
    ///
    /// # Errors
    /// [`RepoError::Malformed`] for an FX rate that is not positive and
    /// finite, a collateral in the cash currency, or as [`new`](Self::new).
    pub fn cross_currency(
        terms: RepoTerms,
        collateral: FixedRateBond,
        amount: RepoAmount,
        price: f64,
        fx_rate: f64,
    ) -> Result<Self, RepoError> {
        match amount {
            RepoAmount::Nominal(face) => {
                Self::cross_currency_from_collateral(terms, collateral, face, price, fx_rate)
            }
            RepoAmount::Cash(cash) => {
                Self::cross_currency_from_cash(terms, collateral, cash, price, fx_rate)
            }
        }
    }

    /// A repo on `cash`, with the collateral face that covers it at the
    /// margin ratio and `price` (per 100, on the margin basis).
    ///
    /// # Errors
    /// [`RepoError`] as [`Repo::new`].
    fn from_cash(
        terms: RepoTerms,
        collateral: FixedRateBond,
        cash: f64,
        price: f64,
    ) -> Result<Self, RepoError> {
        positive(cash, "the cash amount must be positive")?;
        positive(price, "the collateral price must be positive")?;
        positive(terms.margin_ratio, "the margin ratio must be positive")?;
        let face = cash * terms.margin_ratio * 100.0 / price;
        Self::build(terms, collateral, cash, face, None)
    }

    /// A repo on `face` face of collateral at `price` (per 100, on the
    /// margin basis): `cash = face·price/100/margin_ratio`.
    ///
    /// # Errors
    /// [`RepoError::MixedCurrencies`] when a floating index is not in the cash
    /// currency; [`RepoError::Malformed`] for an end not after the start, a
    /// non-positive amount, price or margin ratio, a rate or spread that is
    /// not finite, a collateral in another currency than the cash, a
    /// collateral maturing on or before the far date, or an index the
    /// registry does not hold as an overnight index.
    fn from_collateral(
        terms: RepoTerms,
        collateral: FixedRateBond,
        face: f64,
        price: f64,
    ) -> Result<Self, RepoError> {
        positive(face, "the collateral face must be positive")?;
        positive(price, "the collateral price must be positive")?;
        positive(terms.margin_ratio, "the margin ratio must be positive")?;
        let cash = face * price / 100.0 / terms.margin_ratio;
        Self::build(terms, collateral, cash, face, None)
    }

    /// A cross-currency repo on `cash`, the collateral in its own currency
    /// covering it at the margin ratio, `price` (per 100, in the collateral's
    /// currency, on the margin basis) and the contract `fx_rate` (cash units
    /// per collateral unit): `face = cash·margin_ratio·100/(price·fx_rate)`.
    /// Classic: the collateral's coupons are manufactured in its currency.
    ///
    /// # Errors
    /// [`RepoError::Malformed`] for an FX rate that is not positive and
    /// finite, a collateral in the cash currency, or as
    /// [`Repo::new`].
    fn cross_currency_from_cash(
        terms: RepoTerms,
        collateral: FixedRateBond,
        cash: f64,
        price: f64,
        fx_rate: f64,
    ) -> Result<Self, RepoError> {
        positive(cash, "the cash amount must be positive")?;
        positive(price, "the collateral price must be positive")?;
        positive(terms.margin_ratio, "the margin ratio must be positive")?;
        positive(fx_rate, "the FX rate must be positive")?;
        let face = cash * terms.margin_ratio * 100.0 / (price * fx_rate);
        Self::build(terms, collateral, cash, face, Some(fx_rate))
    }

    /// A cross-currency repo on `face` face of collateral at `price` (per
    /// 100, in its own currency) and the contract `fx_rate`:
    /// `cash = face·price·fx_rate/100/margin_ratio`.
    ///
    /// # Errors
    /// As [`Repo::cross_currency`].
    fn cross_currency_from_collateral(
        terms: RepoTerms,
        collateral: FixedRateBond,
        face: f64,
        price: f64,
        fx_rate: f64,
    ) -> Result<Self, RepoError> {
        positive(face, "the collateral face must be positive")?;
        positive(price, "the collateral price must be positive")?;
        positive(terms.margin_ratio, "the margin ratio must be positive")?;
        positive(fx_rate, "the FX rate must be positive")?;
        let cash = face * price * fx_rate / 100.0 / terms.margin_ratio;
        Self::build(terms, collateral, cash, face, Some(fx_rate))
    }

    fn build(
        terms: RepoTerms,
        collateral: FixedRateBond,
        cash: f64,
        face: f64,
        fx_rate: Option<f64>,
    ) -> Result<Self, RepoError> {
        if terms.end <= terms.start {
            return Err(RepoError::Malformed("the end must be after the start"));
        }
        if fx_rate.is_some() && collateral.currency == terms.currency {
            return Err(RepoError::Malformed(
                "a cross-currency repo's collateral is in another currency than its cash",
            ));
        }
        if collateral.currency != terms.currency && fx_rate.is_none() {
            return Err(RepoError::Malformed(
                "the collateral is in another currency than the cash: a cross-currency \
                 repo states the FX rate it was sized at (cross_currency_from_cash, fx_rate=)",
            ));
        }
        if collateral.maturity() <= terms.end {
            return Err(RepoError::Malformed(
                "the collateral must not mature on or before the far date",
            ));
        }
        let floating = match &terms.rate {
            RepoRate::Fixed(r) => {
                if !r.is_finite() {
                    return Err(RepoError::Malformed("the repo rate must be finite"));
                }
                None
            }
            RepoRate::Floating { index, spread } => {
                if !spread.is_finite() {
                    return Err(RepoError::Malformed("the repo spread must be finite"));
                }
                Some(strip(&terms, index, terms.start, terms.end, *spread)?)
            }
        };
        let mut window = Vec::new();
        // The coupons a holder from the start is owed (paid after it, not
        // forgone ex-dividend at it), less those a holder from the far date
        // would be owed instead: paid by then, or forgone by the returned bond.
        let forgone_at_end = collateral.forgone_coupon_date(terms.end);
        for (accrual_end, date, per_100, _) in collateral.coupons_and_principal_after(terms.start) {
            if per_100 == 0.0 || (date > terms.end && forgone_at_end != Some(accrual_end)) {
                continue;
            }
            let reinvested = match &terms.rate {
                RepoRate::Floating { index, spread } if date < terms.end => {
                    Some(strip(&terms, index, date, terms.end, *spread)?)
                }
                RepoRate::Floating { index, spread } if date > terms.end => {
                    Some(strip(&terms, index, terms.end, date, *spread)?)
                }
                _ => None,
            };
            window.push(WindowCoupon {
                date,
                per_100,
                reinvested,
            });
        }
        let currency = terms.currency;
        let collateral_discount = fx_rate.map(|_| CollateralSpec::Currency(collateral.currency));
        Ok(Self {
            terms,
            valuation: RepoValuation::NetCash,
            valuation_explicit: false,
            include_security_leg: false,
            cash,
            collateral,
            face,
            repo_keys: vec![currency.code().to_owned()],
            coupons: CouponTreatment::Classic,
            counterparty: None,
            discount: CollateralSpec::Currency(currency),
            floating,
            window,
            interest_dates: Vec::new(),
            interest_strips: Vec::new(),
            collateral_discount,
            fx_rate,
        })
    }

    /// The same repo paying its interest on `dates`: each period's
    /// `cash · r · τ` on its end date, the last with the principal at the far
    /// date. A floating repo compounds its index over each period on its own
    /// strip.
    ///
    /// # Errors
    /// [`RepoError::Malformed`] on a buy/sell-back (whose coupons net at the
    /// far date), or dates not strictly ascending inside the open term.
    pub fn with_interest_dates(mut self, dates: Vec<Date>) -> Result<Self, RepoError> {
        if self.coupons == CouponTreatment::BuySellBack {
            return Err(RepoError::Malformed(
                "a buy/sell-back nets its coupons at the far date and pays no interim interest",
            ));
        }
        let inside = dates
            .iter()
            .all(|d| *d > self.terms.start && *d < self.terms.end);
        if !inside || dates.windows(2).any(|w| w[0] >= w[1]) {
            return Err(RepoError::Malformed(
                "interest dates must be strictly ascending inside the repo's term",
            ));
        }
        self.interest_dates = dates;
        if let RepoRate::Floating { index, spread } = &self.terms.rate {
            let mut strips = self
                .interest_periods()
                .into_iter()
                .map(|(from, to, _)| strip(&self.terms, index, from, to, *spread))
                .collect::<Result<Vec<_>, _>>()?;
            self.floating = strips.pop();
            self.interest_strips = strips;
        }
        Ok(self)
    }

    /// The cash leg's interest periods as `(start, end, τ)`: one over the
    /// whole term, or one per interim date and the last to the far date.
    #[must_use]
    pub fn interest_periods(&self) -> Vec<(Date, Date, f64)> {
        let mut bounds = vec![self.terms.start];
        bounds.extend(&self.interest_dates);
        bounds.push(self.terms.end);
        bounds
            .windows(2)
            .map(|w| (w[0], w[1], self.terms.day_count.year_fraction(w[0], w[1])))
            .collect()
    }

    /// Select the reported cash balance and whether to offset the collateral.
    ///
    /// # Errors
    /// Net cash already includes the opening exchange. Accrual requires
    /// classic coupons because a buy/sell-back nets income into redemption.
    pub fn with_valuation(
        mut self,
        valuation: RepoValuation,
        include_security_leg: bool,
    ) -> Result<Self, RepoError> {
        self.valuation = valuation;
        self.valuation_explicit = true;
        self.include_security_leg = include_security_leg;
        self.validate_valuation()?;
        Ok(self)
    }

    pub(crate) fn validate_valuation(&self) -> Result<(), RepoError> {
        if self.include_security_leg && self.valuation == RepoValuation::NetCash {
            return Err(RepoError::Malformed(
                "include_security_leg requires outstanding_cash or accrual",
            ));
        }
        if self.valuation == RepoValuation::Accrual && self.coupons == CouponTreatment::BuySellBack
        {
            return Err(RepoError::Malformed("accrual requires classic coupons"));
        }
        Ok(())
    }

    /// Financed on `key` alone: a missing curve under it is refused naming it.
    #[must_use]
    pub fn financed_on(mut self, key: impl Into<String>) -> Self {
        self.repo_keys = vec![key.into()];
        self
    }

    /// Financed on the security's own key, its repo group's, then the
    /// currency's general collateral — the special-to-GC cascade. A missing
    /// special prices as GC; a missing GC is refused naming it.
    #[must_use]
    pub fn financed_on_security(mut self, isin: &str, group: Option<&str>) -> Self {
        self.repo_keys = vec![
            isin.to_owned(),
            group.unwrap_or(isin).to_owned(),
            self.terms.currency.code().to_owned(),
        ];
        self
    }

    /// This repo with `treatment` for the coupons inside its term.
    #[must_use]
    pub fn with_coupons(mut self, treatment: CouponTreatment) -> Self {
        self.coupons = treatment;
        self
    }

    /// This repo facing `counterparty`.
    #[must_use]
    pub fn with_counterparty(mut self, counterparty: impl Into<String>) -> Self {
        self.counterparty = Some(counterparty.into());
        self
    }

    /// `+1` for the cash lender, `−1` for the borrower.
    #[must_use]
    pub fn sign(&self) -> f64 {
        self.terms.side.sign()
    }

    /// The accrual over `[start, end]` in the repo's day count.
    #[must_use]
    pub fn year_fraction(&self) -> f64 {
        self.terms
            .day_count
            .year_fraction(self.terms.start, self.terms.end)
    }

    /// The unpaid period starts at the last interest payment through today.
    pub(crate) fn unpaid_from(&self, today: Date) -> Date {
        self.interest_dates
            .iter()
            .rev()
            .copied()
            .find(|d| *d <= today)
            .unwrap_or(self.terms.start)
    }

    /// For a floating repo started before `to`, the strip from the start to
    /// `to` — what the cash has accrued by then.
    #[must_use]
    pub fn accrued_strip(&self, to: Date) -> Option<OvernightCoupon> {
        match &self.terms.rate {
            RepoRate::Floating { index, spread } if to > self.terms.start => strip(
                &self.terms,
                index,
                self.terms.start,
                to.min(self.terms.end),
                *spread,
            )
            .ok(),
            _ => None,
        }
    }

    /// The haircut the margin ratio implies: `1 − 1/margin_ratio` (GMRA), so
    /// 102% margin is a 1.96% haircut, not 2%.
    #[must_use]
    pub fn haircut(&self) -> f64 {
        1.0 - 1.0 / self.terms.margin_ratio
    }
}

/// The compounding strip of `index` over `[from, to]` at unit notional,
/// carrying `spread`, accruing on the repo's day count.
pub(crate) fn strip(
    terms: &RepoTerms,
    index: &str,
    from: Date,
    to: Date,
    spread: f64,
) -> Result<OvernightCoupon, RepoError> {
    let Some(AnyIndex::Overnight(on)) = index_registry::lookup(index) else {
        return Err(RepoError::Malformed(
            "a floating repo needs an overnight index the registry holds",
        ));
    };
    let index_ccy: Currency = on
        .currency
        .parse()
        .map_err(|_| RepoError::Malformed("the index's currency is not a currency"))?;
    if index_ccy != terms.currency {
        return Err(RepoError::MixedCurrencies(
            FinancingError::MixedCurrencies {
                bond: index_ccy,
                funding: terms.currency,
            },
        ));
    }
    let observations = crate::cashflows::legs::overnight_observations(
        on.fixing_calendar.as_ref(),
        from,
        to,
        on.day_count,
    );
    OvernightCoupon::new(crate::OvernightCouponTerms {
        accrual_start: from,
        accrual_end: to,
        payment_date: to,
        notional: 1.0,
        gearing: 1.0,
        spread,
        day_count: terms.day_count,
        currency: terms.currency,
        index: index.to_owned(),
        observations,
        accumulation: AccrualCompounding::Compounded,
    })
    .map_err(|_| RepoError::Malformed("the overnight strip cannot be built"))
}

impl crate::instruments::Product for Repo {
    fn restruck_at_rate(&self, rate: f64) -> Option<crate::instruments::AnyInstrument> {
        match self.terms.rate {
            RepoRate::Fixed(_) => {
                let mut restruck = self.clone();
                restruck.terms.rate = RepoRate::Fixed(rate);
                Some(crate::instruments::AnyInstrument::Repo(Box::new(restruck)))
            }
            RepoRate::Floating { .. } => None,
        }
    }

    fn currency(&self) -> Currency {
        self.terms.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, Date)> {
        vec![("start", self.terms.start), ("end", self.terms.end)]
    }

    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }

    fn final_payment_date(&self) -> Option<Date> {
        Some(self.terms.end)
    }
}

/// A repo's margin position as of a valuation date — readings beside the
/// value, never part of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RepoMargin {
    /// The cash plus the interest accrued to date.
    pub exposure: f64,
    /// The collateral's value on the margin basis: face times its clean or
    /// dirty price per 100.
    pub collateral_value: f64,
    /// What the margin ratio requires against the exposure.
    pub required: f64,
    /// Collateral value less required: positive is excess, negative a call.
    pub excess: f64,
    /// `1 − 1/margin_ratio`.
    pub haircut: f64,
}

/// An open repo: booked with no far date, either side able to end it on a
/// business day's notice. On any day it is the repo that ends on the next
/// business day of its calendar — the cash and its interest from the start,
/// back the day after — and is valued, risked and tabled as that repo.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct OpenRepo {
    /// The repo as booked, ending on the business day after its start.
    pub repo: Repo,
    /// The calendar, by code, its next business day is counted on.
    pub calendar: String,
}

impl OpenRepo {
    /// `repo` held open, its far date rolled on `calendar` (a calendar code).
    /// The booked far date is replaced: the repo ends on the business day
    /// after its start until a later valuation moves it.
    ///
    /// # Errors
    /// [`RepoError::Malformed`] for interim interest dates, which an open repo
    /// has none of; otherwise as rebuilding the repo to that end.
    pub fn new(repo: Repo, calendar: impl Into<String>) -> Result<Self, RepoError> {
        if !repo.interest_dates.is_empty() {
            return Err(RepoError::Malformed(
                "an open repo pays its interest when it ends, with no interim dates",
            ));
        }
        let open = Self {
            calendar: calendar.into(),
            repo,
        };
        let start = open.repo.terms.start;
        Ok(Self {
            repo: open.on(start)?,
            calendar: open.calendar,
        })
    }

    /// The repo this one is on `as_of`: ending on the first business day
    /// after `as_of`, or after its start before it starts.
    ///
    /// # Errors
    /// As [`Repo::new`] on that far date — a collateral maturing
    /// by then, above all.
    pub fn on(&self, as_of: Date) -> Result<Repo, RepoError> {
        let calendar = crate::calendar(&self.calendar)
            .map_err(|_| RepoError::Malformed("unknown open repo calendar"))?;
        let mut end = as_of.max(self.repo.terms.start);
        loop {
            end = end
                .tomorrow()
                .map_err(|_| RepoError::Malformed("open repo roll exceeds the date range"))?;
            if calendar.is_business_day(end) {
                return self.ending_on(end);
            }
        }
    }

    /// Fix the agreed repayment date, returning a term repo without modifying
    /// the open contract. Interest still runs from the original start.
    ///
    /// # Errors
    /// A non-business day, invalid calendar or invalid repo term.
    pub fn terminate(&self, end: Date) -> Result<Repo, RepoError> {
        let calendar = crate::calendar(&self.calendar)
            .map_err(|_| RepoError::Malformed("unknown open repo calendar"))?;
        if !calendar.is_business_day(end) {
            return Err(RepoError::Malformed(
                "termination must be a business day on the repo calendar",
            ));
        }
        self.ending_on(end)
    }

    fn ending_on(&self, end: Date) -> Result<Repo, RepoError> {
        if end == self.repo.terms.end {
            return Ok(self.repo.clone());
        }
        let mut terms = self.repo.terms.clone();
        terms.end = end;
        self.repo.rebuild(terms, self.repo.cash)
    }
}

impl Repo {
    pub(crate) fn rebuild(&self, terms: RepoTerms, cash: f64) -> Result<Self, RepoError> {
        positive(cash, "repo cash must be positive")?;
        let dates: Vec<_> = self
            .interest_dates
            .iter()
            .copied()
            .filter(|d| *d > terms.start && *d < terms.end)
            .collect();
        let mut rebuilt = Repo::build(
            terms,
            self.collateral.clone(),
            cash,
            self.face,
            self.fx_rate,
        )?;
        if !dates.is_empty() {
            rebuilt = rebuilt.with_interest_dates(dates)?;
        }
        Ok(Repo {
            valuation: self.valuation,
            valuation_explicit: self.valuation_explicit,
            include_security_leg: self.include_security_leg,
            repo_keys: self.repo_keys.clone(),
            coupons: self.coupons,
            counterparty: self.counterparty.clone(),
            discount: self.discount.clone(),
            collateral_discount: self.collateral_discount.clone(),
            ..rebuilt
        })
    }
}

/// Replace a classic repo's bond and face amount from this snapshot onward.
/// Retain the cash contract and its financing keys unless a new key is given.
///
/// # Errors
/// Requires a bilateral classic repo, positive face, matching collateral
/// currency and a bond that outlives the repo.
pub fn substitute_repo_collateral(
    instrument: &crate::AnyInstrument,
    collateral: FixedRateBond,
    nominal: f64,
    repo_key: Option<&str>,
) -> Result<crate::AnyInstrument, RepoError> {
    use crate::AnyInstrument;
    let mut next = instrument.clone();
    let repo = match &mut next {
        AnyInstrument::Repo(repo) => repo.as_mut(),
        AnyInstrument::OpenRepo(open) => &mut open.repo,
        _ => {
            return Err(RepoError::Malformed(
                "substitution requires a Repo or OpenRepo",
            ));
        }
    };
    if repo.coupons != CouponTreatment::Classic {
        return Err(RepoError::Malformed("substitution requires a classic repo"));
    }
    positive(nominal, "replacement nominal must be positive")?;
    if collateral.currency != repo.collateral.currency {
        return Err(RepoError::Malformed(
            "replacement collateral must have the original currency",
        ));
    }
    let replacement = Repo::build(
        repo.terms.clone(),
        collateral,
        repo.cash,
        nominal,
        repo.fx_rate,
    )?;
    repo.collateral = replacement.collateral;
    repo.face = nominal;
    repo.window = replacement.window;
    if let Some(key) = repo_key {
        if key.trim().is_empty() {
            return Err(RepoError::Malformed(
                "replacement repo key must not be empty",
            ));
        }
        repo.repo_keys = vec![key.to_owned()];
    }
    Ok(next)
}

/// Replace a tri-party basket, retaining the existing cash leg and schedule.
///
/// # Errors
/// Requires a tri-party trade and an eligible nonempty allocation.
pub fn reallocate_repo(
    instrument: &crate::AnyInstrument,
    allocation: Vec<TriPartyAllocation>,
) -> Result<crate::AnyInstrument, RepoError> {
    let crate::AnyInstrument::TriPartyRepo(tri) = instrument else {
        return Err(RepoError::Malformed("reallocation requires a TriPartyRepo"));
    };
    let leg = &tri.cash_leg;
    let schedule = leg
        .repo_keys
        .first()
        .ok_or(RepoError::Malformed("missing tri-party schedule"))?;
    let mut updated = TriPartyRepo::new(leg.terms.clone(), leg.cash, schedule, allocation)?;
    let mut cash_leg = leg.clone();
    cash_leg.collateral = updated.cash_leg.collateral;
    updated.cash_leg = cash_leg;
    Ok(crate::AnyInstrument::TriPartyRepo(Box::new(updated)))
}

/// Return the term repo obtained by fixing an open repo's repayment date.
///
/// # Errors
/// Refuses other products or an invalid date under [`OpenRepo::terminate`].
pub fn terminate_repo(
    instrument: &crate::AnyInstrument,
    end: Date,
) -> Result<crate::AnyInstrument, RepoError> {
    let crate::AnyInstrument::OpenRepo(open) = instrument else {
        return Err(RepoError::Malformed("terminate_repo requires an OpenRepo"));
    };
    Ok(crate::AnyInstrument::Repo(Box::new(open.terminate(end)?)))
}

impl crate::instruments::Product for OpenRepo {
    fn restruck_at_rate(&self, rate: f64) -> Option<crate::instruments::AnyInstrument> {
        match self.repo.terms.rate {
            RepoRate::Fixed(_) => {
                let mut restruck = self.clone();
                restruck.repo.terms.rate = RepoRate::Fixed(rate);
                Some(crate::instruments::AnyInstrument::OpenRepo(Box::new(
                    restruck,
                )))
            }
            RepoRate::Floating { .. } => None,
        }
    }

    fn currency(&self) -> Currency {
        self.repo.terms.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, Date)> {
        vec![("start", self.repo.terms.start)]
    }

    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }

    fn final_payment_date(&self) -> Option<Date> {
        None
    }
}

/// A securities loan: a bond lent for a fee on its market value, accrued
/// each day on the day count and paid at the end of each of the loan's
/// interest periods — monthly where the repo carries monthly interest dates,
/// else once at the end — against collateral. Cash
/// collateral is a repo at the rebate the lender pays on it — the lender of
/// the bond is the borrower of the cash — and other bonds as collateral change
/// hands and come back, worth nothing on the loan.
///
/// It is carried by [`loan`](Self::loan), the repo that lends the bond: its
/// side (`Repo` for the lender of the bond), dates, interest dates, day
/// count, bond, face and financing keys, at the rebate for cash
/// collateral, which pays on the same dates as the fee.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SecuritiesLoan {
    /// The repo that lends the bond, at the rebate for cash collateral.
    pub loan: Repo,
    /// The lending fee, a simple annual rate on the bond's dirty value.
    pub fee: f64,
    /// What the loan is collateralised with: cash, valued as the repo at
    /// the rebate, or other securities, which value nothing on the loan.
    pub collateral: LoanCollateral,
    /// Mark the fee at discounted value or as unpaid daily accrual.
    #[cfg_attr(feature = "serde", serde(default))]
    pub fee_valuation: crate::FundingValuation,
    /// Discount curve for fee payments, independent of the cash rebate.
    #[cfg_attr(feature = "serde", serde(default))]
    pub fee_discounting: crate::FundingDiscounting,
}

impl SecuritiesLoan {
    /// `loan` lending its bond for `fee`, against cash at the loan's rate (the
    /// rebate) or against other securities, as `collateral` says.
    ///
    /// # Errors
    /// [`RepoError::Malformed`] for a fee that is not finite, or a
    /// cross-currency or buy/sell-back loan.
    pub fn new(loan: Repo, fee: f64, collateral: LoanCollateral) -> Result<Self, RepoError> {
        if !fee.is_finite() {
            return Err(RepoError::Malformed("the lending fee must be finite"));
        }
        if loan.fx_rate.is_some() || loan.coupons == CouponTreatment::BuySellBack {
            return Err(RepoError::Malformed(
                "a securities loan is classic and in one currency",
            ));
        }
        Ok(Self {
            loan,
            fee,
            collateral,
            fee_valuation: crate::FundingValuation::Mtm,
            fee_discounting: crate::FundingDiscounting::Csa,
        })
    }

    /// `+1` for the lender of the bond, who earns the fee; `−1` for the
    /// borrower.
    #[must_use]
    pub fn fee_sign(&self) -> f64 {
        -self.loan.sign()
    }

    /// This loan financed on `key` alone, as
    /// [`Repo::financed_on`] finances its carrier.
    #[must_use]
    pub fn financed_on(mut self, key: impl Into<String>) -> Self {
        self.loan = self.loan.financed_on(key);
        self
    }

    /// This loan financed on the security's own key, its repo group's, then
    /// general collateral, as [`Repo::financed_on_security`] finances its
    /// carrier.
    #[must_use]
    pub fn financed_on_security(mut self, isin: &str, group: Option<&str>) -> Self {
        self.loan = self.loan.financed_on_security(isin, group);
        self
    }

    /// This loan paying its fee, and its rebate against cash, on each of
    /// `dates` and at the end, as [`Repo::with_interest_dates`] schedules its
    /// carrier.
    ///
    /// # Errors
    /// As [`Repo::with_interest_dates`].
    pub fn with_interest_dates(mut self, dates: Vec<Date>) -> Result<Self, RepoError> {
        self.loan = self.loan.with_interest_dates(dates)?;
        Ok(self)
    }
}

impl crate::instruments::Product for SecuritiesLoan {
    fn currency(&self) -> Currency {
        self.loan.terms.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, Date)> {
        vec![
            ("start", self.loan.terms.start),
            ("end", self.loan.terms.end),
        ]
    }

    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }

    fn final_payment_date(&self) -> Option<Date> {
        Some(self.loan.terms.end)
    }
}

/// One bond a tri-party agent allocates against the cash, with the haircut
/// the collateral schedule applies to it.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TriPartyAllocation {
    /// The bond allocated.
    pub bond: FixedRateBond,
    /// Its face amount.
    pub face: f64,
    /// The schedule's haircut on it, in `[0, 1)`: its value counts at
    /// `1 − haircut`.
    pub haircut: f64,
}

/// A tri-party repo: cash against a basket an agent allocates under a
/// collateral schedule. The cash leg is a repo's, financed on the schedule's
/// repo curve then the currency's general collateral; the agent manages the
/// basket's coupons and substitutions, so the leg carries none, and the
/// allocation is margined at market net of its haircuts.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TriPartyRepo {
    /// The cash leg, as a repo with no coupons of its own.
    pub cash_leg: Repo,
    /// The basket the agent has allocated.
    pub allocation: Vec<TriPartyAllocation>,
}

impl TriPartyRepo {
    /// `cash` lent or borrowed on `terms` under the collateral `schedule`
    /// (its repo curve key), against `allocation`.
    ///
    /// # Errors
    /// [`RepoError::Malformed`] for an empty allocation, a bond in another
    /// currency or maturing within the term, a face that is not positive,
    /// or a haircut outside `[0, 1)`; otherwise as [`Repo::new`].
    pub fn new(
        terms: RepoTerms,
        cash: f64,
        schedule: &str,
        allocation: Vec<TriPartyAllocation>,
    ) -> Result<Self, RepoError> {
        let Some(first) = allocation.first() else {
            return Err(RepoError::Malformed("a tri-party repo needs an allocation"));
        };
        for held in &allocation {
            if held.bond.currency != terms.currency || held.bond.maturity() <= terms.end {
                return Err(RepoError::Malformed(
                    "a tri-party allocation is in the cash currency and outlives the term",
                ));
            }
            positive(held.face, "an allocated face must be positive")?;
            if !(0.0..1.0).contains(&held.haircut) {
                return Err(RepoError::Malformed("a haircut is in [0, 1)"));
            }
        }
        let currency = terms.currency.code().to_owned();
        // The first bond carries the leg's dates and checks; its coupons are
        // the agent's, not the leg's.
        let mut cash_leg = Repo::new(
            terms,
            first.bond.clone(),
            crate::RepoAmount::Cash(cash),
            100.0,
        )?;
        cash_leg.window.clear();
        cash_leg.repo_keys = vec![schedule.to_owned(), currency];
        Ok(Self {
            cash_leg,
            allocation,
        })
    }
}

impl crate::instruments::Product for TriPartyRepo {
    fn restruck_at_rate(&self, rate: f64) -> Option<crate::instruments::AnyInstrument> {
        match self.cash_leg.terms.rate {
            RepoRate::Fixed(_) => {
                let mut restruck = self.clone();
                restruck.cash_leg.terms.rate = RepoRate::Fixed(rate);
                Some(crate::instruments::AnyInstrument::TriPartyRepo(Box::new(
                    restruck,
                )))
            }
            RepoRate::Floating { .. } => None,
        }
    }

    fn currency(&self) -> Currency {
        self.cash_leg.terms.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, Date)> {
        vec![
            ("start", self.cash_leg.terms.start),
            ("end", self.cash_leg.terms.end),
        ]
    }

    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }

    fn final_payment_date(&self) -> Option<Date> {
        Some(self.cash_leg.terms.end)
    }
}
