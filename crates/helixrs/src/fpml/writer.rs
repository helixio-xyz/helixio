//! The cashflow writer: a read document's stated cashflows completed with
//! what helixio prices them at, spliced into the document's own text.
//!
//! The output is the input with elements inserted and nothing else touched:
//! each new element goes right after the last existing sibling that precedes
//! it in the FpML 5.14 content model, preceded by a copy of the whitespace
//! before that sibling and carrying its parent's namespace prefix. Rows pair
//! with the leg's coupons by position, so a row whose stated dates are a known erratum still carries
//! the value of the coupon helixio generates for it.

use jiff::civil::Date;

use super::document::{self, El, FpmlError};
use crate::cashflows::coupons::AnyCoupon;
use crate::cashflows::legs::Leg;
use crate::market::context::{PricingError, PricingView};
use crate::market::frame::Records;
use crate::market::store::MarketContext;

/// `PaymentCalculationPeriod`'s child order in the 5.14 confirmation schema.
const PAYMENT: &[&str] = &[
    "unadjustedPaymentDate",
    "adjustedPaymentDate",
    "calculationPeriod",
    "fixedPaymentAmount",
    "discountFactor",
    "forecastPaymentAmount",
    "presentValueAmount",
];
/// `CalculationPeriod`'s child order.
const CALCULATION: &[&str] = &[
    "unadjustedStartDate",
    "unadjustedEndDate",
    "adjustedStartDate",
    "adjustedEndDate",
    "calculationPeriodNumberOfDays",
    "notionalAmount",
    "fxLinkedNotionalAmount",
    "floatingRateDefinition",
    "fixedRate",
    "dayCountYearFraction",
    "forecastAmount",
    "forecastRate",
];
/// `RateObservation`'s child order.
const OBSERVATION: &[&str] = &[
    "resetDate",
    "adjustedFixingDate",
    "observedRate",
    "treatedRate",
    "observationWeight",
    "rateReference",
    "forecastRate",
    "treatedForecastRate",
    "fallback",
];
/// `PrincipalExchange`'s child order.
const EXCHANGE: &[&str] = &[
    "unadjustedPrincipalExchangeDate",
    "adjustedPrincipalExchangeDate",
    "principalExchangeAmount",
    "discountFactor",
    "presentValuePrincipalExchangeAmount",
];
/// Every element the writer inserts, by the parent it inserts it under.
const WRITTEN: &[(&str, &[&str])] = &[
    (
        "paymentCalculationPeriod",
        &[
            "discountFactor",
            "forecastPaymentAmount",
            "presentValueAmount",
        ],
    ),
    (
        "calculationPeriod",
        &[
            "calculationPeriodNumberOfDays",
            "dayCountYearFraction",
            "forecastAmount",
            "forecastRate",
        ],
    ),
    ("rateObservation", &["observedRate", "forecastRate"]),
    (
        "principalExchange",
        &["discountFactor", "presentValuePrincipalExchangeAmount"],
    ),
];

/// One calculation period of a priced coupon.
struct Period {
    days: i64,
    year_fraction: f64,
    /// The index rate before gearing and spread, and whether it is a print
    /// rather than a projection; `None` on a fixed coupon.
    index_rate: Option<(f64, bool)>,
}

/// What a coupon still owed is worth.
struct Value {
    currency: String,
    amount: f64,
    discount_factor: f64,
    rate: f64,
    periods: Vec<Period>,
}

