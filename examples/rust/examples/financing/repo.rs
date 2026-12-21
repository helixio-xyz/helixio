//! A repo: cash borrowed against a bond, its haircut, term and open, in eight
//! steps — the Rust twin of `examples/python/financing/repo.py`, step for step
//! on the same verbs.
//!
//! What it is: in a repurchase agreement one side sells a bond for cash today
//! and agrees to buy it back later for the cash plus interest at the repo
//! rate: a loan secured on the bond. The cash borrower ("repo") funds a bond
//! position, the cash lender ("reverse repo") earns a secured rate. General
//! collateral (GC) trades near the overnight rate; a bond in demand trades
//! "special", at a lower rate.
//!
//! Convention: USD GC repo, same-day start, Act/360 interest repaid with the
//! principal at the far date. The cash is the bond's price on its nominal over
//! the margin ratio (GMRA); the haircut is 1 - 1/ratio. A coupon paid during
//! a classic repo is manufactured back to the seller; in a buy/sell-back it is
//! netted into the repurchase price. An open repo has no far date. Repo rates
//! are simple spreads over a base curve, GC over SOFR and a special over GC,
//! fitted exactly to term repo rates.
//!
//! What it shows: 1. the rates curve; 2. the GC repo curve fitted to term
//! rates; 3. a special over GC; 4. a term repo, its mirror, par and cashflows;
//! 5. the haircut and margin; 6. classic against buy/sell-back; 7. special
//! collateral; 8. an open repo.
//!
//! Limitations: partial in this release. An open repo's rate is the booked
//! one, not re-agreed; a repo spread is fitted only to term repos quoted from
//! its reference date; a tri-party basket is the allocation the caller states.
//!
//! Market: `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared market in
//! `src/lib.rs`. The term repo rates, the special spread and the bond and repo
//! terms are made-up data for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example financing-repo

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::Result;
use helixrs::statics::templates::repo::RepoTemplate;
use helixrs::{
    AnyInstrument, AnyTemplate, Book, CouponTreatment, Currency, Curve, DayCountFraction,
    FixedRateBond, Frequency, MarketContext, OpenRepo, RepoAmount, RepoRate, RepoSide, RepoSpread,
    RepoValuation, package_par_rate, package_value, repo_margin, template,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record. USD GC term repo rates,
// simple Act/360 from today; one Treasury-like issue trading 25bp special to
// GC; and the collateral, a 4% note maturing February 2034, at a dirty price
// of 101.50.
const GC_TERM_RATES: [(Date, f64); 4] = [
    (date(2026, 11, 3), 0.0393),
    (date(2026, 12, 2), 0.0389),
    (date(2027, 2, 2), 0.0381),
    (date(2027, 5, 3), 0.0372),
];
const SPECIAL: [(Date, f64); 1] = [(date(2027, 5, 3), -0.0025)];
const NOMINAL: f64 = 20_000_000.0;
const PRICE: f64 = 101.50;
const THREE_MONTHS: Date = date(2027, 2, 2);

/// Act/360 from the close.
fn accrual(day: Date) -> f64 {
    f64::from((day - MARKET_DATE).get_days()) / 360.0
}

/// The template, the collateral and the repo's terms, which every repo here shares.
struct Desk {
    gc_repo: AnyTemplate,
    bond: FixedRateBond,
}

impl Desk {
    /// A repo on the GC template against the note, financed on `repo_key`.
    fn repo(
        &self,
        end: Date,
        side: RepoSide,
        rate: f64,
        margin_ratio: f64,
        repo_key: &str,
    ) -> Result<helixrs::Repo> {
        Ok(self
            .gc_repo
            .repo(
                side,
                MARKET_DATE,
                end,
                RepoRate::Fixed(rate),
                self.bond.clone(),
                RepoAmount::Nominal(NOMINAL),
                PRICE,
                margin_ratio,
            )?
            .financed_on(repo_key))
    }

    fn priced(&self, end: Date, rate: f64, repo_key: &str) -> Result<AnyInstrument> {
        Ok(AnyInstrument::from(self.repo(
            end,
            RepoSide::Repo,
            rate,
            1.0,
            repo_key,
        )?))
    }

    fn template(&self) -> &RepoTemplate {
        let AnyTemplate::Repo(t) = &self.gc_repo else {
            unreachable!("a repo template")
        };
        t
    }
}

// --- 1. Mark the rates curve ---------------------------------------------------
// Repo curves are marked as spreads over the SOFR OIS discount curve, the
// overnight secured rate's own curve.
fn mark_the_rates() -> Result<MarketContext> {
    let rates = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    println!("rates: {:?}", &rates.contents()[..2]);
    Ok(rates)
}

// --- 2. The GC repo curve ---------------------------------------------------------
// The desk quotes GC as simple rates for terms from today. Each pillar of the
// spread curve is that rate less SOFR's own simple rate to the date, so the
// repo discount factor at every quote is exactly 1 / (1 + rate x tau): the
// curve gives back the rates it was marked from.
fn gc_curve(rates: &MarketContext) -> Result<MarketContext> {
    let (discount, _) = rates
        .curve(&"discount(USD)".parse()?)
        .expect("the USD discount curve");
    let quotes: Vec<(Date, f64)> = GC_TERM_RATES.iter().map(|&(d, r)| (d, r)).collect();
    let gc =
        RepoSpread::from_term_rates(&discount.view::<f64>(), &quotes, DayCountFraction::Act360)?;
    let market = rates.clone().with_repo_spread(
        "USGC",
        Curve::RepoSpread(gc.clone()),
        "discount(USD)".parse()?,
    );
    for &(day, rate) in &quotes {
        println!(
            "  GC to {day}: {:.4}%, spread over SOFR {:+.2}bp",
            rate * 100.0,
            gc.spread(day)? * 1e4
        );
        assert!(
            (market.repo_discount("USGC", day)? - 1.0 / (1.0 + rate * accrual(day))).abs() < 1e-14
        );
    }
    assert_eq!(gc.day_count(), DayCountFraction::Act360);
    Ok(market)
}

// --- 3. A special -------------------------------------------------------------------
// A special is marked as a spread under GC, so it moves with GC and the desk
// marks only the specialness. Chained, the spreads add in simple-rate space,
// and the special's discount factor is above GC's: the cash lender earns less.
fn special(market: MarketContext) -> Result<MarketContext> {
    let pillars: Vec<(Date, f64)> = SPECIAL.iter().map(|&(d, s)| (d, s)).collect();
    let spread = RepoSpread::new(MARKET_DATE, &pillars, DayCountFraction::Act360)?;
    let market =
        market.with_repo_spread("UST-2034", Curve::RepoSpread(spread), "repo(USGC)".parse()?);
    let base = market
        .repo_base("UST-2034")
        .map_or_default(ToString::to_string);
    println!("repo(UST-2034) over {base}");
    assert_eq!(base, "repo(USGC)");
    let three = THREE_MONTHS;
    assert!(market.repo_discount("UST-2034", three)? > market.repo_discount("USGC", three)?);
    Ok(market)
}

// --- 4. A term repo --------------------------------------------------------------------
// Three months on the USD GC template: the desk repos out 20 million of the
// note at 101.50, borrowing 20.3 million, at the three-month GC rate. Struck at
// the market's own rate it is worth nothing; the reverse repo is its mirror.
// Its two cashflows are the cash received today and the cash plus interest
// repaid in February.
fn term_repo(desk: &Desk, market: &MarketContext) -> Result<f64> {
    let end = desk.template().end_after(MARKET_DATE, "3M".parse()?);
    assert_eq!(end, THREE_MONTHS);
    let term = desk.priced(end, 0.0381, "USGC")?;
    let reverse =
        AnyInstrument::from(desk.repo(end, RepoSide::ReverseRepo, 0.0381, 1.0, "USGC")?);
    println!(
        "3M repo {:.6}, reverse {:.6}, dates {:?}",
        term.npv(market)?,
        reverse.npv(market)?,
        term.contract_dates()
    );
    assert!(term.npv(market)?.abs() < 1e-6 && reverse.npv(market)? == -term.npv(market)?);
    let table = term.cashflow_records(market)?;
    println!("{table}");
    let (amounts, pvs) = (
        table["amount"].numbers().expect("numbers"),
        table["pv"].numbers().expect("numbers"),
    );
    let cash = NOMINAL * PRICE / 100.0;
    let repaid = cash * (1.0 + 0.0381 * accrual(end));
    assert!((amounts[0] - cash).abs() < 1e-6 && (amounts[1] - repaid).abs() < 1e-6);
    assert!((pvs.iter().sum::<f64>() - term.npv(market)?).abs() < 1e-6);
    // At inception, accrued cash is principal and the opening exchange is due.
    let balance = |mode, include| -> Result<f64> {
        let trade = desk
            .repo(end, RepoSide::ReverseRepo, 0.0381, 1.0, "USGC")?
            .with_valuation(mode, include)?;
        Ok(AnyInstrument::from(trade).npv(market)?)
    };
    let accrued = balance(RepoValuation::Accrual, false)?;
    let secured = balance(RepoValuation::Accrual, true)?;
    assert!((accrued - cash).abs() < 1e-6);
    assert!(
        (balance(RepoValuation::OutstandingCash, false)? - cash - reverse.npv(market)?).abs()
            < 1e-6
    );
    println!("accrued cash {accrued:.2}, less dirty collateral {secured:.2}");
    // An unconfigured trade inherits the book convention. An explicit
    // trade convention still wins, including an explicit net cash choice.
    let book = Book::new()
        .with_repo_valuation(RepoValuation::Accrual)
        .add("inherits", reverse, 1.0);
    assert!((book.npv_on(market)? - accrued).abs() < 1e-6);
    Ok(cash)
}

// --- 5. The haircut and the margin ----------------------------------------------------
// At a 102% margin ratio the lender advances the collateral's value over 1.02,
// a haircut of 1 - 1/1.02. The margin position compares the collateral's
// value now against what the exposure requires: the exposure times the ratio.
// A positive excess means the cash borrower has posted more than it must.
fn haircut_and_margin(desk: &Desk, market: &MarketContext, cash: f64) -> Result<()> {
    let ratio = helixrs::RepoTerms::resolve_margin_ratio(None, Some(0.02))?;
    let two_percent = desk.repo(THREE_MONTHS, RepoSide::Repo, 0.0381, ratio, "USGC")?;
    assert!((two_percent.cash - cash * 0.98).abs() < 1e-6);
    let margined = desk.repo(THREE_MONTHS, RepoSide::Repo, 0.0381, 1.02, "USGC")?;
    let trade = AnyInstrument::from(margined);
    let margin = repo_margin(&trade, market, None)?;
    let call = helixrs::repo_margin_call(
        &trade,
        market,
        Some(PRICE - 1.0),
        helixrs::RepoVariationMargin::default(),
    )?;
    assert!((call.transfer + NOMINAL / 100.0).abs() < 1e-6);
    let replacement =
        helixrs::substitute_repo_collateral(&trade, desk.bond.clone(), NOMINAL * 1.01, None)?;
    let vm = helixrs::RepoVariationMargin {
        balance: call.projected_balance,
        ..Default::default()
    };
    let next = helixrs::repo_margin_call(&replacement, market, Some(PRICE), vm)?;
    assert!((next.transfer - (cash * 0.01 + NOMINAL / 100.0)).abs() < 1e-6);
    println!(
        "exposure {:.2}, collateral {:.2}, required {:.2}, excess {:.2}, haircut {:.6}",
        margin.exposure, margin.collateral_value, margin.required, margin.excess, margin.haircut
    );
    assert!((margin.exposure - cash / 1.02).abs() < 1e-6);
    assert!((margin.haircut - (1.0 - 1.0 / 1.02)).abs() < 1e-12);
    assert!((margin.required - 1.02 * margin.exposure).abs() < 1e-6);
    assert!((margin.excess - (margin.collateral_value - margin.required)).abs() < 1e-6);
    Ok(())
}

// --- 6. A coupon inside the term -------------------------------------------------------
// Six months to May crosses the note's 15 February coupon. In a classic repo
// the cash lender, who holds the bond, passes it straight back to the seller;
// in a buy/sell-back it stays with the buyer and is netted off the repurchase
// price. So the seller's cash leg is worth almost a coupon more in the
// buy/sell-back (the coupon less the interest on it to May); with the
// collateral beside each, the two packages are worth the same to far less.
fn coupon_inside(desk: &Desk, market: &MarketContext) -> Result<()> {
    let may = date(2027, 5, 3);
    let classic = desk.priced(may, 0.0372, "USGC")?;
    let sell_back = desk
        .repo(may, RepoSide::Repo, 0.0372, 1.0, "USGC")?
        .with_coupons(CouponTreatment::BuySellBack);
    let sell_back = AnyInstrument::from(sell_back);
    let coupon = NOMINAL * 0.04 / 2.0;
    let gap = sell_back.npv(market)? - classic.npv(market)?;
    let packages = (
        package_value(&classic, market)?,
        package_value(&sell_back, market)?,
    );
    println!(
        "one coupon {coupon:.2}; cash legs differ by {gap:.2}; packages {:.2} {:.2}",
        packages.0, packages.1
    );
    assert!(0.98 * coupon < gap && gap < coupon);
    assert!((packages.0 - packages.1).abs() < 0.01 * coupon);
    let package_rate = package_par_rate(&sell_back, market)?;
    println!(
        "Buy/sell-back package par rate {:.6}%",
        100.0 * package_rate
    );
    Ok(())
}

// --- 7. Special collateral --------------------------------------------------------------
// Financed against the special issue, the same repo at the GC rate pays more
// interest than that bond's repo market charges: the cash borrower overpays,
// and its position is worth less than nothing. Struck at the special's own
// three-month rate, it is worth nothing again.
fn special_collateral(desk: &Desk, market: &MarketContext) -> Result<()> {
    let three = THREE_MONTHS;
    let special_rate = (1.0 / market.repo_discount("UST-2034", three)? - 1.0) / accrual(three);
    let on_special = desk.priced(three, 0.0381, "UST-2034")?.npv(market)?;
    let at_special = desk.priced(three, special_rate, "UST-2034")?.npv(market)?;
    println!(
        "special 3M rate {:.4}%; at GC {on_special:.2}, at special {at_special:.6}",
        special_rate * 100.0
    );
    assert!(special_rate < 0.0381);
    assert!(on_special < 0.0 && at_special.abs() < 1e-6);
    Ok(())
}

// --- 8. An open repo --------------------------------------------------------------------
// Booked with no far date, either side may end an open repo on a business
// day's notice, so each day it is valued, risked and tabled as the repo that
// ends on the next business day. At the overnight GC rate it is worth nothing,
// exactly as the overnight term repo is.
fn open_repo(desk: &Desk, market: &MarketContext) -> Result<()> {
    let tomorrow = date(2026, 11, 3);
    let booked = desk.repo(tomorrow, RepoSide::Repo, 0.0393, 1.0, "USGC")?;
    let open = AnyInstrument::from(OpenRepo::new(booked, desk.template().calendar.name())?);
    let overnight = desk.priced(tomorrow, 0.0393, "USGC")?;
    let agreed = helixrs::terminate_repo(&open, tomorrow)?;
    assert!((agreed.npv(market)? - overnight.npv(market)?).abs() < 1e-9);
    println!(
        "open {:.6} (dates {:?}), overnight {:.6}",
        open.npv(market)?,
        open.contract_dates(),
        overnight.npv(market)?
    );
    assert!((open.npv(market)? - overnight.npv(market)?).abs() < 1e-9);
    assert!(
        open.contract_dates().iter().all(|(name, _)| *name != "end"),
        "an open repo has no far date"
    );
    Ok(())
}

fn main() -> Result<()> {
    let bond = FixedRateBond::bullet(
        Currency::USD,
        date(2024, 2, 15),
        date(2034, 2, 15),
        0.04,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )?;
    let desk = Desk {
        gc_repo: template("USD-GC-REPO")?,
        bond,
    };
    let rates = mark_the_rates()?;
    let market = gc_curve(&rates)?;
    let market = special(market)?;
    let cash = term_repo(&desk, &market)?;
    haircut_and_margin(&desk, &market, cash)?;
    coupon_inside(&desk, &market)?;
    special_collateral(&desk, &market)?;
    open_repo(&desk, &market)
}
