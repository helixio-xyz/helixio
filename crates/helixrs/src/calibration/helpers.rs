//! Grouping instruments by solved curve and ordering dependent solves.

use super::{
    Calibrated, CalibrationError, CalibrationInstrument, CalibrationOptions, CurveProvenance,
    DroppedQuote, JointCurve, Upstream, calibrate, calibrate_cross_currency, calibrate_jointly_on,
    calibrate_projection_under, calibrate_with, check_pillars_ascend,
};
use crate::curves::family::Curve;
use crate::market::context::PricingRiskFactors;
use crate::market::store::MarketContext;
use jiff::civil::Date;

/// One curve the helper verb solved: the roles it was pinned under and, where
/// it was solved as a ladder of its own, the solve — its curve, records and
/// par-quote provenance. A curve solved jointly with another carries no ladder
/// of its own, and `ladder` is `None`.
#[derive(Clone, Debug)]
pub struct HelperSolve {
    /// The roles the curve was pinned under, in the order pinned.
    pub roles: Vec<crate::market::risk::CurveId>,
    /// The ladder solve, where the curve had one to itself.
    pub ladder: Option<Calibrated>,
    /// The quotes a recipe build dropped from this curve as overlapping an
    /// earlier segment of its recipe; empty for every other solve.
    pub dropped: Vec<DroppedQuote>,
}

/// How a group of helpers solves: where the curve under solve sits, and what
/// it reads.
#[derive(Clone, Debug, PartialEq)]
enum HelperForm {
    /// The curve discounts and projects itself: a deposit or overnight ladder.
    SelfDiscounting,
    /// A term index's projection over the held discount for `collateral`.
    ProjectionOver(crate::statics::collateral::CollateralSpec),
    /// A tenor basis: the spread leg's projection over the held discount and
    /// the held base index's projection.
    BasisOver {
        collateral: crate::statics::collateral::CollateralSpec,
        base_index: String,
    },
    /// An index's projection over a held discount **and** a held foreign
    /// discount: a non-deliverable swap's strip, whose conversions read the
    /// local currency's curve under the settlement collateral.
    ProjectionUnder {
        discount: crate::statics::collateral::CollateralSpec,
        foreign: crate::statics::collateral::CollateralSpec,
    },
    /// A cross-currency basis: the quoted leg's collateral discount under the
    /// held pay discount and both projections.
    CollateralUnder {
        pay_discount: crate::statics::collateral::CollateralSpec,
        pay_projection: Option<String>,
        recv_projection: Option<String>,
    },
}

impl HelperForm {
    /// The one form two helpers on one curve agree on: equal forms, or two
    /// collateral forms under one pay discount whose projections fill each
    /// other in — an FX swap declares none, a basis swap both — else `None`.
    fn merged_with(&self, other: &HelperForm) -> Option<HelperForm> {
        if self == other {
            return Some(self.clone());
        }
        let (
            HelperForm::CollateralUnder {
                pay_discount: a_disc,
                pay_projection: a_pay,
                recv_projection: a_recv,
            },
            HelperForm::CollateralUnder {
                pay_discount: b_disc,
                pay_projection: b_pay,
                recv_projection: b_recv,
            },
        ) = (self, other)
        else {
            return None;
        };
        if a_disc != b_disc {
            return None;
        }
        let fill = |a: &Option<String>, b: &Option<String>| match (a, b) {
            (Some(x), Some(y)) if x != y => None,
            (Some(x), _) => Some(Some(x.clone())),
            (None, y) => Some(y.clone()),
        };
        Some(HelperForm::CollateralUnder {
            pay_discount: a_disc.clone(),
            pay_projection: fill(a_pay, b_pay)?,
            recv_projection: fill(a_recv, b_recv)?,
        })
    }
}

/// The helpers that solve one curve.
#[derive(Clone, Debug)]
struct HelperGroup {
    roles: Vec<crate::market::risk::CurveId>,
    form: HelperForm,
    calibration_instruments: Vec<CalibrationInstrument>,
}