/// Completes the stated cashflows of the first trade in `text` with its
/// values on `market`, and returns the document's text with them inserted.
///
/// Only a stream that already states a `cashflows` block is completed; a
/// document whose streams state none comes back unchanged. A row or
/// principal exchange paid by the market's date is left as stated.
///
/// # Errors
/// What [`read`](super::read) refuses; [`FpmlError::Build`] where a stream
/// states more or fewer rows or exchanges than helixio generates from it;
/// [`FpmlError::Unsupported`] naming an element the writer would insert that
/// the document already carries; [`FpmlError::Pricing`] where the market
/// cannot price the trade.
#[allow(clippy::too_many_lines)]
pub fn complete(text: &str, market: &MarketContext) -> Result<String, FpmlError> {
    let trade = super::read(text)?;
    let doc = document::parse(text)?;
    let swap = doc
        .root_element()
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "trade")
        .map(El)
        .and_then(|t| {
            t.child("swap")
                .or_else(|| t.child("swaption")?.child("swap"))
        })
        .ok_or_else(|| FpmlError::Build("the trade read but its swap is not found".to_string()))?;
    let streams: Vec<El<'_, '_>> = swap.children("swapStream").collect();
    let legs = trade
        .stream_instrument()
        .legs()
        .ok_or_else(|| FpmlError::Build("the instrument read has no legs".to_string()))?;

    // Pair and check every stated block before pricing anything.
    let mut blocks = Vec::new();
    for (i, stream) in streams.iter().enumerate() {
        let n = i + 1;
        let Some(block) = stream.child("cashflows") else {
            continue;
        };
        refuse_written(block, n)?;
        let leg_index = trade.leg_of_stream[i];
        let leg = legs[leg_index];
        let coupons = rate_bearing(leg);
        if let Some(c) = coupons.iter().find(|c| {
            !matches!(
                c,
                AnyCoupon::Fixed(_) | AnyCoupon::Ibor(_) | AnyCoupon::MultiReset(_)
            )
        }) {
            return Err(FpmlError::Unsupported {
                element: format!("a {} coupon in a cashflows block", c.kind()),
                stream: Some(n),
            });
        }
        let rows: Vec<El<'_, '_>> = block.children("paymentCalculationPeriod").collect();
        if rows.len() != coupons.len() {
            return Err(FpmlError::Build(format!(
                "swap stream {n}: {} stated rows against {} generated coupons",
                rows.len(),
                coupons.len()
            )));
        }
        let exchanges: Vec<El<'_, '_>> = block.children("principalExchange").collect();
        let generated = leg.exchanges();
        // A block stating no exchange claims none; one that states some must state them all.
        if !exchanges.is_empty() && exchanges.len() != generated.len() {
            return Err(FpmlError::Build(format!(
                "swap stream {n}: {} stated principal exchanges against {} generated",
                exchanges.len(),
                generated.len()
            )));
        }
        blocks.push((n, leg_index, rows, exchanges));
    }
    if blocks.is_empty() {
        return Ok(text.to_string());
    }

    let priced = trade
        .stream_instrument()
        .priced(market, |product, view| {
            let records = crate::market::records::instrument_cashflow_records(product, view)?;
            let mut coupons = Vec::new();
            let mut exchanges = Vec::new();
            for (_, leg_index, _, _) in &blocks {
                let leg = legs[*leg_index];
                coupons.push(
                    rate_bearing(leg)
                        .into_iter()
                        .map(|c| value(c, *leg_index, &records, view))
                        .collect::<Result<Vec<_>, _>>()?,
                );
                exchanges.push(
                    leg.exchanges()
                        .into_iter()
                        .map(|(date, _)| exchange_row(&records, *leg_index, date))
                        .collect::<Vec<_>>(),
                );
            }
            Ok((coupons, exchanges))
        })
        .map_err(|e| FpmlError::Pricing(e.to_string()))?;

    let mut edits: Vec<(usize, String)> = Vec::new();
    for ((n, _, rows, stated), (values, exchanges)) in
        blocks.iter().zip(priced.0.iter().zip(priced.1.iter()))
    {
        for (row, value) in rows.iter().zip(values) {
            if let Some(value) = value {
                complete_row(text, *row, value, *n, &mut edits)?;
            }
        }
        for (x, found) in stated.iter().zip(exchanges) {
            if let Some((currency, discount_factor)) = found {
                let amount = x.req("principalExchangeAmount")?.decimal()?;
                let edit = Edit::new(text, *x, EXCHANGE);
                edit.push(&mut edits, "discountFactor", &number(*discount_factor)?)?;
                edit.push_money(
                    &mut edits,
                    "presentValuePrincipalExchangeAmount",
                    currency,
                    amount * discount_factor,
                )?;
            }
        }
    }
    // A stable sort keeps the elements inserted at one offset in schema order.
    edits.sort_by_key(|(at, _)| *at);
    let mut out =
        String::with_capacity(text.len() + edits.iter().map(|(_, s)| s.len()).sum::<usize>());
    let mut from = 0;
    for (at, insert) in &edits {
        out.push_str(&text[from..*at]);
        out.push_str(insert);
        from = *at;
    }
    out.push_str(&text[from..]);
    Ok(out)
}

/// A leg's coupons a stated row pairs with: all but its principal exchanges.
fn rate_bearing(leg: &Leg) -> Vec<&AnyCoupon> {
    leg.coupons()
        .iter()
        .filter(|c| !matches!(c, AnyCoupon::Redemption(_)))
        .collect()
}

