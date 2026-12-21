//! A securities loan: a bond lent for a fee, against securities or cash, in
//! seven steps — the Rust twin of `examples/python/financing/securities_loan.py`,
//! step for step on the same verbs.
//!
//! What it is: in a securities loan the owner of a bond hands it to a borrower
//! for a while and is paid a lending fee for it. The borrower usually needs
//! that very bond: to deliver into a short sale, to cover a failed settlement,
//! or to make a futures delivery. The lender keeps the bond's economics, since
//! coupons are passed back, and earns the fee on top. The borrower posts
//! collateral for the term: other securities, or cash on which the lender pays
//! interest at an agreed "rebate" rate.
//!
//! Convention: the fee is a simple annual rate on the bond's dirty market
//! value, accrued each day on the template's day count (Act/360 for USD) and
//! paid at the end of the loan, or on each interim interest date when the loan
//! pays monthly. Each day's value is the bond's forward dirty price on its
//! financing (repo) curve. Against securities the collateral changes hands and
//! comes back, so the loan is worth its fee. Against cash the loan is also a
//! repo: the lender of the bond is the borrower of the cash, at the rebate. A
//! rebate below the general-collateral (GC) repo rate is how a cash loan
//! charges for a bond in demand.
//!
//! What it shows: 1. the rates curve; 2. the GC repo curve fitted to term
//! rates; 3. a bond lent for a fee, lender and borrower; 4. the fee rebuilt by
//! hand, day by day; 5. the fee paid monthly, worth more for being paid
//! sooner; 6. a loan against cash, the repo at the rebate plus the fee;
//! 7. rate and repo risk, against securities and against cash.
//!
//! Limitations: the fee accrues on the bond's forward value on the curves, not
//! on a daily re-marked screen price; the loan has a far date (no open loan);
//! a loan is classic and in one currency.
//!
//! Market: `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared market in
//! `src/lib.rs`. The term repo rates, the bond, the fee, the rebate and the
//! loan's terms are made-up data for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example financing-securities_loan

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::Currency;
use helixrs::Result;
use helixrs::statics::templates::repo::RepoTemplate;
use helixrs::trading::presets::{DV01, REPO01};
use helixrs::{
    AnyInstrument, AnyTemplate, Book, Curve, DayCountFraction, FixedRateBond, Frequency, LoanSide,
    MarketContext, PriceBasis, Repo, RepoAmount, RepoRate, RepoSide, RepoSpread, forward_price,
    report_records, template,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record. USD GC term repo rates,
// simple Act/360 from today; the bond lent, a 4% note maturing February 2034,
// booked at a dirty price of 101.50; a lending fee of 40bp a year; a rebate of
// 3% on cash collateral; and the two month-ends of a loan that pays monthly.
const GC_TERM_RATES: [(Date, f64); 4] = [
    (date(2026, 11, 3), 0.0393),
    (date(2026, 12, 2), 0.0389),
    (date(2027, 2, 2), 0.0381),
    (date(2027, 5, 3), 0.0372),
];
const NOMINAL: f64 = 20_000_000.0;
const PRICE: f64 = 101.50;
const FEE: f64 = 0.0040;
const REBATE: f64 = 0.0300;
const THREE_MONTHS: Date = date(2027, 2, 2);
const MONTHLY: [Date; 2] = [date(2026, 12, 2), date(2027, 1, 4)];

/// The template and the note, which every loan here shares.
struct Desk {
    gc_repo: AnyTemplate,
    bond: FixedRateBond,
}

impl Desk {
    fn template(&self) -> &RepoTemplate {
        let AnyTemplate::Repo(t) = &self.gc_repo else {
            unreachable!("a repo template")
        };
        t
    }

    /// The three-month repo of the note on the GC template, financed on GC.
    fn repo(&self, side: RepoSide, rate: f64) -> Result<Repo> {
        let end = self.template().end_after(MARKET_DATE, "3M".parse()?);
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
                1.0,
            )?
            .financed_on("USGC"))
    }

    /// A three-month loan of the note: the repo that lends it, at the rebate
    /// against cash, paying on `interest_dates`, for the fee.
    fn loan(
        &self,
        side: LoanSide,
        rebate: Option<f64>,
        interest_dates: &[Date],
    ) -> Result<AnyInstrument> {
        let end = self.template().end_after(MARKET_DATE, "3M".parse()?);
        let mut loan = self
            .gc_repo
            .securities_loan(
                side,
                MARKET_DATE,
                end,
                self.bond.clone(),
                NOMINAL,
                PRICE,
                FEE,
                rebate,
                1.0,
            )?
            .financed_on("USGC");
        if !interest_dates.is_empty() {
            loan = loan.with_interest_dates(interest_dates.to_vec())?;
        }
        Ok(AnyInstrument::from(loan))
    }
}

// --- 1. Mark the rates curve ---------------------------------------------------
// The fee is discounted on the SOFR OIS curve, and the repo curve the bond is
// financed on is marked as a spread over it.
fn mark_the_rates() -> Result<MarketContext> {
    let rates = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    println!("rates: {:?}", &rates.contents()[..2]);
    Ok(rates)
}

