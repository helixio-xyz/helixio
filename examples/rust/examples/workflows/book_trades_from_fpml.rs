//! Book trades from FpML confirmations, and value what was booked — the Rust
//! twin of `examples/python/workflows/book_trades_from_fpml.py`, step for step
//! on the same verbs.
//!
//! What it is: trades reach a risk system as confirmations, and FpML is the XML
//! standard those confirmations are written in. Booking from them means reading
//! each document as one of its parties: the same swap is a receiver for one bank
//! and a payer for the other, under each bank's own trade id. A batch of
//! documents should book every trade it can and list the ones it could not, not
//! stop at the first bad file.
//!
//! Convention: an FpML 5 confirmation: a trade header with one trade id per
//! party, a swap of two streams each naming its payer and receiver, and the
//! parties identified by LEI (ISO 17442). The swap here is EUR fixed against
//! EURIBOR 3M on TARGET: fixed annual 30E/360, floating quarterly ACT/360,
//! EURIBOR fixing two TARGET days before each period.
//!
//! What it shows:
//!   1. the documents, as (label, text) pairs;
//!   2. read as either party, the swap books once, under that party's trade id;
//!   3. the two readings are two sides of one trade: on one market their values
//!      are equal and opposite, and the rows add up to each;
//!   4. with a counterparty master, the trade discounts under its CSA;
//!   5. a malformed document is one refusal row, and the good one still books;
//!   6. a strict read fails instead, and books nothing.
//!
//! Market: `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) and `PARTIES`
//! from the shared market in `src/lib.rs`. The confirmation is written for this
//! example: the two banks are fictional, and every identifier and term in it is
//! made up.
//!
//! Run:  cargo run -p helixio-examples --example workflows-book_trades_from_fpml

use helixio_examples::{EUR_CLOSE, MARKET_DATE, PARTIES, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, Book, Counterparties, Counterparty, CsaSpec, Currency, MarketContext,
    PartySelector, ReadOptions, market_data_needs,
};

const US_LEI: &str = "HLXDEMO0000000000001";
const THEIR_LEI: &str = "EXCPTYBANK0000000002";
const OUR_ID: &str = "HDB-IRS-2026-0417";
const THEIR_ID: &str = "ECB-77310";

/// The trade ids a reading of `documents` as `party` books.
fn ids(documents: &[(&str, &str)], party: PartySelector) -> Vec<String> {
    let options = ReadOptions {
        party,
        ..ReadOptions::default()
    };
    Book::from_fpml(documents, &options, None)
        .book
        .trades()
        .iter()
        .map(|t| t.id.clone())
        .collect()
}

/// The curve a trade discounts on, as its market-data needs name it.
fn discount_key(instrument: &AnyInstrument) -> Result<String> {
    let needs = market_data_needs(instrument)?.needs();
    Ok(needs
        .into_iter()
        .find(|(role, _)| role == "discount")
        .expect("a discount curve")
        .1)
}

// --- 1. The documents ----------------------------------------------------------
// A batch is (label, text) pairs; the label names a document in the refusals,
// so a file name is a good one. This confirmation is a four-year EUR swap
// struck on the close, starting forward on 16 December 2026: Helixio Demo
// Bank receives 2.55% fixed and pays EURIBOR 3M on 18 million.
const CONFIRMATION: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<!-- Written for the helixio examples. Both parties, every identifier and
     every term in it are fictional. -->
