//! Instrument quotes, calibration targets and bond calibration instruments.

use super::CalibrationError;
use crate::core::scalar::Scalar;
use crate::curves::discount::{CurveError, YieldCurve};
use crate::instruments::AnyInstrument;
use crate::market::context::{Priceable, PricingView};
use crate::market::store::MarketContext;
use jiff::civil::Date;

/// How the calibration quote determines the target value.
///
/// Par and spread instruments embed the quote and target zero. A priced
/// instrument targets the quote times its monetary conversion factor at
/// the applicable valuation or settlement date. The solver, Jacobian and
/// repricing check all use this convention.
///
/// The kind is **declared**, never inferred from whether an instrument happens
/// to support `par_rate`. Inferring it would make a ladder's arithmetic depend
/// on which error a product returns, and would silently change every ladder
/// containing a product that later gained one.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum QuoteKind {
    /// The instrument is at par: the residual is its value, driven to zero, and
    /// the quote is its par rate. Every deposit, swap, FRA and CDS calibration instrument.
    Par,
    /// The instrument trades at a price: the residual is its value less that
    /// price, and the quote *is* the price. A bond.
    ///
    /// Carries the **scale** between the quote's units and the instrument's
    /// money — for a bond quoted per 100 face, `face/100` — and not the target
    /// itself. The target is then `quote × scale`, so the two cannot disagree
    /// and the quote read back at the solution is `npv / scale`.
    ///
    /// That the scale is a property of the *instrument* and not of the declared
    /// quote is what makes the verification mean anything. Carrying a target
    /// alongside the quote, and scaling the Jacobian read by their ratio, makes
    /// the declared quote cancel out — the check then passes for every quote,
    /// including wrong ones.
    Priced {
        /// Money per unit of quote. For a bond quoted per 100 face, `face/100`.
        money_per_quote: f64,
        /// The date the price is **for**, when that is not the curve's
        /// reference: a bond quoted for T+1 settlement.
        ///
        /// The price is then compared with the instrument's value forwarded to
        /// that date on the curve under solve — its flows after settlement,
        /// over `DF(settlement)` — rather than with its value today. The
        /// forwarding cannot be done before the solve, because `DF(settlement)`
        /// is on the curve being built. `None`, or a date at or before the
        /// reference, compares with today's value, and is bit-identical to a
        /// calibration instrument that never carried one.
        #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
        settlement: Option<Date>,
    },
    /// The instrument is at par, but what the market quotes is a **spread**:
    /// the residual is its value driven to zero exactly as for [`Par`], and the
    /// quote is read back through `par_spread` rather than `par_rate`. A tenor
    /// basis swap, a cross-currency basis swap, an averaged-versus-compounded
    /// overnight basis.
    ///
    /// [`Par`]: QuoteKind::Par
    ///
    /// The residual is the same quantity as `Par`'s, and this is not a
    /// duplicate variant for that reason: what differs is the quantity the
    /// **Jacobian column is with respect to**. A basis calibration instrument's sensitivity is
    /// per unit of spread, and reading `par_rate` on a basis swap would
    /// differentiate a fixed rate the ladder never solved — the same failure
    /// `Priced` exists to prevent, one instrument along.
    Spread,
}

impl QuoteKind {
    /// Which quantity the quote is.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            QuoteKind::Par => "par",
            QuoteKind::Spread => "spread",
            QuoteKind::Priced { .. } => "priced",
        }
    }

    /// Money per unit of quote, where the quote is a price.
    #[must_use]
    pub fn money_per_quote(&self) -> Option<f64> {
        match self {
            QuoteKind::Priced {
                money_per_quote, ..
            } => Some(*money_per_quote),
            _ => None,
        }
    }

    /// The date a price is for, where it is stated and not the reference.
    #[must_use]
    pub fn settlement(&self) -> Option<Date> {
        match self {
            QuoteKind::Priced { settlement, .. } => *settlement,
            _ => None,
        }
    }
}

