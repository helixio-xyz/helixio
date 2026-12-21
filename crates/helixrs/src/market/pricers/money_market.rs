//! Deposits, loans and callable money-market instruments.

use super::common::{
    exact_step, exercise_steps, hull_white_parameters, oas_solve, require_annuity, step_credit,
};
use crate::core::scalar::Scalar;
use crate::curves::discount::YieldCurve;
use crate::instruments::bonds;
use crate::market::context::{
    Priceable, PricingError, PricingRiskFactors, PricingView, RiskFactors,
};
use crate::models::lattice::{
    DEFAULT_STEPS_PER_YEAR, DiscretizedAsset, HullWhiteLattice, TimeGrid,
};

/// `DiscretizedCallableBond` with its flows and strikes in the pricing
/// mode: a callable loan's floating coupons read the curves.
struct DiscretizedCallableMoneyMarket<R> {
    coupons: Vec<(usize, R)>,
    exercises: Vec<(usize, R, bonds::CallKind)>,
    last: usize,
}

impl<R> DiscretizedCallableMoneyMarket<R> {
    fn new(mut coupons: Vec<(usize, R)>, mut exercises: Vec<(usize, R, bonds::CallKind)>) -> Self {
        let last = coupons.iter().map(|c| c.0).max().unwrap_or(0);
        coupons.sort_by_key(|c| c.0);
        exercises.sort_by_key(|e| e.0);
        Self {
            coupons,
            exercises,
            last,
        }
    }
}

impl<R: Scalar> DiscretizedAsset<R> for DiscretizedCallableMoneyMarket<R> {
    fn last_step(&self) -> usize {
        self.last
    }

    /// As `DiscretizedCallableBond`'s: exercise on the ex-flow
    /// continuation, then this slice's flows.
    fn adjust_values(&self, step: usize, _l: &HullWhiteLattice<R>, values: &mut [R]) {
        let lo = self.exercises.partition_point(|e| e.0 < step);
        let hi = self.exercises.partition_point(|e| e.0 <= step);
        for &(_, k, kind) in &self.exercises[lo..hi] {
            for v in values.iter_mut() {
                let exercised = match kind {
                    bonds::CallKind::Call => k.value() < v.value(),
                    bonds::CallKind::Put => k.value() > v.value(),
                };
                if exercised {
                    *v = k;
                }
            }
        }
        let lo = self.coupons.partition_point(|c| c.0 < step);
        let hi = self.coupons.partition_point(|c| c.0 <= step);
        for &(_, amount) in &self.coupons[lo..hi] {
            for v in values.iter_mut() {
                *v = *v + amount;
            }
        }
    }
}

/// [`super::common::risky_on_view`] with the default walk starting at `default_from` — a
/// loan or deposit not yet drawn cannot default on principal it has not lent.
fn risky_from<R: Scalar>(
    flows: &[(jiff::civil::Date, R)],
    face_at: impl Fn(jiff::civil::Date) -> f64,
    default_from: jiff::civil::Date,
    maturity: jiff::civil::Date,
    view: &PricingView<'_, R>,
    product: &'static str,
) -> Result<R, PricingError> {
    let credit = view
        .credit
        .as_ref()
        .ok_or(PricingError::UnsupportedForProduct {
            entry_point: "npv without a resolved credit curve",
            product,
        })?;
    let recovery = credit
        .recovery()
        .ok_or(PricingError::UnsupportedForProduct {
            entry_point: "npv without a market recovery",
            product,
        })?;
    Ok(bonds::risky_value(
        flows,
        face_at,
        maturity,
        &view.disc,
        credit,
        recovery,
        default_from,
    )?)
}

// --- MoneyMarket ----------------------------------------------------------------

use crate::instruments::money_market::{
    CallableMoneyMarket, CreditLinkedMoneyMarket, MoneyMarket, SimpleTerms,
};

impl PricingRiskFactors for MoneyMarket {
    /// The collateral's discount curve, and a floating trade's index. A
    /// fixed trade valued on a term index is self-discounting on that
    /// index's curve: the projection it names is the only curve it reads.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let base = RiskFactors::discounted_by(&self.collateral);
        Ok(match (&self.index, &self.valuation_index) {
            (Some(_), Some(_)) => {
                return Err(PricingError::UnsupportedForProduct {
                    entry_point: "a floating trade valued on a term index",
                    product: "MoneyMarket",
                });
            }
            (Some(index), None) | (None, Some(index)) => base.projecting(index),
            (None, None) => base,
        })
    }
}

