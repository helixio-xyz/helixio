//! Input values and labels shared by market lifts and risk reports.

use super::identifiers::InputId;
use super::state::{Mark, Term, VolSurface};
use crate::curves::family::{Family, ParameterLabel};
use crate::market::risk::{CurveId, MarkId, MarketInputId, VolSurfaceId};
use crate::marketdata::cms_spread_correlation::CmsSpreadCorrelationCurve;
use crate::marketdata::fixings::FixingStore;
use crate::marketdata::fx::FxRates;
use crate::statics::credit_identity::{CreditCurveId, CreditIndexId};
use crate::statics::money::Currency;
use std::sync::Arc;

/// A SABR surface's node labels under `registry` and `currency`.
fn sabr_labels(
    registry: crate::marketdata::sabr::SabrRegistry,
    currency: Currency,
    surface: &crate::marketdata::sabr::SabrVolSurface,
) -> Vec<MarketInputId> {
    surface
        .parameter_keys()
        .into_iter()
        .map(|(expiry, tenor, parameter)| MarketInputId::SabrNode {
            registry,
            currency,
            expiry_bp: crate::marketdata::rate_vol::years_basis_points(expiry),
            tenor_bp: crate::marketdata::rate_vol::years_basis_points(tenor),
            parameter,
        })
        .collect()
}

/// One inflation vol surface's node labels, in parameter order: YoY nodes or,
/// for a zero-coupon CPI surface, CPI nodes.
fn inflation_vol_labels(
    index: &str,
    keys: Vec<(f64, Option<f64>)>,
    zero_coupon: bool,
) -> Vec<MarketInputId> {
    use crate::marketdata::rate_vol::{rate_basis_points, years_basis_points};
    keys.into_iter()
        .map(|(expiry, strike)| {
            let (index, expiry_bp, strike_bp) = (
                index.to_owned(),
                years_basis_points(expiry),
                strike.map(rate_basis_points),
            );
            if zero_coupon {
                MarketInputId::CpiVolNode {
                    index,
                    expiry_bp,
                    strike_bp,
                }
            } else {
                MarketInputId::YoyVolNode {
                    index,
                    expiry_bp,
                    strike_bp,
                }
            }
        })
        .collect()
}

