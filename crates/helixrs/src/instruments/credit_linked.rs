//! A credit-linked swap: ordinary legs, each tagged with how it depends on one
//! reference entity's default, with legs in several currencies.
//!
//! The product has no payoff of its own. It is a container: any compiled
//! [`Leg`] can sit in any [`LegRole`], and the role says what the leg's
//! payments are worth — paid whatever happens, paid only while the entity
//! survives, or paid on its default scaled by the loss or the recovery. A
//! funded credit-linked note is one contingent coupon leg and one recovery
//! leg of face; a plain swap is two independent legs.
//!
//! Every leg prices in its own currency, on the discount curve of its own
//! collateral key and the entity's credit curve **in that currency**, and the
//! leg values convert into the trade currency at spot. Each leg is a linear
//! expectation of the one default time, so valuing each under its own
//! currency's measure is consistent; the per-currency survival curves carry
//! the market's quanto information.

use crate::cashflows::coupons::AnyCoupon;
use crate::cashflows::legs::{Accumulation, Leg};
use crate::core::vocabulary::impl_vocabulary;
use crate::instruments::credit::{AccrualOnDefault, DefaultPaymentTime};
use crate::market::context::CollateralSpec;
use crate::statics::credit_identity::CreditCurveId;
use crate::statics::money::Currency;

/// How a leg of a credit-linked swap depends on the reference entity's
/// default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum LegRole {
    /// Paid whatever happens: each payment discounted on its curve.
    Independent,
    /// Paid only while the entity survives: each payment survival-weighted
    /// to its date, with accrual on default as the swap settles it.
    Contingent,
    /// Paid on default, scaled by the loss `1 − R`: the leg's amounts stand
    /// for the notional protected, period by period.
    Default,
    /// Paid on default, scaled by the recovery `R`: the leg's amounts stand
    /// for the face recovered, period by period.
    Recovery,
}

impl_vocabulary! {
    LegRole, "credit-linked leg role";
    Independent => "independent";
    Contingent  => "contingent";
    Default     => "default";
    Recovery    => "recovery";
}

/// One leg of a credit-linked swap: the compiled leg, its role, and the
/// collateral key it discounts on.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RoleLeg {
    /// The leg, signed by its own direction.
    pub leg: Leg,
    /// How the leg depends on the entity's default.
    pub role: LegRole,
    /// The discount key for the leg's payments — its own currency's cash, or
    /// that currency collateralised in another.
    pub collateral: CollateralSpec,
}

impl RoleLeg {
    /// `leg` under `role`, discounted on `collateral`.
    #[must_use]
    pub fn new(leg: Leg, role: LegRole, collateral: CollateralSpec) -> Self {
        Self {
            leg,
            role,
            collateral,
        }
    }
}

/// A credit-linked swap: legs tagged by role against one reference entity.
///
/// Built through [`new`](Self::new), which checks the legs and reads off
/// what the swap declares: the projection indices its coupons read, the
/// entity's curve in every leg currency beyond the trade's, and every
/// discount key beyond the trade's own.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CreditLinkedSwap {
    /// The entity's curve in the trade currency — the primary curve, whose
    /// market recovery the default and recovery legs read.
    pub credit: CreditCurveId,
    /// The trade currency, that every leg's value converts into.
    pub currency: Currency,
    /// The trade's own discount key, declared as the discount curve.
    pub collateral: CollateralSpec,
    /// The legs, each with its role.
    pub legs: Vec<RoleLeg>,
    /// How a contingent coupon's accrual to the default is settled:
    /// [`Halfway`](AccrualOnDefault::Halfway),
    /// [`None`](AccrualOnDefault::None) or
    /// [`Proportional`](AccrualOnDefault::Proportional).
    pub accrual_on_default: AccrualOnDefault,
    /// The recovery the contract fixes, if any; `None` reads the primary
    /// curve's market recovery.
    pub fixed_recovery: Option<f64>,
    /// When a default-contingent payment is made.
    pub default_payment_time: DefaultPaymentTime,
    /// Every index the legs read, each once in the order read: the first two
    /// declared in the projection slots, the rest in the basket.
    indices: Vec<String>,
    /// The entity's curve in each leg currency other than the trade's, in
    /// first-seen order — declared as the credit basket.
    foreign_credits: Vec<CreditCurveId>,
    /// Every leg collateral key other than the trade's own, in first-seen
    /// order — declared as the foreign discount basket.
    foreign_collaterals: Vec<CollateralSpec>,
    /// Each leg's currency, in leg order.
    leg_currencies: Vec<Currency>,
}

