//! A program that imports the prelude alone prices a swap on a quoted curve.

mod only_the_prelude {
    use helixrs::prelude::*;

    pub(super) fn receiver_value() -> Result<f64> {
        let today = jiff::civil::date(2026, 9, 25);
        let code = "USD-SOFR-OIS";
        let sheet = QuoteSheet::from_rows([
            (code, "1Y", 0.040),
            (code, "2Y", 0.041),
            (code, "3Y", 0.042),
            (code, "5Y", 0.043),
            (code, "10Y", 0.044),
        ])?;
        let market = MarketContext::new(today).with_recipe_quotes(Currency::USD, &sheet)?;
        let swap = template(code)?
            .swap(today)?
            .with_maturity("5Y".parse::<Termination>()?)?
            .with_notional(1e6)
            .with_side(Side::Receiver)
            .with_fixed_rate(0.045)
            .build()?;
        // The side trait is in scope: the opposite side is one call away.
        assert_eq!(Side::Receiver.reversed(), Side::Payer);
        swap.npv(&market).map_err(Error::from)
    }
}

#[test]
fn the_prelude_alone_prices_a_swap_on_a_quoted_curve() {
    let value = only_the_prelude::receiver_value().expect("a priced swap");
    // Receiving 4.50% against a 4.30% five-year par rate is worth roughly
    // twenty basis points of a 4.5-year annuity on one million.
    assert!((5_000.0..15_000.0).contains(&value), "{value}");
}

#[test]
fn a_refusal_through_the_prelude_is_the_crate_error() {
    use helixrs::prelude::*;
    fn unknown() -> Result<()> {
        template("NOT-A-TEMPLATE")?;
        Ok(())
    }
    let refused = unknown().expect_err("no such template");
    assert!(refused.to_string().contains("NOT-A-TEMPLATE"), "{refused}");
}
