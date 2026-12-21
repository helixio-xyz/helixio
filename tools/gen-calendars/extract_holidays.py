#!/usr/bin/env python3
"""Generate the jurisdiction holiday tables in
`crates/helixrs/src/statics/calendars/data/` from QuantLib Python and, for the
centres QuantLib has no calendar for, the `holidays` Python package.

QuantLib is the source of holiday rules (Easter/Computus,
nth-weekday, observed-holiday shifting, one-off special closures) for every
centre it carries. The second source, `holidays`, supplies the non-deliverable
forward valuation centres QuantLib lacks (Bogota, Manila, Cairo, Lagos, ...),
and a few calendars are built by a published rule (`RULE_CENTERS`). This tool
queries each once and emits Rust data modules keyed by FpML business-center
code (or a qualified `BASE.SUFFIX` market code). The README beside this tool
records each table's source.

For each center it emits `data/<code>.rs` (dots in qualified codes become
underscores in the file name and module name), and it regenerates two index
modules:

  - `data.rs`            — `pub mod <code>;` per center
  - `data/registry.rs`   — `CODES: &[(canonical_code, NAME, &HOLIDAYS, WEEKMASK)]`,
                           the single generated code->table map the Rust
                           `Calendar` resolver reads.

Output is deterministic: re-running on the same QuantLib version is byte-identical.

Usage:
    uv venv --python 3.12 --seed .venv-extract
    .venv-extract/bin/pip install QuantLib==1.43 holidays==0.106
    .venv-extract/bin/python tools/gen-calendars/extract_holidays.py
"""

from __future__ import annotations

import sys
import datetime as dt
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

import hebrew  # Tel Aviv by rule, past the first source's last listed year

try:
    import QuantLib as ql
except ImportError:
    print(
        "QuantLib Python not installed. Install via:\n"
        "  uv venv --python 3.12 --seed .venv-extract\n"
        "  .venv-extract/bin/pip install QuantLib",
        file=sys.stderr,
    )
    sys.exit(1)


# tools/gen-calendars/extract_holidays.py -> repo root is two parents up.
REPO_ROOT = Path(__file__).resolve().parent.parent.parent
DATA_DIR = REPO_ROOT / "crates" / "helixrs" / "src" / "statics" / "calendars" / "data"

# Inclusive horizon: QuantLib's own date range ends on 31 December 2199, and a
# calendar that looks a day ahead cannot classify that last day, so the tables
# end with 2198, the last full year every calendar answers for. Past it a
# DataCalendar keeps only the weekend mask.
FIRST_YEAR = 2000
LAST_YEAR = 2198
START = ql.Date(1, 1, FIRST_YEAR)
END = ql.Date(31, 12, LAST_YEAR)

# The second source classifies years only through 2100, so its tables end
# there; past it the shipped grid keeps only the centre's weekend mask.
HOLIDAYS_LAST_YEAR = 2100


@dataclass
class Center:
    """One canonical code mapped to a concrete QuantLib calendar."""

    code: str  # FpML business-center code, or qualified BASE.SUFFIX market code
    title: str  # FpML-named module title
    cal: Callable[[], "ql.Calendar"]  # deferred so the module imports without QL