impl MoneyMarket {
    /// The curve every flow discounts on: the index's projection where the
    /// trade is valued on one, the discount curve otherwise.
    fn curve<'v, 'a, R: Scalar>(
        &self,
        view: &'v PricingView<'a, R>,
    ) -> &'v crate::market::context::ResolvedCurve<'a, R> {
        if self.valuation_index.is_some() {
            view.projection()
        } else {
            &view.disc
        }
    }

    /// Whether the principal is still to be placed on `as_of`. A deposit
    /// dated the valuation date has not settled: its principal still counts,
    /// so a deposit done today at the market rate is worth nothing — which
    /// is what lets it calibrate the curve it is valued on. A loan dated the
    /// valuation date has been drawn, as every other payment of that day has
    /// been made.
    fn undrawn(&self, as_of: jiff::civil::Date) -> bool {
        use crate::instruments::money_market::MoneyMarketKind;
        let start = self.start();
        start > as_of || (start == as_of && self.kind == MoneyMarketKind::Deposit)
    }

    /// The drawdown's value, while it is still to be placed.
    fn drawdown_value<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let curve = self.curve(view);
        let start = self.start();
        if !self.undrawn(view.as_of) {
            return Ok(R::additive_identity());
        }
        if start == view.as_of {
            return Ok(
                curve.discount(start)? * (self.notional() * self.drawdown.direction().sign())
            );
        }
        Ok(self.drawdown.npv(curve, view, &view.fixings)?)
    }

    /// The value of the simple shape — one fixed coupon paid with the whole
    /// principal — `±N·(−DF(start) + (1 + r·τ)·DF(maturity))`, the maturity
    /// flow risky when `risky`.
    ///
    /// **Nothing is read from the fixing store.** An overnight deposit
    /// starting on the valuation date has a published rate for its start date
    /// by construction — that is what an overnight rate is — and a contract
    /// that read it would have a value independent of the curve node it exists
    /// to determine. The ladder would then report the pillar insensitive, or
    /// pin it.
    ///
    /// Three datings, and the middle one is where a deposit parts company with
    /// a FRA. A FRA is worth nothing once its settlement date has passed,
    /// because it has cash-settled. A deposit past its start has not settled:
    /// the principal went out, and the maturity flow is still owed.
    fn simple_value<R: Scalar>(
        &self,
        terms: &SimpleTerms,
        risky: bool,
        view: &PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        let as_of = view.as_of;
        if terms.maturity <= as_of {
            return Ok(R::additive_identity());
        }
        let tau = terms.year_fraction;
        let curve = self.curve(view);
        let redemption = if risky {
            // The taker's promise: principal and interest at maturity,
            // survival-weighted, with recovery on the principal over its life.
            risky_from(
                &[(terms.maturity, R::from(terms.rate * tau + 1.0))],
                |_| 1.0,
                terms.start.max(as_of),
                terms.maturity,
                view,
                "CreditLinkedMoneyMarket",
            )?
        } else {
            curve.discount(terms.maturity)? * (terms.rate * tau + 1.0)
        };
        let value = if self.undrawn(as_of) {
            redemption - curve.discount(terms.start)?
        } else {
            // The principal has been placed; only what comes back is still
            // on the books.
            redemption
        };
        Ok(value * (self.direction.sign() * terms.notional))
    }

    /// The servicing's risky value from the booked side: the borrower's
    /// promises, signed as the lender receives them, survival-weighted with
    /// recovery on the outstanding, then turned to the side that books it —
    /// so a lender and a borrower see one credit and exact negatives.
    fn risky_servicing<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let as_of = view.as_of;
        let mut flows = Vec::new();
        for coupon in self.servicing.coupons() {
            if coupon.payment_date() <= as_of {
                continue;
            }
            let flow = coupon.project_with(view, &view.fixings, as_of)?;
            flows.push((coupon.payment_date(), flow.amount));
        }
        let lender = risky_from(
            &flows,
            |date| self.outstanding(date),
            self.start().max(as_of),
            self.maturity(),
            view,
            "CreditLinkedMoneyMarket",
        )?;
        Ok(lender * self.servicing.direction().sign())
    }

    /// The value, the servicing risky when `risky`.
    fn value<R: Scalar>(&self, risky: bool, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        if let Some(terms) = self.simple() {
            return self.simple_value(&terms, risky, view);
        }
        let drawdown = self.drawdown_value(view)?;
        if risky {
            return Ok(drawdown + self.risky_servicing(view)?);
        }
        Ok(drawdown + self.servicing.npv(self.curve(view), view, &view.fixings)?)
    }

    fn fixed_only(&self, entry_point: &'static str) -> Result<(), PricingError> {
        if self.index.is_some() {
            return Err(PricingError::UnsupportedForProduct {
                entry_point,
                product: "MoneyMarket",
            });
        }
        Ok(())
    }
}