/// A quoted instrument, its pillar date and the convention for its quote.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CalibrationInstrument {
    /// The pillar date this calibration instrument solves for.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub pillar: Date,
    /// The instrument the calibration instrument is quoted on. Held behind a handle so a copy
    /// of the ladder — every calibration keeps one to refit from — copies no
    /// schedule: an overnight leg's coupons carry a year of daily
    /// observations each.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::inline"))]
    pub instrument: std::sync::Arc<AnyInstrument>,
    /// The quote the instrument was built at, in its own units — a par rate, a
    /// spread, an upfront, or a price.
    ///
    /// The instrument already embeds this number, so the field is the caller's
    /// **declaration** of which of the instrument's scalars is the quote. That
    /// is not redundancy for its own sake: a par sensitivity is a derivative
    /// with respect to this scalar, so something has to name it, and no
    /// accessor on the instrument union does. It is **verified** at
    /// calibration, against whichever quantity [`kind`](Self::kind) names.
    pub quote: f64,
    /// Whether the quote is a par rate or a price — see [`QuoteKind`].
    pub kind: QuoteKind,
    /// The tenor the calibration instrument was quoted at, where it was built from one — the
    /// `5Y` a desk's quote sheet says, which the pillar date alone loses. It
    /// labels the calibration instrument's column of a par ladder.
    pub tenor: Option<crate::statics::time::period::Period>,
    /// A label for a calibration instrument quoted at no tenor — the futures contract (`DEC26`)
    /// or the window a step pillar covers — which labels its column of a par
    /// ladder where a tenor would.
    pub label: Option<String>,
    /// The identity the calibration instrument's pillar carries on a step curve — the meeting
    /// that decides the window it closes, or the turn it covers. `None` on
    /// every plain calibration instrument, whose pillar is an anonymous knot.
    pub knot: Option<crate::statics::meetings::KnotKind>,
    /// A window built without a schedule that could name it: the bank and the
    /// window start, so a market pinning that bank's schedule stamps the
    /// meeting at the pin. `None` on every other calibration instrument.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub awaiting_meeting: Option<(crate::statics::meetings::CentralBank, Date)>,
    /// Whether the calibration instrument marks its instrument's **projection** rather than the
    /// discount it would otherwise solve: an NDS, whose payments all convert
    /// by one factor, identifies its index's forward curve and barely the
    /// offshore discount, so its strip solves the projection against the held
    /// settlement and offshore discounts. `false` on every other calibration instrument.
    pub solves_projection: bool,
    /// The projection a tenor basis calibration instrument solves, by index code, where a
    /// recipe names it: that leg's curve, the other leg's held, whichever leg
    /// carries the spread. `None` on every other calibration instrument, and on a basis calibration instrument
    /// built by hand, which solves its spread leg's index.
    pub solves_index: Option<String>,
    /// Whether a term index's calibration instrument solves the **discount** curve, pinned as
    /// that index's projection too: a swap strip a recipe lists as its
    /// discount, in a market that marks one curve off its swaps. `false` on
    /// every other calibration instrument, where a term index's calibration instrument solves its projection over
    /// a held discount; an overnight index's calibration instrument solves both without it.
    pub solves_discount: bool,
}

impl CalibrationInstrument {
    /// The date the underlying instrument starts accruing — see
    /// [`AnyInstrument::accrual_start`](crate::instruments::AnyInstrument::accrual_start).
    #[must_use]
    pub fn accrual_start(&self) -> Option<Date> {
        self.instrument.accrual_start()
    }

    /// This calibration instrument solving its instrument's projection, against every discount
    /// it reads held — an NDS strip's reading.
    #[must_use]
    pub fn solving_projection(mut self) -> Self {
        self.solves_projection = true;
        self
    }

    /// This term-index calibration instrument solving the discount curve, which then projects
    /// its index as well: a single-curve strip's reading.
    #[must_use]
    pub fn solving_discount(mut self) -> Self {
        self.solves_discount = true;
        self
    }

    /// This tenor basis calibration instrument solving the projection of `index`, one of its
    /// legs' index codes, against the other leg's, held.
    #[must_use]
    pub fn solving_index(mut self, index: impl Into<String>) -> Self {
        self.solves_index = Some(index.into());
        self
    }