# ─── code → QuantLib calendar mapping ───────────────────────────────────────
#
# Bare codes are FpML businessCenterScheme codes (geographic settlement
# calendars). Qualified BASE.SUFFIX codes name market calendars FpML cannot
# express; the SUFFIX is a helixio-defined market qualifier. Where a country has
# several FpML city codes the financial center is chosen (e.g. CHZU Zurich,
# ITMI Milan, TRIS Istanbul, SARI Riyadh, ILTA Tel Aviv, NZAU Auckland,
# INMU Mumbai, CNSH Shanghai).
#
# Notes:
#   FRPA -> ql.France() default (France.Settlement is a degenerate 1-holiday
#           ISDA calendar; the default carries the real French holidays).
#   Brazil uses FpML's own split: BRBD settlement + BRSP exchange.
CENTERS: list[Center] = [
    # ── Eurozone / UK / US / Germany ──
    Center("EUTA", "EUTA — TARGET settlement holidays", ql.TARGET),
    Center("GBLO", "GBLO — United Kingdom settlement holidays",
           lambda: ql.UnitedKingdom(ql.UnitedKingdom.Settlement)),
    Center("USNY", "USNY — United States federal settlement holidays",
           lambda: ql.UnitedStates(ql.UnitedStates.Settlement)),
    Center("DEFR", "DEFR — Frankfurt settlement holidays",
           lambda: ql.Germany(ql.Germany.Settlement)),
    # ── Additional jurisdictions (bare FpML codes) ──
    Center("JPTO", "JPTO — Tokyo, Japan settlement holidays", ql.Japan),
    Center("CHZU", "CHZU — Zurich, Switzerland settlement holidays", ql.Switzerland),
    Center("AUSY", "AUSY — Sydney, Australia settlement holidays", ql.Australia),
    Center("CATO", "CATO — Toronto, Canada settlement holidays",
           lambda: ql.Canada(ql.Canada.Settlement)),
    Center("FRPA", "FRPA — Paris, France settlement holidays", ql.France),
    Center("SGSI", "SGSI — Singapore settlement holidays", ql.Singapore),
    Center("HKHK", "HKHK — Hong Kong settlement holidays", ql.HongKong),
    Center("KRSE", "KRSE — Seoul, Korea settlement holidays",
           lambda: ql.SouthKorea(ql.SouthKorea.Settlement)),
    Center("BRBD", "BRBD — Brazil business-day settlement holidays",
           lambda: ql.Brazil(ql.Brazil.Settlement)),
    Center("BRSP", "BRSP — Sao Paulo, Brazil exchange holidays",
           lambda: ql.Brazil(ql.Brazil.Exchange)),
    Center("CNSH", "CNSH — Shanghai, China settlement holidays",
           lambda: ql.China(ql.China.SSE)),
    Center("MXMC", "MXMC — Mexico City, Mexico settlement holidays", ql.Mexico),
    Center("INMU", "INMU — Mumbai, India settlement holidays", ql.India),
    Center("NZAU", "NZAU — Auckland, New Zealand settlement holidays",
           lambda: ql.NewZealand(ql.NewZealand.Auckland)),
    Center("NZWE", "NZWE — Wellington, New Zealand settlement holidays",
           lambda: ql.NewZealand(ql.NewZealand.Wellington)),
    Center("ZAJO", "ZAJO — Johannesburg, South Africa settlement holidays", ql.SouthAfrica),
    Center("SEST", "SEST — Stockholm, Sweden settlement holidays", ql.Sweden),
    Center("NOOS", "NOOS — Oslo, Norway settlement holidays", ql.Norway),
    Center("DKCO", "DKCO — Copenhagen, Denmark settlement holidays", ql.Denmark),
    Center("CZPR", "CZPR — Prague, Czech Republic settlement holidays", ql.CzechRepublic),
    Center("HUBU", "HUBU — Budapest, Hungary settlement holidays", ql.Hungary),
    Center("PLWA", "PLWA — Warsaw, Poland settlement holidays",
           lambda: ql.Poland(ql.Poland.Settlement)),
    Center("THBA", "THBA — Bangkok, Thailand settlement holidays", ql.Thailand),
    Center("ARBA", "ARBA — Buenos Aires, Argentina settlement holidays", ql.Argentina),
    Center("ATVI", "ATVI — Vienna, Austria settlement holidays",
           lambda: ql.Austria(ql.Austria.Settlement)),
    Center("BWGA", "BWGA — Gaborone, Botswana settlement holidays", ql.Botswana),
    Center("CLSA", "CLSA — Santiago, Chile settlement holidays", ql.Chile),
    Center("FIHE", "FIHE — Helsinki, Finland settlement holidays", ql.Finland),
    Center("ISRE", "ISRE — Reykjavik, Iceland settlement holidays", ql.Iceland),
    Center("IDJA", "IDJA — Jakarta, Indonesia settlement holidays", ql.Indonesia),
    Center("ILTA", "ILTA — Tel Aviv, Israel settlement holidays",
           lambda: ql.Israel(ql.Israel.Settlement)),
    Center("ITMI", "ITMI — Milan, Italy settlement holidays",
           lambda: ql.Italy(ql.Italy.Settlement)),
    Center("ROBU", "ROBU — Bucharest, Romania settlement holidays", ql.Romania),
    Center("SARI", "SARI — Riyadh, Saudi Arabia settlement holidays", ql.SaudiArabia),
    Center("SKBR", "SKBR — Bratislava, Slovakia settlement holidays", ql.Slovakia),
    Center("TWTA", "TWTA — Taipei, Taiwan settlement holidays", ql.Taiwan),
    Center("TRIS", "TRIS — Istanbul, Turkey settlement holidays", ql.Turkey),
    Center("UAKI", "UAKI — Kiev, Ukraine settlement holidays", ql.Ukraine),
    # ── Qualified market calendars (BASE.SUFFIX; SUFFIX is helixio-defined) ──
    Center("USNY.NYSE", "USNY.NYSE — New York Stock Exchange holidays",
           lambda: ql.UnitedStates(ql.UnitedStates.NYSE)),
    Center("USNY.SOFR", "USNY.SOFR — SOFR fixing-calendar holidays",
           lambda: ql.UnitedStates(ql.UnitedStates.SOFR)),
    Center("USNY.FED", "USNY.FED — Federal Reserve wire holidays",
           lambda: ql.UnitedStates(ql.UnitedStates.FederalReserve)),
    Center("USNY.GOVBOND", "USNY.GOVBOND — US government-bond market holidays",
           lambda: ql.UnitedStates(ql.UnitedStates.GovernmentBond)),
    Center("USNY.NERC", "USNY.NERC — North American Electric Reliability Council holidays",
           lambda: ql.UnitedStates(ql.UnitedStates.NERC)),
    Center("GBLO.LME", "GBLO.LME — London Metal Exchange holidays",
           lambda: ql.UnitedKingdom(ql.UnitedKingdom.Metals)),
    Center("DEFR.XETRA", "DEFR.XETRA — Xetra holidays",
           lambda: ql.Germany(ql.Germany.Xetra)),
    Center("DEFR.EUREX", "DEFR.EUREX — Eurex holidays",
           lambda: ql.Germany(ql.Germany.Eurex)),
    Center("CATO.TSX", "CATO.TSX — Toronto Stock Exchange holidays",
           lambda: ql.Canada(ql.Canada.TSX)),
    Center("KRSE.KRX", "KRSE.KRX — Korea Exchange holidays",
           lambda: ql.SouthKorea(ql.SouthKorea.KRX)),
    Center("PLWA.WSE", "PLWA.WSE — Warsaw Stock Exchange holidays",
           lambda: ql.Poland(ql.Poland.WSE)),
    Center("CNSH.IB", "CNSH.IB — China inter-bank market holidays",
           lambda: ql.China(ql.China.IB)),
]