impl<R: Scalar> Priceable<R> for MoneyMarket {
    /// The drawdown and the servicing, each on the discount curve — on the
    /// projection curve of the index a trade is valued on.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.value(false, view)
    }

    /// The fixed rate at which the trade, otherwise unchanged, is worth
    /// nothing. For one coupon paid with the principal it is the simple rate
    /// `(DF(start)/DF(maturity) − 1)/τ` — the expression the value is built
    /// from, evaluated for the rate rather than for the money, so the quote
    /// and the valuation cannot disagree about what par means. Otherwise the
    /// value is affine in the rate, and two restrikes give it exactly.
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.fixed_only("par_rate on a floating trade")?;
        if let Some(terms) = self.simple() {
            if terms.year_fraction <= 0.0 {
                return Ok(R::additive_identity());
            }
            let curve = self.curve(view);
            let ratio = curve.discount(terms.start)? / curve.discount(terms.maturity)?;
            return Ok((ratio - 1.0) / terms.year_fraction);
        }
        par_by_linearity(
            &self.with_rate(0.0),
            &self.with_rate(1.0),
            view,
            "MoneyMarket",
        )
    }

    /// On a floating trade, the spread over its index at which it is worth
    /// nothing, by two restrikes. On a fixed one, the par rate less the
    /// stated rate: zero struck at par.
    fn par_spread(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        if self.index.is_some() {
            return par_by_linearity(
                &self.with_spread(0.0),
                &self.with_spread(1.0),
                view,
                "MoneyMarket",
            );
        }
        Ok(self.par_rate(view)? - self.rate().unwrap_or(0.0))
    }
}

// --- CreditLinkedMoneyMarket ----------------------------------------------------

impl PricingRiskFactors for CreditLinkedMoneyMarket {
    /// The trade's own factors, its credit and a market recovery.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let mut base = self.money_market.risk_factors()?.referencing(&self.credit);
        base.needs_market_recovery = true;
        Ok(base)
    }
}

impl<R: Scalar> Priceable<R> for CreditLinkedMoneyMarket {
    /// The drawdown risk-free and the servicing survival-weighted, with
    /// recovery on the principal still outstanding.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.money_market.value(true, view)
    }

    /// The fixed rate at which the trade is worth nothing on its credit: the
    /// value is affine in the rate, so two restrikes give it exactly.
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.money_market
            .fixed_only("par_rate on a floating trade")?;
        if self
            .money_market
            .simple()
            .is_some_and(|t| t.year_fraction <= 0.0)
        {
            return Ok(R::additive_identity());
        }
        par_by_linearity(
            &self.with_rate(0.0),
            &self.with_rate(1.0),
            view,
            "CreditLinkedMoneyMarket",
        )
    }

    /// As [`MoneyMarket`]'s, on the credit.
    fn par_spread(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        if self.money_market.index.is_some() {
            return par_by_linearity(
                &self.with_spread(0.0),
                &self.with_spread(1.0),
                view,
                "CreditLinkedMoneyMarket",
            );
        }
        Ok(self.par_rate(view)? - self.money_market.rate().unwrap_or(0.0))
    }
}

/// The root of a value affine in one contract number, from the product
/// struck at 0 and at 1: `−V(0) / (V(1) − V(0))`.
fn par_by_linearity<R: Scalar, P: Priceable<R>>(
    at_zero: &P,
    at_one: &P,
    view: &PricingView<'_, R>,
    product: &'static str,
) -> Result<R, PricingError> {
    let base = at_zero.npv(view)?;
    let slope = at_one.npv(view)? - base;
    require_annuity(&slope, "par quote", product)?;
    Ok(-base / slope)
}

// --- CallableMoneyMarket --------------------------------------------------------

/// A callable money-market trade's servicing on its Hull-White lattice, from the lender's
/// side: its fixed flows and exercises on their steps, and each floating
/// coupon still to fix as `(start step, payment step, N)`.
struct MoneyMarketOnLattice<R: Scalar> {
    lattice: HullWhiteLattice<R>,
    flows: Vec<(usize, R)>,
    lent: Vec<(usize, usize, f64)>,
    exercises: Vec<(usize, f64, bonds::CallKind)>,
    credit: Option<crate::models::lattice::StepCredit<R>>,
}