    /// This calibration instrument labelled with the tenor it was quoted at.
    #[must_use]
    pub fn with_tenor(mut self, tenor: crate::statics::time::period::Period) -> Self {
        self.tenor = Some(tenor);
        self
    }

    /// This calibration instrument labelled by a spelling that is not a tenor — a futures
    /// contract, a meeting window.
    #[must_use]
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// This calibration instrument marked as a window of `bank` opening on `start` that no
    /// schedule has named yet.
    #[must_use]
    pub fn awaiting_meeting(
        mut self,
        bank: crate::statics::meetings::CentralBank,
        start: Date,
    ) -> Self {
        self.awaiting_meeting = Some((bank, start));
        self
    }

    /// This calibration instrument with its meeting stamped from `market`'s schedule for the
    /// bank it awaits, where that schedule opens a window on its start;
    /// unchanged otherwise.
    #[must_use]
    pub fn named_by(mut self, market: &MarketContext) -> Self {
        if self.knot.is_none()
            && let Some((bank, start)) = self.awaiting_meeting.clone()
            && let Some(decision) = market
                .try_meetings(&bank)
                .and_then(|s| s.decision_opening(start))
        {
            let id = crate::statics::meetings::MeetingId::new(bank.clone(), decision);
            self.label = Some(format!("{bank} {decision}"));
            self.knot = Some(crate::statics::meetings::KnotKind::Meeting(id));
        }
        self
    }

    /// This calibration instrument's pillar carrying `knot` on the step curve the ladder solves.
    #[must_use]
    pub fn with_knot(mut self, knot: crate::statics::meetings::KnotKind) -> Self {
        self.knot = Some(knot);
        self
    }

    /// How a ladder names this calibration instrument's column: its tenor, else its label, else
    /// its pillar date.
    #[must_use]
    pub fn column_label(&self) -> String {
        match (&self.tenor, &self.label) {
            (Some(tenor), _) => tenor.to_string(),
            (None, Some(label)) => label.clone(),
            (None, None) => self.pillar.to_string(),
        }
    }

    /// A calibration instrument whose instrument is **at par**: the ladder solves its pillar so
    /// the instrument is worth nothing, and `quote` is its par rate.
    #[must_use]
    pub fn par(pillar: Date, instrument: AnyInstrument, quote: f64) -> Self {
        CalibrationInstrument {
            pillar,
            instrument: std::sync::Arc::new(instrument),
            quote,
            kind: QuoteKind::Par,
            tenor: None,
            label: None,
            knot: None,
            awaiting_meeting: None,
            solves_projection: false,
            solves_index: None,
            solves_discount: false,
        }
    }

    /// A calibration instrument whose instrument trades at a **price**: the ladder solves its
    /// pillar so the instrument is worth `quote × money_per_quote`.
    ///
    /// `money_per_quote` converts the quote's units into the instrument's money
    /// — `face/100` for a bond quoted per 100 face. It belongs to the
    /// instrument, not to the quote, which is what lets the declared quote be
    /// checked rather than merely carried.
    #[must_use]
    pub fn priced(
        pillar: Date,
        instrument: AnyInstrument,
        quote: f64,
        money_per_quote: f64,
    ) -> Self {
        CalibrationInstrument {
            pillar,
            instrument: std::sync::Arc::new(instrument),
            quote,
            kind: QuoteKind::Priced {
                money_per_quote,
                settlement: None,
            },
            tenor: None,
            label: None,
            knot: None,
            awaiting_meeting: None,
            solves_projection: false,
            solves_index: None,
            solves_discount: false,
        }
    }

    /// A calibration instrument whose instrument trades at a **price for settlement on
    /// `settlement`**: the ladder solves its pillar so the instrument's value
    /// forwarded to `settlement` is `quote × money_per_quote`.
    ///
    /// For a market that quotes T+1 or T+2 on a curve referenced today. See
    /// [`QuoteKind::Priced`] for what is compared.
    #[must_use]
    pub fn priced_for_settlement(
        pillar: Date,
        instrument: AnyInstrument,
        quote: f64,
        money_per_quote: f64,
        settlement: Date,
    ) -> Self {
        CalibrationInstrument {
            pillar,
            instrument: std::sync::Arc::new(instrument),
            quote,
            kind: QuoteKind::Priced {
                money_per_quote,
                settlement: Some(settlement),
            },
            tenor: None,
            label: None,
            knot: None,
            awaiting_meeting: None,
            solves_projection: false,
            solves_index: None,
            solves_discount: false,
        }
    }