@dataclass
class HolidaysCenter:
    """One canonical code mapped to a country of the `holidays` package."""

    code: str  # FpML business-center code
    title: str  # FpML-named module title
    country: str  # ISO 3166-1 alpha-2 code the package keys the country by
    categories: tuple[str, ...] = ("public",)


# ─── code → `holidays` country, for centres QuantLib carries no calendar for ──
#
# The non-deliverable forward valuation centres of the EMTA template terms.
# Each takes the package's public holidays and its weekend for that country;
# Montevideo also takes the bank-holiday category, the fixing being a bank rate.
HOLIDAYS_CENTERS: list[HolidaysCenter] = [
    HolidaysCenter("COBO", "COBO — Bogota, Colombia settlement holidays", "CO"),
    HolidaysCenter("PELI", "PELI — Lima, Peru settlement holidays", "PE"),
    HolidaysCenter("UYMO", "UYMO — Montevideo, Uruguay settlement holidays", "UY",
                   ("public", "bank")),
    HolidaysCenter("CRSJ", "CRSJ — San Jose, Costa Rica settlement holidays", "CR"),
    HolidaysCenter("DOSD", "DOSD — Santo Domingo, Dominican Republic settlement holidays", "DO"),
    HolidaysCenter("PHMA", "PHMA — Manila, Philippines settlement holidays", "PH"),
    HolidaysCenter("MYKL", "MYKL — Kuala Lumpur, Malaysia settlement holidays", "MY"),
    HolidaysCenter("VNHA", "VNHA — Hanoi, Vietnam settlement holidays", "VN"),
    HolidaysCenter("KZAL", "KZAL — Almaty, Kazakhstan settlement holidays", "KZ"),
    HolidaysCenter("AZBA", "AZBA — Baku, Azerbaijan settlement holidays", "AZ"),
    HolidaysCenter("UZTA", "UZTA — Tashkent, Uzbekistan settlement holidays", "UZ"),
    HolidaysCenter("EGCA", "EGCA — Cairo, Egypt settlement holidays", "EG"),
    HolidaysCenter("NGLA", "NGLA — Lagos, Nigeria settlement holidays", "NG"),
    HolidaysCenter("GHAC", "GHAC — Accra, Ghana settlement holidays", "GH"),
    HolidaysCenter("KENA", "KENA — Nairobi, Kenya settlement holidays", "KE"),
    HolidaysCenter("UGKA", "UGKA — Kampala, Uganda settlement holidays", "UG"),
    HolidaysCenter("ZMLU", "ZMLU — Lusaka, Zambia settlement holidays", "ZM"),
    HolidaysCenter("AOLU", "AOLU — Luanda, Angola settlement holidays", "AO"),
    HolidaysCenter("MZMA", "MZMA — Maputo, Mozambique settlement holidays", "MZ"),
    HolidaysCenter("DZAL", "DZAL — Algiers, Algeria settlement holidays", "DZ"),
    HolidaysCenter("MARA", "MARA — Rabat, Morocco settlement holidays", "MA"),
    HolidaysCenter("SNDA", "SNDA — Dakar, Senegal settlement holidays", "SN"),
]


