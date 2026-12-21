# gen-calendars

Generates the jurisdiction holiday tables in
`crates/helixrs/src/statics/calendars/data/` from **QuantLib Python** and, for
the centres QuantLib carries no calendar for, the **`holidays` Python package**,
keyed by FpML business-center code (bare) or a qualified `BASE.SUFFIX` market
code. Three calendars are built by a published rule. The tables are shipped
data; this tool and this file are their lineage.

## Run

```bash
uv venv --python 3.12 --seed .venv-extract
.venv-extract/bin/pip install QuantLib==1.43 holidays==0.106
.venv-extract/bin/python tools/gen-calendars/extract_holidays.py
```

This regenerates, in place, over the horizon **2000–2198 inclusive** (the last full year QuantLib, whose dates end on 31 December 2199, can classify for every calendar), one
`data/<code>.rs` per calendar (dots in qualified codes become underscores in the
file/module name), plus two index modules:

- `data.rs` — `pub mod <code>;` per calendar
- `data/registry.rs` — `CODES: &[(canonical_code, NAME, &HOLIDAYS, WEEKMASK)]`, the
  single generated code→table map the Rust resolver reads; `NAME` is the
  module title after its code, what `registered_calendars` lists.

The output is deterministic: re-running on the same QuantLib and `holidays`
versions produces byte-identical files. After regenerating, run
`cargo test -p helixrs` and commit.

## Provenance

The committed tables were generated with QuantLib Python **1.43** and
`holidays` **0.106**; the `Run` section pins both. Re-running on those versions
reproduces every table byte for byte.

## Why a generator

The runtime calendars are data-driven: each calendar is a precomputed set of
holiday dates plus a weekend mask. QuantLib is the authoritative source of the
underlying rules (Easter/Computus, nth-weekday, observed-holiday shifting,
one-off special closures). This tool queries it once and emits Rust modules of
dates, named per FpML. Each table's source is recorded in this file.

## Identity: bare FpML codes + qualified market codes

A **bare** code is the FpML `businessCenterScheme` code for a jurisdiction's
geographic settlement calendar. FpML is purely geographic and cannot express
market/exchange calendars (NYSE, SOFR, LME, Xetra, …); those use a **qualified**
`BASE.SUFFIX` code, where `BASE` is the FpML code and `SUFFIX` is a
**helixio-defined market qualifier — not part of FpML**. Codes are upper-case
canonical; `FromStr`/lookup parse case-insensitively.

### Bare jurisdiction codes → QuantLib calendar

| FpML | City / center | QuantLib |
|------|---------------|----------|
| EUTA | TARGET (euro) | `TARGET()` |
| GBLO | London | `UnitedKingdom(Settlement)` |
| USNY | New York | `UnitedStates(Settlement)` |
| DEFR | Frankfurt | `Germany(Settlement)` |
| JPTO | Tokyo | `Japan()` |
| CHZU | Zurich | `Switzerland()` |
| AUSY | Sydney | `Australia()` |
| CATO | Toronto | `Canada(Settlement)` |
| FRPA | Paris | `France()` |
| SGSI | Singapore | `Singapore()` |
| HKHK | Hong Kong | `HongKong()` |
| KRSE | Seoul | `SouthKorea(Settlement)` |
| BRBD | Brazil business day | `Brazil(Settlement)` |
| BRSP | São Paulo (B3) | `Brazil(Exchange)` |
| CNSH | Shanghai | `China(SSE)` |
| MXMC | Mexico City | `Mexico()` |
| INMU | Mumbai | `India()` |
| NZAU | Auckland | `NewZealand(Auckland)` |
| NZWE | Wellington | `NewZealand(Wellington)` |
| ZAJO | Johannesburg | `SouthAfrica()` |
| SEST | Stockholm | `Sweden()` |
| NOOS | Oslo | `Norway()` |
| DKCO | Copenhagen | `Denmark()` |
| CZPR | Prague | `CzechRepublic()` |
| HUBU | Budapest | `Hungary()` |
| PLWA | Warsaw | `Poland(Settlement)` |
| THBA | Bangkok | `Thailand()` |
| ARBA | Buenos Aires | `Argentina()` |
| ATVI | Vienna | `Austria(Settlement)` |
| BWGA | Gaborone | `Botswana()` |
| CLSA | Santiago | `Chile()` |
| FIHE | Helsinki | `Finland()` |
| ISRE | Reykjavik | `Iceland()` |
| IDJA | Jakarta | `Indonesia()` |
| ILTA | Tel Aviv | `Israel(Settlement)` |
| ITMI | Milan | `Italy(Settlement)` |
| ROBU | Bucharest | `Romania()` |
| SARI | Riyadh | `SaudiArabia()` |
| SKBR | Bratislava | `Slovakia()` |
| TWTA | Taipei | `Taiwan()` |
| TRIS | Istanbul | `Turkey()` |
| UAKI | Kiev | `Ukraine()` |