/// Which curve `calibration_instrument` solves, and how, read off the roles its instrument
/// declares and the family of the index it projects.
///
/// The rule is the one the par-curve verb applies to a template, applied to an
/// instrument: an overnight index's calibration instrument pins the discount and the projection
/// as one curve; a term index's calibration instrument pins its projection over the held
/// discount, unless it is declared to solve the discount, when it pins both as
/// one curve like an overnight calibration instrument; a calibration instrument projecting nothing pins the
/// discount; a calibration instrument projecting a
/// second index is a tenor basis and pins the first over the held second; a
/// calibration instrument with a foreign discount is a cross-currency basis and pins that
/// collateral discount.
fn helper_group_of(
    calibration_instrument: &CalibrationInstrument,
) -> Result<(Vec<crate::market::risk::CurveId>, HelperForm), CalibrationError> {
    use crate::market::risk::CurveId;
    use crate::statics::indices::{AnyIndex, registry as index_registry};
    let factors = calibration_instrument.instrument.risk_factors()?;
    if calibration_instrument.solves_projection {
        let (Some(index), Some(foreign)) = (factors.projection, factors.foreign_discount) else {
            return Err(CalibrationError::Malformed(
                "a projection strip's calibration instrument reads a projection and a foreign discount",
            ));
        };
        return Ok((
            vec![CurveId::Projection(index.to_owned())],
            HelperForm::ProjectionUnder {
                discount: factors.discount.clone(),
                foreign: foreign.clone(),
            },
        ));
    }
    if let Some(csa) = factors.foreign_discount {
        return Ok((
            vec![CurveId::Discount(csa.clone())],
            HelperForm::CollateralUnder {
                pay_discount: factors.discount.clone(),
                pay_projection: factors.projection.map(str::to_owned),
                recv_projection: factors.second_projection.map(str::to_owned),
            },
        ));
    }
    let discount = factors.discount.clone();
    match (factors.projection, factors.second_projection) {
        (None, _) => Ok((
            vec![CurveId::Discount(discount)],
            HelperForm::SelfDiscounting,
        )),
        (Some(index), Some(base)) => {
            // A recipe's basis strip names the leg it solves; a calibration instrument built by
            // hand solves its first (spread) leg's index.
            let (solved, held) = match calibration_instrument.solves_index.as_deref() {
                Some(named) if named.eq_ignore_ascii_case(base) => (base, index),
                _ => (index, base),
            };
            Ok((
                vec![CurveId::Projection(solved.to_owned())],
                HelperForm::BasisOver {
                    collateral: discount,
                    base_index: held.to_owned(),
                },
            ))
        }
        (Some(index), None) => {
            let overnight = matches!(
                index_registry::lookup(index).or_else(|| index_registry::lookup_by_name(index)),
                Some(AnyIndex::Overnight(_))
            );
            if overnight || calibration_instrument.solves_discount {
                Ok((
                    vec![
                        CurveId::Discount(discount),
                        CurveId::Projection(index.to_owned()),
                    ],
                    HelperForm::SelfDiscounting,
                ))
            } else {
                Ok((
                    vec![CurveId::Projection(index.to_owned())],
                    HelperForm::ProjectionOver(discount),
                ))
            }
        }
    }
}

/// The calibration instruments grouped by the curve they solve, each group's calibration instruments in pillar
/// order and checked for overlaps.
fn helper_groups(
    reference: Date,
    calibration_instruments: &[CalibrationInstrument],
) -> Result<Vec<HelperGroup>, CalibrationError> {
    let mut groups: Vec<HelperGroup> = Vec::new();
    for calibration_instrument in calibration_instruments {
        let (roles, form) = helper_group_of(calibration_instrument)?;
        match groups.iter_mut().find(|g| g.roles[0] == roles[0]) {
            Some(group) => {
                let Some(merged) = group.form.merged_with(&form) else {
                    return Err(CalibrationError::Malformed(
                        "two helpers solve the same curve in different forms; one curve is \
                         solved one way",
                    ));
                };
                group.form = merged;
                // A deposit pins the discount alone and an overnight swap pins
                // the discount and its projection: the same curve, so the
                // roles are the union.
                for role in roles {
                    if !group.roles.contains(&role) {
                        group.roles.push(role);
                    }
                }
                group
                    .calibration_instruments
                    .push(calibration_instrument.clone());
            }
            None => groups.push(HelperGroup {
                roles,
                form,
                calibration_instruments: vec![calibration_instrument.clone()],
            }),
        }
    }
    for group in &mut groups {
        group.calibration_instruments.sort_by_key(|r| r.pillar);
        check_pillars_ascend(reference, &group.calibration_instruments)?;
    }
    Ok(groups)
}