// --- 2. The GC repo curve ---------------------------------------------------------
// The desk quotes GC as simple rates for terms from today, and the spread curve
// is fitted to give them back exactly. A securities loan reads this curve
// twice: to carry the bond's value forward day by day, and, against cash, to
// value the cash leg.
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
        let tau = f64::from((day - MARKET_DATE).get_days()) / 360.0;
        println!(
            "  GC to {day}: {:.4}%, spread over SOFR {:+.2}bp",
            rate * 100.0,
            gc.spread(day)? * 1e4
        );
        assert!((market.repo_discount("USGC", day)? - 1.0 / (1.0 + rate * tau)).abs() < 1e-14);
    }
    Ok(market)
}

// --- 3. Lend the bond for a fee ---------------------------------------------------
// Three months on the USD GC template: 20 million of the note lent at 40bp a
// year, against other securities. The collateral comes back as it went, so the
// loan is worth its fee: positive to the lender, who earns it, and exactly the
// opposite to the borrower, who pays it.
fn lend_for_a_fee(desk: &Desk, market: &MarketContext) -> Result<AnyInstrument> {
    let lent = desk.loan(LoanSide::Lend, None, &[])?;
    let borrowed = desk.loan(LoanSide::Borrow, None, &[])?;
    println!(
        "{}: lender {:.2}, borrower {:.2}",
        lent.product_name(),
        lent.npv(market)?,
        borrowed.npv(market)?
    );
    println!("dates {:?}", lent.contract_dates());
    assert_eq!(lent.product_name(), "SecuritiesLoan");
    let mut changed = lent.clone();
    if let AnyInstrument::SecuritiesLoan(loan) = &mut changed {
        loan.fee_discounting = helixrs::FundingDiscounting::Repo;
    }
    assert!(changed.npv(market)? > 0.0);
    if let AnyInstrument::SecuritiesLoan(loan) = &mut changed {
        loan.fee_valuation = helixrs::FundingValuation::Accrual;
    }
    assert_eq!(changed.npv(market)?, 0.0);
    assert!(lent.npv(market)? > 0.0 && borrowed.npv(market)? == -lent.npv(market)?);
    assert!(lent.contract_dates().contains(&("end", THREE_MONTHS)));
    Ok(lent)
}

// --- 4. The fee rebuilt by hand ---------------------------------------------------
// Each day of the loan earns fee x 1/360 on the bond's dirty value that day:
// its value today on the SOFR curve, carried forward at the GC repo rate. The
// days add up to one payment at the end, discounted back on the SOFR curve.
// The value grows through the term (it accrues coupon faster than it costs to
// finance), so the fee is a little more than the rule of thumb of fee x value
// today x days/360.
fn fee_by_hand(desk: &Desk, market: &MarketContext, lent: &AnyInstrument) -> Result<(f64, f64)> {
    let end = THREE_MONTHS;
    let days: Vec<Date> = MARKET_DATE
        .series(jiff::Span::new().days(1))
        .take_while(|d| *d < end)
        .collect();
    let values = days
        .iter()
        .map(|&day| forward_price(&desk.bond, market, day, PriceBasis::Dirty, Some("USGC")))
        .collect::<std::result::Result<Vec<f64>, _>>()?;
    let usd = Currency::USD;
    let df = market.discount_factor(usd, usd, end)?;
    let count = f64::from(u32::try_from(days.len()).expect("a count of days"));
    let by_hand = FEE * NOMINAL / 100.0 * values.iter().map(|v| v / 360.0).sum::<f64>() * df;
    let thumb = FEE * NOMINAL * values[0] / 100.0 * count / 360.0 * df;
    println!(
        "{} days; dirty value {:.6} today, {:.6} on the last day; df {df:.8}",
        days.len(),
        values[0],
        values[values.len() - 1]
    );
    println!(
        "fee by hand {by_hand:.4}, the loan {:.4}, rule of thumb {thumb:.2}",
        lent.npv(market)?
    );
    assert!((by_hand - lent.npv(market)?).abs() < 1e-6);
    assert!(thumb < by_hand && by_hand < 1.01 * thumb);
    Ok((count, df))
}

// --- 5. A fee paid monthly --------------------------------------------------------
// Most loans bill the fee each month. Stated as interest dates, each period's
// accrual is paid at its own end rather than held to February: the same fee,
// received sooner, so it is worth slightly more to the lender. One payment's
// worth of money moves about a month or two earlier, which is small.
fn paid_monthly(desk: &Desk, market: &MarketContext, lent: &AnyInstrument) -> Result<()> {
    let trade = desk.loan(LoanSide::Lend, None, &MONTHLY)?;
    let monthly = trade.npv(market)?;
    let rows = trade.cashflow_records(market)?;
    let fees = rows["pv"].numbers().expect("fee values");
    assert_eq!(fees.len(), MONTHLY.len() + 1);
    assert!((fees.iter().sum::<f64>() - monthly).abs() < 1e-6);
    let at_end = lent.npv(market)?;
    let sooner = monthly - at_end;
    println!("paid monthly {monthly:.2}, at the end {at_end:.2}, sooner is worth {sooner:.2}");
    assert!(0.0 < sooner && sooner < 0.01 * at_end);
    Ok(())
}