@dataclass
class Splice:
    """A QuantLib centre whose lunar or Islamic holiday list runs out: QuantLib
    through the year before `first_year`, the second source from it to 2100."""

    code: str
    first_year: int
    market: str | None = None  # the package's financial-market code, if any
    country: str | None = None  # else its country, with `categories`
    categories: tuple[str, ...] = ("public",)


# ─── QuantLib centres spliced onto the second source ────────────────────────
#
# The first year is the first one QuantLib lists only fixed-date holidays for.
# Where the package has a market calendar it is taken: it matches QuantLib's
# exactly over the years both populate (XHKG 2018-2025, XSHG 2018-2026, ...).
SPLICES: dict[str, Splice] = {s.code: s for s in [
    Splice("HKHK", 2026, market="XHKG"),
    Splice("CNSH", 2027, market="XSHG"),
    Splice("CNSH.IB", 2027, market="XSHG"),
    Splice("SGSI", 2027, market="XSES"),
    Splice("TWTA", 2027, market="XTAI"),
    Splice("INMU", 2027, market="XNSE"),
    Splice("IDJA", 2015, country="ID"),
    Splice("SARI", 2023, country="SA"),
    Splice("TRIS", 2035, market="XIST"),
    Splice("KRSE", 2051, country="KR", categories=("public", "bank")),
    Splice("KRSE.KRX", 2051, market="XKRX"),
]}


def spliced(splice: Splice, weekmask: list[bool], dates: list[str]) -> list[str]:
    """QuantLib's `dates` before the splice year, the second source's weekday
    holidays from it through 2100. The two weekends must agree."""
    import holidays

    years = range(splice.first_year, HOLIDAYS_LAST_YEAR + 1)
    if splice.market:
        table = holidays.financial_holidays(splice.market, years=years)
    else:
        table = holidays.country_holidays(
            splice.country, years=years, categories=splice.categories)
    mask = [i in table.weekend for i in range(7)]
    if mask != weekmask:
        raise SystemExit(f"{splice.code}: second-source weekend {mask} != {weekmask}")
    cut = f"{splice.first_year:04d}"
    return [d for d in dates if d < cut] + weekday_dates(weekmask, table.keys())


