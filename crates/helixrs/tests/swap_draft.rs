//! A swap draft: a template's swap with every term defaulted, refined by
//! verbs, struck by a stated rate or at par against a market — equal to the
//! one-shot builder with the same terms, and never a swap at an unstated 0%.

use helixrs::market::store::PinnedCurve;
use helixrs::statics::templates::{AnyTemplate, registry};
use helixrs::{
    AnyInstrument, CollateralSpec, CurveError, MarketContext, Period, calibrate_on, npv,
    par_calibration_instruments, swap_builder_on_tenor,
};
use jiff::civil::Date;

fn date(y: i32, m: u32, d: u32) -> Date {
    helixrs::dates::from_ymd(y, m, d).expect("a real date")
}

const TRADE_DATE: (i32, u32, u32) = (2026, 10, 1);

fn trade_date() -> Date {
    date(TRADE_DATE.0, TRADE_DATE.1, TRADE_DATE.2)
}

fn sofr() -> AnyTemplate {
    registry::lookup("USD-SOFR-OIS").expect("registered")
}

/// A synthetic SOFR market for 1 Oct 2026, the long way.
fn market() -> MarketContext {
    let quotes = [
        ("1Y", 0.0400),
        ("2Y", 0.0410),
        ("5Y", 0.0430),
        ("10Y", 0.0440),
        ("30Y", 0.0450),
    ];
    let tenors: Vec<Period> = quotes.iter().map(|(t, _)| t.parse().unwrap()).collect();
    let rates: Vec<f64> = quotes.iter().map(|(_, q)| *q).collect();
    let calibration_instruments =
        par_calibration_instruments("USD-SOFR-OIS", trade_date(), &tenors, &rates, 1.0)
            .expect("calibration_instruments");
    let solved = calibrate_on(
        &helixrs::MarketContext::new(trade_date()),
        &calibration_instruments,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    let curve = PinnedCurve::from(solved);
    MarketContext::new(trade_date())
        .with_discount(
            CollateralSpec::Currency("USD".parse().unwrap()),
            curve.clone(),
        )
        .with_projection("USD-SOFR", curve)
}

/// The first accrual start and the last accrual end of the swap's first leg.
fn accrual_span(instrument: &AnyInstrument) -> (Date, Date) {
    let legs = instrument.legs().expect("a swap has legs");
    let coupons = legs[0].coupons();
    (
        coupons
            .first()
            .and_then(helixrs::AnyCoupon::accrual_start)
            .expect("a first coupon"),
        coupons
            .last()
            .and_then(helixrs::AnyCoupon::accrual_end)
            .expect("a last coupon"),
    )
}

#[test]
fn the_defaults_are_the_templates_and_the_desks() {
    let draft = sofr().swap(trade_date()).expect("a swap template");
    // Rate unset: the draft reads so, and will not build.
    let terms: Vec<(&str, String)> = draft.terms();
    assert!(
        terms.contains(&("notional", "10000000".to_owned())),
        "{terms:?}"
    );
    assert!(
        terms.contains(&("fixed_rate", "unset".to_owned())),
        "{terms:?}"
    );
    assert!(
        terms.contains(&("side", "receiver".to_owned())),
        "{terms:?}"
    );
    let err = draft.build().expect_err("no rate, no swap");
    assert_eq!(err, CurveError::NoFixedRate);
    assert!(err.to_string().contains("at_par") && err.to_string().contains("rate"));

    // Spot start, ten years long: the dates the one-shot "10Y" form gives.
    let built = draft
        .clone()
        .with_fixed_rate(0.047)
        .build()
        .expect("a swap");
    let expected = swap_builder_on_tenor(trade_date(), "10Y".parse().unwrap(), &sofr(), "USD-SOFR")
        .expect("a swap")
        .with_notional(10_000_000.0)
        .with_fixed_rate(0.047)
        .build()
        .expect("a swap");
    assert_eq!(built, expected);
    let (effective, _) = accrual_span(&built);
    assert_eq!(
        effective,
        date(2026, 10, 5),
        "spot: Thursday 1 Oct plus two business days"
    );
}

#[test]
fn typed_draft_terms_follow_overrides_before_building() {
    let draft = sofr().swap(trade_date()).unwrap();
    assert_eq!(draft.fixed_rate(), None);
    assert_eq!(draft.side(), helixrs::Side::Receiver);
    assert_eq!(
        draft.collateral(),
        CollateralSpec::Currency(draft.currency())
    );

    let end = date(2030, 1, 15);
    let draft = draft
        .with_termination(end)
        .unwrap()
        .with_notional(1_234_567.125)
        .with_fixed_rate(0.0)
        .with_side(helixrs::Side::Payer)
        .with_csa("EUR".parse().unwrap());
    assert_eq!(draft.dates(), (date(2026, 10, 5), end));
    assert_eq!(draft.notional(), 1_234_567.125);
    assert_eq!(draft.fixed_rate(), Some(0.0));
    assert_eq!(draft.side(), helixrs::Side::Payer);
    assert_eq!(draft.collateral().to_string(), "USD-CSA-EUR");
}

#[test]
fn a_refined_draft_is_the_one_shot_swap() {
    let refined = sofr()
        .swap(trade_date())
        .expect("a swap template")
        .with_maturity("2Y2Y".parse::<helixrs::ForwardTenor>().unwrap())
        .expect("a tenor")
        .with_notional(100_000_000.0)
        .with_side(helixrs::Side::Payer)
        .with_fixed_rate(0.048)
        .build()
        .expect("a swap");
    let one_shot =
        swap_builder_on_tenor(trade_date(), "2Y2Y".parse().unwrap(), &sofr(), "USD-SOFR")
            .expect("a swap")
            .with_notional(100_000_000.0)
            .with_fixed_rate(0.048)
            .with_side(helixrs::Side::Payer)
            .build()
            .expect("a swap");
    assert_eq!(refined, one_shot);
    let m = market();
    assert_eq!(
        npv(&m, std::slice::from_ref(&refined)).unwrap(),
        npv(&m, std::slice::from_ref(&one_shot)).unwrap()
    );
}

#[test]
fn termination_and_maturity_are_one_verb() {
    let draft = sofr().swap(trade_date()).expect("a swap template");
    // Monday 6 October 2031: a business day, so the last accrual ends on it.
    let end = date(2031, 10, 6);
    let by_termination = draft
        .clone()
        .with_termination(end)
        .unwrap()
        .with_fixed_rate(0.047)
        .build()
        .unwrap();
    let by_maturity = draft
        .clone()
        .with_maturity(end)
        .unwrap()
        .with_fixed_rate(0.047)
        .build()
        .unwrap();
    assert_eq!(by_termination, by_maturity);
    assert_eq!(accrual_span(&by_maturity).1, end);
    let tenor: helixrs::ForwardTenor = "5Y".parse().unwrap();
    let by_termination = draft
        .clone()
        .with_termination(tenor)
        .unwrap()
        .with_fixed_rate(0.047)
        .build()
        .unwrap();
    let by_maturity = draft
        .clone()
        .with_maturity(tenor)
        .unwrap()
        .with_fixed_rate(0.047)
        .build()
        .unwrap();
    assert_eq!(by_termination, by_maturity);
    // A tenor re-dates from spot, as the one-shot "5Y" form does.
    let one_shot = swap_builder_on_tenor(trade_date(), tenor, &sofr(), "USD-SOFR")
        .unwrap()
        .with_notional(10_000_000.0)
        .with_fixed_rate(0.047)
        .build()
        .unwrap();
    assert_eq!(by_maturity, one_shot);
}

#[test]
fn a_draft_is_a_value() {
    let draft = sofr().swap(trade_date()).expect("a swap template");
    let a = draft
        .clone()
        .with_notional(1.0)
        .with_fixed_rate(0.04)
        .build()
        .unwrap();
    let b = draft
        .clone()
        .with_notional(2.0)
        .with_fixed_rate(0.04)
        .build()
        .unwrap();
    let original = draft.with_fixed_rate(0.04).build().unwrap();
    assert_ne!(a, b);
    assert!(original.terms_notional_is(10_000_000.0));
}

trait NotionalCheck {
    fn terms_notional_is(&self, notional: f64) -> bool;
}

impl NotionalCheck for AnyInstrument {
    fn terms_notional_is(&self, notional: f64) -> bool {
        self.legs()
            .unwrap_or_default()
            .iter()
            .flat_map(|leg| leg.coupons().iter())
            .all(|c| (c.notional() - notional).abs() < 1e-9)
    }
}

#[test]
fn at_par_strikes_the_draft_at_the_markets_par_rate() {
    let m = market();
    let struck = sofr()
        .swap(trade_date())
        .expect("a swap template")
        .at_par(&m)
        .expect("strikes");
    let value = npv(&m, std::slice::from_ref(&struck)).expect("prices");
    assert!(value.abs() < 1e-6, "{value}");
    // The rate it carries is the one-shot swap's par rate on the same dates.
    let probe = sofr()
        .swap(trade_date())
        .unwrap()
        .with_fixed_rate(0.0)
        .build()
        .unwrap();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).unwrap();
    let resolved = view
        .resolve(&helixrs::PricingRiskFactors::risk_factors(&probe).unwrap())
        .unwrap();
    let par = helixrs::Priceable::par_rate(&probe, &resolved).unwrap();
    let restated = sofr()
        .swap(trade_date())
        .unwrap()
        .with_fixed_rate(par)
        .build()
        .unwrap();
    assert_eq!(struck, restated);
    // A moved market strikes a different rate.
    let moved = m.under_rate_shift(0.0025);
    let again = sofr()
        .swap(trade_date())
        .unwrap()
        .at_par(&moved)
        .expect("strikes");
    assert_ne!(again, struck);
}

