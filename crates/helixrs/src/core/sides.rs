//! Which side of a trade a holder is on.
//!
//! A product states its direction with a word — long or short, payer or
//! receiver, buyer or seller — never with a signed number or a flag. Each
//! word is its own enum because the words are not interchangeable: lending a
//! deposit and lending a bond move cash in opposite directions. What they
//! share is [`TradeSide`]: a sign, and the other side of the same trade.

use crate::core::vocabulary::impl_vocabulary;

/// A two-sided direction: the sign it carries and the side facing it.
///
/// `sign()` is `+1` or `−1` and is what a pricer multiplies by; which side is
/// `+1` is the implementing enum's own convention, stated on it.
/// `reversed()` is the counterparty's view, so `x.reversed().sign() ==
/// -x.sign()` for every implementor.
pub trait TradeSide: Copy {
    /// `+1` or `−1`.
    #[must_use]
    fn sign(self) -> f64;

    /// The other side of the same trade.
    #[must_use]
    fn reversed(self) -> Self;
}

/// Long or short a security, a future or an option.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Position {
    /// Holds it (`+1`): bought the bond, the future or the option. The default.
    #[default]
    Long,
    /// Is short it (`−1`): sold or wrote it — for a note, its issuer.
    Short,
}

impl_vocabulary! {
    Position, "position";
    Long  => "long", ["buy", "bought", "holder"];
    Short => "short", ["sell", "sold", "writer", "issuer"];
}

impl TradeSide for Position {
    fn sign(self) -> f64 {
        match self {
            Position::Long => 1.0,
            Position::Short => -1.0,
        }
    }

    fn reversed(self) -> Self {
        match self {
            Position::Long => Position::Short,
            Position::Short => Position::Long,
        }
    }
}

/// Which side of credit protection: the buyer pays the premium and is paid on
/// default; the seller the reverse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ProtectionSide {
    /// Buys protection (`+1`): pays the premium leg. The default.
    #[default]
    Buyer,
    /// Sells protection (`−1`): receives the premium leg.
    Seller,
}

impl_vocabulary! {
    ProtectionSide, "protection side";
    Buyer  => "buyer", ["buy", "buys_protection"];
    Seller => "seller", ["sell", "sells_protection"];
}

impl TradeSide for ProtectionSide {
    fn sign(self) -> f64 {
        match self {
            ProtectionSide::Buyer => 1.0,
            ProtectionSide::Seller => -1.0,
        }
    }

    fn reversed(self) -> Self {
        match self {
            ProtectionSide::Buyer => ProtectionSide::Seller,
            ProtectionSide::Seller => ProtectionSide::Buyer,
        }
    }
}

/// Which side of a total return swap: the receiver is paid the asset's return
/// and pays the financing; the payer the reverse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum TotalReturnSide {
    /// Receives the total return (`+1`) and pays the financing. The default.
    #[default]
    Receiver,
    /// Pays the total return (`−1`) and receives the financing.
    Payer,
}

impl_vocabulary! {
    TotalReturnSide, "total return side";
    Receiver => "receiver", ["receive", "receiving_total_return"];
    Payer    => "payer", ["pay", "paying_total_return"];
}

impl TradeSide for TotalReturnSide {
    fn sign(self) -> f64 {
        match self {
            TotalReturnSide::Receiver => 1.0,
            TotalReturnSide::Payer => -1.0,
        }
    }

    fn reversed(self) -> Self {
        match self {
            TotalReturnSide::Receiver => TotalReturnSide::Payer,
            TotalReturnSide::Payer => TotalReturnSide::Receiver,
        }
    }
}

/// What touching a barrier does to the option behind it. Not a side: it has
/// no sign.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum BarrierAction {
    /// The option comes alive when the barrier is touched.
    KnockIn,
    /// The option dies when the barrier is touched.
    KnockOut,
}

impl_vocabulary! {
    BarrierAction, "barrier action";
    KnockIn  => "knock_in", ["in"];
    KnockOut => "knock_out", ["out"];
}

#[cfg(test)]
mod tests {
    use super::*;

    fn holds<S: TradeSide + PartialEq + std::fmt::Debug>(plus: S, minus: S) {
        assert_eq!(plus.sign(), 1.0);
        assert_eq!(minus.sign(), -1.0);
        assert_eq!(plus.reversed(), minus);
        assert_eq!(minus.reversed(), plus);
    }

    #[test]
    fn each_new_side_carries_its_sign_and_its_reverse() {
        holds(Position::Long, Position::Short);
        holds(ProtectionSide::Buyer, ProtectionSide::Seller);
        holds(TotalReturnSide::Receiver, TotalReturnSide::Payer);
    }

    #[test]
    fn the_spellings_parse() {
        assert_eq!("short".parse::<Position>().unwrap(), Position::Short);
        assert_eq!(
            "Buyer".parse::<ProtectionSide>().unwrap(),
            ProtectionSide::Buyer
        );
        assert_eq!(
            "payer".parse::<TotalReturnSide>().unwrap(),
            TotalReturnSide::Payer
        );
        assert_eq!(
            "knock-in".parse::<BarrierAction>().unwrap(),
            BarrierAction::KnockIn
        );
        assert!("sideways".parse::<Position>().is_err());
    }
}
