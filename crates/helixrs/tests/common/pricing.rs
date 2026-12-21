//! Resolve passive views and compare valuations across scalar modes.
use helixrs::qad::{Adjoint, FirstOrderForward, Tape};
use helixrs::{MarketContext, Priceable, PricingError, PricingRiskFactors};

pub(crate) fn with_view<P: PricingRiskFactors, T>(
    product: &P,
    market: &MarketContext,
    f: impl FnOnce(&helixrs::PricingView<'_, f64>) -> T,
) -> T {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    f(&resolved)
}

pub(crate) fn npv<P: Priceable<f64> + PricingRiskFactors>(
    product: &P,
    market: &MarketContext,
) -> f64 {
    with_view(product, market, |v| product.npv(v).expect("prices"))
}

pub(crate) fn try_npv<P: Priceable<f64> + PricingRiskFactors>(
    product: &P,
    market: &MarketContext,
) -> Result<f64, PricingError> {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view.resolve(&product.risk_factors()?)?;
    product.npv(&resolved)
}

pub(crate) fn every_mode<P>(product: &P, m: &MarketContext) -> (f64, f64, f64)
where
    P: Priceable<f64>
        + Priceable<FirstOrderForward<f64>>
        + Priceable<Adjoint<f64>>
        + PricingRiskFactors,
{
    let factors = product.risk_factors().expect("declares");
    let passive: f64 = {
        let lifted = m.lift::<f64>();
        Priceable::<f64>::npv(
            product,
            &m.view(&lifted)
                .expect("layout")
                .resolve(&factors)
                .expect("resolves"),
        )
        .expect("prices")
    };
    let forward_mode: f64 = {
        let lifted = m.lift::<FirstOrderForward<f64>>();
        let out: FirstOrderForward<f64> = product
            .npv(
                &m.view(&lifted)
                    .expect("layout")
                    .resolve(&factors)
                    .expect("resolves"),
            )
            .expect("prices");
        out.value()
    };
    let reverse: f64 = {
        let mut tape = Tape::<f64>::empty();
        let _rec = tape.record();
        let mut lifted = m.lift::<Adjoint<f64>>();
        lifted.register(&mut tape);
        let out: Adjoint<f64> = product
            .npv(
                &m.view(&lifted)
                    .expect("layout")
                    .resolve(&factors)
                    .expect("resolves"),
            )
            .expect("prices");
        out.value()
    };
    (passive, forward_mode, reverse)
}