/// Why a credit-linked swap could not be built.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum CreditLinkedSwapError {
    /// No legs at all.
    NoLegs,
    /// A leg holds no coupon, so it pays on no date.
    EmptyLeg {
        /// The leg's position.
        index: usize,
        /// Its role.
        role: LegRole,
    },
    /// A leg accumulates into one payment rather than paying per coupon.
    AccumulatingLeg {
        /// The leg's position.
        index: usize,
    },
    /// A leg settles in a currency other than its own.
    NonDeliverableLeg {
        /// The leg's position.
        index: usize,
    },
    /// The fixed recovery is not a rate in `[0, 1]`.
    FixedRecovery(f64),
    /// A leg in a currency other than the trade's, on an index curve: an
    /// index has one currency, so there is no curve for the leg to read.
    IndexCurveForeignLeg {
        /// The leg's position.
        index: usize,
        /// The leg's currency.
        currency: Currency,
    },
}

impl std::fmt::Display for CreditLinkedSwapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoLegs => write!(f, "a credit-linked swap needs at least one leg"),
            Self::EmptyLeg { index, role } => write!(
                f,
                "a credit-linked swap's leg {index} ({}) holds no coupon, so it pays on no date",
                role.code()
            ),
            Self::AccumulatingLeg { index } => write!(
                f,
                "a credit-linked swap's legs pay each coupon on its own date; leg {index} accumulates"
            ),
            Self::NonDeliverableLeg { index } => write!(
                f,
                "a credit-linked swap's legs settle in their own currency; leg {index} is non-deliverable"
            ),
            Self::FixedRecovery(r) => {
                write!(f, "a fixed recovery is a rate in [0, 1], not {r}")
            }
            Self::IndexCurveForeignLeg { index, currency } => write!(
                f,
                "a credit-linked swap on an index curve prices every leg in the index's currency; \
                 leg {index} is in {currency}"
            ),
        }
    }
}

impl std::error::Error for CreditLinkedSwapError {}

impl CreditLinkedSwap {
    /// A swap on `credit` — the entity's curve in `currency`, the trade
    /// currency — discounted on `collateral`, paying `legs` under their roles.
    ///
    /// # Errors
    /// [`CreditLinkedSwapError`] for no legs, an empty, accumulating or
    /// non-deliverable leg, a fixed recovery outside `[0, 1]`, or a leg in
    /// another currency on an index curve.
    pub fn new(
        credit: CreditCurveId,
        currency: Currency,
        collateral: CollateralSpec,
        legs: Vec<RoleLeg>,
        accrual_on_default: AccrualOnDefault,
        fixed_recovery: Option<f64>,
        default_payment_time: DefaultPaymentTime,
    ) -> Result<Self, CreditLinkedSwapError> {
        if legs.is_empty() {
            return Err(CreditLinkedSwapError::NoLegs);
        }
        if let Some(r) = fixed_recovery
            && !(r.is_finite() && (0.0..=1.0).contains(&r))
        {
            return Err(CreditLinkedSwapError::FixedRecovery(r));
        }
        let mut indices: Vec<String> = Vec::new();
        let mut foreign_credits: Vec<CreditCurveId> = Vec::new();
        let mut foreign_collaterals: Vec<CollateralSpec> = Vec::new();
        let mut leg_currencies = Vec::with_capacity(legs.len());
        for (index, role_leg) in legs.iter().enumerate() {
            let leg = &role_leg.leg;
            let Some(leg_currency) = leg.currency() else {
                return Err(CreditLinkedSwapError::EmptyLeg {
                    index,
                    role: role_leg.role,
                });
            };
            if !matches!(leg.accumulation(), Accumulation::PerCoupon) {
                return Err(CreditLinkedSwapError::AccumulatingLeg { index });
            }
            if leg.non_deliverable().is_some() {
                return Err(CreditLinkedSwapError::NonDeliverableLeg { index });
            }
            if leg_currency != currency {
                let Some(reference) = credit.reference() else {
                    return Err(CreditLinkedSwapError::IndexCurveForeignLeg {
                        index,
                        currency: leg_currency,
                    });
                };
                let id = reference.clone().in_currency(leg_currency);
                if !foreign_credits.contains(&id) {
                    foreign_credits.push(id);
                }
            }
            if role_leg.collateral != collateral
                && !foreign_collaterals.contains(&role_leg.collateral)
            {
                foreign_collaterals.push(role_leg.collateral.clone());
            }
            for coupon in leg.coupons() {
                for code in coupon.indices() {
                    if !indices.iter().any(|i| i == code) {
                        indices.push(code.to_owned());
                    }
                }
            }
            leg_currencies.push(leg_currency);
        }
        Ok(Self {
            credit,
            currency,
            collateral,
            legs,
            accrual_on_default,
            fixed_recovery,
            default_payment_time,
            indices,
            foreign_credits,
            foreign_collaterals,
            leg_currencies,
        })
    }

