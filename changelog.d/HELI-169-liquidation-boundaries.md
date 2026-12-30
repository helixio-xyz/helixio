### Added

- `risk.liquidation_boundary` finds where maintenance margin is breached as
  spot, volatility and collateral move, under standard or portfolio margin. It
  gives a single threshold only where one factor alone moves the margin and the
  breach is crossed once. Otherwise it says why not and gives a surface of the
  spot moves at which coverage changes.
- `risk.partial_closeout` closes part of the options and perpetuals named, net of
  slippage and fees, margins what is left and says whether coverage is restored.
  `risk.shock_margin_account` moves an account's prices first.