    /// A calibration instrument quoted as a **spread** on its floating leg: the ladder solves its
    /// pillar so the instrument is worth nothing, exactly as for [`CalibrationInstrument::par`],
    /// and `quote` is its par *spread*.
    ///
    /// The instrument must already carry `quote` on the leg it is quoted on —
    /// the residual is the instrument's own value, so a swap built at a
    /// different spread would solve its pillar to the wrong place and then fail
    /// the quote check rather than silently succeed.
    #[must_use]
    pub fn spread(pillar: Date, instrument: AnyInstrument, quote: f64) -> Self {
        CalibrationInstrument {
            pillar,
            instrument: std::sync::Arc::new(instrument),
            quote,
            kind: QuoteKind::Spread,
            tenor: None,
            label: None,
            knot: None,
            awaiting_meeting: None,
            solves_projection: false,
            solves_index: None,
            solves_discount: false,
        }
    }

    /// The priced calibration instrument an **upfront-quoted** credit default swap is: the
    /// contract with its upfront removed, the upfront as the quote, and the
    /// contract's notional as the money per unit quote — so the residual is
    /// the buyer's value less what the buyer would pay, and the ladder solves
    /// the same curve a spread-quoted contract would. Takes the single-name
    /// and index contracts; any other instrument is returned unchanged as a
    /// par calibration instrument, which the ladder's own checks then refuse by name.
    ///
    /// The upfront is paid on the contract's **cash-settlement** date, and the
    /// contract discounts it from there, so the quote is a price for that
    /// settlement: the calibration instrument compares the running contract's value forwarded to
    /// it. Compared with its value today instead, the ladder would solve a
    /// curve on which the quoted contract itself is not worth zero, by the
    /// upfront times one less the settlement discount factor.
    pub fn upfront(pillar: Date, contract: AnyInstrument, upfront: f64) -> Self {
        let (instrument, notional, settlement) = match contract {
            AnyInstrument::Cds(c) => {
                let (notional, settlement) = (c.notional, c.cash_settlement);
                (
                    AnyInstrument::Cds(c.with_upfront(0.0)),
                    notional,
                    settlement,
                )
            }
            AnyInstrument::ConfiguredCds(c) => {
                let (notional, settlement) = (c.trade.notional, c.trade.cash_settlement);
                (
                    c.trade.with_upfront(0.0).with_cds_config(c.config),
                    notional,
                    settlement,
                )
            }
            AnyInstrument::IndexCds(i) => {
                let (notional, settlement) = (i.cds.notional, i.cds.cash_settlement);
                (
                    AnyInstrument::IndexCds(Box::new((*i).with_upfront(0.0))),
                    notional,
                    settlement,
                )
            }
            other => return Self::par(pillar, other, upfront),
        };
        match settlement {
            Some(date) => Self::priced_for_settlement(pillar, instrument, upfront, notional, date),
            None => Self::priced(pillar, instrument, upfront, notional),
        }
    }

