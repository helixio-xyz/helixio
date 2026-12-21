//! An instrument's cashflow schedule as column-oriented records.
//!
//! The finest grain the crate reports: one row per coupon, with the dates it
//! accrues over, the rate it fixes at, the amount it pays, and what that is
//! worth. It is what reconciles a valuation period by period, and what a study
//! shows when it claims two engines agree.
//!
//! **This is a priced read, not a passive one.** A projected rate, a pay-date
//! discount factor and a present value all need curves, so this takes the same
//! things a leg walk takes. The passive half of a schedule — the dates and the
//! year fractions — is available without them, but it is not worth a second
//! entry point that returns half a table.
//!
//! Four rules the columns encode, and all four are choices:
//!
//! - **`amount` is what *that row* pays.** Almost every row is a coupon and
//!   pays on its own date. A coupon inside a leg that
//!   [accumulates](crate::cashflows::legs::Accumulation) pays nothing — the
//!   leg pays once, at the end — so such a coupon's row carries its dates,
//!   rate, year fraction and notional
//!   with its money columns empty, and the leg adds one settlement row for the
//!   payment it actually makes. Decomposing that payment across the strip would
//!   invent a schedule the trade does not have.
//! - **`kind` comes from the coupon, not the leg.** A `Leg` classifies itself
//!   only by [`Direction`], which is pay-or-receive and says nothing about
//!   fixed-or-floating. The coupon set is closed and every member names its
//!   own kind (`Fixed`, `Ibor`, `Overnight`, `Redemption` and the rest of
//!   `AnyCoupon`), so reading the kind off the coupon is both available and
//!   strictly finer: a leg mixing a coupon with a redemption
//!   yields two kinds where a leg-level label would give one.
//!
//!   **The one exception is `Settlement`**, an accumulating leg's single
//!   payment. It is the leg's row and not any coupon's, because no coupon makes
//!   that payment. The exception is stated here rather than left to be found,
//!   and it is the only row in the table that a coupon does not stand behind.
//! - **A coupon is projected off the curve *it* names.** The walk takes
//!   [`CurveByIndex`] source rather than one forward curve, and asks each coupon
//!   for its own index key. One curve for a whole table reports a two-index product's
//!   second leg off a curve that leg never reads.
//! - **`amount` is unsigned and `pv` is signed.** The amount belongs to the
//!   coupon and the sign belongs to the leg. [`Leg::npv`] applies the
//!   direction once for the whole leg for the same reason; collapsing the two
//!   here would lose which is which.
//!
//! **Every row names its leg and its index.** `leg` is the leg's position in
//! the order the instrument declares them, and `index` is the registry code
//! the row resets on, empty for a fixed coupon or a redemption, so two legs on
//! the same coupon kind split by column rather than by row order.
//!
//! **The table reports what is still owed.** A coupon whose payment date is at
//! or before the valuation date is omitted, exactly as [`Leg::npv`]'s own walk
//! omits it, and an accumulating leg whose payment has been made contributes no
//! rows at all. Discounting a payment already made is a query behind the curve's
//! own reference date, which the curves refuse — so a seasoned trade would
//! otherwise have no table rather than a shorter one.
//!
//! A cell with no value is empty rather than the row being dropped: a fixed
//! coupon has no fixing date, a redemption accrues over nothing. An absent
//! date is `Date(None)`; an absent number is `NaN`, which a dataframe reads as
//! null — and which means a test comparing emptiness must check `is_nan()`
//! rather than equality. `payment_date` is nullable like every other date
//! column, because a coupon inside an accumulating leg has no payment date to
//! report.
//!
//! [`Direction`]: crate::cashflows::coupons::Direction
//! [`Leg::npv`]: crate::cashflows::legs::Leg::npv

use jiff::civil::Date;

use super::coupons::AnyCoupon;
use super::legs::{CurveByIndex, Leg};
use super::primitives::CashflowError;
use crate::core::scalar::Scalar;
use crate::curves::discount::YieldCurve;
use crate::market::frame::{Column, Records};
use crate::marketdata::fixings::FixingsView;

/// The column names this producer emits, in order.
///
/// Stated once so the producer and anything asserting against it cannot
/// disagree, and so a rename is a visible edit rather than a drifting string.
pub const CASHFLOW_COLUMNS: [&str; 17] = [
    "kind",
    "direction",
    "currency",
    "accrual_start",
    "accrual_end",
    "payment_date",
    "fixing_date",
    "notional",
    "year_fraction",
    "rate",
    "amount",
    "discount_factor",
    "pv",
    "settlement_currency",
    "fx_fixing_date",
    "leg",
    "index",
];