impl<R: Scalar> MoneyMarketOnLattice<R> {
    /// The servicing's value at a continuous spread `oas` over the lattice's
    /// rate. A floating coupon still floats on the unshifted rate, so the
    /// `N` its replication lends is discounted at the spread, and weighted by
    /// survival, over its period.
    fn rollback(&self, oas: R) -> R {
        let times = &self.lattice.grid().times;
        let lifts: Vec<(usize, R)> = self
            .lent
            .iter()
            .map(|&(from, to, notional)| {
                let survival = self.credit.as_ref().map_or(R::from(1.0), |c| {
                    c.survival[from..to]
                        .iter()
                        .fold(R::from(1.0), |acc, q| acc * *q)
                });
                let carry = (-oas * (times[to] - times[from])).exponential();
                (from, survival * carry * notional)
            })
            .collect();
        let mut flows = self.flows.clone();
        flows.extend(lifts.iter().copied());
        let exercises = self
            .exercises
            .iter()
            .map(|&(step, strike, kind)| {
                let lifted = lifts
                    .iter()
                    .filter(|l| l.0 == step)
                    .fold(R::from(strike), |k, l| k - l.1);
                (step, lifted, kind)
            })
            .collect();
        let asset = DiscretizedCallableMoneyMarket::new(flows, exercises);
        self.lattice
            .rollback_risky(&asset, oas, self.credit.as_ref())
    }
}

impl CallableMoneyMarket {
    /// The servicing after the valuation on the currency's Hull-White
    /// lattice: each fixed flow, each floating coupon still to fix less its
    /// replicated lattice rate, and each right still live.
    ///
    /// # Errors
    /// American exercise on a floating trade, missing Hull-White parameters or
    /// credit, and the lattice's own errors.
    fn on_lattice<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<MoneyMarketOnLattice<R>, PricingError> {
        use crate::cashflows::coupons::AnyCoupon;
        let loan = &self.money_market;
        let valuation = view.as_of;
        if loan.index.is_some() && self.american {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "American exercise on a floating trade",
                product: "CallableMoneyMarket",
            });
        }
        let params = hull_white_parameters(view, "CallableMoneyMarket")?;
        let mut flows: Vec<(jiff::civil::Date, R)> = Vec::new();
        let mut lent: Vec<(jiff::civil::Date, jiff::civil::Date, f64)> = Vec::new();
        for coupon in loan.servicing.coupons() {
            let date = coupon.payment_date();
            if date <= valuation {
                continue;
            }
            let unfixed = match coupon {
                AnyCoupon::Ibor(f) => (f.accrual_start > valuation
                    && f.fixing_date.is_none_or(|d| d > valuation))
                .then_some((f.accrual_start, f.notional * f.gearing)),
                AnyCoupon::Overnight(f) => (f.accrual_start > valuation)
                    .then_some((f.accrual_start, f.notional * f.gearing)),
                _ => None,
            };
            let amount = match coupon {
                AnyCoupon::Fixed(f) => R::from(f.notional * f.fixed_rate * f.accrual),
                AnyCoupon::Redemption(r) => R::from(r.amount),
                _ => coupon.project_with(view, &view.fixings, valuation)?.amount,
            };
            flows.push(match unfixed {
                Some((start, notional)) => {
                    lent.push((start, date, notional));
                    let ratio = view.disc.discount(start)? / view.disc.discount(date)?;
                    (date, amount - ratio * notional)
                }
                None => (date, amount),
            });
        }
        let mut mandatory: Vec<jiff::civil::Date> = flows.iter().map(|&(d, _)| d).collect();
        mandatory.extend(lent.iter().map(|&(start, _, _)| start));
        mandatory.extend(self.schedule.iter().map(|c| c.date));
        let grid = TimeGrid::build_with_mandatory(
            valuation,
            loan.maturity(),
            DEFAULT_STEPS_PER_YEAR,
            &mandatory,
        )
        .map_err(PricingError::Curve)?;
        let lattice =
            HullWhiteLattice::build(params, grid, &view.disc).map_err(PricingError::Curve)?;
        let grid = lattice.grid();
        let start = loan.start();
        let credit = match &self.credit {
            None => None,
            // Nothing is lent before the drawdown, so nothing is recovered.
            Some(_) => Some(step_credit(
                grid,
                |date| {
                    if date < start {
                        0.0
                    } else {
                        loan.outstanding(date)
                    }
                },
                view,
                "CallableMoneyMarket",
            )?),
        };
        let flows = flows
            .into_iter()
            .map(|(date, amount)| Ok((exact_step(grid, date)?, amount)))
            .collect::<Result<Vec<_>, PricingError>>()?;
        let lent = lent
            .into_iter()
            .map(|(from, to, notional)| {
                Ok((exact_step(grid, from)?, exact_step(grid, to)?, notional))
            })
            .collect::<Result<Vec<_>, PricingError>>()?;
        let maturity = loan.maturity();
        let live = self.schedule.iter().filter(|e| e.date < maturity).collect();
        let exercises = exercise_steps(
            live,
            self.american,
            grid,
            valuation,
            |date| date,
            |entry, on| self.strike(entry, on),
        )?;
        Ok(MoneyMarketOnLattice {
            lattice,
            flows,
            lent,
            exercises,
            credit,
        })
    }

    /// The trade's quote per 100 of the principal outstanding at the
    /// valuation, clean of the interest accrued, from its servicing's value:
    /// a trade not yet drawn has no quote, and neither has a credit-linked one.
    fn quote_scale(&self, valuation: jiff::civil::Date) -> Result<(f64, f64), PricingError> {
        if valuation < self.money_market.start() || self.credit.is_some() {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "a quote on a trade not yet drawn, or credit-linked",
                product: "CallableMoneyMarket",
            });
        }
        let outstanding = self.money_market.outstanding(valuation);
        Ok((
            100.0 / outstanding,
            self.money_market.accrued(valuation) * 100.0 / outstanding,
        ))
    }
}