    /// This calibration instrument at another quote, its instrument re-struck so it carries it:
    /// a priced calibration instrument takes `quote` as its price; a par calibration instrument sets the scalar
    /// the quote is — every fixed coupon of a vanilla or overnight swap's
    /// fixed leg, a deposit's rate, an FRA's struck rate, a zero-coupon swap's
    /// fixed rate, a credit default swap's running coupon, and a STIR
    /// future's futures rate (its traded price `100 − 100·quote`); a spread
    /// calibration instrument sets a tenor basis or cross-currency swap's spread on its spread
    /// leg. What a scenario moving a curve's quotes solves its ladder again
    /// from.
    ///
    /// # Errors
    /// [`CalibrationError::Malformed`] for a par or spread calibration instrument on any other
    /// instrument, whose quote the instrument embeds in a way this cannot
    /// re-strike.
    pub fn requoted(&self, quote: f64) -> Result<Self, CalibrationError> {
        let instrument = match self.kind {
            QuoteKind::Priced { .. } => Some((*self.instrument).clone()),
            QuoteKind::Par => self.instrument.restruck_at_rate(quote),
            QuoteKind::Spread => self.instrument.restruck_at_spread(quote),
        }
        .ok_or(CalibrationError::Malformed(
            "only a swap, deposit, FRA, rate future, basis swap, credit default swap or \
             priced calibration_instrument can be requoted",
        ))?;
        Ok(CalibrationInstrument {
            instrument: std::sync::Arc::new(instrument),
            quote,
            ..self.clone()
        })
    }

    /// The calibration instrument's own money scale: what a residual in the instrument's money
    /// is read against, so a solve tolerance means the same thing whatever
    /// the calibration instrument's size.
    ///
    /// A priced calibration instrument's money is sized by `money_per_quote` — a CDS upfront
    /// calibration instrument carries the contract's full notional there, a bond `face/100` —
    /// so that is its scale, floored at one for a quote already in money
    /// terms. A par or spread calibration instrument is built at whatever notional the caller
    /// chose, unit notional in every template ladder, and no accessor on the
    /// instrument union reports it, so its scale is one; a caller solving a
    /// par ladder at a real notional scales [`Tolerance::residual`](super::Tolerance::residual) instead.
    #[must_use]
    pub fn money_scale(&self) -> f64 {
        match self.kind {
            QuoteKind::Par | QuoteKind::Spread => 1.0,
            QuoteKind::Priced {
                money_per_quote, ..
            } => money_per_quote.abs().max(1.0),
        }
    }

    /// The value the ladder drives this underlying instrument to: zero at par —
    /// whether the quote is a rate or a spread — and the quote in the
    /// instrument's money for a priced calibration instrument.
    #[must_use]
    pub fn target(&self) -> f64 {
        match self.kind {
            QuoteKind::Par | QuoteKind::Spread => 0.0,
            QuoteKind::Priced {
                money_per_quote, ..
            } => self.quote * money_per_quote,
        }
    }

    /// The value the ladder compares with [`target`](Self::target): the
    /// instrument's value today, or — for a priced calibration instrument quoted for a later
    /// settlement — its value on that date, in the curve under solve.
    ///
    /// A bond's flows between today and settlement belong to whoever holds it
    /// today, so they are dropped before forwarding rather than carried: a
    /// price for settlement buys only what is paid after it. Any other
    /// instrument is forwarded whole.
    ///
    /// # Errors
    /// [`CalibrationError`] if the instrument or the curve cannot be read.
    pub fn value<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<R, CalibrationError> {
        let QuoteKind::Priced {
            settlement: Some(settlement),
            ..
        } = self.kind
        else {
            return Ok(Priceable::npv(&*self.instrument, view)?);
        };
        if settlement <= view.as_of {
            return Ok(Priceable::npv(&*self.instrument, view)?);
        }
        let after = match &*self.instrument {
            AnyInstrument::Callable(c) if c.schedule.is_empty() && c.issuer.is_none() => {
                crate::instruments::bonds::curve_npv(&c.bond, &view.disc, settlement)?
            }
            other => Priceable::npv(other, view)?,
        };
        Ok(after / view.disc.discount(settlement)?)
    }
}

/// Why a bond could not be made a calibration instrument.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum BondCalibrationInstrumentError {
    /// The static could not be materialised into a bond.
    Bond(CurveError),
    /// A measure-and-units pair this helper does not serve.
    UnsupportedQuote {
        /// The measure asked for.
        measure: crate::statics::securities::BondMeasure,
        /// The units it was expressed in.
        units: crate::statics::securities::QuoteUnits,
    },
    /// A spread quote presupposes the benchmark this calibration instrument would calibrate.
    CircularSpread,
}