/// One row's worth of numbers, before they are transposed into columns.
///
/// Crate-visible so a product whose flows are no leg's coupons — a linker's
/// indexed flows — tables them through [`assemble`] into the same columns.
pub(crate) struct Row {
    pub(crate) kind: &'static str,
    pub(crate) direction: &'static str,
    pub(crate) currency: String,
    pub(crate) accrual_start: Option<Date>,
    pub(crate) accrual_end: Option<Date>,
    pub(crate) payment_date: Option<Date>,
    pub(crate) fixing_date: Option<Date>,
    pub(crate) notional: f64,
    pub(crate) year_fraction: f64,
    pub(crate) rate: f64,
    pub(crate) amount: f64,
    pub(crate) discount_factor: f64,
    pub(crate) pv: f64,
    pub(crate) settlement_currency: String,
    pub(crate) fx_fixing_date: Option<Date>,
    /// The row's leg, by position in the instrument's declared order.
    pub(crate) leg: f64,
    /// The index the row resets on, by registry code; empty where none.
    pub(crate) index: String,
}

/// How a non-deliverable leg's rows convert: the currency its payments settle
/// in, and per payment (in [`Leg::payment_dates`] order) its FX fixing date —
/// none for a payment converting at an agreed rate — and what one unit of the
/// leg's currency paid that day is worth today in the settlement currency: the
/// conversion and the discount in one factor, as the valuation reads them. A
/// payment already made carries NaN.
pub(crate) struct Conversion {
    pub(crate) settlement: String,
    pub(crate) payments: Vec<(Option<Date>, f64)>,
}

/// One instrument's cashflows as records: a row per coupon, over `legs` in the
/// order the instrument declares them and coupons in payment order within each.
///
/// `fwd` projects the coupons that have not fixed; `disc` discounts every
/// payment. A rate is read from `fixings` where its reset has passed, exactly
/// as a valuation reads it — so a table and the value it explains cannot
/// disagree about what a coupon pays.
///
/// # Errors
/// Whatever a coupon reports, and **for the whole table**: a missing
/// historical fixing fails here rather than leaving one row's rate projected
/// or zeroed. A partial table with one silently-wrong number in it is worse
/// than no table.
pub fn cashflow_records<R: Scalar>(
    legs: &[&Leg],
    disc: &dyn YieldCurve<R>,
    curves: &dyn CurveByIndex<R>,
    fixings: &FixingsView<'_, R>,
    as_of: Date,
) -> Result<Records, CashflowError> {
    converted_cashflow_records(legs, disc, curves, fixings, as_of, &[])
}