/// Whether `group` reads a curve another group in `groups` solves.
fn reads_a_solved_curve(group: &HelperGroup, groups: &[HelperGroup]) -> bool {
    use crate::market::risk::CurveId;
    let solved = |id: &CurveId| groups.iter().any(|g| g.roles.contains(id));
    match &group.form {
        HelperForm::SelfDiscounting => false,
        HelperForm::ProjectionOver(c) => solved(&CurveId::Discount(c.clone())),
        HelperForm::ProjectionUnder { discount, foreign } => {
            solved(&CurveId::Discount(discount.clone()))
                || solved(&CurveId::Discount(foreign.clone()))
        }
        HelperForm::BasisOver {
            collateral,
            base_index,
        } => {
            solved(&CurveId::Discount(collateral.clone()))
                || solved(&CurveId::Projection(base_index.clone()))
        }
        HelperForm::CollateralUnder {
            pay_discount,
            pay_projection,
            recv_projection,
        } => {
            solved(&CurveId::Discount(pay_discount.clone()))
                || pay_projection
                    .as_ref()
                    .is_some_and(|p| solved(&CurveId::Projection(p.clone())))
                || recv_projection
                    .as_ref()
                    .is_some_and(|p| solved(&CurveId::Projection(p.clone())))
        }
    }
}

/// The held curve under `id`, or the market's own missing-curve refusal.
fn held_curve(
    market: &MarketContext,
    id: &crate::market::risk::CurveId,
) -> Result<std::sync::Arc<Curve>, CalibrationError> {
    market
        .curve(id)
        .map(|(curve, _)| curve)
        .ok_or_else(|| CalibrationError::Pricing(market.missing_curve(id)))
}

/// `market` with `curve` pinned under every one of `roles`.
fn pin_roles(
    market: MarketContext,
    roles: &[crate::market::risk::CurveId],
    curve: &crate::market::store::PinnedCurve,
) -> Result<MarketContext, CalibrationError> {
    use crate::market::risk::CurveId;
    let mut out = market;
    for role in roles {
        out = match role {
            CurveId::Discount(spec) => out.with_discount(spec.clone(), curve.clone()),
            CurveId::Projection(index) => {
                out.with_projection_checked(index.as_str(), curve.clone())?
            }
            _ => {
                return Err(CalibrationError::Malformed(
                    "a helper pins a discount or a projection curve",
                ));
            }
        };
    }
    Ok(out)
}

/// A curve the market holds, with the ladder it was pinned with — what a
/// helper group solved against it is handed.
#[derive(Clone)]
struct Held {
    curve: std::sync::Arc<Curve>,
    ladder: Option<std::sync::Arc<CurveProvenance>>,
}

impl Held {
    fn upstream(&self) -> Upstream<'_> {
        Upstream {
            curve: &self.curve,
            ladder: self.ladder.as_ref(),
        }
    }
}

/// [`held_curve`] with the ladder the market pinned it with.
fn held_with_ladder(
    market: &MarketContext,
    id: &crate::market::risk::CurveId,
) -> Result<Held, CalibrationError> {
    Ok(Held {
        curve: held_curve(market, id)?,
        ladder: market.provenance(id).cloned(),
    })
}

