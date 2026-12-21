//! An instrument's cashflow table, resolved against a market.
//!
//! [`cashflows::records`](crate::cashflows::records) knows legs and coupons and
//! nothing about markets; this is the half that knows both. It pairs the keys a
//! product **declares** with the curves the market **resolved** under them, so
//! each coupon is projected off the curve it names rather than off one curve
//! chosen for the whole table.
//!
//! **The pairing is the view's own.** A [`PricingView`] carries the
//! declaration [`resolve`] built it for, and answers each coupon's index with
//! the curve resolved under it, so the table reads exactly the curves the
//! valuation did. A product whose flows are not plain leg coupons is tabled
//! here from what its own valuation reads.
//!
//! [`resolve`]: crate::market::store::MarketView::resolve

use crate::cashflows::records::{Conversion, converted_cashflow_records};
use crate::core::scalar::Scalar;
use crate::core::sides::TradeSide;
use crate::instruments::AnyInstrument;
use crate::market::context::{PricingError, PricingRiskFactors, PricingView, RiskFactors};
use crate::market::frame::Records;

/// The entry point's name in every refusal below, so a caller reads one name
/// whichever way the table is unavailable.
const ENTRY_POINT: &str = "cashflow_records";

/// One instrument's cashflows as records, against `view`.
///
/// Each leg's coupons are projected off the curve resolved under **that
/// coupon's own index**, discounted on the instrument's collateral curve, and
/// read against the same fixings a valuation reads. The rows are the ones
/// [`cashflow_records`](crate::cashflows::records::cashflow_records) defines,
/// converted for a non-deliverable leg; this only decides which curve each coupon
/// gets and whether the table can describe the product at all.
///
/// # Errors
/// [`PricingError::UnsupportedForProduct`], naming the entry point and the
/// product, where the product carries no leg or where its **own declared risk
/// factors** say a table could not describe it. Otherwise whatever a coupon
/// reports: a missing historical fixing, or a curve query.
///
/// # What the declaration rules out
///
/// Products whose flows are not plain leg coupons — a linker, a FRA, a CDS,
/// a repo, a deliverable cross-currency swap and their like — are tabled by
/// name from what their valuation reads. For the rest, the refusal is read
/// off what the product itself said it needs rather than off a list of
/// products, so the next product on two discount curves cannot silently get a
/// table summing two currencies.
///
/// - A **foreign discount** on legs that are not all converted into one
///   settlement currency means the legs pay in two currencies on two discount
///   curves. The `pv` column would add them, and a sum of two currencies is
///   not a number.
/// - A **credit entity** means the flows are survival-weighted. A `pv` column
///   omitting the survival factor is not a present value.
///
/// A product whose value is not its schedule is refused as well; see
/// [`refuses_a_cashflow_table`].
///
/// A plausible wrong table is worse than no table — the same reasoning the
/// record writer already applies to a missing historical fixing.
pub fn instrument_cashflow_records<R: Scalar>(
    instrument: &AnyInstrument,
    view: &PricingView<'_, R>,
) -> Result<Records, PricingError> {
    if let Some(refusal) = refuses_a_cashflow_table(instrument) {
        return Err(refusal);
    }
    // A linker's flows are its real twin's coupons scaled by an index ratio,
    // which no coupon in a leg carries: tabled from what its valuation reads.
    if let AnyInstrument::InflationLinkedBond(linker) = instrument {
        return linker_records(linker, view);
    }
    // A FRA's one flow is its settlement, discounted at the contract rate,
    // which no leg's coupon models: tabled from what its valuation reads.
    if let AnyInstrument::Fra(fra) = instrument {
        return fra_records(fra, view);
    }
    // A zero-coupon inflation swap's two payments scale an index ratio at
    // valuation rather than sitting in a leg: tabled from what `npv` reads.
    if let AnyInstrument::ZeroCouponInflationSwap(swap) = instrument {
        return zero_coupon_inflation_swap_records(swap, view);
    }
    // A bond forward's one flow is its payoff at settlement, a forward price
    // carried on the repo curve rather than a coupon: tabled from `npv`'s read.
    if let AnyInstrument::BondForward(forward) = instrument {
        return bond_forward_records(forward, view);
    }
    // A bond total return swap's return is forward prices carried on the repo
    // curve, not coupons in a leg: tabled from what its two legs' values read.
    if let AnyInstrument::BondTotalReturnSwap(swap) = instrument {
        return bond_trs_records(swap, view, None);
    }
    // A CDS's premium is survival-weighted and its protection an integral,
    // neither a plain coupon value: tabled from what its valuation reads.
    if let AnyInstrument::Cds(cds) = instrument {
        return cds_records(cds, view, 1.0, crate::IsdaCdsConfig::default());
    }
    if let AnyInstrument::ConfiguredCds(c) = instrument {
        return cds_records(&c.trade, view, 1.0, c.config);
    }
    // An index CDS is its contract on the index curve, scaled by its factor.
    if let AnyInstrument::IndexCds(index) = instrument {
        return cds_records(
            &index.cds,
            view,
            index.index_factor,
            crate::IsdaCdsConfig::default(),
        );
    }
    if let AnyInstrument::Fee(fee) = instrument {
        return fee_records(fee, view);
    }
    // A repo's flows are its two cash legs and the coupons inside its term,
    // none of them a leg's coupon: tabled from what its valuation reads.
    if let AnyInstrument::SecuritiesLoan(loan) = instrument {
        return securities_loan_records(loan, view);
    }
    if let AnyInstrument::Repo(repo) = instrument {
        return repo_records(repo, view);
    }
    // A tri-party repo tables its cash leg; the basket's coupons are the
    // agent's.
    if let AnyInstrument::TriPartyRepo(tri) = instrument {
        return repo_records(&tri.cash_leg, view);
    }
    // An open repo tables the repo it is on the valuation day.
    if let AnyInstrument::OpenRepo(open) = instrument {
        let dated = open.dated(view.as_of)?;
        return repo_records(&dated, view);
    }
    // A deliverable cross-currency swap's legs pay in two currencies on two
    // curves: each tabled on its own side, its value converted into the swap's.
    if let AnyInstrument::CrossCurrency(swap) = instrument
        && swap.non_deliverable_side().is_none()
    {
        return xccy_records(swap, view);
    }
    // A cross-currency swap compiles both legs receive-oriented and subtracts
    // the one it pays; the table states each row on the side it is on.
    let flipped_pay;
    let legs = if let AnyInstrument::CrossCurrency(swap) = instrument {
        flipped_pay = swap.pay.coupons.clone().flipped();
        vec![&flipped_pay, &swap.recv.coupons]
    } else {
        instrument
            .legs()
            .ok_or(PricingError::UnsupportedForProduct {
                entry_point: ENTRY_POINT,
                product: instrument.product_name(),
            })?
    };

    // The view answers each coupon's curve from the declaration it was
    // resolved for, so the table reads exactly the curves the valuation did.
    // A security spread marks the discounting and nothing else: the coupons
    // project through the spread-free view, as the valuation's do.
    let spread_free = view.disc.has_spread().then(|| view.spread_free());
    let conversions = legs
        .iter()
        .map(|leg| conversion_of(leg, view))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(converted_cashflow_records(
        &legs,
        &view.disc,
        spread_free.as_ref().unwrap_or(view),
        &view.fixings,
        view.as_of,
        &conversions,
    )?)
}