<dataDocument xmlns="http://www.fpml.org/FpML-5/confirmation" fpmlVersion="5-14">
  <trade>
    <tradeHeader>
      <partyTradeIdentifier>
        <partyReference href="party1" />
        <tradeId tradeIdScheme="https://example.com/helixio-demo-bank/trade-id">HDB-IRS-2026-0417</tradeId>
      </partyTradeIdentifier>
      <partyTradeIdentifier>
        <partyReference href="party2" />
        <tradeId tradeIdScheme="https://example.com/example-counterparty-bank/trade-id">ECB-77310</tradeId>
      </partyTradeIdentifier>
      <tradeDate>2026-11-02</tradeDate>
    </tradeHeader>
    <swap>
      <!-- Helixio Demo Bank pays EURIBOR 3M, quarterly, ACT/360. -->
      <swapStream>
        <payerPartyReference href="party1" />
        <receiverPartyReference href="party2" />
        <calculationPeriodDates id="floatPeriods">
          <effectiveDate>
            <unadjustedDate>2026-12-16</unadjustedDate>
            <dateAdjustments><businessDayConvention>NONE</businessDayConvention></dateAdjustments>
          </effectiveDate>
          <terminationDate>
            <unadjustedDate>2030-12-16</unadjustedDate>
            <dateAdjustments>
              <businessDayConvention>MODFOLLOWING</businessDayConvention>
              <businessCenters id="target"><businessCenter>EUTA</businessCenter></businessCenters>
            </dateAdjustments>
          </terminationDate>
          <calculationPeriodDatesAdjustments>
            <businessDayConvention>MODFOLLOWING</businessDayConvention>
            <businessCentersReference href="target" />
          </calculationPeriodDatesAdjustments>
          <calculationPeriodFrequency>
            <periodMultiplier>3</periodMultiplier><period>M</period><rollConvention>16</rollConvention>
          </calculationPeriodFrequency>
        </calculationPeriodDates>
        <paymentDates>
          <calculationPeriodDatesReference href="floatPeriods" />
          <paymentFrequency><periodMultiplier>3</periodMultiplier><period>M</period></paymentFrequency>
          <payRelativeTo>CalculationPeriodEndDate</payRelativeTo>
          <paymentDatesAdjustments>
            <businessDayConvention>MODFOLLOWING</businessDayConvention>
            <businessCentersReference href="target" />
          </paymentDatesAdjustments>
        </paymentDates>
        <resetDates id="floatResets">
          <calculationPeriodDatesReference href="floatPeriods" />
          <resetRelativeTo>CalculationPeriodStartDate</resetRelativeTo>
          <fixingDates>
            <periodMultiplier>-2</periodMultiplier><period>D</period><dayType>Business</dayType>
            <businessDayConvention>NONE</businessDayConvention>
            <businessCentersReference href="target" />
            <dateRelativeTo href="floatResets" />
          </fixingDates>
          <resetFrequency><periodMultiplier>3</periodMultiplier><period>M</period></resetFrequency>
          <resetDatesAdjustments>
            <businessDayConvention>MODFOLLOWING</businessDayConvention>
            <businessCentersReference href="target" />
          </resetDatesAdjustments>
        </resetDates>
        <calculationPeriodAmount>
          <calculation>
            <notionalSchedule>
              <notionalStepSchedule>
                <initialValue>18000000.00</initialValue>
                <currency currencyScheme="http://www.fpml.org/coding-scheme/external/iso4217">EUR</currency>
              </notionalStepSchedule>
            </notionalSchedule>
            <floatingRateCalculation>
              <floatingRateIndex>EUR-EURIBOR-Reuters</floatingRateIndex>
              <indexTenor><periodMultiplier>3</periodMultiplier><period>M</period></indexTenor>
            </floatingRateCalculation>
            <dayCountFraction>ACT/360</dayCountFraction>
          </calculation>
        </calculationPeriodAmount>
      </swapStream>
      <!-- Example Counterparty Bank pays 2.55% fixed, annually, 30E/360. -->
      <swapStream>
        <payerPartyReference href="party2" />
        <receiverPartyReference href="party1" />
        <calculationPeriodDates id="fixedPeriods">
          <effectiveDate>
            <unadjustedDate>2026-12-16</unadjustedDate>
            <dateAdjustments><businessDayConvention>NONE</businessDayConvention></dateAdjustments>
          </effectiveDate>
          <terminationDate>
            <unadjustedDate>2030-12-16</unadjustedDate>
            <dateAdjustments>
              <businessDayConvention>MODFOLLOWING</businessDayConvention>
              <businessCentersReference href="target" />
            </dateAdjustments>
          </terminationDate>
          <calculationPeriodDatesAdjustments>
            <businessDayConvention>MODFOLLOWING</businessDayConvention>
            <businessCentersReference href="target" />
          </calculationPeriodDatesAdjustments>
          <calculationPeriodFrequency>
            <periodMultiplier>1</periodMultiplier><period>Y</period><rollConvention>16</rollConvention>
          </calculationPeriodFrequency>
        </calculationPeriodDates>
        <paymentDates>
          <calculationPeriodDatesReference href="fixedPeriods" />
          <paymentFrequency><periodMultiplier>1</periodMultiplier><period>Y</period></paymentFrequency>
          <payRelativeTo>CalculationPeriodEndDate</payRelativeTo>
          <paymentDatesAdjustments>
            <businessDayConvention>MODFOLLOWING</businessDayConvention>
            <businessCentersReference href="target" />
          </paymentDatesAdjustments>
        </paymentDates>
        <calculationPeriodAmount>
          <calculation>
            <notionalSchedule>
              <notionalStepSchedule>
                <initialValue>18000000.00</initialValue>
                <currency currencyScheme="http://www.fpml.org/coding-scheme/external/iso4217">EUR</currency>
              </notionalStepSchedule>
            </notionalSchedule>
            <fixedRateSchedule><initialValue>0.0255</initialValue></fixedRateSchedule>
            <dayCountFraction>30E/360</dayCountFraction>
          </calculation>
        </calculationPeriodAmount>
      </swapStream>
    </swap>
  </trade>
  <party id="party1">
    <partyId partyIdScheme="http://www.fpml.org/coding-scheme/external/iso17442">HLXDEMO0000000000001</partyId>
    <partyName>Helixio Demo Bank</partyName>
  </party>
  <party id="party2">
    <partyId partyIdScheme="http://www.fpml.org/coding-scheme/external/iso17442">EXCPTYBANK0000000002</partyId>
    <partyName>Example Counterparty Bank</partyName>
  </party>