Financial-capital tie-breaks (chosen over other FpML city codes): CHZU (vs
CHBA/CHGE), ITMI (vs ITRO/ITTU), TRIS (vs TRAN), SARI (vs SAJE), ILTA (vs ILJE),
INMU (vs INND), CNSH (vs CNBE). Brazil uses FpML's own
settlement/exchange split (BRBD/BRSP). FRPA uses QuantLib's default `France()`
(the `France.Settlement` variant is a degenerate single-holiday ISDA calendar).

### Qualified market codes → QuantLib calendar (suffix is helixio-defined)

| Code | Market | QuantLib |
|------|--------|----------|
| USNY.NYSE | New York Stock Exchange | `UnitedStates(NYSE)` |
| USNY.SOFR | SOFR fixing | `UnitedStates(SOFR)` |
| USNY.FED | Federal Reserve wire | `UnitedStates(FederalReserve)` |
| USNY.GOVBOND | US government bond | `UnitedStates(GovernmentBond)` |
| USNY.NERC | NERC off-peak | `UnitedStates(NERC)` |
| GBLO.LME | London Metal Exchange | `UnitedKingdom(Metals)` |
| DEFR.XETRA | Xetra | `Germany(Xetra)` |
| DEFR.EUREX | Eurex | `Germany(Eurex)` |
| CATO.TSX | Toronto Stock Exchange | `Canada(TSX)` |
| KRSE.KRX | Korea Exchange | `SouthKorea(KRX)` |
| PLWA.WSE | Warsaw Stock Exchange | `Poland(WSE)` |
| CNSH.IB | China interbank | `China(IB)` |

`nyse` is a parse-only alias of `USNY.NYSE`.

## Spliced centres: QuantLib history, second source after (`SPLICES`)

QuantLib computes Easter and fixed dates by rule but lists lunar and Islamic
holidays year by year, and those lists stop early. Past the stop a table would
keep only its fixed-date holidays, so these centres take QuantLib's dates
through the year before the splice year (history unchanged byte for byte) and
the `holidays` package from it through **2100**. Where the package has a market
calendar it is used; it matches QuantLib exactly over the years both populate.
The generator stops if the two weekends disagree.

| Code | Second source | From |
|------|---------------|------|
| HKHK | `XHKG` | 2026 |
| CNSH, CNSH.IB | `XSHG` | 2027 |
| SGSI | `XSES` | 2027 |
| TWTA | `XTAI` | 2027 |
| INMU | `XNSE` | 2027 |
| IDJA | `ID` public | 2015 |
| SARI | `SA` public | 2023 |
| TRIS | `XIST` | 2035 |
| KRSE | `KR` public + bank | 2051 |
| KRSE.KRX | `XKRX` | 2051 |

Known limits:
- The package estimates Islamic dates through 2077 and Indian lunar festivals
  through 2035, so INMU is complete through 2035, and the Islamic-calendar
  centres through 2077.
- ILTA is not spliced: the package's Israel list lacks the exchange's eve
  closures. QuantLib lists Tel Aviv through 2050; from 2051 the table is
  continued by rule from the Hebrew calendar (`hebrew.py`, pure Python, which
  reproduces QuantLib's own 2000-2050 list but for two of its entries it
  documents) through 2198 like the other QuantLib centres.
- `crates/helixrs/tests/calendar_tables.rs::no_holiday_table_collapses` fails
  any table whose yearly count drops below 35% of its 2022-2026 high within
  those limits.

## Second source: the `holidays` package (centres QuantLib lacks)