/// A callable money-market trade's clean price per 100 of its outstanding at
/// a continuous `oas`, in the caller's mode: the loan's counterpart of the
/// callable bond's `clean_price_at_oas_with`, quoted at the valuation date
/// rather than at a settlement date.
///
/// # Errors
/// [`PricingError::UnsupportedForProduct`] for a trade not yet drawn or
/// credit-linked; the lattice and curve errors otherwise.
pub(crate) fn money_market_clean_price_at_oas_with<R: Scalar>(
    loan: &CallableMoneyMarket,
    view: &PricingView<'_, R>,
    oas: R,
) -> Result<R, PricingError> {
    let (per_100, accrued) = loan.quote_scale(view.as_of)?;
    Ok(loan.on_lattice(view)?.rollback(oas) * per_100 - accrued)
}

/// The continuous OAS at which a callable money-market trade's clean price is
/// `clean_price`: a passive solve on one lattice, as the callable bond's
/// `callable_oas_with` is.
///
/// # Errors
/// As [`money_market_clean_price_at_oas_with`], and
/// [`PricingError::UnbracketedSolve`] when no spread in the bracket reprices
/// the quote.
pub(crate) fn money_market_oas_with<R: Scalar>(
    loan: &CallableMoneyMarket,
    view: &PricingView<'_, R>,
    clean_price: f64,
) -> Result<f64, PricingError> {
    let passive = view.passive();
    let (per_100, accrued) = loan.quote_scale(passive.as_of)?;
    let on = loan.on_lattice(&passive)?;
    oas_solve(|s| on.rollback(s) * per_100 - accrued, clean_price)
}

impl PricingRiskFactors for CallableMoneyMarket {
    /// The trade's factors, its credit when linked, and the currency's
    /// Hull-White parameters while a right can still exercise.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let mut base = self.money_market.risk_factors()?;
        if let Some(credit) = &self.credit {
            base = base.referencing(credit);
            base.needs_market_recovery = true;
        }
        Ok(if self.has_exercisable(jiff::civil::Date::MIN) {
            base.under_hull_white(self.money_market.currency)
        } else {
            base
        })
    }
}

impl<R: Scalar> Priceable<R> for CallableMoneyMarket {
    /// The drawdown off the curve, and the servicing rolled back on the
    /// Hull-White lattice from the lender's side — risky on its credit
    /// when linked — with each right exercised against its strike:
    /// the borrower calls below the continuation, the lender puts above it.
    /// With nothing left to exercise, the trade itself.
    ///
    /// A floating coupon not yet fixed is the lattice's own rate plus a
    /// deterministic remainder: `N` lent at its accrual start, survival-
    /// weighted to its payment, and its projected amount less
    /// `N·P(start)/P(payment)` paid on the payment date. Both are fixed
    /// amounts, so the rollback stays exact on one discount curve; the basis
    /// to a projection curve is held at today's forward. The `N` sits in the
    /// continuation on the boundary it lands on, so an exercise there is
    /// struck that much lower.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let loan = &self.money_market;
        let valuation = view.as_of;
        if !self.has_exercisable(valuation) {
            return loan.value(self.credit.is_some(), view);
        }
        let lender = self.on_lattice(view)?.rollback(R::from(0.0));
        let drawdown = loan.drawdown_value(view)?;
        Ok(drawdown + lender * loan.servicing.direction().sign())
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "CallableMoneyMarket",
        })
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "CallableMoneyMarket",
        })
    }
}
