//! The FpML reader: a confirmation-view trade document into an instrument,
//! with the cashflows the document itself states kept beside it.

use jiff::civil::Date;
use pyo3::prelude::*;

use crate::PyInstrument;

/// One `paymentCalculationPeriod` a stream's `cashflows` block states.
#[pyclass(
    name = "StatedCashflow",
    frozen,
    module = "helixio.fpml",
    from_py_object
)]
#[derive(Clone)]
pub(crate) struct PyStatedCashflow {
    inner: helixrs::fpml::StatedCashflow,
}

#[pymethods]
impl PyStatedCashflow {
    /// The one-based swap stream the row belongs to, in document order.
    #[getter]
    fn stream(&self) -> usize {
        self.inner.stream
    }
    /// The adjusted payment date.
    #[getter]
    fn payment_date(&self) -> Date {
        self.inner.payment_date
    }
    /// The adjusted start of the first calculation period.
    #[getter]
    fn accrual_start(&self) -> Date {
        self.inner.accrual_start
    }
    /// The adjusted end of the last calculation period.
    #[getter]
    fn accrual_end(&self) -> Date {
        self.inner.accrual_end
    }
    /// The notional, where the document states one.
    #[getter]
    fn notional(&self) -> Option<f64> {
        self.inner.notional
    }
    /// The adjusted fixing dates, one per rate observation, in document order.
    #[getter]
    fn fixing_dates(&self) -> Vec<Date> {
        self.inner.fixing_dates.clone()
    }
    fn __repr__(&self) -> String {
        format!(
            "StatedCashflow(stream={}, payment_date={}, accrual_start={}, accrual_end={}, notional={:?}, fixing_dates={:?})",
            self.inner.stream,
            self.inner.payment_date,
            self.inner.accrual_start,
            self.inner.accrual_end,
            self.inner.notional,
            self.inner.fixing_dates
        )
    }
}

/// What `Book.from_fpml` read: the book, and what was not booked.
#[pyclass(name = "FpmlBook", frozen, module = "helixio.fpml")]
pub(crate) struct PyFpmlBook {
    pub(crate) book: Py<crate::book::PyBook>,
    pub(crate) refusals: crate::records::PyRecords,
}

#[pymethods]
impl PyFpmlBook {
    /// The trades that read, as one book: the same book on every reading.
    #[getter]
    fn book(&self, py: Python<'_>) -> Py<crate::book::PyBook> {
        self.book.clone_ref(py)
    }

    /// The trades and documents that did not read, in reading order:
    /// `source, position, trade, element, reason`.
    #[getter]
    fn refusals(&self) -> crate::records::PyRecords {
        self.refusals.clone()
    }

    fn __repr__(&self, py: Python<'_>) -> String {
        format!(
            "FpmlBook(book of {} trades, {} refusals)",
            self.book.borrow(py).inner.trades().len(),
            self.refusals.len()
        )
    }
}

/// A trade read from an FpML 5 confirmation document.
#[pyclass(name = "FpmlTrade", frozen, module = "helixio.fpml", from_py_object)]
#[derive(Clone)]
pub(crate) struct PyFpmlTrade {
    inner: helixrs::fpml::FpmlTrade,
}

