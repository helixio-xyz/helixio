//! Standalone bilateral CVA and DVA of an uncollateralised swap.
use crate::arguments::credit_id;
use crate::exceptions::err;
use crate::exposure::PyMarginAgreement;
use crate::instrument::PyInstrument;
use crate::market::PyMarket;
use crate::records::PyRecords;
use helixrs::analytics::swap_credit::{DEFAULT_CONVENTION, LIMITATIONS};
use helixrs::{AnyInstrument, CreditAdjustmentRequest, SwapCreditAdjustments};
use jiff::civil::Date;
use pyo3::prelude::*;

/// Clean and credit-adjusted value of one standalone, uncollateralised swap,
/// from `swap_credit_adjustments`. Amounts are present values in `currency`,
/// signed for `reporting_party`; `cva` is a positive cost and `dva` a positive
/// benefit, so `adjusted_npv` is `clean_npv - cva + dva`.
#[pyclass(name = "SwapCreditAdjustments", module = "helixio.risk", frozen)]
pub struct PySwapCreditAdjustments(SwapCreditAdjustments);

#[pymethods]
impl PySwapCreditAdjustments {
    fn __repr__(&self) -> String {
        format!(
            "SwapCreditAdjustments({}, clean_npv={:.2}, cva={:.2}, dva={:.2}, adjusted_npv={:.2})",
            self.0.currency,
            self.0.clean_npv,
            self.0.cva(),
            self.0.dva(),
            self.0.adjusted_npv()
        )
    }

    /// The valuation date.
    #[getter]
    fn as_of(&self) -> Date {
        self.0.as_of
    }

    /// Whose books the values are signed for, by its credit curve.
    #[getter]
    fn reporting_party(&self) -> String {
        self.0.reporting_party.to_string()
    }

    /// The other party, by its credit curve.
    #[getter]
    fn counterparty(&self) -> String {
        self.0.counterparty.to_string()
    }

    /// The recovery applied on the reporting party's default.
    #[getter]
    fn own_recovery(&self) -> f64 {
        self.0.own_recovery
    }

    /// The recovery applied on the counterparty's default.
    #[getter]
    fn counterparty_recovery(&self) -> f64 {
        self.0.counterparty_recovery
    }

    /// The currency of every amount.
    #[getter]
    fn currency(&self) -> String {
        self.0.currency.to_string()
    }

    /// The key of the discount curve, as the market lists it.
    #[getter]
    fn discount_curve(&self) -> &str {
        &self.0.discount_curve
    }

    /// The contractual fixed rate, the strike of every swaption.
    #[getter]
    fn fixed_rate(&self) -> f64 {
        self.0.fixed_rate
    }

    /// When default is observed and where each exposure is measured.
    #[getter]
    #[allow(clippy::unused_self)]
    fn default_convention(&self) -> &'static str {
        DEFAULT_CONVENTION
    }

    /// What the approximation leaves out, one statement each.
    #[getter]
    #[allow(clippy::unused_self)]
    fn limitations(&self) -> Vec<&'static str> {
        LIMITATIONS.to_vec()
    }

    /// The swap's value without default, as a book reports it.
    #[getter]
    fn clean_npv(&self) -> f64 {
        self.0.clean_npv
    }

    /// Expected loss on the counterparty's default, a positive cost.
    #[getter]
    fn cva(&self) -> f64 {
        self.0.cva()
    }

    /// Expected benefit on own default, a positive amount.
    #[getter]
    fn dva(&self) -> f64 {
        self.0.dva()
    }

    /// Clean value less CVA plus DVA.
    #[getter]
    fn adjusted_npv(&self) -> f64 {
        self.0.adjusted_npv()
    }

    /// One row per default interval: `start` and `end`, the discounted
    /// `positive_exposure` and `negative_exposure` at its start, the
    /// probabilities `counterparty_default` and `own_default` that each party
    /// defaults in it first, and its `cva` and `dva`. Empty once matured.
    fn records(&self) -> PyRecords {
        PyRecords::new(self.0.records())
    }
}

/// CVA, DVA and credit-adjusted value of one swap, beside its clean value.
///
/// For a single-currency fixed-for-floating swap that is uncollateralised and
/// closed out on its own. At each fixed-leg boundary the exposure is a payer
/// or receiver swaption on the coupons left, struck at the contractual rate;
/// until the first boundary it is today's clean value. The first party to
/// default closes the trade. Simultaneous default is ignored, and default is
/// independent of rates. The result's `limitations` list the rest.
///
/// `reporting_party` and `counterparty` name credit curves the market holds,
/// such as `"ACME/SeniorUnSec/XR14/USD"`. A recovery left out is the one pinned
/// with its curve. `margin` and `netted_with` have no default, because a swap
/// cannot say whether it is secured or netted: pass `None` and `[]`. The clean
/// value of the swap and of any book is unchanged.
///
/// Raises:
///
/// `ValueError` for a margin agreement, for trades to net with, for a swap
/// discounting under another currency's CSA, and for a schedule or product the
/// approximation does not cover, naming the reason.
/// `MissingMarketInputError` naming the curve, recovery, fixing or swaption
/// volatility the market lacks.
#[pyfunction]
#[pyo3(signature=(swap, market, *, reporting_party, counterparty, margin, netted_with, own_recovery=None, counterparty_recovery=None))]
#[allow(clippy::too_many_arguments, clippy::needless_pass_by_value)]
pub(crate) fn swap_credit_adjustments(
    py: Python<'_>,
    swap: &PyInstrument,
    market: &PyMarket,
    reporting_party: &str,
    counterparty: &str,
    margin: Option<PyRef<'_, PyMarginAgreement>>,
    netted_with: Vec<PyRef<'_, PyInstrument>>,
    own_recovery: Option<f64>,
    counterparty_recovery: Option<f64>,
) -> PyResult<PySwapCreditAdjustments> {
    let (reporting_party, counterparty) = (credit_id(reporting_party)?, credit_id(counterparty)?);
    let margin = margin.map(|m| m.0);
    let netted: Vec<AnyInstrument> = netted_with.iter().map(|i| (*i.inner).clone()).collect();
    let (swap, market) = (&*swap.inner, &market.inner);
    py.detach(|| {
        let request = CreditAdjustmentRequest {
            reporting_party,
            counterparty,
            own_recovery,
            counterparty_recovery,
            margin: margin.as_ref(),
            netted_with: &netted,
        };
        helixrs::swap_credit_adjustments(market, swap, &request)
    })
    .map(PySwapCreditAdjustments)
    .map_err(err)
}