/// A deliverable cross-currency swap's flows: the pay leg's rows (`leg` 0),
/// then the receive leg's (`leg` 1), each discounted and projected on its own
/// side's curves with its amounts in its own currency. Every `pv` is converted
/// into the swap's valuation currency at spot, as `npv` converts, and
/// `settlement_currency` names it, so the column sums to `npv`.
fn xccy_records<R: Scalar>(
    swap: &crate::instruments::rates::CrossCurrencySwap,
    view: &PricingView<'_, R>,
) -> Result<Records, PricingError> {
    use crate::cashflows::coupons::Direction;
    use crate::cashflows::legs::OneCurve;
    use crate::cashflows::records::leg_cashflow_records;
    use crate::instruments::Product;
    use crate::market::frame::Column;
    swap.check_agreed_rate(view)?;
    let (pay, recv) = swap.sides(view, ENTRY_POINT)?;
    let into = swap.currency();
    let pay_into = if into == swap.pay.currency {
        1.0
    } else {
        crate::market::pricers::today_rate_between(
            view,
            crate::marketdata::fx::CurrencyPair::new(swap.pay.currency, into),
            pay.disc,
            recv.disc,
            "CrossCurrencySwap",
        )?
        .value()
    };
    let recv_into = swap.fx_recv_to_pay(view)?.value() * pay_into;
    // Both legs are compiled receive-oriented and the value subtracts the one
    // the swap pays, so the pay leg is stated flipped, on the side it is on.
    let flipped_pay = swap.pay.coupons.clone().flipped();
    let parts = [
        (&flipped_pay, &pay, pay_into),
        (&swap.recv.coupons, &recv, recv_into),
    ];
    let resets = swap.reset_notionals(view)?;
    let mut joined: Vec<(&'static str, Column)> = Vec::new();
    for (leg_index, (leg, curves, factor)) in parts.into_iter().enumerate() {
        let side = if leg_index == 0 {
            Direction::Pay
        } else {
            Direction::Receive
        };
        let records = match resets.as_deref() {
            Some(notionals) if swap.resetting_leg == Some(side) => {
                resetting_leg_records(swap, side, curves, notionals, view)?
            }
            _ => leg_cashflow_records(
                leg,
                curves.disc,
                &OneCurve(curves.fwd),
                &view.fixings,
                view.as_of,
            )?,
        };
        let rows = records.len();
        for (position, (name, column)) in records.into_iter().enumerate() {
            let column = match (name, column) {
                ("pv", Column::Number(values)) => {
                    Column::Number(values.into_iter().map(|v| v * factor).collect())
                }
                ("leg", Column::Number(_)) => {
                    Column::Number(vec![f64::from(u8::try_from(leg_index).unwrap_or(0)); rows])
                }
                ("settlement_currency", Column::Text(_)) => {
                    Column::Text(vec![into.to_string(); rows])
                }
                (_, column) => column,
            };
            match joined.get_mut(position) {
                Some((_, existing)) => existing.extend(column),
                None => joined.push((name, column)),
            }
        }
    }
    Ok(Records::new(joined))
}

/// A resetting leg's rows in its own currency, as its value reads them: each
/// coupon on the notional set at its period's start, then an `Exchange` row
/// for the initial notional out, the step `N(i−1) − N(i)` at each later reset
/// and the final notional back. `pv` is signed for `side` and not yet
/// converted.
fn resetting_leg_records<R: Scalar>(
    swap: &crate::instruments::rates::CrossCurrencySwap,
    side: crate::cashflows::coupons::Direction,
    curves: &crate::market::pricers::SideCurves<'_, '_, R>,
    notionals: &[R],
    view: &PricingView<'_, R>,
) -> Result<Records, PricingError> {
    use crate::cashflows::coupons::{AnyCoupon, Direction};
    use crate::cashflows::records::{Row, assemble};
    use crate::curves::discount::YieldCurve;
    let leg = match side {
        Direction::Pay => &swap.pay,
        Direction::Receive => &swap.recv,
    };
    let sign = match side {
        Direction::Pay => -1.0,
        Direction::Receive => 1.0,
    };
    let as_of = curves.disc.reference_date();
    let boundaries = crate::market::pricers::leg_boundaries(leg);
    let notionals: Vec<f64> = notionals.iter().map(crate::qad::Real::value).collect();
    let row = |kind, date: Option<jiff::civil::Date>, notional: f64| Row {
        kind,
        direction: if sign > 0.0 { "receive" } else { "pay" },
        currency: leg.currency.to_string(),
        accrual_start: None,
        accrual_end: None,
        payment_date: date,
        fixing_date: None,
        notional,
        year_fraction: f64::NAN,
        rate: f64::NAN,
        amount: f64::NAN,
        discount_factor: f64::NAN,
        pv: 0.0,
        settlement_currency: String::new(),
        fx_fixing_date: None,
        leg: 0.0,
        index: leg.index.clone().unwrap_or_default(),
    };
    let mut rows = Vec::new();
    // Paired as the value pairs them: every coupon of the leg, a redemption
    // too, which accrues nothing and is stated by the exchanges below.
    for (coupon, notional) in leg.coupons.coupons().iter().zip(&notionals) {
        if coupon.payment_date() <= as_of || matches!(coupon, AnyCoupon::Redemption(_)) {
            continue;
        }
        let rate = coupon
            .payment_rate(coupon.rate(Some(curves.fwd), &view.fixings, as_of)?)
            .value();
        let amount = rate * notional * coupon.year_fraction();
        let discount_factor = curves.disc.discount(coupon.payment_date())?.value();
        rows.push(Row {
            accrual_start: coupon.accrual_start(),
            accrual_end: coupon.accrual_end(),
            fixing_date: coupon.fixing_date(),
            year_fraction: coupon.year_fraction(),
            rate,
            amount,
            discount_factor,
            pv: sign * amount * discount_factor,
            ..row(coupon.kind(), Some(coupon.payment_date()), *notional)
        });
    }
    let mut exchange =
        |date: jiff::civil::Date, amount: f64, notional: f64| -> Result<(), PricingError> {
            let discount_factor = curves.disc.discount(date)?.value();
            rows.push(Row {
                amount,
                discount_factor,
                pv: sign * amount * discount_factor,
                ..row("Exchange", Some(date), notional)
            });
            Ok(())
        };
    let (Some(first), Some(last)) = (boundaries.first(), boundaries.last()) else {
        return Ok(assemble(&[]));
    };
    let n = notionals.len();
    if *first >= as_of {
        exchange(*first, -notionals[0], notionals[0])?;
    }
    for i in 1..n {
        if boundaries[i] > as_of {
            exchange(boundaries[i], notionals[i - 1] - notionals[i], notionals[i])?;
        }
    }
    if *last > as_of {
        exchange(*last, notionals[n - 1], notionals[n - 1])?;
    }
    Ok(assemble(&rows))
}

/// A non-deliverable leg's conversion, read off the view exactly as the
/// valuation reads it; `None` for a deliverable leg.
fn conversion_of<R: Scalar>(
    leg: &crate::cashflows::legs::Leg,
    view: &PricingView<'_, R>,
) -> Result<Option<Conversion>, PricingError> {
    let (Some(nd), Some(currency)) = (leg.non_deliverable(), leg.currency()) else {
        return Ok(None);
    };
    let as_of = crate::curves::discount::YieldCurve::reference_date(&view.disc);
    let mut payments = Vec::new();
    for (pays, how) in leg.payment_dates().into_iter().zip(&nd.conversions) {
        let factor = if pays <= as_of {
            f64::NAN
        } else {
            crate::market::pricers::conversion(leg, view, currency, pays, *how)?.value()
        };
        payments.push((how.fixing_date(), factor));
    }
    Ok(Some(Conversion {
        settlement: nd.settlement.to_string(),
        payments,
    }))
}

/// Why this instrument can have no cashflow table, or `None` where it can.
///
/// **Answerable without a market**, which is the point: whether a table exists
/// at all is a property of the product, not of the curves in hand. A caller
/// checks this before resolving, so a product that could never have a table
/// says so rather than first reporting whichever market input it happens to be
/// missing. [`instrument_cashflow_records`] applies it too, so a Rust caller
/// that skips the check gets the same refusal.
///
/// The reasons: no leg at all, legs in two currencies that do not convert
/// into one, flows weighted by survival that no dedicated table states, or a
/// value that is not the schedule — a call schedule, an ex-dividend rule, a
/// cap or floor on a floating-rate note.
///
/// # Panics
/// Never. A product whose risk factors do not resolve is not refused here —
/// that is a pricing question, and it is raised where it is asked.
#[must_use]
pub fn refuses_a_cashflow_table(instrument: &AnyInstrument) -> Option<PricingError> {
    let refusal = || PricingError::UnsupportedForProduct {
        entry_point: ENTRY_POINT,
        product: instrument.product_name(),
    };
    // A linker tables its indexed flows unless its value is not them: a
    // credit-tagged one is survival-weighted.
    if let AnyInstrument::InflationLinkedBond(linker) = instrument {
        return linker.issuer.is_some().then(refusal);
    }
    // Likewise a bond forward, unless it knocks out on the issuer's default.
    if let AnyInstrument::BondForward(forward) = instrument {
        return forward.knockout_issuer.is_some().then(refusal);
    }
    // And a bond total return swap, unless a constituent's return is
    // survival-weighted on its issuer.
    if let AnyInstrument::BondTotalReturnSwap(swap) = instrument {
        let credit = swap.basket.constituents.iter().any(|c| c.issuer.is_some());
        return credit.then(refusal);
    }
    // A CDS tables both its legs, survival-weighted, beside its settlements,
    // and an index CDS the same at its factor.
    if let AnyInstrument::Cds(_) | AnyInstrument::ConfiguredCds(_) | AnyInstrument::IndexCds(_) =
        instrument
    {
        return None;
    }
    if let AnyInstrument::Repo(_)
    | AnyInstrument::OpenRepo(_)
    | AnyInstrument::TriPartyRepo(_)
    | AnyInstrument::SecuritiesLoan(_)
    | AnyInstrument::Fra(_)
    | AnyInstrument::ZeroCouponInflationSwap(_)
    | AnyInstrument::Fee(_) = instrument
    {
        return None;
    }
    if instrument.legs().is_none() {
        return Some(refusal());
    }
    // A bond whose value is not its schedule: a call schedule prices on the
    // lattice, and an ex-dividend rule decides at settlement which coupon is
    // owed — neither is a fact a row can state.
    if let AnyInstrument::Callable(c) = instrument
        && (!c.schedule.is_empty() || c.bond.ex_div.is_some())
    {
        return Some(refusal());
    }
    // Likewise a loan its borrower can prepay or its lender demand back.
    if let AnyInstrument::CallableMoneyMarket(c) = instrument
        && !c.schedule.is_empty()
    {
        return Some(refusal());
    }
    // A capped or floored note pays its coupons less an option no row states.
    if let AnyInstrument::FloatingRateNote(n) = instrument
        && (n.cap.is_some() || n.floor.is_some())
    {
        return Some(refusal());
    }
    // A deliverable cross-currency swap tables each leg on its own curves,
    // its value converted into the swap's, a resetting leg on its notionals.
    if let AnyInstrument::CrossCurrency(swap) = instrument
        && swap.non_deliverable_side().is_none()
    {
        return None;
    }
    // A non-deliverable swap declares a foreign discount, but every row it
    // reports is in one settlement currency — a leg converted into it, or a
    // leg already paying in it, as an NDCCS's other leg does — so its `pv`
    // column sums. A deliverable cross-currency swap's legs pay in two.
    let converts = instrument.legs().is_some_and(|legs| {
        let settlement = legs
            .iter()
            .find_map(|leg| leg.non_deliverable().map(|nd| nd.settlement));
        settlement.is_some_and(|settlement| {
            legs.iter()
                .all(|leg| leg.non_deliverable().is_some() || leg.currency() == Some(settlement))
        })
    });
    match instrument.risk_factors() {
        Ok(factors) if a_table_cannot_describe(&factors, converts) => Some(refusal()),
        _ => None,
    }
}

/// Whether a product's own declared risk factors rule a cashflow table out:
/// a foreign discount on legs that do not convert, or a credit entity.
fn a_table_cannot_describe(factors: &RiskFactors<'_>, converts: bool) -> bool {
    (factors.foreign_discount.is_some() && !converts) || factors.credit_entity.is_some()
}

/// A linker's indexed flows as records: an `Indexed` row per remaining real
/// coupon, its rate the real coupon rate times the index ratio observed for
/// its period, and a `Redemption` row indexed on the last period's ratio — or
/// the par amount, unmultiplied, where the redemption floor binds — exactly as
/// the pricer values them, so the `pv` column sums to the bond's value.
fn linker_records<R: Scalar>(
    linker: &crate::instruments::bonds::InflationLinkedBond,
    view: &PricingView<'_, R>,
) -> Result<Records, PricingError> {
    use crate::cashflows::coupons::AnyCoupon;
    use crate::cashflows::records::{Row, assemble};
    use crate::curves::discount::YieldCurve;
    let as_of = view.as_of;
    let currency = linker.real.currency.to_string();
    let mut rows = Vec::new();
    let mut last_period_end = None;
    for coupon in linker.real.coupons.coupons() {
        let paid = coupon.payment_date();
        if paid <= as_of {
            continue;
        }
        let discount_factor = view.disc.discount(paid)?.value();
        match coupon {
            AnyCoupon::Fixed(c) => {
                let ratio = linker.index_ratio(view, c.accrual_end)?.value();
                let rate = c.fixed_rate * ratio;
                let amount = c.notional * c.accrual * rate;
                last_period_end = Some(c.accrual_end);
                rows.push(Row {
                    kind: "Indexed",
                    direction: "receive",
                    currency: currency.clone(),
                    accrual_start: Some(c.accrual_start),
                    accrual_end: Some(c.accrual_end),
                    payment_date: Some(paid),
                    fixing_date: Some(c.accrual_end),
                    notional: c.notional,
                    year_fraction: c.accrual,
                    rate,
                    amount,
                    discount_factor,
                    pv: amount * discount_factor,
                    settlement_currency: String::new(),
                    fx_fixing_date: None,
                    leg: 0.0,
                    index: String::new(),
                });
            }
            AnyCoupon::Redemption(r) => {
                let observed = last_period_end.unwrap_or(r.payment_date);
                let ratio = linker.index_ratio(view, observed)?.value();
                let amount = if linker.redemption_floor && ratio < 1.0 {
                    r.amount
                } else {
                    r.amount * ratio
                };
                rows.push(Row {
                    kind: "Redemption",
                    direction: "receive",
                    currency: currency.clone(),
                    accrual_start: None,
                    accrual_end: None,
                    payment_date: Some(paid),
                    fixing_date: Some(observed),
                    notional: r.amount,
                    year_fraction: f64::NAN,
                    rate: f64::NAN,
                    amount,
                    discount_factor,
                    pv: amount * discount_factor,
                    settlement_currency: String::new(),
                    fx_fixing_date: None,
                    leg: 0.0,
                    index: String::new(),
                });
            }
            _ => unreachable!("a fixed-rate bond's leg holds fixed coupons and redemptions"),
        }
    }
    Ok(assemble(&rows))
}

/// A FRA's settlement as one `Settlement` row, paid on the accrual start, its
/// `pv` the FRA's value; no row once the start has passed, as `npv` reads it.
/// `amount` is the settlement in the contract's own terms (long the rate), so
/// its sign is the rate against the strike and `direction` carries the side.
fn fra_records<R: Scalar>(
    fra: &crate::instruments::rates::ForwardRateAgreement,
    view: &PricingView<'_, R>,
) -> Result<Records, PricingError> {
    use crate::cashflows::records::{Row, assemble};
    use crate::curves::discount::YieldCurve;
    use crate::market::pricers::{fra_rate, fra_settlement};
    if fra.accrual_start < view.as_of {
        return Ok(assemble(&[]));
    }
    let settlement = fra_settlement(fra, view)?.value();
    let discount_factor = view.disc.discount(fra.accrual_start)?.value();
    let row = Row {
        kind: "Settlement",
        direction: if fra.side.sign() > 0.0 {
            "receive"
        } else {
            "pay"
        },
        currency: fra.currency.to_string(),
        accrual_start: Some(fra.accrual_start),
        accrual_end: Some(fra.accrual_end),
        payment_date: Some(fra.accrual_start),
        fixing_date: Some(fra.fixing_date),
        notional: fra.notional,
        year_fraction: fra.year_fraction(),
        rate: fra_rate(fra, view)?.value(),
        amount: settlement / fra.side.sign(),
        discount_factor,
        pv: settlement * discount_factor,
        settlement_currency: String::new(),
        fx_fixing_date: None,
        leg: 0.0,
        index: fra.index.clone(),
    };
    Ok(assemble(&[row]))
}

/// A fee's one payment as a `Fee` row, `amount` unsigned and `direction`
/// carrying the side; no row once it has paid.
fn fee_records<R: Scalar>(
    fee: &crate::instruments::fee::Fee,
    view: &PricingView<'_, R>,
) -> Result<Records, PricingError> {
    use crate::cashflows::records::{Row, assemble};
    use crate::curves::discount::YieldCurve;
    if fee.payment_date <= view.as_of {
        return Ok(assemble(&[]));
    }
    let discount_factor = view.disc.discount(fee.payment_date)?.value();
    Ok(assemble(&[Row {
        kind: "Fee",
        direction: if fee.amount >= 0.0 { "receive" } else { "pay" },
        currency: fee.currency.to_string(),
        accrual_start: None,
        accrual_end: None,
        payment_date: Some(fee.payment_date),
        fixing_date: None,
        notional: fee.amount.abs(),
        year_fraction: 0.0,
        rate: 0.0,
        amount: fee.amount.abs(),
        discount_factor,
        pv: fee.amount * discount_factor,
        settlement_currency: String::new(),
        fx_fixing_date: None,
        leg: 0.0,
        index: String::new(),
    }]))
}

/// A zero-coupon inflation swap's two payments on its payment date: the
/// `Fixed` side, `N · (growth − 1)` at the fixed rate, then the
/// `Indexed` side, `N · (ratio − 1)` on the index ratio `npv` reads. `rate` is
/// the fixed rate and the index's growth over the life; the two `pv`s sum to
/// the swap's value. Both accrue to the unadjusted maturity and pay on the
/// rolled one. No rows once the payment date has passed.
fn zero_coupon_inflation_swap_records<R: Scalar>(
    swap: &crate::instruments::rates::ZeroCouponInflationSwap,
    view: &PricingView<'_, R>,
) -> Result<Records, PricingError> {
    use crate::cashflows::records::{Row, assemble};
    use crate::curves::discount::YieldCurve;
    let payment = swap.payment_date();
    if payment <= view.as_of {
        return Ok(assemble(&[]));
    }
    let discount_factor = view.disc.discount(payment)?.value();
    let growth = swap.index_ratio(view)?.value() - 1.0;
    let (fixed_side, inflation_side) = if swap.receives.sign() > 0.0 {
        ("pay", "receive")
    } else {
        ("receive", "pay")
    };
    let row = |kind, direction, rate: f64, amount: f64, signed: f64, leg, index: &str| Row {
        kind,
        direction,
        currency: swap.currency.to_string(),
        accrual_start: Some(swap.base_date),
        accrual_end: Some(swap.maturity),
        payment_date: Some(payment),
        fixing_date: None,
        notional: swap.notional,
        year_fraction: swap.fixed_year_fraction(),
        rate,
        amount,
        discount_factor,
        pv: signed * amount * discount_factor,
        settlement_currency: String::new(),
        fx_fixing_date: None,
        leg,
        index: index.to_owned(),
    };
    let fixed = swap.fixed_amount(swap.fixed_rate);
    Ok(assemble(&[
        row(
            "Fixed",
            fixed_side,
            swap.fixed_rate,
            fixed,
            -swap.receives.sign(),
            0.0,
            "",
        ),
        row(
            "Indexed",
            inflation_side,
            growth,
            swap.notional * growth,
            swap.receives.sign(),
            1.0,
            &swap.index,
        ),
    ]))
}

/// A bond forward's payoff as one `ForwardPayoff` row at settlement:
/// `amount` is `F_dirty·N/100 − strike_amount` in the contract's long
/// terms, `direction` carries the side, and `pv` is the forward's value. No
/// row once settlement has passed, as `npv` reads it.
fn bond_forward_records<R: Scalar>(
    forward: &crate::instruments::financing::BondForward,
    view: &PricingView<'_, R>,
) -> Result<Records, PricingError> {
    use crate::cashflows::records::{Row, assemble};
    use crate::curves::discount::YieldCurve;
    use crate::instruments::bonds::forward_price_on_curves;
    use crate::statics::securities::PriceBasis;
    if forward.settlement_date <= view.as_of {
        return Ok(assemble(&[]));
    }
    let repo = view
        .repo
        .as_ref()
        .ok_or(PricingError::UnsupportedForProduct {
            entry_point: ENTRY_POINT,
            product: "BondForward",
        })?;
    let price = forward_price_on_curves(
        &forward.bond,
        forward.forward_date,
        &view.disc,
        repo,
        PriceBasis::Dirty,
        forward.coupon_discounting,
    )?
    .value();
    let amount = price * forward.notional / 100.0 - forward.strike_amount();
    let discount_factor = view.disc.discount(forward.settlement_date)?.value();
    let row = Row {
        kind: "ForwardPayoff",
        direction: if forward.position.sign() > 0.0 {
            "receive"
        } else {
            "pay"
        },
        currency: forward.bond.currency.to_string(),
        accrual_start: None,
        accrual_end: None,
        payment_date: Some(forward.settlement_date),
        fixing_date: Some(forward.forward_date),
        notional: forward.notional,
        year_fraction: 0.0,
        rate: f64::NAN,
        amount,
        discount_factor,
        pv: amount * discount_factor * forward.position.sign(),
        settlement_currency: String::new(),
        fx_fixing_date: None,
        leg: 0.0,
        index: String::new(),
    };
    Ok(assemble(&[row]))
}

fn trs_return_row<R: Scalar>(
    swap: &crate::BondTotalReturnSwap,
    view: &PricingView<'_, R>,
    kind: &'static str,
    start: jiff::civil::Date,
    end: jiff::civil::Date,
    paid: jiff::civil::Date,
    amount: f64,
) -> Result<crate::cashflows::records::Row, PricingError> {
    use crate::cashflows::records::Row;
    use crate::curves::discount::YieldCurve;
    let sign = swap.sign();
    let side = |s: f64| if s > 0.0 { "receive" } else { "pay" };
    let discount_factor = view.disc.discount(paid)?.value();
    Ok(Row {
        kind,
        direction: side(if kind == "Upfront" { -sign } else { sign }),
        currency: swap.funding_currency().to_string(),
        accrual_start: Some(start),
        accrual_end: Some(end),
        payment_date: Some(paid),
        fixing_date: Some(start),
        notional: swap.notional,
        year_fraction: f64::NAN,
        rate: f64::NAN,
        amount: if kind == "Upfront" { -amount } else { amount },
        discount_factor,
        pv: amount * discount_factor * sign,
        settlement_currency: String::new(),
        fx_fixing_date: swap.cross_currency.as_ref().and(match kind {
            "Upfront" | "HaircutReturn" => None,
            "Coupon" => Some(start),
            _ => Some(paid),
        }),
        leg: 0.0,
        index: String::new(),
    })
}

/// Signed TRS cash flows, including capital exchanges. A pass-through pays
/// the remaining bond value once and has no funding coupons.
pub(crate) fn bond_trs_records<R: Scalar>(
    swap: &crate::instruments::financing::BondTotalReturnSwap,
    view: &PricingView<'_, R>,
    close: Option<&crate::MarketContext>,
) -> Result<Records, PricingError> {
    Ok(crate::cashflows::records::assemble(&trs_rows(
        swap, view, close, false,
    )?))
}

// For attribution only, separate deferred coupons from capital return and
// reinvestment interest from coupon principal. Public cash tables stay grouped.
pub(crate) fn trs_rows<R: Scalar>(
    swap: &crate::BondTotalReturnSwap,
    view: &PricingView<'_, R>,
    close: Option<&crate::MarketContext>,
    split: bool,
) -> Result<Vec<crate::cashflows::records::Row>, PricingError> {
    let package_repo = view.repo.as_ref().unwrap_or(&view.disc);
    let as_of = view.as_of;
    let resets = &swap.reset_schedule;
    let mut rows = Vec::new();
    for (day, cash) in swap.capital_flows(as_of) {
        let kind = if cash < 0.0 {
            "Upfront"
        } else {
            "HaircutReturn"
        };
        rows.push(trs_return_row(swap, view, kind, day, day, day, cash)?);
    }
    for (i, w) in resets.windows(2).enumerate() {
        let (t0, t1) = (w[0], w[1]);
        let mut period = 0.0;
        let mut separate = Vec::new();
        for (k, constituent) in swap.basket.constituents.iter().enumerate() {
            let bond = &constituent.bond;
            let repo = view
                .repo_basket
                .get(k)
                .and_then(Option::as_ref)
                .unwrap_or(package_repo);
            let n100 = swap.notional * constituent.weight / 100.0;
            let (s0, s1) = (bond.settlement_date(t0), bond.settlement_date(t1));
            if t1 > as_of {
                let (start, end) = swap.reset_prices(view, repo, k, i, (s0, s1), close)?;
                period += (end - start).value() * n100;
            }
            for (_, date, coupon, principal) in
                bond.accrued_coupons_and_principal_per_100(resets[0])
            {
                if date <= s0 || date > s1 {
                    continue;
                }
                if swap.fully_funded() {
                    if principal != 0.0 && date > as_of {
                        separate.push((
                            "Principal",
                            date,
                            date,
                            principal * n100 * swap.settlement_fx(view, date, close)?.value(),
                        ));
                    }
                } else if principal != 0.0 && t1 > as_of {
                    period += principal * n100 * swap.settlement_fx(view, t1, close)?.value();
                }
                if coupon == 0.0 {
                    continue;
                }
                let (pay, growth) = swap.coupon_payment(date, t1, repo, as_of)?;
                if pay <= as_of {
                    continue;
                }
                let coupon = coupon
                    * swap
                        .settlement_fx(view, swap.coupon_fx_date(date, pay), close)?
                        .value();
                if split {
                    separate.push(("Coupon", date, pay, coupon * n100));
                    if swap.coupon_treatment == crate::TrsCouponTreatment::Reinvested {
                        separate.push((
                            "Reinvestment",
                            date,
                            pay,
                            coupon * n100 * (growth.value() - 1.),
                        ));
                    }
                } else if swap.coupon_treatment == crate::TrsCouponTreatment::Deferred
                    && !swap.pay_coupons_immediately
                {
                    period += coupon * n100;
                } else {
                    let kind = if swap.coupon_treatment == crate::TrsCouponTreatment::Reinvested {
                        "ReinvestedCoupon"
                    } else {
                        "Coupon"
                    };
                    separate.push((kind, date, pay, coupon * n100 * growth.value()));
                }
            }
        }
        if t1 > as_of && (!swap.fully_funded() || period != 0.0) {
            let kind = if swap.fully_funded() {
                "TerminalValue"
            } else {
                "Return"
            };
            rows.push(trs_return_row(swap, view, kind, t0, t1, t1, period)?);
        }
        for (kind, date, pay, amount) in separate {
            rows.push(trs_return_row(swap, view, kind, date, pay, pay, amount)?);
        }
    }
    if !swap.fully_funded() {
        rows.extend(trs_funding_rows(swap, view, close)?);
    }
    Ok(rows)
}

/// A CDS's flows: a `Premium` row per coupon the valuation reads, with its
/// coupon details and its `pv` survival-weighted to the day before payment; a
/// `Protection` row per premium period from protection start, the notional it
/// protects, `rate` the loss given default and `pv` that period's expected
/// protection on the pricer's own integration grid; and `AccrualOnDefault`,
/// `Upfront` and `Rebate` rows where the contract has them. `pv` sums to `npv`.
/// `factor` scales every row's notional, amount and value: one for a
/// single-name contract, an index's remaining fraction for an index CDS.
fn cds_records<R: Scalar>(
    cds: &crate::instruments::credit::CreditDefaultSwap,
    view: &PricingView<'_, R>,
    factor: f64,
    config: crate::IsdaCdsConfig,
) -> Result<Records, PricingError> {
    use crate::cashflows::records::{Row, assemble};
    use crate::curves::discount::YieldCurve;
    use crate::curves::survival::SurvivalProbability;
    let legs = cds.configured_legs(view, config)?;
    let credit = view
        .credit
        .as_ref()
        .ok_or(PricingError::UnsupportedForProduct {
            entry_point: ENTRY_POINT,
            product: "CreditDefaultSwap",
        })?;
    let recovery = match cds.fixed_recovery {
        Some(r) => r,
        None => credit
            .recovery()
            .ok_or(PricingError::UnsupportedForProduct {
                entry_point: "cashflow_records without a market recovery",
                product: "CreditDefaultSwap",
            })?
            .value(),
    };
    let as_of = view.as_of;
    let effective = cds.protection_observed_from(as_of) + jiff::Span::new().days(1);
    let premium_sign = cds.premium.direction().sign();
    let row = |kind, sign, coupon| cds_row(cds, kind, sign, coupon);
    let mut rows = Vec::new();
    let coupons = cds.premium.coupons();
    // The premium leg, as the pricer reads it.
    for c in coupons {
        if c.payment_date() < effective
            || (c.payment_date() == effective
                && config.settlement_date_flows == crate::SettlementDateFlows::Exclude)
            || c.notional() * c.year_fraction() == 0.0
        {
            continue;
        }
        let rate = c.contract_rate().unwrap_or(f64::NAN);
        let amount = c.notional() * c.year_fraction() * rate;
        let discount_factor = view.disc.discount_at_ordinal(c.payment_ordinal())?.value();
        let survival = credit
            .survival_probability_at_ordinal(c.payment_ordinal() - 1)?
            .value();
        rows.push(Row {
            payment_date: Some(c.payment_date()),
            notional: c.notional(),
            year_fraction: c.year_fraction(),
            rate,
            amount,
            discount_factor,
            pv: premium_sign * amount * discount_factor * survival,
            ..row("Premium", premium_sign, Some(c))
        });
    }
    // The default leg, one row per premium period from protection start.
    let periods: Vec<&crate::cashflows::coupons::AnyCoupon> = coupons
        .iter()
        .filter(|c| {
            c.accrual_end()
                .is_some_and(|end| end > effective - jiff::Span::new().days(1))
        })
        .collect();
    let protection = cds_protection_by_period(cds, view, &periods, recovery, config.numerical_fix)?;
    for (k, pv) in protection.iter().enumerate() {
        let coupon = periods.get(k).copied();
        rows.push(Row {
            accrual_start: coupon
                .and_then(crate::cashflows::coupons::AnyCoupon::accrual_start)
                .map(|start| start.max(effective - jiff::Span::new().days(1))),
            rate: 1.0 - recovery,
            amount: cds.notional * (1.0 - recovery),
            pv: -premium_sign * pv,
            leg: 1.0,
            ..row("Protection", -premium_sign, coupon)
        });
    }
    rows.extend(cds_settlement_rows(cds, &legs, as_of));
    for row in &mut rows {
        row.notional *= factor;
        row.amount *= factor;
        row.pv *= factor;
    }
    Ok(assemble(&rows))
}

/// One CDS row with the contract's identity filled and every number empty.
fn cds_row(
    cds: &crate::instruments::credit::CreditDefaultSwap,
    kind: &'static str,
    sign: f64,
    coupon: Option<&crate::cashflows::coupons::AnyCoupon>,
) -> crate::cashflows::records::Row {
    crate::cashflows::records::Row {
        kind,
        direction: if sign > 0.0 { "receive" } else { "pay" },
        currency: cds.currency.to_string(),
        accrual_start: coupon.and_then(crate::cashflows::coupons::AnyCoupon::accrual_start),
        accrual_end: coupon.and_then(crate::cashflows::coupons::AnyCoupon::accrual_end),
        payment_date: None,
        fixing_date: None,
        notional: cds.notional,
        year_fraction: f64::NAN,
        rate: f64::NAN,
        amount: f64::NAN,
        discount_factor: f64::NAN,
        pv: 0.0,
        settlement_currency: String::new(),
        fx_fixing_date: None,
        leg: 0.0,
        index: String::new(),
    }
}

/// A CDS's accrual on default and its settlements, each a row where the
/// contract has it, signed as the pricer signs it.
fn cds_settlement_rows<R: Scalar>(
    cds: &crate::instruments::credit::CreditDefaultSwap,
    legs: &crate::market::pricers::CdsLegs<R>,
    as_of: jiff::civil::Date,
) -> Vec<crate::cashflows::records::Row> {
    use crate::cashflows::records::Row;
    let premium_sign = cds.premium.direction().sign();
    let settles = Some(cds.cash_settlement.unwrap_or(as_of));
    let mut rows = Vec::new();
    let accrual = legs.accrual.value();
    if accrual != 0.0 {
        rows.push(Row {
            pv: premium_sign * accrual,
            ..cds_row(cds, "AccrualOnDefault", premium_sign, None)
        });
    }
    let settlement_df = legs.settlement_df.value();
    if cds.upfront != 0.0 && settlement_df != 0.0 {
        let amount = cds.upfront * cds.notional;
        rows.push(Row {
            payment_date: settles,
            amount,
            discount_factor: settlement_df,
            pv: premium_sign * amount * settlement_df,
            ..cds_row(cds, "Upfront", premium_sign, None)
        });
    }
    let rebate = legs.rebate.value();
    if rebate != 0.0 {
        rows.push(Row {
            payment_date: settles,
            amount: rebate / settlement_df,
            discount_factor: settlement_df,
            pv: -premium_sign * rebate,
            ..cds_row(cds, "Rebate", -premium_sign, None)
        });
    }
    rows
}

/// A CDS's expected protection per premium period: the pricer's integration
/// grid, each interval's expected loss credited to the period its midpoint
/// falls in.
fn cds_protection_by_period<R: Scalar>(
    cds: &crate::instruments::credit::CreditDefaultSwap,
    view: &PricingView<'_, R>,
    periods: &[&crate::cashflows::coupons::AnyCoupon],
    recovery: f64,
    mode: crate::NumericalFix,
) -> Result<Vec<f64>, PricingError> {
    use crate::curves::discount::YieldCurve;
    use crate::curves::survival::SurvivalProbability;
    use crate::instruments::credit::protection_kernel;
    let credit = view
        .credit
        .as_ref()
        .ok_or(PricingError::UnsupportedForProduct {
            entry_point: ENTRY_POINT,
            product: "CreditDefaultSwap",
        })?;
    let as_of = view.as_of;
    let mut nodes: Vec<jiff::civil::Date> = credit.storage().pillar_dates().to_vec();
    nodes.extend(view.disc.storage().node_dates());
    nodes.sort_unstable();
    nodes.dedup();
    let grid = cds.integration_grid(as_of, &nodes);
    let act365 = crate::statics::daycounts::DayCountFraction::Act365Fixed;
    let mut protection = vec![0.0; periods.len().max(1)];
    for w in grid.windows(2) {
        let (a, b) = (w[0], w[1]);
        let delta = act365.year_fraction(a, b);
        if delta <= 0.0 {
            continue;
        }
        let (df_a, df_b) = (
            view.disc.discount(a)?.value(),
            view.disc.discount(b)?.value(),
        );
        let (ls_a, ls_b) = (
            credit.log_survival(a)?.value(),
            credit.log_survival(b)?.value(),
        );
        let h = (ls_a - ls_b) / delta;
        let r = (df_a.ln() - df_b.ln()) / delta;
        let term = if mode == crate::NumericalFix::Automatic {
            protection_kernel(h, df_a, ls_a.exp(), r, delta)
        } else {
            super::pricers::comparison_protection(df_a, df_b, ls_a, ls_b, mode)
        };
        let mid = a + jiff::Span::new().days((b - a).get_days() / 2);
        let k = periods
            .iter()
            .position(|c| c.accrual_end().is_some_and(|end| mid < end))
            .unwrap_or(periods.len().saturating_sub(1));
        protection[k] += cds.notional * (1.0 - recovery) * term;
    }
    Ok(protection)
}

/// A bond total return swap's `Funding` rows, one per remaining funding
/// coupon on the curve its value reads, `pv` signed against the return.
fn trs_funding_rows<R: Scalar>(
    swap: &crate::instruments::financing::BondTotalReturnSwap,
    view: &PricingView<'_, R>,
    close: Option<&crate::MarketContext>,
) -> Result<Vec<crate::cashflows::records::Row>, PricingError> {
    use crate::cashflows::records::Row;
    use crate::curves::discount::YieldCurve;
    let as_of = view.as_of;
    let currency = swap.funding_currency().to_string();
    let sign = swap.sign();
    let mut rows = Vec::new();
    if swap.funding_valuation == crate::FundingValuation::Accrual {
        if let Some((start, end, tau, rate)) = swap.funding_accrual(view)? {
            let amount = swap.funded_notional() * tau * rate.value();
            rows.push(Row {
                kind: "FundingAccrued",
                direction: if sign > 0.0 { "pay" } else { "receive" },
                currency,
                accrual_start: Some(start),
                accrual_end: Some(as_of),
                payment_date: Some(end),
                fixing_date: swap.funding_index.as_ref().map(|_| start),
                notional: swap.funded_notional(),
                year_fraction: tau,
                rate: rate.value(),
                amount,
                discount_factor: 1.0,
                pv: -amount * sign,
                settlement_currency: String::new(),
                fx_fixing_date: None,
                leg: 1.0,
                index: swap.funding_index.clone().unwrap_or_default(),
            });
        }
        return Ok(rows);
    }
    let curve = swap.funding_curve(view)?;
    let funding = swap.funding_leg(as_of, swap.funding_margin);
    for coupon in funding.coupons() {
        let paid = coupon.payment_date();
        if paid <= as_of {
            continue;
        }
        // A multi-reset P&L window can span funding observations that
        // were forecasts at the first close but have since been published.
        let printed = close.and_then(|m| {
            let start = coupon.accrual_start()?;
            if paid > m.reference_date() || start < as_of || swap.funding_gearing == 0.0 {
                return None;
            }
            m.try_fixing(swap.funding_index.as_deref()?, start)
        });
        let rate = match printed {
            Some(fixing) => swap.funding_gearing * fixing + swap.funding_margin,
            None => coupon
                .rate_with::<R, _>(&curve, &view.fixings, as_of)?
                .value(),
        };
        let amount = coupon.notional() * coupon.year_fraction() * rate;
        let discount_factor = swap.funding_discount(view)?.discount(paid)?.value();
        rows.push(Row {
            kind: "Funding",
            direction: if sign > 0.0 { "pay" } else { "receive" },
            currency: currency.clone(),
            accrual_start: coupon.accrual_start(),
            accrual_end: coupon.accrual_end(),
            payment_date: Some(paid),
            fixing_date: coupon.fixing_date(),
            notional: coupon.notional(),
            year_fraction: coupon.year_fraction(),
            rate,
            amount,
            discount_factor,
            pv: -amount * discount_factor * sign,
            settlement_currency: String::new(),
            fx_fixing_date: None,
            leg: 1.0,
            index: swap.funding_index.clone().unwrap_or_default(),
        });
    }
    Ok(rows)
}

fn repo_last_rate<R: Scalar>(
    repo: &crate::instruments::repo::Repo,
    view: &PricingView<'_, R>,
) -> Result<f64, PricingError> {
    use crate::curves::discount::YieldCurve;
    use crate::instruments::repo::RepoRate;
    Ok(match &repo.terms.rate {
        RepoRate::Fixed(r) => *r,
        RepoRate::Floating { .. } => match &repo.floating {
            Some(c) => {
                let fwd: &dyn YieldCurve<R> = view.projection();
                c.rate(Some(fwd), &view.fixings, view.as_of)?.value()
            }
            None => f64::NAN,
        },
    })
}

fn repo_balance_rows<R: Scalar>(
    repo: &crate::instruments::repo::Repo,
    view: &PricingView<'_, R>,
    rows: &mut Vec<crate::cashflows::records::Row>,
) -> Result<(), PricingError> {
    use crate::cashflows::records::Row;
    let sign = repo.sign();
    // Balance and security marks are valuation rows, not scheduled payments.
    let mark = |kind, amount: f64, side: f64| Row {
        kind,
        direction: if side < 0.0 { "pay" } else { "receive" },
        currency: repo.terms.currency.to_string(),
        accrual_start: None,
        accrual_end: None,
        payment_date: None,
        fixing_date: None,
        notional: repo.cash,
        year_fraction: f64::NAN,
        rate: f64::NAN,
        amount,
        discount_factor: 1.0,
        pv: side * amount,
        settlement_currency: String::new(),
        fx_fixing_date: None,
        leg: 0.0,
        index: String::new(),
    };
    if repo.include_security_leg {
        rows.push(mark(
            "SecurityMark",
            repo.security_value(view)?.value(),
            -sign,
        ));
    }
    if repo.valuation == crate::instruments::repo::RepoValuation::Accrual {
        rows.push(mark(
            "AccruedBalance",
            repo.accrued_balance(view)?.value(),
            sign,
        ));
    }
    Ok(())
}

/// A repo's flows as records, on the repo curve its value reads:
///
/// - `Principal`, the near cash, while the start is still ahead;
/// - `Repayment`, the far amount — cash, interest and, for a buy/sell-back,
///   the netted coupons — fixed or projected;
/// - `ManufacturedCoupon`, for a classic repo, each collateral coupon in the
///   term owed back to the cash borrower, marked `Informational`: it is the
///   collateral's flow, not the cash leg's, so it is outside the value;
/// - `NettedCoupon`, for a buy/sell-back, each coupon taken off the far leg,
///   its `rate` the compounding factor to the far date, likewise
///   `Informational` — the repayment row already carries it.
///
/// The non-informational rows' `pv` sum to the value.
fn repo_records<R: Scalar>(
    repo: &crate::instruments::repo::Repo,
    view: &PricingView<'_, R>,
) -> Result<Records, PricingError> {
    Ok(crate::cashflows::records::assemble(&repo_rows(repo, view)?))
}

fn securities_loan_records<R: Scalar>(
    loan: &crate::SecuritiesLoan,
    view: &PricingView<'_, R>,
) -> Result<Records, PricingError> {
    use crate::cashflows::records::{Row, assemble};
    let mut rows = if loan.collateral == crate::LoanCollateral::Cash {
        repo_rows(&loan.loan, view)?
    } else {
        manufactured_coupon_rows(
            &loan.loan,
            view,
            loan.fee_valuation == crate::FundingValuation::Accrual,
        )?
    };
    let terms = &loan.loan.terms;
    let accrual = loan.fee_valuation == crate::FundingValuation::Accrual;
    loan.fee_mark(view, |from, to, amount, df| {
        let signed = amount.value();
        rows.push(Row {
            kind: if accrual { "AccruedFee" } else { "Fee" },
            direction: if signed < 0.0 { "pay" } else { "receive" },
            currency: terms.currency.to_string(),
            accrual_start: Some(from),
            accrual_end: Some(to),
            payment_date: (!accrual).then_some(to),
            fixing_date: None,
            notional: loan.loan.face,
            year_fraction: terms.day_count.year_fraction(from, to),
            rate: loan.fee,
            amount: signed.abs(),
            discount_factor: df.value(),
            pv: signed * df.value(),
            settlement_currency: String::new(),
            fx_fixing_date: None,
            leg: 1.0,
            index: String::new(),
        });
    })?;
    rows.sort_by_key(|row| row.payment_date);
    Ok(assemble(&rows))
}

/// Coupon entitlements survive noncash collateral and a return before payment.
fn manufactured_coupon_rows<R: Scalar>(
    repo: &crate::Repo,
    view: &PricingView<'_, R>,
    accrual: bool,
) -> Result<Vec<crate::cashflows::records::Row>, PricingError> {
    if repo.coupons != crate::instruments::repo::CouponTreatment::Classic
        || !repo.window.iter().any(|coupon| coupon.date > view.as_of)
    {
        return Ok(Vec::new());
    }
    // Accrual-only marks resolve just the discount curve.
    let curve = if accrual {
        &view.disc
    } else {
        repo.repo_curve_of(view)?
    };
    repo_coupon_rows(repo, view, curve)
}

fn repo_rows<R: Scalar>(
    repo: &crate::Repo,
    view: &PricingView<'_, R>,
) -> Result<Vec<crate::cashflows::records::Row>, PricingError> {
    use crate::cashflows::records::Row;
    use crate::curves::discount::YieldCurve;
    let as_of = view.as_of;
    let currency = repo.terms.currency.to_string();
    let sign = repo.sign();
    let lender = |lends: bool| if lends { "pay" } else { "receive" };
    let mut rows = Vec::new();
    if repo.terms.end <= as_of {
        return manufactured_coupon_rows(
            repo,
            view,
            repo.valuation == crate::instruments::repo::RepoValuation::Accrual,
        );
    }
    repo_balance_rows(repo, view, &mut rows)?;
    if repo.valuation == crate::instruments::repo::RepoValuation::Accrual {
        return Ok(rows);
    }
    let curve = repo.repo_curve_of(view)?;
    if repo.valuation == crate::instruments::repo::RepoValuation::NetCash
        && repo.terms.start >= as_of
    {
        let df = curve.discount(repo.terms.start)?.value();
        rows.push(Row {
            kind: "Principal",
            direction: lender(sign > 0.0),
            currency: currency.clone(),
            accrual_start: None,
            accrual_end: None,
            payment_date: Some(repo.terms.start),
            fixing_date: None,
            notional: repo.cash,
            year_fraction: f64::NAN,
            rate: f64::NAN,
            amount: repo.cash,
            discount_factor: df,
            pv: -sign * repo.cash * df,
            settlement_currency: String::new(),
            fx_fixing_date: None,
            leg: 0.0,
            index: String::new(),
        });
    }
    let periods = repo.interest_periods();
    let (last_start, _, tau) = periods[periods.len() - 1];
    let index = repo
        .floating
        .as_ref()
        .map_or_else(String::new, |c| c.index.clone());
    // A scheduled repo's interim interest, each on its own date.
    if !repo.interest_dates.is_empty() {
        for (start, end, period_tau, rate) in repo.interim_periods(view)? {
            let df = curve.discount(end)?.value();
            let r = rate.value();
            let amount = repo.cash * r * period_tau;
            rows.push(Row {
                kind: "Interest",
                direction: lender(sign < 0.0),
                currency: currency.clone(),
                accrual_start: Some(start),
                accrual_end: Some(end),
                payment_date: Some(end),
                fixing_date: None,
                notional: repo.cash,
                year_fraction: period_tau,
                rate: r,
                amount,
                discount_factor: df,
                pv: sign * amount * df,
                settlement_currency: String::new(),
                fx_fixing_date: None,
                leg: 0.0,
                index: index.clone(),
            });
        }
    }
    let far = repo.far_amount(view)?.value();
    let df_end = curve.discount(repo.terms.end)?.value();
    let rate = repo_last_rate(repo, view)?;
    rows.push(Row {
        kind: "Repayment",
        direction: lender(sign < 0.0),
        currency,
        accrual_start: Some(last_start),
        accrual_end: Some(repo.terms.end),
        payment_date: Some(repo.terms.end),
        fixing_date: None,
        notional: repo.cash,
        year_fraction: tau,
        rate,
        amount: far,
        discount_factor: df_end,
        pv: sign * far * df_end,
        settlement_currency: String::new(),
        fx_fixing_date: None,
        leg: 0.0,
        index,
    });
    rows.extend(repo_coupon_rows(repo, view, curve)?);
    Ok(rows)
}

/// A repo's informational coupon rows: each coupon the lender is entitled to,
/// manufactured (classic) or netted at the far date (buy/sell-back), still
/// ahead of the valuation date.
fn repo_coupon_rows<R: Scalar>(
    repo: &crate::instruments::repo::Repo,
    view: &PricingView<'_, R>,
    curve: &crate::market::context::ResolvedCurve<'_, R>,
) -> Result<Vec<crate::cashflows::records::Row>, PricingError> {
    use crate::cashflows::records::Row;
    use crate::curves::discount::YieldCurve;
    use crate::instruments::repo::CouponTreatment;
    // The collateral's coupons are in its own currency.
    let currency = repo.collateral.currency.to_string();
    let mut rows = Vec::new();
    for coupon in &repo.window {
        let amount = coupon.per_100 * repo.face / 100.0;
        let (kind, rate, year_fraction, paid) = match repo.coupons {
            CouponTreatment::Classic => ("ManufacturedCoupon", f64::NAN, f64::NAN, coupon.date),
            CouponTreatment::BuySellBack => {
                let grown = repo.coupon_growth(coupon, view)?.value();
                let tau = if coupon.paid_after(repo.terms.end) {
                    -repo
                        .terms
                        .day_count
                        .year_fraction(repo.terms.end, coupon.date)
                } else {
                    repo.terms
                        .day_count
                        .year_fraction(coupon.date, repo.terms.end)
                };
                ("NettedCoupon", grown, tau, repo.terms.end)
            }
        };
        if paid <= view.as_of {
            continue;
        }
        // Manufactured coupons stay in the bond currency even when cash
        // is advanced on a foreign repo curve.
        let df = view
            .foreign
            .as_ref()
            .unwrap_or(curve)
            .discount(paid)?
            .value();
        rows.push(Row {
            kind,
            direction: "Informational",
            currency: currency.clone(),
            accrual_start: None,
            accrual_end: None,
            payment_date: Some(paid),
            fixing_date: Some(coupon.date),
            notional: repo.face,
            year_fraction,
            rate,
            amount,
            discount_factor: df,
            pv: f64::NAN,
            settlement_currency: String::new(),
            fx_fixing_date: None,
            leg: 0.0,
            index: String::new(),
        });
    }
    Ok(rows)
}