@dataclass
class RuleCenter:
    """A calendar built by a published rule rather than read from a library."""

    code: str  # qualified BASE.SUFFIX market code
    title: str  # module title
    build: Callable[[], tuple[list[bool], list[str]]]  # -> (weekmask, dates)


def easter_sunday(year: int) -> dt.date:
    """Gregorian Easter Sunday (the anonymous Gregorian computus)."""
    a, b, c = year % 19, year // 100, year % 100
    d, e = divmod(b, 4)
    g = (8 * b + 13) // 25
    h = (19 * a + b - d - g + 15) % 30
    i, k = divmod(c, 4)
    l = (32 + 2 * e + 2 * i - h - k) % 7
    m = (a + 11 * h + 22 * l) // 451
    month, day = divmod(h + l - 7 * m + 114, 31)
    return dt.date(year, month, day + 1)


def weekday_dates(weekmask: list[bool], dates) -> list[str]:
    """Sorted unique ISO dates, dropping any that fall on a weekend day, as
    QuantLib's holiday list does."""
    return sorted({d.isoformat() for d in dates if not weekmask[d.weekday()]})


def build_wmr() -> tuple[list[bool], list[str]]:
    """Days the 10:00 London WMR spot fix is published: weekdays except
    1 January, Good Friday, 25 December and 26 December (the WMR service
    alterations schedule shows no morning fix on those days)."""
    mask = [False, False, False, False, False, True, True]
    days = []
    for y in range(FIRST_YEAR, LAST_YEAR + 1):
        days += [dt.date(y, 1, 1), easter_sunday(y) - dt.timedelta(days=2),
                 dt.date(y, 12, 25), dt.date(y, 12, 26)]
    return mask, weekday_dates(mask, days)


def build_cairo_ndf() -> tuple[list[bool], list[str]]:
    """Cairo business days that fall Monday to Thursday: EGCA's holidays with
    Friday, Saturday and Sunday closed."""
    mask = [False, False, False, False, True, True, True]
    _, days = holidays_table(next(c for c in HOLIDAYS_CENTERS if c.code == "EGCA"))
    return mask, weekday_dates(mask, (dt.date.fromisoformat(d) for d in days))


# The last year the New Zealand wholesale market closed for the Auckland and
# Wellington anniversary days. From 2026 the NZFMA's "New Zealand Business Day"
# guidance treats both as good days. See the NZFMA FAQ linked in README.md.
NZBD_LAST_ANNIVERSARY_YEAR = 2025


def build_nzbd() -> tuple[list[bool], list[str]]:
    """New Zealand Business Day: the national holidays, plus both cities'
    anniversary days through `NZBD_LAST_ANNIVERSARY_YEAR` (the market rolled
    on Auckland and Wellington business days) and neither after. The two city
    calendars differ only by their anniversary days, so their union holds
    both and their intersection holds neither."""
    auckland = ql.NewZealand(ql.NewZealand.Auckland)
    wellington = ql.NewZealand(ql.NewZealand.Wellington)
    a, w = set(gather_holidays(auckland)), set(gather_holidays(wellington))
    # The construction rests on the cities differing by one anniversary each a
    # year; fail loudly if the upstream calendars ever stop doing so.
    for diff in (a - w, w - a):
        years = sorted(int(d[:4]) for d in diff)
        assert years == list(range(FIRST_YEAR, LAST_YEAR + 1)), "NZ anniversaries drifted"
    days = {d for d in a | w if int(d[:4]) <= NZBD_LAST_ANNIVERSARY_YEAR} | (a & w)
    return probe_weekmask(auckland), sorted(days)