trait RateShift {
    fn under_rate_shift(&self, bp: f64) -> MarketContext;
}

impl RateShift for MarketContext {
    fn under_rate_shift(&self, amount: f64) -> MarketContext {
        self.under(&helixrs::Scenario::parallel("moved", amount))
            .expect("a shocked market")
    }
}

#[test]
fn a_family_that_builds_no_swap_refuses_to_draft() {
    for code in ["USD-SOFR-DEPO", "USD-SOFR-3M-FUT"] {
        let template = registry::lookup(code).expect("registered");
        let err = template
            .swap(trade_date())
            .expect_err("not a swap template");
        assert!(
            matches!(err, CurveError::NotASwapTemplate { .. }),
            "{code}: {err}"
        );
        assert!(err.to_string().contains(template.family()), "{code}: {err}");
    }
}

#[test]
fn a_tenor_needs_a_trade_date() {
    // A builder dated by explicit dates has no spot to read a tenor from.
    let dated = helixrs::swap_builder_on_template(
        date(2026, 10, 5),
        date(2031, 10, 5),
        &sofr(),
        "USD-SOFR",
    )
    .expect("a swap");
    let tenor: helixrs::ForwardTenor = "5Y".parse().unwrap();
    assert!(matches!(
        dated.with_termination(tenor),
        Err(CurveError::Malformed(_))
    ));
}