    /// Every index the legs read, each once in the order read.
    #[must_use]
    pub fn indices(&self) -> &[String] {
        &self.indices
    }

    /// The entity's curve in each leg currency other than the trade's.
    #[must_use]
    pub fn foreign_credits(&self) -> &[CreditCurveId] {
        &self.foreign_credits
    }

    /// Every leg collateral key other than the trade's own.
    #[must_use]
    pub fn foreign_collaterals(&self) -> &[CollateralSpec] {
        &self.foreign_collaterals
    }

    /// Each leg's currency, in leg order.
    #[must_use]
    pub fn leg_currencies(&self) -> &[Currency] {
        &self.leg_currencies
    }

    /// The entity's curve in `currency`: the primary curve in the trade
    /// currency, else the one declared for that leg currency.
    #[must_use]
    pub fn credit_in(&self, currency: Currency) -> Option<&CreditCurveId> {
        if currency == self.currency {
            return Some(&self.credit);
        }
        self.foreign_credits
            .iter()
            .find(|id| matches!(id, CreditCurveId::Name { currency: c, .. } if *c == currency))
    }

    /// The last payment date across the legs.
    ///
    /// # Panics
    /// Never: [`new`](Self::new) admits no empty leg, so there is a payment.
    #[must_use]
    pub fn maturity(&self) -> jiff::civil::Date {
        self.legs
            .iter()
            .flat_map(|l| l.leg.coupons().iter().map(AnyCoupon::payment_date))
            .max()
            .expect("a credit-linked swap has at least one coupon")
    }
}

/// What a credit-linked swap's value is made of, in the trade currency —
/// five parts, signed as they enter the value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CreditLinkedSwapDiagnostics {
    /// The independent legs: discounted, whatever happens.
    pub independent: f64,
    /// The contingent legs' scheduled payments, survival-weighted.
    pub contingent: f64,
    /// The contingent legs' accrual settled on default.
    pub contingent_accrual: f64,
    /// The default legs: paid on default, scaled by the loss.
    pub default_payments: f64,
    /// The recovery legs: paid on default, scaled by the recovery.
    pub recovery_payments: f64,
    /// The sum: the swap's value.
    pub npv: f64,
}