impl std::fmt::Display for BondCalibrationInstrumentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BondCalibrationInstrumentError::Bond(e) => write!(f, "{e}"),
            BondCalibrationInstrumentError::UnsupportedQuote { measure, units } => write!(
                f,
                "a {measure:?} quote in {units:?} is not a bond calibration instrument this ladder can build"
            ),
            BondCalibrationInstrumentError::CircularSpread => write!(
                f,
                "a spread quote presupposes the benchmark this calibration instrument would calibrate"
            ),
        }
    }
}

impl std::error::Error for BondCalibrationInstrumentError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            BondCalibrationInstrumentError::Bond(e) => Some(e),
            _ => None,
        }
    }
}

/// A **priced** calibration instrument from a quote-less bond static and a tagged market quote.
///
/// The exact-fit half of building a curve out of bonds: zeros at the short end,
/// on-the-runs beyond, mixing freely with rate helpers in one ladder. For an
/// overdetermined universe — many more bonds than pillars — a smoother is the
/// right tool and this is not it.
///
/// # The quote converts once, here
///
/// | measure × units | becomes |
/// |---|---|
/// | yield, basis points | a dirty price, through the crate's street solver |
/// | clean price, per cent of par | that price plus accrued |
/// | dirty price, per cent of par | that price |
/// | a spread | refused: it presupposes the benchmark being calibrated |
///
/// Converting once means the ladder never inverts a yield, so no
/// implicit-function splice appears in the solve and the Newton slope is the
/// seeded derivative the solver already computes.
///
/// **What that costs:** a yield-supplied quote's par sensitivity is then a
/// sensitivity to the bond's *price*, not to its yield. Divide by the bond's
/// own DV01 for the latter.
///
/// # Settlement
///
/// `settlement` is the date the quote is for: the accrued and the yield
/// conversion are taken there, and the calibration instrument records it. A bond quoted for the
/// curve's own reference date is the common case. One quoted for T+1 is compared with its value **at** T+1 on the
/// curve under solve — see [`QuoteKind::Priced`] — which no caller can do
/// beforehand, because `DF(T+1)` is on the curve being built.
///
/// # Errors
/// [`BondCalibrationInstrumentError`] for an unsupported or circular quote, a static that will
/// not materialise, or a yield that implies no price.
pub fn bond_calibration_instrument(
    stat: &crate::statics::securities::BondStatic,
    quote: &crate::statics::securities::BondQuote,
    settlement: Date,
) -> Result<CalibrationInstrument, BondCalibrationInstrumentError> {
    use crate::instruments::bonds::{CallableBond, FixedRateBond, dirty_price};
    use crate::statics::securities::{BondMeasure, QuoteUnits};

    let bond = FixedRateBond::from_static(stat).map_err(BondCalibrationInstrumentError::Bond)?;
    let basis = stat.yield_convention.basis(bond.frequency);

    // The dirty price per 100 face the calibration instrument is quoted at.
    let dirty = match (quote.measure, quote.units) {
        (BondMeasure::Spread, _) => return Err(BondCalibrationInstrumentError::CircularSpread),
        (BondMeasure::Yield, QuoteUnits::BasisPoints) => {
            dirty_price(&bond, quote.value / 1e4, settlement, basis)
        }
        (BondMeasure::Yield, QuoteUnits::PercentOfPar) => {
            dirty_price(&bond, quote.value / 100.0, settlement, basis)
        }
        (BondMeasure::CleanPrice, QuoteUnits::PercentOfPar) => {
            quote.value + bond.accrued(settlement)
        }
        (BondMeasure::DirtyPrice, QuoteUnits::PercentOfPar) => quote.value,
        (measure, units) => {
            return Err(BondCalibrationInstrumentError::UnsupportedQuote { measure, units });
        }
    };
    let pillar = bond.maturity();
    // A price per 100 face buys `face/100` of money.
    let money_per_quote = bond.face / 100.0;
    let instrument = AnyInstrument::Callable(Box::new(CallableBond::new(bond, Vec::new())));
    Ok(CalibrationInstrument::priced_for_settlement(
        pillar,
        instrument,
        dirty,
        money_per_quote,
        settlement,
    ))
}