/// Refuses a block whose rows already carry an element the writer inserts.
fn refuse_written(block: El<'_, '_>, n: usize) -> Result<(), FpmlError> {
    for node in block.0.descendants().filter(roxmltree::Node::is_element) {
        let el = El(node);
        let Some((_, written)) = WRITTEN.iter().find(|(parent, _)| *parent == el.name()) else {
            continue;
        };
        if let Some(child) = el.elements().find(|c| written.contains(&c.name())) {
            return Err(FpmlError::Unsupported {
                element: format!("{}/{} already stated", el.name(), child.name()),
                stream: Some(n),
            });
        }
    }
    Ok(())
}

/// The records row of `coupon` on leg `leg`, priced, or `None` where it is
/// paid and the table omits it.
fn value(
    coupon: &AnyCoupon,
    leg: usize,
    records: &Records,
    view: &PricingView<'_, f64>,
) -> Result<Option<Value>, PricingError> {
    let Some(row) = find_row(
        records,
        leg,
        coupon.kind(),
        coupon.accrual_start(),
        coupon.payment_date(),
    ) else {
        return Ok(None);
    };
    let num = |name: &str| {
        records
            .column(name)
            .and_then(|c| c.numbers())
            .map_or(f64::NAN, |v| v[row])
    };
    let (amount, rate, year_fraction) = (num("amount"), num("rate"), num("year_fraction"));
    let days = |start: Date, end: Date| i64::from((end - start).get_days());
    let observed = |index: &str, date: Option<Date>| -> Result<bool, PricingError> {
        Ok(match date {
            Some(date) => view.fixings.observe(index, date, view.as_of)?.is_some(),
            None => false,
        })
    };
    let periods = match coupon {
        AnyCoupon::Fixed(c) => vec![Period {
            days: days(c.accrual_start, c.accrual_end),
            year_fraction,
            index_rate: None,
        }],
        AnyCoupon::Ibor(c) => vec![Period {
            days: days(c.accrual_start, c.accrual_end),
            year_fraction,
            // The reader builds no payoff on a rate, so the rate is g·F + s.
            index_rate: Some((
                (rate - c.spread) / c.gearing,
                observed(&c.index, c.fixing_date)?,
            )),
        }],
        AnyCoupon::MultiReset(c) => {
            let rates = c.reset_rates_with(view, &view.fixings, view.as_of)?;
            c.resets
                .iter()
                .zip(rates)
                .map(|(r, rate)| {
                    Ok(Period {
                        days: days(r.accrual_start, r.accrual_end),
                        year_fraction: r.tau,
                        index_rate: Some((rate, observed(&c.index, Some(r.fixing_date))?)),
                    })
                })
                .collect::<Result<_, PricingError>>()?
        }
        // Refused before pricing: no other coupon kind reaches here.
        _ => return Ok(None),
    };
    let currency = records
        .column("currency")
        .and_then(|c| c.text())
        .map_or_else(String::new, |v| v[row].clone());
    Ok(Some(Value {
        currency,
        amount,
        discount_factor: num("discount_factor"),
        rate,
        periods,
    }))
}

/// The row of leg `leg` of `kind` accruing from `start` and paying on `pay`.
fn find_row(
    records: &Records,
    leg: usize,
    kind: &str,
    start: Option<Date>,
    pay: Date,
) -> Option<usize> {
    let legs = records.column("leg")?.numbers()?;
    let kinds = records.column("kind")?.text()?;
    let starts = records.column("accrual_start")?.dates()?;
    let pays = records.column("payment_date")?.dates()?;
    #[allow(clippy::cast_precision_loss)]
    let leg = leg as f64;
    (0..legs.len()).find(|&i| {
        legs[i] == leg
            && kinds[i] == kind
            && pays[i] == Some(pay)
            && (start.is_none() || starts[i] == start)
    })
}

/// The currency and discount factor of leg `leg`'s exchange on `date`, or
/// `None` where it is paid.
fn exchange_row(records: &Records, leg: usize, date: Date) -> Option<(String, f64)> {
    let row = find_row(records, leg, "Redemption", None, date)?;
    let currency = records.column("currency")?.text()?[row].clone();
    Some((currency, records.column("discount_factor")?.numbers()?[row]))
}