/// [`cashflow_records`], with a [`Conversion`] for each non-deliverable leg
/// (by position; a missing or `None` entry is a deliverable leg). A converted
/// row reports its amount in the leg's own currency, `discount_factor` as the
/// conversion's factor, `pv` in the settlement currency, and the two
/// settlement columns; every other row leaves those columns empty.
#[allow(
    clippy::too_many_lines,
    reason = "one pass builds every column together, the accumulating leg's exchanges included. The table is \
              all-or-nothing by contract, and splitting the pass would put that \
              guarantee in two places"
)]
pub(crate) fn converted_cashflow_records<R: Scalar>(
    legs: &[&Leg],
    disc: &dyn YieldCurve<R>,
    curves: &dyn CurveByIndex<R>,
    fixings: &FixingsView<'_, R>,
    as_of: Date,
    conversions: &[Option<Conversion>],
) -> Result<Records, CashflowError> {
    let mut rows: Vec<Row> = Vec::new();
    for (leg_index, leg) in legs.iter().enumerate() {
        let position = f64::from(u32::try_from(leg_index).unwrap_or(u32::MAX));
        let conversion = conversions.get(leg_index).and_then(Option::as_ref);
        let settlement_currency = conversion.map_or_else(String::new, |c| c.settlement.clone());
        let sign = leg.direction().sign();
        let direction = leg.direction().code();
        match leg.accumulation().pays() {
            // The ordinary leg: each coupon pays on its own date.
            None => {
                for (payment, coupon) in leg.coupons().iter().enumerate() {
                    // A coupon already paid is not owed, exactly as the leg
                    // walk reads it. Reporting it would also discount to a date
                    // behind the curve's own reference, which the curve refuses.
                    if coupon.payment_date() <= as_of {
                        continue;
                    }
                    let rate =
                        coupon.payment_rate(coupon.rate_with::<R, _>(curves, fixings, as_of)?);
                    let flow = coupon.project_with::<R, _>(curves, fixings, as_of)?;
                    let amount = flow.amount.value();
                    let (discount_factor, fx_fixing_date) = match conversion {
                        Some(c) => (c.payments[payment].1, c.payments[payment].0),
                        None => (disc.discount(coupon.payment_date())?.value(), None),
                    };
                    rows.push(Row {
                        kind: coupon.kind(),
                        direction,
                        currency: coupon.currency().to_string(),
                        accrual_start: coupon.accrual_start(),
                        accrual_end: coupon.accrual_end(),
                        payment_date: Some(coupon.payment_date()),
                        fixing_date: coupon.fixing_date(),
                        notional: coupon.notional(),
                        year_fraction: coupon.year_fraction(),
                        // A redemption pays a contractual amount rather than a
                        // rate; reporting the zero its rate query returns would
                        // read as a 0% coupon, so the cell is empty instead.
                        rate: if matches!(coupon, AnyCoupon::Redemption(_)) {
                            f64::NAN
                        } else {
                            rate.value()
                        },
                        amount,
                        discount_factor,
                        pv: amount * discount_factor * sign,
                        settlement_currency: settlement_currency.clone(),
                        fx_fixing_date,
                        leg: position,
                        index: coupon.index().unwrap_or_default().to_owned(),
                    });
                }
            }
            // The accumulating leg: its coupons are resets, and the leg pays
            // once. `amount` is what *that row* pays, so a reset row's money
            // columns are empty and one settlement row carries the whole.
            Some(pays) => {
                // A principal exchange beside the accumulated payment is a
                // payment of its own, numbered as `Leg::payment_dates` numbers
                // it; the accumulated payment takes its first accruing
                // coupon's place.
                let mut slot = 0;
                let mut accumulated_slot = None;
                for coupon in leg.coupons() {
                    if let AnyCoupon::Redemption(r) = coupon {
                        let payment = slot;
                        slot += 1;
                        if r.payment_date <= as_of {
                            continue;
                        }
                        let (discount_factor, fx_fixing_date) = match conversion {
                            Some(c) => (c.payments[payment].1, c.payments[payment].0),
                            None => (disc.discount(r.payment_date)?.value(), None),
                        };
                        rows.push(Row {
                            kind: coupon.kind(),
                            direction,
                            currency: coupon.currency().to_string(),
                            accrual_start: None,
                            accrual_end: None,
                            payment_date: Some(r.payment_date),
                            fixing_date: None,
                            notional: coupon.notional(),
                            year_fraction: coupon.year_fraction(),
                            rate: f64::NAN,
                            amount: r.amount,
                            discount_factor,
                            pv: r.amount * discount_factor * sign,
                            settlement_currency: settlement_currency.clone(),
                            fx_fixing_date,
                            leg: position,
                            index: String::new(),
                        });
                        continue;
                    }
                    if accumulated_slot.is_none() {
                        accumulated_slot = Some(slot);
                        slot += 1;
                    }
                    if pays <= as_of {
                        continue;
                    }
                    let rate =
                        coupon.payment_rate(coupon.rate_with::<R, _>(curves, fixings, as_of)?);
                    rows.push(Row {
                        kind: coupon.kind(),
                        direction,
                        currency: coupon.currency().to_string(),
                        accrual_start: coupon.accrual_start(),
                        accrual_end: coupon.accrual_end(),
                        payment_date: None,
                        fixing_date: coupon.fixing_date(),
                        notional: coupon.notional(),
                        year_fraction: coupon.year_fraction(),
                        rate: if matches!(coupon, AnyCoupon::Redemption(_)) {
                            f64::NAN
                        } else {
                            rate.value()
                        },
                        amount: f64::NAN,
                        discount_factor: f64::NAN,
                        pv: f64::NAN,
                        settlement_currency: settlement_currency.clone(),
                        fx_fixing_date: None,
                        leg: position,
                        index: coupon.index().unwrap_or_default().to_owned(),
                    });
                }
                if pays <= as_of {
                    continue;
                }
                // The one payment, from the leg's own accumulation — never a
                // second expression of it, which would let the table and the
                // valuation describe different trades.
                let amount = leg.accumulated_amount(curves, fixings, as_of)?.value();
                let accumulated_slot = accumulated_slot.unwrap_or(0);
                let (discount_factor, fx_fixing_date) = match conversion {
                    Some(c) => (
                        c.payments[accumulated_slot].1,
                        c.payments[accumulated_slot].0,
                    ),
                    None => (disc.discount(pays)?.value(), None),
                };
                let accruing = || {
                    leg.coupons()
                        .iter()
                        .filter(|c| !matches!(c, AnyCoupon::Redemption(_)))
                };
                let first = accruing().next();
                let last = accruing().next_back();
                rows.push(Row {
                    kind: "Settlement",
                    direction,
                    currency: leg.currency().map_or_else(String::new, |c| c.to_string()),
                    accrual_start: first.and_then(AnyCoupon::accrual_start),
                    accrual_end: last.and_then(AnyCoupon::accrual_end),
                    payment_date: Some(pays),
                    fixing_date: None,
                    notional: first.map_or(0.0, AnyCoupon::notional),
                    // A compounded strip has no single rate, and the strip rows
                    // already carry every rate and year fraction it accrued at.
                    year_fraction: f64::NAN,
                    rate: f64::NAN,
                    amount,
                    discount_factor,
                    pv: amount * discount_factor * sign,
                    settlement_currency,
                    fx_fixing_date,
                    leg: position,
                    index: first
                        .and_then(AnyCoupon::index)
                        .unwrap_or_default()
                        .to_owned(),
                });
            }
        }
    }

    Ok(assemble(&rows))
}