/// One group solved against the curves `market` holds: the curve to pin and,
/// where it was a ladder of its own, the solve.
fn solve_helper_group(
    market: &MarketContext,
    group: &HelperGroup,
    options: &CalibrationOptions,
) -> Result<(crate::market::store::PinnedCurve, Option<Calibrated>), CalibrationError> {
    use crate::market::risk::CurveId;
    use crate::market::store::PinnedCurve;
    let reference = market.reference_date();
    let ladder = |solved: Calibrated| (PinnedCurve::from(solved.clone()), Some(solved));
    match &group.form {
        HelperForm::SelfDiscounting => calibrate(
            reference,
            &group.calibration_instruments,
            market.fixings(),
            market.fx(),
            options.tolerance,
            options.scheme,
        )
        .map(ladder),
        HelperForm::ProjectionOver(collateral) => {
            let discount = held_with_ladder(market, &CurveId::Discount(collateral.clone()))?;
            calibrate_with(
                reference,
                &group.calibration_instruments,
                discount.upstream(),
                market.fixings(),
                market.fx(),
                options.tolerance,
                options.scheme,
            )
            .map(ladder)
        }
        HelperForm::ProjectionUnder { discount, foreign } => {
            let discount = held_with_ladder(market, &CurveId::Discount(discount.clone()))?;
            let foreign = held_with_ladder(market, &CurveId::Discount(foreign.clone()))?;
            calibrate_projection_under(
                reference,
                discount.upstream(),
                foreign.upstream(),
                &group.calibration_instruments,
                market.fixings(),
                market.fx(),
                options.tolerance,
                options.scheme,
            )
            .map(ladder)
        }
        HelperForm::BasisOver {
            collateral,
            base_index,
        } => {
            // The ladder reads two curves, so it is a one-curve joint solve on
            // the held market; the base index and the discount must be held.
            // A joint solve carries no par ladder of its own.
            held_curve(market, &CurveId::Discount(collateral.clone()))?;
            held_curve(market, &CurveId::Projection(base_index.clone()))?;
            let joint = calibrate_jointly_on(
                market,
                &[JointCurve {
                    roles: group.roles.clone(),
                    calibration_instruments: group.calibration_instruments.clone(),
                }],
                options,
            )?;
            let (_, curve) = joint
                .curves
                .into_iter()
                .next()
                .ok_or(CalibrationError::Malformed(
                    "a joint solve returned no curve",
                ))?;
            Ok((
                PinnedCurve::from(std::sync::Arc::new(Curve::Piecewise(curve))),
                None,
            ))
        }
        HelperForm::CollateralUnder {
            pay_discount,
            pay_projection,
            recv_projection,
        } => {
            let pay_discount = held_with_ladder(market, &CurveId::Discount(pay_discount.clone()))?;
            let pay_projection = match pay_projection {
                Some(index) => held_with_ladder(market, &CurveId::Projection(index.clone()))?,
                None => pay_discount.clone(),
            };
            // A fixed quoted leg projects nothing and needs no curve.
            let recv_projection = match recv_projection {
                Some(index) => Some(held_with_ladder(
                    market,
                    &CurveId::Projection(index.clone()),
                )?),
                None => None,
            };
            calibrate_cross_currency(
                reference,
                &group.calibration_instruments,
                pay_discount.upstream(),
                pay_projection.upstream(),
                recv_projection.as_ref().map(Held::upstream),
                market.fixings(),
                market.fx(),
                options.tolerance,
                options.scheme,
            )
            .map(ladder)
        }
    }
}

