"""Synthetic SOFR ladder with one overnight deposit and eight par swaps.

Set the first daily growth factor to 1.000075 and every subsequent factor
to 1.0001. This gives an independent discount curve for checking calibration.
The schedule uses January month ends and a two-business-day payment lag.
Only weekends intervene on these dates.
"""

from datetime import date, timedelta

ASOF = date(2023, 1, 31)
ON_MATURITY = date(2023, 2, 1)
ON_QUOTE = 0.027


def discount(day):
    if day == ASOF:
        return 1.0
    return 1.0001 ** (ON_MATURITY - day).days / (1 + ON_QUOTE / 360)


def _par_rate(ends):
    start = ASOF
    floating = annuity = 0.0
    for end in ends:
        payment = end + timedelta(days=4 if end.weekday() >= 3 else 2)
        weight = discount(payment)
        floating += (discount(start) / discount(end) - 1) * weight
        annuity += (end - start).days / 360 * weight
        start = end
    return floating / annuity


def _january_end(year):
    end = date(year, 1, 31)
    return end - timedelta(days=max(0, end.weekday() - 4))


_annual = [_january_end(year) for year in range(2024, 2054)]
PILLARS = [
    (day, _par_rate([day]))
    for day in (date(2023, 2, 28), date(2023, 4, 28), date(2023, 7, 31))
] + [(_annual[n - 1], _par_rate(_annual[:n])) for n in (1, 2, 5, 10, 30)]
QUOTE_2Y = PILLARS[4][1]