#[test]
fn a_draft_swap_lists_the_dates_its_stated_form_takes() {
    let swap = sofr()
        .swap(date(2026, 9, 24))
        .expect("a swap template")
        .with_maturity("5Y".parse::<helixrs::Termination>().expect("a tenor"))
        .expect("dated")
        .with_fixed_rate(0.0466)
        .build()
        .expect("a swap");
    // Traded Thursday 24 September: spot, and the first accrual day, is Monday
    // 28 September — read off the core, where every product states its dates.
    let dates = swap.contract_dates();
    assert_eq!(dates[0], ("effective", date(2026, 9, 28)));
    assert_eq!(dates.len(), 2);
    assert_eq!(dates[1].0, "termination");
}

#[test]
fn a_side_and_an_end_parse_from_the_desks_words() {
    use helixrs::{Side, Termination};
    assert_eq!("payer".parse::<Side>().unwrap(), Side::Payer);
    assert_eq!(" Receiver ".parse::<Side>().unwrap(), Side::Receiver);
    let refused = "long".parse::<Side>().unwrap_err().to_string();
    assert!(
        refused.contains("payer") && refused.contains("receiver"),
        "{refused}"
    );
    assert_eq!(
        "2031-10-06".parse::<Termination>().unwrap(),
        Termination::Date(date(2031, 10, 6))
    );
    assert!(matches!(
        "5Y".parse::<Termination>(),
        Ok(Termination::Tenor(_))
    ));
    assert!(matches!(
        "2Y2Y".parse::<Termination>(),
        Ok(Termination::Tenor(_))
    ));
    let refused = "fiveish".parse::<Termination>().unwrap_err().to_string();
    assert!(
        refused.contains("YYYY-MM-DD") && refused.contains("2Y2Y"),
        "{refused}"
    );
}

#[test]
fn a_template_resolves_by_code_or_refuses_naming_the_registered_codes() {
    assert_eq!(helixrs::template("USD-SOFR-OIS").unwrap().family(), "OIS");
    let refused = helixrs::template("NOT-A-TEMPLATE")
        .err()
        .expect("refused")
        .to_string();
    assert!(
        refused.starts_with("NOT-A-TEMPLATE is not a registered template; known: "),
        "{refused}"
    );
    assert!(refused.contains("USD-SOFR-OIS"), "{refused}");
}

#[test]
fn a_non_finite_notional_or_rate_is_refused() {
    let draft = sofr().swap(trade_date()).expect("a swap template");
    for bad in [f64::NAN, f64::INFINITY] {
        let by_notional = draft
            .clone()
            .with_fixed_rate(0.04)
            .with_notional(bad)
            .build();
        let by_rate = draft.clone().with_fixed_rate(bad).build();
        for err in [by_notional, by_rate] {
            assert!(matches!(err, Err(CurveError::Malformed(_))), "{err:?}");
        }
    }
}