/// Calibrates the curves a list of helpers solves and pins them into a copy
/// of `market`.
///
/// A helper is a [`CalibrationInstrument`]: a real instrument with its quote declared, built
/// from its template by [`deposit_calibration_instrument`](crate::products::deposit_calibration_instrument),
/// [`future_calibration_instrument`](crate::products::future_calibration_instrument),
/// [`fra_calibration_instrument`](crate::products::fra_calibration_instrument),
/// [`par_calibration_instruments`](crate::products::par_calibration_instruments),
/// [`tenor_basis_calibration_instrument`](crate::products::tenor_basis_calibration_instrument) or
/// [`cross_currency_calibration_instruments`](crate::products::cross_currency_calibration_instruments). The
/// calibration instruments are grouped by the curve each solves, read off its instrument's
/// declared risk factors under the family topology the par-curve verb
/// applies: an overnight index's calibration instruments pin `discount(ccy)` and
/// `projection(index)` as one curve; a term index's calibration instruments pin its projection
/// over the held `discount(ccy)`; a deposit's calibration instruments pin `discount(ccy)`; a
/// tenor basis calibration instrument pins its spread leg's projection over the held discount
/// and base projection; a cross-currency basis calibration instrument pins the quoted leg's
/// collateral discount under the held pay discount and both projections.
///
/// Groups are solved in turn wherever an order exists, each pinned before
/// the groups that read it, and each with the ladder its own solve records:
/// an overnight curve and the term projection over it are two solves, the
/// second reading the first. Only groups that read each other in a circle,
/// and the groups reading those, are solved together through
/// [`calibrate_jointly_on`] and pinned with no ladder of their own. Two calibration instruments noding one date are refused by name
/// before any solve. A swap template's par calibration instruments solve to the curve
/// [`calibrate_on`](crate::calibration::calibrate_on) produces on them, pinned under the roles above.
///
/// # Errors
/// [`CalibrationError::OverlappingPillars`] for two calibration instruments on one pillar;
/// [`CalibrationError::Pricing`] carrying the market's missing-curve refusal
/// for a held curve the market lacks; and whatever the ladder solves refuse.
pub fn calibrate_curve_helpers(
    market: &MarketContext,
    calibration_instruments: &[CalibrationInstrument],
    options: &CalibrationOptions,
) -> Result<(MarketContext, Vec<HelperSolve>), CalibrationError> {
    use crate::market::store::PinnedCurve;
    if calibration_instruments.is_empty() {
        return Err(CalibrationError::Malformed(
            "a ladder needs a calibration instrument",
        ));
    }
    // A window built before the market existed takes its meeting's name from
    // the schedule the market pins.
    let named: Vec<CalibrationInstrument> = calibration_instruments
        .iter()
        .map(|r| r.clone().named_by(market))
        .collect();
    let calibration_instruments = named.as_slice();
    let groups = helper_groups(market.reference_date(), calibration_instruments)?;
    refuse_mirrored_groups(&groups)?;
    // The groups in the order they can be solved one at a time: a wave is
    // every group left that reads no curve another group left solves, and
    // each wave is pinned before the next reads it. What no wave takes reads
    // in a circle, or reads a group that does, and is solved together.
    let mut coupled = groups.clone();
    let mut ordered: Vec<HelperGroup> = Vec::with_capacity(groups.len());
    loop {
        let (mut wave, rest): (Vec<HelperGroup>, Vec<HelperGroup>) =
            coupled.iter().cloned().partition(|g| {
                !coupled
                    .iter()
                    .any(|o| o.roles != g.roles && reads_one(g, o))
            });
        if wave.is_empty() {
            break;
        }
        // Self-discounting groups first within a wave of unrelated groups.
        wave.sort_by_key(|g| !matches!(g.form, HelperForm::SelfDiscounting));
        ordered.extend(wave);
        coupled = rest;
    }
    let mut out = market.clone();
    let mut solves = Vec::with_capacity(groups.len());
    for group in &ordered {
        let (pinned, ladder) = solve_helper_group(&out, group, options)?;
        out = pin_roles(out, &group.roles, &pinned)?;
        solves.push(HelperSolve {
            roles: group.roles.clone(),
            ladder,
            dropped: Vec::new(),
        });
    }
    if !coupled.is_empty() {
        let curves: Vec<JointCurve> = coupled
            .iter()
            .map(|g| JointCurve {
                roles: g.roles.clone(),
                calibration_instruments: g.calibration_instruments.clone(),
            })
            .collect();
        let joint = calibrate_jointly_on(&out, &curves, options)?;
        for (group, (_, curve)) in coupled.iter().zip(joint.curves) {
            let pinned = PinnedCurve::from(std::sync::Arc::new(Curve::Piecewise(curve)));
            out = pin_roles(out, &group.roles, &pinned)?;
            solves.push(HelperSolve {
                roles: group.roles.clone(),
                ladder: None,
                dropped: Vec::new(),
            });
        }
    }
    Ok((out, solves))
}

/// Refuses calibration instruments that would pin a cross key `X-CSA-Y` and its mirror
/// `Y-CSA-X` in two groups: the two directions of one pair are one curve, the
/// other read off it through the collateral switch, and solving each from
/// half the quotes would build neither.
fn refuse_mirrored_groups(groups: &[HelperGroup]) -> Result<(), CalibrationError> {
    use crate::market::risk::CurveId;
    let keys: Vec<&crate::statics::collateral::CollateralSpec> = groups
        .iter()
        .flat_map(|g| &g.roles)
        .filter_map(|id| match id {
            CurveId::Discount(key) if !key.is_own_collateral() => Some(key),
            _ => None,
        })
        .collect();
    for (i, first) in keys.iter().enumerate() {
        let Some((cashflow, collateral)) = first.parts() else {
            continue;
        };
        if let Some(second) = keys[i + 1..]
            .iter()
            .find(|k| k.parts() == Some((collateral, cashflow)))
        {
            return Err(CalibrationError::MixedCollateral {
                first: first.to_string(),
                second: second.to_string(),
            });
        }
    }
    Ok(())
}

/// Whether `reader` reads a curve `solved` pins.
fn reads_one(reader: &HelperGroup, solved: &HelperGroup) -> bool {
    reads_a_solved_curve(reader, std::slice::from_ref(solved))
}