impl crate::instruments::Product for CreditLinkedSwap {
    fn currency(&self) -> Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }

    fn legs(&self) -> Option<Vec<&Leg>> {
        Some(self.legs.iter().map(|l| &l.leg).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Direction;
    use crate::cashflows::coupons::Redemption;
    use crate::statics::credit_identity::ReferenceEntity;
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }
    fn usd() -> Currency {
        "USD".parse().expect("a currency")
    }
    fn eur() -> Currency {
        "EUR".parse().expect("a currency")
    }
    fn acme(currency: Currency) -> CreditCurveId {
        "ACME/SeniorUnSec/XR14/USD"
            .parse::<CreditCurveId>()
            .expect("an identity")
            .reference()
            .cloned()
            .map(|r: ReferenceEntity| r.in_currency(currency))
            .expect("a name")
    }
    fn amount_leg(currency: Currency, direction: Direction) -> Leg {
        let date = d(2027, 1, 4);
        Leg::new(
            vec![AnyCoupon::Redemption(Redemption {
                payment_date: date,
                payment_ordinal: crate::dates::ordinal(date),
                amount: 1_000_000.0,
                currency,
            })],
            direction,
        )
    }
    fn cash(currency: Currency) -> CollateralSpec {
        CollateralSpec::Currency(currency)
    }

    #[test]
    fn the_roles_round_trip_through_their_spellings() {
        for role in [
            LegRole::Independent,
            LegRole::Contingent,
            LegRole::Default,
            LegRole::Recovery,
        ] {
            assert_eq!(role.code().parse::<LegRole>().expect("parses"), role);
        }
        assert_eq!(
            "Contingent".parse::<LegRole>().expect("parses"),
            LegRole::Contingent
        );
        assert!("optional".parse::<LegRole>().is_err());
    }

    #[test]
    fn a_swap_reads_its_declaration_off_its_legs() {
        let legs = vec![
            RoleLeg::new(
                amount_leg(usd(), Direction::Receive),
                LegRole::Contingent,
                cash(usd()),
            ),
            RoleLeg::new(
                amount_leg(eur(), Direction::Pay),
                LegRole::Default,
                cash(eur()),
            ),
            RoleLeg::new(
                amount_leg(eur(), Direction::Pay),
                LegRole::Recovery,
                CollateralSpec::under_csa(eur(), usd()),
            ),
        ];
        let swap = CreditLinkedSwap::new(
            acme(usd()),
            usd(),
            cash(usd()),
            legs,
            AccrualOnDefault::Halfway,
            None,
            DefaultPaymentTime::AtDefault,
        )
        .expect("well formed");
        assert_eq!(swap.foreign_credits(), &[acme(eur())]);
        assert_eq!(
            swap.foreign_collaterals(),
            &[cash(eur()), CollateralSpec::under_csa(eur(), usd())]
        );
        assert_eq!(swap.leg_currencies(), &[usd(), eur(), eur()]);
        assert_eq!(swap.credit_in(usd()), Some(&acme(usd())));
        assert_eq!(swap.credit_in(eur()), Some(&acme(eur())));
        assert_eq!(swap.credit_in("GBP".parse().expect("a currency")), None);
        assert!(swap.indices().is_empty());
        assert_eq!(swap.maturity(), d(2027, 1, 4));
    }

    #[test]
    fn the_refusals_name_what_is_wrong() {
        let build = |legs: Vec<RoleLeg>, recovery: Option<f64>| {
            CreditLinkedSwap::new(
                acme(usd()),
                usd(),
                cash(usd()),
                legs,
                AccrualOnDefault::Halfway,
                recovery,
                DefaultPaymentTime::AtDefault,
            )
        };
        assert_eq!(build(Vec::new(), None), Err(CreditLinkedSwapError::NoLegs));
        let one = || {
            RoleLeg::new(
                amount_leg(usd(), Direction::Receive),
                LegRole::Contingent,
                cash(usd()),
            )
        };
        assert_eq!(
            build(vec![one()], Some(1.5)),
            Err(CreditLinkedSwapError::FixedRecovery(1.5))
        );
        assert_eq!(
            build(vec![one()], Some(-0.1)),
            Err(CreditLinkedSwapError::FixedRecovery(-0.1))
        );
        let empty = RoleLeg::new(
            Leg::new(Vec::new(), Direction::Pay),
            LegRole::Default,
            cash(usd()),
        );
        let err = build(vec![one(), empty], None).expect_err("refused");
        assert_eq!(
            err,
            CreditLinkedSwapError::EmptyLeg {
                index: 1,
                role: LegRole::Default
            }
        );
        assert!(err.to_string().contains("leg 1 (default)"), "{err}");
        let accumulating = RoleLeg::new(
            Leg::accumulating(
                amount_leg(usd(), Direction::Pay).coupons().to_vec(),
                Direction::Pay,
                Accumulation::AccruedRate {
                    pays: d(2027, 1, 4),
                    compounding: crate::statics::conventions::AccrualCompounding::Compounded,
                },
            ),
            LegRole::Independent,
            cash(usd()),
        );
        assert_eq!(
            build(vec![accumulating], None),
            Err(CreditLinkedSwapError::AccumulatingLeg { index: 0 })
        );
        // An index curve has one currency; a EUR leg on it has no curve.
        let index: CreditCurveId = "CDX.NA.IG.46v1".parse().expect("an index");
        let err = CreditLinkedSwap::new(
            index,
            usd(),
            cash(usd()),
            vec![RoleLeg::new(
                amount_leg(eur(), Direction::Pay),
                LegRole::Default,
                cash(eur()),
            )],
            AccrualOnDefault::None,
            None,
            DefaultPaymentTime::AtDefault,
        )
        .expect_err("refused");
        assert_eq!(
            err,
            CreditLinkedSwapError::IndexCurveForeignLeg {
                index: 0,
                currency: eur()
            }
        );
    }
}