</dataDocument>
"#;

// --- 2. Read it as either party --------------------------------------------------
// The first party in a document is the default reading; `party=` picks one by
// its id or LEI. The trade id follows the party: each bank books the trade
// under its own reference, which is how the two banks' systems tie out.
fn read_as_either_party(documents: &[(&str, &str)]) -> (AnyInstrument, AnyInstrument) {
    let mut readings = Vec::new();
    for party in [US_LEI, THEIR_LEI] {
        let options = ReadOptions {
            party: PartySelector::Id(party.to_owned()),
            ..ReadOptions::default()
        };
        let read = Book::from_fpml(documents, &options, None);
        for trade in read.book.trades() {
            println!("as {party}  booked {}  x{}", trade.id, trade.quantity);
        }
        assert!(read.refusals.is_empty());
        readings.push(read.book.trades()[0].instrument.as_ref().clone());
    }
    assert_eq!(
        ids(documents, PartySelector::Id(US_LEI.to_owned())),
        [OUR_ID]
    );
    assert_eq!(
        ids(documents, PartySelector::Id(THEIR_LEI.to_owned())),
        [THEIR_ID]
    );
    assert_eq!(
        ids(documents, PartySelector::First),
        [OUR_ID],
        "the first party by default"
    );
    let theirs = readings.pop().expect("two readings");
    (readings.pop().expect("two readings"), theirs)
}

// --- 3. Two sides of one trade ---------------------------------------------------
// On the EUR close the receiver's value is the payer's with the sign turned,
// and each reading's cashflow rows add up to its own value. The swap starts in
// December, so its first EURIBOR fixing is still a forward: no prints needed.
fn two_sides(ours: &AnyInstrument, theirs: &AnyInstrument) -> Result<()> {
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?;
    let (our_npv, their_npv) = (ours.npv(&market)?, theirs.npv(&market)?);
    println!(
        "npv as {} {our_npv:.2}; as {} {their_npv:.2}",
        PARTIES[0], PARTIES[1]
    );
    assert!((our_npv + their_npv).abs() < 1e-6);
    for instrument in [ours, theirs] {
        let rows = instrument.cashflow_records(&market)?;
        let total: f64 = rows["pv"].numbers().expect("numbers").iter().sum();
        assert!((total - instrument.npv(&market)?).abs() < 1e-6);
    }
    Ok(())
}

// --- 4. The counterparty's CSA -----------------------------------------------------
// A confirmation says nothing about collateral; the CSA lives in the
// counterparty master. Given one, each trade is booked to discount under its
// counterparty's CSA: here the other bank posts USD cash, so our EUR trade
// discounts on EUR cash flows collateralised in USD.
fn counterparty_csa(documents: &[(&str, &str)], ours: &AnyInstrument) -> Result<()> {
    let master = Counterparties::new().with(Counterparty::new(THEIR_LEI, CsaSpec::new("USD-SOFR")));
    let options = ReadOptions {
        counterparties: Some(&master),
        ..ReadOptions::default()
    };
    let read = Book::from_fpml(documents, &options, None);
    let discount = discount_key(&read.book.trades()[0].instrument)?;
    println!("under the master it discounts on {discount}");
    assert_eq!(discount_key(ours)?, "EUR");
    assert_eq!(discount, "EUR-CSA-USD");
    Ok(())
}

// --- 5. Refusals, not failures -----------------------------------------------------
// A document that cannot be read becomes one refusal row naming its label and
// the reason; the good documents still book.
fn refusals(batch: &[(&str, &str)]) {
    let read = Book::from_fpml(batch, &ReadOptions::default(), None);
    println!("booked {}", read.book.trades().len());
    for refusal in &read.refusals {
        println!("refused {}: {}", refusal.source, refusal.error);
    }
    assert_eq!(read.book.trades().len(), 1);
    assert_eq!(read.refusals.len(), 1);
    assert_eq!(read.refusals[0].source, "truncated.xml");
}

// --- 6. A strict read ----------------------------------------------------------
// Where a batch must book whole or not at all, a strict read raises on the
// first refusal and books nothing.
fn strict_read(batch: &[(&str, &str)]) {
    match Book::from_fpml_strict(batch, &ReadOptions::default(), None) {
        Err(refused) => println!("strict read raised: {refused}"),
        Ok(_) => panic!("a strict read must fail on a malformed document"),
    }
}

fn main() -> Result<()> {
    assert!(PARTIES.iter().all(|party| CONFIRMATION.contains(party)));
    let documents = [("hdb-irs-2026-0417.xml", CONFIRMATION)];
    let (ours, theirs) = read_as_either_party(&documents);
    two_sides(&ours, &theirs)?;
    counterparty_csa(&documents, &ours)?;
    let batch = [("truncated.xml", "<dataDocument"), documents[0]];
    refusals(&batch);
    strict_read(&batch);
    Ok(())
}
