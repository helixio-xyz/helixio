"""Book trades from FpML confirmations, and value what was booked.

What it is
    Trades reach a risk system as confirmations, and FpML is the XML standard
    those confirmations are written in. Booking from them means reading each
    document as one of its parties: the same swap is a receiver for one bank
    and a payer for the other, under each bank's own trade id. A batch of
    documents should book every trade it can and list the ones it could not,
    not stop at the first bad file.

Convention
    An FpML 5 confirmation: a trade header with one trade id per party, a
    swap of two streams each naming its payer and receiver, and the parties
    identified by LEI (ISO 17442). The swap here is EUR fixed against
    EURIBOR 3M on TARGET: fixed annual 30E/360, floating quarterly ACT/360,
    EURIBOR fixing two TARGET days before each period.

What it shows
    1. the documents, as (label, text) pairs;
    2. read as either party, the swap books once, under that party's trade id;
    3. the two readings are two sides of one trade: on one market their values
       are equal and opposite, and the rows add up to each;
    4. with a counterparty master, the trade discounts under its CSA;
    5. a malformed document is one refusal row, and the good one still books;
    6. a strict read raises instead, and books nothing.

Market
    `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) and `PARTIES` from
    the shared `market` module. The confirmation is written for this example:
    the two banks are fictional, and every identifier and term in it is made
    up.

Run (from examples/python)
    python -m workflows.book_trades_from_fpml
    cargo run -p helixio-examples --example workflows-book_trades_from_fpml
"""

import helixio as hlx
from market import EUR_CLOSE, MARKET_DATE, PARTIES

US_LEI, THEIR_LEI = "HLXDEMO0000000000001", "EXCPTYBANK0000000002"
OUR_ID, THEIR_ID = "HDB-IRS-2026-0417", "ECB-77310"

# --- 1. The documents ----------------------------------------------------------
# A batch is (label, text) pairs; the label names a document in the refusals,
# so a file name is a good one. This confirmation is a four-year EUR swap
# struck on the close, starting forward on 16 December 2026: Helixio Demo
# Bank receives 2.55% fixed and pays EURIBOR 3M on 18 million.
CONFIRMATION = f"""<?xml version="1.0" encoding="utf-8"?>
<!-- Written for the helixio examples. Both parties, every identifier and
     every term in it are fictional. -->
<dataDocument xmlns="http://www.fpml.org/FpML-5/confirmation" fpmlVersion="5-14">
  <trade>
    <tradeHeader>
      <partyTradeIdentifier>
        <partyReference href="party1" />
        <tradeId tradeIdScheme="https://example.com/helixio-demo-bank/trade-id">{OUR_ID}</tradeId>
      </partyTradeIdentifier>
      <partyTradeIdentifier>
        <partyReference href="party2" />
        <tradeId tradeIdScheme="https://example.com/example-counterparty-bank/trade-id">{THEIR_ID}</tradeId>
      </partyTradeIdentifier>
      <tradeDate>2026-11-02</tradeDate>
    </tradeHeader>
    <swap>
      <!-- {PARTIES[0]} pays EURIBOR 3M, quarterly, ACT/360. -->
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
      <!-- {PARTIES[1]} pays 2.55% fixed, annually, 30E/360. -->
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
    <partyId partyIdScheme="http://www.fpml.org/coding-scheme/external/iso17442">{US_LEI}</partyId>
    <partyName>{PARTIES[0]}</partyName>
  </party>
  <party id="party2">
    <partyId partyIdScheme="http://www.fpml.org/coding-scheme/external/iso17442">{THEIR_LEI}</partyId>
    <partyName>{PARTIES[1]}</partyName>
  </party>
</dataDocument>
"""
documents = [("hdb-irs-2026-0417.xml", CONFIRMATION)]

# --- 2. Read it as either party --------------------------------------------------
# The first party in a document is the default reading; `party=` picks one by
# its id or LEI. The trade id follows the party: each bank books the trade
# under its own reference, which is how the two banks' systems tie out.
books = {}
for party in (US_LEI, THEIR_LEI):
    read = hlx.Book.from_fpml(documents, party=party)
    book, refusals = read.book, read.refusals
    books[party] = book
    for trade_id, instrument, quantity in book.trades():
        print(f"as {party}  booked {trade_id}  x{quantity:g}")
    assert len(refusals.to_dict()["source"]) == 0
assert [t[0] for t in books[US_LEI].trades()] == [OUR_ID]
assert [t[0] for t in books[THEIR_LEI].trades()] == [THEIR_ID]
assert [t[0] for t in hlx.Book.from_fpml(documents).book.trades()] == [OUR_ID], "the first party by default"

# --- 3. Two sides of one trade ---------------------------------------------------
# On the EUR close the receiver's value is the payer's with the sign turned,
# and each reading's cashflow rows add up to its own value. The swap starts in
# December, so its first EURIBOR fixing is still a forward: no prints needed.
market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("EUR", EUR_CLOSE)
ours = books[US_LEI].trades()[0][1]
theirs = books[THEIR_LEI].trades()[0][1]
print(f"npv as {PARTIES[0]} {ours.npv(market):,.2f}; as {PARTIES[1]} {theirs.npv(market):,.2f}")
assert abs(ours.npv(market) + theirs.npv(market)) < 1e-6
for instrument in (ours, theirs):
    assert abs(sum(instrument.cashflow_records(market).to_dict()["pv"]) - instrument.npv(market)) < 1e-6

# --- 4. The counterparty's CSA -----------------------------------------------------
# A confirmation says nothing about collateral; the CSA lives in the
# counterparty master. Given one, each trade is booked to discount under its
# counterparty's CSA: here the other bank posts USD cash, so our EUR trade
# discounts on EUR cash flows collateralised in USD.
master = [hlx.Counterparty(THEIR_LEI, "USD-SOFR")]
book = hlx.Book.from_fpml(documents, counterparties=master).book
needs = dict(book.trades()[0][1].market_data_needs())
print(f"under the master it discounts on {needs['discount']}")
assert dict(ours.market_data_needs())["discount"] == "EUR"
assert needs["discount"] == "EUR-CSA-USD"

# --- 5. Refusals, not failures -----------------------------------------------------
# A document that cannot be read becomes one refusal row naming its label and
# the reason; the good documents still book.
batch = [("truncated.xml", "<dataDocument"), *documents]
read = hlx.Book.from_fpml(batch)
book, refusals = read.book, read.refusals
rows = refusals.to_dict()
print(f"booked {len(book.trades())}")
for source, reason in zip(rows["source"], rows["reason"]):
    print(f"refused {source}: {reason}")
assert len(book.trades()) == 1 and rows["source"] == ["truncated.xml"]

# --- 6. A strict read ----------------------------------------------------------
# Where a batch must book whole or not at all, a strict read raises on the
# first refusal and books nothing.
try:
    hlx.Book.from_fpml(batch, strict=True)
except ValueError as refused:
    print(f"strict read raised: {refused}")
else:
    raise AssertionError("a strict read must raise on a malformed document")