RULE_CENTERS: list[RuleCenter] = [
    RuleCenter("GBLO.WMR", "GBLO.WMR — 10:00 London FX spot fixing publication days",
               build_wmr),
    RuleCenter("EGCA.NDF", "EGCA.NDF — Cairo business days, Monday to Thursday",
               build_cairo_ndf),
    RuleCenter("NZBD", "NZBD — New Zealand Business Day settlement holidays",
               build_nzbd),
]


def holidays_country(center: HolidaysCenter, language: str | None = None):
    import holidays  # the second source; only this path needs it

    return holidays.country_holidays(
        center.country,
        years=range(FIRST_YEAR, HOLIDAYS_LAST_YEAR + 1),
        categories=center.categories,
        language=language,
    )


def holidays_table(center: HolidaysCenter) -> tuple[list[bool], list[str]]:
    """Weekend mask and weekday holidays of one second-source centre."""
    table = holidays_country(center)
    mask = [i in table.weekend for i in range(7)]
    return mask, weekday_dates(mask, table.keys())


def estimated_count(center: HolidaysCenter) -> int:
    """How many of the centre's holidays the package labels estimated (lunar
    dates fixed by sighting). Read in English, the label being localised."""
    table = holidays_country(center, language="en_US")
    return sum("estimated" in name.lower() for name in table.values())

def module_name(center) -> str:
    """Rust module / file stem for a code: lowercase, dots -> underscores.

    Accepts any centre (`Center`, `HolidaysCenter`, `RuleCenter`) or a bare
    code string.
    """
    code = center if isinstance(center, str) else center.code
    return code.lower().replace(".", "_")


def fmt_date(d: "ql.Date") -> str:
    return f"{d.year():04d}-{d.month():02d}-{d.dayOfMonth():02d}"


def gather_holidays(cal: "ql.Calendar") -> list[str]:
    """Non-weekend holidays over the horizon, sorted and unique."""
    dates = {fmt_date(d) for d in cal.holidayList(START, END, False)}
    return sorted(dates)


def probe_weekmask(cal: "ql.Calendar") -> list[bool]:
    """Weekend mask as `[bool; 7]`, indexed Mon=0 .. Sun=6.

    QuantLib's `Weekday` enum is 1=Sunday .. 7=Saturday; map our Mon=0 index
    onto it and read `isWeekend`.
    """
    ql_weekday = {0: 2, 1: 3, 2: 4, 3: 5, 4: 6, 5: 7, 6: 1}  # Mon..Sun -> QL int
    return [bool(cal.isWeekend(ql_weekday[i])) for i in range(7)]


def render_data(center: Center, weekmask: list[bool], dates: list[str]) -> str:
    mask = ", ".join("true" if b else "false" for b in weekmask)
    lines = [
        f"//! {center.title}.",
        "//!",
        "//! Generated by `tools/gen-calendars`; do not edit by hand.",
        "",
        "/// The centre, as its module title names it.",
        f'pub const NAME: &str = "{center.title.split(" — ", 1)[1]}";',
        "",
        "/// Weekend mask indexed from Monday (Mon=0 .. Sun=6).",
        f"pub const WEEKMASK: [bool; 7] = [{mask}];",
        "",
        "/// Holiday dates as `YYYYMMDD` integers, sorted and unique.",
        "pub const HOLIDAYS: &[u32] = &[",
    ]
    # Nine to a line: the packed layout rustfmt gives eight-digit literals at width 100.
    days = [d.replace("-", "") for d in dates]
    lines += ["    " + " ".join(f"{d}," for d in days[i : i + 9]) for i in range(0, len(days), 9)]
    lines += ["];", ""]
    return "\n".join(lines)