The non-deliverable forward valuation centres of the EMTA template terms that
QuantLib has no calendar for are generated from the `holidays` package
(`HOLIDAYS_CENTERS`). The package classifies years only through **2100**, so
these tables end there; from 2101 the shipped grid keeps only their weekend
mask. Each centre takes the package's weekend for its country and its `public`
category (Montevideo adds `bank`, the UYU fixing being a bank rate). Holidays
that fall on a weekend day are dropped, as QuantLib's list drops them. Every
code was checked against the FpML `businessCenterScheme` (version 9-4,
https://www.fpml.org/coding-scheme/business-center) on 2026-10-06.

"Estimated" counts the package's holidays it labels estimated over 2000–2100:
Islamic lunar dates fixed by moon sighting, which can move by a day. The label
is localised, so the count is read in `en_US`.

| FpML | Centre | Country | Categories | Weekend | Estimated |
|------|--------|---------|------------|---------|-----------|
| COBO | Bogota | CO | public | Sat/Sun | 0 |
| PELI | Lima | PE | public | Sat/Sun | 0 |
| UYMO | Montevideo | UY | public, bank | Sat/Sun | 0 |
| CRSJ | San Jose | CR | public | Sat/Sun | 0 |
| DOSD | Santo Domingo | DO | public | Sat/Sun | 0 |
| PHMA | Manila | PH | public | Sat/Sun | 106 |
| MYKL | Kuala Lumpur | MY | public | Sat/Sun | 553 |
| VNHA | Hanoi | VN | public | Sat/Sun | 0 |
| KZAL | Almaty | KZ | public | Sat/Sun | 54 |
| AZBA | Baku | AZ | public | Sat/Sun | 283 |
| UZTA | Tashkent | UZ | public | Sat/Sun | 152 |
| EGCA | Cairo | EG | public | Fri/Sat | 596 |
| NGLA | Lagos | NG | public | Sat/Sun | 343 |
| GHAC | Accra | GH | public | Sat/Sun | 190 |
| KENA | Nairobi | KE | public | Sat/Sun | 82 |
| UGKA | Kampala | UG | public | Sat/Sun | 162 |
| ZMLU | Lusaka | ZM | public | Sat/Sun | 0 |
| AOLU | Luanda | AO | public | Sat/Sun | 0 |
| MZMA | Maputo | MZ | public | Sat/Sun | 0 |
| DZAL | Algiers | DZ | public | Fri/Sat | 677 |
| MARA | Rabat | MA | public | Sat/Sun | 564 |
| SNDA | Dakar | SN | public | Sat/Sun | 382 |

Known limits: statutory public holidays are not always every bank closure (for
example Philippine "special non-working days" declared late); one weekend mask
per table, so Algeria's Thursday/Friday weekend before 2009 is not represented.

## Rule calendars (`RULE_CENTERS`)

| Code | Rule | Source |
|------|------|--------|
| GBLO.WMR | Sat/Sun weekend; closed 1 Jan, Good Friday, 25 Dec and 26 Dec | The days the WMR 10:00 London spot fix is not published: WMR methodology v30 (Jan 2026) §3.3 and the WMR "Service Alterations" schedule (Aug 2025) ("First published fix 10pm" on 1 Jan, "No Service" on Good Friday and 25 Dec, "4pm Only" on 26 Dec; the late-May UK/US holiday keeps its morning fixes). Horizon 2000–2198. |
| NZBD | National New Zealand holidays; Auckland and Wellington anniversary days through 2025, neither from 2026 | NZD wholesale markets roll on the New Zealand Business Day. Through 2025 that was Auckland and Wellington business days, so the table is the union of `NewZealand(Auckland)` and `NewZealand(Wellington)`. The [NZFMA guidance FAQ](https://www.nzfma.org/files/market-conventions/NZBD-FAQs---updated-14.11.2025.pdf) gives 6 October 2025 as the effective date. The first provincial anniversary days affected fall in 2026. From that year the table uses the intersection and treats both anniversary days as business days. Horizon 2000–2198. |
| EGCA.NDF | EGCA's holidays with Fri/Sat/Sun closed | The EMTA EGP/USD NDF template counts only Monday–Thursday Cairo business days for a valuation date. Horizon 2000–2100, as EGCA. |

## Adding a calendar

1. Add a `Center(...)` row to `CENTERS` in `extract_holidays.py` (bare FpML code,
   or `BASE.SUFFIX` for a market), mapping it to a QuantLib calendar. Only where
   QuantLib has none, add a `HolidaysCenter(...)` row to `HOLIDAYS_CENTERS`
   instead, and its lineage row to the table above.
2. Re-run; a new `<code>.rs`, a `registry.rs` entry, and a `data.rs` mod appear.
3. Regenerate `jurisdictions.rs`'s enums to match (the resolver reads `registry`).

## Output format

Each generated file (consumed by `DataCalendar::from_table` via the registry)
exposes `pub const WEEKMASK: [bool; 7]` (Mon=0 .. Sun=6, probed from QuantLib's
`isWeekend`) and `pub const HOLIDAYS: &[u32]` (sorted, unique `YYYYMMDD`
integers, nine to a line, the layout `cargo fmt` keeps). There is no horizon
constant: a date outside the span is absent from the set, so a `DataCalendar`
degrades to weekend-only past the horizon (no error path).