#[pymethods]
impl PyFpmlTrade {
    /// The instrument the product was read into.
    fn instrument(&self) -> PyInstrument {
        crate::products::wrap(self.inner.instrument.clone())
    }
    /// The trade date from the trade header.
    fn trade_date(&self) -> Date {
        self.inner.trade_date
    }
    /// The zero-based index into the stream instrument's legs each one-based
    /// stream was read into: a swap orders its legs by role, not as the
    /// document orders its streams.
    fn leg_of_stream(&self) -> Vec<usize> {
        self.inner.leg_of_stream.clone()
    }
    /// Every stream's stated cashflow rows, in document order; empty where no
    /// stream carries a `cashflows` block.
    fn stated_cashflows(&self) -> Vec<PyStatedCashflow> {
        self.inner
            .stated_cashflows
            .iter()
            .cloned()
            .map(|inner| PyStatedCashflow { inner })
            .collect()
    }
    /// Whether the document claims its stated cashflows match its parameters,
    /// or `None` where no stream states the flag.
    fn cashflows_match_parameters(&self) -> Option<bool> {
        self.inner.cashflows_match_parameters
    }
    /// The reporting party's trade identifier, or the first the header
    /// states, or `None`.
    fn id(&self) -> Option<String> {
        self.inner.id.clone()
    }
    /// The reporting party's `id` attribute.
    fn reporting_party(&self) -> String {
        self.inner.reporting_party.id.clone()
    }
    /// The counterparty's `id` attribute, or `None` where the product names
    /// no other party.
    fn counterparty(&self) -> Option<String> {
        self.inner.counterparty.as_ref().map(|p| p.id.clone())
    }
    /// Every component the trade books as `(suffix, instrument, quantity)`,
    /// the product first: its suffix empty, then `/fee/1`, `/premium/1`, ...
    fn components(&self) -> Vec<(String, PyInstrument, f64)> {
        self.inner
            .components
            .iter()
            .map(|c| {
                (
                    c.suffix.clone(),
                    crate::products::wrap(c.instrument.clone()),
                    c.quantity,
                )
            })
            .collect()
    }
    /// The swap a swaption or a cancelable swap is written on, or `None`.
    fn underlying(&self) -> Option<PyInstrument> {
        self.inner.underlying.clone().map(crate::products::wrap)
    }
    /// The instrument whose legs the swap streams were read into: the
    /// underlying of a wrapper, the product otherwise. ``leg_of_stream``
    /// indexes its legs.
    fn stream_instrument(&self) -> PyInstrument {
        crate::products::wrap(self.inner.stream_instrument().clone())
    }
    fn __repr__(&self) -> String {
        format!(
            "FpmlTrade({}, trade_date={}, stated_cashflows={})",
            self.inner.instrument.product_name(),
            self.inner.trade_date,
            self.inner.stated_cashflows.len()
        )
    }
}

/// Reads the first trade of an FpML 5 confirmation document from its text.
///
/// The first party in the document is the reporting party: a stream it pays
/// is a paid leg. A swaption or a cancelable swap is read as the option or
/// callable swap it is, its swap kept as `underlying()`. Anything the reader
/// does not understand — another namespace, a missing element, an element
/// that changes the economics, an index the registry does not carry — raises
/// ``ValueError`` naming it.
#[pyfunction]
#[pyo3(name = "read")]
pub(crate) fn fpml_read(py: Python<'_>, text: &str) -> PyResult<PyFpmlTrade> {
    // The parse touches no Python object, so other threads run during it.
    py.detach(|| helixrs::fpml::read(text))
        .map(|inner| PyFpmlTrade { inner })
        .map_err(crate::value_err)
}

/// Completes the first trade's stated cashflows in an FpML 5 confirmation
/// document with their values on `market`, and returns the document's text.
///
/// Every stated row still owed gains its days, year fraction, rates,
/// forecast amount, discount factor and present value, and every stated
/// principal exchange its discount factor and present value. Nothing else in
/// the text changes. A stream without a ``cashflows`` block is left alone. A
/// document the reader refuses, a stream whose stated rows do not pair with
/// the coupons helixio generates, a document already carrying such values,
/// and a market that cannot price the trade raise ``ValueError`` naming why.
#[pyfunction]
#[pyo3(name = "complete")]
pub(crate) fn fpml_complete(
    py: Python<'_>,
    text: &str,
    market: &crate::PyMarket,
) -> PyResult<String> {
    let core = &market.inner;
    py.detach(|| helixrs::fpml::complete(text, core))
        .map_err(crate::value_err)
}

/// The options a read takes, from Python's keyword arguments: the master and
/// map are built here and borrowed by the options.
pub(crate) struct Options {
    party: helixrs::fpml::PartySelector,
    counterparties: Option<helixrs::Counterparties>,
    credit: Option<helixrs::fpml::CreditReferences>,
    securities: Option<helixrs::statics::security_master::Securities>,
}