/// Writes a priced coupon's values into its stated row.
fn complete_row(
    text: &str,
    row: El<'_, '_>,
    value: &Value,
    n: usize,
    edits: &mut Vec<(usize, String)>,
) -> Result<(), FpmlError> {
    let periods: Vec<El<'_, '_>> = row.children("calculationPeriod").collect();
    if periods.len() != value.periods.len() {
        return Err(FpmlError::Build(format!(
            "swap stream {n}: a row states {} calculation periods against {} generated",
            periods.len(),
            value.periods.len()
        )));
    }
    let single = periods.len() == 1;
    for (period, priced) in periods.iter().zip(&value.periods) {
        let edit = Edit::new(text, *period, CALCULATION);
        edit.push(
            edits,
            "calculationPeriodNumberOfDays",
            &priced.days.to_string(),
        )?;
        edit.push(
            edits,
            "dayCountYearFraction",
            &number(priced.year_fraction)?,
        )?;
        if single {
            edit.push_money(edits, "forecastAmount", &value.currency, value.amount)?;
            edit.push(edits, "forecastRate", &number(value.rate)?)?;
        }
        if let Some((rate, observed)) = priced.index_rate {
            let observations = period
                .child("floatingRateDefinition")
                .into_iter()
                .flat_map(|d| d.children("rateObservation"));
            for observation in observations {
                let name = if observed {
                    "observedRate"
                } else {
                    "forecastRate"
                };
                Edit::new(text, observation, OBSERVATION).push(edits, name, &number(rate)?)?;
            }
        }
    }
    let edit = Edit::new(text, row, PAYMENT);
    edit.push(edits, "discountFactor", &number(value.discount_factor)?)?;
    edit.push_money(
        edits,
        "forecastPaymentAmount",
        &value.currency,
        value.amount,
    )?;
    edit.push_money(
        edits,
        "presentValueAmount",
        &value.currency,
        value.amount * value.discount_factor,
    )
}

/// A decimal as `xsd:decimal` spells it: Rust's `f64` display never uses an
/// exponent, and is the shortest text that reads back to the same value.
fn number(value: f64) -> Result<String, FpmlError> {
    if value.is_finite() {
        Ok(format!("{value}"))
    } else {
        Err(FpmlError::Build(format!(
            "a value to write is not a number: {value}"
        )))
    }
}

/// Insertions under one parent element.
struct Edit<'t, 'a, 'd> {
    text: &'t str,
    parent: El<'a, 'd>,
    order: &'static [&'static str],
    prefix: String,
}

impl<'t, 'a, 'd> Edit<'t, 'a, 'd> {
    fn new(text: &'t str, parent: El<'a, 'd>, order: &'static [&'static str]) -> Self {
        // The parent's prefix as the source spells its start tag.
        let tag = &text[parent.0.range().start + 1..];
        let qualified = tag
            .split(|c: char| c.is_whitespace() || c == '>' || c == '/')
            .next()
            .unwrap_or("");
        let prefix = qualified
            .split_once(':')
            .map_or_else(String::new, |(p, _)| format!("{p}:"));
        Self {
            text,
            parent,
            order,
            prefix,
        }
    }

    /// Inserts `<name>value</name>` after the last child preceding `name`.
    fn push(
        &self,
        edits: &mut Vec<(usize, String)>,
        name: &str,
        value: &str,
    ) -> Result<(), FpmlError> {
        let p = &self.prefix;
        self.insert(edits, name, format!("<{p}{name}>{value}</{p}{name}>"))
    }

    /// Inserts a `Money` element: its currency, then its amount.
    fn push_money(
        &self,
        edits: &mut Vec<(usize, String)>,
        name: &str,
        currency: &str,
        amount: f64,
    ) -> Result<(), FpmlError> {
        let p = &self.prefix;
        let amount = number(amount)?;
        self.insert(
            edits,
            name,
            format!("<{p}{name}><{p}currency>{currency}</{p}currency><{p}amount>{amount}</{p}amount></{p}{name}>"),
        )
    }

    #[allow(clippy::needless_pass_by_value)]
    fn insert(
        &self,
        edits: &mut Vec<(usize, String)>,
        name: &str,
        element: String,
    ) -> Result<(), FpmlError> {
        let rank = |n: &str| self.order.iter().position(|o| *o == n);
        let target = rank(name).ok_or_else(|| {
            FpmlError::Build(format!("<{name}> has no place in the content model"))
        })?;
        // Limitation: a parent with no child before `name` is refused; every
        // FpML 5.14 fixture states the dates and rates that anchor each insert.
        let anchor = self
            .parent
            .elements()
            .filter(|c| rank(c.name()).is_some_and(|r| r < target))
            .last()
            .ok_or_else(|| {
                FpmlError::Build(format!(
                    "no element before <{name}> under <{}>",
                    self.parent.name()
                ))
            })?;
        let indent = anchor
            .0
            .prev_sibling()
            .filter(roxmltree::Node::is_text)
            .map(|s| &self.text[s.range()])
            .filter(|s| s.trim().is_empty())
            .unwrap_or("");
        edits.push((anchor.0.range().end, format!("{indent}{element}")));
        Ok(())
    }
}