// --- 6. A loan against cash -------------------------------------------------------
// Against cash the borrower of the bond hands over 20.3 million and is paid
// the rebate on it. To the lender of the bond that is a repo: cash borrowed
// against the note at 3%, when the market charges 3.81% for three months. So
// the loan against cash is worth the repo at the rebate plus the fee, and the
// cheap cash is worth more than the fee itself: a low rebate is the usual way
// to charge for a bond in demand.
fn against_cash(
    desk: &Desk,
    market: &MarketContext,
    lent: &AnyInstrument,
) -> Result<AnyInstrument> {
    let against_cash = desk.loan(LoanSide::Lend, Some(REBATE), &[])?;
    let repo = AnyInstrument::from(desk.repo(RepoSide::Repo, REBATE)?);
    let (cash, repo, fee) = (
        against_cash.npv(market)?,
        repo.npv(market)?,
        lent.npv(market)?,
    );
    println!("against cash {cash:.2} = repo at the rebate {repo:.2} + fee {fee:.2}");
    assert!((cash - (repo + fee)).abs() < 1e-6);
    assert!(repo > fee);
    let borrowed = desk.loan(LoanSide::Borrow, Some(REBATE), &[])?;
    assert!(cash > 0.0 && borrowed.npv(market)? == -cash);
    Ok(against_cash)
}

// --- 7. Risk ----------------------------------------------------------------------
// Against securities the lender holds only a fee on the bond's value: higher
// rates lower that value and the fee with it (a small negative DV01), and a
// higher repo rate carries the value forward faster (a tiny positive REPO01).
// Against cash the lender has borrowed 20.3 million at a fixed rate, so a 1bp
// rise in the repo rate is worth about cash x days/360 x 1bp, discounted.
fn risk(
    market: &MarketContext,
    lent: AnyInstrument,
    against_cash: AnyInstrument,
    (count, df): (f64, f64),
) -> Result<()> {
    let mut risks = Vec::new();
    for (name, trade) in [("against securities", lent), ("against cash", against_cash)] {
        let book = Book::new()
            .add("LOAN", trade, 1.0)
            .attach_market(market.clone());
        let report = report_records(&book.report(&[DV01, REPO01], MARKET_DATE)?);
        let (measures, values) = (
            report["measure"].text().expect("text"),
            report["value"].numbers().expect("numbers"),
        );
        let read = |measure: &str| {
            (0..report.len())
                .find(|&i| measures[i] == measure)
                .map(|i| values[i])
                .expect("a row")
        };
        let (dv01, repo01) = (read("DV01"), read("REPO01"));
        println!("{name}: DV01 {dv01:.2}, REPO01 {repo01:.2}");
        risks.push((dv01, repo01));
    }
    let cash_01 = NOMINAL * PRICE / 100.0 * count / 360.0 * 1e-4 * df;
    println!("cash x days/360 x 1bp x df = {cash_01:.2}");
    assert!(risks[0].0 < 0.0 && 0.0 < risks[0].1);
    assert!(risks[0].1.abs() < 0.01 * risks[1].1);
    assert!((risks[1].1 - cash_01).abs() < 0.02 * cash_01);
    Ok(())
}

// --- 8. Cross a coupon date with noncash collateral ---
fn coupon_crossing(desk: &Desk, market: &MarketContext) -> Result<()> {
    let end = desk.template().end_after(MARKET_DATE, "4M".parse()?);
    let loan = desk
        .gc_repo
        .securities_loan(
            LoanSide::Lend,
            MARKET_DATE,
            end,
            desk.bond.clone(),
            NOMINAL,
            PRICE,
            FEE,
            None,
            1.0,
        )?
        .financed_on("USGC");
    let instrument = AnyInstrument::from(loan);
    let rows = instrument.cashflow_records(market)?;
    let kinds = rows["kind"].text().unwrap();
    assert_eq!(kinds, ["ManufacturedCoupon", "Fee"]);
    let coupon = rows["amount"].numbers().unwrap()[0];
    assert!((coupon - NOMINAL * 0.02).abs() < 1e-6);
    let fee = rows["pv"].numbers().unwrap()[1];
    assert!((fee - instrument.npv(market)?).abs() < 1e-6);
    println!("manufactured coupon {coupon:.2}, fee PV {fee:.2}");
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
    let lent = lend_for_a_fee(&desk, &market)?;
    let scale = fee_by_hand(&desk, &market, &lent)?;
    paid_monthly(&desk, &market, &lent)?;
    let against_cash = against_cash(&desk, &market, &lent)?;
    risk(&market, lent, against_cash, scale)?;
    coupon_crossing(&desk, &market)
}