/// The static a bond reference resolves to, from the bond a Python caller
/// built: its exact schedule is the static's override, so `from_static`
/// gives the schedule back.
/// Limitation: an amortising or irregular-period bond comes back as a bullet on
/// its dates, the static having no notional profile; upgrade when the master
/// holds instruments.
fn bond_static(
    id: &str,
    bond: &helixrs::FixedRateBond,
) -> helixrs::statics::securities::BondStatic {
    let mut stat = helixrs::statics::securities::BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: id.into(),
        currency: bond.currency,
        coupon_rate: bond.coupon,
        coupon_type: helixrs::statics::securities::CouponType::Fixed,
        day_count: bond.day_count,
        payment_frequency: bond.frequency,
        face_amount: bond.face,
        issue: bond.schedule[0],
        maturity: bond.schedule[bond.schedule.len() - 1],
    })
    .with_schedule(bond.schedule.clone())
    .with_end_of_month(bond.end_of_month);
    stat.ex_div = bond.ex_div;
    stat
}

impl Options {
    pub(crate) fn new(
        party: Option<String>,
        counterparties: Option<Vec<PyRef<'_, crate::PyCounterparty>>>,
        credit: Option<std::collections::HashMap<String, String>>,
        securities: Option<
            std::collections::HashMap<String, PyRef<'_, crate::stores::PyFixedRateBond>>,
        >,
    ) -> PyResult<Self> {
        let credit = credit
            .map(|map| {
                map.into_iter().try_fold(
                    helixrs::fpml::CreditReferences::new(),
                    |refs, (key, spelling)| {
                        let id: helixrs::statics::credit_identity::CreditCurveId =
                            spelling.parse().map_err(|e| {
                                pyo3::exceptions::PyValueError::new_err(format!("{key}: {e}"))
                            })?;
                        Ok::<_, PyErr>(refs.with(key, id))
                    },
                )
            })
            .transpose()?;
        Ok(Self {
            party: party.map_or(
                helixrs::fpml::PartySelector::First,
                helixrs::fpml::PartySelector::Id,
            ),
            counterparties: counterparties.map(|cs| {
                cs.iter().fold(helixrs::Counterparties::new(), |m, c| {
                    m.with(c.inner.clone())
                })
            }),
            credit,
            securities: securities.map(|bonds| {
                let mut master = helixrs::statics::security_master::Securities::default();
                for (id, bond) in &bonds {
                    master.insert(id.clone(), bond_static(id, &bond.inner));
                }
                master
            }),
        })
    }

    pub(crate) fn read(&self) -> helixrs::fpml::ReadOptions<'_> {
        helixrs::fpml::ReadOptions {
            party: self.party.clone(),
            counterparties: self.counterparties.as_ref(),
            credit: self.credit.as_ref(),
            securities: self.securities.as_ref(),
        }
    }
}

/// Reads every trade of an FpML 5 confirmation document, in document order,
/// as `party` (a party's `id` attribute or any of its `partyId` values; the
/// first party where omitted). `counterparties` is the master each trade's
/// CSA is resolved from; `credit` maps a reference entity's identifier or
/// name to its identity spelled `ENTITY/SENIORITY/DOCCLAUSE/CCY`;
/// `securities` maps a security identifier, as the document states it, to
/// the bullet ``FixedRateBond`` a bond option or repo references.
///
/// Returns one entry per trade: the read ``FpmlTrade``, or the
/// ``ValueError`` its refusal raises, not raised. A document that cannot be
/// read at all, or a `party` matching no party or several, raises
/// ``ValueError``.
#[pyfunction]
#[pyo3(name = "read_all")]
#[pyo3(signature = (text, *, party = None, counterparties = None, credit = None, securities = None))]
pub(crate) fn fpml_read_all(
    py: Python<'_>,
    text: &str,
    party: Option<String>,
    counterparties: Option<Vec<PyRef<'_, crate::PyCounterparty>>>,
    credit: Option<std::collections::HashMap<String, String>>,
    securities: Option<
        std::collections::HashMap<String, PyRef<'_, crate::stores::PyFixedRateBond>>,
    >,
) -> PyResult<Vec<Py<PyAny>>> {
    let options = Options::new(party, counterparties, credit, securities)?;
    let read = py
        .detach(|| helixrs::fpml::read_all(text, &options.read()))
        .map_err(crate::value_err)?;
    read.into_iter()
        .map(|r| match r {
            Ok(inner) => Ok(Py::new(py, PyFpmlTrade { inner })?.into_any()),
            Err(e) => Ok(crate::value_err(e).into_value(py).into_any()),
        })
        .collect()
}
