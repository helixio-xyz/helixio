# Changelog

## Unreleased

### Fixed

- `explain_pnl` across days and `carry_roll` left out cash from every product
  without a cashflow table: callable, ex-dividend and credit-tagged bonds,
  capped floaters, credit-linked notes, asset swaps, caps, FX forwards and
  swaps, and options reaching expiry. A coupon or settlement inside the window
  showed as a loss of the same size. **Totals from 0.2.0 for these products can
  be wrong whenever a payment, settlement or expiry fell inside the window;
  rerun them.** Values and risk were not affected.
- Where a product settles inside the window for an amount the markets do not
  determine, both now refuse and name the trade instead of counting nothing:
  an equity total return swap over a reset, a repack note over a payment, a
  Bermudan swaption's last exercise date, and the expiry of a CDS option, a
  float-float swaption, an average-rate FX option or a barrier option. An
  explain past an option's expiry asks the data source for that day's fixing.

## 0.2.0

First public release of Helixio for Rust and Python. See the [release notes](.github/release-notes.md) for installation and saved-state compatibility.
