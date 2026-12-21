//! Results that carry several numbers, each read by its name.
//!
//! A reading that returned a tuple left the caller to remember an order; these
//! are what such readings return instead. A value the result holds is a
//! property, and a value computed from what it holds is a method, as
//! everywhere in the package.

use pyo3::prelude::*;

/// A frozen result class whose fields are all numbers, each a read-only
/// property. It prints its fields by name and compares by value.
macro_rules! named_result {
    (
        $(#[$doc:meta])*
        $py:ident, $name:literal, $module:literal;
        $($(#[$field_doc:meta])* $field:ident),+ $(,)?
    ) => {
        $(#[$doc])*
        #[pyclass(name = $name, frozen, module = $module, from_py_object)]
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub(crate) struct $py {
            $(pub(crate) $field: f64),+
        }

        #[pymethods]
        impl $py {
            $(
                $(#[$field_doc])*
                #[getter]
                fn $field(&self) -> f64 {
                    self.$field
                }
            )+

            fn __repr__(&self) -> String {
                let fields = [$(format!("{}={}", stringify!($field), self.$field)),+];
                format!("{}({})", $name, fields.join(", "))
            }

            fn __eq__(&self, other: &Self) -> bool {
                self == other
            }
        }
    };
}

named_result! {
    /// The quotes a zero is traded on, and the price behind them. Every yield
    /// is a decimal.
    PyZeroCouponQuotes, "ZeroCouponQuotes", "helixio.bonds";
    /// The price per unit of face.
    unit_price,
    /// The bank-discount yield the zero was booked at.
    discount_yield,
    /// The simple money-market yield on the zero's own day count.
    money_market_yield,
    /// The semi-annually compounded bond-equivalent yield.
    bond_equivalent_yield,
    /// The yield the zero's own market prints, under the convention its
    /// registered calculation method carries.
    quoted_yield,
}

impl From<helixrs::ZeroCouponQuotes> for PyZeroCouponQuotes {
    fn from(q: helixrs::ZeroCouponQuotes) -> Self {
        Self {
            unit_price: q.unit_price,
            discount_yield: q.discount_yield,
            money_market_yield: q.money_market_yield,
            bond_equivalent_yield: q.bond_equivalent_yield,
            quoted_yield: q.quoted_yield,
        }
    }
}

named_result! {
    /// An inflation-linked bond's settlement invoice per 100 of face.
    PyLinkerInvoice, "LinkerInvoice", "helixio.linker";
    /// The index ratio the real amounts are scaled by.
    index_ratio,
    /// The clean price in money terms.
    clean,
    /// The accrued interest in money terms.
    accrued,
    /// `clean + accrued`: what settles.
    dirty,
}

impl From<helixrs::instruments::bonds::linker::LinkerInvoice> for PyLinkerInvoice {
    fn from(i: helixrs::instruments::bonds::linker::LinkerInvoice) -> Self {
        Self {
            index_ratio: i.index_ratio,
            clean: i.clean,
            accrued: i.accrued,
            dirty: i.dirty,
        }
    }
}

named_result! {
    /// A repo's margin position against a market.
    PyRepoMargin, "RepoMargin", "helixio.bonds";
    /// What the cash lender is owed today: the cash and its accrued interest.
    exposure,
    /// The collateral's value on the margin basis.
    collateral_value,
    /// The collateral the exposure calls for.
    required,
    /// `collateral_value - required`: negative is a margin call.
    excess,
    /// The haircut the collateral covers the exposure with today.
    haircut,
}

impl From<helixrs::RepoMargin> for PyRepoMargin {
    fn from(m: helixrs::RepoMargin) -> Self {
        Self {
            exposure: m.exposure,
            collateral_value: m.collateral_value,
            required: m.required,
            excess: m.excess,
            haircut: m.haircut,
        }
    }
}

named_result! {
    /// What a credit-linked note's investor holds, part by part. The note's
    /// value is their sum, signed by side.
    PyNoteComponents, "NoteComponents", "helixio.credit";
    /// The survival-weighted coupons.
    coupons,
    /// The survival-weighted par redemption.
    redemption,
    /// The recovery of face on default.
    recovery,
}

impl From<helixrs::NoteComponents<f64>> for PyNoteComponents {
    fn from(c: helixrs::NoteComponents<f64>) -> Self {
        Self {
            coupons: c.coupons,
            redemption: c.redemption,
            recovery: c.recovery,
        }
    }
}

/// A callable bond's price and its first two sensitivities to a parallel
/// continuous shift of its discounting, from one lattice pass. The effective
/// measures are ratios of the three, so a caller wanting duration, convexity
/// and DV01 together prices once.
#[pyclass(
    name = "LatticeMoments",
    frozen,
    module = "helixio.bonds",
    from_py_object
)]
#[derive(Clone, Copy)]
pub(crate) struct PyLatticeMoments {
    pub(crate) inner: helixrs::LatticeMoments,
}

#[pymethods]
impl PyLatticeMoments {
    /// The clean price per 100 of face.
    #[getter]
    fn clean_price(&self) -> f64 {
        self.inner.price
    }
    /// The first derivative of the price to the shift.
    #[getter]
    fn first(&self) -> f64 {
        self.inner.first
    }
    /// The second derivative of the price to the shift.
    #[getter]
    fn second(&self) -> f64 {
        self.inner.second
    }
    /// Effective duration: `-first / clean_price`. "Effective" because the exercise
    /// decision moves with the shift, so this is not the yield duration.
    fn effective_duration(&self) -> f64 {
        self.inner.effective_duration()
    }
    /// Effective convexity: `second / clean_price`. Negative where the call binds.
    fn effective_convexity(&self) -> f64 {
        self.inner.effective_convexity()
    }
    /// Effective DV01 per 100 of face: the price change for a one-basis-point
    /// parallel shift.
    fn effective_dv01(&self) -> f64 {
        self.inner.effective_dv01()
    }
    fn __repr__(&self) -> String {
        format!(
            "LatticeMoments(clean_price={}, first={}, second={})",
            self.inner.price, self.inner.first, self.inner.second
        )
    }
    fn __eq__(&self, other: &Self) -> bool {
        self.inner.price == other.inner.price
            && self.inner.first == other.inner.first
            && self.inner.second == other.inner.second
    }
}

named_result! {
    /// A single-name knockout CDS option under Black's model on the forward
    /// spread.
    PyCdsOptionValue, "CdsOptionValue", "helixio.credit";
    /// The option's value in money on the underlying's notional: the annuity
    /// times Black on the forward spread.
    npv,
    /// The forward CDS spread: the underlying's protection over its annuity.
    forward,
    /// The forward risky annuity, survival-weighted from the valuation date,
    /// which is what knocks the option out on a default before expiry.
    annuity,
}

impl From<helixrs::CdsOptionValue> for PyCdsOptionValue {
    fn from(v: helixrs::CdsOptionValue) -> Self {
        Self {
            npv: v.value,
            forward: v.forward,
            annuity: v.annuity,
        }
    }
}

named_result! {
    /// An index CDS measured against its constituents.
    PyIndexIntrinsic, "IndexIntrinsic", "helixio.credit";
    /// The replicating portfolio's value: each constituent's single-name
    /// contract on the index's terms, valued on its own curve and weighted by
    /// its share of the original index notional.
    npv,
    /// The constituents' par spreads weighted by their risky annuities: the
    /// spread the index would trade at with no basis.
    spread,
}

impl From<helixrs::IndexIntrinsic> for PyIndexIntrinsic {
    fn from(i: helixrs::IndexIntrinsic) -> Self {
        Self {
            npv: i.value,
            spread: i.spread,
        }
    }
}