/// One stored input as the lift reads it, with the key it is stored under.
///
/// Self-describing: it names its own [`InputId`], labels its own parameters and
/// reports its own refusal, so no walk pairs a span with a store it must look
/// the input back up in. A closed enum rather than a trait object because the
/// kinds are fixed and three of them are not curves — a shared trait would hand
/// a fixing store a method about adjoint refusals it has no use for.
pub(super) enum Input<'a> {
    /// One term structure, by identity.
    Term(&'a CurveId, &'a Term),
    Fixings(&'a FixingStore),
    Fx(&'a FxRates),
    /// One vol surface, by identity: one parameter per node.
    Vol(&'a VolSurfaceId, &'a VolSurface),
    /// One entity's market recovery, by entity: walked after every curve and
    /// surface so pinning one moves no earlier offset.
    Recovery(&'a CreditCurveId, f64),
    /// One model mark, by identity: walked last, so pinning one moves no
    /// other input.
    Mark(&'a MarkId, &'a Mark),
}

impl Input<'_> {
    /// What a [`Span`] records this input as.
    pub(super) fn source(&self) -> InputId {
        match self {
            Input::Term(id, _) => InputId::Term((*id).clone()),
            Input::Fixings(_) => InputId::Fixings,
            Input::Fx(_) => InputId::Fx,
            Input::Vol(id, _) => InputId::Vol((*id).clone()),
            Input::Recovery(entity, _) => InputId::Recovery((*entity).to_owned()),
            Input::Mark(id, _) => InputId::Mark((*id).clone()),
        }
    }

    /// This input's stored identifiers as `(kind, key)` rows, in store order.
    ///
    /// The kind names the builder verb that fills the store, so a row reads as
    /// the call that would put it back. A store holding several things yields
    /// several rows — one fixing observation, one FX quote, one watched label
    /// each — because each is separately addressable; a store holding nothing
    /// yields none.
    pub(super) fn contents(&self) -> Vec<(&'static str, String)> {
        match self {
            // The kind names the role and the key names the thing, so the two
            // do not repeat each other. The addressable spelling a `CurveId`
            // parses is `kind(key)` — composed by the caller that needs it.
            //
            // These are **`CurveId`'s** role spellings, not `RiskAxis`'s. The
            // two already disagree on one role — `security-spread` here against
            // `security_spread` on the axis — and the listing follows `CurveId`
            // because its whole claim is that a row composes into an id
            // `curve` accepts back. A row spelled the axis way would read
            // plausibly and refuse to parse.
            Input::Term(id, _) => vec![match id {
                CurveId::Discount(spec) => ("discount", spec.to_string()),
                CurveId::Projection(key) => ("projection", key.clone()),
                CurveId::Repo(key) => ("repo", key.clone()),
                CurveId::SecuritySpread(key) => ("security-spread", key.clone()),
                CurveId::Credit(key) => ("credit", key.to_string()),
                CurveId::Inflation(key) => ("inflation", key.clone()),
            }],
            Input::Fixings(store) => store
                .parameter_keys()
                .into_iter()
                .map(|(index, date)| ("fixing", format!("{index}@{date}")))
                .collect(),
            Input::Fx(fx) => fx
                .parameter_keys()
                .iter()
                .map(|pair| ("fx", pair.to_string()))
                .collect(),
            // The kind is the surface's registry, which the identity names.
            Input::Vol(id, _) => vec![match id {
                VolSurfaceId::Fx(pair) => ("fx_vol", pair.to_string()),
                VolSurfaceId::Swaption(c) => ("swaption_vol", c.code().to_owned()),
                VolSurfaceId::BondYield(key) => ("bond_yield_vol", key.clone()),
                VolSurfaceId::Cap(c) => ("cap_vol", c.code().to_owned()),
                VolSurfaceId::Credit(credit) => ("credit_vol", credit.to_string()),
                VolSurfaceId::YoyInflation(index) => ("yoy_inflation_vol", index.clone()),
                VolSurfaceId::CpiInflation(index) => ("cpi_inflation_vol", index.clone()),
                VolSurfaceId::FutureOption(contract) => ("future_option_vol", contract.to_string()),
                VolSurfaceId::Equity(name) => ("equity_vol", name.clone()),
            }],
            Input::Recovery(credit, _) => vec![("recovery", credit.to_string())],
            Input::Mark(id, _) => vec![(id.kind(), id.key())],
        }
    }

    /// How many free parameters this input contributes.
    pub(super) fn parameter_count(&self) -> usize {
        match self {
            Input::Vol(_, surface) => surface.parameters().len(),
            Input::Mark(_, mark) => mark.parameter_count(),
            Input::Recovery(..) => 1,
            Input::Term(_, term) => term.parameter_count(),
            Input::Fixings(f) => f.len(),
            Input::Fx(fx) => fx.len(),
        }
    }

    /// Appends this input's parameters to `out`, in the order its view consumes
    /// them. A composed curve flattens through `for_each_owner`, in
    /// `parameter_owners` order — the order `view_with` consumes — so a market
    /// of leaves fills one vector rather than one per curve.
    pub(super) fn extend_into(&self, out: &mut Vec<f64>) {
        match self {
            Input::Vol(_, surface) => out.extend_from_slice(surface.parameters()),
            Input::Recovery(_, recovery) => out.push(*recovery),
            Input::Mark(_, mark) => mark.extend_into(out),
            Input::Term(_, term) => term.extend_into(out),
            Input::Fixings(f) => out.extend_from_slice(f.parameters()),
            Input::Fx(fx) => out.extend_from_slice(fx.parameters()),
        }
    }

    /// The identifier of each parameter this input contributes, in the same
    /// order [`extend_into`](Self::extend_into) lays them down.
    pub(super) fn labels(&self) -> Vec<MarketInputId> {
        match self {
            Input::Recovery(credit, _) => vec![MarketInputId::Recovery {
                credit: (*credit).clone(),
            }],
            Input::Mark(id, mark) => mark_labels(id, mark),
            Input::Vol(id, surface) => vol_labels(id, surface),
            Input::Term(id, term) => term.labels(id),
            Input::Fixings(f) => f
                .shared_key_iter()
                .map(|(index, date)| MarketInputId::Fixing {
                    index: Arc::clone(index),
                    date,
                })
                .collect(),
            Input::Fx(fx) => fx
                .parameter_keys()
                .iter()
                .map(|pair| MarketInputId::FxSpot { pair: *pair })
                .collect(),
        }
    }

    /// Why this input cannot report correct sensitivities, with the curve to
    /// name, if it cannot. Only a curve can refuse.
    pub(super) fn adjoint_refusal(&self) -> Option<(CurveId, &'static str)> {
        match self {
            Input::Term(id, term) => term.adjoint_refusal(id),
            Input::Fixings(_)
            | Input::Fx(_)
            | Input::Vol(..)
            | Input::Recovery(..)
            | Input::Mark(..) => None,
        }
    }
}

/// A vol surface's node labels, under the identity it is stored by: the
/// identity, not the payload, decides which node key a `RateVolSurface`
/// reports, because three registries share that one grid type.
fn vol_labels(id: &VolSurfaceId, surface: &VolSurface) -> Vec<MarketInputId> {
    use crate::marketdata::rate_vol::{rate_basis_points, years_basis_points};
    match (id, surface) {
        (VolSurfaceId::Fx(pair), VolSurface::Fx(surface)) => surface
            .parameter_keys()
            .into_iter()
            .map(|(expiry, quote)| MarketInputId::FxVolNode {
                pair: *pair,
                expiry,
                quote,
            })
            .collect(),
        (VolSurfaceId::Swaption(currency), VolSurface::Rate(surface)) => surface
            .parameter_keys()
            .into_iter()
            .map(|(expiry, tenor, spread)| MarketInputId::RateVolNode {
                currency: *currency,
                expiry_bp: years_basis_points(expiry),
                tenor_bp: years_basis_points(tenor),
                spread_bp: spread.map(rate_basis_points),
            })
            .collect(),
        (VolSurfaceId::Swaption(currency), VolSurface::Sabr(surface)) => sabr_labels(
            crate::marketdata::sabr::SabrRegistry::Swaption,
            *currency,
            surface,
        ),
        (VolSurfaceId::Cap(currency), VolSurface::Sabr(surface)) => sabr_labels(
            crate::marketdata::sabr::SabrRegistry::Cap,
            *currency,
            surface,
        ),
        (VolSurfaceId::BondYield(key), VolSurface::Rate(surface)) => surface
            .parameter_keys()
            .into_iter()
            .map(|(expiry, duration, _)| MarketInputId::BondYieldVolNode {
                key: key.clone(),
                expiry_bp: years_basis_points(expiry),
                duration_bp: years_basis_points(duration),
            })
            .collect(),
        (VolSurfaceId::Cap(currency), VolSurface::Rate(surface)) => surface
            .parameter_keys()
            .into_iter()
            .map(|(expiry, tenor, strike)| MarketInputId::CapVolNode {
                currency: *currency,
                expiry_bp: years_basis_points(expiry),
                tenor_bp: years_basis_points(tenor),
                strike_bp: strike.map(rate_basis_points),
            })
            .collect(),
        (VolSurfaceId::Credit(credit), VolSurface::Credit(surface)) => surface
            .expiries()
            .iter()
            .map(|&expiry| MarketInputId::CreditVolNode {
                credit: credit.clone(),
                expiry_bp: years_basis_points(expiry),
            })
            .collect(),
        (VolSurfaceId::YoyInflation(index), VolSurface::Yoy(surface)) => {
            inflation_vol_labels(index, surface.parameter_keys(), false)
        }
        (VolSurfaceId::CpiInflation(index), VolSurface::Cpi(surface)) => {
            inflation_vol_labels(index, surface.parameter_keys(), true)
        }
        (VolSurfaceId::FutureOption(contract), VolSurface::FutureOption(surface)) => surface
            .parameter_keys()
            .into_iter()
            .map(|(expiry, strike)| MarketInputId::FutureOptionVolNode {
                contract: contract.clone(),
                expiry,
                strike_bp: strike.map(crate::marketdata::future_option_vol::price_ten_thousandths),
            })
            .collect(),
        (VolSurfaceId::Equity(name), VolSurface::FutureOption(surface)) => surface
            .parameter_keys()
            .into_iter()
            .map(|(expiry, strike)| MarketInputId::EquityVolNode {
                name: name.clone(),
                expiry,
                strike_bp: strike.map(crate::marketdata::future_option_vol::price_ten_thousandths),
            })
            .collect(),
        (id, _) => unreachable!("{id} is stored under another surface arm"),
    }
}

/// A mark's parameter labels, under the identity it is stored by.
fn mark_labels(id: &MarkId, mark: &Mark) -> Vec<MarketInputId> {
    match (id, mark) {
        (MarkId::BaseCorrelation(index), Mark::BaseCorrelation(curve)) => curve
            .attachments()
            .iter()
            .map(|&detachment| MarketInputId::BaseCorrelationNode {
                index: index.clone(),
                detachment_bp: crate::marketdata::rate_vol::years_basis_points(detachment),
            })
            .collect(),
        (MarkId::CmsSpreadCorrelation(a, b), Mark::CmsSpreadCorrelation(curve)) => {
            cms_spread_correlation_labels(a, b, curve)
        }
        (MarkId::BasketCorrelation(key), Mark::Scalar(_)) => {
            vec![MarketInputId::BasketCorrelation {
                basket: key.clone(),
            }]
        }
        (MarkId::RecoveryFloor(index), Mark::Scalar(_)) => vec![MarketInputId::RecoveryFloor {
            index: index.clone(),
        }],
        (MarkId::CopulaDof(index), Mark::Pair(_)) => copula_dof_labels(index),
        (MarkId::FuturePrice(contract), Mark::Scalar(_)) => vec![MarketInputId::FuturePrice {
            contract: contract.clone(),
        }],
        (MarkId::EquitySpot(name), Mark::Scalar(_)) => {
            vec![MarketInputId::EquitySpot { name: name.clone() }]
        }
        (MarkId::Exogenous(label), Mark::Scalar(_)) => vec![MarketInputId::Exogenous {
            label: label.clone(),
        }],
        (id, _) => unreachable!("{id} is stored under another mark arm"),
    }
}

/// A credit index's double-t degrees-of-freedom labels: the factor's, then
/// each name's, in the order the pair lifts.
fn copula_dof_labels(index: &CreditIndexId) -> Vec<MarketInputId> {
    vec![
        MarketInputId::FactorDof {
            index: index.clone(),
        },
        MarketInputId::IdiosyncraticDof {
            index: index.clone(),
        },
    ]
}

/// A CMS spread correlation's parameter labels: one keyed by the pair alone
/// for a flat mark, one per pillar for a term structure, one per
/// (expiry, strike) node for a surface.
fn cms_spread_correlation_labels(
    first: &str,
    second: &str,
    curve: &CmsSpreadCorrelationCurve,
) -> Vec<MarketInputId> {
    match curve {
        CmsSpreadCorrelationCurve::Flat(_) => {
            vec![MarketInputId::CmsSpreadCorrelation {
                first: first.to_owned(),
                second: second.to_owned(),
                expiry_bp: None,
                strike_bp: None,
            }]
        }
        CmsSpreadCorrelationCurve::Term { expiries, .. } => expiries
            .iter()
            .map(|&t| MarketInputId::CmsSpreadCorrelation {
                first: first.to_owned(),
                second: second.to_owned(),
                expiry_bp: Some(crate::marketdata::rate_vol::years_basis_points(t)),
                strike_bp: None,
            })
            .collect(),
        CmsSpreadCorrelationCurve::Surface {
            expiries, strikes, ..
        } => {
            let mut labels = Vec::new();
            for &t in expiries {
                for &k in strikes {
                    labels.push(MarketInputId::CmsSpreadCorrelation {
                        first: first.to_owned(),
                        second: second.to_owned(),
                        expiry_bp: Some(crate::marketdata::rate_vol::years_basis_points(t)),
                        strike_bp: Some(crate::marketdata::rate_vol::rate_basis_points(k)),
                    });
                }
            }
            labels
        }
    }
}

// The three family arms above share these, generic over the set: what a
// family contributes to the lift is decided by `Family`, not by which set it
// belongs to.

/// Appends `family`'s parameters to `out` in `parameter_owners` order — the
/// order `view_with` consumes them — flattening a composition through the
/// owner visit so a market of leaves fills one vector, not one per curve.
pub(super) fn extend_family<F: Family>(family: &F, out: &mut Vec<f64>) {
    family.for_each_owner(&mut |owner| out.extend_from_slice(owner.parameters()));
}

/// `family`'s parameter labels as risk-vector keys under `id`.
pub(super) fn family_labels<F: Family>(id: &CurveId, family: &F) -> Vec<MarketInputId> {
    from_labels(id, &family.parameter_labels())
}

/// `family`'s refusal, if any, named by the id `id` builds — built only on
/// refusal, so the common case owns no string.
pub(super) fn family_refusal<F: Family>(
    id: impl FnOnce() -> CurveId,
    family: &F,
) -> Option<(CurveId, &'static str)> {
    family.adjoint_refusal().map(|reason| (id(), reason))
}

/// One curve's labels turned into risk-vector keys under `id`.
fn from_labels(id: &CurveId, labels: &[ParameterLabel]) -> Vec<MarketInputId> {
    labels
        .iter()
        .enumerate()
        .map(|(node_index, label)| match label {
            ParameterLabel::Pillar(date) => MarketInputId::CurveNode {
                curve: id.clone(),
                node_index,
                date: *date,
            },
            ParameterLabel::Meeting(meeting) => MarketInputId::MeetingNode {
                curve: id.clone(),
                meeting: meeting.clone(),
            },
            ParameterLabel::Turn(date) => MarketInputId::TurnNode {
                curve: id.clone(),
                date: *date,
            },
            ParameterLabel::Level => MarketInputId::CurveLevel {
                curve: id.clone(),
                node_index,
            },
            ParameterLabel::Spot => MarketInputId::CurveFxSpot { curve: id.clone() },
        })
        .collect()
}
