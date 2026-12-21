//! Swap drafts and their Python representation.

use super::{PyTermination, wrap};
use crate::vocab::Named;
use crate::{PyInstrument, PyMarket, err, value_err};
use pyo3::prelude::*;

/// A swap draft: a template's swap with every term defaulted — effective at
/// the template's spot from the trade date, ten years long, 10,000,000,
/// receiving fixed — and no fixed rate until one is stated or struck at par.
///
/// Frozen: every `with_*` returns a new draft. Not an instrument: a draft has
/// no rate, and `build` says so rather than pricing a swap at 0%.
#[pyclass(
    name = "ProductBuilder",
    frozen,
    module = "helixio.products",
    from_py_object
)]
#[derive(Clone)]
pub struct PyProductBuilder {
    pub(super) inner: helixrs::ProductBuilder,
    pub(super) code: String,
}

impl PyProductBuilder {
    fn refined(&self, inner: helixrs::ProductBuilder) -> Self {
        Self {
            inner,
            code: self.code.clone(),
        }
    }

    fn end_of(end: PyTermination) -> PyResult<helixrs::Termination> {
        Ok(match end {
            PyTermination::Date(date) => helixrs::Termination::Date(date),
            PyTermination::Tenor(spelling) => helixrs::Termination::Tenor(
                spelling
                    .parse::<helixrs::ForwardTenor>()
                    .map_err(value_err)?,
            ),
        })
    }
}

#[pymethods]
impl PyProductBuilder {
    /// Set the annual decimal spread on an overnight leg.
    fn with_spread(&self, spread: f64) -> PyResult<Self> {
        Ok(self.refined(self.inner.clone().with_spread(spread).map_err(value_err)?))
    }

    /// Choose simple or daily spread compounding on an OIS.
    fn with_spread_compounding(
        &self,
        spread_compounding: Named<helixrs::OvernightSpreadCompounding>,
    ) -> PyResult<Self> {
        Ok(self.refined(
            self.inner
                .clone()
                .with_spread_compounding(spread_compounding.value())
                .map_err(value_err)?,
        ))
    }

    /// Round the final decimal overnight rate to 0 through 16 places. None clears rounding.
    fn with_rounding_precision(&self, rounding_precision: Option<i32>) -> PyResult<Self> {
        Ok(self.refined(
            self.inner
                .clone()
                .with_rounding_precision(crate::legs::precision(rounding_precision)?)
                .map_err(value_err)?,
        ))
    }

    /// This draft on `notional`.
    fn with_notional(&self, notional: f64) -> Self {
        self.refined(self.inner.clone().with_notional(notional))
    }

    /// This draft at `fixed_rate`.
    fn with_fixed_rate(&self, fixed_rate: f64) -> Self {
        self.refined(self.inner.clone().with_fixed_rate(fixed_rate))
    }

    /// This draft on `side`: `"payer"` pays fixed, `"receiver"` receives it.
    fn with_side(&self, side: Named<helixrs::Side>) -> Self {
        self.refined(self.inner.clone().with_side(side.value()))
    }

    /// This draft discounting on the raw key `key` — `"USD-CSA-EUR"`, or a
    /// named curve such as `"CSA-ACME-2026"` — overriding the family's
    /// default. The escape hatch: `with_csa` states a CSA, this a key. The
    /// last stated wins between this, `with_csa` and `with_counterparty`.
    fn with_discount_key(&self, key: &str) -> Self {
        // A discount key parses totally: a currency, else a named key.
        let spec: helixrs::CollateralSpec = key.parse().expect("total");
        self.refined(self.inner.clone().with_discount_key(spec))
    }

    /// This draft under the CSA `csa`: a collateral currency (`"EUR"`) or the
    /// CSA's overnight index (`"EUR-ESTR"`), which names its currency.
    /// `with_csa("EUR")` on a USD draft discounts on `USD-CSA-EUR`,
    /// `with_csa("USD")` on the USD curve. The last stated wins.
    fn with_csa(&self, csa: &str) -> PyResult<Self> {
        let currency = helixrs::statics::templates::xccy::CsaSpec::currency_of(csa)
            .map_err(crate::value_err)?;
        Ok(self.refined(self.inner.clone().with_csa(currency)))
    }

    /// This draft facing `counterparty`: collateralised under its CSA, so a
    /// USD draft facing a EUR-CSA counterparty discounts on `USD-CSA-EUR`.
    /// The collateral is the last stated between this and `with_csa`.
    fn with_counterparty(&self, counterparty: &crate::PyCounterparty) -> Self {
        self.refined(self.inner.clone().with_counterparty(counterparty.core()))
    }

    /// This draft ending at `termination`: a date, or a forward tenor such as `"5Y"`
    /// or `"2Y2Y"` read from the trade date and the template's spot, as
    /// `vanilla_swap` reads one. `with_maturity` is the same verb.
    fn with_termination(&self, termination: PyTermination) -> PyResult<Self> {
        let inner = self
            .inner
            .clone()
            .with_termination(Self::end_of(termination)?)
            .map_err(err)?;
        Ok(self.refined(inner))
    }

    /// `with_termination` under the desk's word: one verb, two spellings.
    fn with_maturity(&self, termination: PyTermination) -> PyResult<Self> {
        self.with_termination(termination)
    }

    /// The instrument, at the rate stated. A draft with no rate raises
    /// `ValueError` naming `with_fixed_rate` and `at_par`.
    fn build(&self) -> PyResult<PyInstrument> {
        self.inner.build().map(wrap).map_err(err)
    }

    /// The instrument struck at the par rate `market` implies on the draft's
    /// own dates: worth zero on `market` to the par solve's precision, and
    /// carrying that rate as a number like any confirmed trade.
    fn at_par(&self, py: Python<'_>, market: &PyMarket) -> PyResult<PyInstrument> {
        let (draft, core) = (&self.inner, &market.inner);
        py.detach(|| draft.at_par(core)).map(wrap).map_err(err)
    }

    fn __repr__(&self) -> String {
        let draft = &self.inner;
        let (effective, termination) = draft.dates();
        let rate = draft
            .fixed_rate()
            .map_or_else(|| "unset".to_owned(), |r| r.to_string());
        let collateral = draft.collateral();
        let under = if collateral == helixrs::CollateralSpec::Currency(draft.currency()) {
            String::new()
        } else {
            format!(", under {collateral}")
        };
        format!(
            "ProductBuilder({}, {effective} → {termination}, {}, {}, rate {rate}{under})",
            self.code,
            format_notional(draft.notional()),
            draft.side(),
        )
    }
}

/// `10,000,000` for a round notional; the plain number otherwise. The digits
/// are read off the number's own `{:.0}` rendering, so no cast is involved.
fn format_notional(notional: f64) -> String {
    if notional.fract() != 0.0 || notional.abs() >= 1e15 {
        return notional.to_string();
    }
    let digits = format!("{:.0}", notional.abs());
    let mut out = String::new();
    for (i, ch) in digits.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    let grouped: String = out.chars().rev().collect();
    if notional < 0.0 {
        format!("-{grouped}")
    } else {
        grouped
    }
}
