//! Repack note valuation.

use super::common::risky_on_view;
use crate::core::scalar::Scalar;
use crate::market::context::{
    Priceable, PricingError, PricingRiskFactors, PricingView, RiskFactors,
};

// --- RepackNote --------------------------------------------------------------

impl PricingRiskFactors for crate::instruments::repack::RepackNote {
    /// The swap's collateral discounting and projection, the issuer's credit
    /// with its market recovery, the currency's Hull-White parameters, and —
    /// under the correlated engine — the issuer's credit intensity.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        if let Some(cross) = &self.cross_currency {
            // The notes' currency's curves and rate factor first, the
            // collateral's curve under their CSA beside them.
            let mut base = RiskFactors::discounted_by(&cross.float_discount)
                .projecting(&self.swap.index)
                .referencing(&self.issuer)
                .under_hull_white(cross.float_currency)
                .also_discounted_by(&cross.bond_discount);
            base.needs_market_recovery = true;
            return Ok(base);
        }
        let currency = self.swap.bond.bond.currency;
        let mut base = RiskFactors::discounted_by(&self.swap.bond.collateral)
            .projecting(&self.swap.index)
            .referencing(&self.issuer)
            .under_hull_white(currency);
        base.needs_market_recovery = true;
        if self.engine == crate::instruments::repack::RepackEngine::Correlated {
            base = base.under_credit_intensity(currency);
        }
        Ok(base)
    }
}

impl crate::instruments::repack::RepackNote {
    /// The collateral's risky value at the issuer's survival and market
    /// recovery, in currency — what the SPV holds.
    ///
    /// # Errors
    /// As the risky bond's valuation.
    pub fn collateral_value<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        let bond = &self.swap.bond.bond;
        let scale = bond.face / 100.0;
        let flows: Vec<(jiff::civil::Date, R)> = bond
            .dated_flows_per_100(view.as_of)
            .into_iter()
            .map(|(date, amount)| (date, R::from(amount * scale)))
            .collect();
        risky_on_view(&flows, |_| bond.face, bond.maturity(), view, "RepackNote")
    }

    /// The swap's value to the bank: the negated value of the asset swap to
    /// its buyer, the SPV.
    ///
    /// # Errors
    /// As the asset swap's valuation.
    pub fn swap_value<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Ok(-self.swap.npv(view)?)
    }
}

impl<R: Scalar> Priceable<R> for crate::instruments::repack::RepackNote {
    /// The bank's swap less the gap, `V − G`; or the notes per unit notional,
    /// `(A − V + G) / N` — so the two roles conserve the collateral.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        if self.maturity() <= view.as_of {
            return Ok(R::additive_identity());
        }
        if self.cross_currency.is_some() {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "npv on a cross-currency note: its gap is simulate_repack_gap's",
                product: "RepackNote",
            });
        }
        let gap = crate::models::repack_gap::repack_gap(self, view)?.charge;
        let swap = self.swap_value(view)?;
        Ok(match self.role {
            crate::instruments::repack::RepackRole::SwapCounterparty => swap - gap,
            crate::instruments::repack::RepackRole::Noteholder => {
                (self.collateral_value(view)? - swap + gap) / self.notional
            }
        })
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "RepackNote",
        })
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "RepackNote",
        })
    }
}