def render_data_mod(centers: list[Center]) -> str:
    """The index module, in the shape the crate keeps: modules sorted, the
    horizon read from the generator's own bounds."""
    lines = [
        "//! Generated jurisdiction holiday tables.",
        "//!",
        "//! Each submodule is emitted by `tools/gen-calendars` and exposes",
        "//! `HOLIDAYS` (sorted `YYYYMMDD` integers) and `WEEKMASK` (`[bool; 7]`,",
        "//! Mon=0 .. Sun=6). Do not edit by hand; regenerate with",
        "//! `tools/gen-calendars/extract_holidays.py`.",
        "//!",
        f"//! The tables cover {FIRST_YEAR}-{LAST_YEAR} inclusive, the end of the source's",
        "//! answerable range; a table from the second source ends with",
        f"//! {HOLIDAYS_LAST_YEAR}, the last year that source classifies, as does a table",
        "//! spliced onto it where the first source's lunar list runs out. Tel Aviv's",
        "//! is the first source's list through its last listed year, continued by rule",
        "//! to the full horizon. A date outside a table's horizon is absent from the",
        "//! set, so a [`super::DataCalendar`] keeps only its weekend mask there.",
        "",
        "pub mod registry;",
        "",
    ]
    for m in sorted(module_name(c) for c in centers):
        lines.append(f"pub mod {m};")
    lines.append("")
    return "\n".join(lines)


def render_registry(centers: list[Center]) -> str:
    lines = [
        "//! Generated code -> holiday-table registry.",
        "//!",
        "//! The single mapping from a canonical calendar code (bare FpML or a",
        "//! qualified `BASE.SUFFIX` market code) to its holiday table and weekend",
        "//! mask. Generated by `tools/gen-calendars`; do not edit by hand.",
        "",
        "/// `(canonical_code, name, holidays, weekmask)` for every shipped calendar.",
        "pub static CODES: &[(&str, &str, &[u32], [bool; 7])] = &[",
    ]
    for c in centers:
        m = module_name(c)
        lines += [
            "    (",
            f'        "{c.code}",',
            f"        super::{m}::NAME,",
            f"        super::{m}::HOLIDAYS,",
            f"        super::{m}::WEEKMASK,",
            "    ),",
        ]
    lines += ["];", ""]
    return "\n".join(lines)


def main() -> int:
    DATA_DIR.mkdir(parents=True, exist_ok=True)
    print(f"QuantLib Python {ql.__version__}")
    print(f"Span: {fmt_date(START)} -> {fmt_date(END)}")
    print(f"Output: {DATA_DIR}\n")

    # Remove stale per-code files so the tree matches CENTERS exactly. Keep
    # data.rs (one level up) and the registry we rewrite.
    import holidays

    print(f"holidays {holidays.__version__} (through {HOLIDAYS_LAST_YEAR})")
    every = [*CENTERS, *HOLIDAYS_CENTERS, *RULE_CENTERS]
    keep = {f"{module_name(c)}.rs" for c in every} | {"registry.rs"}
    for f in DATA_DIR.glob("*.rs"):
        if f.name not in keep:
            f.unlink()
            print(f"  removed stale {f.name}")

    for c in CENTERS:
        cal = c.cal()
        dates = gather_holidays(cal)
        weekmask = probe_weekmask(cal)
        if c.code in SPLICES:
            dates = spliced(SPLICES[c.code], weekmask, dates)
        if c.code == "ILTA":
            dates = hebrew.extend_tel_aviv(dates, weekmask, LAST_YEAR)
        (DATA_DIR / f"{module_name(c)}.rs").write_text(render_data(c, weekmask, dates))
        print(f"  {c.code:13s} {len(dates)} holidays")

    for c in HOLIDAYS_CENTERS:
        weekmask, dates = holidays_table(c)
        (DATA_DIR / f"{module_name(c)}.rs").write_text(render_data(c, weekmask, dates))
        print(f"  {c.code:13s} {len(dates)} holidays, {estimated_count(c)} estimated")

    for c in RULE_CENTERS:
        weekmask, dates = c.build()
        (DATA_DIR / f"{module_name(c)}.rs").write_text(render_data(c, weekmask, dates))
        print(f"  {c.code:13s} {len(dates)} holidays (rule)")

    (DATA_DIR / "registry.rs").write_text(render_registry(every))
    (DATA_DIR.parent / "data.rs").write_text(render_data_mod(every))
    print(f"\nWrote {len(every)} center files + registry.rs + data.rs")
    return 0


if __name__ == "__main__":
    sys.exit(main())