/// One **leg's** cashflows as records: the same table
/// [`cashflow_records`] builds, over a single leg.
///
/// A leg reached on its own — composed by a caller rather than read off an
/// instrument — reports through this. It is one expression rooted at the
/// instrument-level producer rather than a second walk, so the two cannot
/// disagree about a column, its order, or what a cell holds when it is empty.
///
/// # Errors
/// As [`cashflow_records`].
pub fn leg_cashflow_records<R: Scalar>(
    leg: &Leg,
    disc: &dyn YieldCurve<R>,
    curves: &dyn CurveByIndex<R>,
    fixings: &FixingsView<'_, R>,
    as_of: Date,
) -> Result<Records, CashflowError> {
    cashflow_records(&[leg], disc, curves, fixings, as_of)
}

/// Rows transposed into the table's columns, in [`CASHFLOW_COLUMNS`] order —
/// the one place a column's name, order and cell type are decided.
pub(crate) fn assemble(rows: &[Row]) -> Records {
    Records::new(vec![
        (
            CASHFLOW_COLUMNS[0],
            Column::Text(rows.iter().map(|r| r.kind.to_owned()).collect()),
        ),
        (
            CASHFLOW_COLUMNS[1],
            Column::Text(rows.iter().map(|r| r.direction.to_owned()).collect()),
        ),
        (
            CASHFLOW_COLUMNS[2],
            Column::Text(rows.iter().map(|r| r.currency.clone()).collect()),
        ),
        (
            CASHFLOW_COLUMNS[3],
            Column::Date(rows.iter().map(|r| r.accrual_start).collect()),
        ),
        (
            CASHFLOW_COLUMNS[4],
            Column::Date(rows.iter().map(|r| r.accrual_end).collect()),
        ),
        (
            CASHFLOW_COLUMNS[5],
            Column::Date(rows.iter().map(|r| r.payment_date).collect()),
        ),
        (
            CASHFLOW_COLUMNS[6],
            Column::Date(rows.iter().map(|r| r.fixing_date).collect()),
        ),
        (
            CASHFLOW_COLUMNS[7],
            Column::Number(rows.iter().map(|r| r.notional).collect()),
        ),
        (
            CASHFLOW_COLUMNS[8],
            Column::Number(rows.iter().map(|r| r.year_fraction).collect()),
        ),
        (
            CASHFLOW_COLUMNS[9],
            Column::Number(rows.iter().map(|r| r.rate).collect()),
        ),
        (
            CASHFLOW_COLUMNS[10],
            Column::Number(rows.iter().map(|r| r.amount).collect()),
        ),
        (
            CASHFLOW_COLUMNS[11],
            Column::Number(rows.iter().map(|r| r.discount_factor).collect()),
        ),
        (
            CASHFLOW_COLUMNS[12],
            Column::Number(rows.iter().map(|r| r.pv).collect()),
        ),
        (
            CASHFLOW_COLUMNS[13],
            Column::Text(rows.iter().map(|r| r.settlement_currency.clone()).collect()),
        ),
        (
            CASHFLOW_COLUMNS[14],
            Column::Date(rows.iter().map(|r| r.fx_fixing_date).collect()),
        ),
        (
            CASHFLOW_COLUMNS[15],
            Column::Number(rows.iter().map(|r| r.leg).collect()),
        ),
        (
            CASHFLOW_COLUMNS[16],
            Column::Text(rows.iter().map(|r| r.index.clone()).collect()),
        ),
    ])
}
